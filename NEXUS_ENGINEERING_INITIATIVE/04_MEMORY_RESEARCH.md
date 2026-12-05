# 04 — Memory Research

**Nexus Engineering Initiative — Memory Research**
Generated: 2026-12-05

## Overview

This document surveys memory technologies relevant to Nexus's Session Guard and potential future improvements: how chat state, inference context, and generation state can be persisted and restored.

## Session Guard (current implementation)

Nexus uses SQLite (rusqlite) for session persistence:
- **Schema**: `sessions` table + `session_messages` table
- **Mode**: WAL (Write-Ahead Logging) with NORMAL sync
- **Content**: Chat messages only (role, content, timestamps)
- **Recovery**: On session switch, last 20 messages are replayed to the engine to restore context

### Strengths
- WAL mode provides good write performance and crash recovery
- NORMAL sync balances durability and speed
- Simple, well-tested (8 integration tests in nexus-api)
- Works on any platform with SQLite

### Limitations
- Cannot restore KV cache state — must replay messages
- Cannot restore partial generation state
- No checkpoint/restart capability for long generations
- Session replay adds latency on session switch

## KV Cache Persistence (research)

### llama.cpp capabilities
llama.cpp's server has experimental support for:
- **Context save/load**: `--ctx-size` + save/load mechanisms
- **Model state serialization**: Not directly exposed in llama-server
- **KGU (KV GPU) cache**: Stored on GPU, not easily serializable

The KV cache is the biggest barrier to true session restoration. Even if we save chat messages, the engine must reprocess them to rebuild the KV cache.

### Approaches

#### 1. Engine checkpoint API (medium effort)
Add an HTTP endpoint to llama-server (or a wrapper) that serializes the current KV cache to disk. On restart, load the checkpoint.

**Pros**: True session restoration, no replay needed
**Cons**: Requires modifying llama-server or building a wrapper; GPU KV cache is hard to serialize; large files (65536 context × model size)

#### 2. Incremental replay optimization (low effort)
Optimize the 20-message replay to be as fast as possible:
- Use batch sending instead of individual messages
- Pre-warm the engine before switching sessions
- Cache the replay tokens in the Session Guard

**Pros**: Easy to implement, improves perceived latency
**Cons**: Still requires replay, not true restoration

#### 3. Server-side session persistence (medium effort)
Extend llama-server's API to support named sessions that persist KV cache on the server side.

**Pros**: Clean separation, leverages llama.cpp internals
**Cons**: Requires llama.cpp modifications, may not be upstreamed

## Prior Art

### Text Generation WebUIs
- **oobabooga Text Generation WebUI**: Uses `--save-dir` for model state; session history in browser localStorage
- **KoboldAI**: KoboldCpp has session save/load with context preservation
- **SillyTavern**: Browser-based, stores conversations in IndexedDB, no KV cache persistence

### API Services
- **OpenAI**: No session persistence; client must manage context
- **Anthropic**: Same — stateless API, client manages conversation history
- **Google Gemini**: Has implicit context window management but no user-controlled persistence

### Local Inference Engines
- **LM Studio**: Session history in app state, no KV cache persistence
- **GPT4All**: Similar — chat history persisted, KV cache not
- **llama.cpp serve**: Has `/load` and `/save` endpoints for context (experimental)

## Recommendations for Nexus

### Short-term (this session)
1. ✅ Session Guard is adequate for current use case
2. Document the replay limitation in the README
3. Consider adding batch replay optimization

### Medium-term
4. Investigate llama.cpp `/save` and `/load` endpoints for KV cache persistence
5. Add session creation time and model info to make recovery more reliable
6. Consider a "warm" session pool for fast switching

### Long-term
7. If llama.cpp supports KV cache serialization, implement session checkpoint/restore
8. Consider a dedicated session server that maintains engine state per session
