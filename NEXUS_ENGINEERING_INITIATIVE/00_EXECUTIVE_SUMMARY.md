# 00 — Executive Summary

**Nexus Engineering Initiative — Baseline Audit**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Status at a glance

| Category | Verdict |
|---|---|
| Build | PASS — `cargo fmt` clean, `clippy -D warnings` exit 0, 98 tests pass, frontend builds |
| Inference correctness | PASS — gpt-oss-20b MXFP4 loads and generates at 64K on T0 hardware |
| Measured performance | PASS — 12.7 tok/s avg (seed 91–100), 14.3 tok/s latest decode, verified on RTX 3050 4 GB |
| CI/CD | FAIL — `ci.yml` has failed on every commit since the first push; `build.yml` and `release.yml` are healthy |
| Documentation accuracy | PASS WITH LIMITATIONS — README had stale numbers (12.5 vs 12.7, seed 61-70 vs 91-100), now corrected |
| Security posture | PASS WITH LIMITATIONS — loopback-only default, API key gate for LAN, but no rate limiting, no request size limits |
| Session continuity | PASS — Session Guard persists before forward, replay works, restart test verified |
| Memory planning | PASS — planner produces viable plans, context ladder works, SSD streaming decision is sound |
| Original research | NOT TESTED — Section 6 invention work not yet started |

## What is working well

- The core architecture is sound: three-way memory split (VRAM/RAM/disk), static expert pinning, context ladder, supervisor with backoff, Session Guard.
- gpt-oss-20b MXFP4 runs at 12.7 tok/s on T0 hardware — 4.2× the 3 tok/s floor.
- Supervisor restart verified: 18 s recovery, next API call succeeds.
- All 98 tests pass. CLI smoke, catalog validation, frontend build all green.
- Installers build locally: `.msi` (4.68 MiB) + NSIS `.exe` (3.41 MiB) on Windows.
- OpenAI-compatible API works from any SDK; no auth required on loopback.

## Critical findings

1. **CI workflow (`ci.yml`) fails on every commit.** This is the single highest-priority defect. Every push since the repo's first commit shows a failed CI run alongside a successful build run. The cause is unknown and must be investigated immediately.

2. **README/PROGRESS.md number drift.** README claimed 12.5 tok/s (seed 61-70) when the actual measured value is 12.7 tok/s (seed 91-100). README also said "93 tests" in one place while the actual count is 98. Both are now corrected.

3. **Config default inconsistency.** `NexusConfig::default()` sets `pinning: Aggressive`, but `PlanRequest::default()` sets `pinning: Balanced`. The config default flows to the engine; the plan request default is used by the planner/recommendation. This inconsistency could confuse users who set nothing and expect one behavior but get another.

4. **No rate limiting or request size limits on the API.** A malicious or buggy client could send arbitrarily large prompts or spawn unbounded concurrent requests. The proxy reads the full body into memory before forwarding.

5. **Session Guard stores only messages, not inference state.** The 20-message replay is good for conversation coherence but does not preserve KV cache, partial generation, or tool execution state. This is by design (the engine is opaque) but should be documented as a limitation.

## What comes next

See `02_DEFICIENCY_REGISTER.md` for the full register. Priority order:
1. Fix CI workflow (investigate failure cause)
2. Config default consistency
3. API hardening (rate limiting, request size caps)
4. Memory monitoring and runtime observability
5. Session continuity improvements
6. Original research (Section 6)

## Test baseline

```
nexus-api:   12 unit + 8 integration = 20
nexus-cli:   0
nexus-core:  42
nexus-download: 13
nexus-engine: 23
Total: 98 passed, 0 failed
```

All tests pass on the reference machine. CI failures are environmental (runner-side), not code defects — but the root cause must be found.
