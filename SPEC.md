# IA Language Specification (`SPEC.md`) — v0.5

> For AI coding agents: see [`doc_ia/lite/IA_LITE_MANUAL.md`](doc_ia/lite/IA_LITE_MANUAL.md) (condensed, low-token) or [`doc_ia/full/IA_FULL_MANUAL.md`](doc_ia/full/IA_FULL_MANUAL.md) (complete exhaustive manual).

## 1. Design Goals

`IA` (`.ia`) is a statically typed, compiled programming language engineered for:
1. **High-reliability AI-assisted software engineering**: explicit effects, zero implicit `null`, exhaustive pattern matching, pure contracts (`requires` / `ensures`) backed by static QF_LIA verification (`ia verify`) and contract fuzzing (`ia fuzz`), machine-readable diagnostics (`--json`), and compact context extraction (`ia surface`).
2. **Dual-target execution from a single IR**: WebAssembly (`wasm-encoder` + `wasmtime`) and native CPU machine code (`cranelift-jit` + `cranelift-object` with DWARF v4 debug info and cross-target packaging), validated for identical semantics by automated parity tests.
3. **Token-conscious readability**: 1-token BPE English keywords, chainable receiver methods (`s.trim().split(",")`, `xs.map(f)`), semicolon-free statement termination, local type inference, and `?` error propagation.

## 2. Lexical Structure

- **Encoding**: UTF-8, optional line-1 Unix shebang (`#!/usr/bin/env ia`).
- **Comments**: line comments `// ...` and nestable block comments `/* ... */`.
- **Statement termination**: newlines end statements; optional `;` is accepted and normalized away by `ia fmt`.
- **Literals**:
  - Integers: decimal (`42`, `1_000_000`) and hexadecimal (`0xff`, `0xDEAD_BEEF`).
  - Floats: `3.14`, `0.5`.
  - Booleans: `true`, `false`.
  - Strings: `"..."` supporting escapes `\n`, `\r`, `\t`, `\\`, `\"`, `\0`, and interpolated `f"..."` strings (`{expr}`, escaped braces `{{` / `}}`).
- **Reserved Keywords (33)**:
  `fn`, `let`, `mut`, `type`, `struct`, `enum`, `trait`, `impl`, `extern`, `pub`, `use`, `if`, `else`, `match`, `for`, `in`, `while`, `return`, `break`, `continue`, `true`, `false`, `ok`, `err`, `some`, `none`, `requires`, `ensures`, `test`, `assert`, `async`, `await`, `dyn`.

## 2b. Modules, Projects, Generics, Traits, Async, Patterns & FFI

- **Projects, Git/SemVer Dependencies & Multi-file Modules**: `ia.toml` manifest (`[package] name, version, entry`, `[dependencies]` with `{ path = "..." }` and `{ git = "...", version = "^1.2.0" | rev = "..." }`), deterministic `ia.lock` with commit SHAs & checksums, `ia add [--version]`, `ia install`, `ia new --template cli|web|api`, `use mod::{sym, ...}` imports, private symbol isolation, and cycle detection (`E0501–E0504`).
- **Tuples, Destructuring, Ranges & Loops**: first-class tuple types `(T1, T2, ...)`, literals `(a, b)`, chained `.0` indexing, `let [mut] (a, b) = expr`, `if let`, `while let`, exclusive (`0..n`) & inclusive (`0..=n`) ranges, `for _ in ...`, and exhaustive `match` with or-patterns (`A | B`), integer range patterns (`0..=9`), struct patterns, tuple patterns, and match guards.
- **Derive Macros**: `@derive(Show)` generates `.to_str() -> str [pure]`; `@derive(Json)` generates `.to_json() -> str [pure]` and `StructName::from_json(raw: str) -> Result<StructName, str> [pure]`.
- **Generics, Traits & `dyn Trait`**: `struct S<T>`, `enum E<T>`, `fn f<T: Trait>(...)`, monomorphization, inherent `impl Type`, `impl Trait for Type` (including default methods, associated types `type Item` / `Self::Item` / `T::Item`, and `Drop` deterministic RAII), and `dyn Trait` fat-pointer dynamic dispatch (`List<dyn Trait>`).
- **Async/Await State Machines**: `async fn` returning `Future<T>`, `await expr`, `yield_now()`, `block_on(fut)`, and `async_join(f1, f2)` compiled to backend-agnostic state machines.
- **First-class Functions & Closures**: `fn(T1, ...) -> R [eff]` types, capturing `|x| expr` closures with partial-substitution type inference, and chainable receiver methods (`xs.map`/`filter`/`fold`/`find`/`any`/`all`/`reverse`/`slice`/`contains`/`join`/`as_slice`).
- **C Layout & FFI**: `@repr(C)` and `@repr(packed)` structs with exact C field sizes/alignments, compile-time `size_of::<T>()` and `align_of::<T>()`, and `extern "C" fn name(args...) -> R [unsafe]` (with optional `@link_name("sym")`, statically required to carry `[unsafe]` via `E0305`).

## 3. Types

| Type | Aliases | Runtime Representation |
| :--- | :--- | :--- |
| `i64` | `int`, `i8`, `i16`, `i32` | Signed 64-bit integer (exact C byte widths in `@repr(C)`/`@repr(packed)`) |
| `u64` | `u8`, `u16`, `u32` | Unsigned 64-bit integer (exact C byte widths in `@repr(C)`/`@repr(packed)`) |
| `f64` | `float`, `f32` | IEEE-754 64-bit float (`f32` = 4 bytes in `@repr(C)`/`@repr(packed)`) |
| `bool` | — | `i64` (`0` = `false`, `1` = `true`; 1 byte in `@repr(C)`) |
| `str` | — | Heap/static pointer to `{ len: i64, bytes: [u8; len] }` (auto-freed when non-escaping) |
| `Html` | — | Distinct XSS-escaped HTML type backed by `{ len: i64, bytes: [u8; len] }` |
| `unit` | `()` | Void return / unit scalar |
| `struct S` | — | Heap pointer to `8 * N` bytes (or exact C/packed layout with `@repr(C)`/`@repr(packed)`) |
| `enum E` | — | Heap pointer: `tag: i64` at `0`, payload `i` at `8 * (i + 1)` |
| `Option<T>` | — | `some(v)` = `tag 0`, payload at `8`; `none` = `tag 1` |
| `Result<T, E>` | — | `ok(v)` = `tag 0`, payload at `8`; `err(e)` = `tag 1`, payload at `8` |
| `[T; N]` / `[T]` | — | Fixed-size array (`[val; N]`) and 16-byte slice fat pointer `{ data_ptr, len }` |
| `List<T>` | — | Header `{ len: i64 @ 0, cap: i64 @ 8, data_ptr: i64 @ 16 }`, 8-byte slots |
| `Map<K, V>` | — | Header `{ len @ 0, cap @ 8, keys_ptr @ 16, vals_ptr @ 24 }`, deterministic order |
| `Rc<T>` | — | Cell `{ count: i64 @ 0, value: slot @ 8 }`, deterministic refcount |
| `Arena` | — | Header `{ base: i64 @ 0, cap: i64 @ 8, used: i64 @ 16 }`, O(1) bump & reset |
| `Buffer` | — | Header `{ ptr: i64 @ 0, len: i64 @ 8 }`, bounds-checked in `[pure]`, raw ptr in `[unsafe]` |
| `(T1, T2, ...)` | — | Heap pointer to `8 * N` bytes; slot `i` at offset `8 * i` |
| `dyn Trait` | — | 16-byte fat pointer `{ data_ptr: i64 @ 0, vtable_ptr: i64 @ 8 }` |
| `Channel<T>` | — | FIFO queue (mutex+condvar on native JIT, cooperative queue on WASM) |
| `Task<T>` | — | Spawned unit (OS thread on native JIT, cooperative task on WASM) |
| `Future<T>` | — | State-machine frame `{ state @ 0, poll_fn_idx @ 8, result @ 16, sub_fut @ 24, locals... }` |

## 4. Effect System

Every function declares an effect set `[e1, e2, ...]` after its return type. Omitting `[...]` defaults to **`[pure]`**.

Available effects:
- `pure`: referentially transparent computation; no I/O, filesystem, network, or unsafe memory access.
- `io`: console (`print`, `println`), CLI args, env vars, clock/timezone/sleep, host storage.
- `fs`: filesystem reads/writes/dir listing and embedded SQLite database (`db_*`).
- `net`: HTTP/HTTPS (TLS) client, HTTP/1.1 server, and RFC 6455 WebSockets (`ws_*`).
- `unsafe`: raw pointer, unchecked memory operations, and `extern "C"` FFI.

**Static rule**: inside function `f` with effect set `E(f)`, calling `g` with effect set `E(g)` is valid iff `E(g) ⊆ E(f)`. Violation produces diagnostic `E0302` with an actionable patch.

## 5. Contracts & Static Verification

Functions may attach zero or more preconditions and postconditions:
- `requires(cond)`: evaluated at function entry; traps if `cond` is `false`.
- `ensures(res => cond)`: evaluated on **every** return path (tail expression, explicit `return`, and `?` early returns) with `res` bound to the returned value; traps if `cond` is `false`.
- All contract expressions must type-check as `bool` under `[pure]` (`E0303` on side-effect violation).
- Static QF_LIA prover (`ia verify [--json] [--smt2] [--z3]` and MCP `ia_verify`) proves `ensures`, division-by-zero safety, and fixed-array bounds statically, with concrete counterexamples on refutation and SMT-LIB2 / optional Z3 integration.

## 6. Diagnostic Codes

| Range | Category | Key Codes |
| :--- | :--- | :--- |
| `E0001–E0099` | Lexer | `E0001` unexpected char, `E0002` unterminated block comment, `E0003` unknown escape, `E0004` unterminated string, `E0005` invalid hex, `E0006` invalid float |
| `E0100–E0199` | Syntax | `E0100` syntax error, `E0101` `function`/`def` -> `fn` patch, `E0102` `null`/`nil` -> `none` patch, `E0106` non-default param after default |
| `E0200–E0299` | Types & Names | `E0201` unknown symbol/type/trait (+ Levenshtein hints), `E0202` unknown field, `E0203` arity mismatch, `E0204` type mismatch, `E0205` immutable assign / closure capture assign, `E0206` invalid `?`, `E0207` `break`/`continue` outside loop, `E0208` missing struct field, `E0210` unsatisfied trait bound, `E0211` missing trait method, `E0212` monomorphization depth exceeded |
| `E0300–E0399` | Effects | `E0301` unknown effect, `E0302` effect violation (+ signature patch), `E0303` non-pure contract, `E0304` non-pure `@hot_reload` / MVU function, `E0305` `extern` fn without `[unsafe]` |
| `E0400–E0499` | Safety | `E0401` non-exhaustive `match` (lists exact missing variants + auto-patch), `E0402` non-serializable field inside `@hot_reload struct`, `E0405` non-`Send` capture (`Rc<T>`/`Arena`) in `spawn` |
| `E0500–E0599` | Codegen & Modules | `E0500` codegen error, `E0501` missing module file, `E0502` private symbol import, `E0503` unknown export, `E0504` circular `use` import |

## 7. Standard Library & Tooling (v0.5)

- **Ergonomics & Slicing (`[pure]`)**: default parameter values, named arguments, f-string format specifiers (`:.Nf`, `:x`, `:X`, `:b`, `:d`, `:0N`, `:<N`, `:>N`, `:^N`), `str[start..end]` range slicing, `[T].to_list()`, `Set<T>` (`.insert`, `.remove`, `.contains`, `.len`, `.is_empty`, `.to_list`, `.union`, `.intersect`), and functional `List<T>` (`.sort`, `.sort_by`, `.dedup`, `.take`, `.skip`, `.zip`, `.enumerate`, `.sum`, `.join`).
- **Chainable Receiver Methods (`[pure]`)**: `str` (`.len`, `.is_empty`, `.trim`, `.to_upper`, `.to_lower`, `.contains`, `.starts_with`, `.ends_with`, `.split`, `.replace`, `.slice`, `.index_of`, `.repeat`, `.char_at`, `.chars_len`, `.chars`, `.graphemes_len`, `.graphemes`, `.slice_chars`, `.parse_i64`, `.parse_f64`, `.regex_match`, `.regex_find`, `.regex_replace`), `List<T>`, `Set<T>`, `Map<K, V>` (including `.keys()`), `Option<T>` (`.unwrap_or`, `.map`, `.and_then`), `Result<T, E>`, `[T; N]`/`[T]`, `Channel<T>` (including `.try_recv`), `Task<T>`.
- **Math, Encoding, Compression, Unicode, Regex, Dates, URLs, JSON & Crypto (`[pure]`)**: `math_*` (`abs`/`sqrt`/`floor`/`ceil`/`round`/`sin`/`cos`/`tan`/`pow`/`log`/`exp`/`min`/`max`/`clamp`/`pi`/`e`), `base64_*`, `hex_*`, `gzip_*`, UTF-8 scalar & grapheme helpers, pure-IR regex engine (`regex_*`), Gregorian dates & timezones (`date_*`), URL encoding/query parsing (`url_*`), JSON helpers (`json_*`), FIPS 180-4 `hash_sha256`, `hash_fnv64`, `rand_next`.
- **Console, Process, Filesystem & SQLite (`[io]` / `[fs]`)**: `stdin_read_line`, `cmd_run`, `fs_mkdir`, `fs_walk_dir`, `fs_is_dir`, `db_open`, `db_exec`, `db_exec_params`, `db_query`, `db_query_params`, `db_close`.
- **HTTPS/TLS, Full HTTP Server & WebSockets (`[net]`)**: `net_http_get`/`post`/`put`/`patch`/`delete`/`request`, `http_listen`/`local_port`/`accept`/`try_accept`/`req_method`/`req_path`/`req_body`/`req_header`/`req_query`/`req_query_param`/`respond`/`respond_headers`/`close`, `ws_connect`/`send`/`recv`/`close`, `http_upgrade_ws`.
- **CLI, Interactive REPL, Double-Click & Cross-Platform Packaging**: `ia verify [--json] [--smt2] [--z3]`, `ia wit`, `ia repl`, `ia install`, `ia add --version`, `ia build --debug` (per-statement DWARF lines + `ia-rt-native` staticlib), `ia package --format macos-dmg|macos-app|linux-deb|linux-app-image|linux-tar|windows-zip [--target <triple>] [--debug]`, `ia self-install`, `ia install-assoc` / `ia uninstall-assoc`, `ia <file.ia>`, MCP (`ia_verify`, `ia_fix`, ...), and Pro LSP (`ia lsp`).
