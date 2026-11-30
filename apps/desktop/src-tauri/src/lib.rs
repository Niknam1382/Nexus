//! Desktop shell.
//!
//! The window is a thin client: everything real lives in the `nexus` binary
//! (`nexus serve`). This crate's only jobs are to start that process if nothing is
//! already listening on the API port, and to kill it when the window closes.

use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use tauri::Manager;

const DEFAULT_API_PORT: u16 = 11435;

/// Handle to the backend child so the window can take it down with it.
struct Backend(Mutex<Option<Child>>);

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let child = spawn_backend(app);
            app.manage(Backend(Mutex::new(child)));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build the Nexus window")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                shutdown(app);
            }
        });
}

fn shutdown(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<Backend>() else {
        return;
    };
    let Ok(mut guard) = state.0.lock() else {
        return;
    };
    if let Some(mut child) = guard.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn api_port() -> u16 {
    std::env::var("NEXUS_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_API_PORT)
}

/// Spawn `nexus serve` unless something already answers on the API port (an
/// already-running backend, or a user-managed one).
fn spawn_backend(app: &tauri::App) -> Option<Child> {
    if std::env::var("NEXUS_NO_BACKEND").is_ok() {
        return None;
    }
    let port = api_port();
    if port_open(port) {
        return None;
    }

    let binary = find_backend(app);
    let mut cmd = Command::new(&binary);
    cmd.arg("serve")
        .env("NEXUS_PORT", port.to_string())
        .stdin(Stdio::null());

    if let Some(path) = log_file() {
        if let Ok(file) = std::fs::File::create(&path) {
            if let Ok(err) = file.try_clone() {
                cmd.stdout(Stdio::from(file)).stderr(Stdio::from(err));
            }
        }
    }

    match cmd.spawn() {
        Ok(child) => Some(child),
        Err(_) => {
            // The window still opens; the UI explains that the backend is missing.
            None
        }
    }
}

fn port_open(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
}

/// Where the `nexus` binary might be. Bundled installs put it next to the app
/// executable (Tauri's resource dir); a source checkout has it under `target/`.
fn find_backend(app: &tauri::App) -> PathBuf {
    let name = if cfg!(windows) { "nexus.exe" } else { "nexus" };
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(explicit) = std::env::var("NEXUS_BIN") {
        candidates.push(PathBuf::from(explicit));
    }
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.join(name));
        candidates.push(dir.join("bin").join(name));
        candidates.push(dir.join("binaries").join(name));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
            candidates.push(dir.join("bin").join(name));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(4) {
            candidates.push(ancestor.join("target").join("release").join(name));
            candidates.push(ancestor.join("target").join("debug").join(name));
        }
    }

    candidates
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

fn log_file() -> Option<PathBuf> {
    let dir = data_dir().join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("desktop-backend.log"))
}

fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("NEXUS_DATA_DIR") {
        return PathBuf::from(dir);
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("Nexus");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("nexus");
    }
    if let Ok(home) = std::env::var("HOME") {
        return Path::new(&home).join(".local/share/nexus");
    }
    std::env::temp_dir()
}
