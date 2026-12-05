# Contributing to Nexus

Thanks for helping make big models run on small machines. This document is short
on purpose; `AGENTS.md` has the engineering rules and `PROGRESS.md` has the
current state.

## Getting started

```bash
git clone https://github.com/Niknam1382/Nexus
cd nexus
cargo test --workspace        # backend, ~1 min cold
cargo run -p nexus-cli -- doctor   # prints the detected hardware tier
```

Desktop UI:

```bash
cd apps/desktop
npm install
npm run tauri dev             # needs WebView2 on Windows, webkit2gtk on Linux
```

You also need a `llama-server` binary to actually load models:

```bash
# Linux/macOS
curl -L https://github.com/ggml-org/llama.cpp/releases/latest/download/llama-server-linux-x64.tar.gz | tar xz
# Windows: grab llama-server-win-x64.zip from the same releases page
export NEXUS_LLAMA_SERVER=/path/to/llama-server   # optional if it is on PATH
```

## Before you open a PR

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd apps/desktop && npm run build   # if you touched the UI
```

CI runs exactly this. A PR that changes the planner, the flag builder or the
supervisor should include a test that fails without the change.

## What we want

- **Evidence over intuition.** This project's whole point is a throughput and
  stability guarantee. If you change `-ncmoe` heuristics, paste before/after
  numbers from `bench/bench.py`, on real hardware, with the model and quant named.
- **Small, reviewable commits** with a message that explains *why*.
- **One concern per PR.** Reformatting unrelated files makes review impossible.

## What we will not merge

- A change that makes the default KV cache f16 (or that silently disables KV
  quantization for "quality" without a benchmark).
- A dynamic LRU/eviction expert cache. Expert placement must be static for the
  process lifetime — see `docs/ARCHITECTURE.md` for the reasoning.
- Telemetry, analytics or any network call that is not a model download or a
  user's own proxied request.
- A dependency added for something the standard library or an existing crate does
  in under ~100 lines.

## Benchmark reports

Attach a JSON produced by

```bash
python bench/bench.py --tier t0 --model gpt-oss-20b --ctx 65536 --report bench/results/pr.json
```

Include CPU model, RAM speed, GPU, driver, llama.cpp build hash, and the exact
flags Nexus generated (`nexus engine flags --json`).

## License

By contributing you agree your work is licensed under Apache 2.0.
