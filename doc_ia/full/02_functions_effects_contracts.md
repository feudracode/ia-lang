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
