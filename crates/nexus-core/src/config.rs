//! Configuration: one serde struct, defaulted field by field, env-overridable.
//!
//! Unknown fields are ignored so a config written by a newer build still loads, and
//! every field has a `#[serde(default)]`-compatible default.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::catalog::KvType;
use crate::error::{Error, Result};
use crate::hardware::Tier;
use crate::paths;

fn default_bind() -> String {
    "127.0.0.1".into()
}
fn default_port() -> u16 {
    crate::DEFAULT_PORT
}
fn default_threads() -> usize {
    0
}
fn default_context() -> u32 {
    65_536
}
fn default_reserve_os_mb() -> u64 {
    3_072
}
fn default_vram_reserve_mb() -> u64 {
    // CUDA context + driver overhead is typically < 100 MB on NVIDIA.
    // Reserve 128 MB to be safe; the rest goes to model weights.
    128
}
fn default_cache_reuse() -> u32 {
    256
}
fn default_draft_max() -> u32 {
    8
}
fn default_draft_min() -> u32 {
    2
}
fn default_prefetch_budget_mb() -> u64 {
    4096
}
fn default_batch() -> u32 {
    512
}
fn default_ubatch() -> u32 {
    128
}
fn default_parallel() -> u32 {
    1
}
fn default_session_messages() -> usize {
    20
}
fn default_health_interval_ms() -> u64 {
    2_000
}
fn default_backoff() -> Vec<u64> {
    vec![1_000, 2_000, 5_000, 10_000]
}
fn default_hf_endpoint() -> String {
    "https://huggingface.co".into()
}
fn default_log_level() -> String {
    "info".into()
}
fn default_models_dir() -> PathBuf {
    paths::models_dir()
}

/// How much of the VRAM left over after attention + KV is handed to pinned MoE
/// experts. Static for the process lifetime — see docs/ARCHITECTURE.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PinningAggressiveness {
    Conservative,
    Balanced,
    #[default]
    Aggressive,
}

impl PinningAggressiveness {
    /// Fraction of free VRAM given to expert tensors.
    pub fn factor(self) -> f64 {
        match self {
            PinningAggressiveness::Conservative => 0.70,
            PinningAggressiveness::Balanced => 0.90,
            PinningAggressiveness::Aggressive => 1.0,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PinningAggressiveness::Conservative => "conservative",
            PinningAggressiveness::Balanced => "balanced",
            PinningAggressiveness::Aggressive => "aggressive",
        }
    }
}

impl std::str::FromStr for PinningAggressiveness {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "conservative" | "low" => Ok(Self::Conservative),
            "balanced" | "medium" => Ok(Self::Balanced),
            "aggressive" | "high" => Ok(Self::Aggressive),
            other => Err(Error::Config(format!("unknown pinning mode '{other}'"))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NexusConfig {
    /// Interface the OpenAI-compatible API binds to.
    pub bind: String,
    pub port: u16,
    /// Required (non-empty) when `bind` is not loopback.
    pub api_key: Option<String>,

    /// GGUF cache. `~/.nexus/models` or `%APPDATA%\Nexus\models`.
    pub models_dir: PathBuf,
    /// Explicit `llama-server` path; otherwise resolved from PATH / managed cache.
    pub llama_server: Option<PathBuf>,

    /// Model to load at startup (catalog id), and optional quant.
    pub model: Option<String>,
    pub variant: Option<String>,

    /// Requested context; the planner may negotiate it down (never up).
    pub context: u32,

    pub kv: KvType,
    /// Speculative decoding with the catalog's draft model.
    pub speculative: bool,
    /// 0 = let Nexus choose from physical P-cores.
    pub threads: usize,
    pub pinning: PinningAggressiveness, // default Aggressive matches PlanRequest when unconfigured

    /// RAM kept for the OS + other apps when budgeting.
    pub reserve_os_mb: u64,
    /// VRAM kept for the compositor / other GPU work.
    pub vram_reserve_mb: u64,

    /// llama.cpp `--cache-reuse` minimum chunk (prompt cache for agents).
    pub cache_reuse: u32,
    /// Speculative decoding window (`--draft-max` / `--draft-min`).
    pub draft_max: u32,
    pub draft_min: u32,
    /// Warm expert tensor ranges into the page cache on SSD-streamed models.
    pub prefetch_enabled: bool,
    /// Upper bound on prefetch traffic per engine start.
    pub prefetch_budget_mb: u64,
    pub batch_size: u32,
    pub ubatch_size: u32,
    pub parallel: u32,
    pub flash_attention: bool,
    /// Memory-map the GGUF. Required for SSD streaming, so it stays on.
    pub mmap: bool,

    pub hf_endpoint: String,
    pub hf_token: Option<String>,

    /// Session Guard: messages persisted before every upstream request.
    pub session_messages: usize,
    /// Supervisor health poll interval.
    pub health_interval_ms: u64,
    /// Exponential backoff ladder for engine restarts.
    pub restart_backoff_ms: Vec<u64>,

    /// Attach to an already-running llama-server instead of spawning one.
    pub external_engine: Option<String>,

    pub log_level: String,
    pub auto_start_engine: bool,
}

impl Default for NexusConfig {
    fn default() -> Self {
        NexusConfig {
            bind: default_bind(),
            port: default_port(),
            api_key: None,
            models_dir: default_models_dir(),
            llama_server: None,
            model: None,
            variant: None,
            context: default_context(),
            kv: KvType::Q8_0,
            speculative: false,
            threads: default_threads(),
            pinning: PinningAggressiveness::Balanced,
            reserve_os_mb: default_reserve_os_mb(),
            vram_reserve_mb: default_vram_reserve_mb(),
            cache_reuse: default_cache_reuse(),
            draft_max: default_draft_max(),
            draft_min: default_draft_min(),
            prefetch_enabled: true,
            prefetch_budget_mb: default_prefetch_budget_mb(),
            batch_size: default_batch(),
            ubatch_size: default_ubatch(),
            parallel: default_parallel(),
            flash_attention: true,
            mmap: true,
            hf_endpoint: default_hf_endpoint(),
            hf_token: None,
            session_messages: default_session_messages(),
            health_interval_ms: default_health_interval_ms(),
            restart_backoff_ms: default_backoff(),
            external_engine: None,
            log_level: default_log_level(),
            auto_start_engine: true,
        }
    }
}

impl NexusConfig {
    /// Load `config.json`, apply env overrides, validate. Missing file = defaults.
    pub fn load() -> Result<Self> {
        Self::load_from(&paths::config_path())
    }

    pub fn load_from(path: &std::path::Path) -> Result<Self> {
        let mut cfg = if path.exists() {
            let raw = std::fs::read_to_string(path).map_err(|e| Error::io(path, e))?;
            serde_json::from_str(&raw).map_err(|e| Error::json(path, e))?
        } else {
            NexusConfig::default()
        };
        cfg.apply_env();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&paths::config_path())
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            paths::ensure_dir(parent).map_err(|e| Error::io(parent, e))?;
        }
        let raw = serde_json::to_string_pretty(self)
            .map_err(|e| Error::Config(format!("config is not serializable: {e}")))?;
        std::fs::write(path, raw).map_err(|e| Error::io(path, e))
    }

    /// Environment wins over the file: CI and service managers rely on it.
    fn apply_env(&mut self) {
        if let Ok(v) = std::env::var("NEXUS_PORT") {
            if let Ok(port) = v.parse() {
                self.port = port;
            }
        }
        if let Ok(v) = std::env::var("NEXUS_BIND") {
            if !v.trim().is_empty() {
                self.bind = v;
            }
        }
        if let Ok(v) = std::env::var("NEXUS_API_KEY") {
            if !v.trim().is_empty() {
                self.api_key = Some(v);
            }
        }
        if let Ok(v) = std::env::var("NEXUS_LLAMA_SERVER") {
            if !v.trim().is_empty() {
                self.llama_server = Some(PathBuf::from(v));
            }
        }
        if let Ok(v) = std::env::var("NEXUS_MODELS_DIR") {
            if !v.trim().is_empty() {
                self.models_dir = PathBuf::from(v);
            }
        }
        if let Ok(v) = std::env::var("NEXUS_HF_TOKEN") {
            if !v.trim().is_empty() {
                self.hf_token = Some(v);
            }
        }
        if let Ok(v) = std::env::var("NEXUS_LOG") {
            if !v.trim().is_empty() {
                self.log_level = v;
            }
        }
        if let Ok(v) = std::env::var("NEXUS_CONTEXT") {
            if let Ok(ctx) = v.parse() {
                self.context = ctx;
            }
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.port == 0 {
            return Err(Error::Config("port must not be 0".into()));
        }
        if self.context < 1_024 {
            return Err(Error::Config("context must be at least 1024 tokens".into()));
        }
        if self.threads > 512 {
            return Err(Error::Config("threads must be <= 512".into()));
        }
        if self.restart_backoff_ms.is_empty() {
            return Err(Error::Config("restart_backoff_ms must not be empty".into()));
        }
        if self.session_messages == 0 {
            return Err(Error::Config("session_messages must be > 0".into()));
        }
        if self.batch_size == 0 || self.ubatch_size == 0 {
            return Err(Error::Config("batch sizes must be > 0".into()));
        }
        if self.draft_min == 0 || self.draft_max < self.draft_min {
            return Err(Error::Config("draft_max must be >= draft_min >= 1".into()));
        }
        if !self.is_loopback() {
            // AGENTS.md rule 7: never expose an unauthenticated API on the LAN.
            match &self.api_key {
                Some(k) if !k.trim().is_empty() => {}
                _ => {
                    return Err(Error::Config(
                        "refusing to bind a non-loopback address without an api_key".into(),
                    ))
                }
            }
        }
        Ok(())
    }

    pub fn is_loopback(&self) -> bool {
        matches!(
            self.bind.as_str(),
            "127.0.0.1" | "::1" | "localhost" | "127.0.0.2"
        )
    }

    /// Address clients should use, with `localhost` rather than `0.0.0.0`.
    pub fn base_url(&self) -> String {
        let host = if self.bind == "0.0.0.0" || self.bind == "::" {
            "127.0.0.1"
        } else {
            self.bind.as_str()
        };
        format!("http://{host}:{}", self.port)
    }

    /// Threads to hand llama.cpp: physical cores, minus one so the supervisor and
    /// the UI stay responsive while the CPU is pegged by expert compute.
    pub fn effective_threads(&self, hw: &crate::hardware::HardwareInfo) -> usize {
        if self.threads > 0 {
            return self.threads.min(hw.logical_cores.max(1));
        }
        hw.physical_cores
            .saturating_sub(1)
            .max(2)
            .min(hw.logical_cores)
    }

    pub fn backoff_for(&self, attempt: usize) -> u64 {
        let idx = attempt.min(self.restart_backoff_ms.len() - 1);
        self.restart_backoff_ms[idx]
    }

    /// Per-tier default context. T0 starts at 64K because that is the brief's
    /// target; the ladder negotiates from there.
    pub fn default_context_for(tier: Tier) -> u32 {
        match tier {
            Tier::T0 | Tier::T1 => 65_536,
            Tier::T2 | Tier::T3 => 131_072,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_contract() {
        let cfg = NexusConfig::default();
        assert_eq!(cfg.port, 11435);
        assert_eq!(cfg.bind, "127.0.0.1");
        assert_eq!(
            cfg.kv,
            KvType::Q8_0,
            "KV quantization must be on by default"
        );
        assert_eq!(cfg.context, 65_536);
        assert_eq!(cfg.session_messages, 20);
        assert_eq!(cfg.restart_backoff_ms, vec![1000, 2000, 5000, 10000]);
        assert!(cfg.mmap, "mmap is required for SSD streaming");
        assert_eq!(cfg.base_url(), "http://127.0.0.1:11435");
    }

    #[test]
    fn lan_bind_requires_an_api_key() {
        let mut cfg = NexusConfig {
            bind: "0.0.0.0".into(),
            ..Default::default()
        };
        let err = cfg.validate().unwrap_err().to_string();
        assert!(err.contains("api_key"), "got: {err}");
        cfg.api_key = Some("secret".into());
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn backoff_walks_the_ladder_and_sticks() {
        let cfg = NexusConfig::default();
        assert_eq!(cfg.backoff_for(0), 1000);
        assert_eq!(cfg.backoff_for(1), 2000);
        assert_eq!(cfg.backoff_for(2), 5000);
        assert_eq!(cfg.backoff_for(3), 10000);
        assert_eq!(cfg.backoff_for(9), 10000);
    }

    #[test]
    fn round_trips_through_json() {
        let dir = std::env::temp_dir().join(format!("nexus-cfg-{}", std::process::id()));
        let path = dir.join("config.json");
        let cfg = NexusConfig {
            context: 32_768,
            pinning: PinningAggressiveness::Aggressive,
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let back = NexusConfig::load_from(&path).unwrap();
        assert_eq!(back.context, 32_768);
        assert_eq!(back.pinning, PinningAggressiveness::Aggressive);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn threads_prefer_physical_cores() {
        let cfg = NexusConfig::default();
        let hw = crate::hardware::HardwareInfo::synthetic(
            Tier::T0,
            4096,
            16_384,
            "RTX 3050",
            28.0,
            crate::hardware::DiskKind::Nvme,
        );
        assert!(cfg.effective_threads(&hw) <= hw.physical_cores);
        assert!(cfg.effective_threads(&hw) >= 2);
    }
}
