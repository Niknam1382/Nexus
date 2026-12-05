# 11 — Test Strategy

**Nexus Engineering Initiative — Test Strategy**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Current test coverage

### Test inventory

| Crate | Tests | Types | Coverage |
|-------|-------|-------|----------|
| nexus-core | 42 | Unit + integration | Hardware detection, catalog, planner |
| nexus-api | 20 | Unit + integration | Routes, proxy, session |
| nexus-engine | 23 | Unit | Supervisor, config, args |
| nexus-download | 13 | Unit | Download, resolve, hash |
| nexus-cli | 0 | — | Manual testing only |
| **Total** | **98** | | |

### Test types

**Unit tests**: Test individual functions and modules in isolation. Fast, deterministic.

**Integration tests**: Test interactions between modules. Use real or mocked dependencies.

**CLI smoke tests**: Manual or scripted tests of the CLI binary. Currently run in CI as a separate job.

### Test gaps

| Gap | Priority | Notes |
|-----|----------|-------|
| CLI unit tests | High | CLI has 0 tests. Needs unit tests for arg parsing, commands |
| API route tests | Medium | Some routes lack tests (e.g., /v1/session endpoints) |
| Engine supervisor tests | Medium | Supervisor restart logic needs more coverage |
| Download resume tests | Medium | Resume logic needs edge case coverage |
| End-to-end tests | High | Full workflow tests (download → load → generate) |
| Performance benchmarks | High | See 09_BENCHMARKS.md |

### Test infrastructure

- **cargo test**: Standard Rust test runner. All crate tests use this.
- ** cargo clippy -- -D warnings**: Lint check in CI. Catches common mistakes.
- **cargo fmt --check**: Format check in CI.
- **GitHub Actions CI**: Runs all tests on Ubuntu and Windows.

### CI test workflow

```yaml
# From .github/workflows/ci.yml
- Name: Format
  Run: cargo fmt --all -- --check
- Name: Clippy
  Run: cargo clippy --workspace --all-targets -- -D warnings
- Name: Test
  Run: cargo test --workspace
```

### Test philosophy

From AGENTS.md:
> Every optimization is measured. If it cannot be benchmarked on a tier, it must be documented as unmeasured in docs/ARCHITECTURE.md. No invented numbers in the README.

Tests should validate:
1. Correctness: The code does what it's supposed to do
2. Performance: Benchmarks validate performance targets
3. Reliability: The system survives failures (engine restart, OOM prevention)

## Recommendations

1. **Add CLI unit tests** — The CLI has 0 tests. Add tests for arg parsing, command dispatch, and error handling.

2. **Add API route tests** — Fill gaps in API route coverage, especially session endpoints.

3. **Add end-to-end tests** — Test the full workflow: download model → load → generate → restart → resume.

4. **Add performance benchmarks** — Implement the benchmark harness (see 09_BENCHMARKS.md).

5. **Add accessibility tests** — Validate keyboard navigation, ARIA labels, color contrast.

## Assessment

**Test status: ADEQUATE FOR CORE, GAPS IN CLI AND E2E**

98 tests across 4 crates provides good coverage for the core logic. However:
- CLI has 0 tests (manual testing only)
- No end-to-end tests
- No performance benchmarks (harness exists but not fully implemented)
- No accessibility tests

These gaps should be addressed before v0.1.0.
