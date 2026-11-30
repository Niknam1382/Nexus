use std::path::PathBuf;

/// Errors from the core crate. Every variant carries enough context to be logged
/// as-is; callers must never have to guess which model or path failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("model '{0}' is not in the catalog")]
    UnknownModel(String),

    #[error("model '{model}' has no quantization '{quant}'")]
    UnknownVariant { model: String, quant: String },

    #[error("model '{model}' cannot run on this machine at any context size: {reason}")]
    NoViablePlan { model: String, reason: String },

    #[error("model '{model}' does not support {ctx} tokens (native limit {native})")]
    ContextTooLarge {
        model: String,
        ctx: u32,
        native: u32,
    },

    #[error("catalog is invalid: {0}")]
    InvalidCatalog(String),

    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("configuration error: {0}")]
    Config(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io {
            path: path.into(),
            source,
        }
    }

    pub fn json(path: impl Into<PathBuf>, source: serde_json::Error) -> Self {
        Error::Json {
            path: path.into(),
            source,
        }
    }
}
