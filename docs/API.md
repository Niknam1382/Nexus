# API

Nexus listens on `http://127.0.0.1:11435` by default and speaks the OpenAI chat
API, so existing clients work unchanged:

```python
from openai import OpenAI

client = OpenAI(base_url="http://127.0.0.1:11435/v1", api_key="not-needed")
for chunk in client.chat.completions.create(
    model="gpt-oss-20b",
    messages=[{"role": "user", "content": "Summarise the plan in one line."}],
    stream=True,
):
    print(chunk.choices[0].delta.content or "", end="")
```

`api_key` is only checked when one is configured (`NEXUS_API_KEY` or
`api_key` in `config.json`). Without one, loopback requests need no header.

## OpenAI-compatible endpoints

| Method | Path | Notes |
| --- | --- | --- |
| `GET` | `/health` | never requires a key; `status` is `ok` or `degraded` |
| `GET` | `/v1/models` | catalog + `nexus` block: `loaded`, `downloaded`, variants |
| `POST` | `/v1/chat/completions` | streaming and non-streaming, tool calling via `--jinja` |

Streaming is SSE, passed through from the engine. A mid-stream engine failure
emits one extra frame and ends the stream:

```
data: {"nexus":{"error":"engine_restarting","detail":"..."},"choices":[{"delta":{},"index":0,"finish_reason":null}]}
```

### Response headers

| Header | Meaning |
| --- | --- |
| `X-Nexus-Model` | model id actually serving |
| `X-Nexus-Context` | context size the engine was launched with (may be below the request) |
| `X-Nexus-KV` | KV cache precision in use (`q8_0`, `f16`, `q4_0`) |
| `X-Nexus-Engine-Generation` | increments on every engine start |
| `X-Nexus-Engine-Port` | loopback port of the child engine |
| `X-Nexus-Restart` | `true` when the engine restarted since the previous request |

A client seeing `X-Nexus-Restart` should know the answer it is receiving comes from
a freshly launched engine; the conversation itself was replayed by Session Guard.

## Control plane

These are Nexus-specific; the UI is built on them.

| Method | Path | Purpose |
| --- | --- | --- |
| `GET` | `/v1/hardware` | GPU/CPU/RAM/disk probe, tier, warnings |
| `GET` | `/v1/catalog?ctx=65536` | catalog + per-model recommendation at that context |
| `GET` | `/v1/recommend?ctx=65536` | just the ranking |
| `POST` | `/v1/plan` | plan one model without loading it |
| `GET` | `/v1/engine` | engine state, pid, generation, restarts, log tail |
| `POST` | `/v1/engine/load` | plan + launch |
| `POST` | `/v1/engine/restart` | kill and relaunch the last known good config |
| `POST` | `/v1/engine/stop` | stop the engine (the API stays up) |
| `GET` | `/v1/models/local` | manifest entries, which files are present |
| `POST` | `/v1/models/download` | start (or resume) a download |
| `GET` | `/v1/models/downloads` | progress for every download |
| `POST` | `/v1/models/import` | index a local `.gguf` |
| `GET` | `/v1/session` | recent sessions |
| `GET`/`DELETE` | `/v1/session/{id}` | inspect / forget a session |
| `POST` | `/v1/session/{id}/resume` | replay system prompt + last N turns |
| `GET` | `/v1/system` | paths, ports, effective config, base URL |
| `POST` | `/v1/config` | persist a whitelisted subset of settings |

### `POST /v1/plan`

```json
{
  "model_id": "gpt-oss-20b",
  "ctx": 131072,
  "kv": "q8_0",
  "speculative": false,
  "pinning": "balanced"
}
```

Returns a `Plan`. The fields worth reading first:

| Field | Meaning |
| --- | --- |
| `ctx` vs `ctx_requested` | `ctx < ctx_requested` means the ladder negotiated down |
| `quant` | the quantization the tier policy selected |
| `n_gpu_layers` (`-ngl`) | transformer layers on the GPU |
| `n_cpu_moe` (`-ncmoe`) | MoE layers whose experts stay on the CPU |
| `vram_mb` / `ram_mb` | estimated footprints, safety margin included |
| `disk_streaming` | expert weights stream from disk |
| `estimated_tok_s` / `estimated_ttft_ms` | **model output**, not a measurement |
| `speed_floor_tok_s` | the floor this model class must clear (3.0 or 1.0) |
| `warnings[]` | `code`, `severity`, human-readable `message` |

Example: 128K requested on the reference T0 laptop

```json
{
  "model_id": "gpt-oss-20b",
  "ctx": 65536,
  "ctx_requested": 131072,
  "quant": "IQ3_XXS",
  "fell_back": true,
  "warnings": [
    {
      "code": "ContextReduced",
      "severity": "Warning",
      "message": "131072-token context does not fit (4.0 GB VRAM, 16.0 GB RAM); using 65536 tokens..."
    }
  ]
}
```

### `POST /v1/engine/load`

```json
{
  "model_id": "gpt-oss-20b",
  "ctx": 65536,
  "kv": "q8_0",
  "speculative": false,
  "pinning": "aggressive"
}
```

`quant` is optional; without it the tier policy decides. The overrides apply to
this launch only — they are not written to `config.json`. Returns immediately;
poll `GET /v1/engine` until `state` is `ready` (a 120B model loading from SSD can
take minutes).

### `POST /v1/session/{id}/resume`

```json
{
  "session_id": "chat-6f1c…",
  "messages": [{ "role": "system", "content": "…" }, { "role": "user", "content": "…" }],
  "engine_ready": true,
  "model": "gpt-oss-20b",
  "generation": 3,
  "instructions": "POST these messages to /v1/chat/completions to continue the conversation"
}
```

The session id is whatever the client sent in `X-Nexus-Session` (or the `user`
field). Clients that send neither share the session `"default"`.

### `POST /v1/config`

Writable keys: `threads`, `context`, `kv`, `speculative`, `pinning`,
`flash_attention`, `cache_reuse`, `batch_size`, `ubatch_size`, `models_dir`.
Anything else is rejected with the allowed list. The response includes `restart_required: true`
because the running process keeps its in-memory configuration.

## Errors

OpenAI's shape, so SDKs surface them properly:

```json
{ "error": { "message": "…", "type": "engine_unavailable", "code": 503 } }
```

| Status | `type` | When |
| --- | --- | --- |
| 400 | `invalid_request_error` | bad JSON, unknown model/quant, model not downloaded |
| 401 | `authentication_error` | key required and missing/wrong |
| 404 | `not_found` | unknown session |
| 503 | `engine_unavailable` | engine crashed/loading — retry in a moment |
| 502 | `upstream_error` | engine reached but the request failed |
| 500 | `internal_error` | bug; check the log |

## CORS and binding

The API binds to `127.0.0.1` by default and allows any origin, so a browser app
on another local port can talk to it. Binding to a non-loopback address is
**refused** unless an API key is set — an unauthenticated LLM endpoint on a LAN
is a foot-gun, not a feature.
