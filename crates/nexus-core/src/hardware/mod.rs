//! Hardware detection and tier classification.
//!
//! Detection is best-effort by design: a machine where we can only see "no GPU" is
//! a perfectly valid T0 target, and must never block startup. Every probe returns
//! `Option`/`Default` and appends a human-readable warning instead of failing.

pub mod disk;
pub mod gpu;
mod sys;

use std::path::Path;

use serde::{Deserialize, Serialize};

pub use disk::{DiskInfo, DiskKind};
pub use gpu::{GpuBackend, GpuInfo, Vendor};

/// Hardware tier. Drives the recommended model and the default flag set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Tier {
    /// <= ~4 GB VRAM. The RTX 3050 4 GB / 16 GB RAM laptop is the reference.
    T0,
    /// 6-8 GB VRAM.
    T1,
    /// 12-16 GB VRAM.
    T2,
    /// 24 GB+ VRAM.
    T3,
}

impl Tier {
    /// Classify by VRAM. Rounds in megabytes so 4095, 4096 and 4096.5 all land in T0.
    pub fn from_vram_mb(vram_mb: u64) -> Tier {
        match vram_mb {
            0..=4608 => Tier::T0,
            4609..=8704 => Tier::T1,
            8705..=17408 => Tier::T2,
            _ => Tier::T3,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::T0 => "T0",
            Tier::T1 => "T1",
            Tier::T2 => "T2",
            Tier::T3 => "T3",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tier::T0 => "4 GB VRAM",
            Tier::T1 => "6-8 GB VRAM",
            Tier::T2 => "12-16 GB VRAM",
            Tier::T3 => "24 GB+ VRAM",
        }
    }

    /// Default GPU layer count policy multiplier. MoE models pin attention on GPU
    /// and stream experts; dense models offload as many layers as fit.
    pub fn all() -> [Tier; 4] {
        [Tier::T0, Tier::T1, Tier::T2, Tier::T3]
    }
}

impl std::fmt::Display for Tier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Tier {
    type Err = crate::error::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_uppercase().as_str() {
            "T0" => Ok(Tier::T0),
            "T1" => Ok(Tier::T1),
            "T2" => Ok(Tier::T2),
            "T3" => Ok(Tier::T3),
            other => Err(crate::error::Error::Config(format!(
                "unknown tier '{other}'"
            ))),
        }
    }
}

/// What we know about the machine. Cached to disk by the app so the UI paints
/// instantly and re-probed on demand.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub os: String,
    pub arch: String,
    pub cpu_model: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub ram_total_mb: u64,
    pub ram_available_mb: u64,
    /// Effective single-stream bandwidth estimate, GB/s.
    pub ram_bandwidth_gbps: f32,
    pub gpu: GpuInfo,
    pub disk: DiskInfo,
    pub tier: Tier,
    /// Non-fatal probe problems, surfaced in the UI's hardware panel.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Unix seconds.
    pub probed_at: u64,
}

impl HardwareInfo {
    /// Probe everything. Never fails.
    pub fn detect() -> Self {
        Self::detect_with(Some(&crate::paths::models_dir()))
    }

    pub fn detect_with(scratch_dir: Option<&Path>) -> Self {
        let mut warnings = Vec::new();
        let snap = sys::probe(&mut warnings);

        let ram_total_mb = if snap.ram_total_mb > 0 {
            snap.ram_total_mb
        } else {
            warnings.push("could not read total RAM; assuming 8 GB".into());
            8192
        };
        let ram_available_mb = snap.ram_available_mb.min(ram_total_mb);

        let mut gpu = gpu::detect(&snap.gpu_hints, &mut warnings);
        // Integrated GPUs report a slice of system memory they cannot reliably keep
        // resident (the OS reclaims it under pressure). Cap it so a UHD Graphics
        // laptop is not treated as if it had a real 8 GB framebuffer.
        if gpu.shared_memory || gpu.integrated {
            let cap = (ram_total_mb / 4).clamp(512, 2048);
            if gpu.vram_mb > cap {
                warnings.push(format!(
                    "{} reports {} MB VRAM but shares system memory; planning with {} MB",
                    gpu.name, gpu.vram_mb, cap
                ));
            }
            gpu.vram_mb = if gpu.vram_mb == 0 {
                // Unknown shared budget: assume half the conservative cap.
                cap / 2
            } else {
                cap.min(gpu.vram_mb)
            };
            gpu.shared_memory = true;
        }

        let disk = disk::probe(scratch_dir);
        let tier = Tier::from_vram_mb(gpu.vram_mb);

        let mut info = HardwareInfo {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            cpu_model: snap.cpu_model,
            physical_cores: snap.physical_cores.max(1),
            logical_cores: snap.logical_cores.max(1),
            ram_total_mb,
            ram_available_mb,
            ram_bandwidth_gbps: gpu::ram_bandwidth_gbps(snap.ram_speed_mt),
            gpu,
            disk,
            tier,
            warnings,
            probed_at: unix_now(),
        };
        info.warnings.dedup();
        info
    }

    /// Build a synthetic machine — used by tests and by `nexus doctor --simulate`.
    pub fn synthetic(
        tier: Tier,
        vram_mb: u64,
        ram_mb: u64,
        gpu_name: &str,
        ram_bandwidth_gbps: f32,
        disk: DiskKind,
    ) -> Self {
        HardwareInfo {
            os: "test".into(),
            arch: "x86_64".into(),
            cpu_model: "Synthetic CPU".into(),
            physical_cores: 8,
            logical_cores: 12,
            ram_total_mb: ram_mb,
            ram_available_mb: ram_mb.saturating_sub(2048),
            ram_bandwidth_gbps,
            gpu: GpuInfo::known(gpu_name, vram_mb, Vendor::Nvidia, GpuBackend::Nvml, false),
            disk: DiskInfo {
                kind: disk,
                read_latency_us: match disk {
                    DiskKind::Nvme => 80,
                    DiskKind::Ssd => 180,
                    DiskKind::Hdd => 9000,
                    DiskKind::Unknown => 400,
                },
                seq_read_mbps: match disk {
                    DiskKind::Nvme => 3000,
                    DiskKind::Ssd => 500,
                    DiskKind::Hdd => 120,
                    DiskKind::Unknown => 300,
                },
                probed_path: "synthetic".into(),
            },
            tier,
            warnings: Vec::new(),
            probed_at: 0,
        }
    }

    /// The reference T0 laptop from the product brief: RTX 3050 4 GB, 16 GB RAM.
    pub fn reference_t0() -> Self {
        HardwareInfo::synthetic(
            Tier::T0,
            4096,
            16_384,
            "NVIDIA GeForce RTX 3050 Laptop GPU",
            32.0,
            DiskKind::Nvme,
        )
    }

    pub fn is_igpu(&self) -> bool {
        self.gpu.integrated || self.gpu.shared_memory
    }

    /// RAM the planner may use for weights after reserving the OS.
    pub fn usable_ram_mb(&self, reserve_mb: u64) -> u64 {
        self.ram_total_mb.saturating_sub(reserve_mb).max(512)
    }

    pub fn summary(&self) -> String {
        format!(
            "{} ({}) | GPU: {} {} MB [{}] | RAM: {} MB | {} cores / {} threads | disk: {}",
            self.cpu_model,
            self.os,
            self.gpu.name,
            self.gpu.vram_mb,
            self.gpu.backend.as_str(),
            self.ram_total_mb,
            self.physical_cores,
            self.logical_cores,
            self.disk.kind.as_str()
        )
    }
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_boundaries_match_the_brief() {
        assert_eq!(Tier::from_vram_mb(4096), Tier::T0);
        assert_eq!(Tier::from_vram_mb(4095), Tier::T0);
        assert_eq!(Tier::from_vram_mb(6144), Tier::T1);
        assert_eq!(Tier::from_vram_mb(8192), Tier::T1);
        assert_eq!(Tier::from_vram_mb(12288), Tier::T2);
        assert_eq!(Tier::from_vram_mb(16384), Tier::T2);
        assert_eq!(Tier::from_vram_mb(24576), Tier::T3);
        assert_eq!(Tier::from_vram_mb(0), Tier::T0);
    }

    #[test]
    fn reference_t0_is_the_brief_laptop() {
        let hw = HardwareInfo::reference_t0();
        assert_eq!(hw.tier, Tier::T0);
        assert_eq!(hw.gpu.vram_mb, 4096);
        assert_eq!(hw.ram_total_mb, 16_384);
    }

    #[test]
    fn detect_never_panics() {
        // On CI this is a GPU-less container; on a dev box it is a real machine.
        let hw = HardwareInfo::detect_with(None);
        assert!(hw.logical_cores >= 1);
        assert!(hw.ram_total_mb > 0);
    }
}
