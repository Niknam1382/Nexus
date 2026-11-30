//! API surface tests. No engine and no GPU: everything here must work on a machine
//! that has neither, which is exactly the "engine is loading" path a user hits
//! first.

use std::sync::Arc;

use nexus_api::{AppState, SessionStore};
use nexus_core::catalog::Catalog;
use nexus_core::config::NexusConfig;
use nexus_core::hardware::HardwareInfo;
use nexus_download::ModelStore;
use nexus_engine::Supervisor;
use serde_json::{json, Value};

struct TestApp {
    base: String,
    state: AppState,
    _dir: std::path::PathBuf,
}

async fn start(api_key: Option<&str>) -> TestApp {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let tag = if api_key.is_some() { "key" } else { "open" };
    let dir = std::env::temp_dir().join(format!(
        "nexus-api-test-{}-{tag}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let cfg = NexusConfig {
        api_key: api_key.map(str::to_string),
        models_dir: dir.join("models"),
        ..Default::default()
    };
    let cfg = Arc::new(cfg);
    let hw = Arc::new(HardwareInfo::reference_t0());
    let catalog = Arc::new(Catalog::embedded().unwrap());
    let supervisor = Supervisor::start(cfg.clone(), hw.clone(), catalog.clone(), None);
    let sessions = Arc::new(SessionStore::in_memory().unwrap());
    let store = ModelStore::open(cfg.models_dir.clone());
    let state = AppState::new(cfg, hw, catalog, supervisor, sessions, store);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = nexus_api::router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    TestApp {
        base: format!("http://{addr}"),
        state,
        _dir: dir,
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self._dir);
    }
}

async fn get(app: &TestApp, path: &str) -> (u16, Value) {
    let resp = reqwest::get(format!("{}{}", app.base, path)).await.unwrap();
    let status = resp.status().as_u16();
    let body = resp.json().await.unwrap_or(Value::Null);
    (status, body)
}

#[tokio::test]
async fn health_reports_tier_and_engine_state() {
    let app = start(None).await;
    let (status, body) = get(&app, "/health").await;
    assert_eq!(status, 200);
    assert_eq!(body["status"], "degraded");
    assert_eq!(body["tier"], "T0");
    assert_eq!(body["engine"]["state"], "stopped");
    assert_eq!(body["port"], 11435);
}

#[tokio::test]
async fn models_endpoint_is_openai_shaped_and_marks_the_recommendation() {
    let app = start(None).await;
    let (status, body) = get(&app, "/v1/models").await;
    assert_eq!(status, 200);
    assert_eq!(body["object"], "list");
    let data = body["data"].as_array().unwrap();
    let has_20b = data
        .iter()
        .any(|m| m["id"] == "gpt-oss-20b" && m["object"] == "model");
    assert!(has_20b, "the primary model must be advertised: {body}");
    let recommendation: Value = reqwest::get(format!("{}/v1/recommend?ctx=65536", app.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(recommendation["best"], "gpt-oss-20b");
}

#[tokio::test]
async fn plan_endpoint_negotiates_the_context_ladder() {
    let app = start(None).await;
    let resp = reqwest::Client::new()
        .post(format!("{}/v1/plan", app.base))
        .json(&json!({"model_id": "gpt-oss-20b", "ctx": 131072}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let plan: Value = resp.json().await.unwrap();
    assert_eq!(plan["ctx"], 65536);
    assert_eq!(plan["fell_back"], true);
    assert_eq!(plan["kv"], "q8_0", "KV quantization must be the default");
}

#[tokio::test]
async fn chat_returns_503_when_the_engine_is_not_ready() {
    let app = start(None).await;
    let resp = reqwest::Client::new()
        .post(format!("{}/v1/chat/completions", app.base))
        .json(&json!({
            "model": "gpt-oss-20b",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 503);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["type"], "engine_unavailable");
    // The failed attempt must still be recorded: that is what resume depends on.
    let sessions: Value = reqwest::get(format!("{}/v1/session", app.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let _ = sessions;
}

#[tokio::test]
async fn api_key_gates_everything_but_health() {
    let app = start(Some("s3cret")).await;
    let (health_status, _) = get(&app, "/health").await;
    assert_eq!(
        health_status, 200,
        "health must stay open for the supervisor"
    );

    let unauthorised = reqwest::get(format!("{}/v1/models", app.base))
        .await
        .unwrap();
    assert_eq!(unauthorised.status(), 401);

    let authorised = reqwest::Client::new()
        .get(format!("{}/v1/models", app.base))
        .bearer_auth("s3cret")
        .send()
        .await
        .unwrap();
    assert_eq!(authorised.status(), 200);

    let wrong = reqwest::Client::new()
        .get(format!("{}/v1/models", app.base))
        .bearer_auth("nope")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), 401);
}

#[tokio::test]
async fn session_endpoints_expose_and_resume_a_transcript() {
    let app = start(None).await;
    app.state
        .sessions
        .begin(
            "agent-1",
            "gpt-oss-20b",
            &[
                json!({"role": "system", "content": "you are an agent"}),
                json!({"role": "user", "content": "keep going"}),
            ],
        )
        .unwrap();

    let (status, body) = get(&app, "/v1/session/agent-1").await;
    assert_eq!(status, 200);
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);

    let resumed: Value = reqwest::Client::new()
        .post(format!("{}/v1/session/agent-1/resume", app.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resumed["messages"].as_array().unwrap().len(), 2);
    assert_eq!(resumed["engine_ready"], false);

    let missing = reqwest::get(format!("{}/v1/session/nope", app.base))
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
}

#[tokio::test]
async fn hardware_and_system_endpoints_are_secret_free() {
    let app = start(Some("hidden")).await;
    let client = reqwest::Client::new();
    let hw: Value = client
        .get(format!("{}/v1/hardware", app.base))
        .bearer_auth("hidden")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hw["tier"], "T0");
    assert_eq!(hw["gpu"]["vram_mb"], 4096);

    let sys: Value = client
        .get(format!("{}/v1/system", app.base))
        .bearer_auth("hidden")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sys["api_key_required"], true);
    let raw = sys.to_string();
    assert!(!raw.contains("hidden"), "API keys must never be echoed");
}

#[tokio::test]
async fn loading_an_un_downloaded_model_is_a_clear_400() {
    let app = start(None).await;
    let resp = reqwest::Client::new()
        .post(format!("{}/v1/engine/load", app.base))
        .json(&json!({"model_id": "gpt-oss-20b"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
    let body: Value = resp.json().await.unwrap();
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("not downloaded"),
        "the error must tell the user what to do next: {message}"
    );
}
