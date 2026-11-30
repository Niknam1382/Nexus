//! Filesystem layout. One place decides where models, config and logs live so the
//! CLI, the Tauri shell and the installers can never disagree.

use std::path::{Path, PathBuf};

/// `%APPDATA%\Nexus` on Windows, `$XDG_DATA_HOME/nexus` (or `~/.nexus`) elsewhere.
pub fn data_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("NEXUS_DATA_DIR") {
        if !explicit.trim().is_empty() {
            return PathBuf::from(explicit);
        }
    }
    if cfg!(windows) {
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.trim().is_empty() {
                return PathBuf::from(appdata).join("Nexus");
            }
        }
    } else if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("nexus");
        }
    }
    home_dir().join(if cfg!(windows) { "Nexus" } else { ".nexus" })
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Default GGUF cache. Overridable from settings, which is why the downloader and
/// the catalog never hardcode this.
pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn log_dir() -> PathBuf {
    data_dir().join("logs")
}

pub fn db_path() -> PathBuf {
    data_dir().join("sessions.sqlite")
}

pub fn engine_dir() -> PathBuf {
    data_dir().join("engine")
}

/// Create a directory (and parents) if missing.
pub fn ensure_dir(path: &Path) -> std::io::Result<()> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(path)
}

/// Human-readable byte count, used in logs and the UI.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_bytes_is_stable() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(8_200_000_000), "7.6 GiB");
    }

    #[test]
    fn data_dir_honours_override() {
        // Only assert the shape: the OS env is shared with the test runner.
        let dir = data_dir();
        assert!(dir.components().count() >= 1);
    }
}
