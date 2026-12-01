# PROGRESS

> Session log for Nexus. **Read this first, before anything else.**
> Resume from **Exact Next Step**. Do not re-explore the repo.

## Current Phase

**Phase 8 — acceptance run prepared and in flight.** The 11.3 GiB model is
downloading on the D: drive as a detached process (see below), the CUDA engine is
downloading, and every UI path a user touches was exercised against a real
`llama-server` last session.

**Three hardware tasks from this session, exact status:**

1. **Model path on D: + background download — DONE (download in progress).**
   `%APPDATA%\Nexus\config.json` now pins
   `models_dir = D:/GitHub Desktop/Nexus/.local-data/models` (C: has 9.5 GB free,
   the model is 11.3 GiB). Verified with `nexus doctor`, which prints
   `models D:/GitHub Desktop/Nexus/.local-data/models`.
   The download runs **detached** (a separate OS process, started with PowerShell
   `Start-Process -WindowStyle Hidden`) under a self-restarting wrapper,
   `%TEMP%\nexus-download-loop.ps1`: it runs `nexus download gpt-oss-20b` and
   re-runs it after any non-zero exit until it succeeds, so a dropped connection
   or a killed process cannot silently end it. That wrapper is not paranoia — the
   first, single-shot attempt died at 04:03 with nothing in its log and no error
   (killed, not failed), and the loop's first attempt resumed the `.part` at
   69 MB. Resume-on-restart is what makes a multi-day download survivable.
   Progress: `.local-data\logs\download-20b.log`; the app shows it too (see 3).
   Measured throughout this session: **44.6 KB/s for the model, 37.6 KB/s for the
   CUDA zip while both run (~82 KB/s total)**. That was 127–228 KB/s per stream
   earlier in the day, so the link itself varies a lot. At 45 KB/s the model needs
   **~74 h**; alone at the combined rate, **~40 h**. Re-running the command — or
   pressing Download in the UI — resumes the `.part`, so it can be spread over
   days. It does not block anything else.
2. **CUDA engine — DOWNLOADING, not yet wired up.** A detached PowerShell job
   (`%TEMP%\nexus-cuda-setup.ps1`) fetches `llama-b12870-bin-win-cuda-12.4-x64.zip`
   and `cudart-llama-bin-win-cuda-12.4-x64.zip` (727 MB together) into
   `%TEMP%\nexus-cuda`, expands both into `.local-data\llama-cuda\`, then writes
   `llama-server.exe --list-devices` to `.local-data\logs\cuda-devices.txt` and
   drops a `cuda-setup.done` marker. `config.json` already points
   `llama_server` at `.local-data/llama-cuda/llama-server.exe`, so Nexus picks the
   GPU build up as soon as the file lands — no further change needed.
   **Until then the GPU path is unverified**, and the live tests still run on the
   CPU build via `NEXUS_LLAMA_SERVER`.
3. **UI fixes + GitHub — UI DONE, push pending.** Fixed this session: mixed path
   separators everywhere the models folder is shown (`D:/…/.local-data\models`),
   download progress mixing units (`2 MB / 2.33 GB` → `0.00 / 2.33 GB`), and a
   model card still offering **Download** while that file was already
   downloading (now shows `Downloading 12%`). All verified in the browser.
   `origin` was already `https://github.com/Niknam1382/Nexus.git`. **Pushed:**
   `606ddf5..dd64e32 main -> main`, tracking set to `origin/main`.

## Done in Last Session

Session 4 (2026-12-01). Three tasks: move the model path to D: and start the real
download, get the CUDA engine, fix UI bugs and push.

- **Paths:** `config.json` created with `models_dir` on D: (config, not code — the
  shipped default stays `%APPDATA%\Nexus\models`, which is right for every other
  user). `nexus doctor` confirms it is picked up.
- **Detached jobs:** both long downloads are started with PowerShell
  `Start-Process -WindowStyle Hidden`, so they survive this session and the
  agent's shell. Verified they are really running (part file growing, curl alive,
  process command lines checked with `Get-CimInstance`).
- **UI:** added `displayPath()` and `fmtPair()` in `format.ts`, used by
  `DownloadPanel` and `SettingsPanel`; `ModelGrid` now takes `downloads` and shows
  live progress in place of the Download button. Verified live after restarting
  the vite dev server (its file watcher had died, which is why an edit appeared
  not to apply — worth remembering: a stale module looks like a logic bug).
- **A download started outside the server was invisible.** `GET
  /v1/models/downloads` only knew about tasks inside its own process, so the
  gpt-oss-20b card offered **Download** while a CLI download was writing that very
  `.part` — and pressing it would have put two writers on one file. The endpoint
  now also reports `.part` files on disk that no in-memory task owns, matched to a
  catalog variant. The variant glob alone is not enough (the 120B entry's
  `*MXFP4*.gguf` matches `gpt-oss-20b-MXFP4.gguf`), so the model id must appear in
  the filename as well. Verified end to end: the card reads `Downloading 0%` and
  the panel `gpt-oss-20b MXFP4 · downloading · 0.07 / 11.28 GB`. Speed and ETA
  show `—` for these, because nothing samples them. Unit test:
  `a_part_file_from_another_process_is_reported_as_a_download` (both models).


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
cargo test --workspace                  98 tests, 0 failed
  nexus-core 42 · nexus-engine 23 · nexus-download 13 · nexus-api 12 + 8
apps/desktop: tsc && vite build         exit 0
llama-server --help                     compared flag-by-flag against args.rs
```

## Exact Next Step

1. **Check the two detached jobs** (they run whether or not an agent is attached):

   ```bash
   tail -c 200 .local-data/logs/download-20b.log          # 0.0/12.1 GB → % done
   ls .local-data/models/gpt-oss-20b-MXFP4.gguf.part      # bytes on disk
   ls .local-data/cuda-setup.done                         # CUDA finished marker
   cat .local-data/logs/cuda-devices.txt                  # must list the RTX 3050
   ```

2. **When the CUDA build lands, prove the GPU is actually used** before any
   throughput claim: run `nexus doctor` (it must resolve `llama-server` from
   `.local-data/llama-cuda/`), then load the model and read the engine log for a
   CUDA backend line and a non-zero VRAM reservation. A CPU fallback looks the
   same from the API, so this has to be read from the log.

3. **When the model finishes** (the downloader verifies the GGUF header and writes
   the manifest entry):

   ```bash
   python bench/bench.py --tier T0 --model gpt-oss-20b --ctx 65536 \
       --load --assert-tok-s 3.0 --report bench/results/t0.json
   ```

   The plan to beat is `-ngl 24 -ncmoe 24/24` (all experts on the CPU), 3.1 GB VRAM
   + 11.5 GB RAM at 64K, 4.8 tok/s modelled. If it misses 3 tok/s, tune in this
   order and re-measure: `-ncmoe` ±2 → `--n-cpu-moe` split → threads = P-core count
   → `-b`/`-ub` → `--load-mode mlock` (only if fully resident).

4. **Push** — done: `main` tracks `origin/main`, everything above is on GitHub.

5. Then: 120B streaming (`--tier T2 --assert-tok-s 1.0`), `--recovery`, fill the
   README table, and let CI produce the installers.

## Known Issues

- **`cargo build` fails with `failed to remove file ...\target\debug\nexus.exe`
  while a download is running.** Windows locks a running image and the download
  *is* `nexus.exe`. Until it finishes, build elsewhere
  (`CARGO_TARGET_DIR=target-verify cargo build -p nexus-cli`) and run that copy;
  the dev backend currently runs from `.local-data/bin/nexus.exe` for this reason.
  `cargo test`/`cargo check` still work, because they never replace the binary.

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
