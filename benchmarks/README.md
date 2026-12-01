# Empirical Benchmarks (`benchmarks/`)

Reproducible benchmark suite measuring `IA` (`.ia`) across three axes:

1. **BPE Token Efficiency & LLM Context Compression** (`bench_tokens.py`)
2. **Execution Speed: Cranelift Native & WebAssembly vs. Rust / Node.js / Python** (`bench_speed.py`)
3. **AI Generation Accuracy & Self-Healing Diagnostics/Fuzzing** (`bench_ai_accuracy.py`)

Run all three benchmarks locally with a single command:

```bash
python benchmarks/run_all.py
```

---

## 1. Token Efficiency & `ia surface` Compression

Identical programs implemented in `IA`, `Rust`, `TypeScript`, and `Python` (see [`benchmarks/programs/tokens/`](programs/tokens/)):
- Uses `tiktoken` (`o200k_base`) automatically when installed, or falls back to a deterministic GPT-style subword regex tokenizer (`regex-bpe-approx`, used in the measured run below).

| Program | IA (`.ia`) | Rust (`.rs`) | TypeScript (`.ts`) | Python (`.py`) | IA vs Rust | IA vs TS | IA vs Python |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `transfer` | **192** | 226 | 318 | 257 | -15.0% | -39.6% | -25.3% |
| `shapes_and_fib` | **174** | 198 | 233 | 209 | -12.1% | -25.3% | -16.7% |
| `counter_mvu` | **247** | 289 | 300 | 290 | -14.5% | -17.7% | -14.8% |
| **Total** | **613** | 713 | 851 | 756 | **-14.0%** | **-28.0%** | **-18.9%** |

### Multi-File LLM Context Reduction (`ia surface`)

Stripping function bodies while retaining public types, signatures, explicit effect sets, `@hot_reload` annotations, and `requires`/`ensures` contracts:

| File | Full Tokens | Surface Tokens | Token Reduction | Char Reduction |
| :--- | ---: | ---: | ---: | ---: |
| [`examples/collections_and_memory.ia`](../examples/collections_and_memory.ia) | 1056 | **116** | **-89.0%** | -89.1% |
| [`examples/counter_mvu.ia`](../examples/counter_mvu.ia) | 818 | **122** | **-85.1%** | -86.3% |
| [`examples/shapes_and_fib.ia`](../examples/shapes_and_fib.ia) | 389 | **110** | **-71.7%** | -70.4% |
| [`examples/transfer.ia`](../examples/transfer.ia) | 463 | **136** | **-70.6%** | -73.5% |

---

## 2. Execution Speed (Wall-Clock Median ms)

Measured on Windows 11 x86_64 (MSVC + Cranelift 0.138 + Wasmtime 51 + Rust 1.100.1 `-O` + Node.js V8 + Python 3.14), 1 warmup + 5 measured runs (3 for slow Python cases). Every runtime's printed checksum is strictly asserted identical:

| Workload | Checksum | IA Native (Cranelift) | IA WASM (Wasmtime*) | IA WASM (V8/Node) | Rust (`-O`) | Node.js (JS) | Python 3 | IA Native vs Python |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `fib35` (recursive Fibonacci) | `9227465` | **54.06 ms** | 73.47 ms | 117.99 ms | 49.94 ms | 125.86 ms | 779.70 ms | **14.4x faster** |
| `loop_sum` (20M integer iterations) | `370485429` | **106.27 ms** | 115.32 ms | 189.66 ms | 104.74 ms | 337.11 ms | 975.74 ms | **9.2x faster** |
| `arena_buf` (50K Arena frames × 16 i64 R/W + reset) | `39199020` | **30.83 ms** | 57.88 ms | 87.22 ms | 39.78 ms | 87.59 ms | 162.19 ms | **5.3x faster** |

*\*Note: `IA WASM (Wasmtime)` measures end-to-end `ia run --target wasm <file.ia>`, which includes parsing, type/effect/contract checking, WASM codegen, validation, and Wasmtime execution in a single invocation.*

---

## 3. AI Generation Accuracy & Self-Healing Protocol

`bench_ai_accuracy.py` supports two modes:

1. **Deterministic Offline Self-Healing Suite** (`python benchmarks/bench_ai_accuracy.py --mode self-heal`, zero API keys, tested in CI):
   - Evaluates 10 realistic LLM tasks (forgotten `[io]`/`[unsafe]`, `function`→`fn`, `null`→`none`, immutable reassignment, non-exhaustive `match`, impure contract `E0303`, off-by-one `clamp` postcondition caught by `ia fuzz --json`, non-serializable `Arena` in `@hot_reload struct` `E0402`, and clean 1-shot `Result` + `?`).
   - **Measured Results**:
     - Static & fuzzer defect detection rate: **100.0% (9/9)**
     - Zero-LLM automatic `suggested_patches` repair rate: **100.0% (5/5)**
     - Post-repair dual-backend (`WASM == Cranelift Native`) + 64-case fuzz pass rate: **100.0% (10/10)**
2. **Live LLM Evaluation Harness** (reproducible with OpenAI or Anthropic models):
   ```bash
   # OpenAI
   OPENAI_API_KEY=... python benchmarks/bench_ai_accuracy.py --mode llm --provider openai --model gpt-4o-mini --max-turns 3

   # Anthropic
   ANTHROPIC_API_KEY=... python benchmarks/bench_ai_accuracy.py --mode llm --provider anthropic --model claude-sonnet-4-20250514 --max-turns 3
   ```

Raw machine-readable JSON reports are written to `results_tokens.json`, `results_speed.json`, and `results_ai.json`.
