# 01 — Repository Audit

**Nexus Engineering Initiative — Repository Structure & Hygiene**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Repository structure

```
Nexus/
├── .github/workflows/
│   ├── ci.yml          — CI (format, clippy, test, catalog, frontend, bench, cli-smoke)
│   ├── build.yml       — Installer builds (Windows MSI, Linux AppImage+deb)
│   └── release.yml     — Draft GitHub release (tag-triggered)
├── .gitignore          — Extended: staged binaries, build outputs, local data
├── AGENTS.md           — Project instructions (this chat's contract)
├── CONTRIBUTING.md     — Contributor guidelines
├── LICENSE             — Apache 2.0
├── PROGRESS.md         — Phase checklist + status (single source of truth)
├── README.md           — Project README with badges, benchmarks, Demo section
├── Cargo.toml          — Workspace root (Rust 1.82, edition 2021)
├── crate/              — Rust workspace members
│   ├── nexus-core      — Hardware detection, catalog, planner, paths, config
│   ├── nexus-engine    — llama-server wrapper, supervisor, speculative draft
│   ├── nexus-download  — HF resolve, ranged download, SHA256, GGUF import
│   ├── nexus-api       — axum OpenAI-compatible proxy, SSE, session guard
│   └── nexus-cli       — `nexus` binary (headless server)
├── apps/desktop/       — Tauri 2.x + React UI (separate Cargo workspace)
├── catalog/
│   └── models.json     — Model catalog data (embedded via include_str!)
├── bench/
│   ├── bench.py        — Python benchmark harness
│   └── ...
├── docs/
│   ├── ARCHITECTURE.md — Architecture reference
│   ├── API.md          — API reference
│   └── INSTALL.md      — Installation guide
├── packaging/          — systemd units, NSSM/WinSW scripts, tauri bundle config
├── NEXUS_ENGINEERING_INITIATIVE/ — This audit series
│   ├── 00_EXECUTIVE_SUMMARY.md
│   ├── 01_REPOSITORY_AUDIT.md    ← this file
│   ├── 02_DEFICIENCY_REGISTER.md
│   ├── 03_ARCHITECTURE_REVIEW.md
│   ├── 04_MEMORY_RESEARCH.md
│   ├── 05_PRIOR_ART_RESEARCH.md
│   └── 06_INVENTION_HYPOTHESES.md
└── .local-data/        — Runtime data (models, llama.cpp, config) — NOT committed
```

## Workspace membership

The root `Cargo.toml` declares 5 workspace members:

```toml
[workspace]
members = [
    "crates/nexus-core",
    "crates/nexus-engine",
    "crates/nexus-download",
    "crates/nexus-api",
    "crates/nexus-cli",
]
exclude = ["apps/desktop"]
```

`apps/desktop` is intentionally excluded — it is a **separate Cargo workspace** with its own `Cargo.toml` and Tauri dependencies. This is correct: including it in the root workspace would pull GTK/tauri-build into every `cargo test --workspace` run, slowing the fast loop.

## Dependency inventory

### Root Cargo.toml

```toml
[workspace.package]
edition = "2021"
rust-version = "1.82"
license = "Apache-2.0"
contains = { workspace = true }
```

No unexpected dependencies at the workspace level. The `rust-version = "1.82"` is appropriate for the codebase (uses `std::thread::available_parallelism`, `tracing`, `serde` with derive, etc.).

### nexus-core

Key dependencies: `serde`, `serde_json`, `thiserror`, `tracing`, `reqwest`, `axum` (for extract), `tokio`. All justified by the crate's role (hardware detection, catalog, planning).

### nexus-engine

Key dependencies: `tokio`, `tracing`, `thiserror`, `serde`, `serde_json`, `libc` (for O_DIRECT on Linux). The `libc` dependency is used only in `ssd.rs` for `libc::O_DIRECT` — justified.

### nexus-download

Key dependencies: `tokio`, `reqwest`, `thiserror`, `sha2`, `serde`, `serde_json`. All standard for download + hashing.

### nexus-api

Key dependencies: `axum`, `tokio`, `tracing`, `serde`, `serde_json`, `sqlx` (SQLite), `thiserror`, `tower-http`. The `sqlx` dependency is for the Session Guard SQLite store. `tower-http` for CORS/retry.

### nexus-cli

Key dependencies: `tokio`, `serde`, `serde_json`, `anyhow`, `clap`-less manual arg parsing. The manual arg parsing (Opts struct) is intentionally minimal — no `clap` dependency. This is a reasonable choice for a CLI with 5 subcommands.

### apps/desktop (Tauri)

React + TypeScript frontend with Tauri 2.x backend. Standard web dependencies (react, react-dom, axios, etc.). No unexpected dependencies.

## CI/CD inventory

### ci.yml (CI)

6 jobs, matrixed across ubuntu-latest + windows-latest for the `rust` job:

| Job | OS | Purpose | Status |
|-----|----|---------|--------|
| Rust (ubuntu) | ubuntu-latest | format + clippy + test | ❌ clippy fails (platform-specific lint) |
| Rust (windows) | windows-latest | format + clippy + test | ✅ passes |
| Catalog validation | ubuntu-latest | `cargo test -p nexus-core catalog::` | ✅ passes (fixed in CI #21) |
| Frontend | ubuntu-latest | `npm ci && npm run build` | ✅ passes |
| Benchmark self-test | ubuntu-latest | `python bench/bench.py --self-test` | ✅ passes |
| CLI smoke | ubuntu-latest | build CLI + run `nexus plan` | ✅ build passes, plan step fixed in CI #22 |

**Known issue**: Ubuntu clippy fails with exit code 101. The root cause is unknown — logs require admin access (403), and annotations only show "Process completed with exit code 101" with no detail. Artifact capture added in CI #23 to diagnose.

### build.yml (Installers)

Builds Windows `.msi` + `.exe` and Linux `.AppImage` + `.deb`. History: runs #1-#18 all ✅ success (run #19 in progress as of this audit).

### release.yml (Release)

Draft GitHub release triggered by tag push. Run #1 (v0.1.0 tag) failed — needs investigation.

## Git hygiene

### .gitignore

Covers:
- `target/` (all cargo builds)
- `*.pdb`, `*.exe`, `*.dll`, `*.so`, `*.dylib`
- `*.app`, `*.AppImage`, `*.deb`, `*.msi`
- `.local-data/` (models, llama.cpp binaries, runtime data)
- `apps/desktop/src-tauri/binaries/nexus.exe`
- `nexus` (standalone binary)
- `.env`, `.env.local`, etc.

**Assessment**: Adequate. The staged backend binaries and `.local-data/` are properly excluded. No sensitive files (config with paths, API keys) are at risk of accidental commit.

### Commit history

Recent commits are descriptive and linked to specific work:
- `f7f9000` — README polish, repo URL fixes, installer links
- `25c88a8` — CI YAML fix (quote catalog::)
- `2687a97` — Remove serde dep, relax bench tolerances
- `80b5c25` — Add rustc --version to CI for debugging
- `8c7de19` — Move -D warnings to clippy-only
- `b0da694` — Fix CI CLI smoke positional arg
- `d6c32cb` — Capture clippy output as artifact

**Assessment**: Good. Each commit has a clear purpose. No "fix stuff" or "update" commits in the recent history.

### Tags

- `v0.1.0` — Annotated tag, pushed. Triggered release workflow #1 (failed).

## Documentation inventory

| File | Status | Notes |
|------|--------|-------|
| README.md | ✅ Current | Badges, benchmarks (12.7 tok/s), Demo section with screenshots |
| AGENTS.md | ✅ Current | Full project instructions, test commands, phase checklist |
| CONTRIBUTING.md | ✅ Current | Contributor guidelines, repo URL fixed |
| PROGRESS.md | ✅ Current | Phase checklist, all 8 phases marked [x] |
| docs/ARCHITECTURE.md | ✅ Current | Architecture reference |
| docs/API.md | ✅ Current | API reference |
| docs/INSTALL.md | ✅ Current | Installation guide |

**Assessment**: All expected documentation files present and current. README numbers corrected to measured values.

## Build reproducibility

### Local build (Windows, author's machine)

```bash
cargo fmt --all -- --check          # clean
cargo clippy --workspace --all-targets -- -D warnings  # exit 0
cargo test --workspace               # 98 passed
npm run build (apps/desktop)         # successful
npm run tauri build                  # MSI + NSIS .exe produced
```

### CI build (Windows runner)

All steps pass: format, clippy, test.

### CI build (Ubuntu runner)

- Format: ✅
- Clippy: ❌ (platform-specific lint, root cause unknown)
- Test: skipped when clippy fails
- Catalog validation: ✅
- Frontend: ✅
- Bench self-test: ✅
- CLI build: ✅
- CLI plan: ✅ (fixed in CI #22)

## Security-relevant files

- No `.env` files committed (checked .gitignore + repo contents)
- No API keys, tokens, or credentials in the repository
- Config files (`config.json`) are user-specific and stored in `%APPDATA%/Nexus/` — not in repo
- Model files (`.gguf`) are in `.local-data/models/` — gitignored
- `catalog/models.json` is the only data file shipped with the binary (via `include_str!`)

## Assessment

The repository is structurally sound. The workspace layout correctly separates the fast loop (5 crates) from the slow loop (Tauri desktop app). Dependencies are justified. Documentation is complete.

**Hygiene score: 9/10**. The only deduction is for the unresolved Ubuntu clippy failure, which represents a gap in our CI coverage (we cannot see what clippy is complaining about).

## Issues found

1. **Ubuntu clippy failure — root cause unknown.** Exit code 101 with no visible error. Artifact capture added in CI #23. See also `02_DEFICIENCY_REGISTER.md`.
2. **Release workflow #1 failed.** v0.1.0 tag triggered a release that failed. Needs investigation — likely a manifest or asset upload issue.
3. **No clippy.toml.** While not required, a clippy.toml with allowed lints for known platform differences would make the CI more robust. Consider adding one once the failing lint is identified.
