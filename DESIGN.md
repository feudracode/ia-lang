# Engineering & Language Design Decisions (`DESIGN.md`)

This document records the concrete architectural trade-offs behind `IA` (`.ia`).

## 1. Why Rust as the Compiler Host Language?

- Algebraic `enum`s + exhaustive `match` make AST, type-checker, and IR passes concise and resistant to forgotten cases.
- Frontend crates (`ia-diagnostics`, `ia-ast`, `ia-lexer`, `ia-parser`, `ia-typeck`, `ia-surface`, `ia-ir`, `ia-codegen-wasm`) have **zero OS dependencies**, allowing the compiler itself to compile to `wasm32-unknown-unknown` (<500 KB) for a zero-cost GitHub Pages Playground.
- Native access to `wasm-encoder`, `wasmparser`, `wasmtime`, and `cranelift-*` in a single pure-Rust workspace.

## 2. Why Structured `TypedIR` Instead of Flat CFG Before Codegen?

WebAssembly enforces structured control flow (`block`/`loop`/`if`), whereas Cranelift lowers to a CFG of basic blocks. Lowering AST → **Structured `TypedIR`** (`Loop`, `If`, `Break`, `Continue`, explicit `IrBinOp` signed/unsigned/float ops, explicit heap offsets) lets:
- `ia-codegen-wasm` emit clean, validated WASM without a Relooper/Stackifier pass;
- `ia-codegen-cranelift` lower straight to Cranelift blocks in a single linear pass.

## 3. Uniform 64-bit Slot ABI (Zero Backend Divergence)

Every runtime value in v0.1 occupies a single 64-bit scalar (`I64` or `F64`):
- `str` values are pointers to `{ len: i64, bytes: [u8; len] }` (8-byte aligned).
- `struct` instances allocate `8 * num_fields` bytes; field `i` lives at offset `8 * i`.
- `enum`, `Option<T>`, and `Result<T, E>` store `tag: i64` at offset `0` and payload fields at `8 * (i + 1)`.
- By convention, `tag == 0` always means success (`some`/`ok`) and `tag == 1` means `none`/`err`, unifying `?` early-return lowering for both `Option` and `Result`.

## 4. Why `{ ... }` Blocks Without Mandatory `;` Instead of Python Indentation?

- **Token efficiency**: omitting `;` removes hundreds of noise tokens per file, while standard keywords (`fn`, `let`, `struct`, `enum`, `match`, `if`, `for`, `in`, `ok`, `err`) are each guaranteed 1 BPE token.
- **Patch safety**: when AI coding agents apply partial diffs across files, brace-delimited blocks prevent silent indentation corruption and make canonical formatting (`ia fmt`) trivial.
- **Variable names stay human-readable**: compressing variable names into cryptic codes hurts LLM semantic attention and increases retry loops; real context savings come from `ia surface` (stripping function bodies to reduce multi-file context by 5x–10x).

## 5. UB-Free Contract & Assertion Traps in Cranelift JIT

Unwinding across JIT-generated C ABI frames is fragile across platforms. In JIT mode, `ia-codegen-cranelift` records trap messages into a thread-local execution context and checks a fast trap flag after user calls to unwind cleanly to Rust—guaranteeing identical trap semantics to `wasmtime` with zero signals and zero undefined behavior. In AOT native builds (`ia build --target native`), traps print directly to `stderr` and exit with code 1.
