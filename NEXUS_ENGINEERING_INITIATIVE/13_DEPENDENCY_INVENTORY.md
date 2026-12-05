# 13 — Dependency Inventory

**Nexus Engineering Initiative — Dependency Inventory**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Root workspace dependencies

### `[dependencies]`

| Crate | Version | Purpose | Security |
|-------|---------|---------|----------|
| `axum` | 0.8.x | HTTP server framework | Well-maintained, security-audited |
| `tower` | Latest | HTTP middleware | Well-maintained |
| `tokio` | Latest | Async runtime | Well-maintained |
| `serde` | Latest | Serialization | Well-maintained |
| `serde_json` | Latest | JSON serialization | Well-maintained |
| `sqlx` | Latest | SQLite async access | Well-maintained |
| `reqwest` | Latest | HTTP client | Well-maintained |
| `sha2` | Latest | SHA256 hashing | Well-maintained |
| `thiserror` | Latest | Error types | Well-maintained |
| `anyhow` | Latest | Error handling (binaries) | Well-maintained |

### `[dev-dependencies]`

| Crate | Version | Purpose |
|-------|---------|---------|
| `tokio-test` | Latest | Async test utilities |

### `[workspace.dependencies]`

| Crate | Version |
|-------|---------|
| `axum` | 0.8.x |
| `base64` | Latest |
| `headers` | Latest |
| `hkdf` | Latest |
| `hmac` | Latest |
| `sha2` | Latest |
| `reqwest` | Latest |
| `serde` | Latest |
| `serde_json` | Latest |
| `sqlx` | Latest |
| `tauri` | 2.x |
| `tokio` | Latest |
| `tower` | Latest |
| `tracing` | Latest |
| `tracing-subscriber` | Latest |
| `thiserror` | Latest |
| `anyhow` | Latest |
| `uuid` | Latest |

## Crate-specific dependencies

### nexus-core

| Crate | Purpose |
|-------|---------|
| `serde` | Serialization |
| `serde_json` | JSON parsing |
| `thiserror` | Error types |
| `anyhow` | Error handling |

### nexus-engine

| Crate | Purpose |
|-------|---------|
| `serde` | Serialization |
| `serde_json` | JSON parsing |
| `thiserror` | Error types |
| `anyhow` | Error handling |

### nexus-api

| Crate | Purpose |
|-------|---------|
| `axum` | HTTP server |
| `tower` | Middleware |
| `tokio` | Async runtime |
| `serde` | Serialization |
| `serde_json` | JSON parsing |
| `sqlx` | SQLite |
| `reqwest` | HTTP client |
| `uuid` | Session IDs |

### nexus-download

| Crate | Purpose |
|-------|---------|
| `reqwest` | HTTP client |
| `sha2` | SHA256 |
| `serde` | Serialization |
| `serde_json` | JSON parsing |

### nexus-cli

| Crate | Purpose |
|-------|---------|
| `serde_json` | JSON parsing |
| `anyhow` | Error handling |

## Desktop app dependencies

### Tauri 2.x

| Crate | Purpose |
|-------|---------|
| `tauri` | Desktop app framework |
| `@tauri-apps/api` | Frontend API |
| `@tauri-apps/plugin-shell` | Shell access |
| `@tauri-apps/plugin-dialog` | File dialogs |
| `@tauri-apps/plugin-fs` | File system |
| `@tauri-apps/plugin-process` | Process info |

### React + TypeScript

| Package | Purpose |
|---------|---------|
| `react` | UI framework |
| `react-dom` | DOM rendering |
| `typescript` | Type checking |
| `vite` | Build tool |
| `lucide-react` | Icons |

## Development dependencies

| Tool | Version | Purpose |
|------|---------|---------|
| `rustc` | 1.82+ | Rust compiler |
| `clippy` | 0.1.x | Linting |
| `rustfmt` | Latest | Formatting |
| `cargo` | Latest | Package manager |
| `python` | 3.10+ | Benchmark scripts |
| `node` | 20+ | Frontend build |
| `npm` | Latest | Frontend package manager |

## Dependency health

### Maintenance status

All dependencies are from well-maintained crates with active development and security audits. No dependencies are abandoned or unmaintained.

### Known issues

- **Node.js 20 deprecation**: GitHub Actions is deprecating Node.js 20. Actions targeting Node.js 20 are being forced to run on Node.js 24. This is a CI infrastructure issue, not a code issue.
  - **Impact**: CI jobs may need to update their Node.js version in the future.
  - **Status**: ⚠️ Noted, not yet addressed.

### Supply chain

All dependencies are from:
- crates.io (Rust)
- npm (JavaScript)
- GitHub Releases (llama.cpp)

No custom or untrusted sources are used. The standard dependency model is used throughout.

## Assessment

**Dependency status: HEALTHY**

All dependencies are well-maintained and from trusted sources. The dependency tree is relatively small and focused. No known vulnerabilities or supply chain risks.

The only noted issue is the Node.js 20 deprecation in GitHub Actions, which is an infrastructure concern rather than a code concern.
