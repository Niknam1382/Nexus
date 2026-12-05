# 07 — Prototype

**Nexus Engineering Initiative — Prototype Work**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Status: NOT STARTED

Section 7 covers prototype implementation of the inventions hypothesized in Section 6. No prototype work has been started as of this audit.

## Prerequisites

Before prototype work can begin, Section 6 (Invention Hypotheses) must be reviewed and the hypotheses prioritized. The prototype phase should implement the highest-priority hypotheses first, with measurable benchmarks for each.

## Expected scope

Based on Section 6, prototype work would cover:

1. **Memory allocation profiler** — Instrument the engine wrapper to track VRAM/RAM/disk usage during load and generation, expose via API endpoint.
2. **Speculative decoding integration** — Wire Qwen3-0.6B as a draft model for gpt-oss-20b speculative decoding, measure acceptance rate and throughput improvement.
3. **Context ladder automation** — Implement the full context ladder (128K → 64K → 32K → 16K → 8K) with automatic fallback and `X-Nexus-Context`/`X-Nexus-Fallback` headers.
4. **Dynamic expert pinning adjustment** — Prototype run-time adjustment of `-ncmoe` based on observed memory pressure.

## Measurement plan

Each prototype must be benchmarked on the reference T0 hardware (RTX 3050 4 GB, 16 GB RAM) using the bench/ harness. Results must be recorded in Section 9 (Benchmarks).

## Blockers

- Section 6 hypotheses not yet prioritized
- No GPU runner available in CI (benchmarks must be run by hand on T0 hardware)
- Prototype code would need to be integrated into the existing crates (nexus-engine, nexus-api) without breaking existing functionality
