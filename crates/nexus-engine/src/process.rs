//! llama-server process lifecycle: resolve the binary, spawn it, watch its output,
//! and wait for `/health`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

use crate::error::{EngineError, Result};
use nexus_core::paths;

const LOG_RING: usize = 400;
const OOM_MARKERS: [&str; 8] = [
    "out of memory",
    "outofmemory",
    "failed to allocate",
    "cuda error: out of memory",
    "ggml_backend_alloc",
    "alloc_buffer",
    "insufficient memory",
    "error: failed to load model",
];

/// Locate `llama-server`.
///
/// Order: explicit config path, `NEXUS_LLAMA_SERVER`, the managed engine dir next
/// to the user data, next to the running executable (installer layout), then PATH.
pub fn resolve_binary(explicit: Option<&Path>) -> Result<PathBuf> {
    let name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let mut searched: Vec<String> = Vec::new();

    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        searched.push(path.display().to_string());
    }

    if let Some(env_path) = std::env::var_os("NEXUS_LLAMA_SERVER") {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Ok(p);
        }
        searched.push(p.display().to_string());
    }

    let managed = paths::engine_dir().join(name);
    if managed.is_file() {
        return Ok(managed);
    }
    searched.push(managed.display().to_string());

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for candidate in [dir.join(name), dir.join("llama.cpp").join(name)] {
                if candidate.is_file() {
                    return Ok(candidate);
                }
                searched.push(candidate.display().to_string());
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    searched.push(format!("every entry of PATH ({name})"));

    Err(EngineError::BinaryNotFound {
        searched: searched.join(", "),
    })
}

/// A running llama-server.
pub struct EngineProcess {
    child: Child,
    pub pid: u32,
    pub port: u16,
    log: Arc<Mutex<VecDeque<String>>>,
    pub started: Instant,
}

impl EngineProcess {
    pub async fn spawn(
        binary: &Path,
        args: &[String],
        port: u16,
        log_path: Option<&Path>,
    ) -> Result<Self> {
        tracing::info!(binary = %binary.display(), "EngineProcess::spawn called");
        let mut cmd = build_command(binary);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        tracing::info!("calling cmd.spawn()...");
        let mut child = cmd.spawn().map_err(|source| EngineError::Spawn {
            path: binary.to_path_buf(),
            source,
        })?;
        tracing::info!(pid = child.id(), "cmd.spawn() succeeded");
        let pid = child.id().unwrap_or(0);
        let log: Arc<Mutex<VecDeque<String>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(LOG_RING)));

        if let Some(stdout) = child.stdout.take() {
            spawn_log_reader(stdout, log.clone(), log_path.map(Path::to_path_buf));
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_log_reader(stderr, log.clone(), None);
        }

        tracing::info!(pid = pid, port = port, "llama-server spawned");
        Ok(EngineProcess {
            child,
            pid,
            port,
            log,
            started: Instant::now(),
        })
    }

    /// Non-blocking: did the child exit?
    pub fn try_exit_code(&mut self) -> Option<Option<i32>> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(status.code()),
            Ok(None) => None,
            Err(_) => Some(None),
        }
    }

    pub fn log_tail(&self, n: usize) -> Vec<String> {
        let ring = self.log.lock().expect("log ring poisoned");
        ring.iter().rev().take(n).rev().cloned().collect::<Vec<_>>()
    }

    /// Why the engine died, in the terms a user can act on.
    ///
    /// llama.cpp prints a lot of INFO lines before it fails, so a plain tail can
    /// report something useless ("common_params_print_info: verbosity") and hide the
    /// real cause. Prefer the lines that actually say something went wrong.
    pub fn failure_detail(&self) -> String {
        let ring = self.log.lock().expect("log ring poisoned");
        let errors: Vec<String> = ring
            .iter()
            .filter(|line| is_error_line(line))
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .cloned()
            .collect();
        if !errors.is_empty() {
            return errors.join(" | ");
        }
        ring.iter()
            .rev()
            .take(14)
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join(" | ")
    }

    pub fn looks_like_oom(&self) -> Option<String> {
        let ring = self.log.lock().expect("log ring poisoned");
        for line in ring.iter() {
            if oom_marker(line) {
                return Some(line.clone());
            }
        }
        None
    }

    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// Poll `/health` until the engine answers 2xx or the timeout expires.
    pub async fn wait_ready(&mut self, timeout: Duration) -> Result<()> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(1_200))
            .build()
            .map_err(|e| EngineError::Health(e.to_string()))?;
        let url = format!("http://127.0.0.1:{}/health", self.port);
        let deadline = Instant::now() + timeout;

        loop {
            if let Some(code) = self.try_exit_code() {
                // Give the log readers a moment to drain the pipe: the error that
                // explains the exit is usually the last thing written.
                tokio::time::sleep(Duration::from_millis(150)).await;
                let detail = self.failure_detail();
                if let Some(oom) = self.looks_like_oom() {
                    return Err(EngineError::OutOfMemory(oom));
                }
                return Err(EngineError::StartupExit { code, detail });
            }
            if let Ok(resp) = client.get(&url).send().await {
                if resp.status().is_success() {
                    tracing::info!(port = self.port, "llama-server is healthy");
                    return Ok(());
                }
            }
            if Instant::now() >= deadline {
                let detail = self.failure_detail();
                if let Some(oom) = self.looks_like_oom() {
                    return Err(EngineError::OutOfMemory(oom));
                }
                return Err(EngineError::StartupTimeout {
                    secs: timeout.as_secs(),
                    detail,
                });
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    /// Terminate the engine and reap it. Safe to call twice.
    pub async fn kill(&mut self) {
        let _ = self.child.start_kill();
        if tokio::time::timeout(Duration::from_secs(5), self.child.wait())
            .await
            .is_err()
        {
            tracing::warn!(
                pid = self.pid,
                "llama-server did not exit after SIGKILL window"
            );
        }
    }
}

impl Drop for EngineProcess {
    fn drop(&mut self) {
        // A dropped handle must never leave a model loaded: that is how a laptop
        // ends up with 8 GB of memory pinned by an orphan and nothing to show for it.
        let _ = self.child.start_kill();
        let _ = self.child.try_wait();
    }
}

pub fn oom_marker(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    OOM_MARKERS.iter().any(|m| lower.contains(m))
}

/// True for a llama.cpp line that reports a failure.
///
/// Its log format is `0.00.071.481 E llama_init_from_model: …` for errors, against
/// `… I …` / `… W …` for noise, and argparse failures arrive as plain
/// `error: invalid argument: --mmap`.
pub fn is_error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    line.split_whitespace().nth(1) == Some("E")
        || lower.contains("error:")
        || lower.contains("failed")
        || oom_marker(&lower)
}

/// The context length the engine actually gave a request slot.
///
/// llama.cpp silently clamps `-c` to the model's training window (it only says so
/// in its log), so the plan's context is a request, not a fact. `/props` is the
/// fact. Verified against build 12870: a 128-token training window with `-c 2048`
/// runs with `n_ctx: 128` per slot.
pub async fn actual_context(port: u16) -> Option<u32> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1_500))
        .build()
        .ok()?;
    let body = client
        .get(format!("http://127.0.0.1:{port}/props"))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    parse_props_ctx(&body)
}

/// Pull `default_generation_settings.n_ctx` out of a `/props` response.
pub fn parse_props_ctx(body: &str) -> Option<u32> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let n = v
        .get("default_generation_settings")?
        .get("n_ctx")?
        .as_u64()?;
    u32::try_from(n).ok().filter(|n| *n > 0)
}

/// Probe an already-running engine (used by `nexus doctor` and the API).
pub async fn probe_health(port: u16) -> bool {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_millis(900))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    match client
        .get(format!("http://127.0.0.1:{port}/health"))
        .send()
        .await
    {
        Ok(resp) => resp.status().is_success(),
        Err(_) => false,
    }
}

fn build_command(binary: &Path) -> Command {
    // Linux: pin to the fastest cores. llama.cpp's expert compute is bandwidth
    // bound, and migrating between P- and E-cores mid-generation wrecks p99 latency.
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(list) = p_core_list() {
            if let Ok(taskset) = which("taskset") {
                let mut cmd = Command::new(taskset);
                cmd.arg("-c").arg(list).arg(binary);
                return cmd;
            }
        }
    }
    Command::new(binary)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn which(name: &str) -> std::result::Result<PathBuf, ()> {
    let path_var = std::env::var_os("PATH").ok_or(())?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(())
}

/// CPU list of the fastest frequency tier (P-cores on hybrid Intel/AMD parts).
#[cfg(all(unix, not(target_os = "macos")))]
fn p_core_list() -> Option<String> {
    let mut freqs: Vec<(u32, u32)> = Vec::new();
    let entries = std::fs::read_dir("/sys/devices/system/cpu").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(idx) = name.strip_prefix("cpu").and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let freq_path = entry.path().join("cpufreq/cpuinfo_max_freq");
        if let Ok(raw) = std::fs::read_to_string(freq_path) {
            if let Ok(khz) = raw.trim().parse::<u32>() {
                freqs.push((idx, khz));
            }
        }
    }
    if freqs.is_empty() {
        return None;
    }
    let max = freqs.iter().map(|(_, f)| *f).max()?;
    if max == 0 {
        return None;
    }
    let threshold = (max as f64 * 0.92) as u32;
    let mut cores: Vec<u32> = freqs
        .iter()
        .filter(|(_, f)| *f >= threshold)
        .map(|(i, _)| *i)
        .collect();
    cores.sort_unstable();
    if cores.is_empty() || cores.len() == freqs.len() {
        // Homogeneous CPU: let the scheduler decide.
        return None;
    }
    Some(
        cores
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(","),
    )
}

fn spawn_log_reader<R>(stream: R, ring: Arc<Mutex<VecDeque<String>>>, file: Option<PathBuf>)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        let mut sink = match file {
            Some(path) => tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .await
                .ok(),
            None => None,
        };
        while let Ok(Some(line)) = lines.next_line().await {
            {
                let mut guard = ring.lock().expect("log ring poisoned");
                if guard.len() == LOG_RING {
                    guard.pop_front();
                }
                guard.push_back(line.clone());
            }
            if let Some(f) = sink.as_mut() {
                let _ = f.write_all(format!("{line}\n").as_bytes()).await;
            }
            if oom_marker(&line) {
                tracing::warn!(line = %line, "engine reported memory pressure");
            } else {
                tracing::debug!(line = %line, "llama-server");
            }
        }
        if let Some(mut f) = sink {
            let _ = f.flush().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oom_markers_cover_real_world_messages() {
        assert!(oom_marker(
            "ggml_backend_cuda_buffer_type_alloc_buffer: allocating 4096 MiB failed"
        ));
        assert!(oom_marker("CUDA error: out of memory"));
        assert!(oom_marker("llama_model_load: insufficient memory"));
        assert!(!oom_marker("llama_model_loader: loaded meta data"));
    }

    #[test]
    fn props_ctx_is_read_from_the_engine() {
        assert_eq!(
            parse_props_ctx(r#"{"default_generation_settings":{"n_ctx":128},"total_slots":1}"#),
            Some(128)
        );
        assert_eq!(parse_props_ctx("{}"), None);
        assert_eq!(
            parse_props_ctx(r#"{"default_generation_settings":{"n_ctx":0}}"#),
            None,
            "zero means the engine is not ready to answer; not a context"
        );
    }

    #[test]
    fn error_lines_win_over_info_noise() {
        assert!(is_error_line(
            "0.00.071.481 E llama_init_from_model: K cache type q8_0 with block size 32 does not divide n_embd_head_k=48"
        ));
        assert!(is_error_line("error: invalid argument: --mmap"));
        assert!(is_error_line(
            "srv    load_model: failed to create_context with model"
        ));
        assert!(!is_error_line(
            "0.00.028.221 I cmn  common_param: common_params_print_info: verbosity"
        ));
        assert!(!is_error_line("0.00.100.000 W srv  some benign warning"));
    }

    #[test]
    fn explicit_binary_path_is_used() {
        let dir = std::env::temp_dir().join(format!("nexus-bin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = if cfg!(windows) {
            "llama-server.exe"
        } else {
            "llama-server"
        };
        let path = dir.join(name);
        std::fs::write(&path, b"#!/bin/sh\nexit 0\n").unwrap();
        let resolved = resolve_binary(Some(&path)).unwrap();
        assert_eq!(resolved, path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_binary_has_an_actionable_error() {
        let err = resolve_binary(Some(Path::new("/definitely/not/here/llama-server"))).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("NEXUS_LLAMA_SERVER"), "got: {msg}");
    }
}
