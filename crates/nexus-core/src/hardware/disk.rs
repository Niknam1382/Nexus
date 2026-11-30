//! Disk classification.
//!
//! Why a latency probe instead of a sysfs/registry lookup: SSD-streaming viability
//! depends on *random 4 KiB* latency, and that number is what the planner actually
//! needs. `queue/rotational` is not available everywhere (Windows, SMB, USB), and
//! it lies for many cheap DRAM-less drives. We measure, and fall back to sysfs only
//! to break ties.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiskKind {
    Nvme,
    Ssd,
    Hdd,
    Unknown,
}

impl DiskKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DiskKind::Nvme => "nvme",
            DiskKind::Ssd => "ssd",
            DiskKind::Hdd => "hdd",
            DiskKind::Unknown => "unknown",
        }
    }

    /// True when expert streaming will be painfully slow (spinning rust).
    pub fn is_slow(self) -> bool {
        matches!(self, DiskKind::Hdd | DiskKind::Unknown)
    }
}

impl std::fmt::Display for DiskKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskInfo {
    pub kind: DiskKind,
    /// Median random 4 KiB read latency, microseconds.
    pub read_latency_us: u32,
    /// Sequential read throughput of the probe file, MB/s.
    pub seq_read_mbps: u32,
    pub probed_path: String,
}

impl DiskInfo {
    pub fn unknown() -> Self {
        DiskInfo {
            kind: DiskKind::Unknown,
            read_latency_us: 0,
            seq_read_mbps: 0,
            probed_path: String::new(),
        }
    }

    /// Effective bandwidth used by the SSD-streaming estimate, GB/s.
    pub fn streaming_gbps(&self) -> f32 {
        match self.seq_read_mbps {
            0 => 0.8,
            mb => (mb as f32 / 1024.0).clamp(0.08, 7.0),
        }
    }
}

const PROBE_SIZE: u64 = 16 * 1024 * 1024;
const RANDOM_READS: usize = 600;
const BLOCK: usize = 4096;

/// Probe the volume that will hold models. Never fails: an unprobeable disk is
/// [`DiskKind::Unknown`], and the planner treats that like a slow disk.
pub(crate) fn probe(dir: Option<&Path>) -> DiskInfo {
    let dir = scratch_dir(dir);
    let path = dir.join(".nexus-disk-probe");
    match measure(&path) {
        Ok(info) => {
            let _ = std::fs::remove_file(&path);
            info
        }
        Err(_) => {
            let _ = std::fs::remove_file(&path);
            DiskInfo::unknown()
        }
    }
}

fn scratch_dir(dir: Option<&Path>) -> PathBuf {
    if let Some(d) = dir {
        if d.exists() {
            return d.to_path_buf();
        }
        // The models dir may not exist yet on first launch; creating it is cheap and
        // makes the probe measure the volume models will actually live on.
        if crate::paths::ensure_dir(d).is_ok() {
            return d.to_path_buf();
        }
    }
    std::env::temp_dir()
}

fn measure(path: &Path) -> std::io::Result<DiskInfo> {
    {
        let mut file = std::fs::File::create(path)?;
        let mut rng = Xorshift::new(0x9E37_79B9_7F4A_7C15);
        let mut buf = vec![0u8; 64 * 1024];
        let mut written = 0u64;
        while written < PROBE_SIZE {
            rng.fill(&mut buf);
            file.write_all(&buf)?;
            written += buf.len() as u64;
        }
        file.sync_all()?;
    }

    let mut file = std::fs::File::open(path)?;

    // Sequential read: also warms anything that needs warming.
    let start = Instant::now();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
    }
    let seq_secs = start.elapsed().as_secs_f64().max(1e-6);
    let seq_read_mbps = ((total as f64 / (1024.0 * 1024.0)) / seq_secs) as u32;

    // Random 4 KiB reads, the access pattern of a streaming expert fetch.
    let mut rng = Xorshift::new(0xD1B5_4A32_D192_ED03);
    let blocks = (total / BLOCK as u64).saturating_sub(1).max(1);
    let mut samples = Vec::with_capacity(RANDOM_READS);
    for _ in 0..RANDOM_READS {
        let offset = rng.next() % blocks * BLOCK as u64;
        file.seek(SeekFrom::Start(offset))?;
        let t = Instant::now();
        file.read_exact(&mut buf[..BLOCK])?;
        samples.push(t.elapsed().as_micros() as u32);
    }
    samples.sort_unstable();
    let median_us = samples[samples.len() / 2].max(1);

    let sysfs = rotational_hint(path);
    let kind = classify(seq_read_mbps, median_us, sysfs);

    Ok(DiskInfo {
        kind,
        read_latency_us: median_us,
        seq_read_mbps,
        probed_path: path.display().to_string(),
    })
}

fn classify(seq_read_mbps: u32, median_us: u32, rotational: Option<bool>) -> DiskKind {
    if rotational == Some(true) {
        return DiskKind::Hdd;
    }
    if median_us > 3_000 || (seq_read_mbps > 0 && seq_read_mbps < 180 && rotational != Some(false))
    {
        return DiskKind::Hdd;
    }
    // Latency alone cannot separate NVMe from SATA; throughput can.
    if seq_read_mbps >= 1_000 {
        DiskKind::Nvme
    } else {
        DiskKind::Ssd
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn rotational_hint(path: &Path) -> Option<bool> {
    // Map the path to its mount's device via /proc/mounts, then ask sysfs.
    let canonical = path.canonicalize().ok()?;
    let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
    let mut best: Option<(usize, String)> = None;
    for line in mounts.lines() {
        let mut parts = line.split_whitespace();
        let dev = parts.next()?;
        let mount = parts.next()?;
        if canonical.starts_with(mount) && best.as_ref().is_none_or(|(len, _)| mount.len() > *len) {
            best = Some((mount.len(), dev.to_string()));
        }
    }
    let (_, dev) = best?;
    let name = dev.rsplit('/').next()?;
    // /dev/nvme0n1p2 -> nvme0n1, /dev/sda1 -> sda
    let base: String = if name.starts_with("nvme") {
        name.rsplit_once('p')
            .map(|(a, _)| a.to_string())
            .unwrap_or_else(|| name.to_string())
    } else {
        name.trim_end_matches(|c: char| c.is_ascii_digit())
            .to_string()
    };
    if base.is_empty() {
        return None;
    }
    let raw = std::fs::read_to_string(format!("/sys/block/{base}/queue/rotational")).ok()?;
    match raw.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn rotational_hint(_path: &Path) -> Option<bool> {
    None
}

/// Tiny deterministic PRNG: no dependency, reproducible probe traffic.
struct Xorshift(u64);

impl Xorshift {
    fn new(seed: u64) -> Self {
        Xorshift(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn fill(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let bytes = self.next().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_uses_throughput_and_latency() {
        assert_eq!(classify(3000, 60, Some(false)), DiskKind::Nvme);
        assert_eq!(classify(450, 180, None), DiskKind::Ssd);
        assert_eq!(classify(120, 9000, None), DiskKind::Hdd);
        assert_eq!(classify(2500, 80, Some(true)), DiskKind::Hdd);
    }

    #[test]
    fn unknown_disk_streams_at_a_pessimistic_rate() {
        assert!(DiskInfo::unknown().streaming_gbps() <= 0.8);
    }

    #[test]
    fn probe_runs_without_a_models_dir() {
        let info = probe(None);
        // Any outcome is acceptable; it must simply not panic or hang.
        assert!(!info.kind.as_str().is_empty());
    }
}
