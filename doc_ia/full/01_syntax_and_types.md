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
