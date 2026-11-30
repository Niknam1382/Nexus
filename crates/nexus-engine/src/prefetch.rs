//! Router-aware expert prefetch.
//!
//! When a MoE model streams its experts from disk, decode speed is decided by how
//! often the next token's experts are already in the page cache. Nexus keeps a
//! persisted per-layer heat map (which MoE layers the router actually hits, and how
//! broadly) and warms the hottest expert tensor ranges before generation starts.
//!
//! The map is fed by two sources:
//!
//! * **Router traces** — if the user's llama.cpp build logs per-layer expert
//!   selections, [`ExpertHeat::note_router_line`] parses them.
//! * **Served-token telemetry** — the proxy records which layers the graph touched
//!   via [`ExpertHeat::note_layer`] when a build exposes it.
//!
//! Without either, the map is empty and the prefetcher falls back to warming
//! *all* expert tensors in offset order until the budget is spent — still better
//! than a cold first token, because it front-loads the file read that page-fault
//! handling would otherwise serialise. The effect is documented as unmeasured in
//! `docs/ARCHITECTURE.md`; do not put a number on it in the README.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nexus_core::gguf::GgufInfo;
use serde::{Deserialize, Serialize};

use crate::ssd;

/// Persisted expert access statistics.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExpertHeat {
    /// `"blk.12"` -> number of observed router selections in that layer.
    pub layers: BTreeMap<String, u64>,
    /// `"blk.12.expert.103"` -> selections of one expert, when traces provide them.
    pub experts: BTreeMap<String, u64>,
    pub observations: u64,
}

impl ExpertHeat {
    pub fn load(dir: &Path) -> Self {
        let path = heat_path(dir);
        match std::fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        nexus_core::paths::ensure_dir(dir)?;
        let path = heat_path(dir);
        let raw = serde_json::to_string(self).unwrap_or_else(|_| "{}".into());
        std::fs::write(path, raw)
    }

    pub fn note_layer(&mut self, layer: u32) {
        self.note_layer_count(layer, 1);
    }

    pub fn note_layer_count(&mut self, layer: u32, hits: u64) {
        *self.layers.entry(format!("blk.{layer}")).or_insert(0) += hits;
        self.observations += hits;
    }

    pub fn note_expert(&mut self, layer: u32, expert: u32) {
        *self
            .experts
            .entry(format!("blk.{layer}.expert.{expert}"))
            .or_insert(0) += 1;
        self.note_layer(layer);
    }

    /// Parse a llama.cpp-style router trace line, e.g.
    /// `llama_model_router: layer 12, experts 3 5 91`. Returns true if parsed.
    pub fn note_router_line(&mut self, line: &str) -> bool {
        let lower = line.to_ascii_lowercase();
        if !(lower.contains("expert") && lower.contains("layer")) {
            return false;
        }
        let mut layer: Option<u32> = None;
        let mut experts: Vec<u32> = Vec::new();
        for token in line.split(|c: char| !c.is_ascii_digit()) {
            if token.is_empty() {
                continue;
            }
            let Ok(value) = token.parse::<u32>() else {
                continue;
            };
            if layer.is_none() {
                layer = Some(value);
            } else {
                experts.push(value);
            }
        }
        let Some(layer) = layer else { return false };
        if experts.is_empty() {
            self.note_layer(layer);
        } else {
            for e in experts {
                self.note_expert(layer, e);
            }
        }
        true
    }

    /// Weight for a tensor name: exact expert hits if known, else its layer's heat.
    pub fn weight_for(&self, tensor_name: &str) -> u64 {
        if let Some(w) = self.experts.get(tensor_name).or_else(|| {
            self.experts
                .iter()
                .find(|(k, _)| tensor_name.starts_with(k.as_str()))
                .map(|(_, v)| v)
        }) {
            return *w;
        }
        let layer = layer_prefix(tensor_name);
        layer
            .and_then(|l| self.layers.get(&l).copied())
            .unwrap_or(0)
    }
}

fn heat_path(dir: &Path) -> PathBuf {
    dir.join("expert_heat.json")
}

/// `"blk.12.ffn_gate_exps.weight"` -> `"blk.12"`.
fn layer_prefix(name: &str) -> Option<String> {
    let mut parts = name.split('.');
    let head = parts.next()?;
    let idx = parts.next()?;
    if head != "blk" || idx.is_empty() {
        return None;
    }
    Some(format!("blk.{idx}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefetchRange {
    pub offset: u64,
    pub len: u64,
    pub tensor: String,
}

/// Choose expert tensor ranges to warm, hottest first, within a byte budget.
pub fn select_ranges(info: &GgufInfo, budget_bytes: u64, heat: &ExpertHeat) -> Vec<PrefetchRange> {
    let mut candidates: Vec<(&nexus_core::gguf::TensorInfo, u64)> = info
        .expert_tensors()
        .map(|t| (t, heat.weight_for(&t.name)))
        .collect();
    // Hottest layers first; ties broken by size (larger tensors amortise better) and
    // then by file order so reads stay sequential.
    candidates.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.0.size.cmp(&a.0.size))
            .then_with(|| a.0.offset.cmp(&b.0.offset))
    });

    let mut ranges = Vec::new();
    let mut used = 0u64;
    for (tensor, _) in candidates {
        if tensor.size == 0 {
            continue;
        }
        if used + tensor.size > budget_bytes {
            continue;
        }
        used += tensor.size;
        ranges.push(PrefetchRange {
            offset: info.data_start + tensor.offset,
            len: tensor.size,
            tensor: tensor.name.clone(),
        });
    }
    ranges.sort_by_key(|r| r.offset);
    ranges
}

/// Warm the selected ranges on a blocking thread. Returns bytes read.
pub async fn warm_experts(
    model_path: PathBuf,
    info: GgufInfo,
    budget_bytes: u64,
    heat: ExpertHeat,
    sleep_ms: u64,
) -> std::io::Result<u64> {
    tokio::task::spawn_blocking(move || {
        let ranges = select_ranges(&info, budget_bytes, &heat);
        let mut total = 0u64;
        for r in ranges {
            total += ssd::warm_range(&model_path, r.offset, r.len, sleep_ms)?;
        }
        Ok(total)
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(format!("prefetch task failed: {e}"))))
}

/// Fire-and-forget prefetch with a hard cap, used on engine start.
pub fn spawn_background_warm(model_path: PathBuf, budget_bytes: u64, sleep_ms: u64) {
    tokio::spawn(async move {
        let info = match tokio::task::spawn_blocking({
            let path = model_path.clone();
            move || GgufInfo::read(&path)
        })
        .await
        {
            Ok(Ok(info)) => info,
            _ => return,
        };
        let heat = ExpertHeat::load(&nexus_core::paths::data_dir());
        match warm_experts(model_path, info, budget_bytes, heat, sleep_ms).await {
            Ok(bytes) => tracing::info!(bytes, "warmed expert page cache"),
            Err(e) => tracing::debug!(error = %e, "expert prefetch skipped"),
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heat() -> ExpertHeat {
        let mut h = ExpertHeat::default();
        for _ in 0..10 {
            h.note_layer(3);
        }
        h.note_layer(7);
        h
    }

    #[test]
    fn layer_prefix_extracts_block_index() {
        assert_eq!(
            layer_prefix("blk.12.ffn_gate_exps.weight").as_deref(),
            Some("blk.12")
        );
        assert_eq!(layer_prefix("token_embd.weight"), None);
    }

    #[test]
    fn parses_router_trace_lines() {
        let mut h = ExpertHeat::default();
        assert!(h.note_router_line("router: layer 4 experts 12 90 3"));
        assert_eq!(h.weight_for("blk.4.ffn_down_exps.weight"), 3);
        assert!(h.experts.contains_key("blk.4.expert.90"));
        assert!(!h.note_router_line("llama_model_loader: loaded meta data"));
    }

    #[test]
    fn heat_round_trips_on_disk() {
        let dir = std::env::temp_dir().join(format!("nexus-heat-{}", std::process::id()));
        let h = heat();
        h.save(&dir).unwrap();
        let back = ExpertHeat::load(&dir);
        assert_eq!(back.weight_for("blk.3.ffn_gate_exps.weight"), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ranges_respect_the_budget_and_prefer_hot_layers() {
        // Build a synthetic GGUF description without touching disk.
        let info = GgufInfo {
            version: 3,
            tensor_count: 4,
            metadata: Default::default(),
            data_start: 1024,
            file_size: 1_000_000,
            tensors: vec![
                nexus_core::gguf::TensorInfo {
                    name: "blk.3.ffn_gate_exps.weight".into(),
                    dims: vec![128, 64],
                    offset: 0,
                    size: 10_000,
                    ggml_type: 8,
                },
                nexus_core::gguf::TensorInfo {
                    name: "blk.7.ffn_gate_exps.weight".into(),
                    dims: vec![128, 64],
                    offset: 10_000,
                    size: 10_000,
                    ggml_type: 8,
                },
                nexus_core::gguf::TensorInfo {
                    name: "token_embd.weight".into(),
                    dims: vec![128, 64],
                    offset: 20_000,
                    size: 10_000,
                    ggml_type: 1,
                },
            ],
        };
        let ranges = select_ranges(&info, 15_000, &heat());
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].tensor, "blk.3.ffn_gate_exps.weight");
        assert_eq!(ranges[0].offset, 1024);

        let all = select_ranges(&info, 1_000_000, &heat());
        assert_eq!(all.len(), 2, "non-expert tensors must never be prefetched");
        assert!(all[0].offset <= all[1].offset, "ranges must be ordered");
    }
}
