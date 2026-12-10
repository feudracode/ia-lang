<p align="center">
  <img src="assets/banner.jpg" alt="IA (.ia) — AI-First Programming Language" width="100%" />
</p>

<p align="center">
  <a href="https://github.com/feudracode/ia-lang/actions/workflows/ci.yml"><img src="https://github.com/feudracode/ia-lang/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://feudracode.github.io/ia-lang/"><img src="https://img.shields.io/badge/playground-live%20WASM-7c5cff?logo=webassembly" alt="Live Browser Playground" /></a>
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
  <a href="#web-elmmvu--20ms-wasm-hot-reload">Web MVU &amp; Hot Reload</a> &bull;
  <a href="#ai-first-tooling-in-action">AI Tooling (MCP + LSP)</a> &bull;
  <a href="#empirical-benchmarks">Benchmarks</a> &bull;
  <a href="#compiler-architecture">Architecture</a> &bull;
  <a href="#quick-start">Quick Start</a> &bull;
  <a href="SKILL.md">SKILL.md</a>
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
| **Token waste vs. readability** | Familiar Rust/TypeScript syntax with `{ ... }` blocks (safe for AI diffs), 1-token BPE keywords, tuples + destructuring, `if let`, local type inference, and zero mandatory `;`. |
| **High-level vs. low-level split** | Safe `List<T>` / `Map<K, V>` / deterministic `Rc<T>` / `Drop` RAII / zero-GC `Arena` / free-list zero-leak `Buffer` — plus raw pointers, `mem_copy`, and `extern "C"` FFI isolated inside `[unsafe]`. |
| **Vibe-coding battery** | `@derive(Show, Json)`, built-in JSON/SHA-256/f64 stdlib, `Channel<T>` + `spawn`/`join`, HTTP/1.1 TCP server, host `storage_*`, plus `ia fix`, `ia watch`, `ia add`, `ia new --template`, and `ia mcp init`. |
| **Expressive abstraction** | Monomorphized generics + trait bounds, `trait` / `impl` blocks & default methods, capturing closures (`list_map`/`filter`/`fold`/`find`/`any`/`all`), `f"..."` strings, match guards & struct/tuple patterns, and multi-file `ia.toml` + `ia.lock` projects. |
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

## Web Elm/MVU & `<20ms` WASM Hot Reload

From [`examples/counter_mvu.ia`](examples/counter_mvu.ia) — declare `@hot_reload` on `struct State`, write strictly `[pure]` `init`, `update`, and `view` functions with XSS-safe HTML builtins (`div`, `el`, `text`, `btn`, `on_click`, `attr`), and launch live Hot Reload:

```rust
@hot_reload
pub struct State {
    count: i64,
    step: i64,
    title: str,
}

pub enum Event { Inc, Dec, Reset, StepUp, StepDown }

pub fn init() -> State [pure] {
    State { count: 0, step: 1, title: "IA Counter — Hot Reload <20ms" }
}

pub fn update(state: State, event: Event) -> State [pure]
    requires(state.step >= 1)
    ensures(next => next.step >= 1)
{
    match event {
        Event::Inc => State { count: state.count + state.step, step: state.step, title: state.title },
        Event::Dec => State { count: state.count - state.step, step: state.step, title: state.title },
        Event::Reset => State { count: 0, step: state.step, title: state.title },
        Event::StepUp => State { count: state.count, step: state.step + 1, title: state.title },
        Event::StepDown => State { count: state.count, step: max(1, state.step - 1), title: state.title },
    }
}

pub fn view(state: State) -> Html [pure]
    ensures(h => str_len(html_to_str(h)) > 0)
{
    div(attr("class", "ia-card"), [
        h1(state.title),
        div(attr("class", "ia-counter"), [
            span(attr("class", "ia-count-value"), [text(i64_to_str(state.count))]),
            span(attr("class", "ia-step-badge"), [text("Step: " + i64_to_str(state.step))]),
        ]),
        div(attr("class", "ia-actions"), [
            btn("- Dec", "Dec"),
            btn("Reset", "Reset"),
            btn("+ Inc", "Inc"),
        ]),
    ])
}
```

```bash
# Launch live <20ms Hot Reload dev server (watches file, recompiles WASM in memory, preserves live State!)
cargo run -p ia-cli -- dev examples/counter_mvu.ia
```

### Zero-Backend Browser Playground ([Live Demo](https://feudracode.github.io/ia-lang/) · `crates/ia-playground-wasm` + `web/playground/`)

All 8 frontend + WASM crates have **zero OS dependencies** and compile directly to `wasm32-unknown-unknown` (~1.1 MB uncompressed, ~350 KB gzipped), powering a zero-server interactive Playground (auto-deployed via [`.github/workflows/pages.yml`](.github/workflows/pages.yml)):
- Edit `.ia` code, click **Apply Patch** on live JSON diagnostics, run `main()` & inline tests in WASM, inspect `ia surface` & `TypedIR`, and **Hot Reload** Elm/MVU apps right inside the browser!

---

## AI-First Tooling in Action

### Native MCP Server (`ia mcp`) + LSP (`ia lsp`) + VS Code Extension (`editors/vscode/`)

Connect **Claude Code**, **Cursor**, or **Antigravity** directly to the IA compiler over stdio MCP:

```json
{
  "mcpServers": {
    "ia-lang": {
      "command": "ia",
      "args": ["mcp"]
    }
  }
}
```

- **MCP tools exposed**: `ia_check`, `ia_surface`, `ia_test`, `ia_fuzz`, `ia_run` (accepting either `file` path or inline `source`).
- **LSP (`ia lsp`)**: live diagnostics, one-click Quick Fix code actions from `suggested_patches`, hover signatures with effects & contracts, autocomplete, go-to-definition, document symbols, and canonical formatting (`ia fmt`).
- **VS Code extension**: full TextMate grammar & LSP client in [`editors/vscode/`](editors/vscode/).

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

## Empirical Benchmarks

Reproducible suite in [`benchmarks/`](benchmarks/README.md) (`python benchmarks/run_all.py`).

### Execution Speed (Median ms, identical verified checksums across all runtimes)

| Workload | IA Native (Cranelift) | IA WASM (Wasmtime) | Rust (`-O`) | Node.js (V8) | Python 3 | IA Native vs Python |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `fib35` | **54.06 ms** | 73.47 ms | 49.94 ms | 125.86 ms | 779.70 ms | **14.4x faster** |
| `loop_sum` (20M iters) | **106.27 ms** | 115.32 ms | 104.74 ms | 337.11 ms | 975.74 ms | **9.2x faster** |
| `arena_buf` (50K frames) | **30.83 ms** | 57.88 ms | 39.78 ms | 87.59 ms | 162.19 ms | **5.3x faster** |

### Token Efficiency, Context Compression & Self-Healing

- **Code compactness** (`transfer` + `shapes_and_fib` + `counter_mvu`): **-14.0%** tokens vs Rust, **-28.0%** vs TypeScript, **-18.9%** vs Python.
- **`ia surface` compression**: **-70.6% to -89.0%** context tokens across `examples/*.ia`.
- **Self-healing verification (`bench_ai_accuracy.py`)**: **100% (9/9)** defect & contract-fuzzer detection, **100% (5/5)** zero-LLM auto-patch repair rate, **100% (10/10)** post-repair `WASM == Native` + fuzz pass rate.

---

## Examples Gallery (17 Ready-to-Run Programs)

Every example below is formatted with `ia fmt` and verified for identical semantics on **WebAssembly** and **Cranelift Native** (`ia test --target both`). Interactive UI examples run live in the [**Browser Playground**](https://feudracode.github.io/ia-lang/) or locally with `<20ms` Hot Reload via `ia dev`.

| Example | Category | Key Features Showcased | Run / Test |
| :--- | :--- | :--- | :--- |
| [`calculator_ui.ia`](examples/calculator_ui.ia) | Interactive UI | `@hot_reload` MVU Calculator, `f64`, div-by-zero safety, history, contracts | `ia dev examples/calculator_ui.ia` |
| [`todo_ui.ia`](examples/todo_ui.ia) | Interactive UI | Live `input(...)`, `on_submit`, `attrs_join`, filters, closures | `ia dev examples/todo_ui.ia` |
| [`tic_tac_toe_ui.ia`](examples/tic_tac_toe_ui.ia) | Interactive UI | 3x3 board, tuple lines, scoreboard, `@hot_reload` state | `ia dev examples/tic_tac_toe_ui.ia` |
| [`expense_tracker_ui.ia`](examples/expense_tracker_ui.ia) | Interactive UI | Multi-input budget tracker, tuple summary, `str_parse_f64` | `ia dev examples/expense_tracker_ui.ia` |
| [`counter_mvu.ia`](examples/counter_mvu.ia) | Interactive UI | Elm/MVU architecture + `@hot_reload` schema evolution | `ia dev examples/counter_mvu.ia` |
| [`json_api_server.ia`](examples/json_api_server.ia) | Backend / Web | `@derive(Json, Show)`, pure REST router, `http_listen` / `http_respond` | `ia test examples/json_api_server.ia` |
| [`markdown_to_html.ia`](examples/markdown_to_html.ia) | Compiler / Text | Pure Markdown parser, XSS escaping, `if let`, fuzzed contracts | `ia test --fuzz 64 examples/markdown_to_html.ia` |
| [`cli_csv_analyzer.ia`](examples/cli_csv_analyzer.ia) | CLI / Data | Tuple returns `(count, sum, min, max)`, `Map`, closures, `[fs]` | `ia test examples/cli_csv_analyzer.ia` |
| [`kv_store.ia`](examples/kv_store.ia) | Storage / JSON | `@derive(Json, Show)` KV DB snapshots, `Result`/`?`, `[fs]` persist | `ia test examples/kv_store.ia` |
| [`concurrency_pipeline.ia`](examples/concurrency_pipeline.ia) | Concurrency | Typed `Channel<T>`, `spawn`/`join` 2-stage pipeline, tuples | `ia test examples/concurrency_pipeline.ia` |
| [`crypto_auth.ia`](examples/crypto_auth.ia) | Security / Crypto | FIPS 180-4 `hash_sha256` (NIST vectors), `hash_fnv64`, token verify | `ia test examples/crypto_auth.ia` |
| [`game_of_life.ia`](examples/game_of_life.ia) | Systems / Zero-GC | Toroidal grid in linear `Arena` + `Buffer`, `arena_reset` | `ia test examples/game_of_life.ia` |
| [`transfer.ia`](examples/transfer.ia) | Fintech / Safety | `Result`, `?`, `requires`/`ensures` contracts, fuzzable business logic | `ia test --fuzz 64 examples/transfer.ia` |
| [`collections_and_memory.ia`](examples/collections_and_memory.ia) | Hybrid Memory | `List`, `Map`, `Rc<T>`, `Arena`, `Buffer`, `[unsafe]` pointers | `ia test --fuzz 64 examples/collections_and_memory.ia` |
| [`shapes_and_fib.ia`](examples/shapes_and_fib.ia) | Core Language | ADTs/enums with payloads, `f64`, recursion, `for` ranges | `ia test examples/shapes_and_fib.ia` |
| [`systems_v2.ia`](examples/systems_v2.ia) | Systems / FFI | Generics, `trait`/`impl`, `Drop`, closures, `extern "C"`, zero-leak check | `ia test examples/systems_v2.ia` |
| [`multi_file_app/`](examples/multi_file_app) | Multi-File Project | `ia.toml` manifest, `use mod::{...}`, private symbol isolation | `ia test examples/multi_file_app` |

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

### Workspace Crates (13 Pure-Rust Crates, Edition 2024)

| Crate | Responsibility |
| :--- | :--- |
| [`ia-diagnostics`](crates/ia-diagnostics) | Structured `--json` & human diagnostics, error codes (`E0001–E0504`), Levenshtein suggestions, auto-patches |
| [`ia-ast`](crates/ia-ast) | AST nodes, effect-set algebra, and precedence-preserving canonical formatter (`ia fmt`) |
| [`ia-lexer`](crates/ia-lexer) | Zero-copy newline-aware tokenizer with nested block comments, `f"..."` format strings, and numeric/string literals |
| [`ia-parser`](crates/ia-parser) | Recursive-descent + Pratt parser with generics, `trait`/`impl`, `extern "C"`, closures, struct patterns, and AI patches |
| [`ia-project`](crates/ia-project) | `ia.toml` + `ia.lock` loader, `use` dependency graph, `ia add`, templates (`cli`/`web`/`api`), and private symbol mangling |
| [`ia-typeck`](crates/ia-typeck) | Bidirectional type checker, monomorphization + trait bounds, `Drop`, closures, static effects (`[fs]`/`[net]`/`[io]`/`[unsafe]`), exhaustive `match`, and contracts |
| [`ia-surface`](crates/ia-surface) | Compact public API & contract outline extractor for LLM context efficiency |
| [`ia-ir`](crates/ia-ir) | Backend-agnostic Structured `TypedIR` + IR optimization passes (constant folding, algebraic identities, dead-branch & reachable-fn DCE) |
| [`ia-codegen-wasm`](crates/ia-codegen-wasm) | Pure-Rust WebAssembly codegen (`wasm-encoder`), free-list zero-leak allocator, indirect call table, `wasmparser` validation |
| [`ia-codegen-cranelift`](crates/ia-codegen-cranelift) | Native x86_64/ARM64 codegen via Cranelift (JIT + AOT linker with C shim, `[fs]`/`[net]` HTTP, C FFI) |
| [`ia-runtime`](crates/ia-runtime) | Unified `wasmtime` + `cranelift-jit` runner, dual-backend parity verifier, and property-based contract fuzzer |
| [`ia-playground-wasm`](crates/ia-playground-wasm) | Zero-OS-dependency `wasm32-unknown-unknown` compiler bundle for the zero-backend Browser Playground |
| [`ia-cli`](crates/ia-cli) | `ia` CLI (`new`, `add`, `fix`, `watch`, `check`, `run`, `build`, `test`, `fuzz`, `dev`, `mcp`, `lsp`, `fmt`, `surface`, `ir`) |

---

## Quick Start

Requires **Rust 1.85+** (Edition 2024) and a system C linker (`cc` on Linux/macOS or Visual Studio Build Tools on Windows) for native AOT builds.

```bash
# Clone & run the full workspace test suite (43 tests: WASM == Cranelift parity, MCP, LSP, Hot Reload, SKILL.md)
git clone https://github.com/feudracode/ia-lang.git
cd ia-lang
cargo test --workspace

# Launch live <20ms WASM Hot Reload dev server on the interactive Calculator UI (or Counter MVU)
cargo run -p ia-cli -- dev examples/calculator_ui.ia

# Scaffold a Web, API, or CLI project, add dependencies with `ia.lock`, and auto-fix diagnostics
cargo run -p ia-cli -- new my_web_app --template web
cargo run -p ia-cli -- fix path/to/file.ia
cargo run -p ia-cli -- watch examples/calculator_ui.ia --fuzz 64
cargo run -p ia-cli -- mcp init --client claude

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
cargo run -p ia-cli -- test --target both --fuzz 64 examples/counter_mvu.ia
cargo run -p ia-cli -- test --target both --fuzz 64 examples/systems_v2.ia
cargo run -p ia-cli -- test --target both examples/multi_file_app

# Scaffold a new multi-file IA project (`ia.toml` + `src/`)
cargo run -p ia-cli -- new my_ia_app

# Emit a standalone .wasm binary or native executable (Linux/macOS/Windows)
cargo run -p ia-cli -- build --target wasm examples/transfer.ia -o transfer.wasm
cargo run -p ia-cli -- build --target native examples/collections_and_memory.ia -o demo && ./demo

# Build the zero-backend Browser Playground compiler to wasm32-unknown-unknown
rustup target add wasm32-unknown-unknown
cargo build --profile playground --target wasm32-unknown-unknown -p ia-playground-wasm

# Run reproducible benchmarks (Tokens + Execution Speed + AI Self-Healing)
python benchmarks/run_all.py
```

---

## Roadmap

- [x] **Milestone 1 — Core Compiler & Dual Backend**: Lexer, Pratt parser, static types/effects/contracts/exhaustiveness, Structured `TypedIR`, validated WebAssembly + Cranelift Native (JIT & AOT), `ia` CLI, `ia surface`, `ia fmt`, and dual-backend parity suite.
- [x] **Milestone 2 — Hybrid Memory, Collections & Contract Fuzzing**: Generic `List<T>`, deterministic `Map<K, V>`, deterministic `Rc<T>`, zero-GC `Arena`, bounds-checked `Buffer`, isolated `[unsafe]` raw pointers/`mem_copy`, and built-in property-based contract fuzzer (`ia fuzz` / `ia test --fuzz`).
- [x] **Milestone 3 — Web Elm/MVU, `<20ms` WASM Hot Reload & Browser Playground**: Pure strings/conversions, XSS-safe HTML DSL (`el`, `div`, `btn`, `text`, `on_click`), `@hot_reload` schema-preserving MVU runtime, built-in HTTP/SSE dev server (`ia dev`), and zero-backend GitHub Pages Playground (`crates/ia-playground-wasm` + `web/playground/`).
- [x] **Milestone 4 — Native AI Ecosystem**: Built-in MCP server (`ia mcp`), LSP 3.17 server (`ia lsp`), and VS Code extension (`editors/vscode/`).
- [x] **Milestone 5 — Empirical Benchmarks**: Reproducible BPE token efficiency, WASM/Cranelift vs. Rust/Node.js/Python speed benchmarks, and AI self-healing verification suite (`benchmarks/`).
- [x] **v0.2 — Systems Language Upgrade**: Multi-file `use` + `ia.toml` + `ia new`, generics & trait bounds (monomorphization), `trait`/`impl`/default methods/`Drop` RAII, capturing closures & `list_map`/`filter`/`fold`, match guards & struct patterns, `f"..."` strings + pure string/`[fs]`/`[net]`/`[io]` stdlib, `extern "C"` FFI, free-list zero-leak reclamation (`heap_live_allocs()`), and IR optimization passes (`ia-ir/src/opt.rs`).
- [x] **v0.3 — Vibe Coding Edition**: First-class tuples & destructuring, `if let`, closure inference + `list_find`/`any`/`all`, `@derive(Show, Json)` + JSON/SHA-256/PRNG/`f64` stdlib, `Channel<T>` + `spawn`/`join`, built-in HTTP/1.1 server (`http_listen`/`accept`/`respond`), `storage_*` & `fs_list_dir`, rich MVU inputs (`input`/`on_submit`/`btn_attrs`), `E0401` auto-patches, `ia fix`/`watch`/`add`/`mcp init` + `ia_fix` MCP tool, upgraded Browser Playground, and **17 verified examples** (including interactive Calculator, Todo, Tic-Tac-Toe & Expense Tracker UIs).

---

## Documentation & Contributing

- [`SKILL.md`](SKILL.md) — Complete 1-page AI agent language reference (every code block is compiled and parity-tested in CI)
- [`SPEC.md`](SPEC.md) — Formal v0.1 language specification, runtime ABI layouts, and diagnostic code ranges
- [`DESIGN.md`](DESIGN.md) — Compiler engineering decisions and architectural trade-offs
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — Development setup, testing workflow, and how to extend the compiler
- [`LICENSE`](LICENSE) — MIT License
