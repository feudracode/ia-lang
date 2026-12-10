# IA Language (`.ia`) — Agent Reference (`SKILL.md`)

> Self-contained specification (~1,500 tokens) designed for AI coding agents.
> Every example in this file is compiled and verified in CI on both WebAssembly and Cranelift native backends.

## Core Rules

1. **No semicolons required** (newlines terminate statements; `{ ... }` delimit blocks).
2. **No `null` / `undefined`** — use `Option<T>` (`some(v)` / `none`) and `Result<T, E>` (`ok(v)` / `err(e)`).
3. **Explicit effects** — functions are `[pure]` by default. Side effects MUST be declared: `[io]`, `[fs]`, `[net]`, `[unsafe]`.
4. **Explicit signatures, local inference** — function params & return types are always typed; `let x = ...` infers locally.
5. **Exhaustive `match`** — every `bool`, `Option`, `Result`, and `enum` variant must be handled (or `_ => ...`).
6. **Immutability by default** — use `let mut x = ...` to reassign.

## Keywords (all 1-token BPE)

`fn` `let` `mut` `type` `struct` `enum` `trait` `impl` `extern` `pub` `use` `if` `else` `match` `for` `in` `while` `return` `break` `continue` `true` `false` `ok` `err` `some` `none` `requires` `ensures` `test` `assert`

## Types {#types}

- Primitives: `i64` (alias `int`, `i8`, `i16`, `i32`), `u64` (alias `u8`, `u16`, `u32`), `f64` (alias `float`, `f32`), `bool`, `str`, `Html`, `unit` (`()`).
- Compound: `struct Name { field: Type }`, `enum Name { A, B(i64, str) }`, `Option<T>`, `Result<T, E>`.
- Collections & Hybrid Memory: `List<T>`, `Map<K, V>`, `Rc<T>` (deterministic refcounting), `Arena` (zero-GC bump allocator), `Buffer` (bounds-checked byte slice).

## Functions & Effects {#functions} {#effects}

```rust
pub fn add(a: i64, b: i64) -> i64 [pure] {
    a + b
}

pub fn greet(name: str) [io] {
    print("Hello, ")
    println(name)
}
```

Effect inclusion rule: a caller with effects `E_caller` can call a callee with `E_callee` only if `E_callee ⊆ E_caller`.
Builtins:
- `[io]`: `print(v)`, `println(v)` (`i64`, `u64`, `f64`, `bool`, `str`, `Html`), `env_get(name) -> Option<str>`, `args_len() -> i64`, `args_get(i) -> Option<str>`, `clock_ms() -> i64`
- `[fs]`: `fs_read(path) -> Result<str, str>`, `fs_write(path, text) -> Result<(), str>`, `fs_exists(path) -> bool`, `fs_remove(path) -> Result<(), str>`
- `[net]`: `net_http_get(url) -> Result<str, str>`
- `[pure]` math/strings: `abs(i64)`, `min(i64, i64)`, `max(i64, i64)`, `str_len(str)`, `str_concat(a, b)` (or `a + b`, or `f"...{expr}..."`), `str_eq(a, b)`, `str_slice(s, start, end)`, `str_contains(s, pat)`, `str_starts_with(s, p)`, `str_ends_with(s, sfx)`, `str_trim(s)`, `str_split(s, sep) -> List<str>`, `str_replace(s, from, to)`, `str_index_of(s, pat) -> Option<i64>`, `str_parse_i64(s) -> Result<i64, str>`, `i64_to_str(i64)`, `u64_to_str(u64)`, `f64_to_str(f64)`, `bool_to_str(bool)`
- `[pure]` Web HTML DSL: `text(str) -> Html` (XSS-escaped), `el(tag, attrs, List<Html>) -> Html`, `div(attrs, List<Html>) -> Html`, `span(attrs, List<Html>) -> Html`, `h1(str) -> Html`, `p(str) -> Html`, `btn(label, action) -> Html`, `on_click(action) -> str`, `attr(k, v) -> str`, `html_to_str(Html) -> str`
- `[pure]` `List<T>`: `list_new()`, `list_push(xs, v)`, `list_pop(xs) -> Option<T>`, `list_len(xs) -> i64`, `list_get(xs, i) -> Option<T>`, `list_set(xs, i, v)`, `list_map(xs, f)`, `list_filter(xs, pred)`, `list_fold(xs, init, f)` (plus `[a, b]`, `xs[i]`, `xs[i] = v`, `for x in xs`)
- `[pure]` `Map<K, V>`: `map_new()`, `map_set(m, k, v)`, `map_get(m, k) -> Option<V>`, `map_has(m, k) -> bool`, `map_len(m) -> i64`, `map_remove(m, k) -> Option<V>`
- `[pure]` `Rc<T>` & zero-leak heap: `rc_new(v)`, `rc_clone(r)`, `rc_get(r) -> T`, `rc_count(r) -> i64`, `rc_drop(r) -> i64`, `heap_live_allocs() -> i64`, `heap_live_bytes() -> i64`, `buf_free(b)`, `arena_free(a)`
- `[pure]` `Arena` & `Buffer`: `arena_new(cap)`, `arena_alloc(a, sz) -> Buffer`, `arena_used(a)`, `arena_cap(a)`, `arena_reset(a)`, `buf_new(len)`, `buf_len(b)`, `buf_get_u8(b, i)`, `buf_set_u8(b, i, v)`, `buf_get_i64(b, off)`, `buf_set_i64(b, off, v)`
- `[unsafe]` pointers & manual free: `buf_ptr(b) -> u64`, `ptr_offset(addr, off) -> u64`, `ptr_read_u8(addr) -> u64`, `ptr_write_u8(addr, v)`, `ptr_read_i64(addr) -> i64`, `ptr_write_i64(addr, v)`, `mem_copy(dst, src, len)`, `mem_free(addr)`

## Variables & Control Flow {#variables} {#syntax}

```rust
fn sum_even(limit: i64) -> i64 [pure] {
    let mut acc = 0
    for i in 0..limit {
        if i % 2 != 0 {
            continue
        }
        acc = acc + i
    }
    acc
}
```

## Collections & Hybrid Memory {#memory}

```rust
fn demo_collections() -> i64 [pure] {
    let xs = [10, 20]
    list_push(xs, 30)
    let m: Map<str, i64> = map_new()
    map_set(m, "sum", xs[0] + xs[1] + xs[2])
    let r = rc_new(42)
    let arena = arena_new(64)
    let buf = arena_alloc(arena, 16)
    buf_set_i64(buf, 0, rc_get(r))
    buf_get_i64(buf, 0) + list_len(xs)
}

test "collections and arena work" {
    assert demo_collections() == 45
}
```

## Option, Result & `?` Propagation {#option-result}

```rust
fn safe_div(a: i64, b: i64) -> Result<i64, str> [pure] {
    if b == 0 {
        return err("division_by_zero")
    }
    ok(a / b)
}

fn double_div(a: i64, b: i64) -> Result<i64, str> [pure] {
    let q = safe_div(a, b)?
    ok(q * 2)
}
```

## Structs, Enums & Exhaustive `match` {#match}

```rust
enum Shape {
    Circle(f64),
    Rect(f64, f64),
}

fn area(s: Shape) -> f64 [pure] {
    match s {
        Shape::Circle(r) => 3.14159265 * r * r,
        Shape::Rect(w, h) => w * h,
    }
}
```

## Contracts & Inline Tests {#contracts} {#tests}

Contracts (`requires` / `ensures`) MUST be `[pure]` boolean expressions and are verified on every call and return path, and can be fuzzed automatically with `ia fuzz` / `ia test --fuzz`:

```rust
pub fn withdraw(balance: u64, amount: u64) -> Result<u64, str> [pure]
    requires(amount > 0)
    ensures(res => match res {
        ok(next) => next == balance - amount,
        err(_) => amount > balance,
    })
{
    if amount > balance {
        return err("insufficient_funds")
    }
    ok(balance - amount)
}

test "withdraw rejects overdraft" {
    assert withdraw(100, 250) == err("insufficient_funds")
    assert withdraw(100, 40) == ok(60)
}
```

## Generics, Traits, Closures, f-Strings & C FFI {#traits}

```rust
extern "C" fn sqrt(x: f64) -> f64 [unsafe]

trait Show {
    fn show(self) -> str [pure]
    fn bracketed(self) -> str [pure] {
        f"<{self.show()}>"
    }
}

struct Boxed<T> {
    val: T,
}

impl Show for Boxed<i64> {
    fn show(self) -> str [pure] {
        f"{self.val}"
    }
}

fn describe<T: Show>(item: T) -> str [pure] {
    item.bracketed()
}

fn sum_positive_scaled(xs: List<i64>, factor: i64) -> i64 [pure] {
    let pos = list_filter(xs, |n: i64| n > 0)
    let scaled = list_map(pos, |n: i64| n * factor)
    list_fold(scaled, 0, |acc: i64, v: i64| acc + v)
}

test "v0.2 generics traits closures and ffi" {
    let b = Boxed<i64> { val: 42 }
    assert describe(b) == "<42>"
    assert sum_positive_scaled([-2, 3, 5], 10) == 80
}
```

## Web Elm/MVU & `@hot_reload` {#web-mvu}

Annotate `struct State` with `@hot_reload` (serializable fields only, `E0402`) and write pure `init`, `update`, and `view` functions (`E0304` enforces `[pure]`):

```rust
@hot_reload
pub struct State {
    count: i64,
}

pub enum Event {
    Inc,
    Reset,
}

pub fn init() -> State [pure] {
    State { count: 0 }
}

pub fn update(state: State, event: Event) -> State [pure] {
    match event {
        Event::Inc => State { count: state.count + 1 },
        Event::Reset => State { count: 0 },
    }
}

pub fn view(state: State) -> Html [pure] {
    div(attr("class", "counter"), [
        h1("Count: " + i64_to_str(state.count)),
        btn("+1", "Inc"),
        btn("Reset", "Reset"),
    ])
}

test "mvu counter updates and renders html" {
    let s1 = update(init(), Event::Inc)
    assert s1.count == 1
    assert html_to_str(view(s1)) == "<div class=\"counter\"><h1>Count: 1</h1><button data-ia-click=\"Inc\">+1</button><button data-ia-click=\"Reset\">Reset</button></div>"
}
```

## CLI & AI Agent Tooling

- `ia new <dir>` — scaffold a multi-file project with `ia.toml`, `src/main.ia`, and `src/math.ia`.
- `ia check --json [path]` — structured diagnostics (`E0001–E0504`) with `expected`, `found`, `in_scope_alternatives`, `suggested_patches`, and `spec_ref`.
- `ia surface <file.ia>` — compact public API outline (strips function bodies to save 5x–10x context tokens).
- `ia test --target both --fuzz 64 --json <file.ia>` — runs all tests + property-based contract fuzzing on BOTH WASM and Cranelift Native.
- `ia fuzz <file.ia> --cases 100 --target both --json` — fuzzes every contracted `[pure]` function and reports reproducible counterexamples.
- `ia dev <app.ia>` — `<20 ms` Hot Reload WebAssembly dev server preserving `@hot_reload` `State` across code edits.
- `ia mcp` — built-in Model Context Protocol server over stdio (`ia_check`, `ia_surface`, `ia_test`, `ia_fuzz`, `ia_run`).
- `ia lsp` — built-in Language Server Protocol server over stdio (diagnostics, quick-fix patches, hover, completion, formatting, symbols, go-to-definition).
- `ia run --target wasm|native <file.ia>` — compiles and executes `main()`.
- `ia build --target wasm|native <file.ia>` — emits `.wasm` module or standalone native executable.
- `ia fmt <file.ia>` — canonical formatter.
