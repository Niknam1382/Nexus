# Architecture

Nexus runs MoE models that are far larger than the machine's memory, at a speed
that is still usable, without ever taking the agent session down with it. This
document explains how, and — just as importantly — which claims are measured and
which are modelled.

```mermaid
flowchart LR
  subgraph Client
    UI["Tauri + React UI"]
    SDK["OpenAI SDK / agent"]
  end

  subgraph Nexus["nexus serve (Rust)"]
    API["API :11435<br/>proxy + control plane"]
    SG[("Session Guard<br/>SQLite")]
    SUP["Supervisor<br/>2 s health · backoff 1/2/5/10 s"]
    PLAN["Planner<br/>hardware × catalog × context"]
  end

  subgraph Engine
    LS["llama-server :11436<br/>loopback only"]
    GGUF[("GGUF on disk<br/>SSD-streamed experts")]
  end

  UI -->|HTTP| API
  SDK -->|HTTP| API
  API -->|persist before forward| SG
  API -->|SSE passthrough| LS
  PLAN -->|LaunchSpec| SUP
  SUP -->|spawn / kill / relaunch| LS
  LS -->|mmap read| GGUF
  SUP -.->|health| LS
```

Everything except the UI is a single Rust binary. The UI can do nothing the CLI
cannot, which keeps the desktop app a thin shell and makes every behaviour
scriptable.

## Process model

| Process | Port | Lifetime | Responsibility |
| --- | --- | --- | --- |
| `nexus serve` | 11435 | the app | API, proxy, planning, downloads, sessions |
| `llama-server` | 11436 | supervised | inference; bound to loopback, never exposed |

The engine is a **child process**, not a library. That is the single most
important design decision in the project: a corrupted KV cache, a driver reset,
or an allocator that cannot satisfy a 2 GB request kills a process instead of the
orchestrator. The supervisor then relaunches it with the same configuration.

## The memory model

For a MoE model, what costs time per token is the **active** weights, not the
resident ones. A 120B model with 5.1B active parameters only reads ~5.1B
parameters' worth of bytes to produce a token — if those bytes are findable.
Nexus therefore splits memory three ways:

```
weights = variant.size_mb
non_expert = non_expert_params_b × bpw / 8        # embeddings, attention, norms
expert     = weights − non_expert

GPU:  non_expert + KV(ctx, kv) + overhead(ctx) + pinned whole expert layers
RAM:  the expert layers that did not fit on the GPU
Disk: the expert bytes that did not fit in RAM (memory-mapped, streamed)
```

`overhead(ctx) = 512 MiB + 48 MiB per 8K of context` covers compute buffers and
allocator fragmentation. Every comparison against a budget is multiplied by
`SAFETY = 1.06`: the failure we care about is not "a little slow", it is
"OOM at token 60 000 of a 64K session". A plan that only fits without headroom
is not a plan.

The KV cache is the other half of the problem, and it is why quantization is not
optional:

| Precision | Bytes / element | 64K cache, 24-layer / 8 KV-head / 128-dim |
| --- | --- | --- |
| f16 | 2.00 | ~3.0 GiB |
| q8_0 | 1.0625 | ~1.6 GiB |
| q4_0 | 0.5625 | ~0.85 GiB |

`bytes_per_element` includes the per-block f16 scale (34 bytes per 32 values for
q8_0). q8_0 is the default because it halves the cache for a quality loss that is
not measurable in agent tasks, and because that ~1.4 GiB is exactly the
difference between 64K fitting and not fitting on a 4 GB card.

## Optimizations

### 1. Static expert pinning (`-ncmoe`), not an LRU expert cache

The obvious approach — cache the hottest experts and evict the rest — makes
throughput *unpredictable*: a token that touches an evicted expert stalls on a
RAM or disk fetch, and the tail latency is what kills an agent session. Nexus
instead pins **whole expert layers**, computed once from (model, VRAM, context,
pinning aggressiveness), and keeps that layout for the process lifetime:

```
free   = vram_budget − (non_expert + KV + overhead) × SAFETY
wanted = free × pinning.factor()          # 0.70 / 0.90 / 1.00
pinned = floor(wanted / (expert_bytes / n_moe_layers))
pinned = min(pinned, n_moe_layers − 1)    # never pin everything: buffers need room
-ncmoe = n_moe_layers − pinned
```

Every decode step then has the same cost. Predictability is the feature; the
steady-state hit rate of an LRU cache can be higher while still being worse for
the workload this project targets.

### 2. Two-pass context ladder

The ladder is `128K → 64K → 32K → 16K → 8K`. The planner runs it **twice**:

1. first pass with SSD streaming **disallowed** — demand a fully resident plan;
2. only if nothing fits, a second pass that permits streaming.

That ordering is what makes "128K on a 4 GB card" land on 64K instead of silently
streaming half the model from disk. A negotiated-down context is always reported
(`WarningCode::ContextReduced`, `X-Nexus-Context`, and a UI prompt offering the
smaller size). Nothing is ever negotiated *up*.

### 3. SSD streaming for models larger than RAM

For `gpt-oss-120b` on a 16 GB laptop, the expert tensors do not fit anywhere.
They are memory-mapped and page-faulted in on demand, and Nexus makes that
survivable:

- **`--direct-io`** when streaming: bypass the page cache for the bulk file so
  the hot working set is not evicted by the streaming reads themselves.
- **Working-set check**: streaming is only permitted when
  `1.6 × active_bytes + KV + overhead ≤ RAM budget`. Below that ratio the page
  cache thrashes and the plan is rejected rather than shipped.
- **Router-aware prefetch** (`nexus-engine::prefetch`): the GGUF header gives the
  exact byte range of every expert tensor. Before the engine is declared ready,
  those ranges are warmed in a bounded background pass
  (`prefetch_budget_mb`, default 4 GiB), so the first tokens do not pay the cold
  miss.
- **Disk classification by measurement**: a 16 MiB probe file, 600 random 4 KiB
  reads, median latency. Above 3 ms (or under 180 MB/s) the volume is treated as
  spinning rust and streaming plans are marked **critical** — the estimate is
  computed from the measured bandwidth, not from a marketing number.

### 4. KV quantization by default

`-ctk q8_0 -ctv q8_0` is applied unless the user explicitly switches to f16.
The setting exists; the default is never f16 for long context.

### 5. Speculative decoding, toggleable

A Qwen3-0.6B draft model (`--model-draft`, `--draft-max`, `--draft-min`,
`--draft-p-min 0.55`) drafts tokens the target verifies in one pass. It is off by
default because the draft model costs VRAM that a T0 machine would rather spend
on pinned experts, and because while experts are streaming the draft competes for
the same page cache — the planner disables it automatically in that case and says
so.

### 6. Prompt cache reuse for agents

`--cache-reuse 256` keeps the shared prefix of a conversation resident. An agent
re-sends its system prompt and tool definitions on every turn; at 64K context
that prefix is thousands of tokens of prefill. Reuse is what makes turn 2 cheap.

### 7. Heterogeneous CPU/GPU scheduling

llama.cpp's own layer split does the work: attention and KV live in VRAM, expert
layers are assigned to GPU (`pinned`) or CPU (`-ncmoe`) as whole units, and the
thread count is clamped to physical cores (P-cores) because the CPU side is
bandwidth-bound and oversubscribing hurts. Nexus contributes the *assignment*, not
a custom scheduler.

## Stability

### Supervisor

An actor owning exactly one engine process:

- `/health` every 2 s; two consecutive misses (~4 s of silence) or a dead child is
  a crash;
- kill the process tree, back off `1 s → 2 s → 5 s → 10 s`, relaunch the **last
  known good** `LaunchSpec` (byte-identical argv);
- an OOM at load does **not** retry the same impossible configuration: it steps
  one rung down the context ladder (`degrade()`), logs the change, and surfaces
  the new size;
- after 4 consecutive failures it stops and waits for a human rather than
  spinning;
- every successful start bumps `generation`, which is how the proxy knows to tell
  the client `X-Nexus-Restart: true`.

### Session Guard

The proxy writes the **full message array to SQLite before forwarding** the
request. If the engine dies mid-stream, the transcript on disk is already
coherent; the next request (or `POST /v1/session/{id}/resume`) replays the system
prompt plus the last `session_messages` (default 20) turns. At most the in-flight
assistant message is lost, and the client is asked for it again anyway.

### Restart budget

`recovery_budget_ms = backoff(MISS_LIMIT) + health_interval × MISS_LIMIT`
= 5 000 + 2 × 2 000 = **9 000 ms** with the default configuration, comfortably
inside the 10 s requirement. It is exposed at `GET /v1/engine` so the UI can show
the honest number instead of a slogan.

## What is *not* implemented

Being explicit about this is part of the project's contract:

- **CECAR-style cache-aware expert routing** is not implemented. It requires
  changes inside the inference engine's router (or a fine-tune), and Nexus treats
  `llama-server` as an opaque child process. The cheap, stable subset — knowing
  where the expert bytes are and warming them — is implemented as prefetch.
- **ReMoE-style router fine-tuning** is not implemented: Nexus runs published
  GGUFs unmodified. Fine-tuning would change the weights users download.
- **Custom CUDA/Metal kernels**: none. Optimization happens in placement,
  quantization choice, I/O and lifecycle.
- **Throughput numbers in the README are model estimates, not measurements**,
  unless the row says otherwise. `nexus-core::plan::estimate` models bytes moved
  per token divided by where those bytes live, with a fixed per-token cost that
  grows with context. It is calibrated to be conservative; `bench/bench.py`
  exists to replace every estimate with a measurement, and
  `--assert-tok-s` fails loudly rather than passing quietly.

## Verification

```bash
cargo test --workspace                                   # 100+ unit/integration tests
cargo clippy --workspace --all-targets -- -D warnings
python bench/bench.py --self-test                        # timing pipeline, no model
python bench/bench.py --tier T0 --model gpt-oss-20b --ctx 65536 --assert-tok-s 3.0
```

The planner is tested by fabricating hardware (`HardwareInfo::synthetic`), so the
T0/T2/T3 policies are asserted without a GPU:

- `t0_recommends_gpt_oss_20b_iq3_at_64k`
- `t0_marks_120b_experimental_and_requires_ssd`
- `context_ladder_negotiates_down_instead_of_failing`
- `t3_runs_120b_resident`
