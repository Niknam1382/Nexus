//! The stability supervisor.
//!
//! An actor that owns exactly one `llama-server` and refuses to let a crash end the
//! user's session:
//!
//! * health-checks `/health` every `health_interval_ms` (2 s by default);
//! * treats two consecutive failed checks — or a dead child — as a crash, kills the
//!   process tree and relaunches the **last known good** configuration;
//! * backs off 1 s → 2 s → 5 s → 10 s between attempts;
//! * on a load-time OOM, re-plans one rung down the context ladder instead of
//!   hammering the same impossible configuration;
//! * bumps `generation` on every successful start, which is how the proxy knows to
//!   tell the client `X-Nexus-Restart` (and replay the session).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, RwLock};

use nexus_core::catalog::{Catalog, ModelSpec};
use nexus_core::config::NexusConfig;
use nexus_core::hardware::HardwareInfo;
use nexus_core::plan::{plan as plan_model, Plan, PlanRequest};

use crate::args::{build_args, format_args, LaunchRequest};
use crate::error::{EngineError, Result};
use crate::prefetch::spawn_background_warm;
use crate::process::{actual_context, probe_health, resolve_binary, EngineProcess};

/// Give up after this many consecutive failures and wait for the user.
const MAX_ATTEMPTS: u32 = 4;
/// Model load can be genuinely slow on a 120B streamed from disk.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(300);
/// Two misses at 2 s means ~4 s of silence before we act: long enough to survive a
/// GC-like pause in the engine, short enough to keep the agent hopper alive.
const MISS_LIMIT: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineState {
    Stopped,
    Starting,
    Ready,
    Restarting,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineStatus {
    pub state: EngineState,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub quant: Option<String>,
    pub ctx: Option<u32>,
    pub kv: Option<String>,
    pub port: Option<u16>,
    pub pid: Option<u32>,
    /// Bumped on each successful start; the proxy uses it for `X-Nexus-Restart`.
    pub generation: u64,
    pub restarts: u32,
    pub last_error: Option<String>,
    /// Unix seconds when the engine last became ready.
    pub ready_since: Option<u64>,
    pub log_tail: Vec<String>,
}

impl Default for EngineStatus {
    fn default() -> Self {
        EngineStatus {
            state: EngineState::Stopped,
            model_id: None,
            model_name: None,
            quant: None,
            ctx: None,
            kv: None,
            port: None,
            pid: None,
            generation: 0,
            restarts: 0,
            last_error: None,
            ready_since: None,
            log_tail: Vec::new(),
        }
    }
}

impl EngineStatus {
    pub fn is_ready(&self) -> bool {
        self.state == EngineState::Ready
    }
}

/// Everything needed to (re)launch, kept so a restart is byte-identical.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub model: ModelSpec,
    pub plan: Plan,
    pub model_path: PathBuf,
    pub draft_path: Option<PathBuf>,
}

impl LaunchSpec {
    pub fn label(&self) -> String {
        format!("{} {} @{}", self.model.id, self.plan.quant, self.plan.ctx)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Ready { generation: u64, port: u16 },
    Restarting { attempt: u32, reason: String },
    Failed { reason: String },
    Stopped,
}

enum Control {
    Load(Box<LaunchSpec>),
    Restart,
    Stop,
}

/// Handle to the supervisor actor. Cheap to clone; all state lives in the actor.
#[derive(Clone)]
pub struct Supervisor {
    ctl: mpsc::Sender<Control>,
    status: Arc<RwLock<EngineStatus>>,
    events: broadcast::Sender<Event>,
}

impl Supervisor {
    pub fn start(
        cfg: Arc<NexusConfig>,
        hw: Arc<HardwareInfo>,
        cat: Arc<Catalog>,
        initial: Option<LaunchSpec>,
    ) -> Supervisor {
        let (ctl_tx, ctl_rx) = mpsc::channel(16);
        let (ev_tx, _) = broadcast::channel(64);
        let status = Arc::new(RwLock::new(EngineStatus::default()));
        let actor_status = status.clone();
        let actor_events = ev_tx.clone();
        tokio::spawn(async move {
            actor(ctl_rx, actor_status, actor_events, cfg, hw, cat, initial).await;
        });
        Supervisor {
            ctl: ctl_tx,
            status,
            events: ev_tx,
        }
    }

    pub async fn status(&self) -> EngineStatus {
        self.status.read().await.clone()
    }

    /// Queue a load. Returns as soon as the request is accepted; poll `status()`
    /// for `Ready`. Loading a 120B model legitimately takes minutes.
    pub async fn load(&self, spec: LaunchSpec) -> Result<()> {
        self.ctl
            .send(Control::Load(Box::new(spec)))
            .await
            .map_err(|_| EngineError::Other("supervisor is not running".into()))
    }

    pub async fn restart(&self) -> Result<()> {
        self.ctl
            .send(Control::Restart)
            .await
            .map_err(|_| EngineError::Other("supervisor is not running".into()))
    }

    pub async fn stop(&self) -> Result<()> {
        self.ctl
            .send(Control::Stop)
            .await
            .map_err(|_| EngineError::Other("supervisor is not running".into()))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }
}

enum HealthAction {
    Ok,
    Exited {
        code: Option<i32>,
        detail: String,
        oom: bool,
    },
    Hung,
}

async fn actor(
    mut ctl: mpsc::Receiver<Control>,
    status: Arc<RwLock<EngineStatus>>,
    events: broadcast::Sender<Event>,
    cfg: Arc<NexusConfig>,
    hw: Arc<HardwareInfo>,
    cat: Arc<Catalog>,
    mut spec: Option<LaunchSpec>,
) {
    let engine_port = cfg.port.saturating_add(1);
    let interval = Duration::from_millis(cfg.health_interval_ms.max(500));
    let mut proc: Option<EngineProcess> = None;
    let mut attempt: u32 = 0;
    let mut generation: u64 = 0;
    let mut misses: u32 = 0;
    let mut stopping = false;

    while !stopping {
        // ---- control ------------------------------------------------------
        while let Ok(cmd) = ctl.try_recv() {
            match cmd {
                Control::Load(new_spec) => {
                    if let Some(mut p) = proc.take() {
                        p.kill().await;
                    }
                    spec = Some(*new_spec);
                    attempt = 0;
                    misses = 0;
                }
                Control::Restart => {
                    if let Some(mut p) = proc.take() {
                        p.kill().await;
                    }
                    attempt = 0;
                    misses = 0;
                }
                Control::Stop => {
                    stopping = true;
                    break;
                }
            }
        }
        if stopping {
            break;
        }

        // ---- ensure running ----------------------------------------------
        if proc.is_none() {
            let Some(current) = spec.clone() else {
                mark(&status, |s| s.state = EngineState::Stopped).await;
                tokio::select! {
                    cmd = ctl.recv() => match cmd {
                        Some(Control::Load(s)) => { spec = Some(*s); attempt = 0; }
                        Some(Control::Restart) => {}
                        Some(Control::Stop) | None => stopping = true,
                    },
                    _ = tokio::time::sleep(interval) => {}
                }
                continue;
            };

            mark(&status, |s| {
                s.state = EngineState::Starting;
                s.model_id = Some(current.model.id.clone());
                s.model_name = Some(current.model.name.clone());
                s.quant = Some(current.plan.quant.clone());
                s.ctx = Some(current.plan.ctx);
            })
            .await;

            match try_spawn(&cfg, &hw, &current, engine_port).await {
                Ok(p) => {
                    generation += 1;
                    attempt = 0;
                    misses = 0;
                    let port = p.port;
                    let pid = p.pid;
                    let tail = p.log_tail(12);
                    // The engine may have clamped the context (llama.cpp caps `-c` at
                    // the model's training window). Report what it actually allocated,
                    // because every later decision — and the UI — trusts this number.
                    let actual_ctx = actual_context(port).await;
                    if let Some(actual) = actual_ctx {
                        if actual < current.plan.ctx {
                            tracing::warn!(
                                planned = current.plan.ctx,
                                actual,
                                "engine clamped the context below the plan"
                            );
                        }
                    }
                    mark(&status, |s| {
                        s.state = EngineState::Ready;
                        s.port = Some(port);
                        s.pid = Some(pid);
                        s.ctx = Some(actual_ctx.unwrap_or(current.plan.ctx));
                        s.kv = Some(current.plan.kv.as_str().to_string());
                        s.generation = generation;
                        s.restarts = 0;
                        s.last_error = None;
                        s.ready_since = Some(now_unix());
                        s.log_tail = tail;
                    })
                    .await;
                    let _ = events.send(Event::Ready { generation, port });
                    proc = Some(p);
                }
                Err(err) => {
                    attempt += 1;
                    let reason = err.to_string();
                    tracing::error!(attempt, reason, "llama-server failed to start");
                    let failed = attempt >= MAX_ATTEMPTS;
                    mark(&status, |s| {
                        s.state = if failed {
                            EngineState::Failed
                        } else {
                            EngineState::Restarting
                        };
                        s.restarts = attempt;
                        s.last_error = Some(reason.clone());
                    })
                    .await;
                    let _ = events.send(Event::Restarting {
                        attempt,
                        reason: reason.clone(),
                    });

                    if failed {
                        let _ = events.send(Event::Failed {
                            reason: reason.clone(),
                        });
                        // Wait for a human (Restart / Load) instead of spinning.
                        match ctl.recv().await {
                            Some(Control::Load(s)) => {
                                spec = Some(*s);
                                attempt = 0;
                            }
                            Some(Control::Restart) => attempt = 0,
                            Some(Control::Stop) | None => stopping = true,
                        }
                    } else {
                        tokio::time::sleep(Duration::from_millis(
                            cfg.backoff_for(attempt as usize - 1),
                        ))
                        .await;
                        // OOM at load: one rung down the ladder, not the same config again.
                        if matches!(err, EngineError::OutOfMemory(_)) {
                            if let Some(degraded) = degrade(&current, &cfg, &hw, &cat) {
                                tracing::warn!(
                                    from = current.plan.ctx,
                                    to = degraded.plan.ctx,
                                    "retrying engine with a smaller context after an OOM"
                                );
                                spec = Some(degraded);
                            }
                        }
                    }
                }
            }
            continue;
        }

        // ---- health -------------------------------------------------------
        let action = if let Some(p) = proc.as_mut() {
            if let Some(code) = p.try_exit_code() {
                HealthAction::Exited {
                    code,
                    detail: p.log_tail(10).join(" | "),
                    oom: p.looks_like_oom().is_some(),
                }
            } else if !probe_health(p.port).await {
                misses += 1;
                if misses >= MISS_LIMIT {
                    HealthAction::Hung
                } else {
                    HealthAction::Ok
                }
            } else {
                misses = 0;
                if p.uptime() > Duration::from_secs(90) {
                    attempt = 0;
                }
                HealthAction::Ok
            }
        } else {
            HealthAction::Ok
        };

        let lost: Option<String> = match action {
            HealthAction::Ok => None,
            HealthAction::Exited { code, detail, oom } => {
                let reason = action_label(detail, code);
                Some(if oom {
                    format!("engine ran out of memory ({reason})")
                } else {
                    reason
                })
            }
            HealthAction::Hung => Some("engine stopped answering /health".to_string()),
        };

        if let Some(reason) = lost {
            tracing::warn!(%reason, "engine lost; restarting from last known good config");
            if let Some(mut p) = proc.take() {
                p.kill().await;
            }
            misses = 0;
            attempt += 1;
            mark(&status, |s| {
                s.state = EngineState::Restarting;
                s.restarts = attempt;
                s.last_error = Some(reason.clone());
                s.pid = None;
                s.port = None;
            })
            .await;
            let _ = events.send(Event::Restarting { attempt, reason });
            tokio::time::sleep(Duration::from_millis(
                cfg.backoff_for(attempt.saturating_sub(1) as usize),
            ))
            .await;
        } else if let Some(p) = proc.as_ref() {
            let tail = p.log_tail(12);
            mark(&status, |s| {
                if s.state != EngineState::Ready {
                    s.state = EngineState::Ready;
                    s.ready_since = Some(now_unix());
                }
                s.log_tail = tail;
            })
            .await;
        }

        // ---- wait ---------------------------------------------------------
        tokio::select! {
            cmd = ctl.recv() => match cmd {
                Some(Control::Load(s)) => {
                    if let Some(mut p) = proc.take() { p.kill().await; }
                    spec = Some(*s);
                    attempt = 0;
                    misses = 0;
                }
                Some(Control::Restart) => {
                    if let Some(mut p) = proc.take() { p.kill().await; }
                    attempt = 0;
                    misses = 0;
                }
                Some(Control::Stop) | None => stopping = true,
            },
            _ = tokio::time::sleep(interval) => {}
        }
    }

    if let Some(mut p) = proc.take() {
        p.kill().await;
    }
    mark(&status, |s| {
        s.state = EngineState::Stopped;
        s.pid = None;
        s.port = None;
    })
    .await;
    let _ = events.send(Event::Stopped);
    tracing::info!("supervisor stopped");
}

fn action_label(detail: String, code: Option<i32>) -> String {
    if detail.is_empty() {
        format!("engine exited (code {code:?})")
    } else {
        format!("engine exited (code {code:?}): {detail}")
    }
}

async fn mark(status: &RwLock<EngineStatus>, f: impl FnOnce(&mut EngineStatus)) {
    let mut guard = status.write().await;
    f(&mut guard);
}

async fn try_spawn(
    cfg: &NexusConfig,
    hw: &HardwareInfo,
    spec: &LaunchSpec,
    port: u16,
) -> Result<EngineProcess> {
    if !spec.model_path.is_file() {
        return Err(EngineError::Other(format!(
            "model file is missing: {}",
            spec.model_path.display()
        )));
    }
    let binary = resolve_binary(cfg.llama_server.as_deref())?;
    tracing::info!(binary = %binary.display(), "resolved llama-server binary");
    let args = build_args(&LaunchRequest {
        model: &spec.model,
        plan: &spec.plan,
        cfg,
        hw,
        model_path: spec.model_path.clone(),
        draft_path: spec.draft_path.clone(),
        port,
    });
    tracing::info!(cmd = %format_args(&args), "launching llama-server");

    let log_dir = nexus_core::paths::log_dir();
    let _ = nexus_core::paths::ensure_dir(&log_dir);
    let log_path = log_dir.join("engine.log");

    tracing::info!(cmd = %format_args(&args), "about to spawn llama-server");
    let mut proc = EngineProcess::spawn(&binary, &args, port, Some(&log_path)).await?;
    tracing::info!(
        pid = proc.pid,
        port = proc.port,
        "llama-server spawned, waiting for /health"
    );
    proc.wait_ready(STARTUP_TIMEOUT).await?;
    tracing::info!(port = proc.port, "llama-server is healthy");

    if spec.plan.disk_streaming && cfg.prefetch_enabled {
        spawn_background_warm(
            spec.model_path.clone(),
            cfg.prefetch_budget_mb.saturating_mul(1024 * 1024),
            2,
        );
    }
    Ok(proc)
}

/// Produce the next-launch fallback: same model and quant, half the context, until
/// the ladder runs out. `None` when nothing smaller is plannable.
pub fn degrade(
    spec: &LaunchSpec,
    cfg: &NexusConfig,
    hw: &HardwareInfo,
    cat: &Catalog,
) -> Option<LaunchSpec> {
    let model = cat.get(&spec.model.id)?;
    let mut ctx = spec.plan.ctx;
    while ctx > 8_192 {
        ctx /= 2;
        let mut req = PlanRequest::new(model.id.clone(), ctx);
        req.variant = Some(spec.plan.quant.clone());
        req.kv = spec.plan.kv;
        req.pinning = cfg.pinning;
        req.reserve_os_mb = cfg.reserve_os_mb;
        req.vram_reserve_mb = cfg.vram_reserve_mb;
        if let Ok(plan) = plan_model(hw, cat, &req) {
            if plan.ctx < spec.plan.ctx {
                return Some(LaunchSpec {
                    model: spec.model.clone(),
                    plan,
                    model_path: spec.model_path.clone(),
                    draft_path: spec.draft_path.clone(),
                });
            }
        }
    }
    None
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Timings for the UI's "engine recovered in Xs" line.
pub fn recovery_budget(cfg: &NexusConfig) -> Duration {
    let worst = cfg.backoff_for(MISS_LIMIT as usize);
    Duration::from_millis(worst + cfg.health_interval_ms * MISS_LIMIT as u64)
}

/// Kept public for the API's uptime display.
pub fn uptime_since(ready_since: Option<u64>) -> u64 {
    match ready_since {
        Some(t) => now_unix().saturating_sub(t),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::hardware::HardwareInfo;

    #[test]
    fn status_starts_stopped() {
        let s = EngineStatus::default();
        assert_eq!(s.state, EngineState::Stopped);
        assert_eq!(s.generation, 0);
        assert!(!s.is_ready());
    }

    #[test]
    fn backoff_ladder_is_used_in_order() {
        let cfg = NexusConfig::default();
        assert_eq!(recovery_budget(&cfg).as_millis(), 5_000 + 2 * 2_000);
        assert_eq!(cfg.backoff_for(0), 1_000);
        assert_eq!(cfg.backoff_for(3), 10_000);
    }

    #[test]
    fn degrade_steps_the_context_down() {
        let cat = Catalog::embedded().unwrap();
        let hw = HardwareInfo::reference_t0();
        let cfg = NexusConfig::default();
        let model = cat.get("gpt-oss-20b").unwrap();
        let plan = plan_model(&hw, &cat, &PlanRequest::new("gpt-oss-20b", 65_536)).unwrap();
        let spec = LaunchSpec {
            model: model.clone(),
            plan,
            model_path: "x.gguf".into(),
            draft_path: None,
        };
        let degraded = degrade(&spec, &cfg, &hw, &cat).expect("64K must degrade");
        assert!(degraded.plan.ctx < spec.plan.ctx);
        assert_eq!(degraded.plan.quant, spec.plan.quant);
    }

    #[test]
    fn event_serialises_for_the_ui() {
        let ev = Event::Restarting {
            attempt: 2,
            reason: "OOM".into(),
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains("\"event\":\"restarting\""));
    }

    #[test]
    fn uptime_handles_never_ready() {
        assert_eq!(uptime_since(None), 0);
        assert!(uptime_since(Some(0)) > 0);
    }
}
