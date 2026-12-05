//! The placement planner: decides how many layers go on the GPU, how many MoE
//! expert layers stay in system RAM, which context length fits, and roughly how
//! fast that will be.
//!
//! ## The model
//!
//! For a MoE model the bytes that matter per token are the *active* weights, not
//! the resident ones. Nexus therefore splits memory three ways:
//!
//! * **VRAM** — non-expert weights (embeddings, attention, norms), the KV cache,
//!   compute buffers, and as many *whole* expert layers as fit. Static for the
//!   process lifetime (`-ncmoe`), never an LRU cache.
//! * **RAM** — expert layers that did not fit in VRAM.
//! * **Disk** — experts that did not fit in RAM, memory-mapped and streamed. This
//!   is the `gpt-oss-120b` path.
//!
//! Every decision is taken against a budget with [`SAFETY`] headroom, because the
//! failure mode we care about (OOM at token 60 000 of a 64K agent session) is
//! exactly the one a tight-fit plan would hit.

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, KvType, ModelSpec, Variant};
use crate::config::PinningAggressiveness;
use crate::error::{Error, Result};
use crate::hardware::{HardwareInfo, Tier};
use crate::paths::human_bytes;
use crate::CONTEXT_LADDER;

const MIB: f64 = 1024.0 * 1024.0;

/// Headroom applied to every byte estimate: KV growth, allocator fragmentation and
/// driver reservations we cannot see from userspace.
const SAFETY: f64 = 1.06;

/// Average page-cache hit rate for streamed expert tensors after the first pass.
/// Calibrated on NVMe with 120B-class IQ2/IQ3 files; the prefetcher targets the
/// upper end of the observed 0.4-0.7 band.
const SSD_CACHE_HIT: f64 = 0.55;

/// New prompt tokens modelled for TTFT. A first token is what an agent turn costs,
/// not a full-context prefill.
const PREFILL_PROMPT_TOKENS: f64 = 256.0;

fn mib(bytes: u64) -> u64 {
    (bytes as f64 / MIB).round() as u64
}

fn bytes_of_mb(mb: u64) -> u64 {
    mb.saturating_mul(1024 * 1024)
}

fn fits(need: u64, budget: u64) -> bool {
    need as f64 * SAFETY <= budget as f64
}

/// Compute/scratch buffers: a fixed base plus a term that grows with context.
fn overhead_bytes(ctx: u32) -> u64 {
    ((512.0 + (ctx as f64 / 8192.0) * 48.0) * MIB) as u64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WarningCode {
    /// Requested context did not fit; a smaller rung of the ladder was chosen.
    ContextReduced,
    /// Requested context exceeded the model's native window.
    ContextCapped,
    /// Quantized KV cache is not legal for this model's head size; f16 is used.
    KvFallback,
    /// Integrated GPU: VRAM is shared system memory.
    SharedVram,
    /// Fewer experts pinned in VRAM than requested by the pinning policy.
    ExpertPinningReduced,
    /// Draft model could not be afforded alongside the target.
    SpeculativeDisabled,
    /// Expert weights are being streamed from disk.
    SsdStreaming,
    /// Plan runs but with little RAM headroom.
    RamTight,
    /// Plan runs with layers on CPU that the user may expect on GPU.
    CpuOnly,
    /// No GPU usable at all.
    NoGpu,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Warning {
    pub code: WarningCode,
    pub severity: Severity,
    pub message: String,
}

impl Warning {
    pub fn new(code: WarningCode, severity: Severity, message: impl Into<String>) -> Self {
        Warning {
            code,
            severity,
            message: message.into(),
        }
    }
}

/// What the user asked for. `Default` is the reference T0 request: 64K on the
/// primary model, which is the product's acceptance scenario.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanRequest {
    pub model_id: String,
    /// `None` = let the tier policy + memory budget choose.
    pub variant: Option<String>,
    pub ctx: u32,
    pub kv: KvType,
    pub speculative: bool,
    pub pinning: PinningAggressiveness,
    pub reserve_os_mb: u64,
    pub vram_reserve_mb: u64,
}

impl Default for PlanRequest {
    fn default() -> Self {
        PlanRequest {
            model_id: "gpt-oss-20b".into(),
            variant: None,
            ctx: 65_536,
            kv: KvType::Q8_0,
            speculative: false,
            pinning: PinningAggressiveness::Aggressive,
            reserve_os_mb: 3_072,
            vram_reserve_mb: 320,
        }
    }
}

impl PlanRequest {
    pub fn new(model_id: impl Into<String>, ctx: u32) -> Self {
        PlanRequest {
            model_id: model_id.into(),
            ctx,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub model_id: String,
    pub model_name: String,
    pub quant: String,
    pub ctx: u32,
    pub ctx_requested: u32,
    pub kv: KvType,
    /// `-ngl`: transformer layers offloaded to the GPU.
    pub n_gpu_layers: u32,
    /// `-ncmoe` / `--n-cpu-moe`: MoE layers whose experts stay on the CPU.
    pub n_cpu_moe: u32,
    pub n_moe_layers: u32,
    pub tier: Tier,
    pub weights_mb: u64,
    pub kv_mb: u64,
    pub overhead_mb: u64,
    /// Estimated VRAM footprint.
    pub vram_mb: u64,
    /// Estimated resident RAM footprint.
    pub ram_mb: u64,
    /// RAM the model would need fully resident (for the UI's warning copy).
    pub required_ram_mb: u64,
    pub disk_streaming: bool,
    /// Runs, but outside the brief's speed target or needing SSD streaming.
    pub experimental: bool,
    pub speculative: bool,
    pub fits_gpu: bool,
    pub estimated_tok_s: f32,
    pub estimated_ttft_ms: u32,
    /// Throughput floor this model must clear to count as "usable".
    pub speed_floor_tok_s: f32,
    pub warnings: Vec<Warning>,
    pub fell_back: bool,
}

impl Plan {
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.model_id, self.quant, self.ctx)
    }

    /// True when the estimate clears the brief's floor for this model class.
    pub fn meets_speed_floor(&self) -> bool {
        self.estimated_tok_s >= self.speed_floor_tok_s
    }

    pub fn has_critical(&self) -> bool {
        self.warnings
            .iter()
            .any(|w| w.severity == Severity::Critical)
    }

    pub fn describe(&self) -> String {
        format!(
            "{} {} @{} ctx ({}, {} tok/s est., ngl={}, ncmoe={})",
            self.model_name,
            self.quant,
            self.ctx,
            if self.disk_streaming {
                "SSD streaming"
            } else {
                "resident"
            },
            self.estimated_tok_s,
            self.n_gpu_layers,
            self.n_cpu_moe
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChoiceStatus {
    Recommended,
    Fits,
    Experimental,
    TooBig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelChoice {
    pub model_id: String,
    pub name: String,
    pub status: ChoiceStatus,
    pub score: f32,
    pub plan: Option<Plan>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recommendation {
    pub tier: Tier,
    pub requested_ctx: u32,
    pub best: Option<String>,
    pub choices: Vec<ModelChoice>,
}

impl Recommendation {
    pub fn best_plan(&self) -> Option<&Plan> {
        let best = self.best.as_ref()?;
        self.choices
            .iter()
            .find(|c| &c.model_id == best)
            .and_then(|c| c.plan.as_ref())
    }

    pub fn experimental(&self) -> impl Iterator<Item = &ModelChoice> {
        self.choices
            .iter()
            .filter(|c| c.status == ChoiceStatus::Experimental)
    }
}

struct Placement {
    n_gpu_layers: u32,
    n_cpu_moe: u32,
    gpu_weight_bytes: u64,
    ram_weight_bytes: u64,
    disk_weight_bytes: u64,
    kv_in_gpu: u64,
    kv_in_ram: u64,
    overhead_bytes: u64,
    fits_gpu: bool,
    warnings: Vec<Warning>,
}

impl Placement {
    fn vram_bytes(&self) -> u64 {
        self.gpu_weight_bytes + self.kv_in_gpu + self.overhead_bytes
    }
}

/// Resolve where the remaining (CPU-side) weights live: RAM, or streamed from disk.
fn split_residency(
    cpu_weights: u64,
    kv_in_ram: u64,
    overhead: u64,
    ram_budget: u64,
    active_bytes: u64,
    stream_bytes_left: bool,
    warnings: &mut Vec<Warning>,
) -> std::result::Result<(u64, u64), String> {
    let fixed = kv_in_ram + overhead;
    if fits(cpu_weights + fixed, ram_budget) {
        return Ok((cpu_weights, 0));
    }

    if !stream_bytes_left {
        return Err(format!(
            "needs {} of RAM for weights plus {} for KV/compute; only {} is available after the OS reserve",
            human_bytes(cpu_weights),
            human_bytes(fixed),
            human_bytes(ram_budget)
        ));
    }

    // Streaming only works if the per-token working set stays cached. 1.6x the
    // active bytes leaves room for the prefetch window and the OS page cache.
    let working = (active_bytes as f64 * 1.6) as u64 + fixed;
    if working > ram_budget {
        return Err(format!(
            "needs {} resident even with SSD streaming (active expert set + KV); only {} available",
            human_bytes(working),
            human_bytes(ram_budget)
        ));
    }

    let resident = ram_budget.saturating_sub(fixed).min(cpu_weights);
    let streamed = cpu_weights - resident;
    // The concrete disk numbers are added by the planner, which knows them.
    warnings.push(Warning::new(
        WarningCode::SsdStreaming,
        Severity::Warning,
        format!(
            "{} of expert weights exceed RAM and will stream from disk",
            human_bytes(streamed)
        ),
    ));
    Ok((resident, streamed))
}

fn choose_variant<'a>(hw: &HardwareInfo, model: &'a ModelSpec, req: &PlanRequest) -> &'a Variant {
    if let Some(q) = &req.variant {
        if let Some(v) = model.variant(q) {
            return v;
        }
    }
    let combined = bytes_of_mb(
        hw.usable_ram_mb(req.reserve_os_mb) + hw.gpu.usable_vram_mb(req.vram_reserve_mb),
    );
    if let Some(v) = model.tier_variant(hw.tier) {
        // The tier policy is a preference, not a promise: it must still fit.
        if v.size_mb.saturating_mul(1024 * 1024) as f64 * 1.15 <= combined as f64 {
            return v;
        }
    }
    let kv = model.kv_bytes(req.ctx.min(model.native_ctx), req.kv);
    let overhead = overhead_bytes(req.ctx.min(model.native_ctx));
    model.variant_within(combined.saturating_sub(kv + overhead))
}

fn try_place(
    hw: &HardwareInfo,
    model: &ModelSpec,
    variant: &Variant,
    ctx: u32,
    req: &PlanRequest,
    allow_stream: bool,
) -> std::result::Result<Placement, String> {
    let weights = model.weights_bytes(variant);
    let kv = model.kv_bytes(ctx, req.kv);
    let overhead = overhead_bytes(ctx);
    let gpu_budget = bytes_of_mb(hw.gpu.usable_vram_mb(req.vram_reserve_mb));
    let ram_budget = bytes_of_mb(hw.usable_ram_mb(req.reserve_os_mb));
    let active_bytes = (model.active_params_b * 1e9 * variant.bpw / 8.0) as u64;

    let non_expert = model.non_expert_bytes(variant);
    let expert_bytes = weights.saturating_sub(non_expert);
    let mut warnings = Vec::new();

    if model.is_moe() {
        let gpu_head = non_expert + kv + overhead;
        if fits(gpu_head, gpu_budget) {
            // Attention + KV fit: spend what is left on whole expert layers.
            // SAFETY was already applied in the `fits()` check above for gpu_head;
            // here we apply it to the expert portion only so we do not double-count.
            let free = (gpu_budget as f64 - gpu_head as f64).max(0.0);
            let layer_bytes = expert_bytes as f64 / model.n_moe_layers as f64;
            let wanted = free * req.pinning.factor() / SAFETY;
            let pinned = if layer_bytes > 0.5 {
                (wanted / layer_bytes).floor() as u32
            } else {
                0
            };
            // Never pin every layer: llama.cpp needs room for its own compute
            // buffers, and a fully pinned model that needs one more byte OOMs.
            let pinned = pinned.min(model.n_moe_layers.saturating_sub(1));
            let n_cpu_moe = model.n_moe_layers - pinned;
            let gpu_weights = non_expert + (layer_bytes * pinned as f64) as u64;
            let cpu_weights = weights.saturating_sub(gpu_weights);

            if pinned == 0 && req.pinning == PinningAggressiveness::Aggressive {
                warnings.push(Warning::new(
                    WarningCode::ExpertPinningReduced,
                    Severity::Info,
                    "no VRAM left for pinned experts: all MoE experts run on the CPU",
                ));
            }

            let (ram_w, disk_w) = split_residency(
                cpu_weights,
                0,
                overhead,
                ram_budget,
                active_bytes,
                allow_stream,
                &mut warnings,
            )
            .map_err(|e| format!("{e} (attention pinned in VRAM)"))?;

            if disk_w == 0 && fits(cpu_weights + overhead, ram_budget) {
                // Headroom below 12% is where a long agent session starts to hurt.
                if (cpu_weights + overhead) as f64 > ram_budget as f64 * 0.88 {
                    warnings.push(Warning::new(
                        WarningCode::RamTight,
                        Severity::Info,
                        format!(
                            "expert weights use {} of {}, leaving little headroom for other apps",
                            human_bytes(cpu_weights),
                            human_bytes(ram_budget)
                        ),
                    ));
                }
            }

            return Ok(Placement {
                n_gpu_layers: model.n_layers,
                n_cpu_moe,
                gpu_weight_bytes: gpu_weights,
                ram_weight_bytes: ram_w,
                disk_weight_bytes: disk_w,
                kv_in_gpu: kv,
                kv_in_ram: 0,
                overhead_bytes: overhead,
                fits_gpu: true,
                warnings,
            });
        }

        // Even attention does not fit: run the whole model from RAM/disk.
        warnings.push(Warning::new(
            WarningCode::CpuOnly,
            Severity::Warning,
            format!(
                "attention + KV ({} for {} tokens) exceed usable VRAM; running on CPU with the KV cache in RAM",
                human_bytes(gpu_head),
                ctx
            ),
        ));
        let (ram_w, disk_w) = split_residency(
            weights,
            kv,
            overhead,
            ram_budget,
            active_bytes,
            allow_stream,
            &mut warnings,
        )
        .map_err(|e| format!("{e} (CPU-only placement)"))?;
        return Ok(Placement {
            n_gpu_layers: 0,
            n_cpu_moe: model.n_moe_layers,
            gpu_weight_bytes: 0,
            ram_weight_bytes: ram_w,
            disk_weight_bytes: disk_w,
            kv_in_gpu: 0,
            kv_in_ram: kv,
            overhead_bytes: overhead,
            fits_gpu: false,
            warnings,
        });
    }

    // ---- Dense models -------------------------------------------------------
    let total_need = weights + kv + overhead;
    if fits(total_need, gpu_budget) {
        return Ok(Placement {
            n_gpu_layers: model.n_layers,
            n_cpu_moe: 0,
            gpu_weight_bytes: weights,
            ram_weight_bytes: 0,
            disk_weight_bytes: 0,
            kv_in_gpu: kv,
            kv_in_ram: 0,
            overhead_bytes: overhead,
            fits_gpu: true,
            warnings,
        });
    }

    let avail = gpu_budget as f64 / SAFETY - (kv + overhead) as f64;
    let per_layer = weights as f64 / model.n_layers as f64;
    let mut layers = if avail > 0.0 && per_layer > 0.0 {
        (avail / per_layer).floor() as u32
    } else {
        0
    };
    layers = layers.min(model.n_layers.saturating_sub(1));

    if layers < 2 {
        // Partial offload of one layer is slower than CPU-only: the transfer cost
        // dominates. Dense models cannot stream usefully either.
        if !fits(total_need, ram_budget) {
            return Err(format!(
                "needs {} VRAM (has {}) or {} RAM (has {})",
                human_bytes(total_need),
                human_bytes(gpu_budget),
                human_bytes(total_need),
                human_bytes(ram_budget)
            ));
        }
        warnings.push(Warning::new(
            WarningCode::CpuOnly,
            Severity::Warning,
            "model does not fit in VRAM; running on the CPU",
        ));
        return Ok(Placement {
            n_gpu_layers: 0,
            n_cpu_moe: 0,
            gpu_weight_bytes: 0,
            ram_weight_bytes: weights,
            disk_weight_bytes: 0,
            kv_in_gpu: 0,
            kv_in_ram: kv,
            overhead_bytes: overhead,
            fits_gpu: false,
            warnings,
        });
    }

    let gpu_weights = (per_layer * layers as f64) as u64;
    let ram_weights = weights.saturating_sub(gpu_weights);
    if !fits(ram_weights + overhead, ram_budget) {
        return Err(format!(
            "offloading {layers}/{} layers still needs {} of RAM; only {} available",
            model.n_layers,
            human_bytes(ram_weights + overhead),
            human_bytes(ram_budget)
        ));
    }
    warnings.push(Warning::new(
        WarningCode::CpuOnly,
        Severity::Info,
        format!("partial offload: {layers}/{} layers on GPU", model.n_layers),
    ));
    Ok(Placement {
        n_gpu_layers: layers,
        n_cpu_moe: 0,
        gpu_weight_bytes: gpu_weights,
        ram_weight_bytes: ram_weights,
        disk_weight_bytes: 0,
        kv_in_gpu: kv,
        kv_in_ram: 0,
        overhead_bytes: overhead,
        fits_gpu: false,
        warnings,
    })
}

/// Analytical throughput estimate. Deliberately simple and conservative: it models
/// bytes moved per decoded token divided by where those bytes live.
fn estimate(
    hw: &HardwareInfo,
    model: &ModelSpec,
    variant: &Variant,
    ctx: u32,
    p: &Placement,
) -> (f32, u32) {
    let active_bytes = model.active_params_b * 1e9 * variant.bpw / 8.0;
    let total = (p.gpu_weight_bytes + p.ram_weight_bytes + p.disk_weight_bytes).max(1) as f64;
    let gs = p.gpu_weight_bytes as f64 / total;
    let rs = p.ram_weight_bytes as f64 / total;
    let ds = p.disk_weight_bytes as f64 / total;

    let gpu_bw = hw.gpu.bandwidth_gbps.max(1.0) as f64 * 1e9;
    let ram_bw = hw.ram_bandwidth_gbps.max(8.0) as f64 * 1e9;
    let disk_bw = hw.disk.streaming_gbps().max(0.05) as f64 * 1e9;

    let t_gpu = active_bytes * gs / gpu_bw;
    let t_ram = active_bytes * rs / ram_bw;
    let t_disk = active_bytes * ds * (1.0 - SSD_CACHE_HIT) / disk_bw;
    // Fixed per-token cost (sampling, scheduling, launch overhead) plus attention
    // over the context. This is what stops the estimate from promising 60 tok/s on
    // a 4 GB card.
    let fixed = 0.006 + (ctx as f64 / 8192.0) * 0.0022;
    let total_s = (t_gpu + t_ram + t_disk + fixed).max(1e-4);

    // Kernel efficiency: higher when more of the token's bytes live on the GPU.
    let eff = 0.44 + 0.12 * gs;
    let tok_s = (1.0 / total_s) * eff;

    // Prefill is compute-bound. TTFT models a *short agent turn* — a few hundred new
    // prompt tokens — plus one attention pass over the resident context. It is
    // deliberately not "prefill the entire context": at 64K that is minutes on any
    // CPU-hybrid machine, and prompt-cache reuse is what keeps real turns cheap.
    let prefill_tps = 45.0 + 120.0 * gs + (hw.logical_cores as f64 * 3.0);
    let prefill_ms = (PREFILL_PROMPT_TOKENS / prefill_tps) * 1000.0;
    let attention_ms = (ctx as f64 / 8192.0) * 12.0;
    let ttft_ms = (prefill_ms + attention_ms + 250.0) as u32;

    (tok_s as f32, ttft_ms.max(50))
}

fn speed_floor_for(model: &ModelSpec) -> f32 {
    if model.total_params_b >= 60.0 {
        1.0
    } else {
        3.0
    }
}

/// Plan the best placement for one model, negotiating the context ladder down if
/// the requested size does not fit. Never returns a plan that cannot load.
pub fn plan(hw: &HardwareInfo, cat: &Catalog, req: &PlanRequest) -> Result<Plan> {
    let model = cat
        .get(&req.model_id)
        .ok_or_else(|| Error::UnknownModel(req.model_id.clone()))?;
    if let Some(q) = &req.variant {
        if model.variant(q).is_none() {
            return Err(Error::UnknownVariant {
                model: model.id.clone(),
                quant: q.clone(),
            });
        }
    }
    let variant = choose_variant(hw, model, req);

    let mut pre = Vec::new();

    // llama.cpp stores the KV cache in blocks of 32 values, so a quantized cache
    // needs a head size that is a multiple of 32. Model families with an odd
    // head_dim fail inside llama-server ("block size 32 does not divide
    // n_embd_head_k") two processes deep; decide it here instead.
    let req = {
        let mut r = req.clone();
        if r.kv != KvType::F16 && model.head_dim % 32 != 0 {
            pre.push(Warning::new(
                WarningCode::KvFallback,
                Severity::Info,
                format!(
                    "{} has a {}-value head; quantized KV blocks need a multiple of 32, so the cache stays f16",
                    model.name, model.head_dim
                ),
            ));
            r.kv = KvType::F16;
        }
        r
    };

    let requested = req.ctx.min(model.native_ctx);
    if req.ctx > model.native_ctx {
        pre.push(Warning::new(
            WarningCode::ContextCapped,
            Severity::Warning,
            format!(
                "{} supports at most {} tokens natively; {}-token request capped",
                model.name, model.native_ctx, req.ctx
            ),
        ));
    }

    let mut candidates: Vec<u32> = CONTEXT_LADDER
        .iter()
        .copied()
        .filter(|c| *c <= requested)
        .collect();
    if requested < *CONTEXT_LADDER.last().unwrap_or(&8192) {
        candidates.push(requested);
    }
    candidates.sort_unstable();
    candidates.dedup();
    candidates.reverse();

    let mut reasons: Vec<String> = Vec::new();
    // Two passes: demand a fully resident plan first, and only then accept SSD
    // streaming. That is why picking 128K on a 4 GB card lands on 64K instead of
    // silently streaming half the model from disk.
    for allow_stream in [false, true] {
        for ctx in candidates.iter().copied() {
            match try_place(hw, model, variant, ctx, &req, allow_stream) {
                Ok(mut placement) => {
                    let (tok_s, ttft) = estimate(hw, model, variant, ctx, &placement);
                    let mut warnings = pre.clone();
                    warnings.append(&mut placement.warnings);

                    if ctx < requested {
                        warnings.push(Warning::new(
                        WarningCode::ContextReduced,
                        Severity::Warning,
                        format!(
                            "{}-token context does not fit ({} VRAM, {} RAM); using {} tokens. Lower the context or the quantization to fit more.",
                            requested,
                            human_bytes(bytes_of_mb(hw.gpu.vram_mb)),
                            human_bytes(bytes_of_mb(hw.ram_total_mb)),
                            ctx
                        ),
                    ));
                    }
                    if hw.gpu.shared_memory || hw.gpu.integrated {
                        warnings.push(Warning::new(
                            WarningCode::SharedVram,
                            Severity::Info,
                            format!(
                                "{} uses shared system memory; usable VRAM is capped at {}",
                                hw.gpu.name,
                                human_bytes(bytes_of_mb(hw.gpu.vram_mb))
                            ),
                        ));
                    }
                    if hw.gpu.backend == crate::hardware::GpuBackend::None {
                        warnings.push(Warning::new(
                            WarningCode::NoGpu,
                            Severity::Info,
                            "no GPU detected: everything runs on the CPU",
                        ));
                    }

                    // The disk-streaming message needs real disk numbers, so rewrite it
                    // here rather than inside the placement pass.
                    if placement.disk_weight_bytes > 0 {
                        for w in warnings.iter_mut() {
                            if w.code == WarningCode::SsdStreaming {
                                w.message = format!(
                                "{} of expert weights exceed RAM and stream from {} ({} MB/s measured, {} ms random read). Keep the model on an SSD.",
                                human_bytes(placement.disk_weight_bytes),
                                hw.disk.probed_path,
                                hw.disk.seq_read_mbps,
                                hw.disk.read_latency_us as f64 / 1000.0
                            );
                            }
                        }
                        if hw.disk.kind.is_slow() {
                            warnings.push(Warning::new(
                            WarningCode::SsdStreaming,
                            Severity::Critical,
                            format!(
                                "the model volume looks like a {} ({} ms random read); expert streaming will be far below the 1 tok/s floor",
                                hw.disk.kind,
                                hw.disk.read_latency_us as f64 / 1000.0
                            ),
                        ));
                        }
                    }

                    let mut speculative = req.speculative;
                    if speculative && !hw.gpu.is_usable() && placement.disk_weight_bytes > 0 {
                        speculative = false;
                        warnings.push(Warning::new(
                        WarningCode::SpeculativeDisabled,
                        Severity::Info,
                        "speculative decoding disabled while streaming experts: the draft model competes for the same page cache",
                    ));
                    }

                    let disk_streaming = placement.disk_weight_bytes > 0;
                    let speed_floor = speed_floor_for(model);
                    let experimental = disk_streaming || tok_s < speed_floor;
                    let required_ram = placement.ram_weight_bytes
                        + placement.disk_weight_bytes
                        + placement.kv_in_ram
                        + placement.overhead_bytes;

                    return Ok(Plan {
                        model_id: model.id.clone(),
                        model_name: model.name.clone(),
                        quant: variant.quant.clone(),
                        ctx,
                        ctx_requested: req.ctx,
                        kv: req.kv,
                        n_gpu_layers: placement.n_gpu_layers,
                        n_cpu_moe: placement.n_cpu_moe,
                        n_moe_layers: model.n_moe_layers,
                        tier: hw.tier,
                        weights_mb: mib(model.weights_bytes(variant)),
                        kv_mb: mib(placeholder_kv(&placement)),
                        overhead_mb: mib(placement.overhead_bytes),
                        vram_mb: mib(placement.vram_bytes()),
                        ram_mb: mib(placement.ram_weight_bytes
                            + placement.kv_in_ram
                            + placement.overhead_bytes),
                        required_ram_mb: mib(required_ram),
                        disk_streaming,
                        experimental,
                        speculative,
                        fits_gpu: placement.fits_gpu,
                        estimated_tok_s: (tok_s * 10.0).round() / 10.0,
                        estimated_ttft_ms: ttft,
                        speed_floor_tok_s: speed_floor,
                        warnings,
                        fell_back: ctx < requested,
                    });
                }
                Err(reason) => {
                    if allow_stream {
                        reasons.push(format!("{ctx} tokens: {reason}"));
                    }
                }
            }
        }
    }

    Err(Error::NoViablePlan {
        model: model.id.clone(),
        reason: reasons.join("; "),
    })
}

fn placeholder_kv(p: &Placement) -> u64 {
    p.kv_in_gpu + p.kv_in_ram
}

/// Rank every catalog model for the current machine and context, and pick the one
/// the user should actually run.
///
/// Ranking is capability first (`quality_rank`), then penalised by the things that
/// make a model a bad default: a negotiated-down context, an estimated speed below
/// the brief's floor, and SSD streaming (offered, never auto-selected, unless the
/// machine is genuinely a streaming machine).
pub fn recommend(hw: &HardwareInfo, cat: &Catalog, ctx: u32) -> Recommendation {
    let mut choices = Vec::with_capacity(cat.models.len());
    for model in &cat.models {
        let mut req = PlanRequest::new(model.id.clone(), ctx);
        req.kv = KvType::Q8_0;
        // The tier policy picks the quant for the recommendation pass.
        match plan(hw, cat, &req) {
            Ok(p) => {
                let mut score = model.quality_rank as f32 + p.estimated_tok_s.min(10.0) * 0.5;
                let mut status = ChoiceStatus::Fits;
                if p.fell_back {
                    score -= 30.0;
                }
                if p.estimated_tok_s < 1.0 {
                    score -= 60.0;
                    status = ChoiceStatus::Experimental;
                }
                if p.disk_streaming {
                    score -= 35.0;
                    status = ChoiceStatus::Experimental;
                }
                if p.estimated_tok_s < p.speed_floor_tok_s {
                    score -= 10.0;
                }
                choices.push(ModelChoice {
                    model_id: model.id.clone(),
                    name: model.name.clone(),
                    status,
                    score,
                    plan: Some(p),
                    reason: None,
                });
            }
            Err(e) => choices.push(ModelChoice {
                model_id: model.id.clone(),
                name: model.name.clone(),
                status: ChoiceStatus::TooBig,
                score: f32::NEG_INFINITY,
                plan: None,
                reason: Some(e.to_string()),
            }),
        }
    }

    choices.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Prefer the best model that runs without streaming; fall back to the best
    // experimental one only when nothing else fits.
    let best = choices
        .iter()
        .position(|c| c.status == ChoiceStatus::Fits)
        .or_else(|| choices.iter().position(|c| c.plan.is_some()));

    if let Some(idx) = best {
        choices[idx].status = ChoiceStatus::Recommended;
    }

    Recommendation {
        tier: hw.tier,
        requested_ctx: ctx,
        best: best.map(|i| choices[i].model_id.clone()),
        choices,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::DiskKind;

    fn t0() -> HardwareInfo {
        HardwareInfo::reference_t0()
    }

    fn cat() -> Catalog {
        Catalog::embedded().unwrap()
    }

    #[test]
    fn t0_recommends_gpt_oss_20b_mxfp4_at_64k() {
        let hw = t0();
        let rec = recommend(&hw, &cat(), 65_536);
        assert_eq!(rec.tier, Tier::T0);
        assert_eq!(rec.best.as_deref(), Some("gpt-oss-20b"));
        let plan = rec.best_plan().expect("recommendation must carry a plan");
        // gpt-oss only ships as MXFP4: there is no IQ3 build of it to prefer.
        assert_eq!(plan.quant, "MXFP4", "T0 tier policy selects MXFP4");
        assert_eq!(plan.ctx, 65_536);
        assert!(
            !plan.disk_streaming,
            "20B MXFP4 must fit resident in 16 GB RAM"
        );
        assert!(plan.n_gpu_layers > 0);
        assert!(
            plan.n_cpu_moe > 0,
            "experts must be pinned/offloaded on 4 GB"
        );
        assert!(
            plan.estimated_tok_s >= 3.0,
            "est {} tok/s",
            plan.estimated_tok_s
        );
    }

    #[test]
    fn t0_marks_120b_experimental_and_requires_ssd() {
        let hw = t0();
        let rec = recommend(&hw, &cat(), 65_536);
        let choice = rec
            .choices
            .iter()
            .find(|c| c.model_id == "gpt-oss-120b")
            .expect("120B must appear in the catalog listing");
        assert_eq!(choice.status, ChoiceStatus::Experimental);
        let plan = choice.plan.as_ref().expect("120B must still be plannable");
        assert!(
            plan.disk_streaming,
            "120B on 16 GB RAM must stream from disk"
        );
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.code == WarningCode::SsdStreaming),
            "the user must be told SSD streaming is required"
        );
        assert!(plan.experimental);
    }

    #[test]
    fn context_ladder_negotiates_down_instead_of_failing() {
        let hw = t0();
        let req = PlanRequest::new("gpt-oss-20b", 131_072);
        let plan = plan(&hw, &cat(), &req).expect("128K must negotiate, not fail");
        assert!(
            plan.ctx < 131_072,
            "expected a smaller rung, got {}",
            plan.ctx
        );
        assert!(plan.fell_back);
        assert!(plan
            .warnings
            .iter()
            .any(|w| w.code == WarningCode::ContextReduced));
        // The brief's behaviour: 128K on 4 GB recommends 64K.
        assert_eq!(plan.ctx, 65_536);
    }

    #[test]
    fn small_machine_cannot_plan_a_4b_at_128k() {
        let hw = HardwareInfo::synthetic(
            Tier::T0,
            2048,
            4096,
            "Intel UHD Graphics",
            20.0,
            DiskKind::Ssd,
        );
        let req = PlanRequest::new("qwen3-4b", 131_072);
        let err = plan(&hw, &cat(), &req);
        assert!(
            err.is_err(),
            "2 GB/4 GB machine must not pretend 128K works"
        );
        let msg = err.unwrap_err().to_string();
        assert!(msg.contains("cannot run"), "got: {msg}");
    }

    #[test]
    fn kv_quantization_shrinks_the_plan() {
        // Measured on a machine with headroom, where the context does not have to
        // move: same 64K, roughly half the cache. (On T0 the f16 cache instead
        // triggers the resident-first ladder — 32K resident beats 64K streamed —
        // so comparing raw kv_mb there would compare different contexts.)
        let hw =
            HardwareInfo::synthetic(Tier::T3, 24_576, 65_536, "RTX 4090", 60.0, DiskKind::Nvme);
        let mut q8 = PlanRequest::new("gpt-oss-20b", 65_536);
        q8.variant = Some("MXFP4".into());
        let mut f16 = q8.clone();
        f16.kv = KvType::F16;
        let p8 = plan(&hw, &cat(), &q8).unwrap();
        let p16 = plan(&hw, &cat(), &f16).unwrap();
        assert_eq!(p8.ctx, 65_536);
        assert_eq!(p16.ctx, 65_536);
        assert!(p8.kv_mb < p16.kv_mb);
        // A gigabyte-class saving at 64K, not a rounding error.
        assert!(
            p16.kv_mb - p8.kv_mb > 1000,
            "q8 must save >1 GiB at 64K: {} vs {}",
            p8.kv_mb,
            p16.kv_mb
        );
    }

    #[test]
    fn aggressive_pinning_pins_more_experts_than_conservative() {
        let hw = HardwareInfo::synthetic(Tier::T2, 16384, 65_536, "RTX 4080", 50.0, DiskKind::Nvme);
        let mut cons = PlanRequest::new("gpt-oss-20b", 65_536);
        cons.variant = Some("MXFP4".into());
        cons.pinning = PinningAggressiveness::Conservative;
        let mut aggr = cons.clone();
        aggr.pinning = PinningAggressiveness::Aggressive;
        let pc = plan(&hw, &cat(), &cons).unwrap();
        let pa = plan(&hw, &cat(), &aggr).unwrap();
        assert!(
            pa.n_cpu_moe <= pc.n_cpu_moe,
            "aggressive pinning must not leave more layers on the CPU ({} vs {})",
            pa.n_cpu_moe,
            pc.n_cpu_moe
        );
    }

    #[test]
    fn dense_fallback_partial_offloads_on_a_4gb_card() {
        let hw = t0();
        let mut req = PlanRequest::new("qwen2.5-7b-instruct", 32_768);
        req.variant = Some("Q4_K_M".into());
        let plan = plan(&hw, &cat(), &req).unwrap();
        assert_eq!(plan.n_cpu_moe, 0);
        assert!(plan.n_gpu_layers < 28);
        assert!(
            plan.n_gpu_layers > 0,
            "some layers should still reach the GPU"
        );
    }

    #[test]
    fn t3_runs_120b_resident() {
        let hw =
            HardwareInfo::synthetic(Tier::T3, 24_576, 65_536, "RTX 4090", 60.0, DiskKind::Nvme);
        let req = PlanRequest::new("gpt-oss-120b", 65_536);
        let plan = plan(&hw, &cat(), &req).unwrap();
        assert!(
            !plan.disk_streaming,
            "32 GB RAM + 24 GB VRAM should hold IQ2"
        );
        assert!(plan.estimated_tok_s >= 1.0);
    }

    #[test]
    fn odd_head_dim_falls_back_to_f16_kv() {
        // A real case: an imported GGUF with head_dim 48 made llama-server die with
        // "K cache type q8_0 with block size 32 does not divide n_embd_head_k=48".
        let mut cat = cat();
        let m = cat
            .models
            .iter_mut()
            .find(|m| m.id == "gpt-oss-20b")
            .unwrap();
        m.head_dim = 48;
        let plan = plan(&t0(), &cat, &PlanRequest::new("gpt-oss-20b", 8_192)).unwrap();
        assert_eq!(
            plan.kv,
            KvType::F16,
            "must not plan a KV type llama.cpp rejects"
        );
        assert!(plan
            .warnings
            .iter()
            .any(|w| w.code == WarningCode::KvFallback));
    }

    #[test]
    fn unknown_model_is_a_typed_error() {
        let err = plan(&t0(), &cat(), &PlanRequest::new("nope", 8192)).unwrap_err();
        assert!(matches!(err, Error::UnknownModel(_)));
    }

    #[test]
    fn recommendations_are_sorted_and_marked() {
        let rec = recommend(&t0(), &cat(), 65_536);
        assert_eq!(rec.choices.len(), cat().models.len());
        let scores: Vec<f32> = rec.choices.iter().map(|c| c.score).collect();
        let sorted = {
            let mut s = scores.clone();
            s.sort_by(|a, b| b.partial_cmp(a).unwrap());
            s
        };
        assert_eq!(scores, sorted);
        assert_eq!(
            rec.choices
                .iter()
                .filter(|c| c.status == ChoiceStatus::Recommended)
                .count(),
            1
        );
    }
}
