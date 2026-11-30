use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("llama-server binary not found. Set NEXUS_LLAMA_SERVER, install it on PATH, or use the in-app downloader. Looked in: {searched}")]
    BinaryNotFound { searched: String },

    #[error("failed to start llama-server ({path}): {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("llama-server exited during startup (code {code:?}): {detail}")]
    StartupExit { code: Option<i32>, detail: String },

    #[error("llama-server did not become healthy within {secs}s: {detail}")]
    StartupTimeout { secs: u64, detail: String },

    #[error("llama-server reported out of memory: {0}")]
    OutOfMemory(String),

    #[error("engine is not running")]
    NotRunning,

    #[error("health check failed: {0}")]
    Health(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;
