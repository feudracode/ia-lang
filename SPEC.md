# IA Language Specification (`SPEC.md`) — v0.1

## 1. Design Goals

`IA` (`.ia`) is a statically typed, compiled programming language engineered for:
1. **High-reliability AI-assisted software engineering**: explicit effects, zero implicit `null`, exhaustive pattern matching, pure contracts (`requires` / `ensures`), machine-readable diagnostics (`--json`), and compact context extraction (`ia surface`).
2. **Dual-target execution from a single IR**: WebAssembly (`wasm-encoder` + `wasmtime`) and native CPU code (`cranelift-jit` + `cranelift-object`), validated for identical semantics by automated parity tests.
3. **Token-conscious readability**: 1-token BPE English keywords, semicolon-free statement termination, local type inference, and `?` error propagation without sacrificing human-readable identifiers.

## 2. Lexical Structure

- **Encoding**: UTF-8.
- **Comments**: line comments `// ...` and nestable block comments `/* ... */`.
- **Statement termination**: newlines end statements; optional `;` is accepted and normalized away by `ia fmt`.
- **Literals**:
  - Integers: decimal (`42`, `1_000_000`) and hexadecimal (`0xff`, `0xDEAD_BEEF`).
  - Floats: `3.14`, `0.5`.
  - Booleans: `true`, `false`.
  - Strings: `"..."` supporting escapes `\n`, `\r`, `\t`, `\\`, `\"`, `\0`.
- **Reserved Keywords (27)**:
  `fn`, `let`, `mut`, `type`, `struct`, `enum`, `pub`, `use`, `if`, `else`, `match`, `for`, `in`, `while`, `return`, `break`, `continue`, `true`, `false`, `ok`, `err`, `some`, `none`, `requires`, `ensures`, `test`, `assert`.

## 3. Types

| Type | Aliases | Runtime Representation (v0.1) |
| :--- | :--- | :--- |
| `i64` | `int`, `i8`, `i16`, `i32` | Signed 64-bit integer |
| `u64` | `u8`, `u16`, `u32` | Unsigned 64-bit integer |
| `f64` | `float`, `f32` | IEEE-754 64-bit float |
| `bool` | — | `i64` (`0` = `false`, `1` = `true`) |
| `str` | — | Heap/static pointer to `{ len: i64, bytes: [u8; len] }` |
| `Html` | — | Distinct XSS-escaped HTML type backed by `{ len: i64, bytes: [u8; len] }` |
| `unit` | `()` | Void return / unit scalar |
| `struct S` | — | Heap pointer to `8 * N` bytes; field `i` at offset `8 * i` |
| `enum E` | — | Heap pointer: `tag: i64` at `0`, payload `i` at `8 * (i + 1)` |
| `Option<T>` | — | `some(v)` = `tag 0`, payload at `8`; `none` = `tag 1` |
| `Result<T, E>` | — | `ok(v)` = `tag 0`, payload at `8`; `err(e)` = `tag 1`, payload at `8` |
| `List<T>` | — | Header `{ len: i64 @ 0, cap: i64 @ 8, data_ptr: i64 @ 16 }`, 8-byte slots |
| `Map<K, V>` | — | Header `{ len @ 0, cap @ 8, keys_ptr @ 16, vals_ptr @ 24 }`, deterministic order |
| `Rc<T>` | — | Cell `{ count: i64 @ 0, value: slot @ 8 }`, deterministic refcount |
| `Arena` | — | Header `{ base: i64 @ 0, cap: i64 @ 8, used: i64 @ 16 }`, O(1) bump & reset |
| `Buffer` | — | Header `{ ptr: i64 @ 0, len: i64 @ 8 }`, bounds-checked in `[pure]`, raw ptr in `[unsafe]` |

## 4. Effect System

Every function declares an effect set `[e1, e2, ...]` after its return type. Omitting `[...]` defaults to **`[pure]`**.

Available effects:
- `pure`: referentially transparent computation; no I/O, filesystem, network, or unsafe memory access.
- `io`: console/standard I/O (`print`, `println`).
- `fs`: filesystem reads/writes.
- `net`: network / HTTP access.
- `unsafe`: raw pointer and unchecked memory operations.

**Static rule**: inside function `f` with effect set `E(f)`, calling `g` with effect set `E(g)` is valid iff `E(g) ⊆ E(f)`. Violation produces diagnostic `E0302` with an actionable patch.

## 5. Contracts

Functions may attach zero or more preconditions and postconditions:
- `requires(cond)`: evaluated at function entry; traps if `cond` is `false`.
- `ensures(res => cond)`: evaluated on **every** return path (tail expression, explicit `return`, and `?` early returns) with `res` bound to the returned value; traps if `cond` is `false`.
- All contract expressions must type-check as `bool` under `[pure]` (`E0303` on side-effect violation).

## 6. Diagnostic Codes

| Range | Category | Key Codes |
| :--- | :--- | :--- |
| `E0001–E0099` | Lexer | `E0001` unexpected char, `E0002` unterminated block comment, `E0004` unterminated string |
| `E0100–E0199` | Syntax | `E0100` syntax error, `E0101` `function`/`def` → `fn` patch, `E0102` `null`/`nil` → `none` patch |
| `E0200–E0299` | Types & Names | `E0201` unknown symbol (+ Levenshtein hints), `E0204` type mismatch, `E0205` immutable assign (+ `let mut` patch), `E0206` invalid `?` |
| `E0300–E0399` | Effects | `E0301` unknown effect, `E0302` effect violation (+ signature patch), `E0303` non-pure contract, `E0304` non-pure `@hot_reload` / MVU function |
| `E0400–E0499` | Safety | `E0401` non-exhaustive `match` (lists exact missing variants), `E0402` non-serializable field inside `@hot_reload struct` |
