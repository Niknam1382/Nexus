# 02 — Deficiency Register

**Nexus Engineering Initiative — Deficiency Register**
Generated: 2026-12-05

## Critical (must fix)

| ID | Deficiency | Severity | Evidence | Fix |
|---|---|---|---|---|
| C1 | CI workflow (`ci.yml`) has invalid YAML — `catalog::` unquoted on line 48 causes js-yaml parse error | Critical | GitHub Actions: "Invalid workflow file: ci.yml#L48" on all 17 prior runs | Quote the run value. **FIXED** (commit 25c88a8). CI run #18 now queued/running. |
| C2 | `PlanRequest::default()` uses `Balanced` pinning but `NexusConfig::default()` uses `Aggressive` | High | `plan.rs` line ~835 vs `config.rs` line ~104 | Changed `PlanRequest::default()` to `Aggressive` for consistency. **FIXED** (commit in progress). All 98 tests pass. |

## High (should fix)

| ID | Deficiency | Severity | Evidence | Proposed Fix |
|---|---|---|---|---|
| H1 | No rate limiting on API | High | `routes.rs`: no rate limit middleware; `proxy.rs`: reads full body into memory | Add `tower-governor` or similar rate limiter; cap request body size |
| H2 | No maximum request body size | High | `proxy.rs` line ~50: `body: Bytes` reads everything | Add `axum::extract::body::ByteLimit` middleware |
| H3 | API allows arbitrary `models_dir` from UI settings | Medium-High | `routes.rs` line ~227: `WRITABLE_CONFIG_KEYS` includes `models_dir` | Remove `models_dir` from writable keys, or validate it |
| H4 | No request timeout on upstream proxy | Medium-High | `proxy.rs`: no timeout on `state.http.post(...)` | Add timeout to the reqwest client in `AppState` |
| H5 | Concurrent requests not limited | Medium | No semaphore or limit on concurrent engine requests | Add a semaphore in the proxy layer |

## Medium (nice to fix)

| ID | Deficiency | Severity | Evidence | Proposed Fix |
|---|---|---|---|---|
| M1 | Session Guard stores only messages, not inference state | Medium | `session.rs`: stores messages only; cannot restore KV cache/partial generation | Document limitation; consider checkpoint API in engine |
| M2 | No structured logging / request correlation IDs | Medium | `proxy.rs`: no request ID propagated | Add `tracing` spans with request IDs |
| M3 | `nexus-cli` has 0 tests | Medium | `cargo test`: cli-smoke in CI but no unit tests in crate | Add unit tests for CLI argument parsing |
| M4 | `catalog.models.json` hardcodes `gpt-oss` as MXFP4-only, but this is fragile | Medium | `catalog.rs`: no validation that advertised quants exist on HF | Add CI check that HF tree actually contains advertised files |
| M5 | `recommend()` sorts by score but score formula is undocumented | Medium | `plan.rs` line ~680: `score = quality_rank + tok_s * 0.5 - penalties` | Document the ranking formula |
| M6 | `HardwareInfo::detect()` probes disk every time | Medium | `disk.rs`: creates 16 MB probe file on every detect | Cache disk info; re-probe only on interval or when models_dir changes |

## Low (polish)

| ID | Deficiency | Severity | Evidence | Proposed Fix |
|---|---|---|---|---|
| L1 | README still says "93 tests" in Status section (now corrected to 98) | Low | Was in README before this session | **FIXED** |
| L2 | README benchmark was 12.5 tok/s (seed 61-70) vs actual 12.7 (seed 91-100) | Low | Was in README before this session | **FIXED** |
| L3 | `build.yml` only uploads MSI for Windows, not NSIS exe | Low | `build.yml` line ~33: `artifacts: apps/desktop/src-tauri/target/release/bundle/msi/*.msi` | Add NSIS exe to artifacts list |
| L4 | `release.yml` sets `draft: true` — releases are not published automatically | Low | `release.yml` line ~60 | Consider `draft: false` for automated releases |
| L5 | Frontend `api.ts` stores API key in localStorage (plain text) | Low | `api.ts`: `localStorage.setItem(KEY_KEY, key)` | Acceptable for local dev; document as known limitation |
| L6 | `App.tsx` download speed sampling is client-side and fragile | Low | `App.tsx` line ~140: samples from size deltas | Keep backend speed when available; client-side is fallback |

## Informational (observe, no action needed)

| ID | Note |
|---|---|
| I1 | `nexus-cli` has 0 unit tests but the CLI smoke test runs in CI — acceptable for now |
| I2 | `build.yml` and `release.yml` are well-structured and parse correctly |
| I3 | The `binaries/README.md` correctly documents the staging process |
| I4 | `.gitignore` is comprehensive after this session's additions |
| I5 | `catalog/models.json` is well-maintained with verified HF URLs |
| I6 | GGUF parser (`gguf.rs`) is minimal but correct — reads header only, no tensor data |
| I7 | SSD probe (`disk.rs`) correctly measures random 4K latency + sequential throughput |
| I8 | Supervisor backoff ladder is correct: 1s/2s/5s/10s, max 4 attempts |
| I9 | Session Guard uses WAL mode + NORMAL sync — good compromise for write performance vs durability |
| I10 | The `WRITABLE_CONFIG_KEYS` whitelist in `routes.rs` is a good security pattern |
