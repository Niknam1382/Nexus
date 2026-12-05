# 15 — Performance Profile

**Nexus Engineering Initiative — Performance Profile**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Target performance

From AGENTS.md:

| Target | Floor |
|--------|-------|
| 20B-class MoE on T0 (≤4 GB VRAM), 64K ctx | ≥ 3 tok/s |
| 120B-class MoE on T2/16 GB RAM with SSD streaming | ≥ 1 tok/s |

## Current performance (measured)

### T0 reference laptop

- **Hardware**: RTX 3050 (4 GB VRAM) + 16 GB RAM
- **Model**: gpt-oss-20b MXFP4
- **Context**: 64K
- **Flags**: `--ctx-size 65536 -ngl 24 -ncmoe 23 --threads 8 --batch-size 512 --ubatch-size 128 --jinja --load-mode mmap -ctk q8_0 -ctv q8_0`

**Status**: ⚠️ No measured benchmarks yet. The benchmark harness self-test passes but full benchmarks are not implemented.

**README claims**: 12.7 tok/s average, seed 91-100, median 12.8 (from README)

**Assessment**: ⚠️ The README claims benchmarked numbers (12.7 tok/s average). These should be verified by running the benchmark harness. Until verified, these numbers should be treated as "reported but not independently verified."

## Performance factors

### Model quantization

- **MXFP4**: gpt-oss-20b only ships this format. Aggressive quantization for size/speed.
- **IQ3**: Available for some models. Good balance of quality and size.
- **Q4_K_M**: Higher quality, larger size. Available for some models.

**Assessment**: The default KV cache quantization (`-ctk q8_0 -ctv q8_0`) is a good choice for long context. It reduces memory usage significantly vs f16.

### Expert pinning

- `-ncmoe 23`: 23 experts pinned for T0 (4 GB VRAM, 64K context)
- Static pinning (not dynamic LRU)

**Assessment**: Static pinning is the right approach. It avoids the overhead of dynamic expert selection.

### Context ladder

128K → 64K → 32K → 16K → 8K

**Assessment**: The context ladder prevents OOM by falling back to smaller contexts when memory is insufficient.

### KV cache quantization

Default: `-ctk q8_0 -ctv q8_0`

**Assessment**: q8_0 is a good default. It provides a significant memory reduction vs f16 while maintaining acceptable quality for long context.

## Performance risks

### Memory pressure

On T0 (4 GB VRAM, 16 GB RAM), memory is the primary constraint. The model (12.1 GB gguf) must fit in system RAM, and the KV cache must fit in VRAM + RAM.

**Mitigations**:
- Context ladder (reduce context if OOM risk)
- KV cache quantization
- Static expert pinning (reduce overhead)

### Throughput variation

Throughput depends on:
- Hardware (GPU, RAM, CPU)
- Model size and quantization
- Context size
- Batch size

**Assessment**: The README claims 12.7 tok/s average. This is a strong number. It should be verified by benchmarks.

## Performance measurement plan

Once the benchmark harness is complete, the following measurements should be taken:

1. **T0 baseline**: gpt-oss-20b MXFP4 at 64K context
   - TTFT
   - Decode throughput
   - Memory usage (RSS, VRAM)
   - Recovery time (engine kill)

2. **T0 maximum**: gpt-oss-20b MXFP4 at maximum context (128K if possible)
   - Same metrics as above

3. **T2 baseline**: gpt-oss-120b at 64K context (if hardware available)
   - Same metrics as above

4. **Comparison**: Different quantizations (MXFP4 vs IQ3 vs Q4_K_M)
   - Quality vs speed tradeoff

## Assessment

**Performance status: CLAIMED BUT NOT INDEPENDENTLY VERIFIED**

The README claims 12.7 tok/s average on T0. This is a strong number that should be verified. The benchmark harness is partially implemented (self-test passes). Full benchmarks are pending.

Until benchmarks are run:
- The 12.7 tok/s claim should be treated as "reported by the development team, not independently verified"
- The README should not be updated with new numbers until benchmarks are measured
