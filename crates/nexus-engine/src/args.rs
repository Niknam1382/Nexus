//! Builds the `llama-server` command line.
//!
//! This is the only place that knows llama.cpp's flags. Every value comes from the
//! planner, so the flags are a pure function of (machine, model, context, settings)
//! — which is what makes them testable without a GPU.

use std::path::PathBuf;

use nexus_core::catalog::{KvType, ModelSpec};
use nexus_core::config::NexusConfig;
use nexus_core::hardware::HardwareInfo;
use nexus_core::plan::Plan;

/// llama-server always binds to loopback: the public API is Nexus's proxy on
/// 11435, and the engine must never be reachable directly.
pub const ENGINE_HOST: &str = "127.0.0.1";

#[derive(Debug, Clone)]
pub struct LaunchRequest<'a> {
    pub model: &'a ModelSpec,
    pub plan: &'a Plan,
    pub cfg: &'a NexusConfig,
    pub hw: &'a HardwareInfo,
    pub model_path: PathBuf,
    pub draft_path: Option<PathBuf>,
    pub port: u16,
}

/// Full argv (without argv[0]) for llama-server.
pub fn build_args(req: &LaunchRequest<'_>) -> Vec<String> {
    let plan = req.plan;
    let cfg = req.cfg;
    let mut a: Vec<String> = Vec::with_capacity(48);

    push(&mut a, "--model", req.model_path.display());
    push(&mut a, "--alias", &req.model.id);
    push(&mut a, "--host", ENGINE_HOST);
    push(&mut a, "--port", req.port);
    push(&mut a, "--ctx-size", plan.ctx);
    push(&mut a, "-ngl", plan.n_gpu_layers);

    // Static MoE expert pinning. `-ncmoe N` keeps the experts of the first N MoE
    // layers on the CPU; the rest stay pinned in VRAM for the whole session.
    if req.model.is_moe() {
        push(&mut a, "-ncmoe", plan.n_cpu_moe);
    }

    a.push("-fa".into());
    a.push(if cfg.flash_attention { "on" } else { "off" }.into());

    // KV quantization is the difference between 64K fitting and OOMing on 4 GB.
    push(&mut a, "-ctk", plan.kv.llama_flag());
    push(&mut a, "-ctv", plan.kv.llama_flag());

    let threads = thread_count(req);
    push(&mut a, "--threads", threads);
    push(&mut a, "--threads-batch", threads);
    push(&mut a, "--batch-size", cfg.batch_size);
    push(&mut a, "--ubatch-size", cfg.ubatch_size);
    push(&mut a, "--parallel", cfg.parallel.max(1));

    // Prompt cache reuse: the agent's system prompt + tools are re-sent on every
    // turn, and this is what makes turn 2 at 64K dramatically cheaper than turn 1.
    if cfg.cache_reuse > 0 {
        push(&mut a, "--cache-reuse", cfg.cache_reuse);
    }

    // Required for the OpenAI tool-calling path: applies the model's chat template
    // including tool definitions.
    a.push("--jinja".into());

    // llama.cpp b12870 / v1.1.0-dev replaced `--mmap`, `--no-mmap` and
    // `--direct-io` with a single `-lm/--load-mode`. `auto` already means mmap when
    // the device supports it, so Nexus's three intents map directly onto it:
    //   mmap → page-cache sharing with the experts that stream from disk
    //   none → read the weights into RAM and keep them there
    //   dio  → direct I/O for a model larger than the page cache
    let load_mode = if plan.disk_streaming && cfg.mmap {
        "dio"
    } else if cfg.mmap {
        "mmap"
    } else {
        "none"
    };
    push(&mut a, "--load-mode", load_mode);

    if req.model.needs_yarn(plan.ctx) {
        if let Some(orig) = req.model.yarn_orig_ctx {
            let scale = (plan.ctx as f64 / orig as f64).max(1.0);
            push(&mut a, "--rope-scaling", "yarn");
            push(&mut a, "--rope-scale", format!("{scale:.3}"));
            push(&mut a, "--yarn-orig-ctx", orig);
        }
    }

    if plan.speculative {
        if let Some(draft) = &req.draft_path {
            push(&mut a, "--model-draft", draft.display());
            // `--draft-max` / `--draft-min` were removed upstream (now
            // `--spec-draft-n-max` / `--spec-draft-n-min`, defaults 3 and 0). Nexus
            // no longer emits them: one arg builder has to serve every llama.cpp
            // release a user might have, and the upstream defaults are what the
            // removed flags used to be set to. `--model-draft`, `--gpu-layers-draft`
            // and `--draft-p-min` are still accepted by current builds.
            push(&mut a, "--draft-p-min", "0.55");
            // Keep the draft out of VRAM unless there is real headroom left.
            let draft_ngl = if req.hw.gpu.usable_vram_mb(cfg.vram_reserve_mb) > 6_000 {
                1_000
            } else {
                0
            };
            push(&mut a, "--gpu-layers-draft", draft_ngl);
        }
    }

    a
}

/// Threads for the CPU side. On a hybrid laptop the P-cores are what matter; the
/// planner's expert traffic is bandwidth bound, so oversubscribing the CPU hurts.
fn thread_count(req: &LaunchRequest<'_>) -> usize {
    let base = req.cfg.effective_threads(req.hw);
    if req.plan.n_cpu_moe == req.plan.n_moe_layers && req.model.is_moe() {
        // Every expert is on the CPU: use all physical cores.
        base.max(2).min(req.hw.physical_cores.max(2))
    } else {
        // Hybrid Intel CPUs: use P-cores + some E-cores for expert compute.
        // The i5-12450H has 4 P-cores + 4 E-cores. Use 6 threads to balance
        // cache locality (P-cores) with parallel expert compute (E-cores).
        let hw_threads = base.max(2);
        if req.model.is_moe() && req.plan.n_cpu_moe > 0 {
            (hw_threads + 1).min(req.hw.logical_cores.max(2))
        } else {
            hw_threads
        }
    }
}

fn push(a: &mut Vec<String>, key: &str, value: impl ToString) {
    a.push(key.to_string());
    a.push(value.to_string());
}

/// Human-readable form for logs and `nexus engine flags`.
pub fn format_args(args: &[String]) -> String {
    args.iter()
        .map(|s| {
            if s.contains(' ') {
                format!("\"{s}\"")
            } else {
                s.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Which KV type a plan was built with, for the API's `X-Nexus-KV` header.
pub fn kv_label(kv: KvType) -> &'static str {
    kv.llama_flag()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::catalog::Catalog;
    use nexus_core::hardware::{DiskKind, HardwareInfo, Tier};
    use nexus_core::plan::{plan, PlanRequest};

    fn fixture(model_id: &str, ctx: u32, variant: Option<&str>) -> (Catalog, HardwareInfo, Plan) {
        let cat = Catalog::embedded().unwrap();
        let hw = HardwareInfo::reference_t0();
        let mut req = PlanRequest::new(model_id, ctx);
        req.variant = variant.map(str::to_string);
        let plan = plan(&hw, &cat, &req).unwrap();
        (cat, hw, plan)
    }

    #[test]
    fn t0_flags_reflect_the_plan() {
        let (cat, hw, plan) = fixture("gpt-oss-20b", 65_536, None);
        let model = cat.get("gpt-oss-20b").unwrap();
        let cfg = NexusConfig::default();
        let args = build_args(&LaunchRequest {
            model,
            plan: &plan,
            cfg: &cfg,
            hw: &hw,
            model_path: ".nexus/models/gpt-oss-20b.gguf".into(),
            draft_path: None,
            port: 11436,
        });
        let joined = format_args(&args);
        assert!(
            joined.contains("-ctk q8_0"),
            "KV quant must be on: {joined}"
        );
        assert!(joined.contains("-ctv q8_0"), "{joined}");
        assert!(joined.contains("-fa on"), "{joined}");
        assert!(joined.contains("--ctx-size 65536"), "{joined}");
        assert!(
            joined.contains(&format!("-ngl {}", plan.n_gpu_layers)),
            "{joined}"
        );
        assert!(
            joined.contains(&format!("-ncmoe {}", plan.n_cpu_moe)),
            "{joined}"
        );
        assert!(joined.contains("--cache-reuse 256"), "{joined}");
        assert!(joined.contains("--jinja"), "{joined}");
        assert!(joined.contains("--load-mode mmap"), "{joined}");
        assert!(
            !joined.contains("--direct-io") && !joined.contains("--no-mmap"),
            "removed llama.cpp flags must never be emitted: {joined}"
        );
        assert!(
            joined.contains("--host 127.0.0.1"),
            "engine must stay on loopback"
        );
        assert!(!joined.contains("--model-draft"), "speculation is opt-in");
        assert!(
            !joined.contains("--direct-io"),
            "no streaming for a resident model"
        );
    }

    #[test]
    fn quantized_kv_can_be_switched_off() {
        let (cat, hw, mut plan) = fixture("gpt-oss-20b", 32_768, None);
        plan.kv = KvType::F16;
        let model = cat.get("gpt-oss-20b").unwrap();
        let cfg = NexusConfig::default();
        let args = build_args(&LaunchRequest {
            model,
            plan: &plan,
            cfg: &cfg,
            hw: &hw,
            model_path: "m.gguf".into(),
            draft_path: None,
            port: 1,
        });
        let joined = format_args(&args);
        assert!(joined.contains("-ctk f16"));
        assert!(!joined.contains("q8_0"));
    }

    #[test]
    fn streaming_models_get_direct_io() {
        let cat = Catalog::embedded().unwrap();
        let hw = HardwareInfo::reference_t0();
        let plan = plan(&hw, &cat, &PlanRequest::new("gpt-oss-120b", 65_536)).unwrap();
        assert!(plan.disk_streaming);
        let model = cat.get("gpt-oss-120b").unwrap();
        let cfg = NexusConfig::default();
        let joined = format_args(&build_args(&LaunchRequest {
            model,
            plan: &plan,
            cfg: &cfg,
            hw: &hw,
            model_path: "big.gguf".into(),
            draft_path: None,
            port: 1,
        }));
        assert!(joined.contains("--load-mode dio"), "{joined}");
    }

    #[test]
    fn speculative_decoding_adds_draft_flags() {
        let (cat, hw, mut plan) = fixture("gpt-oss-20b", 32_768, None);
        plan.speculative = true;
        let model = cat.get("gpt-oss-20b").unwrap();
        let cfg = NexusConfig::default();
        let joined = format_args(&build_args(&LaunchRequest {
            model,
            plan: &plan,
            cfg: &cfg,
            hw: &hw,
            model_path: "m.gguf".into(),
            draft_path: Some("draft.gguf".into()),
            port: 1,
        }));
        assert!(joined.contains("--model-draft draft.gguf"), "{joined}");
        assert!(joined.contains("--draft-p-min"), "{joined}");
        assert!(
            !joined.contains("--draft-max") && !joined.contains("--draft-min"),
            "draft tuning flags were removed upstream: {joined}"
        );
    }

    #[test]
    fn yarn_is_enabled_past_the_training_window() {
        let (cat, hw, plan) = fixture("qwen2.5-7b-instruct", 65_536, Some("Q4_K_M"));
        assert!(plan.ctx > 32_768);
        let model = cat.get("qwen2.5-7b-instruct").unwrap();
        let cfg = NexusConfig::default();
        let joined = format_args(&build_args(&LaunchRequest {
            model,
            plan: &plan,
            cfg: &cfg,
            hw: &hw,
            model_path: "dense.gguf".into(),
            draft_path: None,
            port: 1,
        }));
        assert!(joined.contains("--rope-scaling yarn"), "{joined}");
        assert!(joined.contains("--yarn-orig-ctx 32768"), "{joined}");
    }

    #[test]
    fn t3_fully_offloads_layers() {
        let cat = Catalog::embedded().unwrap();
        let hw =
            HardwareInfo::synthetic(Tier::T3, 24_576, 65_536, "RTX 4090", 60.0, DiskKind::Nvme);
        let plan = plan(&hw, &cat, &PlanRequest::new("gpt-oss-20b", 65_536)).unwrap();
        assert_eq!(plan.n_gpu_layers, 24);
        assert!(plan.n_cpu_moe < 24);
    }
}
