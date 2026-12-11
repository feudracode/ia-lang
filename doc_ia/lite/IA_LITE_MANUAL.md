# IA (`.ia`) v0.5 — Condensed AI Coding Manual (Lite)

> Feed this file to an AI to write valid, idiomatic IA v0.5 code with minimal tokens.

## 1. Core Rules (Memorize These)
1. **No semicolons** (newlines end statements; `{ ... }` delimit blocks; tail expression returns value).
2. **No `null`/`undefined`** — use `Option<T>` (`some(v)` / `none`) and `Result<T, E>` (`ok(v)` / `err(e)`).
3. **Immutable by default** — use `let mut x = ...` to reassign. Outer variables captured by closures are read-only.
4. **Explicit signatures, local inference** — function params/return types are typed; `let x = ...` infers locally.
5. **Explicit effects** — omitting `[...]` defaults to `[pure]`. Side effects MUST be declared: `[io]`, `[fs]`, `[net]`, `[unsafe]`. Callee effects must be a subset of caller effects (`E_callee ⊆ E_caller`).
6. **Exhaustive `match`** — every `bool`, `Option`, `Result`, and `enum` variant must be covered (or `_ => ...`).
7. **Automatic memory** — non-escaping strings, f-strings, structs, lists, and maps are auto-freed at scope exit.
8. **Prefer receiver methods** (`s.trim().split(",")`, `xs.push(v)`, `xs.map(f)`, `opt.unwrap_or(d)`) over `str_*`/`list_*` free functions.

## 2. Keywords (33 + `_` wildcard) & Operators
Keywords: `fn` `let` `mut` `type` `struct` `enum` `trait` `impl` `extern` `pub` `use` `if` `else` `match` `for` `in` `while` `return` `break` `continue` `true` `false` `ok` `err` `some` `none` `requires` `ensures` `test` `assert` `async` `await` `dyn` (plus `_` wildcard).

Operators: `+ - * / %` · `== != < <= > >=` · `&& || !` · `& | ^ << >>` · `..` (exclusive) `..=` (inclusive) · `?` (propagate `Result`/`Option`) · `->` `=>` `::`
Comments: `// line` and nestable `/* block */`. Optional `#!/usr/bin/env ia` shebang on line 1.
Strings: `"..."` (escapes `\n \r \t \\ \" \0`) and f-strings `f"val={expr}"` (`{{`/`}}` for literal braces; format specs `:.2f`, `:x`, `:X`, `:b`, `:d`, `:04`, `:<8`, `:>8`, `:^8`). Concat: `a + b`. Slice: `s[start..end]`.

## 3. Types
- **Primitives**: `i64` (aliases `int`, `i8`, `i16`, `i32`), `u64` (aliases `u8`, `u16`, `u32`), `f64` (aliases `float`, `f32`), `bool`, `str`, `Html`, `unit` (`()`).
- **Compound**: `struct S { a: i64, b: str }`, `enum E { A, B(i64, str) }`, `type Alias = T`, tuples `(A, B)` (`t.0`, `let (a, b) = t`), fixed arrays `[T; N]` (`[0; 4]`, `[1, 2]`), slices `[T]`, functions `fn(A) -> B [pure]`.
- **Built-in generics/handles**: `Option<T>`, `Result<T, E>`, `List<T>`, `Set<T>`, `Map<K, V>`, `Rc<T>`, `Arena`, `Buffer`, `Channel<T>`, `Task<T>`, `Future<T>`, `dyn Trait`.
- **Default & Named Arguments**: `fn connect(host: str, port: i64 = 8080) -> str [pure] { ... }` called as `connect("localhost")` or `connect(port: 443, host: "ia.dev")`. Non-default params must precede defaults (`E0106`).
- **Send Check (`E0405`)**: `spawn(|| ...)` rejects captures of non-thread-safe `Rc<T>` or `Arena`.

## 4. Syntax Quick Patterns

```rust
// Functions, effects, contracts, `?`, tests
pub fn safe_div(a: i64, b: i64) -> Result<i64, str> [pure]
    ensures(r => match r { ok(_) => b != 0, err(_) => b == 0 })
{
    if b == 0 { return err("div_zero") }
    ok(a / b)
}

fn calc(a: i64, b: i64) -> Result<i64, str> [pure] {
    let q = safe_div(a, b)?
    ok(q * 2)
}

// Loops, ranges, if let, while let, match (or-patterns, range patterns, guards, struct patterns)
fn loops_and_match(opt: Option<i64>, ch: Channel<i64>) -> i64 [pure] {
    let mut sum = 0
    for i in 0..=4 { sum = sum + i }      // 0+1+2+3+4 = 10
    for _ in 0..3 { sum = sum + 1 }       // repeat 3 times
    if let some(v) = opt { sum = sum + v }
    while let some(x) = ch.try_recv() { sum = sum + x }
    match sum {
        0 | 1 => 0,
        2..=20 if sum % 2 == 0 => sum,
        _ => -1,
    }
}

// Generics, traits, associated types, dyn Trait, Drop, @derive
@derive(Show, Json) // generates .to_str(), .to_json(), User::from_json(raw)
pub struct User { name: str, age: i64 }

trait Area { fn area(self) -> i64 [pure] }
struct Sq { s: i64 }
impl Area for Sq { fn area(self) -> i64 [pure] { self.s * self.s } }

fn total(items: List<dyn Area>) -> i64 [pure] {
    items.map(|x: dyn Area| x.area()).fold(0, |a: i64, b: i64| a + b)
}

// Async / Await
async fn double(x: i64) -> i64 [pure] { x * 2 }
async fn run_async() -> i64 [pure] {
    await yield_now()
    let (a, b) = async_join(double(10), double(11))
    a + b
}
// Sync entry calls: block_on(run_async())

// Struct C layout & FFI
@repr(C)
struct Vec2 { x: f64, y: f64 }
// size_of::<Vec2>() == 16, align_of::<Vec2>() == 8
extern "C" fn sqrt(x: f64) -> f64 [unsafe]

test "quick check" {
    assert block_on(run_async()) == 42
    assert calc(21, 1) == ok(42)
}
```

## 5. Receiver Methods (Preferred, `[pure]`)
- **`str`**: `.len()`, `.is_empty()`, `.trim()`, `.to_upper()`, `.to_lower()`, `.contains(sub)`, `.starts_with(p)`, `.ends_with(s)`, `.split(sep) -> List<str>`, `.replace(from, to)`, `.slice(start, end)`, `.index_of(sub) -> Option<i64>`, `.repeat(n)`, `.char_at(i) -> Option<i64>` *(byte!)*, `.chars_len()`, `.chars() -> List<str>`, `.graphemes_len()`, `.graphemes() -> List<str>`, `.slice_chars(s, e)`, `.parse_i64() -> Result<i64, str>`, `.parse_f64() -> Result<f64, str>`, `.regex_match(pat) -> bool`, `.regex_find(pat) -> Option<str>`, `.regex_replace(pat, rep) -> str`.
- **`List<T>`**: `.len()`, `.is_empty()`, `.push(v)`, `.pop() -> Option<T>`, `.get(i) -> Option<T>`, `.set(i, v)`, `.contains(v) -> bool`, `.reverse() -> List<T>`, `.slice(s, e) -> List<T>`, `.as_slice() -> [T]`, `.join(sep) -> str` *(for `List<str>`)*, `.sort()`, `.sort_by(|a, b| a - b)`, `.dedup()`, `.take(n)`, `.skip(n)`, `.zip(other)`, `.enumerate()`, `.sum()`, `.map(f)`, `.filter(p)`, `.fold(init, f)`, `.find(p) -> Option<T>`, `.any(p) -> bool`, `.all(p) -> bool`. Indexing: `xs[i]`, `xs[i] = v`, `for x in xs`.
- **`Set<T>`**: create `let s: Set<i64> = set_new()`. Methods: `.len()`, `.is_empty()`, `.insert(v) -> bool`, `.remove(v) -> bool`, `.contains(v) -> bool`, `.to_list() -> List<T>`, `.union(other)`, `.intersect(other)`.
- **`Map<K, V>`**: create with `let m: Map<str, i64> = map_new()`. Methods: `.len()`, `.is_empty()`, `.set(k, v)`, `.get(k) -> Option<V>`, `.has(k) -> bool`, `.remove(k) -> Option<V>`, `.keys() -> List<K>`.
- **`Option<T>`**: `.is_some()`, `.is_none()`, `.unwrap()`, `.unwrap_or(d)`, `.map(f)`, `.and_then(f)`.
- **`Result<T, E>`**: `.is_ok()`, `.is_err()`, `.unwrap()`, `.unwrap_or(d)`, `.map(f)`.
- **`[T; N]` / `[T]`**: `.len()`, `.is_empty()`, `.get(i) -> Option<T>`, `.slice(s, e) -> [T]`, `.as_slice() -> [T]` *(arrays)*, `.to_list() -> List<T>` *(slices)*, `arr[i]`, `arr[s..e]`.
- **`Channel<T>`**: create `let ch: Channel<i64> = chan_new()`. Methods: `.send(v) -> bool`, `.recv() -> Option<T>`, `.try_recv() -> Option<T>`, `.len()`, `.close()`, `.is_closed()`.
- **`Task<T>`**: `let t = spawn(|| expr)`. Methods: `.join() -> T`, `.is_done() -> bool`.

## 6. Essential Stdlib Functions
- **`[pure]` Conversions & Math**: `abs(i64)`, `min(a, b)`, `max(a, b)`, `math_abs/sqrt/floor/ceil/round/sin/cos/tan/pow/log/exp/min/max/clamp/pi/e`, `i64_to_f64`, `f64_to_i64`, `i64_to_str`, `u64_to_str`, `f64_to_str`, `bool_to_str`, `str_char_nth(s, idx) -> Option<str>`, `size_of::<T>()`, `align_of::<T>()`.
- **`[pure]` Encoding & Compression**: `base64_encode(s)`, `base64_decode(s) -> Result<str, str>`, `hex_encode(s)`, `hex_decode(s) -> Result<str, str>`, `gzip_compress(s) -> Result<Buffer, str>`, `gzip_decompress(b) -> Result<str, str>`.
- **`[pure]` Regex / URL / Dates**: `regex_is_match(pat, txt)`, `regex_find(pat, txt)`, `regex_find_all(pat, txt)`, `regex_replace(pat, txt, rep)` · `url_encode(s)`, `url_decode(s)`, `url_query_get(url, k)` · `date_format_iso(ms, tz_min)`, `date_parse_iso(iso) -> Result<i64, str>`, `date_from_ymd_hms(y,m,d,h,mi,s,tz_min)`, `date_parts(ms, tz_min) -> (y,m,d,h,mi,s)`, `date_weekday(ms, tz_min)` *(0=Mon..6=Sun)*, `date_add_days(ms, days)`.
- **`[pure]` JSON & Crypto**: `json_escape`, `json_is_valid`, `json_get_str/i64/f64/bool/raw(raw, key) -> Result<..., str>`, `json_array_items(raw) -> Result<List<str>, str>` · `hash_sha256(s)`, `hash_fnv64(s)`, `rand_next(seed)`.
- **`[pure]` Async & Memory**: `yield_now() -> Future<()>`, `block_on(fut) -> T`, `async_join(f1, f2) -> (A, B)` · `rc_new/clone/get/count/drop`, `arena_new/alloc/used/cap/reset/free`, `buf_new/len/get_u8/set_u8/get_i64/set_i64/free`, `heap_live_allocs()`, `heap_live_bytes()`.
- **`[io]`**: `print(v)`, `println(v)`, `stdin_read_line() -> Result<str, str>`, `cmd_run(prog, args) -> Result<(i64, str, str), str>`, `env_get(k) -> Option<str>`, `args_len()`, `args_get(i) -> Option<str>`, `clock_ms()`, `time_now_ms()`, `time_local_offset_min()`, `sleep_ms(ms)`, `storage_set(k, v)`, `storage_get(k)`, `storage_remove(k)`.
- **`[fs]`**: `fs_read(p)`, `fs_write(p, s)`, `fs_exists(p)`, `fs_remove(p)`, `fs_list_dir(p)`, `fs_mkdir(p)`, `fs_walk_dir(p)`, `fs_is_dir(p)` · SQLite: `db_open(path_or_memory) -> Result<i64, str>`, `db_exec(db, sql)`, `db_exec_params(db, sql, params)`, `db_query(db, sql) -> Result<str, str>` *(JSON array)*, `db_query_params(db, sql, params)`, `db_close(db)`.
- **`[net]`**: `net_http_get(url)`, `net_http_post/put/patch(url, body, ct)`, `net_http_delete(url)`, `net_http_request(method, url, headers_nl, body)` *(supports `http://` & `https://`)* · Server: `http_listen(addr)`, `http_local_port(srv)`, `http_accept(srv)`, `http_try_accept(srv) -> Option<i64>`, `http_req_method/path/body/query(req)`, `http_req_header(req, name)`, `http_req_query_param(req, k)`, `http_respond(req, status, ct, body)`, `http_respond_headers(req, status, hdrs_nl, body)`, `http_close(srv)` · WebSocket: `ws_connect(url)`, `ws_send(ws, msg)`, `ws_recv(ws)`, `ws_close(ws)`, `http_upgrade_ws(req)`.
- **`[unsafe]`**: `buf_ptr(b)`, `ptr_offset(p, off)`, `ptr_read_u8/i64(p)`, `ptr_write_u8/i64(p, v)`, `mem_copy(dst, src, len)`, `mem_free(p)`.

## 7. Web Elm/MVU Apps (`@hot_reload`)
Define `@hot_reload pub struct State { ... }` (serializable fields only), `pub enum Event { ... }`, and `[pure]` functions `init() -> State`, `update(state: State, ev: Event) -> State`, `view(state: State) -> Html`.
HTML DSL (`[pure]`): `text(s)`, `el(tag, attrs, children)`, `div(attrs, children)`, `span(attrs, children)`, `h1(s)`, `p(s)`, `btn(label, action)`, `btn_attrs(attrs, label, action)`, `input(attrs, val, action)`, `on_click(act)`, `on_input(act)`, `on_submit(act)`, `attr(k, v)`, `attrs_join(List<str>)`, `html_to_str(h)`.
Action format: `"Variant"` or `"Variant:arg"` or `"Variant:a,b"`.

## 8. Modules & CLI
Modules: `use math::{add, Pair}` or `use math` (`math::add(...)`). Only `pub` items can be imported. Manifest: `ia.toml` (`[package]`, `[dependencies]` with `{ path = "..." }` or `{ git = "...", version = "^1.0" }`).
CLI: `ia check --json`, `ia fix`, `ia fmt`, `ia run --target native|wasm`, `ia test --target both --fuzz 64`, `ia verify [--z3]`, `ia wit`, `ia build --target native|wasm [--debug]`, `ia dev <app.ia>`, `ia repl`, `ia install`, `ia package --format macos-dmg|macos-app|linux-deb|linux-app-image|linux-tar|windows-zip`, `ia install-assoc`, `ia self-install`.

## 9. Top AI Pitfalls (Avoid These!)
1. **`.char_at(i)` returns `Option<i64>` (byte value)**, NOT `str`. Use `str_char_nth(s, i)` or `s.chars()` for Unicode characters.
2. **No `null`/`function`/`def`** — use `none`, `fn`.
3. **Never forget `[io]`/`[fs]`/`[net]`/`[unsafe]`** — contracts (`requires`/`ensures`) and MVU `init`/`update`/`view` MUST stay `[pure]`.
4. **No mutating captured closure variables** (`E0205`) — return values or use `List`/`Map`/`Channel`.
5. **No `..` in struct patterns** — just omit fields you don't bind: `Point { x } => ...`.
6. **Empty collections need a type annotation**: `let xs: List<i64> = []`, `let m: Map<str, i64> = map_new()`, `let ch: Channel<i64> = chan_new()`.
7. **`size_of::<T>()` and `align_of::<T>()`** require turbofish `::<T>()`.
8. **`extern "C"` functions MUST declare `[unsafe]`** (`E0305`).
9. **String interpolation**: prefix with `f"..."` — plain `"..."` does NOT interpolate `{x}`.
10. **Keep `.method()` chains on one line** (newlines end statements; do NOT put `.map(...)` on a new line) and give explicit closure param types like `|x: i64| x + 1`.
