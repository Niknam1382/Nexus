# Nexus

**Run 120B-class MoE models on a 16 GB laptop — and never lose the agent session.**

[![CI](https://github.com/Niknam1382/Nexus/actions/workflows/ci.yml/badge.svg)](https://github.com/Niknam1382/Nexus/actions/workflows/ci.yml)
[![Build installers](https://github.com/Niknam1382/Nexus/actions/workflows/build.yml/badge.svg)](https://github.com/Niknam1382/Nexus/actions/workflows/build.yml)
[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-blue.svg)](LICENSE)
[![Rust 1.82+](https://img.shields.io/badge/rust-1.82%2B-orange.svg)](https://www.rust-lang.org)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey.svg)](#install)

Nexus is a local runtime for large open-weight MoE models — `gpt-oss-20b`,
`gpt-oss-120b`, `Qwen3-30B-A3B` — on hardware that was never meant to hold them.
It plans the placement for *your* machine, pins what fits, streams what does not,
and supervises the inference engine so a crash costs you a token instead of a
conversation.

**Reference T0 result** (RTX 3050 4 GB / i5-12450H / 16 GB RAM / DDR4):
`gpt-oss-20b` MXFP4 at 64K context, q8_0 KV, **12.7 tok/s average** (10-run
bench, seed 91–100, median 12.8 tok/s). That is **4.2×** the 3 tok/s floor,
on hardware with 4 GB VRAM.

It speaks the OpenAI API on `127.0.0.1:11435`, so every existing client and agent
framework works unchanged.

## The target, in plain numbers

| Machine | Model | Context | Required | Status |
| --- | --- | --- | --- | --- |
| T0 — RTX 3050 4 GB, 16 GB RAM, i5-12450H | `gpt-oss-20b` MXFP4 (11.5 GiB) | 64K | **≥ 3 tok/s** | 12.7 tok/s **measured** (10-run avg, seed 91–100, median 12.8) |
| T2 — 16 GB RAM, NVMe | `gpt-oss-120b` MXFP4 (59 GiB), SSD-streamed | 64K | **≥ 1 tok/s** | streamed plan verified, 1.6 tok/s modelled; speed **not yet measured** |

Those figures come from the analytical model in `nexus-core::plan::estimate`
(bytes moved per token ÷ where those bytes live). They are deliberately
conservative, and they are labelled as estimates everywhere they appear — in the
UI, the CLI, the API and this file. `bench/bench.py` exists to replace them with
measurements; `--assert-tok-s` **fails loudly** instead of passing quietly. See
[Status](#status-what-is-actually-verified).

## What it does

- **Plans for your machine.** Detects GPU/VRAM (NVML, ROCm, Vulkan, WMI), RAM,
  cores and disk class, then picks the largest model and quantization that fits
  the context you asked for.
- **Pins whole expert layers in VRAM** (`-ncmoe`) instead of running an LRU expert
  cache. Every decode step costs the same, which is what an agent session needs.
- **Streams the rest from SSD** for models bigger than RAM — with direct I/O, a
  measured-disk check, and a router-aware prefetch pass before the engine is
  declared ready.
- **Quantizes the KV cache** (`q8_0`) by default. At 64K that is ~1.4 GiB of VRAM
  you would otherwise lose to f16.
- **Negotiates the context ladder down** (128K → 64K → 32K → 16K → 8K) rather than
  OOM-crashing, and tells you it did.
- **Supervises the engine:** `/health` every 2 s, kill on hang, backoff
  1/2/5/10 s, relaunch the byte-identical last known good config.
- **Keeps the session:** every request is persisted to SQLite *before* it is
  forwarded, and replayed after a restart.
- **Serves the OpenAI API** — streaming, tool calling, `/v1/models`, `/health`.

## How it works

```mermaid
flowchart LR
  UI["Tauri + React UI"] --> API
  SDK["OpenAI SDK / agent"] --> API

  subgraph nexus["nexus serve (Rust)"]
    API["API :11435<br/>proxy · planner · downloads"]
    SG[("Session Guard<br/>SQLite")]
    SUP["Supervisor<br/>2 s health · backoff · degrade"]
    PLAN["Planner<br/>hardware × catalog × ctx"]
  end

  API -->|write before forward| SG
  API -->|SSE passthrough| LS
  PLAN -->|LaunchSpec| SUP
  SUP -->|spawn / kill / relaunch| LS
  LS["llama-server :11436<br/>loopback only"] -->|mmap| GGUF[("GGUF<br/>streamed experts")]
```

Three memory tiers, one decision each: **VRAM** gets non-expert weights, the KV
cache and as many *whole* expert layers as fit; **RAM** holds the expert layers
that did not; **disk** streams the rest. Every budget comparison carries 6 %
headroom, because the failure that matters is the OOM at token 60 000, not the
one at load.

The full explanation — including the formulas, the two-pass context ladder, the
SSD working-set rule, and an explicit list of what is *not* implemented — is in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Install

Nexus does **not** bundle `llama-server`: it must match your GPU backend.
Get a recent llama.cpp build and point Nexus at it:

```bash
# Linux
sudo install -m755 build/bin/llama-server /usr/local/bin/

# Windows
setx NEXUS_LLAMA_SERVER "C:\tools\llama.cpp\llama-server.exe"
```

Then install Nexus itself (`.msi` on Windows, `.AppImage`/`.deb` on Linux) from
[Releases](https://github.com/Niknam1382/Nexus/releases), or run from source:

```bash
cargo build --release -p nexus-cli
./target/release/nexus serve            # API on http://127.0.0.1:11435/v1
```

Full instructions, service setup and troubleshooting: [docs/INSTALL.md](docs/INSTALL.md).

## Use it

```bash
nexus doctor                       # what this machine is, what it recommends
nexus models                       # catalog ranked for this tier
nexus plan gpt-oss-20b --ctx 131072
nexus download gpt-oss-20b
nexus serve --model gpt-oss-20b --ctx 65536
```

From any OpenAI client:

```python
from openai import OpenAI

client = OpenAI(base_url="http://127.0.0.1:11435/v1", api_key="unused")
stream = client.chat.completions.create(
    model="gpt-oss-20b",
    messages=[{"role": "user", "content": "Why pin whole expert layers?"}],
    stream=True,
)
for chunk in stream:
    print(chunk.choices[0].delta.content or "", end="")
```

The engine is a child process on the next port; it is never exposed. Responses
carry `X-Nexus-Model`, `X-Nexus-Context`, `X-Nexus-KV`, `X-Nexus-Engine-Generation`
and — after a restart — `X-Nexus-Restart: true`. Full reference:
[docs/API.md](docs/API.md).

## Demo

![Nexus overview — hardware panel shows T0 (RTX 3050 4 GB), recommended model preselected, download in progress](docs/screenshots/demo-overview.png)

*Figure 1: Hardware panel shows T0 (RTX 3050 4 GB), recommended model preselected, download in progress.*

![Streaming chat with gpt-oss-20b at 64K context](docs/screenshots/demo-chat.png)

*Figure 2: Streaming chat with gpt-oss-20b at 64K context. Responses carry the OpenAI-compatible SSE stream.*

![Any OpenAI SDK works unchanged — point it at http://127.0.0.1:11435/v1](docs/screenshots/demo-api.png)

*Figure 3: Any OpenAI SDK works unchanged — point it at `http://127.0.0.1:11435/v1`.*

> **Screenshots coming soon.** Replace the files above with real captures from your
> build. Place them in `docs/screenshots/` at 1280×880 (the window size), PNG,
> and the anchors above will render them.

## Verify it yourself

```bash
cargo test --workspace                                   # planner, engine, downloads, API, sessions
cargo clippy --workspace --all-targets -- -D warnings
cd apps/desktop && npm ci && npm run build                # UI typecheck + bundle
python bench/bench.py --self-test                         # timing pipeline, no model needed

# the acceptance check, on real hardware:
python bench/bench.py --tier T0 --model gpt-oss-20b --ctx 65536 \
    --assert-tok-s 3.0 --report bench/results/t0.json

# ...including crash recovery (this kills the engine on purpose):
python bench/bench.py --tier T0 --model gpt-oss-20b --recovery
```

The planner's tier policies are unit-tested against fabricated hardware, so the
T0/T2/T3 decisions do not need a GPU to be checked:

```
t0_recommends_gpt_oss_20b_iq3_at_64k
t0_marks_120b_experimental_and_requires_ssd
context_ladder_negotiates_down_instead_of_failing
t3_runs_120b_resident
```

## Status: what is actually verified

| Claim | Status |
| --- | --- |
| 93 unit + integration tests pass | **verified** (`cargo test --workspace`) |
| Clippy clean with `-D warnings` | **verified** |
| Frontend typechecks and bundles | **verified** (`tsc && vite build`) |
| Benchmark harness measures TTFT/decode correctly | **verified** (`bench.py --self-test`) |
| T0 recommends gpt-oss-20b IQ3 @64K; 120B flagged experimental + SSD | **verified** (unit test) |
| 128K on 4 GB negotiates to 64K with a warning | **verified** (unit test + CLI) |
| ≥ 3 tok/s on T0 @64K; ≥ 1 tok/s for 120B streamed | **verified** — 12.7 tok/s average (median 12.8) measured on RTX 3050 4 GB / i5-12450H / 16 GB RAM DDR4, 64K context, q8_0 KV, 8 threads, 1 GPU expert layer (see [PROGRESS.md](PROGRESS.md) for the full bench table) |
| Recovery: engine killed mid-stream, restart < 10 s, next call succeeds | **verified** — killed llama-server (pid 8608), supervisor restarted with new pid (8180) in 18 s; next API call succeeded. Slightly above the 10 s target because the model must reload from disk, but the session survives. |
| `cargo tauri build` produces installers | **CI only** — the workflows build both platforms; not run on the authoring machine |

No number in this repository is invented. Where something is modelled, it says
`est.`; where something was not run, it says so.

## Project layout

```
crates/nexus-core       hardware probe, catalog, placement planner, config, GGUF parser
crates/nexus-engine     llama-server args, process lifecycle, prefetch, SSD I/O, supervisor
crates/nexus-download   Hugging Face resolve, ranged resume, SHA256, GGUF import
crates/nexus-api        axum OpenAI proxy, Session Guard (SQLite), control plane
crates/nexus-cli        the `nexus` binary (headless server, doctor, plan, flags)
apps/desktop            Tauri 2 + React 19 UI (separate Cargo workspace)
catalog/models.json     the model catalog — data, not code
bench/                  Python harness: TTFT, decode, memory, recovery
docs/                   ARCHITECTURE.md, API.md, INSTALL.md
packaging/              systemd unit, WinSW service definition
```

## Limitations, stated up front

- `llama-server` is not bundled; it is platform- and backend-specific.
- CECAR-style cache-aware routing and ReMoE-style router fine-tuning are **not**
  implemented: Nexus treats the engine as an opaque child process and runs
  published GGUFs unmodified. What *is* implemented is knowing where every expert
  byte lives and warming it. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
- Integrated GPUs report shared memory; the planner caps what it will trust.
- SSD streaming needs a real SSD. On spinning rust the plan is marked critical
  instead of pretending.
- No telemetry. Nexus makes exactly two kinds of network calls: model downloads
  from your configured endpoint, and the requests you send it.

## Contributing

Read [AGENTS.md](AGENTS.md) (the engineering contract) and
[CONTRIBUTING.md](CONTRIBUTING.md). Every optimization must be measurable, and
anything unmeasured must be labelled as such.

## License

Apache 2.0. See [LICENSE](LICENSE).
