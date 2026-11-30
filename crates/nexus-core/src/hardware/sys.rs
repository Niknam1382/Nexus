//! Platform probes for CPU/RAM/GPU names.
//!
//! We avoid FFI here on purpose: every value we need is exposed by the OS through
//! a well-known file (`/proc`) or a stable management interface (CIM). A probe
//! that returns nothing degrades the plan, it never breaks the app.

use serde::Deserialize;

#[derive(Debug, Clone, Default)]
pub(crate) struct GpuHint {
    pub name: String,
    pub vram_mb: Option<u64>,
    pub driver: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SysSnapshot {
    pub cpu_model: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub ram_total_mb: u64,
    pub ram_available_mb: u64,
    /// Memory clock in MT/s, when the platform reports it.
    pub ram_speed_mt: Option<u32>,
    pub gpu_hints: Vec<GpuHint>,
}

#[cfg(windows)]
pub(crate) fn probe(warnings: &mut Vec<String>) -> SysSnapshot {
    match probe_windows() {
        Some(snap) => snap,
        None => {
            warnings.push(
                "PowerShell/CIM probe failed: CPU model and RAM speed unknown; RAM assumed".into(),
            );
            fallback()
        }
    }
}

#[cfg(windows)]
fn fallback() -> SysSnapshot {
    SysSnapshot {
        cpu_model: std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "Unknown CPU".into()),
        physical_cores: logical_cores() / 2,
        logical_cores: logical_cores(),
        ram_total_mb: 0,
        ram_available_mb: 0,
        ram_speed_mt: None,
        gpu_hints: Vec::new(),
    }
}

#[cfg(windows)]
fn logical_cores() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

#[derive(Deserialize)]
struct PsProbe {
    #[serde(default)]
    cpu: Option<String>,
    #[serde(default)]
    cores: Option<f64>,
    #[serde(default)]
    logical: Option<f64>,
    #[serde(default, rename = "ramMB")]
    ram_mb: Option<f64>,
    #[serde(default, rename = "freeMB")]
    free_mb: Option<f64>,
    #[serde(default, rename = "speedMT")]
    speed_mt: Option<f64>,
    #[serde(default, rename = "gpuNames")]
    gpu_names: Option<String>,
}

#[cfg(windows)]
fn probe_windows() -> Option<SysSnapshot> {
    // One subprocess for everything: PowerShell startup dominates the cost, so the
    // whole probe is a single round trip.
    const SCRIPT: &str = r#"$ErrorActionPreference='SilentlyContinue'
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$os = Get-CimInstance Win32_OperatingSystem
$mem = Get-CimInstance Win32_PhysicalMemory | Select-Object -First 1
$gpus = @(Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name)
[pscustomobject]@{
  cpu = $cpu.Name
  cores = $cpu.NumberOfCores
  logical = $cpu.NumberOfLogicalProcessors
  ramMB = [math]::Round($os.TotalVisibleMemorySize / 1024)
  freeMB = [math]::Round($os.FreePhysicalMemory / 1024)
  speedMT = $mem.Speed
  gpuNames = ($gpus -join '|')
} | ConvertTo-Json -Compress"#;

    let output = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            SCRIPT,
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed: PsProbe = serde_json::from_str(raw).ok()?;

    let logical = parsed
        .logical
        .map(|v| v as usize)
        .filter(|v| *v > 0)
        .unwrap_or_else(logical_cores);
    let physical = parsed
        .cores
        .map(|v| v as usize)
        .filter(|v| *v > 0)
        .unwrap_or_else(|| (logical / 2).max(1));

    let gpu_hints = parsed
        .gpu_names
        .unwrap_or_default()
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|name| GpuHint {
            name: name.to_string(),
            vram_mb: None,
            driver: None,
        })
        .collect();

    Some(SysSnapshot {
        cpu_model: parsed.cpu.unwrap_or_else(|| "Unknown CPU".into()),
        physical_cores: physical,
        logical_cores: logical,
        ram_total_mb: parsed.ram_mb.unwrap_or(0.0) as u64,
        ram_available_mb: parsed.free_mb.unwrap_or(0.0) as u64,
        ram_speed_mt: parsed
            .speed_mt
            .filter(|v| *v > 0.0)
            .map(|v| v.round() as u32),
        gpu_hints,
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn probe(warnings: &mut Vec<String>) -> SysSnapshot {
    let mut snap = SysSnapshot::default();

    snap.cpu_model = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|txt| {
            txt.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_else(|| "Unknown CPU".into());

    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    snap.logical_cores = logical;
    // `cpu cores` is the sibling count per physical package.
    snap.physical_cores = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|txt| {
            txt.lines()
                .find(|l| l.starts_with("cpu cores"))
                .and_then(|l| l.split(':').nth(1))
                .and_then(|s| s.trim().parse::<usize>().ok())
        })
        .map(|c| c * sockets())
        .filter(|c| *c > 0 && *c <= logical)
        .unwrap_or_else(|| (logical / 2).max(1));

    if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
        snap.ram_total_mb = meminfo_kb(&meminfo, "MemTotal").unwrap_or(0) / 1024;
        snap.ram_available_mb = meminfo_kb(&meminfo, "MemAvailable").unwrap_or(0) / 1024;
    } else {
        warnings.push("/proc/meminfo unreadable; RAM unknown".into());
    }

    snap.gpu_hints = linux_gpu_hints();
    snap
}

#[cfg(all(unix, not(target_os = "macos")))]
fn sockets() -> usize {
    // Each physical package contributes one `physical id`.
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .map(|txt| {
            let mut ids: Vec<&str> = txt
                .lines()
                .filter(|l| l.starts_with("physical id"))
                .filter_map(|l| l.split(':').nth(1))
                .map(str::trim)
                .collect();
            ids.sort_unstable();
            ids.dedup();
            ids.len().max(1)
        })
        .unwrap_or(1)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn meminfo_kb(meminfo: &str, key: &str) -> Option<u64> {
    meminfo
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<u64>().ok())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn linux_gpu_hints() -> Vec<GpuHint> {
    let mut hints = Vec::new();
    // lspci gives the marketing name; sysfs gives the vendor id even without it.
    if let Ok(out) = std::process::Command::new("lspci").output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        for line in txt.lines() {
            let lower = line.to_ascii_lowercase();
            if lower.contains("vga compatible")
                || lower.contains("3d controller")
                || lower.contains("display controller")
            {
                if let Some((_, name)) = line.split_once(": ") {
                    hints.push(GpuHint {
                        name: clean_pci_name(name),
                        vram_mb: None,
                        driver: None,
                    });
                }
            }
        }
    }
    if hints.is_empty() {
        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with("card") || name.contains('-') {
                    continue;
                }
                let vendor = std::fs::read_to_string(entry.path().join("device/vendor"))
                    .unwrap_or_default();
                let label = match vendor.trim() {
                    "0x10de" => "NVIDIA GPU",
                    "0x1002" => "AMD GPU",
                    "0x8086" => "Intel GPU",
                    _ => continue,
                };
                hints.push(GpuHint {
                    name: label.into(),
                    vram_mb: None,
                    driver: None,
                });
            }
        }
    }
    hints.dedup_by(|a, b| a.name == b.name);
    hints
}

#[cfg(all(unix, not(target_os = "macos")))]
fn clean_pci_name(raw: &str) -> String {
    // "NVIDIA Corporation GA106M [GeForce RTX 3060 Mobile / Max-Q] (rev a1)"
    let mut s = raw.replace("(rev ", "(rev ");
    if let Some(idx) = s.find(" (rev ") {
        s.truncate(idx);
    }
    for vendor in [
        "Advanced Micro Devices, Inc. [AMD/ATI] ",
        "NVIDIA Corporation ",
        "Intel Corporation ",
    ] {
        if let Some(rest) = s.strip_prefix(vendor) {
            s = rest.to_string();
        }
    }
    s.trim().to_string()
}

#[cfg(target_os = "macos")]
pub(crate) fn probe(warnings: &mut Vec<String>) -> SysSnapshot {
    let mut snap = SysSnapshot::default();
    let sysctl = |key: &str| -> Option<String> {
        std::process::Command::new("sysctl")
            .args(["-n", key])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    snap.cpu_model = sysctl("machdep.cpu.brand_string").unwrap_or_else(|| "Apple Silicon".into());
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    snap.logical_cores = logical;
    snap.physical_cores = sysctl("hw.physicalcpu")
        .and_then(|v| v.parse().ok())
        .unwrap_or(logical);
    if let Some(bytes) = sysctl("hw.memsize").and_then(|v| v.parse::<u64>().ok()) {
        snap.ram_total_mb = bytes / (1024 * 1024);
        snap.ram_available_mb = snap.ram_total_mb;
    } else {
        warnings.push("hw.memsize unreadable; RAM unknown".into());
    }
    snap.gpu_hints.push(GpuHint {
        name: snap.cpu_model.clone(),
        vram_mb: None,
        driver: None,
    });
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_returns_something_on_every_platform() {
        let mut warnings = Vec::new();
        let snap = probe(&mut warnings);
        assert!(snap.logical_cores >= 1, "must never report zero cores");
        assert!(snap.ram_total_mb > 0 || cfg!(windows), "non-Windows must read RAM");
    }
}
