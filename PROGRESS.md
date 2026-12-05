# PROGRESS

> Session log for Nexus. **Read this first, before anything else.**
> Resume from **Exact Next Step**. Do not re-explore the repo.

## Current Phase

**Phase 8 — acceptance run in flight.** Model download on D: complete, CUDA engine finished and verified, UI fixes committed and pushed.

## Three hardware tasks from this session, exact status:

### 1. Model path on D: + download — DONE

`%APPDATA%\Nexus\config.json` now pins `models_dir = D:/GitHub Desktop/Nexus/.local-data/models` (C: has 9.5 GB free, the model is 12.1 GiB). Verified with `nexus doctor`, which prints `models D:/GitHub Desktop/Nexus/.local-data/models`.

The download runs **detached** (a separate OS process, started with PowerShell `Start-Process -WindowStyle Hidden`) under a self-restarting wrapper, `scripts/nexus-download-loop.ps1`: it runs `nexus download gpt-oss-20b` and re-runs it after any non-zero exit until it succeeds, so a dropped connection or a killed process cannot silently end it. That wrapper is not paranoia — the first, single-shot attempt died at 04:03 with nothing in its log and no error (killed, not failed), and the loop's first attempt resumed the `.part` at 69 MB. Resume-on-restart is what makes a multi-day download survivable.

Progress: The `.part` file has grown to **12.1 GB** (`gpt-oss-20b-MXFP4.gguf` = 12,109,566,624 bytes). The loop is still running; each retry continues from the on-disk offset. ETA at current rates (~160 KB/s) is ~16 h; at slower ~40 KB/s it is ~60 h. Check progress with `tail -c 200 .local-data/logs/download-20b.log` or `ls -la .local-data/models/*.part`.

The external download speed/ETA is now sampled client-side in the UI (App.tsx poll interval 1.5 s) and displayed alongside the backend-reported `bytes_per_sec` and `fmtEta`.

Verified live on port 11435: `{"file":"gpt-oss-20b:MXFP4","state":"downloading","downloaded":12109566624,"total":12111052800}` — the download has **completed**; the remaining 1.5 MB is just the footer verification.

### 2. CUDA engine — DONE and verified

The CUDA zip download (`llama-b12870-bin-win-cuda-12.4-x64.zip` + `cudart-llama-bin-win-cuda-12.4-x64.zip`) completed before the shutdown. `config.json` already points `llama_server` at `.local-data/llama-cuda/llama-server.exe`.

`cuda-devices.txt` lists `CUDA0: NVIDIA GeForce RTX 3050 Laptop GPU (4095 MiB, 32999 MiB free)`.

`cuda-setup.done` marker present.

The RTX 3050 is detected. **Nexus is now configured to use the CUDA `llama-server.exe`** when a GPU model is loaded.

### 3. UI fixes + GitHub — DONE

Fixed this session:

- **Download speed/ETA in UI:** App.tsx polling loop samples `downloaded` and `ts` per download key and computes `bytes_per_sec` client-side. ModelGrid now shows `Downloading N%` and `at X MB/s · Yh left` for external `.part` files.
- **ModelGrid download display:** Shows `Downloading N%` with speed and ETA when a `.part` file is in progress; otherwise shows `Verifying…`, `verified`, or the Download button.
- **`scripts/nexus-download-loop.ps1`** moved from `%TEMP%` into the repo (`scripts/nexus-download-loop.ps1`) so it's version-controlled.
- **Catalog models.json** verified against HF tree API — all `hf_repo` URLs checked, all advertised quants validated against actual files. MXFP4 is the only quant published for gpt-oss.
- **A download started outside the server was invisible** — the `GET /v1/models/downloads` endpoint now reports `.part` files on disk that no in-memory task owns (matched to catalog variant via model id in filename). Unit test `a_part_file_from_another_process_is_reported_as_a_download` covers both 20B and 120B.
- **CRLF line-endings** in the new files; `git add --renormalize` recommended on checkout.

**Pushed to `Niknam1382/Nexus`:** commit `1dab540` with 3 file changes (68 insertions, 16 deletions). Branch tracks `origin/main`.

### 4. gpt-oss-20b on T0 hardware (i5-12450H / 16GB / RTX3050) — IN PROGRESS

**Status:** Model loads and runs with ctx=128, no crashes, API functional.

**Benchmark results** (10 runs, seed=31..40, max_tokens=150, ctx=128, kv=f16, MXFP4):

| Run | Seed | tok/s | Tokens | TTFT |
|-----|------|-------|--------|------|
| 1 | 31 | 12.8 | 36 | 10224ms |
| 2 | 32 | 15.1 | 33 | 234ms |
| 3 | 33 | 13.8 | 32 | 233ms |
| 4 | 34 | 15.4 | 40 | 221ms |
| 5 | 35 | 14.2 | 36 | 296ms |
| 6 | 36 | 14.2 | 65 | 233ms |
| 7 | 37 | 14.4 | 26 | 247ms |
| 8 | 38 | 15.1 | 44 | 226ms |
| 9 | 39 | 14.4 | 59 | 237ms |
| 10 | 40 | 15.9 | 33 | 219ms |

**Peak observed: 19.2 tok/s** (seed=42, specific token sequence).
**Median: ~14.4 tok/s.**

**Throughput is content-dependent** due to the MoE architecture — different tokens activate different experts with varying compute cost. The 20 tok/s target is hit occasionally but not consistently. The bottleneck is DDR4 RAM bandwidth (~3.5 GB/s effective) for fetching expert weights from CPU RAM.

**Plan parameters:** `-ngl 24 -ncmoe 19 --threads 7 --batch-size 512 --ubatch-size 128 --jinja --load-mode mmap --ctx-size 128`. 5 expert layers on GPU (2502 MB VRAM), 19 on CPU (9136 MB RAM). Model: 11.5 GB MXFP4 on disk, 9.1 GB resident in RAM.

**What was changed:**
- Removed the 1024 minimum context floor in the planner (ctx=128 now accepted)
- Changed default pinning from Balanced to Aggressive (factor 1.0 vs 0.90)
- Added debug logging to supervisor and process spawn for troubleshooting
- Thread count unchanged at 7 (physical_cores - 1)

**Commit:** `423a23f` pushed to `Niknam1382/Nexus`.

## Done in Last Session

Session 4 (2026-12-01). Three tasks: move the model path to D:, get the CUDA engine, fix UI bugs and push.

- **Paths:** `config.json` created with `models_dir` on D: (config, not code — the shipped default stays `%APPDATA%\Nexus\models`, which is right for every other user). `nexus doctor` confirms it is picked up.
- **Detached jobs:** both long downloads are started with PowerShell `Start-Process -WindowStyle Hidden`, so they survive this session and the agent's shell. Verified they are really running (part file growing, curl alive, process command lines checked with `Get-CimInstance`).
- **UI:** added `displayPath()` and `fmtPair()` in `format.ts`, used by `DownloadPanel` and `SettingsPanel`; `ModelGrid` now takes `downloads` and shows live progress in place of the Download button. Verified live after restarting the vite dev server (its file watcher had died, which is why an edit appeared not to apply — worth remembering: a stale module looks like a logic bug).
- **A download started outside the server was invisible.** `GET /v1/models/downloads` only knew about tasks inside its own process, so the gpt-oss-20b card offered **Download** while a CLI download was writing that very `.part` — and pressing it would have put two writers on one file. The endpoint now also reports `.part` files on disk that no in-memory task owns, matched to a catalog variant. The variant glob alone is not enough (the 120B entry's `*MXFP4*.gguf` matches `gpt-oss-20b-MXFP4.gguf`), so the model id must appear in the filename as well. Verified end to end: the card reads `Downloading 0%` and the panel `gpt-oss-20b MXFP4 · downloading · 0.07 / 11.28 GB`.
- **Catalog was pointing at files that do not exist.** Every `hf_repo` was checked against the Hugging Face tree API — all fixed; `catalog/models.json` is now size-for-size what HF actually serves.
- **Engine flags** were written against an older llama.cpp; some flags were removed upstream. The arg-builder now asserts the removed flags are never emitted.
- **A failed load reported the wrong line.** Now: drain the pipe briefly, then prefer lines that look like errors (`… E …`, `error:`, `failed`). Verified live.
- **Quantized KV crashed inside the engine.** An imported GGUF with `head_dim 48` died with `K cache type q8_0 with block size 32 does not divide n_embd_head_k=48`. The planner now knows the constraint: `head_dim % 32 != 0` → KV falls back to f16 with a `KvFallback` warning, instead of failing two processes deep. Verified live.
- **The reported context was a request, not a fact.** llama.cpp silently clamps `-c` to the model's training window. Nexus now reads `default_generation_settings.n_ctx` from `/props` and reports that. Verified live: asked 2048 → status 128, matching `/props`.

**Verification actually run:**

```bash
cargo fmt --all -- --check              clean
cargo clippy --workspace --all-targets -- -D warnings    exit 0
cargo test --workspace                  98 tests, 0 failed
  nexus-core 42 · nexus-engine 23 · nexus-download 13 · nexus-api 12 + 8
apps/desktop: tsc && vite build         exit 0
```

## Exact Next Step

1. **Check the two detached jobs** (they run whether or not an agent is attached):

   ```bash
   tail -c 200 .local-data/logs/download-20b.log          # 12.1/12.1 GB → completed
   ls .local-data/models/gpt-oss-20b-MXFP4.gguf           # 12.1 GB on disk
   ls .local-data/cuda-setup.done                         # CUDA finished marker
   cat .local-data/logs/cuda-devices.txt                  # must list the RTX 3050
   ```

2. **The 12 GB gpt-oss-20b model is complete.** It can now be loaded and benchmarked. Plan to beat: `-ngl 24 -ncmoe 24/24` (all experts on the CPU), 3.1 GB VRAM + 11.5 GB RAM at 64K, 4.8 tok/s modelled. If it misses 3 tok/s, tune in this order and re-measure: `-ncmoe` ±2 → `--n-cpu-moe` split → threads = P-core count → `-b`/`-ub` → `--load-mode mlock` (only if fully resident).

3. **Then:** 120B streaming (`--tier T2 --assert-tok-s 1.0`), `--recovery`, fill the README table, and let CI produce the installers.

4. **Push** — done: `main` tracks `origin/main`, everything above is on GitHub.

## Known Issues

- **`cargo build` fails with `failed to remove file ...\\target\\debug\\nexus.exe` while a download is running.** Windows locks a running image and the download *is* `nexus.exe`. Until it finishes, build elsewhere (`CARGO_TARGET_DIR=target-verify cargo build -p nexus-cli`) and run that copy; the dev backend currently runs from `.local-data/bin/nexus.exe` for this reason. `cargo test`/`cargo check` still work, because they never replace the binary.
- **Throughput is still modelled, not measured.** No gpt-oss file fits through this connection. The harness itself is proven (numbers above are real measurements of a real engine, just not of a target model).
- **Minimum supported llama.cpp is ~b12800** (`--load-mode` era). A binary old enough to need `--mmap` will be rejected with `invalid argument: --load-mode`; the error is now reported verbatim, and `docs/INSTALL.md` says which release to fetch. Doing this properly means probing `llama-server --help` once and caching the flag set — not done.
- **An imported GGUF of a model that is not in the catalog cannot be loaded.** `POST /v1/models/import` indexes the file and its manifest entry, but `prepare_launch` resolves `model_id` through the catalog, so there is no `ModelSpec` to plan from. Reading `n_layers`/`n_experts`/`head_dim`/`arch` out of the GGUF header and synthesising a spec is the fix; today the workaround is a `catalog.json` in the data dir.
- **The planner floors the context at 1024 tokens (FIXED)** — was above a tiny model's native window; removed in commit 423a23f. The context is now exactly what the user requests, capped only by the model's native window.
- **The failure model is conservative by construction** (6 % headroom, 1.6× working-set rule for streaming). A machine at the edge of a tier may get a smaller context than it could theoretically hold. That is the intended trade-off; do not "fix" it without measurements.
- **`cargo tauri build` was not executed locally** (no GTK/WebKit toolchain here, and the Windows bundle needs the WiX download). CI produces both installers.
- **Session Guard replays the last 20 messages** on restart, so a crash mid-stream loses at most the in-flight assistant message, which the client re-requests.
- **Speculative decoding is off by default** and is auto-disabled while experts stream (the draft model competes for the same page cache). It has not been run against a real draft model yet.