# AGENTS.md — Nexus project instructions

This file is the contract for any agent (human or AI) working on Nexus. **Read
`PROGRESS.md` first**, then this file.

## What Nexus is

Nexus runs large open-weight MoE LLMs (`gpt-oss-20b`, `gpt-oss-120b`,
`Qwen3-30B-A3B`, DeepSeek-class) on consumer laptops — including a 4 GB VRAM
RTX 3050 with 16 GB RAM — at usable speed with 64K–128K context, without the
agent session dying when the engine bleeds memory.

"Usable" is a hard requirement, not a slogan:

| Target | Floor |
| --- | --- |
| 20B-class MoE on T0 (≤4 GB VRAM), 64K ctx | **≥ 3 tok/s** |
| 120B-class MoE on T2/16 GB RAM with SSD streaming | **≥ 1 tok/s** |

## Tech stack (decided — do not change)

- **Inference engine**: `llama.cpp` (`llama-server` child process, GGUF, IQ2/IQ3/Q4_K_M).
- **Orchestrator / backend**: Rust. Supervisor, hardware detection, API proxy, Tauri backend.
- **UI**: Tauri 2.x + React + TypeScript, dark-mode-first, minimal.
- **Python**: helper scripts only (`bench/`, CI utilities). Never in the runtime path.
- **API**: OpenAI-compatible `/v1/chat/completions`, `/v1/models`, SSE streaming,
  tool calling, `/health`. Default port **11435**.
- **License**: Apache 2.0.
- **Installers**: Windows `.msi`, Linux `.AppImage` + `.deb`, built in GitHub Actions.

### Workspace layout

```
crates/nexus-core       hardware detection, model catalog, placement planner, paths, config
crates/nexus-engine     llama-server args, process lifecycle, health, supervisor, speculative draft
crates/nexus-download   Hugging Face resolve, ranged resume download, SHA256, GGUF import
crates/nexus-api        axum OpenAI-compatible proxy, SSE, session guard (SQLite), engine control
crates/nexus-cli        `nexus` binary — headless server (the Rust backend of the desktop app)
apps/desktop            Tauri 2.x + React UI (own Cargo workspace; excluded from the root one)
catalog/models.json     model catalog (data, not code)
bench/                  Python benchmark harness + ceiling checks
docs/                   ARCHITECTURE.md, API.md, INSTALL.md
packaging/              systemd units, NSSM/WinSW scripts, tauri bundle config
```

## Coding style

- Rust 2021, `rustfmt` default, `clippy -D warnings` in CI (allow documented
  `clippy::too_many_arguments` where a flag surface is inherently wide).
- Public items documented with `///`. No `unwrap()`/`expect()` on I/O paths in
  library crates — return `Result`. Tests may unwrap.
- Errors: `thiserror` enums per crate, `anyhow` only in binaries/CLI.
- Async: `tokio` multi-thread runtime. Blocking child-process/process spawning is
  isolated behind `spawn_blocking` or a dedicated supervisor task.
- No `unsafe` unless it is platform code that cannot be expressed safely, and then
  it must be commented with the invariant.
- Config: a single `NexusConfig` (serde) with defaulted fields — unknown fields
  must never break loading (`#[serde(default)]`).
- Data files (catalog) ship with the binary via `include_str!` **and** can be
  overridden at runtime from the cache dir.
- Naming: models are addressed by stable `id` (`gpt-oss-20b`), never by filename.
- Comments explain *why*. Do not narrate obvious code.

## Test commands

```bash
# Everything that must pass before a commit
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Catalog must stay loadable and consistent (also run by CI)
cargo test -p nexus-core catalog::

# Frontend (only when apps/desktop changed)
cd apps/desktop && npm ci && npm run build

# Benchmarks (needs llama.cpp + a model; skipped in CI except the CPU smoke run)
python bench/bench.py --tier cpu-smoke
```

The desktop app is a **separate Cargo workspace**, so `cargo test --workspace`
never pulls Tauri/GTK into the fast loop. Build it with
`cd apps/desktop && npm run tauri build` (or `cargo tauri build`).

## Non-negotiable engineering rules

1. **Never OOM-crash.** Every load path goes through the context ladder
   (128K → 64K → 32K → 16K → 8K) and the memory budget check. A fallback must be
   logged and surfaced to the UI/API (`X-Nexus-Context`, `X-Nexus-Fallback`).
2. **KV cache quantization is on by default** (`-ctk q8_0 -ctv q8_0`). It is a
   setting, but the default must never be f16 for long context.
3. **Static MoE expert pinning, not a dynamic LRU expert cache.** `-ncmoe` is
   computed per (model, VRAM, context) and kept stable for the process lifetime.
4. **The agent session must survive an engine restart.** Sessions are persisted
   to SQLite *before* the upstream request, and replayed on resume.
5. **Every optimization is measured.** If it cannot be benchmarked on a tier, it
   must be documented as unmeasured in `docs/ARCHITECTURE.md`. No invented numbers
   in the README.
6. **No telemetry.** Nexus makes exactly two kinds of network calls: model
   downloads from the configured HF endpoint, and the user's own proxied
   requests. Anything else is a bug.
7. Ports are bound to `127.0.0.1` by default. LAN exposure requires an explicit
   setting plus an API key.

## Phase checklist

Work top to bottom. Each phase ends with: acceptance run, commit, `PROGRESS.md`
update. Do not start a phase you cannot leave compiling.

- [x] **Phase 1 — Repo scaffold & CI.** README (badges + Mermaid), LICENSE,
  CONTRIBUTING, AGENTS, `.github/workflows/build.yml` (Windows `.msi`, Linux
  `.AppImage`/`.deb`). *Accept:* `cargo tauri build` succeeds on both runners and
  artifacts upload.
- [x] **Phase 2 — Hardware detection & catalog.** `nexus-core::{hardware,catalog,plan}`:
  GPU name/VRAM (NVML→Vulkan fallback), RAM, cores, disk class, T0–T3; JSON
  catalog with gpt-oss-20b/120b, Qwen3-30B-A3B, Qwen3-4B, 7B dense; per-variant
  min RAM/VRAM at 8K/32K/64K/128K; per-tier recommendation. *Accept:* on T0 the
  pick is gpt-oss-20b IQ3 @64K and 120B is flagged experimental/SSD-streaming.
- [x] **Phase 3 — Engine wrapper & optimizations.** Auto flags per tier/model
  (`-ngl`, `-ncmoe`, `-fa on`, `-ctk/-ctv q8_0`, `--cache-reuse`, threads);
  static expert pinning; speculative decoding with Qwen3-0.6B (toggleable); KV
  quant default; SSD streaming (no-buffering I/O where supported); router-aware
  expert prefetch; context ladder. *Accept:* T0 loads gpt-oss-20b @64K and
  generates ≥3 tok/s (bench script); never OOM-crashes; fallback logged.
- [x] **Phase 4 — Supervisor & proxy.** 2 s health checks, kill-on-hang,
  exponential backoff 1/2/5/10 s, relaunch last known-good config, replay
  messages, `X-Nexus-Restart`; Windows service + systemd units. *Accept:* kill the
  engine mid-stream → restart <10 s → next call succeeds; passes `openai` SDK tests.
- [x] **Phase 5 — UI.** Model cards + recommended badge, hardware panel, context
  slider with live memory estimate and red zone, download manager (resume, custom
  folder, GGUF import), load button with progress, streaming chat, health + restart,
  API key + copy base URL, settings (KV quant, spec decode, threads, pinning).
- [x] **Phase 6 — Downloads, import, cache.** HF API resolve, range requests,
  SHA256, resume, configurable cache, drag-and-drop GGUF import, local manifest.
- [x] **Phase 7 — Agent reliability.** Session Guard (SQLite, last 20 messages
  pre-persisted), replay of system prompt + tail on restart, `--cache-reuse` and
  prompt cache for 128K, `/v1/session` inspect/resume. *Accept:* post-crash turn is
  coherent; repeated system prompt shows a prefill win at 64K+.
- [x] **Phase 8 — Benchmarks, docs, release.** `bench/` TTFT/decode/memory/recovery
  harness, `docs/ARCHITECTURE.md`, CPU smoke in CI, tag-driven release workflow.

Keep this checklist in sync with reality: a phase is only `[x]` when its
acceptance test was actually run (or explicitly marked "hardware-gated" in
`PROGRESS.md` with the reason).

## Multi-session protocol

1. Read `PROGRESS.md` → resume from **Exact Next Step**.
2. Work in phase order. Do not refactor finished phases to make room.
3. End every session with the tree compiling and committed.
4. `PROGRESS.md` must always answer: where am I, what is proven, what is next,
   what is broken.
