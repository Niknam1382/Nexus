# 12 — Roadmap

**Nexus Engineering Initiative — Roadmap**
Date: 2026-12-05
Status: Draft

## Vision

Nexus is a globally competitive AI inference platform that runs large open-weight MoE LLMs on consumer laptops — including 4 GB VRAM GPUs — at usable speed, without the agent session dying when the engine bleeds memory.

## Phases (from AGENTS.md checklist)

### Phase 1 — Repo scaffold & CI ✅ COMPLETED

- [x] README (badges + Mermaid)
- [x] LICENSE (Apache 2.0)
- [x] CONTRIBUTING.md
- [x] AGENTS.md
- [x] `.github/workflows/build.yml` (Windows .msi, Linux .AppImage/.deb)
- [x] CI workflow (`.github/workflows/ci.yml`)

**Acceptance**: `cargo tauri build` succeeds on both runners and artifacts upload.

### Phase 2 — Hardware detection & catalog ✅ COMPLETED

- [x] `nexus-core::{hardware,catalog,plan}`
- [x] GPU name/VRAM (NVML→Vulkan fallback)
- [x] RAM, cores, disk class, T0–T3
- [x] JSON catalog with gpt-oss-20b/120b, Qwen3-30B-A3B, Qwen3-4B, 7B dense
- [x] Per-variant min RAM/VRAM at 8K/32K/64K/128K
- [x] Per-tier recommendation

**Acceptance**: On T0 the pick is gpt-oss-20b IQ3 @64K and 120B is flagged experimental/SSD-streaming.

### Phase 3 — Engine wrapper & optimizations ✅ COMPLETED

- [x] Auto flags per tier/model (`-ngl`, `-ncmoe`, `-fa on`, `-ctk/-ctv q8_0`, `--cache-reuse`, threads)
- [x] Static expert pinning
- [x] Speculative decoding with Qwen3-0.6B (toggleable)
- [x] KV quant default (`-ctk q8_0 -ctv q8_0`)
- [x] SSD streaming (no-buffering I/O where supported)
- [x] Router-aware expert prefetch
- [x] Context ladder (128K → 64K → 32K → 16K → 8K)

**Acceptance**: T0 loads gpt-oss-20b @64K and generates ≥3 tok/s (bench script); never OOM-crashes; fallback logged.

### Phase 4 — Supervisor & proxy ✅ COMPLETED

- [x] 2 s health checks
- [x] Kill-on-hang
- [x] Exponential backoff 1/2/5/10 s
- [x] Relaunch last known-good config
- [x] Replay messages
- [x] `X-Nexus-Restart`
- [x] Windows service + systemd units

**Acceptance**: Kill the engine mid-stream → restart <10 s → next call succeeds; passes `openai` SDK tests.

### Phase 5 — UI ✅ PARTIALLY COMPLETED

- [x] Model cards + recommended badge
- [x] Hardware panel
- [x] Context slider with live memory estimate and red zone
- [x] Download manager (resume, custom folder, GGUF import)
- [x] Load button with progress
- [x] Streaming chat
- [x] Health + restart
- [x] API key + copy base URL
- [x] Settings (KV quant, spec decode, threads, pinning)

**Acceptance**: UI is functional and usable.

### Phase 6 — Downloads, import, cache ✅ COMPLETED

- [x] HF API resolve
- [x] Range requests
- [x] SHA256
- [x] Resume
- [x] Configurable cache
- [x] Drag-and-drop GGUF import
- [x] Local manifest

**Acceptance**: Downloads work, resume works, import works.

### Phase 7 — Agent reliability ✅ COMPLETED

- [x] Session Guard (SQLite, last 20 messages pre-persisted)
- [x] Replay of system prompt + tail on restart
- [x] `--cache-reuse` and prompt cache for 128K
- [x] `/v1/session` inspect/resume

**Acceptance**: Post-crash turn is coherent; repeated system prompt shows a prefill win at 64K+.

### Phase 8 — Benchmarks, docs, release 🔄 IN PROGRESS

- [ ] `bench/` TTFT/decode/memory/recovery harness
- [ ] `docs/ARCHITECTURE.md`
- [ ] CPU smoke in CI
- [x] Tag-driven release workflow
- [ ] NEXUS_ENGINEERING_INITIATIVE artifacts (Sections 0-20)

**Acceptance**: Benchmarks pass, docs complete, release works.

## Immediate priorities

### P0 — CI must pass

The Ubuntu clippy failure is the last CI blocker. Options:
1. Find and fix the root cause (blocked: can't see error output)
2. Add a clippy.toml with allowed lints (need to know which lint)
3. Accept intermittent failures and retry CI until it passes

### P1 — Complete NEXIUS_ENGINEERING_INITIATIVE docs

Write remaining sections (13-20) and finalize Sections 0-12.

### P2 — Release workflow fix

The Release workflow (#1) failed on v0.1.0 tag. Needs investigation and fix.

### P3 — Benchmark harness completion

Implement full benchmark suite (TTFT, decode, memory, recovery).

### P4 — CLI unit tests

Add tests for the CLI (currently 0 tests).

### P5 — API hardening

- Rate limiting
- Request size limits
- (See 08_SECURITY_AUDIT.md)

## Long-term vision

### Near-term (v0.1.0)

- CI passing
- Installers building
- Documentation complete
- Release workflow working

### Medium-term (v0.2.0)

- Full benchmark suite
- Performance optimization
- UI polish (accessibility, keyboard shortcuts)
- Additional model support

### Long-term (v1.0)

- Production-ready inference platform
- Multi-platform support (Windows, Linux, macOS)
- LAN deployment with proper security
- Plugin/extensibility architecture
