//! Shared application state and the glue between HTTP, the planner and the engine.

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Instant;

use nexus_core::catalog::{Catalog, KvType};
use nexus_core::config::{NexusConfig, PinningAggressiveness};
use nexus_core::hardware::HardwareInfo;
use nexus_core::plan::{plan, PlanRequest};
use nexus_download::{DownloadState, HfClient, ModelStore, Progress};
use nexus_engine::{LaunchSpec, Supervisor};
use tokio::sync::Mutex;

use crate::error::{ApiError, ApiResult};
use crate::session::SessionStore;

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<NexusConfig>,
    pub hw: Arc<HardwareInfo>,
    pub catalog: Arc<Catalog>,
    pub supervisor: Supervisor,
    pub sessions: Arc<SessionStore>,
    pub store: Arc<Mutex<ModelStore>>,
    pub hf: HfClient,
    pub http: reqwest::Client,
    /// Internal llama-server port; the public port belongs to the proxy.
    pub engine_port: u16,
    pub started: Instant,
    /// Last engine generation served, for `X-Nexus-Restart`.
    pub last_generation: Arc<AtomicU64>,
    pub downloads: Arc<Mutex<HashMap<String, Progress>>>,
}

/// Per-launch overrides from the UI's settings panel. `None` keeps the config
/// default, so an old client that never sends them behaves exactly as before.
#[derive(Debug, Clone, Default)]
pub struct LaunchOverrides {
    pub quant: Option<String>,
    pub ctx: Option<u32>,
    pub kv: Option<KvType>,
    pub speculative: Option<bool>,
    pub pinning: Option<PinningAggressiveness>,
}

impl AppState {
    pub fn new(
        cfg: Arc<NexusConfig>,
        hw: Arc<HardwareInfo>,
        catalog: Arc<Catalog>,
        supervisor: Supervisor,
        sessions: Arc<SessionStore>,
        store: ModelStore,
    ) -> Self {
        let engine_port = cfg.port.saturating_add(1);
        let hf = HfClient::new(cfg.hf_endpoint.clone(), cfg.hf_token.clone());
        AppState {
            cfg,
            hw,
            catalog,
            supervisor,
            sessions,
            store: Arc::new(Mutex::new(store)),
            hf,
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()
                .expect("static reqwest client config always builds"),
            engine_port,
            started: Instant::now(),
            last_generation: Arc::new(AtomicU64::new(0)),
            downloads: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Plan a model and locate its file. This is the single path the UI and the CLI
    /// both use to turn "load gpt-oss-20b" into an actual launch.
    pub async fn prepare_launch(
        &self,
        model_id: &str,
        o: LaunchOverrides,
    ) -> ApiResult<LaunchSpec> {
        let model = self
            .catalog
            .get(model_id)
            .ok_or_else(|| ApiError::NotFound(format!("unknown model '{model_id}'")))?;
        let mut req = PlanRequest::new(model.id.clone(), o.ctx.unwrap_or(self.cfg.context));
        req.variant = o.quant;
        req.kv = o.kv.unwrap_or(self.cfg.kv);
        req.speculative = o.speculative.unwrap_or(self.cfg.speculative);
        req.pinning = o.pinning.unwrap_or(self.cfg.pinning);
        req.reserve_os_mb = self.cfg.reserve_os_mb;
        req.vram_reserve_mb = self.cfg.vram_reserve_mb;
        let plan = plan(&self.hw, &self.catalog, &req)?;

        let store = self.store.lock().await;
        let model_path = store
            .resolve(&model.id, &plan.quant)
            .or_else(|| store.any_for_model(&model.id))
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "{} ({}) is not downloaded yet — start the download first",
                    model.id, plan.quant
                ))
            })?;
        let draft_path = if plan.speculative {
            store.any_for_model("qwen3-0.6b")
        } else {
            None
        };
        drop(store);

        Ok(LaunchSpec {
            model: model.clone(),
            plan,
            model_path,
            draft_path,
        })
    }

    /// Kick off a download in the background. Returns the progress key.
    pub async fn start_download(&self, model_id: &str, quant: Option<String>) -> ApiResult<String> {
        let model = self
            .catalog
            .get(model_id)
            .ok_or_else(|| ApiError::NotFound(format!("unknown model '{model_id}'")))?
            .clone();
        let variant = match quant.as_deref() {
            Some(q) => model
                .variant(q)
                .ok_or_else(|| ApiError::BadRequest(format!("{} has no quant '{q}'", model.id)))?
                .clone(),
            None => {
                let planned = plan(
                    &self.hw,
                    &self.catalog,
                    &PlanRequest::new(model.id.clone(), self.cfg.context),
                )?;
                model
                    .variant(&planned.quant)
                    .cloned()
                    .unwrap_or_else(|| model.variants[0].clone())
            }
        };
        let key = format!("{}:{}", model.id, variant.quant);

        {
            let mut downloads = self.downloads.lock().await;
            if let Some(existing) = downloads.get(&key) {
                if matches!(
                    existing.state,
                    DownloadState::Queued | DownloadState::Downloading | DownloadState::Verifying
                ) {
                    return Ok(key);
                }
            }
            downloads.insert(
                key.clone(),
                Progress::new(key.clone(), Some(variant.size_mb * 1024 * 1024)),
            );
        }

        let store = self.store.clone();
        let hf = self.hf.clone();
        let http = self.http.clone();
        let downloads = self.downloads.clone();
        let (tx, _) =
            nexus_download::progress_channel(key.clone(), Some(variant.size_mb * 1024 * 1024));

        // Mirror the watch channel into the shared map so the UI can poll.
        {
            let downloads = downloads.clone();
            let key = key.clone();
            let mut rx = tx.subscribe();
            tokio::spawn(async move {
                loop {
                    if rx.changed().await.is_err() {
                        break;
                    }
                    let progress = rx.borrow().clone();
                    let terminal = matches!(
                        progress.state,
                        DownloadState::Done | DownloadState::Failed | DownloadState::Cancelled
                    );
                    downloads.lock().await.insert(key.clone(), progress);
                    if terminal {
                        break;
                    }
                }
            });
        }

        let root = store.lock().await.root.clone();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        tokio::spawn(async move {
            let result = nexus_download::download_into(
                &root,
                &hf,
                http,
                &model,
                &variant,
                cancel,
                tx.clone(),
            )
            .await;
            match result {
                Ok(path) => {
                    store.lock().await.reload();
                    tracing::info!(path = %path.display(), "model ready");
                }
                Err(e) => {
                    tracing::error!(error = %e, "download failed");
                    tx.send_modify(|p| {
                        p.state = DownloadState::Failed;
                        p.error = Some(e.to_string());
                    });
                }
            }
        });

        Ok(key)
    }
}
