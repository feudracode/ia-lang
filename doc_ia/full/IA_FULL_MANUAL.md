# IA (`.ia`) v0.5 — Complete AI Coding Manual (Full)

> **Single-file exhaustive coding reference for AI assistants.**
> Feed this entire file to an LLM so it knows every syntax rule, type, receiver method, stdlib API, effect, contract, `async`/`await`, `dyn Trait`, `@repr(C)`/FFI, SQLite, HTTP/TLS/WebSockets, regex, dates, `Set<T>`, Base64/Hex/Gzip, `math_*`, Elm/MVU web UI, WIT/CLI/packaging command, diagnostic code, and pitfall in IA v0.5.
>
> Looking for a low-token condensed manual instead? See [`doc_ia/lite/IA_LITE_MANUAL.md`](../lite/IA_LITE_MANUAL.md).

## Table of Contents
1. [Chapter 1: Lexical Structure, Syntax, Types & Control Flow](#chapter-1-lexical-structure-syntax-types--control-flow)
2. [Chapter 2: Functions, Effects, Closures, Contracts & Tests](#chapter-2-functions-effects-closures-contracts--tests)
3. [Chapter 3: Generics, Traits, `dyn Trait`, Memory Model & C FFI](#chapter-3-generics-traits-dyn-trait-memory-model--c-ffi)
4. [Chapter 4: Async/Await, Concurrency, Filesystem, SQLite, HTTP/TLS, WebSockets & Host I/O](#chapter-4-asyncawait-concurrency-filesystem-sqlite-httptls-websockets--host-io)
5. [Chapter 5: Exhaustive Receiver Methods & Standard Library Reference](#chapter-5-exhaustive-receiver-methods--standard-library-reference)
6. [Chapter 6: Elm/MVU Web Apps, Modules, CLI, Error Codes & Idiomatic Recipes](#chapter-6-elmmvu-web-apps-modules-cli-error-codes--idiomatic-recipes)

---


---

# Chapter 1: Lexical Structure, Syntax, Types & Control Flow

> Part of the IA (`.ia`) v0.4 Full Coding Manual.

---

## 1.1 Source Files, Encoding, Shebang & Comments

- **File extension**: `.ia`, encoded as **UTF-8**.
- **Optional Unix shebang**: If line 1 begins with `#!`, the entire first line is ignored:
  ```rust
  #!/usr/bin/env ia
  pub fn main() [io] {
      println("hello")
  }
  ```
- **Line comments**: `// comment to end of line`.
- **Block comments**: `/* ... */` — **nestable**:
  ```rust
  /* outer /* inner */ still commented */
  ```
- **Semicolons**: Optional and unnecessary. Newlines terminate statements. Multiple statements on one line may be separated by `;`, e.g. `let a = 1; let b = 2`. Canonical formatting (`ia fmt`) removes unnecessary semicolons.

---

## 1.2 Reserved Keywords (All 33)

Every keyword is reserved and cannot be used as an identifier:

| Category | Keywords |
| :--- | :--- |
| Declarations | `fn` `let` `mut` `type` `struct` `enum` `trait` `impl` `extern` `pub` `use` `test` |
| Control Flow | `if` `else` `match` `for` `in` `while` `return` `break` `continue` `assert` |
| Async & Dynamic Dispatch | `async` `await` `dyn` |
| Contracts | `requires` `ensures` |
| Literals & Constructors | `true` `false` `ok` `err` `some` `none` |

- `self` and `Self` are contextual receiver / enclosing-type identifiers inside `trait` and `impl` blocks.
- **Do NOT write** `function`, `def`, `func`, `null`, `nil`, `None`, `undefined`, `var`, `const` — IA uses `fn`, `none`, and `let` / `let mut`.

---

## 1.3 Literals & String Interpolation

### Integers
- Decimal: `0`, `42`, `1_000_000` (underscores allowed for readability).
- Hexadecimal: `0x0`, `0xff`, `0xDEAD_BEEF` (case-insensitive `0x`/`0X`).
- Default inferred integer type is `i64`. When assigned to a `u64` annotation/parameter/field (e.g. `let x: u64 = 10`), the literal adopts `u64`.
- Negative integers use unary `-`: `-42`.

### Floating-Point
- Standard decimal float: `0.0`, `3.14159265`, `1_000.25`.
- Type is `f64`. Always include a fractional digit after `.` (write `1.0`, not `1.`).

### Booleans
- `true`, `false` (type `bool`).

### Strings (`"..."`)
- Double-quoted UTF-8 strings. Supported escape sequences:
  - `\n` (newline), `\r` (carriage return), `\t` (tab), `\\` (backslash), `\"` (double quote), `\0` (NUL byte).
- Unknown escape sequences trigger lexer error `E0003`.
- Plain `"..."` strings do **NOT** interpolate `{expr}`.

### Format Strings (`f"..."`)
- Prefix with `f` for string interpolation:
  ```rust
  let name = "Ada"
  let score = 98
  let msg = f"Player {name} scored {score + 2}!"
  ```
- Any expression returning `str`, `i64`, `u64`, `f64`, `bool`, or `Html` can be interpolated directly inside `{...}`.
- Literal braces inside `f"..."` are escaped by doubling: `f"{{key: {val}}}"` produces `"{key: 42}"`.
- String concatenation also works with `+`: `"hello, " + name`.

---

## 1.4 Operators & Precedence (Highest to Lowest)

| Precedence | Operators | Description |
| :---: | :--- | :--- |
| 1 (highest) | `()` `[]` `.` `::` `?` | Call, index/slice, field/method access, path, try-propagation |
| 2 | `-` `!` `await` | Unary negation (`i64`/`f64`), logical NOT (`bool`), await future |
| 3 | `*` `/` `%` | Multiply, divide, remainder |
| 4 | `+` `-` | Add (also string concat `str + str`), subtract |
| 5 | `<<` `>>` | Bitwise shift left / right |
| 6 | `&` | Bitwise AND |
| 7 | `^` | Bitwise XOR |
| 8 | `\|` | Bitwise OR |
| 9 | `..` `..=` | Exclusive range (`a..b`) / inclusive range (`a..=b`) |
| 10 | `==` `!=` `<` `<=` `>` `>=` | Equality (structural on structs/enums/tuples/Option/Result/List/str) & ordering |
| 11 | `&&` | Short-circuit logical AND |
| 12 (lowest) | `\|\|` | Short-circuit logical OR |

Notes:
- Assignment `=` is a **statement**, not an expression (`x = x + 1`). There are no compound assignment operators (`+=`, `-=`) — write `x = x + 1`.
- No implicit numeric coercions: convert explicitly with `i64_to_f64(x)` / `f64_to_i64(x)`.
- Division or modulo by zero traps at runtime (and is checked statically by `ia verify` when possible).
- Structural equality `==` and `!=` work across primitives, `str`, `struct`, `enum`, `Option<T>`, `Result<T, E>`, tuples, and `List<T>`.

---

## 1.5 Complete Type System

### Primitive & Built-in Value Types
| Type | Aliases | Notes |
| :--- | :--- | :--- |
| `i64` | `int`, `i8`, `i16`, `i32` | 64-bit signed integer in normal code; narrow widths (`i8`/`i16`/`i32`) take exact C byte size inside `@repr(C)` / `@repr(packed)` structs. |
| `u64` | `u8`, `u16`, `u32` | 64-bit unsigned integer; exact C widths in `@repr(C)` / `@repr(packed)`. |
| `f64` | `float`, `f32` | IEEE-754 floating point; `f32` is 4 bytes in `@repr(C)` / `@repr(packed)`. |
| `bool` | — | `true` / `false` (1 byte in `@repr(C)`). |
| `str` | — | Immutable UTF-8 string (auto-freed when non-escaping). |
| `Html` | — | Distinct XSS-safe HTML value type for Elm/MVU views. |
| `unit` | `()` | Empty / void type. Omitting `-> Type` on a function means `-> unit`. |

### Compound & Collection Types
| Syntax | Description | Example |
| :--- | :--- | :--- |
| `struct Name { f: T, ... }` | Named record | `struct Point { x: f64, y: f64 }` |
| `enum Name { A, B(T1, T2) }` | Tagged union (ADT) | `enum Msg { Quit, Move(i64, i64) }` |
| `(T1, T2, ...)` | Tuple | `let p: (str, i64) = ("ok", 1); p.0` |
| `[T; N]` | Fixed-size array (const length `N`) | `let a: [i64; 4] = [0; 4]` or `[1, 2, 3, 4]` |
| `[T]` | Slice view (`ptr + len`) | `let s: [i64] = a.as_slice()` or `a[1..3]` |
| `Option<T>` | Optional value (`some(v)` / `none`) | `let x: Option<i64> = some(5)` |
| `Result<T, E>` | Fallible value (`ok(v)` / `err(e)`) | `let r: Result<i64, str> = ok(1)` |
| `List<T>` | Growable dynamic array | `let xs: List<i64> = [1, 2, 3]` |
| `Map<K, V>` | Insertion-ordered key-value map | `let m: Map<str, i64> = map_new()` |
| `fn(A, B) -> R [eff]` | Function / closure type | `let f: fn(i64) -> i64 [pure] = \|x: i64\| x + 1` |
| `dyn Trait` | Trait object (dynamic dispatch fat pointer) | `let shapes: List<dyn Shape> = [...]` |
| `type Name = Existing` | Type alias | `type UserId = u64` |

### Memory, Concurrency & Async Handle Types
- `Rc<T>` — Deterministic reference-counted handle (`rc_new`, `rc_clone`, `rc_get`, `rc_count`, `rc_drop`).
- `Arena` — Zero-GC bump allocator slab (`arena_new`, `arena_alloc`, `arena_reset`, `arena_free`).
- `Buffer` — Bounds-checked byte buffer (`buf_new`, `buf_len`, `buf_get_u8`, `buf_set_u8`, `buf_get_i64`, `buf_set_i64`, `buf_free`).
- `Channel<T>` — Typed FIFO concurrent channel (`chan_new`, `.send`, `.recv`, `.try_recv`, `.close`).
- `Task<T>` — Spawned concurrent task handle (`spawn`, `.join`, `.is_done`).
- `Future<T>` — Asynchronous state-machine handle returned by `async fn` (`await`, `block_on`, `async_join`).

---

## 1.6 Variables, Mutability & Destructuring

```rust
let x = 10                  // immutable, inferred i64
let y: f64 = 2.5            // explicit annotation
let mut count = 0           // mutable
count = count + 1           // ok (assigning to immutable `x` is E0205)

// Tuple destructuring
let pair = ("alice", 42)
let (name, score) = pair
let mut (a, b) = (1, 2)
a = a + 10
let (_, second) = pair      // discard element with `_`

// Chained tuple indexing
let nested = ((10, 20), 30)
let v = nested.0.1          // 20
```

- Empty collections require a type annotation (either on the `let` binding or via expected return/param type):
  ```rust
  let mut xs: List<i64> = []
  let m: Map<str, i64> = map_new()
  let ch: Channel<str> = chan_new()
  ```
- Fixed arrays vs `List<T>`:
  ```rust
  let list = [1, 2, 3]             // defaults to List<i64>
  let arr: [i64; 3] = [1, 2, 3]    // fixed-size array [i64; 3]
  let zeros = [0; 8]               // repeat literal: [i64; 8] filled with 0
  let sub: [i64] = arr[1..3]       // slice [i64] of elements at indices 1, 2
  let full: [i64] = arr.as_slice() // full slice view
  ```

---

## 1.7 Structs & Enums

### Structs
```rust
pub struct User {
    id: u64,
    name: str,
    active: bool,
}

fn demo() -> User [pure] {
    // All fields must be specified (missing field is E0208)
    let mut u = User { id: 1, name: "Ada", active: true }
    u.active = false  // field mutation allowed when binding `u` is `mut`
    u
}
```

### Enums (Algebraic Data Types)
```rust
pub enum Event {
    Quit,
    Click(i64, i64),
    Input(str),
}

fn make_event() -> Event [pure] {
    Event::Click(10, 20)
}
```
Enum variants are always qualified as `EnumName::Variant` (except built-in `Option`/`Result` constructors which are lowercase keywords: `some(v)`, `none`, `ok(v)`, `err(e)`).

---

## 1.8 Control Flow

### Blocks & Tail Expressions
Every `{ ... }` block evaluates to its final expression (if present), or `unit` otherwise:
```rust
let grade = {
    let base = 80
    base + 15
}
```

### `if` / `else if` / `else` (Expression or Statement)
```rust
let sign = if x > 0 {
    1
} else if x < 0 {
    -1
} else {
    0
}
```
When used as a value-producing expression, both `then` and `else` branches must yield compatible types.

### `if let`
Destructures a single pattern (works with `some(v)`, `ok(v)`, `err(e)`, enum variants, tuples, structs):
```rust
let label = if let some(v) = opt {
    f"found {v}"
} else {
    "missing"
}

if let ok(n) = "42".parse_i64() {
    println(n)
}
```

### `while` and `while let`
```rust
let mut i = 0
while i < 5 {
    i = i + 1
}

// Drain a channel or list with `while let`
while let some(item) = xs.pop() {
    total = total + item
}
```

### `for` Loops
`for` iterates over:
1. Exclusive integer range `start..end` (`start <= i < end`)
2. Inclusive integer range `start..=end` (`start <= i <= end`)
3. `List<T>` (`for elem in xs`)
4. Fixed array `[T; N]` (`for elem in arr`)
5. Slice `[T]` (`for elem in slice`)
6. Wildcard discard `for _ in 0..n`

```rust
let mut sum = 0
for i in 0..5 { sum = sum + i }      // 0 + 1 + 2 + 3 + 4 = 10
for i in 1..=4 { sum = sum + i }     // + 1 + 2 + 3 + 4 = 20
for _ in 0..3 { sum = sum + 1 }      // repeat 3 times
for x in [10, 20, 30] { sum = sum + x }
```
`break` exits the innermost loop; `continue` skips to the next iteration (outside a loop is `E0207`).

### Exhaustive `match`
`match` is an expression (and statement). The compiler statically requires exhaustiveness (`E0401`) for `bool`, `Option<T>`, `Result<T, E>`, and every user `enum` (integers and strings require a `_` or binding fallback arm).

All supported pattern forms:
- **Wildcard**: `_ => ...`
- **Variable binding**: `x => ...`
- **Literals**: `0 => ...`, `-1 => ...`, `true => ...`, `"ping" => ...`
- **Range patterns** (integers, signed or unsigned): `0..10 => ...` (exclusive), `1..=5 => ...` (inclusive), `-10..=-1 => ...`
- **Or-patterns** (`|`, optional leading `|`): `1 | 2 | 3 => ...`, `Color::Red | Color::Blue => ...`
- **Option & Result**: `some(v) => ...`, `none => ...`, `ok(v) => ...`, `err(e) => ...`
- **Enum variants**: `Shape::Circle(r) => ...`, `Shape::Rect(w, h) => ...`
- **Tuples**: `(0, y) => ...`, `(a, b) => ...`
- **Structs**: `Point { x: px, y: py } => ...`, shorthand `Point { x, y } => ...`, or partial fields `Point { x } => ...` (**do NOT write `..`** — simply omit fields you do not bind!)
- **Match guards**: `n if n > 100 => ...` (arms with guards do not satisfy exhaustiveness on their own, so include an unguarded fallback).

```rust
struct Point { x: i64, y: i64 }

fn classify(p: Point, code: i64) -> str [pure] {
    let bucket = match code {
        -100..=-1 => "neg",
        0 | 1 => "tiny",
        2..=10 => "small",
        n if n > 1000 => "huge",
        _ => "medium",
    }
    match p {
        Point { x: 0, y: 0 } => f"origin:{bucket}",
        Point { x } if x < 0 => f"left:{bucket}",
        Point { x, y } => f"({x},{y}):{bucket}",
    }
}
```

---

# Chapter 2: Functions, Effects, Closures, Contracts & Tests

> Part of the IA (`.ia`) v0.4 Full Coding Manual.

---

## 2.1 Function Declarations & Visibility

```rust
// Private by default; omitting `[...]` means `[pure]`; omitting `-> T` means `-> unit`.
fn helper(x: i64) -> i64 {
    x * 2
}

// Public function with explicit effect set
pub fn greet(name: str) [io] {
    println(f"Hello, {name}!")
}

// Multiple effects separated by commas
pub fn sync_file(url: str, path: str) -> Result<(), str> [net, fs] {
    let body = net_http_get(url)?
    fs_write(path, body)
}
```

- Parameter types and non-unit return types are always explicitly annotated.
- Mark functions/structs/enums/traits/type aliases `pub` to export them from a module (or to expose `main`, `init`, `update`, `view` entrypoints).
- Early return uses `return expr` (or `return` for `unit`). The tail expression of a function body is returned implicitly.

---

## 2.2 The Static Effect System

Every function carries a statically checked effect set `[e1, e2, ...]`:

| Effect | Grants Permission For |
| :--- | :--- |
| `pure` | Default when omitted. Referentially transparent logic, collections, `Rc`, `Arena`, `Buffer`, `Channel`, `Task`, `Future`, regex, JSON, dates, crypto, HTML DSL. |
| `io` | Console (`print`, `println`), CLI args (`args_len`, `args_get`), env (`env_get`), clock/sleep (`clock_ms`, `time_now_ms`, `time_local_offset_min`, `sleep_ms`), key-value storage (`storage_set`, `storage_get`, `storage_remove`). |
| `fs` | Filesystem (`fs_read`, `fs_write`, `fs_exists`, `fs_remove`, `fs_list_dir`) and SQLite (`db_open`, `db_exec`, `db_exec_params`, `db_query`, `db_query_params`, `db_close`). |
| `net` | HTTP/HTTPS client (`net_http_*`), HTTP/1.1 server (`http_*`), WebSockets (`ws_*`, `http_upgrade_ws`). |
| `unsafe` | Raw pointers & unchecked memory (`buf_ptr`, `ptr_offset`, `ptr_read_*`, `ptr_write_*`, `mem_copy`, `mem_free`) and all `extern "C"` FFI calls. |

### Effect Inclusion Rule
Caller `f` with effects `E(f)` can call callee `g` with effects `E(g)` **if and only if** `E(g) ⊆ E(f)`.
- Violating this emits `E0302` with an automatic `suggested_patch` that adds the missing effect(s) to `f`'s signature (`ia fix` can apply it automatically).
- Special strict purity rules:
  - All `requires(...)` and `ensures(...)` expressions MUST be `[pure]` (`E0303`).
  - Elm/MVU `init`, `update`, `view`, and any `@hot_reload` function MUST be `[pure]` (`E0304`).
  - All `extern "C"` declarations MUST include `[unsafe]` (`E0305`).

---

## 2.3 Closures & First-Class Functions

### Function Types
```rust
fn apply_twice(x: i64, f: fn(i64) -> i64 [pure]) -> i64 [pure] {
    f(f(x))
}

fn inc(n: i64) -> i64 [pure] { n + 1 }

test "named function value" {
    assert apply_twice(5, inc) == 7
}
```

### Closure Syntax
- Zero parameters: `|| expr` or `|| { ... }`
- Typed parameters (recommended, always unambiguous): `|x: i64| x * 2`, `|a: i64, b: i64| a + b`
- Inferred parameters (when contextual type is known, e.g. `xs.map(|x| x + 1)`): `|x| x + 1`
- Discarded parameter: `|_| 42`
- Explicit return type / block body:
  ```rust
  let scale = 10
  let f = |n: i64| -> i64 {
      let doubled = n * 2
      doubled * scale
  }
  ```

### Closure Capture Semantics (Important!)
- Closures capture outer variables **by value (read-only snapshot)**.
- **You CANNOT assign to a captured outer variable inside a closure** (`E0205`). To accumulate or communicate out of a closure:
  - Use `.fold(init, |acc, x| ...)` instead of mutating an outer counter.
  - Or mutate the contents of a captured `List<T>`, `Map<K, V>`, or `Channel<T>` handle (e.g. `out.push(v)`, `ch.send(v)` — the binding itself is not reassigned).
- Closures inherit the effect requirements of what they call; passing an `[io]` closure into a function expecting `fn(T) -> U [pure]` is rejected by effect checking.
- A closure that uses `return expr` must match the closure's return type (bare `return` is only allowed for `unit` closures).

---

## 2.4 Error Propagation with `?`

The postfix `?` operator unwraps `Result<T, E>` or `Option<T>`, returning early on `err(e)` or `none`:

```rust
fn parse_port(raw: str) -> Result<i64, str> [pure] {
    let n = raw.trim().parse_i64()?
    if n < 1 || n > 65535 {
        return err("port out of range")
    }
    ok(n)
}

fn first_upper(xs: List<str>) -> Option<str> [pure] {
    let first = xs.get(0)?
    some(first.to_upper())
}
```

Rules:
- `?` on `Result<T, E>` requires the enclosing function to return `Result<_, E>` with a matching error type `E` (`E0206`).
- `?` on `Option<T>` requires the enclosing function to return `Option<_>` (`E0206`).
- Any `ensures(...)` postconditions on the enclosing function are ALSO checked on early returns triggered by `?`!

---

## 2.5 Design-by-Contract (`requires` & `ensures`)

Attach zero or more `requires` and `ensures` clauses between the function signature/effects and the opening `{`:

```rust
pub fn clamp(x: i64, lo: i64, hi: i64) -> i64 [pure]
    requires(lo <= hi)
    ensures(r => r >= lo && r <= hi)
{
    if x < lo {
        return lo
    }
    if x > hi {
        return hi
    }
    x
}
```

### Contract Rules
1. `requires(bool_expr)` — checked at function entry. Traps if `false`.
2. `ensures(res => bool_expr)` — binds the return value to `res` (any identifier name) and checks on **every** exit path (tail expression, explicit `return`, and `?` early return). Traps if `false`.
   - For `unit`-returning functions, you may also write `ensures(bool_expr)` without a `res =>` binding.
3. Contract expressions MUST be `[pure]` and return `bool` (`E0303` if side effects are called).
4. Contracts are verified in **three complementary ways**:
   - **Runtime**: compiled directly into both WASM and native machine code.
   - **Static Proof (`ia verify`)**: path-sensitive QF_LIA symbolic prover proves `ensures`, division-by-zero safety (`a / b`, `a % b`), and fixed-array bounds (`arr[i]`) at compile time without running code! Outputs `PROVED`, `REFUTED` (with concrete counterexample!), or `UNKNOWN` (optionally handed to Z3 via `--z3` or inspected via `--smt2`).
     - *Note*: `ia verify` analyzes non-generic, non-`async` functions over linear integer/bool expressions; loops are soundly widened to `UNKNOWN` so `ia verify` never gives a false `PROVED`.
   - **Property-Based Fuzzing (`ia fuzz` / `ia test --fuzz N`)**: automatically discovers every `[pure]` function with contracts, synthesizes edge-case & random inputs (using deterministic `--seed`), filters inputs failing `requires`, checks `ensures` across **both WASM and Cranelift Native**, and prints an exact minimal counterexample on failure!

---

## 2.6 Inline Unit Tests & `assert`

Write tests directly in any `.ia` file using `test "description" { ... }`:

```rust
pub fn fact(n: i64) -> i64 [pure]
    requires(n >= 0)
    ensures(r => r >= 1)
{
    if n <= 1 { 1 } else { n * fact(n - 1) }
}

test "factorial computes base and recursive cases" {
    assert fact(0) == 1
    assert fact(5) == 120
    assert fact(6) == 720, "6! must equal 720"
}
```

- `assert cond` or `assert cond, "custom message"` traps if `cond` is `false`.
- `test "..."` blocks may call functions with `[pure]`, `[io]`, `[fs]`, `[net]`, or `[unsafe]` effects.
- `ia test <file.ia>` runs every test on **BOTH** WebAssembly and Cranelift Native and verifies identical output & trap behavior (dual-backend parity).
- In multi-file projects, running `ia test <project_dir>` runs tests from the entry file and local project modules.

---

# Chapter 3: Generics, Traits, `dyn Trait`, Memory Model & C FFI

> Part of the IA (`.ia`) v0.4 Full Coding Manual.

---

## 3.1 Generics & Monomorphization

Structs, enums, functions, and `impl` blocks can declare type parameters `<T, U, ...>`:

```rust
pub struct Pair<A, B> {
    first: A,
    second: B,
}

pub enum Either<L, R> {
    Left(L),
    Right(R),
}

pub fn swap<A, B>(p: Pair<A, B>) -> Pair<B, A> [pure] {
    Pair<B, A> { first: p.second, second: p.first }
}

impl<A, B> Pair<A, B> {
    pub fn get_first(self) -> A [pure] {
        self.first
    }
}

impl Pair<i64, i64> {
    pub fn same(self) -> bool [pure] {
        self.first == self.second
    }
}

test "generic structs, enums, and functions" {
    let p = Pair<i64, str> { first: 7, second: "seven" }
    let q = swap(p)
    assert q.get_first() == "seven"
    assert q.second == 7
    let eq_p = Pair<i64, i64> { first: 5, second: 5 }
    assert eq_p.same()
}
```

- Generic structs require explicit type arguments at construction: `Pair<i64, str> { ... }`.
- Generic `impl<A, B> Pair<A, B>` applies to all instantiations using the struct's type parameters; specialized methods can use concrete impls like `impl Pair<i64, i64>`.
- Generic functions infer type arguments from call arguments (`swap(p)`), or accept explicit type args (`swap<i64, str>(p)` or `size_of::<T>()`).
- Infinite recursive monomorphization is caught statically (`E0212`).

---

## 3.2 Inherent `impl`, Traits, Default Methods, Trait Bounds & Associated Types

### Inherent Methods (`impl MyType`)
```rust
struct Counter {
    val: i64,
}

impl Counter {
    pub fn inc(self, by: i64) -> Counter [pure] {
        Counter { val: self.val + by }
    }
}
```

### Traits, Default Methods & Bounds
```rust
trait Describe {
    fn label(self) -> str [pure]

    // Default method implementation — implementors may override or inherit it
    fn tagged(self) -> str [pure] {
        f"[{self.label()}]"
    }
}

struct Item { name: str }

impl Describe for Item {
    fn label(self) -> str [pure] {
        self.name
    }
}

// Trait bound `<T: Describe>` checked statically (E0210 if missing)
fn format_item<T: Describe>(x: T) -> str [pure] {
    x.tagged()
}
```
- Missing a required trait method in `impl Trait for Type` produces `E0211`.

### Associated Types (`type Item`)
Traits can declare associated types that each `impl` binds to a concrete type:

```rust
trait Container {
    type Item
    fn first(self) -> Option<Self::Item> [pure]
}

struct IntBox { val: i64 }

impl Container for IntBox {
    type Item = i64
    fn first(self) -> Option<i64> [pure] {
        some(self.val)
    }
}

fn unwrap_first<C: Container>(c: C) -> Option<C::Item> [pure] {
    c.first()
}
```

---

## 3.3 Dynamic Dispatch with `dyn Trait`

Use `dyn Trait` whenever you need heterogeneous collections or runtime polymorphism:

```rust
trait Shape {
    fn area(self) -> i64 [pure]
}

struct Square { s: i64 }
struct Rect { w: i64, h: i64 }

impl Shape for Square {
    fn area(self) -> i64 [pure] { self.s * self.s }
}

impl Shape for Rect {
    fn area(self) -> i64 [pure] { self.w * self.h }
}

fn total_area(shapes: List<dyn Shape>) -> i64 [pure] {
    shapes.map(|s: dyn Shape| s.area()).fold(0, |acc: i64, a: i64| acc + a)
}

test "heterogeneous dyn Trait list" {
    let shapes: List<dyn Shape> = [Square { s: 3 }, Rect { w: 4, h: 5 }]
    assert total_area(shapes) == 29
}
```

- Any concrete struct/enum implementing `Trait` coerces automatically to `dyn Trait` where `dyn Trait` is expected (variables, function arguments, list elements, struct fields).
- Unknown trait in `dyn Unknown` triggers `E0201`.

---

## 3.4 `@derive(Show, Json)`

Attach `@derive(...)` to a `struct` to auto-generate `[pure]` serialization & formatting methods:

| Derive | Generated Methods |
| :--- | :--- |
| `@derive(Show)` | `.to_str() -> str [pure]` — formats `"StructName { field1: val1, field2: val2 }"` |
| `@derive(Json)` | `.to_json() -> str [pure]` and `StructName::from_json(raw: str) -> Result<StructName, str> [pure]` |

```rust
@derive(Show, Json)
pub struct Config {
    host: str,
    port: i64,
    tls: bool,
    ratio: f64,
}

test "derive Show and Json roundtrip" {
    let cfg = Config { host: "localhost", port: 8080, tls: true, ratio: 0.75 }
    let raw = cfg.to_json()
    if let ok(parsed) = Config::from_json(raw) {
        assert parsed.host == "localhost"
        assert parsed.port == 8080
        assert parsed.tls == true
    } else {
        assert false
    }
    assert cfg.to_str().contains("localhost")
}
```
- Supported `@derive(Json)` field types: `str`, `i64`, `u64`, `f64`, `bool`, and nested `@derive(Json)` structs (`E0204` if a field type is unsupported).

---

## 3.5 Hybrid Memory Model & Automatic Scope-Exit Reclamation

IA has **no garbage collector pauses**. Memory is deterministic and layered from safest/automatic to lowest-level:

### Layer 1: Automatic Scope-Exit Reclamation (Default — Zero Annotations!)
In v0.4, the compiler automatically frees non-escaping heap values when they leave scope:
- Local `str` values, `f"..."` strings, string `+` / `==` temporaries, and fresh string arguments passed to read-only parameters.
- Non-escaping `struct` literals (and owned `str` fields of non-escaping structs), `List<T>`, `Map<K, V>`, and `Buffer` locals.
- Returned values or values moved into a surviving struct/list/map are NOT prematurely freed (escape analysis preserves aliases cleanly).

### Layer 2: Deterministic RAII (`impl Drop`)
Any struct can implement the built-in `Drop` trait to run cleanup code deterministically when a non-escaping value leaves scope:
```rust
struct ScopedBuf {
    buf: Buffer,
}

impl Drop for ScopedBuf {
    fn drop(self) [pure] {
        buf_free(self.buf)
    }
}
```

### Layer 3: Deterministic Reference Counting (`Rc<T>`)
Use `Rc<T>` for shared ownership across data structures:
- `rc_new(val: T) -> Rc<T> [pure]`
- `rc_clone(r: Rc<T>) -> Rc<T> [pure]` (increments refcount)
- `rc_get(r: Rc<T>) -> T [pure]` (reads value; traps if refcount reached 0)
- `rc_count(r: Rc<T>) -> i64 [pure]`
- `rc_drop(r: Rc<T>) -> i64 [pure]` (decrements refcount; frees cell at 0; returns remaining count)

### Layer 4: Zero-GC Bump Allocator (`Arena`) & Safe `Buffer`
Ideal for per-frame simulations, parsers, or high-frequency temporary byte buffers:
- `arena_new(cap_bytes: i64) -> Arena [pure]`
- `arena_alloc(a: Arena, size: i64) -> Buffer [pure]` — O(1) 8-byte aligned bump allocation
- `arena_used(a: Arena) -> i64 [pure]`
- `arena_cap(a: Arena) -> i64 [pure]`
- `arena_reset(a: Arena) [pure]` — O(1) bulk reset of all buffers allocated from `a`
- `arena_free(a: Arena) [pure]` — free the arena slab itself
- `buf_new(len: i64) -> Buffer [pure]` — zero-initialized bounds-checked byte buffer
- `buf_len(b: Buffer) -> i64 [pure]`
- `buf_get_u8(b: Buffer, idx: i64) -> u64 [pure]`
- `buf_set_u8(b: Buffer, idx: i64, val: u64) [pure]`
- `buf_get_i64(b: Buffer, byte_offset: i64) -> i64 [pure]`
- `buf_set_i64(b: Buffer, byte_offset: i64, val: i64) [pure]`
- `buf_free(b: Buffer) [pure]`

### Heap Diagnostics (Zero-Leak Testing)
- `heap_live_allocs() -> i64 [pure]` — count of live heap allocations
- `heap_live_bytes() -> i64 [pure]` — total live allocated bytes
Use these in tests to prove zero leaks:
```rust
test "zero leak loop" {
    let before = heap_live_allocs()
    for i in 0..500 {
        let s = f"item-{i}"
        let _ = s.len()
    }
    assert heap_live_allocs() == before
}
```

### Layer 5: Raw Pointers (`[unsafe]`)
Requires declaring `[unsafe]` on the enclosing function:
- `buf_ptr(b: Buffer) -> u64 [unsafe]` — raw base address
- `ptr_offset(addr: u64, byte_offset: i64) -> u64 [unsafe]`
- `ptr_read_u8(addr: u64) -> u64 [unsafe]`
- `ptr_write_u8(addr: u64, val: u64) [unsafe]`
- `ptr_read_i64(addr: u64) -> i64 [unsafe]`
- `ptr_write_i64(addr: u64, val: i64) [unsafe]`
- `mem_copy(dst: u64, src: u64, len: u64) [unsafe]` — overlap-safe copy
- `mem_free(addr: u64) [unsafe]` — manual heap free

---

## 3.6 C-Compatible Layout (`@repr(C)`, `@repr(packed)`) & `extern "C"` FFI

### Exact C Struct Layout & Compile-Time Size/Align
```rust
@repr(C)
struct Header {
    magic: u32,    // offset 0, size 4, align 4
    flags: u8,     // offset 4, size 1, align 1 (+ 3 bytes padding)
    length: u64,   // offset 8, size 8, align 8
}                  // total size: 16, align: 8

@repr(packed)
struct PackedHeader {
    magic: u32,    // offset 0, size 4
    flags: u8,     // offset 4, size 1
    length: u64,   // offset 5, size 8
}                  // total size: 13, align: 1

test "compile-time layout intrinsics" {
    assert size_of::<Header>() == 16
    assert align_of::<Header>() == 8
    assert size_of::<PackedHeader>() == 13
    assert align_of::<PackedHeader>() == 1
    assert size_of::<[u32; 4]>() == 16
}
```
- `size_of::<T>()` and `align_of::<T>()` are evaluated at compile time and require turbofish `::<T>()`.
- Without `@repr(C)` or `@repr(packed)`, normal structs use 8-byte aligned slots per field.

### Calling C Libraries (`extern "C"`)
```rust
extern "C" fn sqrt(x: f64) -> f64 [unsafe]

@link_name("fabs")
extern "C" fn c_abs_f64(x: f64) -> f64 [unsafe]

pub fn hyp(a: f64, b: f64) -> f64 [unsafe] {
    sqrt(a * a + b * b)
}
```
- Every `extern "C"` function MUST declare `[unsafe]` (`E0305`).
- Use `@link_name("actual_c_symbol")` when the IA function name differs from the C symbol name.

---

# Chapter 4: Async/Await, Concurrency, Filesystem, SQLite, HTTP/TLS, WebSockets & Host I/O

> Part of the IA (`.ia`) v0.4 Full Coding Manual.

---

## 4.1 Asynchronous Programming (`async fn`, `await`, `Future<T>`)

Every `async fn` returns a `Future<T>` state machine that runs identically on both WebAssembly and Cranelift Native:

```rust
async fn compute(x: i64) -> i64 [pure] {
    await yield_now()
    x * 2
}

async fn pipeline(a: i64, b: i64) -> i64 [pure] {
    let first = await compute(a)
    let second = await compute(b)
    first + second
}

async fn concurrent_pair() -> (i64, i64) [pure] {
    // Poll two futures concurrently until both complete
    async_join(compute(10), compute(21))
}

test "async await, yield_now, async_join, block_on" {
    assert block_on(pipeline(10, 11)) == 42
    let (x, y) = block_on(concurrent_pair())
    assert x == 20 && y == 42
}
```

### Async API Summary (all `[pure]` unless the async body declares side effects)
| Construct / Builtin | Signature | Behavior |
| :--- | :--- | :--- |
| `async fn f(args...) -> T [eff]` | returns `Future<T>` | Creates a lazy state-machine `Future<T>`. |
| `await expr` | `Future<T> -> T` | Suspends enclosing `async fn` until `expr` completes; valid inside `async fn`. |
| `yield_now()` | `-> Future<()>` | Yields control once before completing with `()`. |
| `block_on(fut)` | `Future<T> -> T` | Drives a `Future<T>` to completion from synchronous code. |
| `async_join(f1, f2)` | `(Future<A>, Future<B>) -> (A, B)` | Polls both futures to completion and returns `(A, B)`. |

---

## 4.2 Threads, Tasks & Typed Channels (`spawn`, `Task<T>`, `Channel<T>`)

IA provides deterministic typed FIFO channels (`Channel<T>`) and concurrent tasks (`Task<T>`):
- On **Cranelift Native**, `spawn(|| ...)` runs on a real OS thread with mutex/condvar synchronization.
- On **WebAssembly**, `spawn(|| ...)` runs cooperatively with identical observable semantics.

```rust
pub fn worker_sum(n: i64) -> i64 [pure] {
    let ch: Channel<i64> = chan_new()

    let producer = spawn(|| {
        for i in 1..=n {
            ch.send(i * i)
        }
        ch.close()
        n
    })

    let _count = producer.join()
    let mut total = 0
    while let some(val) = ch.recv() {
        total = total + val
    }
    total
}

test "channel and spawn pipeline" {
    assert worker_sum(5) == 55
}
```

### `Channel<T>` & `Task<T>` APIs (all `[pure]`)
| Receiver Method | Free Function Equivalent | Signature & Semantics |
| :--- | :--- | :--- |
| — | `chan_new()` | `-> Channel<T>` (annotate binding type: `let ch: Channel<i64> = chan_new()`). |
| `ch.send(v)` | `chan_send(ch, v)` | `-> bool` (`true` if enqueued, `false` if channel already closed). |
| `ch.recv()` | `chan_recv(ch)` | `-> Option<T>` (blocks until item arrives; returns `none` when closed & empty). |
| `ch.try_recv()` | `chan_try_recv(ch)` | `-> Option<T>` (non-blocking pop; `none` if currently empty). |
| `ch.len()` | `chan_len(ch)` | `-> i64` (number of queued items). |
| `ch.close()` | `chan_close(ch)` | `-> ()` (closes channel for further sends). |
| `ch.is_closed()` | `chan_is_closed(ch)` | `-> bool` |
| — | `spawn(f)` | `fn() -> T -> Task<T>` |
| `task.join()` | `join(task)` | `-> T` (awaits completion and returns result). |
| `task.is_done()` | `task_is_done(task)` | `-> bool` |

---

## 4.3 Filesystem API (`[fs]`)

Requires `[fs]` effect on the calling function:

| Function | Signature | Notes |
| :--- | :--- | :--- |
| `fs_read(path)` | `str -> Result<str, str>` | Reads full UTF-8 text file. |
| `fs_write(path, content)` | `(str, str) -> Result<(), str>` | Creates or overwrites UTF-8 text file. |
| `fs_exists(path)` | `str -> bool` | Checks if file or directory exists. |
| `fs_remove(path)` | `str -> Result<(), str>` | Deletes a file. |
| `fs_list_dir(path)` | `str -> Result<List<str>, str>` | Returns sorted list of entry names in directory. |

```rust
pub fn save_and_load(path: str, text: str) -> Result<str, str> [fs] {
    fs_write(path, text)?
    if !fs_exists(path) {
        return err("write failed")
    }
    let out = fs_read(path)?
    let _ = fs_remove(path)
    ok(out)
}
```

---

## 4.4 Embedded SQLite Database (`[fs]`)

SQLite is built into the runtime (no external server or driver setup needed). Requires `[fs]`:

| Function | Signature | Behavior |
| :--- | :--- | :--- |
| `db_open(path)` | `str -> Result<i64, str>` | Opens file DB or `":memory:"` (or `""`) in-memory DB; returns connection handle `i64`. |
| `db_exec(db, sql)` | `(i64, str) -> Result<i64, str>` | Executes DDL/DML SQL (supports multi-statement `;` scripts when no params); returns rows changed. |
| `db_exec_params(db, sql, params)` | `(i64, str, List<str>) -> Result<i64, str>` | Parameterized `INSERT`/`UPDATE`/`DELETE` with `?` placeholders (prevents SQL injection). |
| `db_query(db, sql)` | `(i64, str) -> Result<str, str>` | Executes `SELECT` and returns a JSON array of row objects: `[{"col1":1,"col2":"val"}, ...]`. |
| `db_query_params(db, sql, params)` | `(i64, str, List<str>) -> Result<str, str>` | Parameterized `SELECT` returning JSON array of row objects. |
| `db_close(db)` | `i64 -> ()` | Closes the SQLite handle. |

```rust
pub fn sqlite_demo() -> Result<str, str> [fs] {
    let db = db_open(":memory:")?
    let _ = db_exec(db, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, score INTEGER)")?
    let _ = db_exec_params(db, "INSERT INTO users (name, score) VALUES (?, ?)", ["Ada", "99"])?
    let _ = db_exec_params(db, "INSERT INTO users (name, score) VALUES (?, ?)", ["Linus", "95"])?
    let json_rows = db_query_params(db, "SELECT name, score FROM users WHERE score >= ? ORDER BY score DESC", ["90"])?
    db_close(db)
    ok(json_rows)
}
```
Parse returned rows cleanly using `json_array_items(json_rows)?` and `json_get_str`/`json_get_i64` (or `@derive(Json)` `Struct::from_json(row)`).

---

## 4.5 HTTP/HTTPS (TLS) Client, HTTP/1.1 Server & WebSockets (`[net]`)

All networking functions require `[net]`. Both `http://` and `https://` (via rustls TLS) and `ws://` / `wss://` are supported natively.

### HTTP / HTTPS Client (`[net]`)
| Function | Signature | Notes |
| :--- | :--- | :--- |
| `net_http_get(url)` | `str -> Result<str, str>` | HTTP/HTTPS `GET`, returns response body (chunked decoding handled automatically). |
| `net_http_post(url, body, content_type)` | `(str, str, str) -> Result<str, str>` | HTTP/HTTPS `POST`. |
| `net_http_put(url, body, content_type)` | `(str, str, str) -> Result<str, str>` | HTTP/HTTPS `PUT`. |
| `net_http_patch(url, body, content_type)` | `(str, str, str) -> Result<str, str>` | HTTP/HTTPS `PATCH`. |
| `net_http_delete(url)` | `str -> Result<str, str>` | HTTP/HTTPS `DELETE`. |
| `net_http_request(method, url, headers, body)` | `(str, str, str, str) -> Result<str, str>` | Full custom request. `headers` is newline-separated `"Key: Value\nKey2: Value2"`. Pass `""` for no headers/body. |

### HTTP/1.1 Server (`[net]`)
| Function | Signature | Notes |
| :--- | :--- | :--- |
| `http_listen(addr)` | `str -> Result<i64, str>` | Binds TCP listener (e.g. `"127.0.0.1:8080"` or `"127.0.0.1:0"` for OS-assigned ephemeral port). |
| `http_local_port(srv)` | `i64 -> i64` | Returns bound port number (useful with `:0`). |
| `http_accept(srv)` | `i64 -> Result<i64, str>` | Blocks until next HTTP request arrives; returns request handle `req`. |
| `http_req_method(req)` | `i64 -> str` | `"GET"`, `"POST"`, `"PUT"`, etc. |
| `http_req_path(req)` | `i64 -> str` | Request path without query string (e.g. `"/api/items"`). |
| `http_req_body(req)` | `i64 -> str` | Raw request body string. |
| `http_req_header(req, name)` | `(i64, str) -> Option<str>` | Case-insensitive header lookup (e.g. `"Authorization"`). |
| `http_req_query(req)` | `i64 -> str` | Raw query string (without `?`). |
| `http_req_query_param(req, key)` | `(i64, str) -> Option<str>` | Decoded query parameter value for `key`. |
| `http_respond(req, status, content_type, body)` | `(i64, i64, str, str) -> Result<(), str>` | Sends HTTP response with `Content-Type` and closes socket. |
| `http_respond_headers(req, status, headers, body)` | `(i64, i64, str, str) -> Result<(), str>` | Sends response with custom newline-separated headers (`"Content-Type: application/json\nX-App: IA"`). |
| `http_close(srv)` | `i64 -> ()` | Closes the server listener handle. |

### WebSockets (RFC 6455, `[net]`)
| Function | Signature | Notes |
| :--- | :--- | :--- |
| `ws_connect(url)` | `str -> Result<i64, str>` | Connects to `ws://` or `wss://` endpoint; returns WebSocket handle. |
| `http_upgrade_ws(req)` | `i64 -> Result<i64, str>` | Upgrades an accepted HTTP request (`http_accept`) to a server-side WebSocket handle. |
| `ws_send(ws, msg)` | `(i64, str) -> Result<(), str>` | Sends a UTF-8 text frame. |
| `ws_recv(ws)` | `i64 -> Result<str, str>` | Receives the next text message frame. |
| `ws_close(ws)` | `i64 -> ()` | Closes the WebSocket connection. |

---

## 4.6 Console, Process, Time & Host Storage (`[io]`)

Requires `[io]` effect:

| Function | Signature | Notes |
| :--- | :--- | :--- |
| `print(val)` | `(i64\|u64\|f64\|bool\|str\|Html) -> ()` | Prints to stdout without newline. |
| `println(val)` | `(i64\|u64\|f64\|bool\|str\|Html) -> ()` | Prints to stdout with trailing `\n`. |
| `env_get(name)` | `str -> Option<str>` | Reads OS environment variable. |
| `args_len()` | `() -> i64` | Number of CLI arguments. |
| `args_get(idx)` | `i64 -> Option<str>` | Argument at 0-based index `idx`. |
| `clock_ms()` | `() -> i64` | Current Unix epoch timestamp in milliseconds. |
| `time_now_ms()` | `() -> i64` | Alias for Unix epoch timestamp in milliseconds. |
| `time_local_offset_min()` | `() -> i64` | Local OS/browser timezone offset from UTC in minutes (e.g. `+120` for UTC+02:00, `-300` for UTC-05:00). |
| `sleep_ms(ms)` | `i64 -> ()` | Sleeps current thread for `ms` milliseconds. |
| `storage_set(key, val)` | `(str, str) -> ()` | Persists string key-value pair (browser `localStorage` in web playground, in-process store in native/WASM CLI). |
| `storage_get(key)` | `str -> Option<str>` | Reads key from storage. |
| `storage_remove(key)` | `str -> ()` | Removes key from storage. |

---

# Chapter 5: Exhaustive Receiver Methods & Standard Library Reference

> Part of the IA (`.ia`) v0.4 Full Coding Manual.
> **Style rule:** Prefer receiver methods (`s.trim().split(",")`, `xs.map(f)`, `opt.unwrap_or(0)`) over free functions (`str_trim(s)`, `list_map(xs, f)`) — they chain cleanly and save 25–40% tokens.

---

## 5.1 Complete Receiver Methods by Type (All `[pure]`)

### `str` Methods
| Method | Signature | Behavior / Edge Cases |
| :--- | :--- | :--- |
| `.len()` | `-> i64` | **UTF-8 byte length** (not codepoint count). |
| `.is_empty()` | `-> bool` | `true` iff `.len() == 0`. |
| `.trim()` | `-> str` | Strips leading/trailing ASCII whitespace (`' '`, `'\t'`, `'\n'`, `'\r'`). |
| `.to_upper()` | `-> str` | Uppercases ASCII `a-z`. |
| `.to_lower()` | `-> str` | Lowercases ASCII `A-Z`. |
| `.contains(pat)` | `(str) -> bool` | Substring check. |
| `.starts_with(prefix)` | `(str) -> bool` | Prefix check. |
| `.ends_with(suffix)` | `(str) -> bool` | Suffix check. |
| `.split(sep)` | `(str) -> List<str>` | Splits by exact separator `sep`. |
| `.replace(from, to)` | `(str, str) -> str` | Replaces all occurrences of `from` with `to`. |
| `.slice(start, end)` | `(i64, i64) -> str` | **Byte** slice `[start..end)`, safely clamped to `[0, len]`. |
| `.index_of(pat)` | `(str) -> Option<i64>` | First **byte** offset of `pat`, or `none`. |
| `.repeat(n)` | `(i64) -> str` | Repeats string `n` times (`""` if `n <= 0`). |
| `.char_at(idx)` | `(i64) -> Option<i64>` | **Byte value (`0..=255`)** at byte offset `idx`, or `none` if OOB! *(Not a `str`!)* |
| `.chars_len()` | `-> i64` | Number of UTF-8 Unicode scalar values (codepoints). |
| `.chars()` | `-> List<str>` | Splits into 1-codepoint UTF-8 strings. |
| `.graphemes_len()` | `-> i64` | Number of extended grapheme clusters (handles combining marks, variation selectors, skin-tone modifiers). |
| `.graphemes()` | `-> List<str>` | Splits into extended grapheme cluster strings. |
| `.slice_chars(start, end)` | `(i64, i64) -> str` | Unicode-safe slice by **codepoint** indices `[start..end)`. |
| `.parse_i64()` | `-> Result<i64, str>` | Parses signed decimal integer (`"-42"` -> `ok(-42)`). |
| `.parse_f64()` | `-> Result<f64, str>` | Parses floating-point decimal (`"3.14"` -> `ok(3.14)`). |
| `.regex_match(pat)` | `(str) -> bool` | Regex match test (equivalent to `regex_is_match(pat, s)`). |
| `.regex_find(pat)` | `(str) -> Option<str>` | First regex match substring (`regex_find(pat, s)`). |
| `.regex_replace(pat, rep)` | `(str, str) -> str` | Replaces all regex matches (`regex_replace(pat, s, rep)`). |

### `List<T>` Methods
| Method | Signature | Behavior |
| :--- | :--- | :--- |
| `.len()` | `-> i64` | Element count. |
| `.is_empty()` | `-> bool` | `true` iff `.len() == 0`. |
| `.push(val)` | `(T) -> ()` | Appends element in place (mutates list contents). |
| `.pop()` | `-> Option<T>` | Removes and returns last element, or `none` if empty. |
| `.get(idx)` | `(i64) -> Option<T>` | Safe bounds-checked lookup (`none` if `< 0` or `>= len`). |
| `.set(idx, val)` | `(i64, T) -> ()` | Bounds-checked element overwrite (traps if OOB). |
| `.contains(val)` | `(T) -> bool` | Structural equality membership check. |
| `.reverse()` | `-> List<T>` | Returns a **new** reversed `List<T>` (does not mutate original). |
| `.slice(start, end)` | `(i64, i64) -> List<T>` | Returns a **new** sublist `[start..end)`, safely clamped. |
| `.as_slice()` | `-> [T]` | Zero-copy slice view `[T]` over the list buffer. |
| `.join(sep)` | `(str) -> str` | Available on `List<str>`: joins elements with `sep`. |
| `.map(f)` | `(fn(T) -> U) -> List<U>` | Transforms every element into a new list. |
| `.filter(pred)` | `(fn(T) -> bool) -> List<T>` | Keeps elements where `pred(el)` is `true`. |
| `.fold(init, f)` | `(A, fn(A, T) -> A) -> A` | Left fold from `init`. |
| `.find(pred)` | `(fn(T) -> bool) -> Option<T>` | First matching element or `none`. |
| `.any(pred)` | `(fn(T) -> bool) -> bool` | `true` if any element satisfies `pred`. |
| `.all(pred)` | `(fn(T) -> bool) -> bool` | `true` if all elements satisfy `pred` (`true` on empty list). |

*Indexing & Iteration:* `xs[i]` reads (traps on OOB), `xs[i] = v` writes (traps on OOB), `for x in xs { ... }` iterates in order.

### `Map<K, V>` Methods
Create with `let m: Map<K, V> = map_new()`. Insertion order is deterministically preserved.

| Method | Signature | Behavior |
| :--- | :--- | :--- |
| `.len()` | `-> i64` | Number of entries. |
| `.is_empty()` | `-> bool` | `true` iff `.len() == 0`. |
| `.set(k, v)` | `(K, V) -> ()` | Inserts or updates entry for `k`. |
| `.get(k)` | `(K) -> Option<V>` | Lookup value or `none`. |
| `.has(k)` | `(K) -> bool` | Key existence check. |
| `.remove(k)` | `(K) -> Option<V>` | Removes entry and returns previous value if present. |
| `.keys()` | `-> List<K>` | Returns list of keys in insertion order. |

### `Option<T>` Methods
| Method | Signature | Behavior |
| :--- | :--- | :--- |
| `.is_some()` | `-> bool` | `true` iff `some(_)`. |
| `.is_none()` | `-> bool` | `true` iff `none`. |
| `.unwrap()` | `-> T` | Extracts inner value; **traps** on `none`. |
| `.unwrap_or(default)` | `(T) -> T` | Returns inner value or `default`. |
| `.map(f)` | `(fn(T) -> U) -> Option<U>` | Maps `some(v)` to `some(f(v))`; leaves `none` as `none`. |
| `.and_then(f)` | `(fn(T) -> Option<U>) -> Option<U>` | Flat-maps `some(v)` to `f(v)`; leaves `none` as `none`. |

### `Result<T, E>` Methods
| Method | Signature | Behavior |
| :--- | :--- | :--- |
| `.is_ok()` | `-> bool` | `true` iff `ok(_)`. |
| `.is_err()` | `-> bool` | `true` iff `err(_)`. |
| `.unwrap()` | `-> T` | Extracts `ok` value; **traps** on `err(_)`. |
| `.unwrap_or(default)` | `(T) -> T` | Returns `ok` value or `default`. |
| `.map(f)` | `(fn(T) -> U) -> Result<U, E>` | Maps `ok(v)` to `ok(f(v))`; preserves `err(e)`. |

### Fixed Array `[T; N]` & Slice `[T]` Methods
| Method | Available On | Signature | Behavior |
| :--- | :--- | :--- | :--- |
| `.len()` | `[T; N]`, `[T]` | `-> i64` | Element count. |
| `.is_empty()` | `[T; N]`, `[T]` | `-> bool` | `true` iff `len == 0`. |
| `.get(idx)` | `[T; N]`, `[T]` | `(i64) -> Option<T>` | Safe bounds-checked lookup. |
| `.slice(start, end)` | `[T; N]`, `[T]` | `(i64, i64) -> [T]` | Clamped sub-slice view (also `arr[start..end]`). |
| `.as_slice()` | `[T; N]` | `-> [T]` | Full slice view. |

---

## 5.2 Math, Numeric Conversions & String Free Functions (`[pure]`)

- **Math**: `abs(x: i64) -> i64`, `min(a: i64, b: i64) -> i64`, `max(a: i64, b: i64) -> i64`
- **Conversions**:
  - `i64_to_f64(v: i64) -> f64`, `f64_to_i64(v: f64) -> i64` (saturating truncation)
  - `i64_to_str(n: i64) -> str`, `u64_to_str(n: u64) -> str`, `f64_to_str(v: f64) -> str` (whole floats format with `.0`, e.g. `4.0`), `bool_to_str(b: bool) -> str`
- **Unicode single scalar lookup**: `str_char_nth(s: str, idx: i64) -> Option<str>` (returns `idx`-th Unicode scalar as a 1-char `str`, unlike `.char_at(idx)` which returns a byte `Option<i64>`).
- **Free-function aliases** (equivalent to receiver methods above):
  - `str_len`, `str_concat`, `str_eq`, `str_slice`, `str_contains`, `str_starts_with`, `str_ends_with`, `str_trim`, `str_split`, `str_replace`, `str_index_of`, `str_parse_i64`, `str_parse_f64`, `str_to_upper`, `str_to_lower`, `str_repeat`, `str_char_at`, `str_chars_len`, `str_chars`, `str_graphemes_len`, `str_graphemes`, `str_slice_chars`
  - `list_new`, `list_push`, `list_pop`, `list_len`, `list_get`, `list_set`, `list_map`, `list_filter`, `list_fold`, `list_find`, `list_any`, `list_all`
  - `map_new`, `map_set`, `map_get`, `map_has`, `map_len`, `map_remove`

---

## 5.3 Pure Regex Engine (`[pure]`)

Runs identically on WASM, Browser Playground, and Native:
- `regex_is_match(pattern: str, text: str) -> bool` (or `text.regex_match(pattern)`)
- `regex_find(pattern: str, text: str) -> Option<str>` (or `text.regex_find(pattern)`)
- `regex_find_all(pattern: str, text: str) -> List<str>`
- `regex_replace(pattern: str, text: str, replacement: str) -> str` (or `text.regex_replace(pattern, replacement)`)

**Supported Regex Syntax:**
- Literal chars and `.` (any char except `\n`)
- Anchors: `^` (start), `$` (end)
- Alternation & grouping: `a|b`, `(foo|bar)+`
- Character classes: `[abc]`, `[a-z0-9_]`, negated `[^0-9]`
- Shorthand escapes: `\d` (digit), `\D`, `\w` (word), `\W`, `\s` (whitespace), `\S`, plus escaped metacharacters `\.`, `\+`, etc.
- Quantifiers: `*` (0+), `+` (1+), `?` (0 or 1), `{m}`, `{m,}`, `{m,n}`

```rust
test "pure regex operations" {
    assert "user42@ia.dev".regex_match("^[a-z]+\\d+@[a-z]+\\.[a-z]{2,}$")
    assert regex_find_all("\\d+", "a12 b345 c6") == ["12", "345", "6"]
    assert "foo 123 bar 456".regex_replace("\\d+", "#") == "foo # bar #"
}
```

---

## 5.4 Gregorian Dates & Timezones (`[pure]`)

All timestamps are signed `i64` milliseconds since `1970-01-01T00:00:00Z`.
`tz_offset_min` is signed minutes east of UTC (`0` = UTC, `60` = `+01:00`, `-300` = `-05:00`; get local offset via `time_local_offset_min()` `[io]`).

| Function | Signature | Behavior |
| :--- | :--- | :--- |
| `date_from_ymd_hms(y, m, d, h, min, s, tz)` | `(i64 x 7) -> i64` | Constructs Unix epoch ms from calendar date/time + TZ offset. |
| `date_parts(epoch_ms, tz)` | `(i64, i64) -> (i64, i64, i64, i64, i64, i64)` | Returns `(year, month, day, hour, minute, second)`. |
| `date_format_iso(epoch_ms, tz)` | `(i64, i64) -> str` | Formats ISO-8601 (`"2026-04-09T14:30:00Z"` or `"+02:00"` / `"-05:00"`). |
| `date_parse_iso(iso)` | `str -> Result<i64, str>` | Parses ISO-8601 date/datetime (with `Z` or `±HH:MM`) into epoch ms. |
| `date_weekday(epoch_ms, tz)` | `(i64, i64) -> i64` | Returns day of week: **`0` = Monday, `1` = Tuesday, ..., `5` = Saturday, `6` = Sunday**. |
| `date_add_days(epoch_ms, days)` | `(i64, i64) -> i64` | Adds `days * 86_400_000` ms (supports negative days). |

```rust
test "dates and timezones" {
    let ts = date_from_ymd_hms(2026, 1, 1, 12, 0, 0, 0)
    assert date_format_iso(ts, 0) == "2026-01-01T12:00:00Z"
    assert date_weekday(ts, 0) == 3 // Thursday (Mon=0..Sun=6)
    let (y, m, d, hh, mm, ss) = date_parts(date_add_days(ts, 31), 120)
    assert y == 2026 && m == 2 && d == 1 && hh == 14 && mm == 0 && ss == 0
}
```

---

## 5.5 URL Encoding & Query Parameters (`[pure]`)

- `url_encode(s: str) -> str` — RFC 3986 percent-encoding (`"hello world"` -> `"hello%20world"`).
- `url_decode(s: str) -> str` — Decodes `%XX` and `+` spaces.
- `url_query_get(url: str, key: str) -> Option<str>` — Extracts and URL-decodes query parameter `key` from a full URL or query string.

---

## 5.6 JSON & Cryptography (`[pure]`)

### JSON Helpers (`[pure]`)
- `json_is_valid(raw: str) -> bool` — Structural validity check.
- `json_escape(s: str) -> str` — Escapes quotes, backslashes, and control characters for embedding inside `"..."`.
- `json_get_str(raw: str, key: str) -> Result<str, str>`
- `json_get_i64(raw: str, key: str) -> Result<i64, str>`
- `json_get_f64(raw: str, key: str) -> Result<f64, str>`
- `json_get_bool(raw: str, key: str) -> Result<bool, str>`
- `json_get_raw(raw: str, key: str) -> Result<str, str>` — Extracts raw JSON token (object, array, primitive) for nested parsing.
- `json_array_items(raw: str) -> Result<List<str>, str>` — Splits top-level JSON array into raw element strings.

### Hashing & Deterministic PRNG (`[pure]`)
- `hash_sha256(s: str) -> str` — Lowercase 64-character FIPS 180-4 SHA-256 hex digest.
- `hash_fnv64(s: str) -> u64` — 64-bit FNV-1a hash.
- `rand_next(seed: u64) -> u64` — Deterministic SplitMix64 PRNG step (`seed = rand_next(seed)`).

---

## 5.7 Pure Web HTML DSL (`[pure]`)

All text content and attribute values passed to `text`, `h1`, `p`, `btn`, `btn_attrs`, `attr` are **automatically HTML-escaped** to prevent XSS:

| Function | Signature | Rendered Output |
| :--- | :--- | :--- |
| `text(s)` | `str -> Html` | Escaped text node |
| `el(tag, attrs, children)` | `(str, str, List<Html>) -> Html` | `<tag attrs>...children...</tag>` |
| `div(attrs, children)` | `(str, List<Html>) -> Html` | `<div attrs>...</div>` *(note: bare class string or `attr(...)`)* |
| `span(attrs, children)` | `(str, List<Html>) -> Html` | `<span attrs>...</span>` |
| `h1(content)` | `str -> Html` | `<h1>escaped</h1>` |
| `p(content)` | `str -> Html` | `<p>escaped</p>` |
| `btn(label, action)` | `(str, str) -> Html` | `<button data-ia-click="action">label</button>` |
| `btn_attrs(attrs, label, action)` | `(str, str, str) -> Html` | `<button attrs data-ia-click="action">label</button>` |
| `input(attrs, value, action)` | `(str, str, str) -> Html` | `<input attrs value="value" data-ia-input="action" />` |
| `on_click(action)` | `str -> str` | `data-ia-click="action"` |
| `on_input(action)` | `str -> str` | `data-ia-input="action"` |
| `on_submit(action)` | `str -> str` | `data-ia-submit="action"` |
| `attr(name, value)` | `(str, str) -> str` | `name="escaped_value"` |
| `attrs_join(list)` | `List<str> -> str` | Joins non-empty attribute fragments with single spaces |
| `html_to_str(h)` | `Html -> str` | Converts `Html` to raw HTML string |

---

# Chapter 6: Elm/MVU Web Apps, Modules, CLI, Error Codes & Idiomatic Recipes

> Part of the IA (`.ia`) v0.4 Full Coding Manual.

---

## 6.1 Elm/MVU Web Apps & `@hot_reload`

An IA web application follows the pure Model-View-Update (Elm) architecture. When a file defines `init`, `update`, and `view -> Html`, both `ia dev <app.ia>` and double-clicking the `.ia` file automatically launch the `<20ms` Hot Reload browser server!

### Exact MVU Contract
1. Annotate `pub struct State` (and any nested structs stored inside `State`) with `@hot_reload`.
   - Every field of an `@hot_reload` struct MUST be serializable (`i64`, `u64`, `f64`, `bool`, `str`, `Option`, `List`, nested `@hot_reload` structs — otherwise `E0402`).
2. Define `pub enum Event { ... }` (or use `str` directly as the event type).
3. Define three strictly `[pure]` (`E0304`) functions:
   - `pub fn init() -> State [pure]`
   - `pub fn update(state: State, event: Event) -> State [pure]`
   - `pub fn view(state: State) -> Html [pure]`

### Action String Dispatch Format
Interactive elements (`btn`, `btn_attrs`, `input`, `on_click`, `on_input`, `on_submit`) dispatch string action payloads to `update(state, event)`:
- **Unit variant**: `"Reset"` -> `Event::Reset`
- **Single-payload variant**: `"Digit:7"` -> `Event::Digit("7")`, `"Toggle:3"` -> `Event::Toggle(3)`, `"SetFlag:true"` -> `Event::SetFlag(true)`, `"SetRate:3.5"` -> `Event::SetRate(3.5)`
- **Multi-payload variant**: `"Move:10,25"` -> `Event::Move(10, 25)`
- **`input(attrs, value, "SetDraft")`**: typing in the input automatically dispatches `"SetDraft:<current_input_value>"` -> `Event::SetDraft(val)`.
- **Raw `str` event**: if `update(s: State, e: str)` takes `str`, the entire string (including any colons) is passed untouched.

### Schema-Aware Hot Reload
When you edit `view()`, `update()`, or even **add a new field** to `@hot_reload struct State` while `ia dev` is running, existing field values are preserved in live memory while newly added fields initialize cleanly from `init()`.

```rust
@hot_reload
pub struct State {
    count: i64,
    draft: str,
}

pub enum Event {
    Inc(i64),
    SetDraft(str),
    Reset,
}

pub fn init() -> State [pure] {
    State { count: 0, draft: "" }
}

pub fn update(s: State, ev: Event) -> State [pure] {
    match ev {
        Event::Inc(d) => State { count: s.count + d, draft: s.draft },
        Event::SetDraft(v) => State { count: s.count, draft: v },
        Event::Reset => init(),
    }
}

pub fn view(s: State) -> Html [pure] {
    div(attr("class", "card"), [
        h1(f"Count: {s.count}"),
        input(attr("placeholder", "Note..."), s.draft, "SetDraft"),
        btn("+1", "Inc:1"),
        btn("+5", "Inc:5"),
        btn("Reset", "Reset"),
    ])
}
```

---

## 6.2 Multi-File Modules, `ia.toml` & Git/SemVer Dependencies

### Import Syntax (`use`)
```rust
use stats::{mean, Summary}   // selective import of pub symbols
use stats::mean              // single symbol import
use stats                    // module alias import: call as stats::mean(...)
```
- Only items marked `pub` can be imported from another module (`E0502` if private).
- Missing module file -> `E0501`; missing symbol -> `E0503` (with typo suggestions); circular import -> `E0504`.
- Lookup order for `use foo::bar`:
  1. `<current_dir>/foo.ia` or `<current_dir>/foo/mod.ia`
  2. `<project_root>/src/foo.ia` or `<project_root>/src/foo/mod.ia`
  3. Dependency `foo` declared in `ia.toml` -> `<dep_dir>/src/lib.ia` (or `<dep_dir>/lib.ia`, or `<dep_dir>/src/<subpath>.ia`).

### `ia.toml` Project Manifest
```toml
[package]
name = "my_app"
version = "0.1.0"
entry = "src/main.ia"

[dependencies]
local_kit = { path = "../local_kit" }
json_kit = { git = "https://github.com/org/json_kit.git", version = "^1.2.0" }
pinned = { git = "https://github.com/org/pinned.git", rev = "v0.4.0" }
```
Supported SemVer constraints in `version`: `^1.2.0`, `~1.2.0`, `>=1.0.0, <2.0.0`, `=1.2.3`, `>1.0.0`, `<=2.0.0`, `*`, or exact `1.2.3`.
Dependencies are cloned into `.ia/deps/<name>` and pinned with exact commit SHAs & checksums in `ia.lock`.

---

## 6.3 Complete CLI, REPL, Double-Click & Cross-Platform Packaging Reference

### Core Dev & Verification Commands
| Command | Purpose |
| :--- | :--- |
| `ia check [path] [--json]` | Type, effect, exhaustiveness, and contract check. `--json` emits structured diagnostics + `suggested_patches`. |
| `ia fix <file.ia> [--dry-run] [--json]` | Auto-applies compiler `suggested_patches` in up to 8 cascading passes. |
| `ia fmt <file.ia> [--check]` | Formats to canonical IA style (`--check` fails if diff exists). |
| `ia run [path] [--target wasm\|native]` | Compiles and executes `main()`. |
| `ia <file.ia>` | Direct shortcut to compile and launch a `.ia` file (runs MVU web app in browser, `main()`, or tests). |
| `ia test [path] [--target both\|wasm\|native] [--fuzz N] [--seed S] [--json]` | Runs inline `test` blocks (default: verifies WASM == Cranelift Native parity) + optional contract fuzzing. |
| `ia fuzz [path] [--cases 100] [--seed S] [--target both] [--json]` | Property-based fuzzer for all contracted `[pure]` functions. |
| `ia verify [path] [--json] [--smt2] [--z3]` | Static QF_LIA contract/division/bounds prover (`PROVED`/`REFUTED`/`UNKNOWN`, optional SMT-LIB2 & Z3 solver). |
| `ia watch [path] [--target both] [--fuzz N] [--once]` | Re-runs check + tests + fuzzer on file save. |
| `ia surface [path] [--all]` | Extracts compact public API signatures + effects + contracts (strips bodies to save 5x–10x LLM tokens). |
| `ia dev <app.ia> [--host 127.0.0.1] [--port 3000]` | Starts `<20ms` Hot Reload WebAssembly dev server for MVU web apps. |

### Interactive REPL (`ia repl [--target native|wasm]`)
REPL meta-commands:
- `:help` — show commands
- `:type <expr>` — inspect inferred type without running
- `:env` — list active session declarations & bindings
- `:target wasm|native` — switch execution backend
- `:load <file.ia>` — load declarations from a file
- `:clear` — reset session
- `:quit` / `:q` — exit

### Project & Package Management
- `ia new <dir> [--template cli|web|api]` — scaffold a new project.
- `ia add <name> --path <dir>` — add a local dependency.
- `ia add <name> --git <url> [--version "^1.2.0" | --rev <tag/sha>]` — clone/resolve Git dependency and update `ia.toml` + `ia.lock`.
- `ia install [dir]` — fetch & check out all dependencies from `ia.toml` and refresh `ia.lock`.

### Double-Click `.ia` Execution (Windows, macOS, Linux)
- `ia install-assoc` — registers `.ia` files for the current user (no admin/sudo needed):
  - **Windows**: HKCU Registry (`Double-click -> Run IA Program`, plus right-click menu for `Run IA Tests` and `Build Native Executable`).
  - **macOS**: creates `~/Applications/IA Runner.app` and registers with LaunchServices.
  - **Linux**: installs XDG MIME (`text/x-ia`) and `~/.local/share/applications/ia-runner.desktop`.
- `ia uninstall-assoc` — cleanly removes the user-level `.ia` association.

### Building & Cross-Platform Distributable Packaging
- `ia build [path] --target wasm [-o app.wasm]` — standalone WebAssembly binary.
- `ia build [path] --target native [--debug] [-o app]` — standalone native executable (with optional DWARF v4 debug info via `--debug`).
- `ia package [path] --format <fmt> [--name App] [--version 1.0.0] [--target <triple>] [--debug] [-o dist/App]`:
  - `--format macos-dmg` — macOS `.dmg` disk image (native Apple UDZO on macOS; pure-Rust mountable ISO-9660 `.dmg` on Windows/Linux).
  - `--format macos-app` — macOS `.app` bundle (`Contents/Info.plist`, `Contents/MacOS/<bin>`, `Contents/Resources/`).
  - `--format linux-app-image` — Linux `.AppImage` (SquashFS if `appimagetool` available, otherwise zero-FUSE self-extracting AppDir executable).
  - `--format linux-deb` — Linux Debian `.deb` package (`debian-binary` + `control.tar.gz` + `data.tar.gz` with `/usr/bin` & `.desktop`).
  - `--format linux-tar` — Linux `.tar.gz` tarball with `install.sh`.
  - `--format windows-zip` — Windows `.zip` bundle with standalone `.exe` (or portable `.cmd` + `.obj` when cross-packaged).
  - Supported `--target` triples include `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`.

### AI Agent & Editor Integration
- `ia mcp` — built-in stdio MCP server exposing `ia_check`, `ia_surface`, `ia_test`, `ia_fuzz`, `ia_run`, `ia_fix`, `ia_verify`.
- `ia mcp init --client claude|cursor|antigravity|generic [--write path.json]` — prints/writes MCP config JSON.
- `ia lsp` — built-in Language Server Protocol server (diagnostics, Quick Fix patches, hover, completion, formatting, symbols, go-to-definition).

---

## 6.4 Complete Compiler Diagnostic Reference (`E0001`–`E0504`)

| Code | Category | Meaning & How to Fix |
| :--- | :--- | :--- |
| `E0001` | Lexer | Unexpected character in source. |
| `E0002` | Lexer | Unterminated `/* ... */` block comment (remember block comments nest). |
| `E0003` | Lexer | Unknown string escape sequence (valid: `\n \r \t \\ \" \0`). |
| `E0004` | Lexer | Unterminated `"..."` or `f"..."` string literal. |
| `E0005` | Lexer | Invalid hexadecimal literal (`0x...`). |
| `E0006` | Lexer | Invalid floating-point literal. |
| `E0100` | Syntax | General parse error (unexpected token). |
| `E0101` | Syntax | Wrote `function`/`def`/`func` instead of `fn` *(auto-patchable via `ia fix`)*. |
| `E0102` | Syntax | Wrote `null`/`nil`/`undefined` instead of `none` *(auto-patchable via `ia fix`)*. |
| `E0201` | NameResolution | Unknown identifier, type, or trait in `dyn Trait` (includes closest in-scope suggestions). |
| `E0202` | NameResolution | Unknown struct field name. |
| `E0203` | TypeError | Wrong number of function/method arguments or generic type arguments. |
| `E0204` | TypeError | Type mismatch (or unsupported field type inside `@derive(Json)`). |
| `E0205` | TypeError | Assignment to immutable variable (`let` instead of `let mut`, *auto-patchable*), OR assignment to captured outer variable inside a closure. |
| `E0206` | TypeError | Invalid `?` operator (enclosing function return type is not matching `Result<_, E>` or `Option<_>`). |
| `E0207` | TypeError | `break` or `continue` used outside a loop. |
| `E0208` | TypeError | Missing required field in struct literal. |
| `E0210` | TypeError | Type does not satisfy required trait bound `<T: Trait>`. |
| `E0211` | TypeError | Missing required method in `impl Trait for Type`. |
| `E0212` | TypeError | Monomorphization depth exceeded (infinite generic recursion). |
| `E0301` | EffectViolation | Unknown effect name in `[...]` (valid: `pure`, `io`, `fs`, `net`, `unsafe`). |
| `E0302` | EffectViolation | Function calls a callee requiring undeclared effects *(auto-patchable via `ia fix`)*. |
| `E0303` | EffectViolation | Non-pure call inside a `requires(...)` or `ensures(...)` contract. |
| `E0304` | EffectViolation | `@hot_reload` or MVU (`init`/`update`/`view`) function is not `[pure]`. |
| `E0305` | EffectViolation | `extern "C" fn` declaration missing `[unsafe]`. |
| `E0401` | Exhaustiveness | Non-exhaustive `match` on `bool`/`Option`/`Result`/`enum` (lists missing variants, *auto-patchable*). |
| `E0402` | TypeError | Non-serializable field inside `@hot_reload struct`. |
| `E0500` | Codegen | Backend code generation error. |
| `E0501` | NameResolution | Imported module file not found (`use ...`). |
| `E0502` | NameResolution | Imported symbol is private (add `pub` in target module). |
| `E0503` | NameResolution | Imported symbol not found in module (includes closest suggestions). |
| `E0504` | NameResolution | Circular `use` import cycle detected. |

---

## 6.5 AI Pitfalls Checklist (Read Before Generating Code!)

1. **`s.char_at(i)` returns `Option<i64>` (byte value `0..=255`)**, NOT a character string! For UTF-8 characters, use `str_char_nth(s, i) -> Option<str>`, `s.chars()`, or `s.graphemes()`.
2. **No `..` wildcard in struct patterns**: write `Point { x } => ...`, NOT `Point { x, .. } => ...`.
3. **No `+=`, `-=`, `++`, `--`**: write `x = x + 1`.
4. **No implicit int-to-float conversion**: write `i64_to_f64(n) + 1.5`, NOT `n + 1.5`.
5. **No mutating captured outer variables in closures**: use `.fold(...)`, or mutate a `List`/`Map`/`Channel` via `.push()`/`.set()`/`.send()`.
6. **Always annotate empty `List`/`Map`/`Channel`**: `let mut xs: List<str> = []`, `let m: Map<str, i64> = map_new()`, `let ch: Channel<i64> = chan_new()`.
7. **Always use `f"..."` for interpolation**: `"count={n}"` is literal text; `f"count={n}"` interpolates `n`.
8. **Enum variants are always qualified**: `Color::Red`, never bare `Red`. (Only `some`, `none`, `ok`, `err` are bare keywords.)
9. **Give explicit closure parameter types in chains**: `xs.map(|x: i64| x * 2).filter(|x: i64| x > 4)`.
10. **`date_weekday` uses `0 = Monday .. 6 = Sunday`** (ISO convention, NOT `0 = Sunday`).
11. **`size_of::<T>()` and `align_of::<T>()` require turbofish `::<T>()`**.
12. **Struct literals with generics need explicit type arguments**: `Boxed<i64> { val: 42 }`.
13. **Keep `.method()` chains on a single line**: because newlines terminate statements in IA, putting `.map(...)` on a new line fails to parse (`E0100`). Write `xs.map(f).filter(p)` on one line (or bind intermediates with `let`).

---

## 6.6 End-to-End Idiomatic Recipes

### Recipe A: Verified REST JSON API + SQLite Persistence
```rust
@derive(Show, Json)
pub struct TaskItem {
    id: i64,
    title: str,
    done: bool,
}

pub fn init_db(path: str) -> Result<i64, str> [fs] {
    let db = db_open(path)?
    let _ = db_exec(db, "CREATE TABLE IF NOT EXISTS tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, done INTEGER NOT NULL)")?
    ok(db)
}

pub fn add_task(db: i64, title: str) -> Result<i64, str> [fs]
    requires(title.len() > 0)
{
    db_exec_params(db, "INSERT INTO tasks (title, done) VALUES (?, 0)", [title])
}

pub fn list_tasks_json(db: i64) -> Result<str, str> [fs] {
    db_query(db, "SELECT id, title, done FROM tasks ORDER BY id ASC")
}

test "sqlite recipe inserts and queries JSON rows" {
    let db = init_db(":memory:").unwrap()
    assert add_task(db, "Learn IA v0.4").is_ok()
    let rows_json = list_tasks_json(db).unwrap()
    assert rows_json.contains("Learn IA v0.4")
    db_close(db)
}
```

### Recipe B: Multi-Stage Concurrent + Async Data Pipeline
```rust
async fn normalize_word(w: str) -> str [pure] {
    await yield_now()
    w.trim().to_lower()
}

async fn clean_csv_line(line: str) -> str [pure] {
    let parts = line.split(",")
    let mut cleaned: List<str> = []
    for p in parts {
        let norm = await normalize_word(p)
        if !norm.is_empty() {
            cleaned.push(norm)
        }
    }
    cleaned.join("|")
}

test "async csv normalizer" {
    let out = block_on(clean_csv_line("  Alpha , , BETA , Gamma  "))
    assert out == "alpha|beta|gamma"
}
```

---

## v0.5 Additions (Ergonomics, `Set<T>`, Stdlib & Tooling)

- **Default & Named Parameters**: `fn cfg(host: str, port: i64 = 8080) -> str [pure] { f"{host}:{port}" }` -> `cfg("ia.dev")` or `cfg(port: 443, host: "ia.dev")`. Non-defaults must come before defaults (`E0106`).
- **f-string Format Specifiers**: `:.Nf` (`f"{x:.2f}"`), `:x` / `:X` (hex), `:b` (binary), `:d`, `:0N` (zero-pad), `:<N` / `:>N` / `:^N` (left/right/center align).
- **`Set<T>` (`[pure]`)**: `let s: Set<i64> = set_new()`, `.insert(v) -> bool`, `.remove(v) -> bool`, `.contains(v) -> bool`, `.len() -> i64`, `.is_empty() -> bool`, `.to_list() -> List<T>`, `.union(other)`, `.intersect(other)`.
- **Functional `List<T>`, `Slice<T>` & `str` Slicing (`[pure]`)**: `.sort()`, `.sort_by(|a, b| a - b)`, `.dedup()`, `.take(n)`, `.skip(n)`, `.zip(other)`, `.enumerate()`, `.sum()`, `.join(sep)`, `arr[a..b].to_list()`, `s[a..b]`.
- **Concurrency Safety (`E0405`)**: `spawn(|| ...)` statically rejects capturing non-`Send` handles (`Rc<T>`, `Arena`).
- **New Stdlib**:
  - `[pure]` Math: `math_abs`, `math_sqrt`, `math_floor`, `math_ceil`, `math_round`, `math_sin`, `math_cos`, `math_tan`, `math_pow`, `math_log`, `math_exp`, `math_min`, `math_max`, `math_clamp`, `math_pi`, `math_e`.
  - `[pure]` Encoding/Compression: `base64_encode`, `base64_decode`, `hex_encode`, `hex_decode`, `gzip_compress`, `gzip_decompress`.
  - `[io]` / `[fs]` / `[net]`: `stdin_read_line()`, `cmd_run(prog, args) -> Result<(i64, str, str), str>`, `fs_mkdir(path)`, `fs_walk_dir(path)`, `fs_is_dir(path)`, `http_try_accept(srv) -> Option<i64>`.
- **Tooling**: `ia wit <file.ia>` (Component Model WIT), `ia self-install` (permanent PATH + double-click install), per-statement DWARF `--debug` lines, `.ia/cache/` incremental AST cache, Pro LSP (`references`, `rename`, `inlayHint`, `signatureHelp`, `codeLens`), full-feature `ia-rt-native` staticlib for native AOT builds.
