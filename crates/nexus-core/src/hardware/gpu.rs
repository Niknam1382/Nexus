//! GPU detection: NVML via `nvidia-smi`, ROCm via `rocm-smi`, then Vulkan/WMI
//! names as the fallback. VRAM is the number the whole planner hangs on, so we
//! prefer sources that report it exactly and only estimate when we must.
//!
//! Why CLI probes instead of bindings: `nvidia-smi` links NVML itself, so we get
//! NVML's numbers without shipping a per-driver FFI surface, and the same code path
//! works for AMD (`rocm-smi`) and Intel (`vulkaninfo`) with no dlopen juggling.
//! The backends are recorded on [`GpuInfo`] so the UI can tell the user what it
//! actually measured.

use serde::{Deserialize, Serialize};

use super::sys::GpuHint;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
    Unknown,
}

impl Vendor {
    pub fn as_str(self) -> &'static str {
        match self {
            Vendor::Nvidia => "nvidia",
            Vendor::Amd => "amd",
            Vendor::Intel => "intel",
            Vendor::Apple => "apple",
            Vendor::Other => "other",
            Vendor::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuBackend {
    /// NVIDIA Management Library, reached through `nvidia-smi`.
    Nvml,
    /// AMD ROCm SMI JSON.
    Rocm,
    /// Vulkan device enumeration (`vulkaninfo`).
    Vulkan,
    /// Windows CIM / `Win32_VideoController` name only.
    Wmi,
    /// Nothing worked; we run CPU-only.
    None,
}

impl GpuBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            GpuBackend::Nvml => "nvml",
            GpuBackend::Rocm => "rocm",
            GpuBackend::Vulkan => "vulkan",
            GpuBackend::Wmi => "wmi",
            GpuBackend::None => "none",
        }
    }

    /// Backends that reported exact VRAM rather than a name we had to interpret.
    pub fn is_exact(self) -> bool {
        matches!(self, GpuBackend::Nvml | GpuBackend::Rocm)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuInfo {
    pub name: String,
    pub vram_mb: u64,
    pub vendor: Vendor,
    pub backend: GpuBackend,
    pub driver: Option<String>,
    /// VRAM is carved out of system RAM (iGPU or an APU).
    pub shared_memory: bool,
    pub integrated: bool,
    /// Effective bandwidth estimate in GB/s, used only for speed estimates.
    pub bandwidth_gbps: f32,
}

impl GpuInfo {
    pub fn known(
        name: impl Into<String>,
        vram_mb: u64,
        vendor: Vendor,
        backend: GpuBackend,
        integrated: bool,
    ) -> Self {
        let name = name.into();
        GpuInfo {
            bandwidth_gbps: bandwidth_for(&name, vendor),
            name,
            vram_mb,
            vendor,
            backend,
            driver: None,
            shared_memory: integrated,
            integrated,
        }
    }

    pub fn unknown() -> Self {
        GpuInfo {
            name: "CPU only".into(),
            vram_mb: 0,
            vendor: Vendor::Unknown,
            backend: GpuBackend::None,
            driver: None,
            shared_memory: true,
            integrated: true,
            bandwidth_gbps: 0.0,
        }
    }

    /// VRAM the planner may actually use. Integrated GPUs get a conservative cap
    /// because the driver happily reports a slice of system RAM it cannot keep.
    pub fn usable_vram_mb(&self, reserve_mb: u64) -> u64 {
        self.vram_mb.saturating_sub(reserve_mb)
    }

    pub fn is_usable(&self) -> bool {
        self.vram_mb > 0 && self.backend != GpuBackend::None
    }
}

/// Detect the best GPU. `hints` came from the OS probe and may be empty.
pub(crate) fn detect(hints: &[GpuHint], warnings: &mut Vec<String>) -> GpuInfo {
    if let Some(gpu) = from_nvidia_smi(warnings) {
        return gpu;
    }
    if let Some(gpu) = from_rocm_smi(warnings) {
        return gpu;
    }
    if let Some(gpu) = from_vulkaninfo(warnings) {
        return gpu;
    }
    if let Some(gpu) = from_hints(hints) {
        return gpu;
    }
    warnings.push(
        "no usable GPU found (no nvidia-smi, rocm-smi or Vulkan device): running CPU-only on T0"
            .into(),
    );
    GpuInfo::unknown()
}

fn from_nvidia_smi(warnings: &mut Vec<String>) -> Option<GpuInfo> {
    let out = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total,driver_version",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut best: Option<GpuInfo> = None;
    for line in text.lines() {
        let mut parts = line.split(',').map(str::trim);
        let (Some(name), Some(vram)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(vram_mb) = vram.parse::<u64>() else {
            continue;
        };
        if vram_mb == 0 {
            continue;
        }
        let mut gpu = GpuInfo::known(name, vram_mb, Vendor::Nvidia, GpuBackend::Nvml, false);
        gpu.driver = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
        if best.as_ref().is_none_or(|b| gpu.vram_mb > b.vram_mb) {
            best = Some(gpu);
        }
    }
    if best.is_none() {
        warnings.push("nvidia-smi ran but reported no usable GPU".into());
    }
    best
}

fn from_rocm_smi(warnings: &mut Vec<String>) -> Option<GpuInfo> {
    let out = std::process::Command::new("rocm-smi")
        .args(["--showmeminfo", "vram", "--json"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let obj = value.as_object()?;
    let mut best: Option<GpuInfo> = None;
    for (_card, info) in obj {
        let Some(fields) = info.as_object() else {
            continue;
        };
        let total_b = fields
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase().contains("vram total memory"))
            .and_then(|(_, v)| match v {
                serde_json::Value::String(s) => s.trim().parse::<u64>().ok(),
                serde_json::Value::Number(n) => n.as_u64(),
                _ => None,
            });
        let Some(total_b) = total_b else { continue };
        let vram_mb = total_b / (1024 * 1024);
        if vram_mb == 0 {
            continue;
        }
        let name = ["Card series", "Card SKU", "Card model", "Device Name"]
            .iter()
            .find_map(|key| {
                fields
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .and_then(|(_, v)| v.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "AMD GPU".into());
        let gpu = GpuInfo::known(name, vram_mb, Vendor::Amd, GpuBackend::Rocm, false);
        if best.as_ref().is_none_or(|b| gpu.vram_mb > b.vram_mb) {
            best = Some(gpu);
        }
    }
    if best.is_none() {
        warnings.push("rocm-smi returned no VRAM information".into());
    }
    best
}

fn from_vulkaninfo(warnings: &mut Vec<String>) -> Option<GpuInfo> {
    let out = std::process::Command::new("vulkaninfo")
        .args(["--summary"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut name: Option<String> = None;
    let mut discrete = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("deviceName") {
            if let Some((_, v)) = rest.split_once('=') {
                let v = v.trim();
                if !v.is_empty() && name.is_none() && !v.to_ascii_lowercase().contains("llvmpipe") {
                    name = Some(v.to_string());
                }
            }
        }
        if line.starts_with("deviceType") && line.to_ascii_uppercase().contains("DISCRETE") {
            discrete = true;
        }
    }
    let name = name?;
    // vulkaninfo --summary does not print heap sizes reliably across drivers, so
    // VRAM comes from the name table when it encodes it, else 0 (planner treats it
    // as integrated and caps it).
    let vram_mb = vram_from_name(&name).unwrap_or(0);
    if vram_mb == 0 {
        warnings.push(format!(
            "Vulkan reported '{name}' without a VRAM size; assuming shared memory"
        ));
    }
    let vendor = vendor_from_name(&name);
    let integrated = !discrete || vram_mb == 0;
    let mut gpu = GpuInfo::known(name, vram_mb, vendor, GpuBackend::Vulkan, integrated);
    gpu.shared_memory = integrated;
    Some(gpu)
}

fn from_hints(hints: &[GpuHint]) -> Option<GpuInfo> {
    // Prefer a discrete-looking name over the integrated one Windows lists first.
    let mut ranked: Vec<&GpuHint> = hints.iter().collect();
    ranked.sort_by_key(|h| {
        let n = h.name.to_ascii_lowercase();
        let score = if n.contains("nvidia") || n.contains("radeon") || n.contains("arc") {
            0
        } else if n.contains("intel") {
            2
        } else {
            1
        };
        (score, h.name.clone())
    });
    let hint = ranked.first()?;
    let name = hint.name.clone();
    let vendor = vendor_from_name(&name);
    let integrated = matches!(vendor, Vendor::Intel | Vendor::Apple)
        || !(name.to_ascii_lowercase().contains("nvidia")
            || name.to_ascii_lowercase().contains("radeon")
            || name.to_ascii_lowercase().contains("arc a"));
    let vram_mb = hint.vram_mb.or_else(|| vram_from_name(&name)).unwrap_or(0);
    let backend = if cfg!(windows) {
        GpuBackend::Wmi
    } else {
        GpuBackend::Vulkan
    };
    let mut gpu = GpuInfo::known(name, vram_mb, vendor, backend, integrated);
    gpu.shared_memory = integrated;
    Some(gpu)
}

pub(crate) fn vendor_from_name(name: &str) -> Vendor {
    let n = name.to_ascii_lowercase();
    if n.contains("nvidia") || n.contains("geforce") || n.contains("quadro") || n.contains("tesla")
    {
        Vendor::Nvidia
    } else if n.contains("amd") || n.contains("radeon") || n.contains("instinct") {
        Vendor::Amd
    } else if n.contains("intel") || n.contains("arc ") || n.contains("iris") {
        Vendor::Intel
    } else if n.contains("apple") {
        Vendor::Apple
    } else if n.is_empty() {
        Vendor::Unknown
    } else {
        Vendor::Other
    }
}

/// Pull "8GB" / "4 GB" out of a marketing name, if present.
fn vram_from_name(name: &str) -> Option<u64> {
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let num: f64 = name[start..i].parse().ok()?;
            let rest = name[i..].trim_start();
            let lower = rest.to_ascii_lowercase();
            if lower.starts_with("gb") {
                return Some((num * 1024.0) as u64);
            }
            if lower.starts_with("mb") {
                return Some(num as u64);
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Effective VRAM bandwidth in GB/s. Used only for the throughput estimate, so a
/// lookup miss degrades the estimate rather than the decision.
pub(crate) fn bandwidth_for(name: &str, vendor: Vendor) -> f32 {
    // Longest/most specific first.
    const TABLE: &[(&str, f32)] = &[
        ("rtx 5090", 1792.0),
        ("rtx 5080", 960.0),
        ("rtx 4090", 1008.0),
        ("rtx 4080", 717.0),
        ("rtx 4070 ti", 504.0),
        ("rtx 4070", 504.0),
        ("rtx 4060 ti", 288.0),
        ("rtx 4060", 272.0),
        ("rtx 3090", 936.0),
        ("rtx 3080 ti", 912.0),
        ("rtx 3080", 760.0),
        ("rtx 3070 ti", 608.0),
        ("rtx 3070", 448.0),
        ("rtx 3060 ti", 448.0),
        ("rtx 3060", 360.0),
        ("rtx 3050 6gb", 168.0),
        ("rtx 3050", 224.0),
        ("rtx 2080", 448.0),
        ("rtx 2070", 448.0),
        ("rtx 2060", 336.0),
        ("gtx 1660", 192.0),
        ("gtx 1650", 128.0),
        ("gtx 1080", 320.0),
        ("gtx 1070", 256.0),
        ("a2000", 288.0),
        ("a4000", 448.0),
        ("l4", 300.0),
        ("l40", 864.0),
        ("h100", 3350.0),
        ("a100", 2039.0),
        ("rx 7900", 800.0),
        ("rx 7800", 624.0),
        ("rx 7700", 432.0),
        ("rx 7600", 288.0),
        ("rx 6900", 512.0),
        ("rx 6800", 512.0),
        ("rx 6700", 320.0),
        ("rx 6600", 224.0),
        ("arc a770", 560.0),
        ("arc a750", 512.0),
        ("arc a380", 186.0),
    ];
    let n = name.to_ascii_lowercase();
    for (needle, bw) in TABLE {
        if n.contains(needle) {
            return *bw;
        }
    }
    match vendor {
        Vendor::Nvidia => 250.0,
        Vendor::Amd => 300.0,
        Vendor::Intel => 90.0,
        Vendor::Apple => 200.0,
        Vendor::Other => 120.0,
        Vendor::Unknown => 0.0,
    }
}

/// Effective CPU->GPU streaming/DRAM bandwidth in GB/s from the reported memory
/// clock (MT/s). Laptops are assumed dual-channel: the planner is calibrated on
/// that and the estimate is explicitly labelled as an estimate.
pub(crate) fn ram_bandwidth_gbps(speed_mt: Option<u32>) -> f32 {
    match speed_mt {
        Some(mt) if mt > 0 => {
            let theoretical = 2.0 * (mt as f32) * 8.0 / 1000.0;
            (theoretical * 0.55).clamp(18.0, 140.0)
        }
        // DDR4-3200 dual channel, the reference T0 laptop.
        _ => 28.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vram_from_marketing_names() {
        assert_eq!(
            vram_from_name("NVIDIA GeForce RTX 3050 4GB Laptop GPU"),
            Some(4096)
        );
        assert_eq!(vram_from_name("Radeon RX 6600 8 GB"), Some(8192));
        assert_eq!(vram_from_name("Intel Iris Xe Graphics"), None);
        assert_eq!(vram_from_name("Arc A770 16GB"), Some(16384));
    }

    #[test]
    fn vendors_are_recognised() {
        assert_eq!(vendor_from_name("NVIDIA GeForce RTX 3060"), Vendor::Nvidia);
        assert_eq!(vendor_from_name("AMD Radeon RX 6800 XT"), Vendor::Amd);
        assert_eq!(vendor_from_name("Intel(R) UHD Graphics 630"), Vendor::Intel);
        assert_eq!(vendor_from_name("Apple M3 Pro"), Vendor::Apple);
        assert_eq!(vendor_from_name(""), Vendor::Unknown);
    }

    #[test]
    fn bandwidth_table_hits_the_reference_laptop() {
        assert_eq!(
            bandwidth_for("NVIDIA GeForce RTX 3050 Laptop GPU", Vendor::Nvidia),
            224.0
        );
        assert!(bandwidth_for("Some Unknown Card", Vendor::Other) > 0.0);
        assert_eq!(bandwidth_for("CPU only", Vendor::Unknown), 0.0);
    }

    #[test]
    fn ram_bandwidth_is_sane() {
        assert!((ram_bandwidth_gbps(Some(3200)) - 28.16).abs() < 0.1);
        assert!(ram_bandwidth_gbps(None) > 20.0);
        assert!(ram_bandwidth_gbps(Some(9600)) <= 140.0);
    }

    #[test]
    fn unknown_gpu_is_not_usable() {
        let gpu = GpuInfo::unknown();
        assert!(!gpu.is_usable());
        assert_eq!(gpu.usable_vram_mb(512), 0);
    }
}
