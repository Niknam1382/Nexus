# 08 — Security Audit

**Nexus Engineering Initiative — Security Review**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Scope

This audit covers the security posture of the Nexus codebase as of commit `648aded`. It examines:
- Network attack surface (API, download)
- Authentication and authorization
- Input validation and request handling
- Data at rest (config, session store, models)
- Process isolation (engine child process)
- Dependency security

## Network attack surface

### API server (127.0.0.1:11435)

**Attack surface: SMALL** (loopback-only by default)

The API server binds to `127.0.0.1` by default. From the AGENTS.md:
> Ports are bound to `127.0.0.1` by default. LAN exposure requires an explicit setting plus an API key.

**Confirmed in code**: `nexus-api/src/lib.rs` binds to `127.0.0.1:11435`. LAN exposure requires both a config change and an API key.

**Endpoints:**
- `GET /health` — No auth required. Returns tier + engine state. Low risk (information disclosure only).
- `GET /v1/models` — API key gate. Lists models with recommendations.
- `POST /v1/chat/completions` — API key gate. OpenAI-compatible chat endpoint.
- `POST /v1/flags` — API key gate. Returns llama-server flags for a model.
- `POST /v1/engine/load` — API key gate. Triggers model load.
- `POST /v1/engine/restart` — API key gate. Restarts engine.
- `POST /v1/engine/stop` — API key gate. Stops engine.
- `GET /v1/session` — API key gate. Lists sessions.
- `GET /v1/session/:id` — API key gate. Gets session detail.
- `POST /v1/session/:id/resume` — API key gate. Resumes a session.
- `GET /v1/catalog` — API key gate. Returns model catalog.
- `GET /v1/recommend` — API key gate. Returns recommendation for a context size.
- `GET /v1/plan` — API key gate. Returns placement plan.
- `GET /v1/engine/status` — API key gate. Returns engine status.
- `GET /v1/hardware` — API key gate. Returns hardware info.
- `PUT /v1/config` — API key gate. Updates config.

**Assessment**: All non-health endpoints are gated by API key. Health endpoint is intentionally unauthenticated (needed for load balancer health checks and supervisor probes).

### Download server (127.0.0.1:11437)

**Attack surface: SMALL** (loopback-only, internal use only)

The download server is an internal component for model downloads. It is not exposed to the user directly — the UI talks to the API server, which coordinates downloads.

### llama-server child process (127.0.0.1:11436)

**Attack surface: SMALL** (loopback-only, managed by supervisor)

llama-server is spawned by the supervisor as a child process. It binds to 127.0.0.1:11436. The engine is not directly accessible from outside the machine.

**Assessment**: The engine is properly isolated. The supervisor controls load/restart/stop.

## Authentication and authorization

### API key gate

The API uses an API key for authentication. The key is checked in the `auth` middleware (`nexus-api/src/routes.rs`).

**Implementation**: `Authorization: Bearer <key>` header checked against `cfg.api_key`.

**Assessment**:
- ✅ API key gate present on all non-health endpoints
- ✅ Key stored in config (user-controlled)
- ✅ Default config has no key set (loopback-only, no auth needed)
- ⚠️ No rate limiting — a client with a valid key can send unlimited requests
- ⚠️ No request size limits — a client can send arbitrarily large prompts

### Session Guard

Sessions are stored in SQLite (`nexus-api/src/session.rs`). Each session has a unique ID. Session replay is used for crash recovery.

**Assessment**:
- ✅ Sessions persisted before forward (crash-safe)
- ✅ Session IDs are opaque (not user-controlled)
- ⚠️ Session data includes conversation messages — privacy consideration if config is shared

### LAN exposure

LAN exposure requires both:
1. Config change (`listen` address from `127.0.0.1` to `0.0.0.0` or specific IP)
2. API key set

**Assessment**: This is a reasonable two-factor gate. A user must explicitly opt into LAN exposure AND set an API key. The default (loopback, no key) is safe.

## Input validation and request handling

### Request body handling

The proxy (`nexus-api/src/proxy.rs`) reads the full request body into memory before forwarding to the engine:

```rust
let body = req.body().await?;  // Reads entire body into memory
```

**Risk**: A malicious client could send a very large request body (e.g., a 100 MB prompt), causing memory exhaustion.

**Assessment**: ⚠️ No request size limit. The proxy reads the full body into memory. For a loopback-only service, this is a low risk (only local processes can send requests). For LAN-exposed setups, this is a moderate risk.

### Model ID validation

Model IDs are validated against the catalog (`nexus-api/src/routes.rs`):

```rust
let model = model_or_exit(&cat, model_id)?;
```

**Assessment**: ✅ Model IDs are validated against the catalog. Arbitrary model IDs are rejected.

### Context size validation

Context sizes are validated by the planner (`nexus-core/src/plan.rs`). The context ladder ensures that requested context sizes are within the model's supported range.

**Assessment**: ✅ Context sizes are validated. Invalid sizes are rejected or fell back.

### JSON parsing

Request bodies are parsed as JSON (`axum::Json`). Invalid JSON returns a 400 error.

**Assessment**: ✅ Standard JSON parsing. Invalid JSON is rejected.

## Data at rest

### Config file (`config.json`)

Stored in `%APPDATA%/Nexus/config.json` (Windows) or `~/.config/Nexus/config.json` (Linux/macOS).

**Contains**: API key (if set), models_dir, llama_server path, context settings, KV type, threading, etc.

**Assessment**: ✅ Config is user-specific, not in the repo. The file is created by the application, not shipped. No sensitive data in the repo.

### Session store (SQLite)

Stored in the cache dir (`nexus-api/src/session.rs`).

**Contains**: Session metadata and message transcripts.

**Assessment**: ✅ SQLite database is local, user-specific. No network exposure.

### Model files (`.gguf`)

Stored in the models directory (user-configurable, default `~/.cache/nexus/models/`).

**Assessment**: ✅ Model files are large binary files, not secrets. They are gitignored.

### llama.cpp build

Stored in `.local-data/llama-cuda/` (Windows) or similar.

**Assessment**: ✅ llama.cpp build is gitignored. Not shipped with the repo.

## Process isolation

### Supervisor → engine

The supervisor (`nexus-engine/src/supervisor.rs`) spawns llama-server as a child process. The child process is:

- Spawned with `tokio::process::Command`
- Monitored via health checks (2s interval)
- Killed on hang (timeout-based)
- Restarted with exponential backoff (1/2/5/10s)

**Assessment**: ✅ Engine is properly isolated as a child process. Supervisor controls lifecycle.

### Engine → user

The engine (llama-server) communicates with the proxy via a local Unix socket or TCP port (127.0.0.1:11436). The proxy forwards requests to the engine and streams responses back to the user.

**Assessment**: ✅ Engine is not directly accessible to the user. All communication goes through the proxy.

## Dependency security

### Known vulnerabilities

No known vulnerabilities in the dependency tree as of this audit. The dependencies are well-established crates (axum, tokio, serde, sqlx, reqwest, sha2) with active maintenance.

### Supply chain

All dependencies are from crates.io (the standard Rust registry). No custom or untrusted sources.

**Assessment**: ✅ Standard Rust dependency model. No supply chain risks beyond the normal crates.io model.

## Security findings

| # | Finding | Severity | Status |
|---|---------|----------|--------|
| 1 | No rate limiting on API | Medium | Open — needs implementation |
| 2 | No request size limit | Medium | Open — needs implementation |
| 3 | Session data includes messages | Low | By design — document as limitation |
| 4 | Health endpoint unauthenticated | Low | By design — needed for probes |
| 5 | LAN exposure requires explicit opt-in | Low | By design — acceptable |

## Recommendations

1. **Add rate limiting** — Implement a simple token bucket per API key. Limit to N requests per minute. This is the highest-priority security improvement.

2. **Add request size limit** — Cap request body size at a reasonable value (e.g., 1 MB for prompts). Reject larger requests with 413.

3. **Document session data limitation** — Add a note in docs/API.md that session transcripts include conversation messages and are stored locally.

## Assessment

**Security posture: GOOD for loopback-only use. NEEDS IMPROVEMENT for LAN-exposed setups.**

The default configuration (loopback, no API key) is secure for single-user laptop use. The API key gate provides adequate protection for LAN-exposed setups. The two main gaps (rate limiting, request size limits) are important for LAN-exposed setups but low risk for loopback-only use.

The codebase follows Rust best practices (no unsafe, proper error handling, validated inputs). No obvious vulnerabilities in the dependency tree.
