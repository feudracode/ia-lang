# Contributing to IA (`.ia`)

Thank you for your interest in contributing to **IA**!

## Prerequisites

- **Rust** (Edition 2024, `rustc 1.85+`)
- A C linker (`cc` / `gcc` / `clang`) for standalone native AOT tests (`ia build --target native`)

## Development Workflow

```bash
# Run all unit tests, dual-backend parity tests, AOT native link tests, and SKILL.md verification
cargo test --workspace

# Verify CLI commands against all examples
cargo run -p ia-cli -- test --target both --fuzz 64 examples/transfer.ia
cargo run -p ia-cli -- test --target both --fuzz 64 examples/shapes_and_fib.ia
cargo run -p ia-cli -- test --target both --fuzz 64 examples/collections_and_memory.ia
```

## Golden Engineering Rules

1. **Zero Backend Divergence**: Every language feature lowered to `TypedIR` (`crates/ia-ir`) must work identically on **both** `ia-codegen-wasm` (validated by `wasmparser`) and `ia-codegen-cranelift` (JIT + AOT). Add a `parity_*` test in `crates/ia-runtime/tests/parity.rs` using `eval_parity(...)`.
2. **Zero Compiler Warnings**: All 11 crates must compile with zero warnings under `cargo test --workspace`.
3. **Self-Healing Diagnostics**: Any new static error should have a stable error code (`E0001–E0499`), clear `expected`/`found` metadata, and where possible an actionable `SuggestedPatch` and `spec_ref`.
4. **Docs Stay Executable**: Every code block in `SKILL.md` is automatically compiled to both WASM and Cranelift in CI (`skill_md_examples_compile_and_pass_parity`). Update `SKILL.md` and `SPEC.md` alongside any user-facing feature.

## Adding a Feature Across the Pipeline

1. **Tokens & AST**: `crates/ia-lexer`, `crates/ia-ast` (+ `fmt_ast.rs` canonical formatting)
2. **Parsing**: `crates/ia-parser`
3. **Static Checking**: `crates/ia-typeck` (types, effects, exhaustiveness, contract purity)
4. **Lowering**: `crates/ia-ir` (Structured `TypedIR`)
5. **Codegen**: `crates/ia-codegen-wasm` **and** `crates/ia-codegen-cranelift`
6. **Parity Verification**: `crates/ia-runtime/tests/parity.rs`
