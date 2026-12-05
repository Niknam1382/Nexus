# 06 — Invention Hypotheses

**Nexus Engineering Initiative — Invention Hypotheses**
Generated: 2026-12-05

## Overview

This document proposes novel techniques and improvements that could differentiate Nexus from existing local LLM platforms. Each hypothesis is evaluated for novelty, feasibility, and potential impact.

## Hypothesis 1: Predictive Model Pre-loading

**Problem**: When a user switches models or loads a new model, there's a significant delay while the model downloads and loads into VRAM.

**Hypothesis**: By analyzing the user's behavior patterns (which models they use, in what order, at what times), Nexus can predict which model will be needed next and begin pre-loading it in the background.

**Implementation**:
- Track model load history with timestamps
- Simple Markov-like prediction: if user loads gpt-oss-20b then qwen3-4b 80% of the time, pre-load qwen3-4b after gpt-oss-20b stabilizes
- Pre-load into a "standby" state: download complete, partially loaded into VRAM

**Feasibility**: Medium. Requires tracking user behavior (privacy considerations), and pre-loading consumes VRAM that might conflict with the current model. Could work with SSD streaming models where VRAM pressure is lower.

**Impact**: High. Reduces perceived latency for model switching, a common user frustration.

**Novelty**: Moderate. Some cloud services do predictive pre-loading, but local tools generally don't.

---

## Hypothesis 2: Intelligent KV Cache Management

**Problem**: The KV cache consumes significant VRAM and is recreated on every model load. When switching between models, the cache is discarded.

**Hypothesis**: Implement a KV cache "warm pool" that keeps recently-used caches in a compressed form on SSD, allowing faster session resumption.

**Implementation**:
- After a session ends, serialize the KV cache to a compressed file on SSD
- When the user returns to a session, load the cache from SSD instead of recomputing
- Use the SSD probe data to estimate load time

**Feasibility**: Low-Medium. llama.cpp doesn't natively support KV cache serialization. This would require modifications to llama.cpp or a wrapper layer. The cache files would be large (65536 context × model size).

**Impact**: High. Dramatically faster session resumption.

**Novelty**: High. This is not commonly implemented in local LLM tools.

---

## Hypothesis 3: Dynamic Quantization Selection

**Problem**: The current system selects a quantization based on the model's catalog entry and available VRAM. But the optimal quantization might vary based on the prompt, context length, and desired quality.

**Hypothesis**: Implement a dynamic quantization selector that chooses different quantizations for different parts of the model or different context lengths.

**Implementation**:
- Analyze the prompt to estimate required precision (technical prompts might need higher precision)
- For long contexts, use lower precision KV cache to save VRAM
- For critical tokens (first tokens, key instructions), use higher precision

**Feasibility**: Low. This would require significant changes to llama.cpp's weight loading and KV cache management. Not currently practical.

**Impact**: Medium. Could improve quality/cost ratio.

**Novelty**: High. Dynamic quantization is an active research area but not widely implemented.

---

## Hypothesis 4: Cross-Session Context Sharing

**Problem**: Each session is independent. Knowledge from one session doesn't carry over to another.

**Hypothesis**: Implement a "context memory" layer that extracts and stores key information from sessions, making it available to future sessions.

**Implementation**:
- After each session, extract key facts, decisions, and context from the conversation
- Store in a searchable index (SQLite FTS or similar)
- When starting a new session, optionally include relevant context from past sessions
- User controls what's stored and can delete specific memories

**Feasibility**: Medium. Doesn't require engine changes, just API-level context injection. Needs careful implementation to avoid context overflow.

**Impact**: Medium-High. Makes Nexus feel more "intelligent" across sessions.

**Novelty**: Moderate. Some tools have "memory" features, but they're typically simple.

---

## Hypothesis 5: Adaptive Context Laddering

**Problem**: The current context ladder negotiates down when VRAM is insufficient. But it does this once at planning time, not dynamically during inference.

**Hypothesis**: Implement dynamic context adjustment during inference — if the engine starts running out of VRAM mid-generation, reduce the context window dynamically.

**Implementation**:
- Monitor VRAM usage during inference
- If VRAM pressure increases, truncate older context tokens
- Preserve recent context and key instructions
- Notify the user if context was truncated

**Feasibility**: Low-Medium. llama.cpp might not support dynamic context truncation mid-generation. Would need careful testing.

**Impact**: Medium. Prevents out-of-memory crashes and allows larger models on constrained hardware.

**Novelty**: High. Dynamic context adjustment is not commonly implemented.

---

## Hypothesis 6: Model Tier Verification

**Problem**: The catalog declares which models fit which tiers, but there's no automated verification that these claims are accurate.

**Hypothesis**: Implement a CI check that verifies model tier claims by simulating the hardware constraints and checking that the planned model actually fits.

**Implementation**:
- In CI, run the planning algorithm against reference hardware profiles
- Verify that the recommended model for each tier actually fits within the tier's constraints
- Flag discrepancies between catalog claims and planning results

**Feasibility**: High. The planning algorithm already exists; this just adds a verification step.

**Impact**: Medium. Prevents catalog drift and ensures accuracy.

**Novelty**: Low-Medium. Similar to integration testing, but specifically for hardware claims.

---

## Hypothesis 7: SSD-Accelerated Model Loading

**Problem**: Loading large models from SSD into VRAM takes time, especially for models that don't fit in VRAM and require SSD streaming.

**Hypothesis**: Use zero-copy or direct I/O techniques to accelerate model loading from SSD, reducing the time to first token.

**Implementation**:
- Use `O_DIRECT` or equivalent for direct SSD access (already partially implemented in `ssd.rs`)
- Pre-warm the page cache with `posix_fadvise` or equivalent
- Batch load model weights in parallel where possible

**Feasibility**: Medium. Some techniques are already in place; others require more development.

**Impact**: Medium. Reduces load time, especially for SSD-streamed models.

**Novelty**: Low-Medium. Direct I/O for model loading is known but not universally implemented.

---

## Hypothesis 8: Multi-Engine Orchestration

**Problem**: Nexus runs a single llama-server instance. Users who want to run multiple models simultaneously or compare outputs from different models must run multiple instances manually.

**Hypothesis**: Implement a multi-engine orchestrator that can manage multiple llama-server instances, route requests to different engines, and handle engine lifecycle.

**Implementation**:
- Extend the supervisor to manage multiple engines
- Add routing logic: which engine handles which request
- Handle resource allocation across engines (VRAM, CPU, RAM)
- Provide a unified API that abstracts the multiple engines

**Feasibility**: Medium-High. The supervisor already manages one engine; extending to multiple is architectural work.

**Impact**: High. Enables new use cases: A/B testing, multi-model pipelines, redundancy.

**Novelty**: High. Most local tools run a single engine; multi-engine orchestration is uncommon.

---

## Prioritization

### High priority (feasible, high impact, reasonable novelty)
1. **Hypothesis 1**: Predictive model pre-loading
2. **Hypothesis 4**: Cross-session context sharing
3. **Hypothesis 6**: Model tier verification (CI check)

### Medium priority (some feasibility challenges)
4. **Hypothesis 2**: Intelligent KV cache management
5. **Hypothesis 7**: SSD-accelerated model loading
6. **Hypothesis 8**: Multi-engine orchestration

### Low priority (significant feasibility challenges)
7. **Hypothesis 3**: Dynamic quantization selection
8. **Hypothesis 5**: Adaptive context laddering

---

## Recommended Next Steps

1. **Implement Hypothesis 6 first** (model tier verification CI check) — it's the most feasible and improves catalog accuracy
2. **Prototype Hypothesis 1** (predictive pre-loading) — requires behavior tracking, which has privacy implications that need design
3. **Research Hypothesis 2** (KV cache serialization) — investigate if llama.cpp supports any form of cache persistence
