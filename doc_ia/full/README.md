# IA Full Coding Manual (`doc_ia/full/`)

Exhaustive AI-ready coding manual for **IA (`.ia`) v0.4**.

Everything here is strictly focused on **how to write IA code** — every syntax rule, type, method, stdlib API, effect, contract, concurrency/async primitive, memory/FFI rule, MVU web pattern, CLI/packaging workflow, diagnostic code, edge case, and idiomatic recipe. (No compiler internals.)

## How to Feed This to an AI

- **Single-file drop-in (recommended for large-context LLMs):** attach or paste **[`IA_FULL_MANUAL.md`](IA_FULL_MANUAL.md)** — it contains all 6 chapters combined into one self-contained reference.
- **Modular / chapter-by-chapter (for RAG or targeted tasks):**
  1. [`01_syntax_and_types.md`](01_syntax_and_types.md) — Lexical grammar, literals, operators, all types, variables, control flow, ranges, `if let`, `while let`, exhaustive `match` (or-patterns, range patterns, struct/tuple patterns, guards).
  2. [`02_functions_effects_contracts.md`](02_functions_effects_contracts.md) — Functions, visibility, effect system (`pure`/`io`/`fs`/`net`/`unsafe`), closures, first-class functions, `?` error propagation, `requires`/`ensures` contracts, static prover (`ia verify`), contract fuzzer (`ia fuzz`), inline tests (`test` / `assert`).
  3. [`03_generics_traits_memory_ffi.md`](03_generics_traits_memory_ffi.md) — Generics, traits, default methods, associated types, trait bounds, `dyn Trait` fat pointers, `@derive(Show, Json)`, `Drop` RAII, automatic memory reclamation, `Rc<T>`, `Arena`, `Buffer`, `[unsafe]` raw pointers, `@repr(C)`/`@repr(packed)`, `size_of`/`align_of`, `extern "C"` FFI.
  4. [`04_concurrency_async_io_net_db.md`](04_concurrency_async_io_net_db.md) — `async fn`/`await`/`Future<T>`/`block_on`/`async_join`/`yield_now`, threads & `Task<T>` (`spawn`/`join`), `Channel<T>`, filesystem `[fs]`, SQLite `[fs]`, HTTP/HTTPS/TLS client & HTTP/1.1 server `[net]`, WebSockets `[net]`, process/clock/env/storage `[io]`.
  5. [`05_stdlib_methods_reference.md`](05_stdlib_methods_reference.md) — Complete reference of every receiver method (`str`, `List<T>`, `Map<K, V>`, `Option<T>`, `Result<T, E>`, `[T; N]`, `[T]`, `Channel<T>`, `Task<T>`) and every `[pure]` stdlib builtin (math, conversions, ASCII & UTF-8 scalar/grapheme strings, pure regex engine, Gregorian dates/timezones, URL encoding/queries, JSON, SHA-256/FNV-64/PRNG, pure Web HTML DSL).
  6. [`06_web_mvu_modules_tooling_errors.md`](06_web_mvu_modules_tooling_errors.md) — Elm/MVU web apps & `@hot_reload`, multi-file modules & `ia.toml`/`ia.lock` Git+SemVer packages, full CLI/REPL/double-click/packaging guide, complete error code reference (`E0001`–`E0504`), AI pitfalls checklist, and full end-to-end recipes.

Want a compact ~1.8k-token version to save context tokens? Use [`../lite/IA_LITE_MANUAL.md`](../lite/IA_LITE_MANUAL.md).
