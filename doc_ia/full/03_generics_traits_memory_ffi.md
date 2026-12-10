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
