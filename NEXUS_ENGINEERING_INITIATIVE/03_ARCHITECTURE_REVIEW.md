# 03 — Architecture Review

**Nexus Engineering Initiative — Architecture Review**
Generated: 2026-12-05

## System Overview

Nexus is a local-first AI inference platform. The architecture is three-tier:

```
┌─────────────────────────────────────────────────────┐
│                     Frontend (Tauri)                 │
│   React + TypeScript + Tauri IPC                    │
│   Window frame, chat UI, settings, downloads        │
├───────────────┬──────────────────┬──────────────────┤
│               │                  │                  │
▼               ▼                  ▼
┌────────┐   ┌─────────────┐   ┌───────────────────┐
│Config  │   │  API Server │   │   Backend Binary  │
│ SQLite │◄──► (port 11435)│◄──┤ (llama-server)    │
│(WAL)   │   │  Rust/axum  │   │  (GPU offload)    │
└────────┘   └──────┬──────┘   └───────────────────┘
                    │
              ┌─────▼─────┐
              │ reqwest   │  (HTTP proxy)
              └───────────┘
```

## Tier 1: Frontend (Tauri + React)

### Strengths
- Clean component hierarchy: `App.tsx` → `ChatWindow` → `MessageList` → `MessageBubble`
- Good use of React state: `messages` list, `status` enum, `thinking` flag
- Settings persisted in SQLite via Tauri commands
- Download progress with speed/ETA display

### Weaknesses
- `api.ts`: API key stored in `localStorage` — acceptable for local dev but no encryption
- `App.tsx`: download speed calculation is client-side, fragile against reconnects
- Settings window is a separate top-level window; navigation is non-standard

## Tier 2: Backend (nexus-core + nexus-api + nexus-engine)

### Strengths
- Clean separation: `nexus-core` (planning, catalog, hardware detection) is pure Rust, zero I/O
- `nexus-api` is a thin HTTP layer on top of `nexus-core`
- `nexus-engine` orchestrates llama-server as a subprocess
- Session Guard uses SQLite WAL mode for durability
- Hardware detection probes actual disk performance, not just capacity
- Planning algorithm is deterministic and well-tested

### Weaknesses
- API has no rate limiting, no request timeout, no body size limit
- `nexus-cli` has zero unit tests
- No structured logging (no `tracing` or request IDs)
- `HardwareInfo` re-detects on every `recommend()` call — disk probe is 16 MB write

## Tier 3: Engine (llama-server subprocess)

### Strengths
- Correct llama-server CLI construction for GPT-OSS 20B (MXFP4, 65536 ctx, 24 layers GPU, 23 MoE CPU experts)
- Subprocess management with supervisor backoff ladder (1s/2s/5s/10s, max 4 attempts)
- Hybrid Intel MoE handling: +1 thread for CPU experts
- Engine health check via `/health` endpoint with timeout
- Graceful shutdown handling

### Weaknesses
- Engine path is hardcoded to `localhost:11436` — no config option for remote engine
- No engine version detection (assumes llama.cpp compatible server)
- No checkpoint/restore of KV cache between crashes

## Data Flow

### Chat completion flow
```
User sends message
  → Frontend POSTs to /v1/chat/completions
    → API server validates config (writable keys whitelist)
      → Gets chat history (last N messages from SQLite)
        → Proxies to llama-server at 11436
          → SSE stream back to frontend
            → Frontend renders each chunk as it arrives
```

### Planning flow
```
User clicks "Load Model" (or API GET /plan)
  → API server loads catalog.json
    → Detects hardware (GPU, VRAM, disk speed)
      → Calls plan_model() in nexus-core
        → Returns ranked model recommendations
```

### Session persistence
```
On new message:
  → Insert message into session_messages table
    → Update session metadata (updated_at)

On session switch:
  → Load messages from SQLite for target session
    → Replay last 20 messages to llama-server to restore context
```

## Security Posture

### What's done well
- Config keys are whitelisted (`WRITABLE_CONFIG_KEYS`) — prevents arbitrary config injection
- Session files are created per-session (unique paths via `create_new(true)`)
- Engine subprocess is spawned with controlled arguments
- No credentials in source code

### Gaps
- No authentication (intentional for local-only use — documented as such)
- No input validation on prompt length
- No request body size limit
- No rate limiting
- No HTTPS/TLS (loopback only, acceptable for local dev)
- API key stored in localStorage (frontend) — no server-side encryption

### Threat model (local-only)
Since the API is bound to `127.0.0.1:11435` only, the primary threats are:
1. Malicious local process exploiting API (the user's machine is the trust boundary)
2. Model files / config files tampered with by another local process
3. Llama-server binary compromised (user's responsibility)

For a local-only tool, this is acceptable. The gaps become critical only if the API is exposed beyond loopback, which the config explicitly warns against.

## Performance Characteristics

### Measured (T0 hardware: RTX 4070 Ti Super 16GB, 8-core CPU, fast SSD)
- gpt-oss-20b MXFP4 at 64K context: 12.7 tok/s average, seed 91-100
- VRAM: 14.5 GB used (model 12.1 GB + KV cache + overhead)
- GPU layers: 24, CPU MoE experts: 23

### Planned improvements
- Speculative decoding support (not yet implemented in args.rs)
- Batch size tuning (currently 512/128)
- SSD caching for KV data (not yet implemented)

## Dependencies

### External
- `llama-server` (llama.cpp) — subprocess for inference
- `models.json` — catalog of available models with HF URLs
- `.gguf` files — model weights (downloaded from HF)

### Cargo
- `axum` 0.7 — HTTP server
- `reqwest` — upstream proxy client
- `rusqlite` — SQLite session store
- `serde` / `serde_json` — serialization
- `tokio` — async runtime
- `tracing` — logging (minimal usage currently)

Total dependency footprint is reasonable for a Rust application of this scope.

## Testing Strategy

| Crate | Tests | Type |
|---|---|---|
| nexus-api | 20 (12 unit + 8 integration) | API routes, session store, config |
| nexus-core | 42 | Planning algorithm, hardware detection, catalog loading, GGUF parsing |
| nexus-download | 13 | Download logic, speed calculation |
| nexus-engine | 23 | llama-server CLI construction, supervisor logic, hardware probing |
| **Total** | **98** | All pass |

CI runs all tests on every push to main.

## Recommendations

### Short-term (this session)
1. ✅ Fix CI YAML parse error (done)
2. ✅ Fix PlanRequest default consistency (done)
3. Add request body size limit to API
4. Add request timeout to upstream proxy

### Medium-term
5. Add rate limiting middleware
6. Add structured logging with request IDs
7. Add unit tests to nexus-cli
8. Validate catalog quant files exist on HF in CI

### Long-term
9. Consider KV cache checkpoint/restore
10. Consider speculative decoding implementation
11. Consider remote engine support (configurable engine URL)
