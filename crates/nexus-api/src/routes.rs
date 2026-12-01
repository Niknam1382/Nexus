//! HTTP surface: the OpenAI-compatible API on 11435 plus the Nexus control plane
//! the desktop UI uses (hardware, catalog, planning, engine, downloads, sessions).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, Method};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tower_http::cors::{Any, CorsLayer};

use nexus_core::config::NexusConfig;
use nexus_core::plan::{plan as plan_model, PlanRequest};
use nexus_engine::EngineStatus;

use crate::error::{ApiError, ApiResult};
use crate::proxy;
use crate::state::{AppState, LaunchOverrides};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(proxy::chat_completions))
        .route("/v1/hardware", get(hardware))
        .route("/v1/catalog", get(catalog))
        .route("/v1/plan", post(plan_handler))
        .route("/v1/recommend", get(recommend))
        .route("/v1/engine", get(engine_status))
        .route("/v1/engine/load", post(engine_load))
        .route("/v1/engine/restart", post(engine_restart))
        .route("/v1/engine/stop", post(engine_stop))
        .route("/v1/session", get(sessions))
        .route("/v1/session/{id}", get(session_get).delete(session_delete))
        .route("/v1/session/{id}/resume", post(session_resume))
        .route("/v1/models/local", get(local_models))
        .route("/v1/models/download", post(download))
        .route("/v1/models/downloads", get(downloads))
        .route("/v1/models/import", post(import))
        .route("/v1/system", get(system_info))
        .route("/v1/config", post(save_config))
        .layer(middleware::from_fn_with_state(state.clone(), auth))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------

async fn auth(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if req.method() == Method::OPTIONS || req.uri().path() == "/health" {
        return next.run(req).await;
    }
    let expected = state
        .cfg
        .api_key
        .as_ref()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty());
    let Some(expected) = expected else {
        return next.run(req).await;
    };

    let provided = bearer(req.headers()).or_else(|| {
        req.uri().query().and_then(|q| {
            q.split('&')
                .find_map(|pair| pair.strip_prefix("api_key="))
                .map(str::to_string)
        })
    });
    match provided {
        Some(value) if constant_time_eq(value.as_bytes(), expected.as_bytes()) => {
            next.run(req).await
        }
        _ => ApiError::Unauthorized(
            "missing or invalid API key: send 'Authorization: Bearer <key>'".into(),
        )
        .into_response(),
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|v| v.trim().to_string())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// Health / system
// ---------------------------------------------------------------------------

async fn health(State(state): State<AppState>) -> Json<Value> {
    let engine = state.supervisor.status().await;
    Json(json!({
        "status": if engine.is_ready() { "ok" } else { "degraded" },
        "version": nexus_core::VERSION,
        "tier": state.hw.tier.as_str(),
        "port": state.cfg.port,
        "engine": engine,
        "uptime_s": state.started.elapsed().as_secs(),
    }))
}

async fn system_info(State(state): State<AppState>) -> Json<Value> {
    let store = state.store.lock().await;
    Json(json!({
        "version": nexus_core::VERSION,
        "os": state.hw.os,
        "tier": state.hw.tier.as_str(),
        "bind": state.cfg.bind,
        "port": state.cfg.port,
        "engine_port": state.engine_port,
        "api_key_required": state.cfg.api_key.as_ref().map(|k| !k.is_empty()).unwrap_or(false),
        "models_dir": store.root,
        "data_dir": nexus_core::paths::data_dir(),
        "config": {
            "context": state.cfg.context,
            "kv": state.cfg.kv.as_str(),
            "speculative": state.cfg.speculative,
            "pinning": state.cfg.pinning.as_str(),
            "threads": state.cfg.threads,
            "flash_attention": state.cfg.flash_attention,
            "prefetch": state.cfg.prefetch_enabled,
            "hf_endpoint": state.cfg.hf_endpoint,
        },
        "base_url": format!("http://127.0.0.1:{}/v1", state.cfg.port),
    }))
}

/// The only settings the UI may write. Everything else in `NexusConfig` stays
/// under the user's direct control: a settings panel must not be able to repoint
/// the models directory or the bind address by accident.
const WRITABLE_CONFIG_KEYS: [&str; 10] = [
    "threads",
    "context",
    "kv",
    "speculative",
    "pinning",
    "flash_attention",
    "cache_reuse",
    "batch_size",
    "ubatch_size",
    "models_dir",
];

/// Persist a subset of `NexusConfig` to `config.json`.
///
/// The running process keeps its in-memory config, so the response says
/// `restart_required` and the UI tells the user to relaunch.
async fn save_config(
    State(state): State<AppState>,
    Json(patch): Json<Value>,
) -> ApiResult<Json<Value>> {
    let patch = patch
        .as_object()
        .ok_or_else(|| ApiError::BadRequest("expected a JSON object of settings".into()))?;

    // Round-trip through JSON so serde validates types exactly like a config file.
    let mut merged = serde_json::to_value(&*state.cfg)
        .map_err(|e| ApiError::Internal(format!("config is not serializable: {e}")))?;
    let obj = merged
        .as_object_mut()
        .ok_or_else(|| ApiError::Internal("config is not a JSON object".into()))?;

    let mut applied = Vec::new();
    for (key, value) in patch {
        if WRITABLE_CONFIG_KEYS.contains(&key.as_str()) {
            obj.insert(key.clone(), value.clone());
            applied.push(key.clone());
        }
    }
    if applied.is_empty() {
        return Err(ApiError::BadRequest(format!(
            "no writable keys in request; allowed: {}",
            WRITABLE_CONFIG_KEYS.join(", ")
        )));
    }

    let next: NexusConfig = serde_json::from_value(merged)
        .map_err(|e| ApiError::BadRequest(format!("invalid setting: {e}")))?;
    next.validate()
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let path = nexus_core::paths::config_path();
    next.save_to(&path)
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(json!({
        "saved": applied,
        "path": path,
        "restart_required": true,
    })))
}

async fn hardware(State(state): State<AppState>) -> Json<Value> {
    let hw = &state.hw;
    Json(json!({
        "cpu": hw.cpu_model,
        "physical_cores": hw.physical_cores,
        "logical_cores": hw.logical_cores,
        "ram_total_mb": hw.ram_total_mb,
        "ram_available_mb": hw.ram_available_mb,
        "ram_bandwidth_gbps": hw.ram_bandwidth_gbps,
        "gpu": hw.gpu,
        "disk": hw.disk,
        "tier": hw.tier.as_str(),
        "summary": hw.summary(),
        "warnings": hw.warnings,
    }))
}

// ---------------------------------------------------------------------------
// Models / catalog
// ---------------------------------------------------------------------------

async fn models(State(state): State<AppState>) -> Json<Value> {
    let engine = state.supervisor.status().await;
    let store = state.store.lock().await;
    let data: Vec<Value> = state
        .catalog
        .models
        .iter()
        .map(|m| {
            json!({
                "id": m.id,
                "object": "model",
                "created": 0,
                "owned_by": "nexus",
                "nexus": {
                    "loaded": engine.model_id.as_deref() == Some(m.id.as_str()),
                    "downloaded": store.any_for_model(&m.id).is_some(),
                    "arch": m.arch,
                    "total_params_b": m.total_params_b,
                    "active_params_b": m.active_params_b,
                    "native_ctx": m.native_ctx,
                    "recommended_for": m.recommended_for,
                    "summary": m.summary,
                    "variants": m.variants.iter().map(|v| json!({
                        "quant": v.quant,
                        "size_mb": v.size_mb,
                        "quality": v.quality,
                    })).collect::<Vec<_>>(),
                }
            })
        })
        .collect();
    Json(json!({"object": "list", "data": data}))
}

#[derive(Debug, Deserialize)]
struct CtxQuery {
    #[serde(default)]
    ctx: Option<u32>,
}

async fn catalog(State(state): State<AppState>, Query(q): Query<CtxQuery>) -> Json<Value> {
    let ctx = q.ctx.unwrap_or(state.cfg.context);
    let rec = nexus_core::plan::recommend(&state.hw, &state.catalog, ctx);
    Json(json!({
        "tier": state.hw.tier.as_str(),
        "requested_ctx": ctx,
        "best": rec.best,
        "models": state.catalog.models,
        "draft_models": state.catalog.draft_models,
        "recommendation": rec.choices,
    }))
}

async fn recommend(State(state): State<AppState>, Query(q): Query<CtxQuery>) -> Json<Value> {
    let ctx = q.ctx.unwrap_or(state.cfg.context);
    let rec = nexus_core::plan::recommend(&state.hw, &state.catalog, ctx);
    Json(json!(rec))
}

#[derive(Debug, Deserialize)]
struct PlanBody {
    model_id: String,
    #[serde(default)]
    ctx: Option<u32>,
    #[serde(default)]
    variant: Option<String>,
    #[serde(default)]
    kv: Option<nexus_core::catalog::KvType>,
    #[serde(default)]
    speculative: Option<bool>,
    #[serde(default)]
    pinning: Option<nexus_core::config::PinningAggressiveness>,
}

async fn plan_handler(
    State(state): State<AppState>,
    Json(body): Json<PlanBody>,
) -> ApiResult<Json<Value>> {
    let mut req = PlanRequest::new(body.model_id.clone(), body.ctx.unwrap_or(state.cfg.context));
    req.variant = body.variant;
    req.kv = body.kv.unwrap_or(state.cfg.kv);
    req.speculative = body.speculative.unwrap_or(state.cfg.speculative);
    req.pinning = body.pinning.unwrap_or(state.cfg.pinning);
    req.reserve_os_mb = state.cfg.reserve_os_mb;
    req.vram_reserve_mb = state.cfg.vram_reserve_mb;
    let plan = plan_model(&state.hw, &state.catalog, &req)?;
    Ok(Json(json!(plan)))
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

async fn engine_status(State(state): State<AppState>) -> Json<Value> {
    let status: EngineStatus = state.supervisor.status().await;
    Json(json!({
        "engine": status,
        "recovery_budget_ms": nexus_engine::supervisor::recovery_budget(&state.cfg).as_millis() as u64,
        "port": state.engine_port,
        "generation": status.generation,
    }))
}

#[derive(Debug, Deserialize)]
struct LoadBody {
    model_id: String,
    #[serde(default)]
    quant: Option<String>,
    #[serde(default)]
    ctx: Option<u32>,
    /// Settings-panel overrides, applied to this launch only (not persisted).
    #[serde(default)]
    kv: Option<nexus_core::catalog::KvType>,
    #[serde(default)]
    speculative: Option<bool>,
    #[serde(default)]
    pinning: Option<nexus_core::config::PinningAggressiveness>,
}

async fn engine_load(
    State(state): State<AppState>,
    Json(body): Json<LoadBody>,
) -> ApiResult<Json<Value>> {
    let spec = state
        .prepare_launch(
            &body.model_id,
            LaunchOverrides {
                quant: body.quant,
                ctx: body.ctx,
                kv: body.kv,
                speculative: body.speculative,
                pinning: body.pinning,
            },
        )
        .await?;
    let summary = json!({
        "model_id": spec.model.id,
        "quant": spec.plan.quant,
        "ctx": spec.plan.ctx,
        "ctx_requested": spec.plan.ctx_requested,
        "n_gpu_layers": spec.plan.n_gpu_layers,
        "n_cpu_moe": spec.plan.n_cpu_moe,
        "vram_mb": spec.plan.vram_mb,
        "ram_mb": spec.plan.ram_mb,
        "disk_streaming": spec.plan.disk_streaming,
        "estimated_tok_s": spec.plan.estimated_tok_s,
        "warnings": spec.plan.warnings,
        "path": spec.model_path,
    });
    state
        .supervisor
        .load(spec)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({"status": "loading", "plan": summary})))
}

async fn engine_restart(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .supervisor
        .restart()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({"status": "restarting"})))
}

async fn engine_stop(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .supervisor
        .stop()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({"status": "stopping"})))
}

// ---------------------------------------------------------------------------
// Sessions (Session Guard inspection / resume)
// ---------------------------------------------------------------------------

async fn sessions(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let list = state.sessions.list(50)?;
    Ok(Json(json!({ "sessions": list })))
}

async fn session_get(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let last = state.sessions.last_turn(&id)?;
    match last {
        None => Err(ApiError::NotFound(format!("no session '{id}'"))),
        Some(turn) => Ok(Json(json!({
            "session_id": turn.session_id,
            "model": turn.model,
            "created_at": turn.created_at,
            "status": turn.status,
            "messages": turn.messages,
            "assistant": turn.assistant,
        }))),
    }
}

async fn session_resume(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let messages = state.sessions.replay(&id, state.cfg.session_messages)?;
    if messages.is_empty() {
        return Err(ApiError::NotFound(format!("no session '{id}' to resume")));
    }
    let engine = state.supervisor.status().await;
    Ok(Json(json!({
        "session_id": id,
        "messages": messages,
        "engine_ready": engine.is_ready(),
        "model": engine.model_id,
        "generation": engine.generation,
        "instructions": "POST these messages to /v1/chat/completions to continue the conversation",
    })))
}

async fn session_delete(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let removed = state.sessions.delete(&id)?;
    Ok(Json(json!({"deleted": removed})))
}

// ---------------------------------------------------------------------------
// Local models, downloads, import
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct LocalModel {
    model_id: String,
    quant: String,
    file: String,
    size_bytes: u64,
    present: bool,
    imported: bool,
    source: String,
}

async fn local_models(State(state): State<AppState>) -> Json<Value> {
    let store = state.store.lock().await;
    let list: Vec<LocalModel> = store
        .manifest
        .entries
        .iter()
        .map(|e| LocalModel {
            model_id: e.model_id.clone(),
            quant: e.quant.clone(),
            file: e.file.clone(),
            size_bytes: e.size_bytes,
            present: e.exists(&store.root),
            imported: e.imported,
            source: e.source.clone(),
        })
        .collect();
    Json(json!({
        "models_dir": store.root,
        "models": list,
        "missing": store.manifest.missing(&store.root).len(),
    }))
}

#[derive(Debug, Deserialize)]
struct DownloadBody {
    model_id: String,
    #[serde(default)]
    quant: Option<String>,
}

async fn download(
    State(state): State<AppState>,
    Json(body): Json<DownloadBody>,
) -> ApiResult<Json<Value>> {
    let key = state.start_download(&body.model_id, body.quant).await?;
    Ok(Json(json!({"status": "queued", "key": key})))
}

async fn downloads(State(state): State<AppState>) -> Json<Value> {
    let live: Vec<nexus_download::Progress> = {
        let map = state.downloads.lock().await;
        map.values().cloned().collect()
    };
    let handled: std::collections::HashSet<String> = live.iter().map(|p| p.file.clone()).collect();
    let mut all = live;
    all.extend(
        external_partial_downloads(&state)
            .into_iter()
            .filter(|p| !handled.contains(&p.file)),
    );
    Json(json!({ "downloads": all }))
}

/// `.part` files on disk that no in-memory task owns.
///
/// They come from another process — `nexus download` in a terminal, or a server
/// that was restarted mid-download. Reporting them keeps the UI honest: a model
/// card must not offer "Download" for a file that is already 3 % on disk, and an
/// interrupted download becomes visible without anyone having to remember it.
fn external_partial_downloads(state: &AppState) -> Vec<nexus_download::Progress> {
    scan_partial_downloads(&state.cfg.models_dir, &state.catalog)
}

fn scan_partial_downloads(
    models_dir: &std::path::Path,
    catalog: &nexus_core::catalog::Catalog,
) -> Vec<nexus_download::Progress> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir(models_dir) else {
        return out;
    };
    for entry in dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_suffix(".part") else {
            continue;
        };
        let downloaded = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if downloaded == 0 {
            continue;
        }
        // A variant's `file_glob` alone is not enough: the 120B entry's glob
        // (`*MXFP4*.gguf`) also matches `gpt-oss-20b-MXFP4.gguf`. The model id
        // has to appear in the filename as well.
        let lowered = stem.to_ascii_lowercase();
        let Some((model_id, variant)) = catalog.models.iter().find_map(|m| {
            if !lowered.contains(&m.id.to_ascii_lowercase()) {
                return None;
            }
            m.variants
                .iter()
                .find(|v| nexus_download::glob_match(&v.file_glob, stem))
                .map(|v| (m.id.clone(), v))
        }) else {
            continue;
        };
        out.push(nexus_download::Progress {
            file: format!("{model_id}:{}", variant.quant),
            downloaded,
            total: Some(variant.size_mb * 1024 * 1024),
            bytes_per_sec: 0.0,
            state: nexus_download::DownloadState::Downloading,
            error: None,
        });
    }
    out
}

#[derive(Debug, Deserialize)]
struct ImportBody {
    path: String,
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    hash: bool,
}

async fn import(
    State(state): State<AppState>,
    Json(body): Json<ImportBody>,
) -> ApiResult<Json<Value>> {
    let store = state.store.clone();
    let catalog = state.catalog.clone();
    let src = std::path::PathBuf::from(&body.path);
    let hint = body.model_id.clone();
    let hash = body.hash;
    let root = store.lock().await.root.clone();
    let entry = tokio::task::spawn_blocking(move || {
        nexus_download::import_gguf(&src, &root, hint.as_deref(), Some(&catalog), hash)
    })
    .await
    .map_err(|e| ApiError::Internal(format!("import task failed: {e}")))?
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;

    {
        let mut guard = store.lock().await;
        guard.manifest.upsert(entry.clone());
        guard
            .save()
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    Ok(Json(json!({"status": "imported", "model": entry})))
}

/// Convenience alias used by tests and the CLI status line.
pub async fn is_ready(state: &AppState) -> bool {
    state.supervisor.status().await.is_ready()
}

/// Cancellation token helper for the CLI's Ctrl-C path.
pub fn cancellation_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let clone = flag.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            clone.store(true, Ordering::SeqCst);
        }
    });
    flag
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_compare_is_correct() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secre"));
    }

    #[test]
    fn bearer_extraction_requires_the_prefix() {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer abc".parse().unwrap());
        assert_eq!(bearer(&headers).as_deref(), Some("abc"));
        headers.insert(header::AUTHORIZATION, "abc".parse().unwrap());
        assert!(bearer(&headers).is_none());
    }

    #[test]
    fn a_part_file_from_another_process_is_reported_as_a_download() {
        let dir = std::env::temp_dir().join(format!("nexus-partials-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gpt-oss-20b-MXFP4.gguf.part"), vec![0u8; 4096]).unwrap();
        std::fs::write(dir.join("gpt-oss-120b-MXFP4.gguf.part"), vec![0u8; 8192]).unwrap();
        // Unrelated files, and an empty .part, are not downloads.
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("Qwen3-4B-Q4_K_M.gguf.part"), b"").unwrap();

        let catalog = nexus_core::catalog::Catalog::load_effective();
        let found = scan_partial_downloads(&dir, &catalog);

        assert_eq!(found.len(), 2, "the two gpt-oss .part files have bytes");
        let mut keys: Vec<&str> = found.iter().map(|p| p.file.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["gpt-oss-120b:MXFP4", "gpt-oss-20b:MXFP4"]);
        let p = found
            .iter()
            .find(|p| p.file == "gpt-oss-20b:MXFP4")
            .unwrap();
        // The key must look like a live task's key, or the UI cannot match it
        // back to the model card.
        assert_eq!(p.file, "gpt-oss-20b:MXFP4");
        assert_eq!(p.downloaded, 4096);
        let spec = catalog
            .models
            .iter()
            .find(|m| m.id == "gpt-oss-20b")
            .unwrap();
        let variant = spec.variants.iter().find(|v| v.quant == "MXFP4").unwrap();
        assert_eq!(p.total, Some(variant.size_mb * 1024 * 1024));
        assert!(matches!(
            p.state,
            nexus_download::DownloadState::Downloading
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
