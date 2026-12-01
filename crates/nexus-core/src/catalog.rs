//! The model catalog: a data file, not code. Shipped embedded so the binary always
//! has a valid catalog, overridable from the data dir so users can add models
//! without a rebuild.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hardware::Tier;
use crate::paths;

/// Compiled-in copy of `catalog/models.json`.
pub const EMBEDDED: &str = include_str!("../../../catalog/models.json");

/// KV cache element precision. q8_0 is the default everywhere: at 64K+ the f16
/// cache is the single biggest reason a 4 GB card OOMs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum KvType {
    #[serde(rename = "f16")]
    F16,
    #[serde(rename = "q8_0")]
    #[default]
    Q8_0,
    #[serde(rename = "q4_0")]
    Q4_0,
}

impl KvType {
    /// Bytes actually stored per cache element, including block scale overhead.
    pub fn bytes_per_element(self) -> f64 {
        match self {
            KvType::F16 => 2.0,
            // 32 values as f16 + one f16 scale => 34 bytes.
            KvType::Q8_0 => 34.0 / 32.0,
            // 32 values as 4-bit + one f16 scale => 18 bytes.
            KvType::Q4_0 => 18.0 / 32.0,
        }
    }

    /// Value passed to `-ctk` / `-ctv`.
    pub fn llama_flag(self) -> &'static str {
        match self {
            KvType::F16 => "f16",
            KvType::Q8_0 => "q8_0",
            KvType::Q4_0 => "q4_0",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            KvType::F16 => "f16",
            KvType::Q8_0 => "q8_0",
            KvType::Q4_0 => "q4_0",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Variant {
    pub quant: String,
    /// Glob resolved against the HF repo tree at download time.
    pub file_glob: String,
    pub size_mb: u64,
    /// Bits per weight, used by the memory model before the file exists.
    pub bpw: f64,
    /// 1 = smallest/roughest, 3+ = closest to full quality.
    pub quality: u8,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Floor {
    pub vram_mb: u64,
    pub ram_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: String,
    pub name: String,
    pub family: String,
    pub hf_repo: String,
    pub license: String,
    /// `"moe"` or `"dense"`.
    pub arch: String,
    pub total_params_b: f64,
    pub active_params_b: f64,
    pub non_expert_params_b: f64,
    pub n_layers: u32,
    pub n_kv_heads: u32,
    pub head_dim: u32,
    pub n_experts: u32,
    pub experts_per_tok: u32,
    pub n_moe_layers: u32,
    pub native_ctx: u32,
    /// Original training context for models that need YaRN rope scaling past it
    /// (Qwen2.5 family). `None` means the native window is the real limit.
    #[serde(default)]
    pub yarn_orig_ctx: Option<u32>,
    #[serde(default)]
    pub supports_tools: bool,
    /// Higher is a better model when several fit the same tier.
    #[serde(default)]
    pub quality_rank: u32,
    #[serde(default)]
    pub recommended_for: Vec<String>,
    /// Per-tier quant policy, e.g. `{"T0": "MXFP4"}`. A preference: the planner
    /// falls back if that quant cannot fit the machine.
    #[serde(default)]
    pub tier_variant: BTreeMap<String, String>,
    #[serde(default)]
    pub summary: String,
    pub variants: Vec<Variant>,
    /// Documented minimums per context, smallest sane quant, KV included.
    pub floor: BTreeMap<u32, Floor>,
}

impl ModelSpec {
    pub fn is_moe(&self) -> bool {
        self.arch.eq_ignore_ascii_case("moe")
    }

    /// True when reaching `ctx` requires rope scaling rather than a larger window.
    pub fn needs_yarn(&self, ctx: u32) -> bool {
        matches!(self.yarn_orig_ctx, Some(orig) if ctx > orig)
    }

    /// KV cache bytes per token for the given precision.
    ///
    /// `2 * layers * kv_heads * head_dim` elements: one K and one V per layer.
    /// This deliberately ignores sliding-window savings, so it over-estimates —
    /// which is the safe direction for an OOM budget.
    pub fn kv_bytes_per_token(&self, kv: KvType) -> f64 {
        2.0 * self.n_layers as f64
            * self.n_kv_heads as f64
            * self.head_dim as f64
            * kv.bytes_per_element()
    }

    pub fn kv_bytes(&self, ctx: u32, kv: KvType) -> u64 {
        (self.kv_bytes_per_token(kv) * ctx as f64) as u64
    }

    pub fn variant(&self, quant: &str) -> Option<&Variant> {
        self.variants
            .iter()
            .find(|v| v.quant.eq_ignore_ascii_case(quant))
    }

    /// Highest-quality variant that fits a byte budget, else the smallest one.
    pub fn variant_within(&self, max_bytes: u64) -> &Variant {
        let mut fitting: Vec<&Variant> = self
            .variants
            .iter()
            .filter(|v| v.size_mb.saturating_mul(1024 * 1024) <= max_bytes)
            .collect();
        fitting.sort_by_key(|v| (v.quality, std::cmp::Reverse(v.size_mb)));
        match fitting.last() {
            Some(v) => v,
            None => self
                .variants
                .iter()
                .min_by_key(|v| v.size_mb)
                .expect("catalog validated: variants is non-empty"),
        }
    }

    pub fn supports_ctx(&self, ctx: u32) -> bool {
        ctx <= self.native_ctx
    }

    pub fn floor_at(&self, ctx: u32) -> Option<Floor> {
        self.floor.get(&ctx).copied()
    }

    pub fn recommended_for(&self, tier: &str) -> bool {
        self.recommended_for
            .iter()
            .any(|t| t.eq_ignore_ascii_case(tier))
    }

    /// The quant this model should use on a tier, if the catalog pins one.
    pub fn tier_variant(&self, tier: Tier) -> Option<&Variant> {
        let quant = self.tier_variant.get(tier.as_str())?;
        self.variant(quant)
    }

    /// Bytes of the non-expert weights (embeddings + attention + norms) at a quant.
    pub fn non_expert_bytes(&self, variant: &Variant) -> u64 {
        (self.non_expert_params_b * 1e9 * variant.bpw / 8.0) as u64
    }

    pub fn weights_bytes(&self, variant: &Variant) -> u64 {
        variant.size_mb.saturating_mul(1024 * 1024)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftSpec {
    pub id: String,
    pub name: String,
    pub hf_repo: String,
    pub file_glob: String,
    pub size_mb: u64,
    pub n_layers: u32,
    #[serde(default)]
    pub purpose: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    #[serde(default = "default_schema")]
    pub schema_version: u32,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub notes: String,
    pub models: Vec<ModelSpec>,
    #[serde(default)]
    pub draft_models: Vec<DraftSpec>,
}

fn default_schema() -> u32 {
    1
}

impl Catalog {
    /// Parse the compiled-in catalog.
    pub fn embedded() -> Result<Self> {
        let cat: Catalog = serde_json::from_str(EMBEDDED)
            .map_err(|e| Error::InvalidCatalog(format!("embedded catalog is malformed: {e}")))?;
        cat.verify()?;
        Ok(cat)
    }

    pub fn from_json_str(raw: &str) -> Result<Self> {
        let cat: Catalog = serde_json::from_str(raw)
            .map_err(|e| Error::InvalidCatalog(format!("malformed catalog: {e}")))?;
        cat.verify()?;
        Ok(cat)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|e| Error::io(path, e))?;
        let cat: Catalog = serde_json::from_str(&raw).map_err(|e| Error::json(path, e))?;
        cat.verify()?;
        Ok(cat)
    }

    /// Embedded catalog, unless the user dropped a `catalog.json` in the data dir.
    ///
    /// A broken override must not brick the app: we log and keep the embedded one.
    pub fn load_effective() -> Self {
        let override_path = paths::data_dir().join("catalog.json");
        if override_path.exists() {
            match Catalog::load(&override_path) {
                Ok(cat) => {
                    tracing::info!(path = %override_path.display(), "using user catalog override");
                    return cat;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "ignoring invalid catalog override");
                }
            }
        }
        Catalog::embedded().expect("embedded catalog must be valid; covered by tests")
    }

    pub fn get(&self, id: &str) -> Option<&ModelSpec> {
        self.models.iter().find(|m| m.id.eq_ignore_ascii_case(id))
    }

    pub fn draft(&self, id: &str) -> Option<&DraftSpec> {
        self.draft_models
            .iter()
            .find(|d| d.id.eq_ignore_ascii_case(id))
    }

    /// Structural invariants. Everything the planner assumes is checked here, so a
    /// bad catalog fails at startup instead of producing an impossible plan.
    pub fn verify(&self) -> Result<()> {
        if self.models.is_empty() {
            return Err(Error::InvalidCatalog("no models".into()));
        }
        let mut ids = std::collections::HashSet::new();
        for m in &self.models {
            if !ids.insert(m.id.to_lowercase()) {
                return Err(Error::InvalidCatalog(format!(
                    "duplicate model id '{}'",
                    m.id
                )));
            }
            if !m.hf_repo.contains('/') {
                return Err(Error::InvalidCatalog(format!(
                    "{}: hf_repo '{}' must be 'owner/name'",
                    m.id, m.hf_repo
                )));
            }
            if m.n_layers == 0 || m.n_kv_heads == 0 || m.head_dim == 0 {
                return Err(Error::InvalidCatalog(format!(
                    "{}: layers/kv_heads/head_dim must be > 0",
                    m.id
                )));
            }
            if m.active_params_b <= 0.0 || m.total_params_b <= 0.0 {
                return Err(Error::InvalidCatalog(format!(
                    "{}: params must be > 0",
                    m.id
                )));
            }
            if m.active_params_b > m.total_params_b + 0.5 {
                return Err(Error::InvalidCatalog(format!(
                    "{}: active params exceed total params",
                    m.id
                )));
            }
            if m.is_moe() {
                if m.n_experts < 2 || m.experts_per_tok == 0 || m.experts_per_tok > m.n_experts {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: MoE needs n_experts >= 2 and 0 < experts_per_tok <= n_experts",
                        m.id
                    )));
                }
                if m.n_moe_layers == 0 || m.n_moe_layers > m.n_layers {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: n_moe_layers must be in 1..=n_layers",
                        m.id
                    )));
                }
                if m.non_expert_params_b >= m.total_params_b {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: non_expert_params_b must be below total_params_b",
                        m.id
                    )));
                }
            }
            if m.variants.is_empty() {
                return Err(Error::InvalidCatalog(format!("{}: no variants", m.id)));
            }
            for v in &m.variants {
                if v.size_mb == 0 || v.bpw <= 0.0 {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: variant {} needs size_mb > 0 and bpw > 0",
                        m.id, v.quant
                    )));
                }
                if !v.file_glob.ends_with(".gguf") {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: variant {} file_glob must end with .gguf",
                        m.id, v.quant
                    )));
                }
            }
            for (tier, quant) in &m.tier_variant {
                tier.parse::<Tier>().map_err(|_| {
                    Error::InvalidCatalog(format!(
                        "{}: tier_variant key '{tier}' is not T0..T3",
                        m.id
                    ))
                })?;
                if m.variant(quant).is_none() {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: tier_variant for {tier} names unknown quant '{quant}'",
                        m.id
                    )));
                }
            }
            if let Some(orig) = m.yarn_orig_ctx {
                if orig == 0 || orig >= m.native_ctx {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: yarn_orig_ctx must be below native_ctx",
                        m.id
                    )));
                }
            }
            if m.floor.is_empty() {
                return Err(Error::InvalidCatalog(format!(
                    "{}: empty floor table",
                    m.id
                )));
            }
            let mut prev: Option<(u32, Floor)> = None;
            for (ctx, floor) in &m.floor {
                if *ctx > m.native_ctx {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: floor entry {ctx} exceeds native ctx {}",
                        m.id, m.native_ctx
                    )));
                }
                if floor.vram_mb == 0 || floor.ram_mb == 0 {
                    return Err(Error::InvalidCatalog(format!(
                        "{}: floor at {ctx} must be non-zero",
                        m.id
                    )));
                }
                if let Some((pctx, pf)) = prev {
                    if floor.vram_mb < pf.vram_mb || floor.ram_mb < pf.ram_mb {
                        return Err(Error::InvalidCatalog(format!(
                            "{}: floor must not shrink with context ({pctx} -> {ctx})",
                            m.id
                        )));
                    }
                }
                prev = Some((*ctx, *floor));
            }
        }
        for d in &self.draft_models {
            if !d.hf_repo.contains('/') || !d.file_glob.ends_with(".gguf") {
                return Err(Error::InvalidCatalog(format!(
                    "draft {}: bad hf_repo or file_glob",
                    d.id
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalog_is_valid() {
        let cat = Catalog::embedded().expect("embedded catalog must validate");
        assert!(
            cat.models.len() >= 5,
            "catalog should carry the five headline models"
        );
        assert!(
            cat.draft("qwen3-0.6b").is_some(),
            "draft model is required for speculation"
        );
    }

    #[test]
    fn catalog_contains_the_headline_models() {
        let cat = Catalog::embedded().unwrap();
        for id in [
            "gpt-oss-20b",
            "gpt-oss-120b",
            "qwen3-30b-a3b",
            "qwen3-4b",
            "qwen2.5-7b-instruct",
        ] {
            assert!(cat.get(id).is_some(), "missing {id}");
        }
    }

    #[test]
    fn kv_quantization_cuts_cache_by_about_half() {
        let cat = Catalog::embedded().unwrap();
        let m = cat.get("gpt-oss-20b").unwrap();
        let f16 = m.kv_bytes(65_536, KvType::F16);
        let q8 = m.kv_bytes(65_536, KvType::Q8_0);
        assert!(q8 < f16);
        // q8_0 stores ~1.06 B/element against 2 B for f16.
        let ratio = q8 as f64 / f16 as f64;
        assert!((ratio - 0.53).abs() < 0.02, "unexpected q8 ratio {ratio}");
        // At 64K this must be a gigabyte-class saving, not a rounding error.
        assert!(f16 - q8 > 800 * 1024 * 1024);
    }

    #[test]
    fn moe_models_are_flagged_and_have_experts() {
        let cat = Catalog::embedded().unwrap();
        let m = cat.get("gpt-oss-20b").unwrap();
        assert!(m.is_moe());
        assert_eq!(m.n_experts, 32);
        assert_eq!(m.n_moe_layers, 24);
    }

    #[test]
    fn gpt_oss_variants_are_the_ones_that_exist() {
        // Both gpt-oss repos publish MXFP4 only; a catalog advertising IQ2/IQ3
        // builds of them sends the downloader after files nobody uploaded.
        let cat = Catalog::embedded().unwrap();
        let m = cat.get("gpt-oss-20b").unwrap();
        assert_eq!(m.variants.len(), 1);
        assert_eq!(m.variants[0].quant, "MXFP4");
        assert!(m.variants[0].file_glob.contains("MXFP4"));
        assert!(
            m.variants[0].size_mb > 11_000,
            "the real 20B file is ~11.3 GiB"
        );
    }

    #[test]
    fn rejects_catalog_with_shrinking_floors() {
        let mut cat = Catalog::embedded().unwrap();
        let m = cat
            .models
            .iter_mut()
            .find(|m| m.id == "gpt-oss-20b")
            .unwrap();
        let f = m.floor.get_mut(&32_768).unwrap();
        f.vram_mb = 1;
        assert!(cat.verify().is_err());
    }

    #[test]
    fn variant_within_picks_best_fitting() {
        let cat = Catalog::embedded().unwrap();
        let m = cat.get("qwen2.5-7b-instruct").unwrap();
        let tight = m.variant_within(3500 * 1024 * 1024);
        assert_eq!(tight.quant, "IQ3_XS");
        let loose = m.variant_within(5000 * 1024 * 1024);
        assert_eq!(loose.quant, "Q4_K_M");
        // Below every variant we still return the smallest instead of panicking.
        let none = m.variant_within(1);
        assert!(!none.quant.is_empty());
    }
}
