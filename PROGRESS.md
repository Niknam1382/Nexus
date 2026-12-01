# PROGRESS

> Session log for Nexus. **Read this first, before anything else.**
> Resume from **Exact Next Step**. Do not re-explore the repo.

## Current Phase

**Phase 8 — accepted against a real `llama-server`, except the headline
throughput run, which is blocked by this machine's network (~19-26 h for the
11.3 GiB model, measured below).**

The orchestration is no longer theoretical: Nexus spawned a real llama.cpp
(b12870 / v1.1.0-dev), streamed completions through its OpenAI proxy, served a
resumable HF download, and reported the engine's real state. Four bugs that only
appear against a real engine were found and fixed (below).

## Done in Last Session

Session 3 (2026-11-30 → 12-01). Goal was "prove ≥3 tok/s for gpt-oss-20b at 64K
on this T0 laptop". The model could not be downloaded here, so the session turned
into the first real end-to-end integration run — which found these bugs:

**Catalog was pointing at files that do not exist.** Every `hf_repo` was checked
against the Hugging Face tree API:

- `gpt-oss-20b` and `gpt-oss-120b` pointed at `openai/*` — the **safetensors**
  repos, which contain **zero GGUFs**. `nexus download` could never have worked.
- Both advertised IQ2/IQ3 quants that nobody publishes: gpt-oss only exists as
  MXFP4. The real files are `ggml-org/gpt-oss-20b-GGUF` → `gpt-oss-20b-MXFP4.gguf`
  (11 550 MiB) and `ggml-org/gpt-oss-120b-GGUF` → `gpt-oss-120b-MXFP4.gguf`
  (60 451 MiB).
- `qwen3-30b-a3b` advertised IQ2_M/IQ3_XXS; the Qwen repo ships only
  Q4_K_M 17 697 / Q5_K_M 20 719 / Q8_0 30 979 MiB.
- `qwen2.5-7b-instruct` and `qwen3-4b` sizes were estimates; replaced with real
  ones (3 191/4 466 and 2 382/4 082 MiB).
- The speculative draft pointed at `Qwen3-0.6B-Q4_K_M.gguf`, which 404s; the repo
  only has `Qwen3-0.6B-Q8_0.gguf` (609 MiB).

`catalog/models.json` is now size-for-size what HF actually serves, and a test
(`gpt_oss_variants_are_the_ones_that_exist`) pins the MXFP4-only reality.

**Engine flags were written against an older llama.cpp.** Build 12870 rejects:

| Nexus emitted | Upstream now | Fix |
| --- | --- | --- |
| `--mmap` / `--no-mmap` | `-lm/--load-mode auto\|none\|mmap\|mlock\|dio` | emit `--load-mode mmap\|none` |
| `--direct-io` | `--load-mode dio` | emit `--load-mode dio` |
| `--draft-max` / `--draft-min` | `--spec-draft-n-max` / `-n-min` | stop emitting (upstream defaults match) |

`--model-draft`, `--gpu-layers-draft` and `--draft-p-min` are still accepted, so
speculation keeps working. Arg-builder tests now assert the removed flags are
never emitted.

**A failed load reported the wrong line.** `last_error` was the *first* log line —
llama.cpp prints INFO before it fails, so the UI said
`common_params_print_info: verbosity`. Now: drain the pipe briefly, then prefer
lines that look like errors (`… E …`, `error:`, `failed`). Verified live.

**Quantized KV crashed inside the engine.** An imported GGUF with `head_dim 48`
died with `K cache type q8_0 with block size 32 does not divide n_embd_head_k=48`.
The planner now knows the constraint: `head_dim % 32 != 0` → KV falls back to f16
with a `KvFallback` warning, instead of failing two processes deep. Verified live.

**The reported context was a request, not a fact.** llama.cpp silently clamps `-c`
to the model's training window. Nexus showed "2048" while the engine ran 128 (and
then refused the second chat turn with a confusing error). The supervisor now
reads `default_generation_settings.n_ctx` from `/props` and reports that. Verified
live: asked 2048 → status 128, matching `/props`.

**First real end-to-end run** (llama.cpp CPU build, a 15M-parameter fixture model,
via a data-dir `catalog.json` override so the shipped catalog stays honest):

```
load    POST /v1/engine/load → ready in ~2 s, kv f16 (KvFallback), pid 14972
chat    streamed 19 SSE frames; reply rendered in the UI
bench   TTFT 5.7 / 4.6 ms, 761 / 692 tok/s, engine RSS 55 MB
        --assert-tok-s 3.0 → PASS (726 tok/s median)
download  POST /v1/models/download → resolved qwen3-4b Q4_K_M, total 2 497 280 256 B,
        ~226 KB/s, panel showed "2 MB / 2.33 GB · 5.4h left" (then cancelled)
```

**UI click-through (React handlers driven through dispatched DOM events, because
this environment's Chromium delivered no pointer events to the page at all — no
`pointerdown` even at document level):** model grid, load, chat streaming,
download start + progress, settings (KV select), plan preview. No console errors.

**Verification actually run:**

```
cargo fmt --all -- --check              clean
cargo clippy --workspace --all-targets -- -D warnings    exit 0
cargo test --workspace                  97 tests, 0 failed
  nexus-core 42 · nexus-engine 23 · nexus-download 13 · nexus-api 11 + 8
apps/desktop: tsc && vite build         exit 0
llama-server --help                     compared flag-by-flag against args.rs
```

## Exact Next Step

The headline acceptance is **not** blocked by the hardware — it is blocked by this
machine's link. Measured: HF 127 KB/s, GitHub 228 KB/s, and four parallel range
requests aggregate only 185 KB/s, so it is the connection, not per-stream
throttling. 11.3 GiB at those rates is 19–26 hours.

On a normal connection, in order:

```bash
nexus download gpt-oss-20b          # resumable: re-running continues the .part
python bench/bench.py --tier T0 --model gpt-oss-20b --ctx 65536 \
    --load --assert-tok-s 3.0 --report bench/results/t0.json
```

The plan to beat is `-ngl 24 -ncmoe 24/24` (all experts on the CPU), 3.1 GB VRAM
+ 11.5 GB RAM at 64K, 4.8 tok/s modelled. If it misses 3 tok/s, tune in this
order and re-measure: `-ncmoe` ±2 → `--n-cpu-moe` split → threads = P-core count →
`-b`/`-ub` → `--load-mode mlock` (only if fully resident). Note that a GPU backend
(`--load-mode` + `-ngl`) is worth 2-3x over the CPU build used for the smoke test;
install the CUDA build (`llama-b*-bin-win-cuda-12.4-x64.zip` + matching
`cudart-*.zip`) for the real run.

Then: 120B streaming (`--tier T2 --assert-tok-s 1.0`), `--recovery`, fill the
README table, and let CI produce the installers.

## Known Issues

- **Throughput is still modelled, not measured.** No gpt-oss file fits through
  this connection. The harness itself is proven (numbers above are real
  measurements of a real engine, just not of a target model).
- **Minimum supported llama.cpp is ~b12800** (`--load-mode` era). A binary old
  enough to need `--mmap` will be rejected with `invalid argument: --load-mode`;
  the error is now reported verbatim, and `docs/INSTALL.md` says which release to
  fetch. Doing this properly means probing `llama-server --help` once and caching
  the flag set — not done.
- **An imported GGUF of a model that is not in the catalog cannot be loaded.**
  `POST /v1/models/import` indexes the file and its manifest entry, but
  `prepare_launch` resolves `model_id` through the catalog, so there is no
  `ModelSpec` to plan from. Reading `n_layers`/`n_experts`/`head_dim`/`arch` out of
  the GGUF header and synthesising a spec is the fix; today the workaround is a
  `catalog.json` in the data dir.
- **The planner floors the context at 1024 tokens**, which is above a tiny
  model's native window (the 128-token fixture planned 1024 and let llama.cpp
  clamp). Harmless for every catalog model, wrong for sub-1K models.
- **The failure model is conservative by construction** (6 % headroom, 1.6×
  working-set rule for streaming). A machine at the edge of a tier may get a
  smaller context than it could theoretically hold. That is the intended
  trade-off; do not "fix" it without measurements.
- **`cargo tauri build` was not executed locally** (no GTK/WebKit toolchain here,
  and the Windows bundle needs the WiX download). CI produces both installers.
- **Session Guard replays the last 20 messages** on restart, so a crash mid-stream
  loses at most the in-flight assistant message, which the client re-requests.
- **Speculative decoding is off by default** and is auto-disabled while experts
  stream (the draft model competes for the same page cache). It has not been run
  against a real draft model yet.
