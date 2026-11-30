use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("http error: {0}")]
    Http(String),

    #[error("no file in {repo} matches '{pattern}'")]
    NoMatch { repo: String, pattern: String },

    #[error("{repo} does not contain {path}")]
    NotFound { repo: String, path: String },

    #[error("download of {name} failed: {source}")]
    Io {
        name: String,
        #[source]
        source: std::io::Error,
    },

    #[error("checksum mismatch for {name}: expected {expected}, got {actual}")]
    Checksum {
        name: String,
        expected: String,
        actual: String,
    },

    #[error("{path} is not a usable GGUF: {reason}")]
    InvalidModel { path: PathBuf, reason: String },

    #[error("download cancelled")]
    Cancelled,

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, DownloadError>;

impl DownloadError {
    pub fn io(name: impl Into<String>, source: std::io::Error) -> Self {
        DownloadError::Io {
            name: name.into(),
            source,
        }
    }
}
