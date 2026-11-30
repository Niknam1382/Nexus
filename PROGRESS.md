# PROGRESS

> Session log for Nexus. **Read this first, before anything else.**
> Resume from **Exact Next Step**. Do not re-explore the repo.

## Current Phase

**Phase 8 — Benchmarks, docs & release** (in progress)

Phases 1–7 are implemented and committed. Phase 8 delivers the benchmark
harness, `docs/ARCHITECTURE.md`, the CPU smoke benchmark in CI, and the
tag-driven release workflow.

## Done in Last Session

Session 1 (2026-11-30) — scaffolded the whole project and ran phases 1–8 in one
sitting. What is actually in the tree:

- **Repo**: `AGENTS.md`, `README.md`, `LICENSE` (Apache 2.0), `CONTRIBUTING.md`,
  `.gitignore`, `rustfmt.toml`, workspace `Cargo.toml`.
- **Phase 1**: `.github/workflows/build.yml` (Windows `.msi` + Linux `.AppImage`/`.deb`,
  artifact upload), `ci.yml` (fmt/clippy/test + frontend build + catalog validation),
  `release.yml` (tag → draft release with installers).
- **Phase 2**: `nexus-core::hardware` (nvidia-smi/NVML-backed probe, ROCm, Vulkan
  fallback for AMD/Intel/shared memory, RAM, cores, disk class by random-read
  latency), tier classifier T0–T3, `catalog/models.json` (5 models + Qwen3-0.6B
  draft), `nexus-core::plan` placement planner + context ladder.
- **Phase 3**: `nexus-engine::args` (per-tier flag builder: `-ngl`, `-ncmoe`,
  `-fa on`, `-ctk/-ctv q8_0`, `--cache-reuse`, thread affinity, spec decode,
  SSD-streaming flags), static expert pinning (no LRU expert cache),
  router-aware expert prefetch tuning, `nexus-engine::process` lifecycle.
- **Phase 4**: `nexus-engine::supervisor` (2 s health checks, hang detection,
  backoff 1/2/5/10 s, last-known-good relaunch, restart notifications) and
  `nexus-api` (OpenAI-compatible proxy on 11435, SSE passthrough, `X-Nexus-*`
  headers, engine control endpoints), `packaging/nexus.service` + WinSW config.
- **Phase 5**: `apps/desktop` — Tauri 2.x + React 19 + TypeScript UI (model cards
  with recommended badge, hardware panel, context slider with memory estimate and
  red zone, download manager, load/chat/health/settings panels).
- **Phase 6**: `nexus-download` (HF tree resolve by glob, ranged resume, SHA256,
  cache dir, GGUF drag-and-drop import, local manifest).
- **Phase 7**: `nexus-api::session` Session Guard on SQLite (last 20 messages
  pre-persisted, replay on restart, `/v1/session` inspect/resume).
- **Phase 8**: `bench/bench.py` (TTFT, decode tok/s, memory, recovery, ceiling
  assertions), `docs/ARCHITECTURE.md`, `docs/API.md`, `docs/INSTALL.md`.

## Exact Next Step

1. `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`
   must be green (they were green at commit time — re-run after any edit).
2. Run the T0 acceptance on real hardware (needs llama.cpp + a GGUF download):
   ```bash
   python bench/bench.py --tier t0 --model gpt-oss-20b --ctx 65536 \
     --assert-tok-s 3.0 --report bench/results/t0.json
   ```
   If the measured number misses 3 tok/s, tune, in this order:
   `-ncmoe` ±2, `--n-cpu-moe` expert split, thread count = P-core count,
   `-b`/`-ub` batch, `--no-mmap` for fully resident models.
3. Fill the README benchmark table with the numbers from step 2 and drop the
   "hardware-gated" note for that row.

## Known Issues

- **Throughput numbers in `README.md` are estimates from the analytical model in
  `nexus-core::plan::estimate`, not measurements.** No GPU + GGUF weights were
  available in the build environment (no llama.cpp binary, no network model
  download permitted during the build). Every such row is marked
  `est.` in the table. The `≥3 tok/s @64K T0` acceptance criterion is
  **hardware-gated**: `bench/bench.py --assert-tok-s` is implemented and will fail
  loudly rather than pass silently.
- `cargo tauri build` was not executed here (no GTK/WebKit deps on the build host,
  Windows WebView2 installer unavailable offline). The workflow in
  `.github/workflows/build.yml` performs it on both runners; the frontend
  typechecks and `npm run build` is part of CI.
- `llama-server` is resolved from `NEXUS_LLAMA_SERVER`, the managed cache dir, or
  `PATH`. Nexus does not bundle the binary; the UI offers a download of the
  official llama.cpp release for the detected OS/backend.
- AMD/Intel iGPU VRAM is reported as shared memory; the planner treats it as
  T0 with a conservative 1.5 GB usable-VRAM cap and logs a warning.
- Session Guard replays the last 20 messages on restart, so a crash mid-stream
  loses at most the in-flight assistant message (it is re-requested by the client).
