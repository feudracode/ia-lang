<p align="center">
  <img src="assets/banner.jpg" alt="IA (.ia) — AI-First Programming Language" width="100%" />
</p>

<p align="center">
  <a href="https://github.com/feudracode/ia-lang/actions/workflows/ci.yml"><img src="https://github.com/feudracode/ia-lang/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <img src="https://img.shields.io/badge/host-Rust%202024-orange?logo=rust" alt="Rust 2024" />
  <img src="https://img.shields.io/badge/backends-WASM%20%2B%20Cranelift%20Native-6e56cf?logo=webassembly" alt="Dual Backend: WASM + Cranelift Native" />
  <img src="https://img.shields.io/badge/memory-Rc%20%7C%20Arena%20%7C%20%5Bunsafe%5D-0ea5e9" alt="Hybrid Memory" />
  <img src="https://img.shields.io/badge/license-MIT-22c55e" alt="MIT License" />
</p>

<p align="center">
  <strong>One compact, strictly verified language designed for AI-assisted &amp; systems software engineering.</strong><br/>
  Compiles a single <code>TypedIR</code> to <strong>validated WebAssembly</strong> and <strong>native x86_64/ARM64 machine code (Cranelift)</strong> — verified bit-for-bit by automated parity tests and property-based contract fuzzing.
</p>

<p align="center">
  <a href="#why-ia-ia">Why IA</a> &bull;
  <a href="#language-tour">Language Tour</a> &bull;
  <a href="#ai-first-tooling-in-action">AI-First Tooling</a> &bull;
  <a href="#compiler-architecture">Architecture</a> &bull;
  <a href="#quick-start">Quick Start</a> &bull;
  <a href="#roadmap">Roadmap</a> &bull;
  <a href="SKILL.md">AI Agent Reference (SKILL.md)</a>
</p>

---

## Why `IA` (`.ia`)?

Modern AI coding agents rarely fail on basic syntax. They fail on **hidden side effects**, **implicit `null` crashes**, **forgotten `match` cases**, **ambiguous compiler errors**, **edge-case logic bugs**, and **bloated multi-file context windows**.

`IA` addresses those failure modes directly inside the language semantics and compiler toolchain:

| Problem for AI & Engineers | How `IA` Solves It |
| :--- | :--- |
| **Hidden side effects** | Functions are `[pure]` by default. `[io]`, `[fs]`, `[net]`, and `[unsafe]` must be declared and are statically checked (`E0302`). |
| **Null-pointer crashes** | Zero `null` / `undefined`. Uses `Option<T>` (`some`/`none`), `Result<T, E>` (`ok`/`err`), and `?` propagation. |
| **Forgotten edge cases** | Exhaustive `match` enforced statically (`E0401`) + pure `requires`/`ensures` contracts checked on **every** return path and **auto-fuzzed** by `ia fuzz`. |
| **Painful error-fix loops** | `ia check --json` emits machine-readable diagnostics with Levenshtein `in_scope_alternatives`, exact `suggested_patches`, and `SKILL.md` references. |
| **Context window bloat** | `ia surface` strips function bodies and outputs only public types, signatures, effects, and contracts (**-73.5%** smaller on `transfer.ia`). |
| **Token waste vs. readability** | Familiar Rust/TypeScript syntax with `{ ... }` blocks (safe for AI diffs), 1-token BPE keywords, local type inference, and zero mandatory `;`. |
| **High-level vs. low-level split** | Safe `List<T>` / `Map<K, V>` / deterministic `Rc<T>` / zero-GC `Arena` / bounds-checked `Buffer` — plus raw pointers & `mem_copy` isolated inside `[unsafe]`. |
| **Platform lock-in** | Single `TypedIR` compiles to both **WebAssembly** (`wasm-encoder` + `wasmparser` + `wasmtime`) and **native binaries** (`cranelift-jit` / `cranelift-object`). |

---

## Language Tour

### 1. High-Level Safety: Effects, Contracts, `Result`, `?`, and Inline Tests

From [`examples/transfer.ia`](examples/transfer.ia):

```rust
pub struct Transfer {
    from: u64,
    to: u64,
    amount: u64,
}

pub fn apply_transfer(balance: u64, tx: Transfer) -> Result<u64, str> [pure]
    requires(tx.amount > 0)
    ensures(res => match res {
        ok(next) => next == balance - tx.amount,
        err(_) => tx.amount > balance,
    })
{
    if tx.amount > balance {
        return err("insufficient_funds")
    }
    ok(balance - tx.amount)
}

pub fn batch_two(balance: u64, a: Transfer, b: Transfer) -> Result<u64, str> [pure]
    requires(a.amount > 0 && b.amount > 0)
{
    let after_a = apply_transfer(balance, a)?
    let after_b = apply_transfer(after_a, b)?
    ok(after_b)
}

test "apply_transfer rejects overdraft" {
    let tx = Transfer { from: 1, to: 2, amount: 500 }
    assert apply_transfer(100, tx) == err("insufficient_funds")
}
```

### 2. Hybrid Memory & Low-Level `[unsafe]` Control

From [`examples/collections_and_memory.ia`](examples/collections_and_memory.ia) — safe collections, deterministic `Rc<T>`, zero-GC `Arena`, and raw memory isolated strictly behind `[unsafe]`:

```rust
pub fn raw_copy_bytes(dst: Buffer, src: Buffer, n: u64) [unsafe] {
    mem_copy(buf_ptr(dst), buf_ptr(src), n)
}

pub fn xor_checksum_unsafe(b: Buffer) -> u64 [unsafe] {
    let base = buf_ptr(b)
    let len = buf_len(b)
    let mut acc: u64 = 0
    for i in 0..len {
        acc = acc ^ ptr_read_u8(ptr_offset(base, i))
    }
    acc
}

pub fn main() [io, unsafe] {
    let nums = [10, 20, 30]
    list_push(nums, 40)

    let scores: Map<str, i64> = map_new()
    map_set(scores, "alice", 95)

    let cell = rc_new(42)
    let alias = rc_clone(cell)
    let _ = rc_drop(alias)

    let arena = arena_new(256)
    let a = arena_alloc(arena, 16)
    let b = arena_alloc(arena, 16)
    buf_set_u8(a, 0, 0xAA)
    buf_set_u8(a, 1, 0x55)
    raw_copy_bytes(b, a, 2)
    println(xor_checksum_unsafe(b)) // 255
    arena_reset(arena)              // O(1) bulk reset, zero GC pause
}
```

Trying to call `buf_ptr(b)` from a `[pure]` function is rejected at compile time with diagnostic `E0302` and an automatic signature patch.

---

## AI-First Tooling in Action

### Self-Healing JSON Diagnostics (`ia check --json`)

When an agent sneaks an I/O call into a `[pure]` function:

```json
{
  "ok": false,
  "diagnostics": [
    {
      "code": "E0302",
      "severity": "error",
      "category": "effect_violation",
      "span": { "line": 2, "col": 5, "end_line": 2, "end_col": 15 },
      "message": "function `calc` with effects [pure] cannot call `println` which requires [io] (missing: io)",
      "expected": "[pure]",
      "found": "[io]",
      "suggested_patches": [
        {
          "description": "Add effect(s) [io] to `calc`",
          "line": 1,
          "replace": "fn calc(x: i64) -> i64 [pure] {",
          "with": "fn calc(x: i64) -> i64 [io] {"
        }
      ],
      "spec_ref": "SKILL.md#effects"
    }
  ]
}
```

### Automatic Property-Based Contract Fuzzing (`ia fuzz --json`)

`ia fuzz` discovers every `[pure]` function with `requires`/`ensures`, synthesizes typed inputs (`i64`, `u64`, `f64`, `bool`, `str`, `struct`, `enum`, `Option`, `Result`, `List`), runs them across **both WASM and Cranelift Native**, filters precondition rejections, and reports exact reproducible counterexamples when a bug violates a postcondition:

```json
{
  "ok": false,
  "seed": 42,
  "functions_fuzzed": 1,
  "total_passed": 30,
  "total_rejected": 27,
  "total_failed": 1,
  "functions": [
    {
      "fn_name": "buggy_clamp",
      "ok": false,
      "generated": 64,
      "passed": 30,
      "precondition_rejected": 27,
      "counterexample": {
        "args": "x = 7, lo = -16, hi = -5",
        "error": "postcondition `ensures` failed",
        "seed": 42,
        "case_index": 25
      }
    }
  ]
}
```

### LLM Context Compression (`ia surface`)

```bash
$ cargo run -q -p ia-cli -- surface examples/transfer.ia
// surface: 435 chars (73.5% smaller than 1640 chars)
mod transfer:
  pub struct Transfer { from: u64, to: u64, amount: u64 }
  pub fn apply_transfer(balance: u64, tx: Transfer) -> Result<u64, str> [pure]
    requires(tx.amount > 0)
    ensures(res => match res { ok(next) => next == balance - tx.amount, err(_) => tx.amount > balance, })
  pub fn batch_two(balance: u64, a: Transfer, b: Transfer) -> Result<u64, str> [pure]
    requires(a.amount > 0 && b.amount > 0)
  pub fn main() [io]
```

### Dual-Backend Parity (`WASM == Cranelift Native`)

```bash
$ cargo run -q -p ia-cli -- build --target wasm examples/transfer.ia -o transfer.wasm
built WASM module: transfer.wasm (2096 bytes)

$ cargo run -q -p ia-cli -- build --target native examples/transfer.ia -o transfer && ./transfer
built native executable: transfer
Remaining balance: 25

$ cargo run -q -p ia-cli -- test --target both --fuzz 64 examples/collections_and_memory.ia
  PASS  List<T> literals, push, pop, index, and equality
  PASS  Map<K, V> insert, overwrite, lookup, and remove
  PASS  Rc<T> deterministic refcounting
  PASS  Arena bump allocation, reset, and [unsafe] raw copy

  FUZZ  sum_list — 64 passed, 0 precondition-rejected (seed=1873709508107042817)
  FUZZ  clamp_score — 38 passed, 26 precondition-rejected (seed=1873709508107042817)

4 passed, 0 failed
```

---

## Compiler Architecture

```mermaid
flowchart LR
    SRC["Source (.ia)"] --> LEX["ia-lexer"]
    LEX --> PARSE["ia-parser<br/>(+ AI mistake patches)"]
    PARSE --> AST["ia-ast<br/>(+ ia fmt)"]
    AST --> SURF["ia-surface<br/>(LLM context outline)"]
    AST --> TCK["ia-typeck<br/>(types, effects, match, contracts)"]
    TCK --> IR["ia-ir<br/>(Structured TypedIR)"]
    IR --> WASM["ia-codegen-wasm<br/>(wasm-encoder + wasmparser)"]
    IR --> CL["ia-codegen-cranelift<br/>(JIT + AOT ELF/Mach-O)"]
    WASM --> RT["ia-runtime<br/>(Wasmtime + Cranelift parity + Fuzzer)"]
    CL --> RT
    RT --> CLI["ia-cli (ia)"]
```

### Workspace Crates (11 Pure-Rust Crates, Edition 2024)

| Crate | Responsibility |
| :--- | :--- |
| [`ia-diagnostics`](crates/ia-diagnostics) | Structured `--json` & human diagnostics, error codes (`E0001–E0499`), Levenshtein suggestions, auto-patches |
| [`ia-ast`](crates/ia-ast) | AST nodes, effect-set algebra, and precedence-preserving canonical formatter (`ia fmt`) |
| [`ia-lexer`](crates/ia-lexer) | Zero-copy newline-aware tokenizer with nested block comments and numeric/string literals |
| [`ia-parser`](crates/ia-parser) | Recursive-descent + Pratt parser with error recovery and AI syntax-fix patches (`function`→`fn`, `null`→`none`) |
| [`ia-typeck`](crates/ia-typeck) | Bidirectional type checker, static effect verifier, exhaustive `match` checker, pure contract validator |
| [`ia-surface`](crates/ia-surface) | Compact public API & contract outline extractor for LLM context efficiency |
| [`ia-ir`](crates/ia-ir) | Backend-agnostic Structured `TypedIR` (uniform 64-bit value slots, `?`, `match`, collections, RC/Arena, contracts) |
| [`ia-codegen-wasm`](crates/ia-codegen-wasm) | Pure-Rust WebAssembly codegen (`wasm-encoder`) self-validated by `wasmparser::Validator` |
| [`ia-codegen-cranelift`](crates/ia-codegen-cranelift) | Native x86_64/ARM64 codegen via Cranelift (UB-free JIT + AOT `.o` object emission) |
| [`ia-runtime`](crates/ia-runtime) | Unified `wasmtime` + `cranelift-jit` runner, dual-backend parity verifier, and property-based contract fuzzer |
| [`ia-cli`](crates/ia-cli) | `ia` CLI (`check`, `run`, `build`, `test`, `fuzz`, `fmt`, `surface`, `ir`) |

---

## Quick Start

Requires **Rust 1.85+** (Edition 2024) and a system C linker (`cc`) for native AOT builds.

```bash
# Clone & run the full workspace test suite (32 tests including WASM == Cranelift parity & SKILL.md verification)
git clone https://github.com/feudracode/ia-lang.git
cd ia-lang
cargo test --workspace

# Type, effect, and contract check (human-readable or --json for AI agents)
cargo run -p ia-cli -- check examples/transfer.ia
cargo run -p ia-cli -- check --json examples/transfer.ia

# Execute on WebAssembly (Wasmtime) or Native CPU (Cranelift JIT)
cargo run -p ia-cli -- run --target wasm examples/collections_and_memory.ia
cargo run -p ia-cli -- run --target native examples/collections_and_memory.ia

# Run inline tests + automatic contract fuzzing across BOTH backends
cargo run -p ia-cli -- test --target both --fuzz 64 examples/transfer.ia
cargo run -p ia-cli -- test --target both --fuzz 64 examples/shapes_and_fib.ia
cargo run -p ia-cli -- test --target both --fuzz 64 examples/collections_and_memory.ia

# Fuzz contracts directly with a reproducible seed
cargo run -p ia-cli -- fuzz examples/transfer.ia --cases 100 --target both --seed 42

# Emit a standalone .wasm binary or native ELF/Mach-O executable
cargo run -p ia-cli -- build --target wasm examples/transfer.ia -o transfer.wasm
cargo run -p ia-cli -- build --target native examples/collections_and_memory.ia -o demo && ./demo

# Extract compact LLM surface outline or inspect lowered TypedIR
cargo run -p ia-cli -- surface examples/transfer.ia
cargo run -p ia-cli -- ir examples/transfer.ia
```

---

## Roadmap

- [x] **Milestone 1 — Core Compiler & Dual Backend**: Lexer, Pratt parser, static types/effects/contracts/exhaustiveness, Structured `TypedIR`, validated WebAssembly + Cranelift Native (JIT & AOT), `ia` CLI, `ia surface`, `ia fmt`, and dual-backend parity suite.
- [x] **Milestone 2 — Hybrid Memory, Collections & Contract Fuzzing**: Generic `List<T>`, deterministic `Map<K, V>`, deterministic `Rc<T>`, zero-GC `Arena`, bounds-checked `Buffer`, isolated `[unsafe]` raw pointers/`mem_copy`, and built-in property-based contract fuzzer (`ia fuzz` / `ia test --fuzz`).
- [ ] **Milestone 3 — Web Elm/MVU, <20ms WASM Hot Reload & Browser Playground**: Pure Elm/MVU UI (`@hot_reload`), built-in HTTP dev server (`ia dev`), and zero-backend GitHub Pages Playground (`ia-playground-wasm`).
- [ ] **Milestone 4 — Native AI Ecosystem**: Built-in MCP server (`ia mcp`), LSP (`ia lsp`), and VS Code syntax extension.
- [ ] **Milestone 5 — Empirical Benchmarks**: Reproducible BPE token efficiency, WASM/Cranelift runtime speed, and LLM coding accuracy benchmarks.

---

## Documentation & Contributing

- [`SKILL.md`](SKILL.md) — Complete 1-page AI agent language reference (every code block is compiled and parity-tested in CI)
- [`SPEC.md`](SPEC.md) — Formal v0.1 language specification, runtime ABI layouts, and diagnostic code ranges
- [`DESIGN.md`](DESIGN.md) — Compiler engineering decisions and architectural trade-offs
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — Development setup, testing workflow, and how to extend the compiler
- [`LICENSE`](LICENSE) — MIT License
