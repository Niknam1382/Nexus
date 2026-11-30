//! Resumable, checksummed GGUF downloads.
//!
//! A stopped download must never cost more than the bytes already on disk, so the
//! partial file (`.part`) is the source of truth and every attempt is a `Range`
//! request from its current length. If the server ignores the range we truncate and
//! start over rather than producing a corrupt model.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::error::{DownloadError, Result};
use crate::hf::ResolvedFile;

const PROGRESS_EVERY: Duration = Duration::from_millis(250);
const FLUSH_EVERY: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    Queued,
    Downloading,
    Verifying,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub file: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub bytes_per_sec: f64,
    pub state: DownloadState,
    pub error: Option<String>,
}

impl Progress {
    pub fn new(file: impl Into<String>, total: Option<u64>) -> Self {
        Progress {
            file: file.into(),
            downloaded: 0,
            total,
            bytes_per_sec: 0.0,
            state: DownloadState::Queued,
            error: None,
        }
    }

    pub fn fraction(&self) -> Option<f32> {
        match self.total {
            Some(t) if t > 0 => Some((self.downloaded as f32 / t as f32).clamp(0.0, 1.0)),
            _ => None,
        }
    }
}

pub type ProgressSender = tokio::sync::watch::Sender<Progress>;

pub fn progress_channel(file: impl Into<String>, total: Option<u64>) -> (ProgressSender, Progress) {
    let initial = Progress::new(file, total);
    // Receivers attach later (the UI subscribes after the download is queued); the
    // watch channel keeps the latest value either way.
    let (tx, _rx) = tokio::sync::watch::channel(initial.clone());
    (tx, initial)
}

/// Download `file` to `dest`, resuming from `<dest>.part` when present.
pub async fn download(
    client: reqwest::Client,
    file: ResolvedFile,
    dest: PathBuf,
    cancel: Arc<AtomicBool>,
    progress: ProgressSender,
) -> Result<PathBuf> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| DownloadError::io(parent.display().to_string(), e))?;
    }
    if let Ok(meta) = std::fs::metadata(&dest) {
        if file.size == 0 || meta.len() == file.size {
            send(&progress, |p| p.state = DownloadState::Done);
            return Ok(dest);
        }
    }

    let part = part_path(&dest);
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if file.size > 0 && have > file.size {
        // A .part larger than the file means a different revision: start clean.
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    send(&progress, |p| {
        p.downloaded = have;
        p.state = DownloadState::Downloading;
    });

    let mut req = client.get(&file.url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| DownloadError::Http(format!("{}: {e}", file.url)))?;

    let status = resp.status();
    let mut append = have > 0;
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        // Server says there is nothing after `have`: the partial file is complete.
        let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if file.size == 0 || got == file.size {
            std::fs::rename(&part, &dest)
                .map_err(|e| DownloadError::io(dest.display().to_string(), e))?;
            finish(&client, &file, &dest, false, &progress).await?;
            return Ok(dest);
        }
        let _ = std::fs::remove_file(&part);
        return Err(DownloadError::Http(format!(
            "{status} for {} at byte {have}",
            file.path
        )));
    }
    if !status.is_success() {
        return Err(DownloadError::Http(format!(
            "{} returned {status}",
            file.url
        )));
    }
    if status == reqwest::StatusCode::OK && have > 0 {
        // Range ignored: the body is the whole file.
        tracing::warn!(file = %file.path, "server ignored Range; restarting download");
        append = false;
        have = 0;
        let _ = std::fs::remove_file(&part);
    }

    let total = if file.size > 0 {
        Some(file.size)
    } else {
        resp.content_length().map(|len| len + have)
    };
    send(&progress, |p| p.total = total);

    let mut out = if append {
        tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part)
            .await
            .map_err(|e| DownloadError::io(part.display().to_string(), e))?
    } else {
        tokio::fs::File::create(&part)
            .await
            .map_err(|e| DownloadError::io(part.display().to_string(), e))?
    };

    let mut stream = resp.bytes_stream();
    let mut downloaded = have;
    let mut last_report = Instant::now();
    let mut last_rate_at = Instant::now();
    let mut last_rate_bytes = downloaded;
    let mut since_flush = 0u64;

    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::Relaxed) {
            let _ = out.flush().await;
            send(&progress, |p| {
                p.downloaded = downloaded;
                p.state = DownloadState::Cancelled;
            });
            return Err(DownloadError::Cancelled);
        }
        let chunk = chunk.map_err(|e| DownloadError::Http(format!("{}: {e}", file.url)))?;
        out.write_all(&chunk)
            .await
            .map_err(|e| DownloadError::io(part.display().to_string(), e))?;
        downloaded += chunk.len() as u64;
        since_flush += chunk.len() as u64;

        if since_flush >= FLUSH_EVERY {
            out.flush()
                .await
                .map_err(|e| DownloadError::io(part.display().to_string(), e))?;
            since_flush = 0;
        }
        if last_report.elapsed() >= PROGRESS_EVERY {
            let elapsed = last_rate_at.elapsed().as_secs_f64().max(1e-3);
            let rate = (downloaded.saturating_sub(last_rate_bytes)) as f64 / elapsed;
            last_rate_at = Instant::now();
            last_rate_bytes = downloaded;
            last_report = Instant::now();
            send(&progress, |p| {
                p.downloaded = downloaded;
                p.bytes_per_sec = rate;
                p.total = total;
            });
        }
    }

    out.flush()
        .await
        .map_err(|e| DownloadError::io(part.display().to_string(), e))?;
    out.sync_all()
        .await
        .map_err(|e| DownloadError::io(part.display().to_string(), e))?;
    drop(out);

    if let Some(total) = total {
        let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if got != total {
            return Err(DownloadError::Other(format!(
                "incomplete download of {}: {got} of {total} bytes (kept for resume)",
                file.path
            )));
        }
    }

    std::fs::rename(&part, &dest).map_err(|e| DownloadError::io(dest.display().to_string(), e))?;
    send(&progress, |p| {
        p.downloaded = downloaded;
        p.state = DownloadState::Verifying;
    });
    finish(&client, &file, &dest, true, &progress).await?;
    Ok(dest)
}

async fn finish(
    _client: &reqwest::Client,
    file: &ResolvedFile,
    dest: &Path,
    maybe_hash: bool,
    progress: &ProgressSender,
) -> Result<()> {
    if maybe_hash {
        if let Some(expected) = &file.sha256 {
            send(progress, |p| {
                p.state = DownloadState::Verifying;
                p.error = None;
            });
            let path = dest.to_path_buf();
            let actual = tokio::task::spawn_blocking(move || sha256_file(&path))
                .await
                .map_err(|e| DownloadError::Other(format!("hashing task failed: {e}")))??;
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = std::fs::remove_file(dest);
                let err = DownloadError::Checksum {
                    name: file.path.clone(),
                    expected: expected.clone(),
                    actual,
                };
                send(progress, |p| {
                    p.state = DownloadState::Failed;
                    p.error = Some(err.to_string());
                });
                return Err(err);
            }
        }
    }
    send(progress, |p| {
        p.state = DownloadState::Done;
        p.bytes_per_sec = 0.0;
    });
    Ok(())
}

pub fn part_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "model.gguf".into());
    dest.with_file_name(format!("{name}.part"))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| DownloadError::io(path.display().to_string(), e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        use std::io::Read;
        let n = file
            .read(&mut buf)
            .map_err(|e| DownloadError::io(path.display().to_string(), e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn send(progress: &ProgressSender, f: impl FnOnce(&mut Progress)) {
    progress.send_modify(f);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// One-shot HTTP server that honours/ignores Range and records the headers.
    async fn serve(
        body: Vec<u8>,
        honor_range: bool,
        requests: Arc<std::sync::Mutex<Vec<String>>>,
        chunk_delay_ms: u64,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let body = body.clone();
                let requests = requests.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    requests.lock().unwrap().push(head.clone());
                    let range_start: usize = head
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .and_then(|l| l.split('=').nth(1))
                        .and_then(|v| v.split('-').next())
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if honor_range && range_start > 0 && range_start < body.len() {
                        let resp_head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                            body.len() - range_start, range_start, body.len() - 1, body.len()
                        );
                        let _ = sock.write_all(resp_head.as_bytes()).await;
                        write_slowly(&mut sock, &body[range_start..], chunk_delay_ms).await;
                    } else {
                        let resp_head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(resp_head.as_bytes()).await;
                        write_slowly(&mut sock, &body, chunk_delay_ms).await;
                    }
                    let _ = sock.shutdown().await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    async fn write_slowly(sock: &mut tokio::net::TcpStream, data: &[u8], delay_ms: u64) {
        for chunk in data.chunks(16 * 1024) {
            if sock.write_all(chunk).await.is_err() {
                return;
            }
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
        }
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nexus-dl-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn resumes_from_an_existing_part_file() {
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (base, handle) = serve(body.clone(), true, seen.clone(), 0).await;

        let dir = tmpdir("resume");
        let dest = dir.join("model.gguf");
        let part = part_path(&dest);
        std::fs::write(&part, &body[..50_000]).unwrap();

        let file = ResolvedFile {
            repo: "org/model".into(),
            path: "model.gguf".into(),
            url: format!("{base}/model.gguf"),
            size: body.len() as u64,
            sha256: None,
        };
        let (tx, _) = progress_channel("model.gguf", Some(body.len() as u64));
        let out = download(
            reqwest::Client::new(),
            file,
            dest.clone(),
            Arc::new(AtomicBool::new(false)),
            tx,
        )
        .await
        .expect("resume must succeed");

        assert_eq!(out, dest);
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            body,
            "resumed bytes must match"
        );
        let reqs = seen.lock().unwrap().clone();
        assert!(
            reqs.iter()
                .any(|r| r.to_ascii_lowercase().contains("range: bytes=50000-")),
            "must ask for the remainder, saw: {reqs:?}"
        );
        assert!(!part.exists(), "part file must be renamed away");
        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_a_bad_checksum() {
        let body = b"not the file you wanted".to_vec();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (base, handle) = serve(body.clone(), false, seen, 0).await;
        let dir = tmpdir("checksum");
        let dest = dir.join("bad.gguf");
        let file = ResolvedFile {
            repo: "org/model".into(),
            path: "bad.gguf".into(),
            url: format!("{base}/bad.gguf"),
            size: body.len() as u64,
            sha256: Some("0".repeat(64)),
        };
        let (tx, _) = progress_channel("bad.gguf", Some(body.len() as u64));
        let err = download(
            reqwest::Client::new(),
            file,
            dest.clone(),
            Arc::new(AtomicBool::new(false)),
            tx,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, DownloadError::Checksum { .. }));
        assert!(!dest.exists(), "a corrupt file must not be left in place");
        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_keeps_the_partial_file_for_resume() {
        let body = vec![7u8; 2_000_000];
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (base, handle) = serve(body.clone(), true, seen, 4).await;
        let dir = tmpdir("cancel");
        let dest = dir.join("big.gguf");
        let file = ResolvedFile {
            repo: "org/model".into(),
            path: "big.gguf".into(),
            url: format!("{base}/big.gguf"),
            size: body.len() as u64,
            sha256: None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) =
            tokio::sync::watch::channel(Progress::new("big.gguf", Some(body.len() as u64)));
        let task = {
            let cancel = cancel.clone();
            let dest = dest.clone();
            tokio::spawn(
                async move { download(reqwest::Client::new(), file, dest, cancel, tx).await },
            )
        };
        // Flip the flag as soon as bytes start arriving.
        let mut rx = rx;
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if rx.changed().await.is_err() {
                    break;
                }
                if rx.borrow().downloaded > 0 {
                    cancel.store(true, Ordering::Relaxed);
                    break;
                }
            }
        })
        .await;
        cancel.store(true, Ordering::Relaxed);
        let result = task.await.unwrap();
        assert!(result.is_err());
        assert!(
            part_path(&dest).exists(),
            "partial data must survive a cancel"
        );
        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha256_matches_known_vector() {
        let dir = tmpdir("sha");
        let path = dir.join("abc.txt");
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
