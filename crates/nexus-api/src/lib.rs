//! The Nexus API: OpenAI-compatible proxy plus the control plane for the UI.

pub mod error;
pub mod proxy;
pub mod routes;
pub mod session;
pub mod state;

pub use error::{ApiError, ApiResult};
pub use routes::router;
pub use session::{SessionStore, Turn};
pub use state::AppState;

/// Bind and serve until the process is stopped.
pub async fn serve(state: AppState) -> std::io::Result<()> {
    let addr = format!("{}:{}", state.cfg.bind, state.cfg.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(
        %addr,
        tier = state.hw.tier.as_str(),
        "Nexus API listening (OpenAI-compatible: http://127.0.0.1:{}/v1)",
        state.cfg.port
    );
    axum::serve(listener, router(state)).await
}
