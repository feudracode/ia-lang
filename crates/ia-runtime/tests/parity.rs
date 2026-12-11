//! Dual-backend conformance & parity test suite.
//!
//! Every runtime test compiles the same IA source to BOTH:
//!   1. WebAssembly (`wasm-encoder`, validated by `wasmparser`, executed via `wasmtime`)
//!   2. Native x86_64/ARM64 machine code (`cranelift-jit`)
//!
//! It then asserts bit-for-bit identical stdout and trap behavior.

use ia_diagnostics::DiagnosticCategory;
use ia_runtime::{run_parity, RunOutcome};

/// Windows: sockets bound while the native linker spawns `cmd.exe`/`cl.exe` stay
/// held by those children, so the loopback HTTP test cannot rebind its port.
/// Tests that spawn the linker and the socket test must not run concurrently.
fn spawn_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn check_source(src: &str) -> (ia_ast::Program, ia_typeck::CheckedProgram, Vec<ia_diagnostics::Diagnostic>) {
    let parsed = ia_parser::parse(src, "test.ia");
    let mut diags = parsed.diagnostics;
    let checked = ia_typeck::check(&parsed.program, src, "test.ia");
    diags.extend(checked.diagnostics.clone());
    (parsed.program, checked, diags)
}

fn eval_parity(src: &str) -> RunOutcome {
    let (prog, checked, diags) = check_source(src);
    assert!(
        diags.is_empty(),
        "unexpected compiler diagnostics:\n{diags:#?}"
    );
    let ir = ia_ir::lower(&prog, &checked);
    run_parity(&ir, "main").expect("parity execution failed")
}

#[test]
fn parity_arithmetic_and_precedence() {
    let out = eval_parity(
        r#"
fn main() [io] {
    println(2 + 3 * 4)
    println((2 + 3) * 4)
    println(-10 + 25)
    println(17 / 5)
    println(17 % 5)
    println(abs(-42))
    println(min(9, 3))
    println(max(9, 3))
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "14\n20\n15\n3\n2\n42\n3\n9\n");
}

#[test]
fn parity_unsigned_and_bitwise() {
    let out = eval_parity(
        r#"
fn xor_mix(a: u64, b: u64) -> u64 [pure] {
    let x = (a ^ b) | 1
    (x << 2) >> 1
}

fn main() [io] {
    let v: u64 = xor_mix(10, 6)
    println(v)
    println(15 & 6)
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "26\n6\n");
}

#[test]
fn parity_floats_and_comparisons() {
    let out = eval_parity(
        r#"
fn main() [io] {
    let a = 2.5
    let b = 4.0
    println(a * b)
    println(-a + 3.5)
    println(a < b)
    println(a >= b)
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "10.0\n1.0\ntrue\nfalse\n");
}

#[test]
fn parity_short_circuit_boolean() {
    let out = eval_parity(
        r#"
fn bomb() -> bool [pure] {
    assert false, "should_not_run"
    true
}

fn main() [io] {
    let a = false && bomb()
    let b = true || bomb()
    println(a)
    println(b)
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "false\ntrue\n");
}

#[test]
fn parity_loops_break_and_continue() {
    let out = eval_parity(
        r#"
fn main() [io] {
    let mut sum = 0
    for i in 0..10 {
        if i % 2 == 0 {
            continue
        }
        if i == 9 {
            break
        }
        sum = sum + i
    }
    println(sum)

    let mut n = 5
    let mut fact = 1
    while n > 1 {
        fact = fact * n
        n = n - 1
    }
    println(fact)
}
"#,
    );
    assert!(out.trap.is_none());
    // 1 + 3 + 5 + 7 = 16; 5! = 120
    assert_eq!(out.stdout, "16\n120\n");
}

#[test]
fn parity_recursion_fibonacci() {
    let out = eval_parity(
        r#"
fn fib(n: i64) -> i64 [pure] {
    if n <= 1 {
        return n
    }
    fib(n - 1) + fib(n - 2)
}

fn main() [io] {
    println(fib(15))
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "610\n");
}

#[test]
fn parity_structs_nested_and_equality() {
    let out = eval_parity(
        r#"
struct Point { x: i64, y: i64 }
struct Segment { a: Point, b: Point }

fn manhattan(s: Segment) -> i64 [pure] {
    abs(s.a.x - s.b.x) + abs(s.a.y - s.b.y)
}

fn main() [io] {
    let p1 = Point { x: 2, y: 3 }
    let p2 = Point { x: 10, y: -1 }
    let s1 = Segment { a: p1, b: p2 }
    let s2 = Segment { a: Point { x: 2, y: 3 }, b: Point { x: 10, y: -1 } }
    let s3 = Segment { a: Point { x: 0, y: 0 }, b: p2 }
    println(manhattan(s1))
    println(s1 == s2)
    println(s1 == s3)
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "12\ntrue\nfalse\n");
}

#[test]
fn parity_enums_payloads_and_match() {
    let out = eval_parity(
        r#"
enum Expr {
    Num(i64),
    Add(i64, i64),
    Zero,
}

fn eval(e: Expr) -> i64 [pure] {
    match e {
        Expr::Num(n) => n,
        Expr::Add(a, b) => a + b,
        Expr::Zero => 0,
    }
}

fn main() [io] {
    println(eval(Expr::Num(7)))
    println(eval(Expr::Add(19, 23)))
    println(eval(Expr::Zero))
    println(Expr::Add(1, 2) == Expr::Add(1, 2))
    println(Expr::Add(1, 2) == Expr::Add(1, 3))
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "7\n42\n0\ntrue\nfalse\n");
}

#[test]
fn parity_option_result_and_try_propagation() {
    let out = eval_parity(
        r#"
fn safe_div(a: i64, b: i64) -> Result<i64, str> [pure] {
    if b == 0 {
        return err("div_zero")
    }
    ok(a / b)
}

fn chain(a: i64, b: i64, c: i64) -> Result<i64, str> [pure] {
    let x = safe_div(a, b)?
    let y = safe_div(x, c)?
    ok(y + 1)
}

fn find_even(x: i64) -> Option<i64> [pure] {
    if x % 2 == 0 {
        some(x)
    } else {
        none
    }
}

fn double_even(x: i64) -> Option<i64> [pure] {
    let v = find_even(x)?
    some(v * 2)
}

fn main() [io] {
    println(chain(100, 5, 2) == ok(11))
    println(chain(100, 0, 2) == err("div_zero"))
    println(double_even(6) == some(12))
    println(double_even(7) == none)
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "true\ntrue\ntrue\ntrue\n");
}

#[test]
fn parity_strings_and_escapes() {
    let out = eval_parity(
        r#"
fn main() [io] {
    let a = "hello"
    let b = "hello"
    let c = "world!"
    println(a)
    println(a == b)
    println(a != c)
    println(str_len(c))
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "hello\ntrue\ntrue\n6\n");
}

#[test]
fn parity_contracts_pass_and_trap_identically() {
    let ok_src = r#"
fn withdraw(balance: u64, amount: u64) -> Result<u64, str> [pure]
    requires(amount > 0)
    ensures(res => match res {
        ok(next) => next == balance - amount,
        err(_) => amount > balance,
    })
{
    if amount > balance {
        return err("insufficient")
    }
    ok(balance - amount)
}

fn main() [io] {
    println(withdraw(100, 30) == ok(70))
    println(withdraw(100, 200) == err("insufficient"))
}
"#;
    let out = eval_parity(ok_src);
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "true\ntrue\n");

    // Precondition violation must trap identically on both backends
    let pre_fail = r#"
fn positive(x: i64) -> i64 [pure]
    requires(x > 0)
{
    x
}

fn main() [io] {
    println(positive(-5))
}
"#;
    let trap_out = eval_parity(pre_fail);
    assert!(
        trap_out
            .trap
            .as_deref()
            .is_some_and(|m| m.contains("precondition failed")),
        "expected precondition trap, got {trap_out:?}"
    );

    // Postcondition violation on early return must trap identically on both backends
    let post_fail = r#"
fn buggy_abs(x: i64) -> i64 [pure]
    ensures(res => res >= 0)
{
    if x < 0 {
        return x
    }
    x
}

fn main() [io] {
    println(buggy_abs(-3))
}
"#;
    let post_trap = eval_parity(post_fail);
    assert!(
        post_trap
            .trap
            .as_deref()
            .is_some_and(|m| m.contains("postcondition")),
        "expected postcondition trap, got {post_trap:?}"
    );
}

#[test]
fn parity_examples_files_pass_all_tests() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();

    for rel in ["examples/transfer.ia", "examples/shapes_and_fib.ia"] {
        let path = root.join(rel);
        let src = std::fs::read_to_string(&path).expect("read example");
        let (prog, checked, diags) = check_source(&src);
        assert!(diags.is_empty(), "{rel} diagnostics: {diags:#?}");
        let ir = ia_ir::lower(&prog, &checked);

        // Verify main parity
        let main_out = run_parity(&ir, "main").expect("main parity");
        assert!(main_out.trap.is_none(), "{rel} main trapped: {main_out:?}");

        // Verify all inline tests pass with parity
        assert!(!ir.tests.is_empty(), "{rel} should have inline tests");
        for t in &ir.tests {
            let tout = run_parity(&ir, &t.export_name).expect("test parity");
            assert!(
                tout.trap.is_none(),
                "{rel} test `{}` failed: {:?}",
                t.display_name,
                tout.trap
            );
        }
    }
}

#[test]
fn diagnostics_catch_effect_violation_with_patch() {
    let src = r#"
fn calc(x: i64) -> i64 [pure] {
    println(x)
    x + 1
}
"#;
    let (_, _, diags) = check_source(src);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].code, "E0302");
    assert_eq!(diags[0].category, DiagnosticCategory::EffectViolation);
    assert!(!diags[0].suggested_patches.is_empty());
    assert!(diags[0].suggested_patches[0].with.contains("[io]"));
}

#[test]
fn diagnostics_catch_effect_in_contract() {
    let src = r#"
fn log_and_true(x: i64) -> bool [io] {
    println(x)
    true
}

fn f(x: i64) -> i64 [io]
    requires(log_and_true(x))
{
    x
}
"#;
    let (_, _, diags) = check_source(src);
    assert!(diags.iter().any(|d| d.code == "E0303"));
}

#[test]
fn diagnostics_catch_non_exhaustive_match() {
    let src = r#"
enum Color { Red, Green, Blue }

fn code(c: Color) -> i64 [pure] {
    match c {
        Color::Red => 1,
        Color::Green => 2,
    }
}
"#;
    let (_, _, diags) = check_source(src);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].code, "E0401");
    assert!(diags[0].message.contains("Color::Blue"));
}

#[test]
fn diagnostics_catch_immutable_assignment_and_typos() {
    let src = r#"
fn f() -> i64 [pure] {
    let count = 1
    count = 2
    cont
}
"#;
    let (_, _, diags) = check_source(src);
    let immut = diags.iter().find(|d| d.code == "E0205").expect("E0205");
    assert!(immut.suggested_patches[0].with.contains("let mut count"));

    let typo = diags.iter().find(|d| d.code == "E0201").expect("E0201");
    assert!(typo.in_scope_alternatives.contains(&"count".to_string()));
}

#[test]
fn formatter_is_idempotent_and_surface_shrinks_context() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let transfer_path = manifest_dir
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples/transfer.ia");
    let src = std::fs::read_to_string(&transfer_path).unwrap();

    let p1 = ia_parser::parse(&src, "transfer.ia");
    assert!(p1.diagnostics.is_empty());
    let fmt1 = ia_ast::fmt_ast::format_program(&p1.program);
    let p2 = ia_parser::parse(&fmt1, "transfer.ia");
    assert!(p2.diagnostics.is_empty(), "formatted output failed to reparse: {:?}", p2.diagnostics);
    let fmt2 = ia_ast::fmt_ast::format_program(&p2.program);
    assert_eq!(fmt1, fmt2, "formatter must be idempotent");

    let surface = ia_surface::extract_surface(
        "transfer",
        &p1.program,
        &ia_surface::SurfaceOptions::default(),
    );
    assert!(surface.contains("pub fn apply_transfer"));
    assert!(surface.contains("requires("));
    assert!(surface.len() < src.len() / 2, "surface should reduce size significantly");
}

#[test]
fn formatter_preserves_operator_precedence() {
    let src = r#"
fn main() [io] {
    println((2 + 3) * 4)
    println(10 - (3 - 1))
    println(!(true && false))
}
"#;
    let orig = eval_parity(src);
    let parsed = ia_parser::parse(src, "prec.ia");
    assert!(parsed.diagnostics.is_empty());
    let formatted = ia_ast::fmt_ast::format_program(&parsed.program);
    let after = eval_parity(&formatted);
    assert_eq!(orig, after, "formatter changed expression semantics:\n{formatted}");
    assert_eq!(after.stdout, "20\n8\ntrue\n");
}

#[test]
fn skill_md_examples_compile_and_pass_parity() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let skill = std::fs::read_to_string(root.join("SKILL.md")).expect("read SKILL.md");

    let mut blocks = Vec::new();
    let mut in_fence = false;
    let mut current = String::new();
    for line in skill.lines() {
        if !in_fence && line.trim_start().starts_with("```rust") {
            in_fence = true;
            current.clear();
        } else if in_fence && line.trim_start().starts_with("```") {
            in_fence = false;
            blocks.push(current.clone());
        } else if in_fence {
            current.push_str(line);
            current.push('\n');
        }
    }

    assert!(blocks.len() >= 5, "expected at least 5 code blocks in SKILL.md");

    for (idx, code) in blocks.iter().enumerate() {
        let (prog, checked, diags) = check_source(code);
        assert!(
            diags.is_empty(),
            "SKILL.md block #{idx} failed checks:\n{code}\n{diags:#?}"
        );
        let ir = ia_ir::lower(&prog, &checked);
        let wasm = ia_codegen_wasm::compile_wasm(&ir)
            .unwrap_or_else(|e| panic!("SKILL.md block #{idx} WASM failed: {e}"));
        assert!(!wasm.is_empty());
        let obj = ia_codegen_cranelift::compile_object(&ir)
            .unwrap_or_else(|e| panic!("SKILL.md block #{idx} Cranelift failed: {e}"));
        assert!(!obj.is_empty());

        for t in &ir.tests {
            let tout = run_parity(&ir, &t.export_name)
                .unwrap_or_else(|e| panic!("SKILL.md block #{idx} test `{}` parity failed: {e}", t.display_name));
            assert!(
                tout.trap.is_none(),
                "SKILL.md block #{idx} test `{}` trapped: {:?}",
                t.display_name,
                tout.trap
            );
        }
    }
}

#[test]
fn aot_native_binary_matches_wasm_output() {
    let _guard = spawn_lock();
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let src = std::fs::read_to_string(root.join("examples/transfer.ia")).expect("read transfer.ia");
    let (prog, checked, diags) = check_source(&src);
    assert!(diags.is_empty(), "diagnostics: {diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);

    let wasm_out = ia_runtime::run_module(&ir, "main", ia_runtime::Target::Wasm).expect("wasm run");
    assert!(wasm_out.trap.is_none());

    let obj = ia_codegen_cranelift::compile_object(&ir).expect("compile native object");
    let tmp = std::env::temp_dir();
    let pid = std::process::id();
    let raw_bin_path = tmp.join(format!("ia_test_aot_bin_{pid}"));

    let bin_path = ia_codegen_cranelift::link_native_executable(&obj, &raw_bin_path)
        .expect("linking standalone native binary failed");

    let run = std::process::Command::new(&bin_path)
        .output()
        .expect("execute standalone native binary");

    let _ = std::fs::remove_file(&bin_path);

    assert!(run.status.success(), "native binary exited non-zero");
    let native_stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(native_stdout, wasm_out.stdout);
}

#[test]
fn parity_list_operations_growth_and_bounds_trap() {
    let out = eval_parity(
        r#"
fn main() [io] {
    let xs: List<i64> = list_new()
    for i in 0..12 {
        list_push(xs, i * i)
    }
    println(list_len(xs))
    println(xs[11])
    xs[0] = 999
    let mut sum = 0
    for x in xs {
        sum = sum + x
    }
    println(sum)
    println(list_pop(xs) == some(121))
    println(list_get(xs, 50) == none)
    println([1, 2, 3] == [1, 2, 3])
    println([1, 2, 3] == [1, 2, 4])
}
"#,
    );
    assert!(out.trap.is_none());
    // sum of squares 0..12 = 506, + 999 = 1505
    assert_eq!(out.stdout, "12\n121\n1505\ntrue\ntrue\ntrue\nfalse\n");

    // Out-of-bounds index must trap identically on WASM and Native
    let oob = eval_parity(
        r#"
fn main() [io] {
    let xs = [10, 20]
    println(xs[5])
}
"#,
    );
    assert!(
        oob.trap
            .as_deref()
            .is_some_and(|m| m.contains("list index out of bounds")),
        "expected list OOB trap, got {oob:?}"
    );
}

#[test]
fn parity_map_operations_and_growth() {
    let out = eval_parity(
        r#"
fn main() [io] {
    let m: Map<str, i64> = map_new()
    map_set(m, "a", 1)
    map_set(m, "b", 2)
    map_set(m, "c", 3)
    map_set(m, "d", 4)
    map_set(m, "e", 5)
    map_set(m, "b", 200)
    println(map_len(m))
    println(map_has(m, "e"))
    println(map_get(m, "b") == some(200))
    println(map_remove(m, "c") == some(3))
    println(map_len(m))
    println(map_get(m, "c") == none)
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "5\ntrue\ntrue\ntrue\n4\ntrue\n");
}

#[test]
fn parity_rc_arena_buffer_and_unsafe_pointers() {
    let out = eval_parity(
        r#"
fn copy_and_xor(dst: Buffer, src: Buffer, len: u64) -> u64 [unsafe] {
    let d = buf_ptr(dst)
    let s = buf_ptr(src)
    mem_copy(d, s, len)
    let mut x: u64 = 0
    for i in 0..4 {
        x = x ^ ptr_read_u8(ptr_offset(d, i))
    }
    x
}

fn main() [io, unsafe] {
    // Deterministic Rc<T>
    let r = rc_new(77)
    let r2 = rc_clone(r)
    println(rc_count(r))
    println(rc_get(r2))
    println(rc_drop(r2))
    println(rc_drop(r))

    // Zero-GC Arena + Buffer + [unsafe]
    let arena = arena_new(128)
    let a = arena_alloc(arena, 16)
    let b = arena_alloc(arena, 16)
    println(arena_used(arena))
    buf_set_u8(a, 0, 0x10)
    buf_set_u8(a, 1, 0x20)
    buf_set_u8(a, 2, 0x05)
    buf_set_u8(a, 3, 0x00)
    println(copy_and_xor(b, a, 4))
    buf_set_i64(b, 8, -987654321)
    println(buf_get_i64(b, 8))
    arena_reset(arena)
    println(arena_used(arena))
}
"#,
    );
    assert!(out.trap.is_none());
    // 0x10 ^ 0x20 ^ 0x05 = 0x35 = 53
    assert_eq!(out.stdout, "2\n77\n1\n0\n32\n53\n-987654321\n0\n");

    // Reading a dropped Rc must trap identically on both backends
    let dropped_rc = eval_parity(
        r#"
fn main() [io] {
    let r = rc_new(10)
    let _ = rc_drop(r)
    println(rc_get(r))
}
"#,
    );
    assert!(
        dropped_rc
            .trap
            .as_deref()
            .is_some_and(|m| m.contains("dropped Rc")),
        "expected dropped Rc trap, got {dropped_rc:?}"
    );
}

#[test]
fn diagnostics_reject_unsafe_call_from_pure_function() {
    let src = r#"
fn sneak_ptr(b: Buffer) -> u64 [pure] {
    buf_ptr(b)
}
"#;
    let (_, _, diags) = check_source(src);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].code, "E0302");
    assert_eq!(diags[0].category, DiagnosticCategory::EffectViolation);
    assert!(diags[0].suggested_patches[0].with.contains("[unsafe]"));
}

#[test]
fn contract_fuzzer_verifies_valid_contracts_and_catches_bugs() {
    // 1. Valid contracted example (`transfer.ia`) passes 64 fuzz cases on BOTH backends
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let transfer_src = std::fs::read_to_string(root.join("examples/transfer.ia")).unwrap();
    let (prog, checked, diags) = check_source(&transfer_src);
    assert!(diags.is_empty());
    let ir = ia_ir::lower(&prog, &checked);

    let report = ia_runtime::fuzz::fuzz_contracts(
        &prog,
        &checked,
        &ir,
        &ia_runtime::fuzz::FuzzConfig {
            cases_per_fn: 64,
            seed: 42,
            target: ia_runtime::fuzz::FuzzTarget::Both,
        },
    )
    .expect("fuzz_contracts failed");
    assert!(report.ok, "transfer.ia fuzz failed: {report:#?}");
    assert_eq!(report.functions_fuzzed, 2);
    assert!(report.total_passed > 50);

    // 2. Buggy function with broken postcondition is caught automatically with a counterexample!
    let buggy_src = r#"
pub fn buggy_clamp(x: i64, lo: i64, hi: i64) -> i64 [pure]
    requires(lo <= hi)
    ensures(res => res >= lo && res <= hi)
{
    if x < lo {
        return lo
    }
    // BUG: forgot to clamp upper bound `x > hi`!
    x
}
"#;
    let (bprog, bchecked, bdiags) = check_source(buggy_src);
    assert!(bdiags.is_empty());
    let bir = ia_ir::lower(&bprog, &bchecked);
    let breport = ia_runtime::fuzz::fuzz_contracts(
        &bprog,
        &bchecked,
        &bir,
        &ia_runtime::fuzz::FuzzConfig {
            cases_per_fn: 64,
            seed: 42,
            target: ia_runtime::fuzz::FuzzTarget::Both,
        },
    )
    .expect("buggy fuzz run failed");
    assert!(!breport.ok, "fuzzer should have caught buggy_clamp");
    assert_eq!(breport.total_failed, 1);
    let ce = breport.functions[0]
        .counterexample
        .as_ref()
        .expect("expected counterexample");
    assert!(ce.error.contains("postcondition"));
}

#[test]
fn parity_collections_and_memory_example_and_aot() {
    let _guard = spawn_lock();
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let src = std::fs::read_to_string(root.join("examples/collections_and_memory.ia"))
        .expect("read collections_and_memory.ia");
    let (prog, checked, diags) = check_source(&src);
    assert!(diags.is_empty(), "diagnostics: {diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);

    let main_out = run_parity(&ir, "main").expect("main parity");
    assert!(main_out.trap.is_none());
    assert!(main_out.stdout.contains("List sum: 105"));
    assert!(main_out.stdout.contains("Unsafe XOR checksum: 255"));

    for t in &ir.tests {
        let tout = run_parity(&ir, &t.export_name).expect("test parity");
        assert!(tout.trap.is_none(), "test `{}` failed: {:?}", t.display_name, tout.trap);
    }

    let frep = ia_runtime::fuzz::fuzz_contracts(
        &prog,
        &checked,
        &ir,
        &ia_runtime::fuzz::FuzzConfig {
            cases_per_fn: 48,
            seed: 7,
            target: ia_runtime::fuzz::FuzzTarget::Both,
        },
    )
    .expect("fuzz collections_and_memory.ia");
    assert!(frep.ok, "fuzz failed: {frep:#?}");
    assert_eq!(frep.functions_fuzzed, 2);
}

#[test]
fn parity_strings_conversions_and_html_dsl() {
    let out = eval_parity(
        r#"
fn main() [io] {
    println(str_concat("Hello, ", "IA!"))
    println("a" + "b" + "c")
    println(str_concat("", ""))
    println(str_eq("same", "sa" + "me"))
    println(str_eq("same", "diff"))
    println(i64_to_str(0))
    println(i64_to_str(42))
    println(i64_to_str(-123456))
    // i64::MIN without literal overflow: (-9223372036854775807 - 1)
    let min_i64 = -9223372036854775807 - 1
    println(i64_to_str(min_i64))
    let big_u: u64 = 1844674407370955161
    println(u64_to_str(big_u))
    println(bool_to_str(true))
    println(bool_to_str(false))

    // Pure HTML DSL + XSS escaping
    let escaped = text("<script>alert(\"x&y'z\")</script>")
    println(html_to_str(escaped))
    let card = div(attr("class", "box"), [
        h1("Title & Co"),
        p("Count: " + i64_to_str(7)),
        btn("+1", "Inc"),
        el("section", on_click("go"), [span("", [text("ok")])]),
    ])
    println(html_to_str(card))
    println(card == div(attr("class", "box"), [
        h1("Title & Co"),
        p("Count: 7"),
        btn("+1", "Inc"),
        el("section", on_click("go"), [span("", [text("ok")])]),
    ]))
}
"#,
    );
    assert!(out.trap.is_none(), "unexpected trap: {:?}", out.trap);
    assert_eq!(
        out.stdout,
        concat!(
            "Hello, IA!\n",
            "abc\n",
            "\n",
            "true\n",
            "false\n",
            "0\n",
            "42\n",
            "-123456\n",
            "-9223372036854775808\n",
            "1844674407370955161\n",
            "true\n",
            "false\n",
            "&lt;script&gt;alert(&quot;x&amp;y&#39;z&quot;)&lt;/script&gt;\n",
            "<div class=\"box\"><h1>Title &amp; Co</h1><p>Count: 7</p><button data-ia-click=\"Inc\">+1</button><section data-ia-click=\"go\"><span>ok</span></section></div>\n",
            "true\n",
        )
    );
}

#[test]
fn parity_mvu_counter_example_wasm_exports_and_fuzz() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let src = std::fs::read_to_string(root.join("examples/counter_mvu.ia"))
        .expect("read counter_mvu.ia");
    let (prog, checked, diags) = check_source(&src);
    assert!(diags.is_empty(), "counter_mvu diagnostics: {diags:#?}");
    assert!(checked.hot_reload_structs.contains("State"));

    let ir = ia_ir::lower(&prog, &checked);
    assert!(ir.has_mvu, "counter_mvu should synthesize MVU exports");

    // 1. Parity on main + inline tests
    let main_out = run_parity(&ir, "main").expect("counter_mvu main parity");
    assert!(main_out.trap.is_none());
    assert!(main_out.stdout.contains("ia-card"));
    assert!(main_out.stdout.contains("data-ia-click=\"Inc\""));
    for t in &ir.tests {
        let tout = run_parity(&ir, &t.export_name).expect("counter_mvu test parity");
        assert!(tout.trap.is_none(), "test `{}` failed: {:?}", t.display_name, tout.trap);
    }

    // 2. Contract fuzzing on MVU pure functions (`update` and `view`)
    let frep = ia_runtime::fuzz::fuzz_contracts(
        &prog,
        &checked,
        &ir,
        &ia_runtime::fuzz::FuzzConfig {
            cases_per_fn: 48,
            seed: 99,
            target: ia_runtime::fuzz::FuzzTarget::Both,
        },
    )
    .expect("fuzz counter_mvu");
    assert!(frep.ok, "counter_mvu fuzz failed: {frep:#?}");
    assert_eq!(frep.functions_fuzzed, 2);

    // 3. Exercise synthesized WASM MVU runtime ABI directly via Wasmtime!
    let wasm_bytes = ia_codegen_wasm::compile_wasm(&ir).expect("compile MVU wasm");
    let engine = wasmtime::Engine::default();
    let module = wasmtime::Module::new(&engine, &wasm_bytes).expect("wasmtime module");
    let mut linker = wasmtime::Linker::<()>::new(&engine);
    linker.func_wrap("env", "print_i64", |_: i64| {}).unwrap();
    linker.func_wrap("env", "print_u64", |_: i64| {}).unwrap();
    linker.func_wrap("env", "print_f64", |_: f64| {}).unwrap();
    linker.func_wrap("env", "print_bool", |_: i64| {}).unwrap();
    linker.func_wrap("env", "print_str", |_: i64| {}).unwrap();
    linker.func_wrap("env", "print_newline", || {}).unwrap();
    linker.func_wrap("env", "trap", |_: i64| {}).unwrap();

    let mut store = wasmtime::Store::new(&engine, ());
    let inst = linker.instantiate(&mut store, &module).expect("instantiate");
    let mem = inst.get_memory(&mut store, "memory").expect("memory");
    let f_meta = inst.get_typed_func::<(), i64>(&mut store, "__ia_mvu_meta").unwrap();
    let f_init = inst.get_typed_func::<(), i64>(&mut store, "__ia_mvu_init").unwrap();
    let f_view = inst.get_typed_func::<i64, i64>(&mut store, "__ia_mvu_view").unwrap();
    let f_disp = inst.get_typed_func::<(i64, i64, i64), i64>(&mut store, "__ia_mvu_dispatch").unwrap();
    let f_alloc_str = inst.get_typed_func::<i64, i64>(&mut store, "__ia_mvu_alloc_str").unwrap();

    let read_str = |store: &wasmtime::Store<()>, ptr: i64| -> String {
        let data = mem.data(store);
        let addr = ptr as usize;
        let len = i64::from_le_bytes(data[addr..addr + 8].try_into().unwrap()) as usize;
        String::from_utf8_lossy(&data[addr + 8..addr + 8 + len]).into_owned()
    };

    let meta_ptr = f_meta.call(&mut store, ()).unwrap();
    let meta = read_str(&store, meta_ptr);
    assert!(meta.contains("\"state_struct\":\"State\""), "meta: {meta}");
    assert!(meta.contains("\"hot_reload\":true"), "meta: {meta}");

    let s0 = f_init.call(&mut store, ()).unwrap();
    let html0_ptr = f_view.call(&mut store, s0).unwrap();
    let html0 = read_str(&store, html0_ptr);
    assert!(html0.contains(">0<"), "initial html: {html0}");

    // Dispatch "Inc" twice
    let write_str = |store: &mut wasmtime::Store<()>, s: &str| -> i64 {
        let ptr = f_alloc_str.call(&mut *store, s.len() as i64).unwrap();
        mem.data_mut(store)[ptr as usize + 8..ptr as usize + 8 + s.len()]
            .copy_from_slice(s.as_bytes());
        ptr
    };
    let inc_ptr = write_str(&mut store, "Inc");
    let s1 = f_disp.call(&mut store, (s0, inc_ptr, 0)).unwrap();
    let s2 = f_disp.call(&mut store, (s1, inc_ptr, 0)).unwrap();
    let html2_ptr = f_view.call(&mut store, s2).unwrap();
    let html2 = read_str(&store, html2_ptr);
    assert!(html2.contains(">2<"), "after 2x Inc html: {html2}");
}

#[test]
fn diagnostics_enforce_hot_reload_invariants() {
    // 1. Non-serializable Arena field in @hot_reload struct
    let bad_state = r#"
@hot_reload
struct State {
    arena: Arena,
}
"#;
    let (_, _, diags) = check_source(bad_state);
    assert!(
        diags.iter().any(|d| d.code == "E0402"),
        "expected E0402 for Arena in @hot_reload struct, got {diags:#?}"
    );

    // 2. Non-pure update() alongside @hot_reload struct
    let impure_mvu = r#"
@hot_reload
struct State { count: i64 }

fn update(s: State, ev: str) -> State [io] {
    println(ev)
    s
}
"#;
    let (_, _, diags2) = check_source(impure_mvu);
    assert!(
        diags2.iter().any(|d| d.code == "E0304"),
        "expected E0304 for impure MVU update, got {diags2:#?}"
    );

    // 3. No duplicate E0304 when @hot_reload appears on BOTH struct and MVU function
    let dup_mvu = r#"
@hot_reload
struct State { count: i64 }

@hot_reload
fn update(s: State, ev: str) -> State [io] {
    println(ev)
    s
}
"#;
    let (_, _, diags3) = check_source(dup_mvu);
    let e0304_count = diags3.iter().filter(|d| d.code == "E0304").count();
    assert_eq!(
        e0304_count, 1,
        "expected exactly one E0304 diagnostic, got {diags3:#?}"
    );
}

#[test]
fn parity_mvu_f64_multi_arg_events_and_html_fuzzer() {
    let src = r#"
@hot_reload
pub struct State {
    score: i64,
    rate: f64,
}

pub enum Event {
    SetRate(f64),
    Move(i64, i64),
}

pub fn init() -> State [pure] {
    State { score: 0, rate: 1.0 }
}

pub fn update(s: State, ev: Event) -> State [pure] {
    match ev {
        Event::SetRate(r) => State { score: s.score, rate: r },
        Event::Move(dx, dy) => State { score: s.score + dx + dy, rate: s.rate },
    }
}

pub fn view(s: State) -> Html [pure] {
    text(i64_to_str(s.score))
}

pub fn wrap_html(content: Html) -> Html [pure]
    ensures(out => str_len(html_to_str(out)) >= str_len(html_to_str(content)) + 11)
{
    div("", [content])
}
"#;
    let (prog, checked, diags) = check_source(src);
    assert!(diags.is_empty(), "diags: {diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);

    // 1. Contract fuzzer exercises `wrap_html(content: Html)` on BOTH backends
    let frep = ia_runtime::fuzz::fuzz_contracts(
        &prog,
        &checked,
        &ir,
        &ia_runtime::fuzz::FuzzConfig {
            cases_per_fn: 16,
            seed: 7,
            target: ia_runtime::fuzz::FuzzTarget::Both,
        },
    )
    .expect("fuzz Html parameter");
    assert!(frep.ok, "Html fuzz failed: {frep:#?}");
    assert_eq!(frep.functions_fuzzed, 1);

    // 2. Verify WASM __ia_mvu_dispatch preserves f64 IEEE-754 bits and __ia_mvu_update handles multi-arg Event::Move
    let wasm_bytes = ia_codegen_wasm::compile_wasm(&ir).expect("compile wasm");
    let engine = wasmtime::Engine::default();
    let module = wasmtime::Module::new(&engine, &wasm_bytes).expect("module");
    let mut linker = wasmtime::Linker::<()>::new(&engine);
    linker.func_wrap("env", "print_i64", |_: i64| {}).unwrap();
    linker.func_wrap("env", "print_u64", |_: i64| {}).unwrap();
    linker.func_wrap("env", "print_f64", |_: f64| {}).unwrap();
    linker.func_wrap("env", "print_bool", |_: i64| {}).unwrap();
    linker.func_wrap("env", "print_str", |_: i64| {}).unwrap();
    linker.func_wrap("env", "print_newline", || {}).unwrap();
    linker.func_wrap("env", "trap", |_: i64| {}).unwrap();

    let mut store = wasmtime::Store::new(&engine, ());
    let inst = linker.instantiate(&mut store, &module).unwrap();
    let mem = inst.get_memory(&mut store, "memory").unwrap();
    let f_init = inst.get_typed_func::<(), i64>(&mut store, "__ia_mvu_init").unwrap();
    let f_disp = inst.get_typed_func::<(i64, i64, i64), i64>(&mut store, "__ia_mvu_dispatch").unwrap();
    let f_upd = inst.get_typed_func::<(i64, i64), i64>(&mut store, "__ia_mvu_update").unwrap();
    let f_alloc = inst.get_typed_func::<i64, i64>(&mut store, "__ia_mvu_alloc").unwrap();
    let f_alloc_str = inst.get_typed_func::<i64, i64>(&mut store, "__ia_mvu_alloc_str").unwrap();

    let s0 = f_init.call(&mut store, ()).unwrap();
    let act_name = "SetRate";
    let act_ptr = f_alloc_str.call(&mut store, act_name.len() as i64).unwrap();
    mem.data_mut(&mut store)[act_ptr as usize + 8..act_ptr as usize + 8 + act_name.len()]
        .copy_from_slice(act_name.as_bytes());
    let s1 = f_disp
        .call(&mut store, (s0, act_ptr, 3.5_f64.to_bits() as i64))
        .unwrap();
    let rate_bits = u64::from_le_bytes(
        mem.data(&store)[s1 as usize + 8..s1 as usize + 16]
            .try_into()
            .unwrap(),
    );
    assert_eq!(f64::from_bits(rate_bits), 3.5);

    // Construct Event::Move(10, 25) -> tag=1, field0=10, field1=25
    let ev_ptr = f_alloc.call(&mut store, 24).unwrap();
    let base = ev_ptr as usize;
    mem.data_mut(&mut store)[base..base + 8].copy_from_slice(&1_i64.to_le_bytes());
    mem.data_mut(&mut store)[base + 8..base + 16].copy_from_slice(&10_i64.to_le_bytes());
    mem.data_mut(&mut store)[base + 16..base + 24].copy_from_slice(&25_i64.to_le_bytes());
    let s2 = f_upd.call(&mut store, (s1, ev_ptr)).unwrap();
    let score = i64::from_le_bytes(
        mem.data(&store)[s2 as usize..s2 as usize + 8]
            .try_into()
            .unwrap(),
    );
    assert_eq!(score, 35);
}

#[test]
fn parity_v2_generics_traits_methods_and_diagnostics() {
    let out = eval_parity(
        r#"
trait Show {
    fn show(self) -> str [pure]
    fn bracketed(self) -> str [pure] {
        f"<{self.show()}>"
    }
}

struct Boxed<T> {
    val: T,
}

enum Either<L, R> {
    Left(L),
    Right(R),
}

struct Counter {
    n: i64,
}

impl Show for Counter {
    fn show(self) -> str [pure] {
        f"cnt={self.n}"
    }
}

impl Counter {
    fn add(self, delta: i64) -> Counter [pure] {
        Counter { n: self.n + delta }
    }
}

fn id<T>(x: T) -> T [pure] {
    x
}

fn render<T: Show>(x: T) -> str [pure] {
    x.bracketed()
}

fn unwrap_either<L, R>(e: Either<L, R>, fallback: R) -> R [pure] {
    match e {
        Either::Left(_) => fallback,
        Either::Right(r) => r,
    }
}

fn main() [io] {
    let b = Boxed<str> { val: id::<str>("generic") }
    let c = Counter { n: 10 }.add(5)
    let e1: Either<i64, str> = Either<i64, str>::Right("yes")
    let e2: Either<i64, str> = Either<i64, str>::Left(99)
    println(b.val)
    println(render(c))
    println(unwrap_either::<i64, str>(e1, "no"))
    println(unwrap_either::<i64, str>(e2, "fallback"))
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "generic\n<cnt=15>\nyes\nfallback\n");

    // E0210: unsatisfied trait bound
    let (_, _, bad_bound) = check_source(
        r#"
trait Show {
    fn show(self) -> str [pure]
}
struct Plain { x: i64 }
fn render<T: Show>(v: T) -> str [pure] {
    v.show()
}
fn main() [io] {
    println(render(Plain { x: 1 }))
}
"#,
    );
    assert!(
        bad_bound.iter().any(|d| d.code == "E0210"),
        "expected E0210, got {bad_bound:#?}"
    );

    // E0211: missing required trait method in impl
    let (_, _, missing_method) = check_source(
        r#"
trait Show {
    fn show(self) -> str [pure]
}
struct Item { x: i64 }
impl Show for Item {
}
"#,
    );
    assert!(
        missing_method.iter().any(|d| d.code == "E0211"),
        "expected E0211, got {missing_method:#?}"
    );
}

#[test]
fn parity_v2_closures_higher_order_and_named_fn_values() {
    let out = eval_parity(
        r#"
fn apply_twice(x: i64, f: fn(i64) -> i64 [pure]) -> i64 [pure] {
    f(f(x))
}

fn triple(n: i64) -> i64 [pure] {
    n * 3
}

fn main() [io] {
    let offset = 10
    let add_off = |x: i64| x + offset
    println(apply_twice(5, add_off))
    println(apply_twice(2, triple))

    let xs = [1, 2, 3, 4, 5, 6]
    let factor = 10
    let evens = list_filter(xs, |n: i64| n % 2 == 0)
    let scaled = list_map(evens, |n: i64| n * factor)
    let sum = list_fold(scaled, 0, |acc: i64, v: i64| acc + v)
    println(sum)
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "25\n18\n120\n");
}

#[test]
fn parity_v2_fstrings_string_stdlib_and_match_guards_struct_patterns() {
    let out = eval_parity(
        r#"
struct Point {
    x: i64,
    y: i64,
}

fn classify(p: Point) -> str [pure] {
    match p {
        Point { x: 0, y: 0 } => "origin",
        Point { x: a, y: b } if a == b => f"diag:{a}",
        Point { x: a, y: b } => f"({a},{b})",
    }
}

fn main() [io] {
    let s = "  hello,ia,v2  "
    let t = str_trim(s)
    println(t)
    println(str_slice(t, 0, 5))
    println(str_contains(t, "ia"))
    println(str_starts_with(t, "hello"))
    println(str_ends_with(t, "v2"))
    println(str_replace("foo-bar-foo", "foo", "baz"))
    match str_index_of(t, "ia") {
        some(pos) => println(pos),
        none => println(-1),
    }
    let parts = str_split(t, ",")
    println(list_len(parts))
    println(match str_parse_i64("-42") { ok(n) => n, err(_) => 0 })
    println(match str_parse_i64("abc") { ok(_) => 1, err(_) => -999 })
    println(f"pi={f64_to_str(3.5)} ok={true}")
    println(classify(Point { x: 0, y: 0 }))
    println(classify(Point { x: 7, y: 7 }))
    println(classify(Point { x: 3, y: 8 }))
}
"#,
    );
    assert!(out.trap.is_none());
    assert_eq!(
        out.stdout,
        "hello,ia,v2\nhello\ntrue\ntrue\ntrue\nbaz-bar-baz\n6\n3\n-42\n-999\npi=3.5 ok=true\norigin\ndiag:7\n(3,8)\n"
    );
}

#[test]
fn parity_v2_fs_and_io_clock_env_and_effect_diagnostics() {
    let tmp = std::env::temp_dir().join(format!("ia_v2_fs_{}.txt", std::process::id()));
    let path_str = tmp.to_string_lossy().replace('\\', "/");
    let src = format!(
        r#"
fn main() [fs, io] {{
    let p = "{path_str}"
    let _ = fs_write(p, "hello-fs-v2")
    println(fs_exists(p))
    match fs_read(p) {{
        ok(txt) => println(txt),
        err(e) => println(e),
    }}
    let _ = fs_remove(p)
    println(fs_exists(p))
    println(clock_ms() > 1000000000000)
    match env_get("PATH") {{
        some(v) => println(str_len(v) > 0),
        none => println(false),
    }}
}}
"#
    );
    let out = eval_parity(&src);
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "true\nhello-fs-v2\nfalse\ntrue\ntrue\n");

    // E0302 when calling fs_exists without [fs]
    let (_, _, diags) = check_source(
        r#"
fn nope(p: str) -> bool [pure] {
    fs_exists(p)
}
"#,
    );
    assert!(diags.iter().any(|d| d.code == "E0302"), "{diags:#?}");
}

#[test]
fn parity_v2_net_http_get_against_local_tcp_server() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test server");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        // Accept 2 connections: one for WASM, one for Cranelift Native
        for _ in 0..2 {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut req_buf = [0u8; 512];
                let _ = sock.read(&mut req_buf);
                let _ = sock.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello-ia-v2",
                );
            }
        }
    });

    let src = format!(
        r#"
fn main() [net, io] {{
    match net_http_get("http://127.0.0.1:{port}/ping") {{
        ok(body) => println(body),
        err(e) => println(f"err:{{e}}"),
    }}
}}
"#
    );
    let out = eval_parity(&src);
    handle.join().unwrap();
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "hello-ia-v2\n");
}

#[test]
fn parity_v2_extern_c_ffi_aot_and_unsafe_diagnostic() {
    let _guard = spawn_lock();
    let src = r#"
extern "C" fn sqrt(x: f64) -> f64 [unsafe]
extern "C" fn labs(x: i64) -> i64 [unsafe]
extern "C" fn strlen(s: u64) -> i64 [unsafe]

fn c_str_len_demo() -> i64 [unsafe] {
    let b = buf_new(4)
    buf_set_u8(b, 0, 65)
    buf_set_u8(b, 1, 66)
    buf_set_u8(b, 2, 67)
    buf_set_u8(b, 3, 0)
    let len = strlen(buf_ptr(b))
    buf_free(b)
    len
}

fn main() [io, unsafe] {
    println(f64_to_str(sqrt(81.0)))
    println(labs(-12345))
    println(c_str_len_demo())
}
"#;
    let out = eval_parity(src);
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "9.0\n12345\n3\n");

    // Also verify AOT native compilation + linking + execution of extern "C" FFI
    let (prog, checked, diags) = check_source(src);
    assert!(diags.is_empty(), "{diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);
    let obj = ia_codegen_cranelift::compile_object(&ir).expect("compile_object extern C");
    let exe_path = std::env::temp_dir().join(format!("ia_v2_ffi_aot_{}", std::process::id()));
    let bin = ia_codegen_cranelift::link_native_executable(&obj, &exe_path).expect("link AOT ffi");
    let run = std::process::Command::new(&bin).output().expect("run AOT ffi");
    let _ = std::fs::remove_file(&bin);
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), out.stdout);

    // E0305: extern "C" fn declared without [unsafe]
    let (_, _, bad_ffi) = check_source(
        r#"
extern "C" fn fabs(x: f64) -> f64 [pure]
"#,
    );
    assert!(bad_ffi.iter().any(|d| d.code == "E0305"), "{bad_ffi:#?}");
}

#[test]
fn parity_v2_memory_reclamation_drop_and_zero_leak_loop() {
    let out = eval_parity(
        r#"
struct Token {
    id: i64,
}

impl Drop for Token {
    fn drop(self) [io] {
        println(f"drop:{self.id}")
    }
}

fn scope_test() [io] {
    let a = Token { id: 1 }
    let b = Token { id: 2 }
    let moved = a
    println(f"moved:{moved.id}")
    println(f"stay:{b.id}")
}

fn leak_check() -> i64 [pure] {
    let allocs0 = heap_live_allocs()
    let bytes0 = heap_live_bytes()
    for i in 0..2000 {
        let b = buf_new(128)
        buf_set_i64(b, 0, i)
        let xs = [i, i + 1, i + 2]
        let m: Map<i64, i64> = map_new()
        map_set(m, 42, list_len(xs))
        let ar = arena_new(64)
        let _ = arena_cap(ar)
    }
    let da = heap_live_allocs() - allocs0
    let db = heap_live_bytes() - bytes0
    da * 100000 + db
}

fn rc_free_check() -> i64 [pure] {
    let a0 = heap_live_allocs()
    let r1 = rc_new(77)
    let r2 = rc_clone(r1)
    let _ = rc_drop(r2)
    let _ = rc_drop(r1)
    heap_live_allocs() - a0
}

fn main() [io] {
    scope_test()
    println(f"loop_delta={leak_check()}")
    println(f"rc_delta={rc_free_check()}")
}
"#,
    );
    assert!(out.trap.is_none());
    // `moved` (id=1) is registered after `b` (id=2), so LIFO drops `1` then `2`, and original `a` is moved so NOT dropped twice!
    assert_eq!(
        out.stdout,
        "moved:1\nstay:2\ndrop:1\ndrop:2\nloop_delta=0\nrc_delta=0\n"
    );
}

#[test]
fn v2_ir_optimizer_folds_constants_and_eliminates_dead_functions() {
    let src = r#"
fn unused_dead_helper(n: i64) -> i64 [pure] {
    n * 999
}

pub fn folded() -> i64 [pure] {
    let x = 2 + 3 * 4
    if true {
        x + 1
    } else {
        9999
    }
}

fn main() [io] {
    println(folded())
}
"#;
    let (prog, checked, diags) = check_source(src);
    assert!(diags.is_empty(), "{diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);

    assert!(
        !ir.functions.iter().any(|f| f.name == "unused_dead_helper"),
        "dead private helper should be eliminated by IR DCE"
    );
    let ir_text = format!("{ir}");
    assert!(
        ir_text.contains("ConstI64(14)"),
        "expected `2 + 3 * 4` constant-folded to `ConstI64(14)` in IR:\n{ir_text}"
    );
    assert!(
        !ir_text.contains("9999"),
        "dead `else` branch constant 9999 should be eliminated in IR:\n{ir_text}"
    );

    let out = run_parity(&ir, "main").unwrap();
    assert_eq!(out.stdout, "15\n");
}

#[test]
fn parity_v2_examples_systems_v2_and_multi_file_app() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();

    // 1. examples/systems_v2.ia tests, main(), and fuzzer
    let v2_src = std::fs::read_to_string(root.join("examples/systems_v2.ia")).unwrap();
    let (prog, checked, diags) = check_source(&v2_src);
    assert!(diags.is_empty(), "systems_v2 diags: {diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);

    let main_out = run_parity(&ir, "main").expect("systems_v2 main parity");
    assert!(main_out.trap.is_none());
    assert!(main_out.stdout.contains("leak_delta=0"), "{}", main_out.stdout);

    let test_entries: Vec<String> = ir.tests.iter().map(|t| t.export_name.clone()).collect();
    let test_outcomes = ia_runtime::run_parity_batch(&ir, &test_entries).unwrap();
    for (entry, out) in test_entries.iter().zip(test_outcomes.iter()) {
        assert!(out.trap.is_none(), "test `{entry}` trapped: {out:?}");
    }

    let frep = ia_runtime::fuzz::fuzz_contracts(
        &prog,
        &checked,
        &ir,
        &ia_runtime::fuzz::FuzzConfig {
            cases_per_fn: 32,
            seed: 2026,
            target: ia_runtime::fuzz::FuzzTarget::Both,
        },
    )
    .expect("systems_v2 fuzz");
    assert!(frep.ok, "systems_v2 fuzz failed: {frep:#?}");
    assert!(frep.functions_fuzzed >= 1);

    // 2. examples/multi_file_app project loading & parity
    let loaded = ia_project::load_from_path(&root.join("examples/multi_file_app"))
        .expect("load multi_file_app");
    let m_diags = loaded.diagnostics.clone();
    assert!(m_diags.is_empty(), "multi_file_app parse diags: {m_diags:#?}");
    let m_checked = ia_typeck::check(&loaded.program, &loaded.entry_source, &loaded.entry_file);
    assert!(m_checked.diagnostics.is_empty(), "{:#?}", m_checked.diagnostics);
    let m_ir = ia_ir::lower(&loaded.program, &m_checked);
    let m_out = run_parity(&m_ir, "main").expect("multi_file_app main parity");
    assert!(m_out.trap.is_none());
    assert_eq!(m_out.stdout, "count=4, total=100\n");

    let m_tests: Vec<String> = m_ir.tests.iter().map(|t| t.export_name.clone()).collect();
    let m_test_outcomes = ia_runtime::run_parity_batch(&m_ir, &m_tests).unwrap();
    assert_eq!(m_tests.len(), 1);
    assert!(m_test_outcomes[0].trap.is_none());
}

#[test]
fn parity_v3_tuples_if_let_and_closure_inference() {
    let src = r#"
pub enum BoxedVal {
    Num(i64),
    Pair((i64, str)),
    Empty,
}

pub fn swap_pair(p: (i64, str)) -> (str, i64) [pure] {
    let (n, s) = p
    (s, n * 2)
}

pub fn nested_tuple() -> ((i64, i64), str) [pure] {
    ((10, 32), "ok")
}

pub fn unwrap_or_zero(opt: Option<i64>) -> i64 [pure] {
    if let some(v) = opt {
        return v + 1
    }
    0
}

pub fn tuple_contract(p: (i64, i64)) -> i64 [pure]
    requires(p.0 >= 0 && p.0 <= 100 && p.1 >= 0 && p.1 <= 100)
    ensures(r => r == p.0 + p.1)
{
    let (a, b) = p
    a + b
}

pub fn main() [io] {
    let (tag, dbl) = swap_pair((21, "ia"))
    let nt = nested_tuple()
    let nested_sum = nt.0.0 + nt.0.1

    let xs = [1, 2, 3, 4, 5]
    let mapped = list_map(xs, |x| x * 10)
    let found = list_find(mapped, |v| v > 25)
    let has_big = list_any(mapped, |v| v == 50)
    let all_pos = list_all(mapped, |v| v > 0)

    let v_str = if let some(x) = found { i64_to_str(x) } else { "none" }
    let u1 = unwrap_or_zero(some(41))
    let u2 = unwrap_or_zero(none)

    let box1 = BoxedVal::Pair((7, "seven"))
    let box_txt = if let BoxedVal::Pair((k, s)) = box1 {
        f"{k}:{s}"
    } else {
        "nope"
    }

    assert (1, "a") == (1, "a")
    assert (1, "a") != (2, "a")
    println(f"{tag}:{dbl}:{nested_sum}:{v_str}:{has_big}:{all_pos}:{u1}:{u2}:{box_txt}")
}
"#;
    let (prog, checked, diags) = check_source(src);
    assert!(diags.is_empty(), "diags: {diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);
    let out = run_parity(&ir, "main").unwrap();
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "ia:42:42:30:true:true:42:0:7:seven\n");

    let fuzz = ia_runtime::fuzz::fuzz_contracts(
        &prog,
        &checked,
        &ir,
        &ia_runtime::fuzz::FuzzConfig {
            cases_per_fn: 32,
            seed: 99,
            target: ia_runtime::fuzz::FuzzTarget::Both,
        },
    )
    .unwrap();
    assert!(fuzz.ok, "tuple contract fuzz failed: {fuzz:#?}");
    assert_eq!(fuzz.functions_fuzzed, 1);
}

#[test]
fn parity_v3_derive_show_json_and_stdlib_crypto() {
    let src = r#"
@derive(Show, Json)
pub struct User {
    id: i64,
    name: str,
    score: f64,
    active: bool,
}

pub fn main() [io] {
    let u = User { id: 7, name: "Ada \"Lovelace\"", score: 98.5, active: true }
    let shown = u.to_str()
    let js = u.to_json()
    let valid = json_is_valid(js)
    let parsed_name = match json_get_str(js, "name") { ok(s) => s, err(_) => "bad" }
    let parsed_id = match json_get_i64(js, "id") { ok(n) => n, err(_) => -1 }
    let parsed_score = match json_get_f64(js, "score") { ok(f) => f, err(_) => 0.0 }
    let parsed_active = match json_get_bool(js, "active") { ok(b) => b, err(_) => false }

    let round = match User::from_json(js) {
        ok(u2) => u2.name + ":" + i64_to_str(u2.id),
        err(e) => "err:" + e,
    }

    let arr_items = match json_array_items("[10, 20, 30]") { ok(xs) => xs, err(_) => [] }
    let escaped = json_escape("a\"b\nc")

    let s_empty = hash_sha256("")
    let s_abc = hash_sha256("abc")
    let f64_h = hash_fnv64("hello")
    let r1 = rand_next(12345)
    let r2 = rand_next(12345)
    let up = str_to_upper("Abc!")
    let lo = str_to_lower("AbC!")
    let rep = str_repeat("ha", 3)
    let ch = match str_char_at("XYZ", 1) { some(b) => b, none => -1 }
    let pf = match str_parse_f64("-12.25") { ok(v) => v, err(_) => 0.0 }
    let fconv = i64_to_f64(7) + 0.5
    let iconv = f64_to_i64(-3.9)

    assert valid
    assert parsed_name == "Ada \"Lovelace\""
    assert parsed_id == 7
    assert parsed_score == 98.5
    assert parsed_active == true
    assert round == "Ada \"Lovelace\":7"
    assert list_len(arr_items) == 3
    assert str_contains(escaped, "\\n")
    assert s_empty == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    assert s_abc == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    assert f64_h != 0
    assert r1 == r2
    assert str_contains(shown, "User")
    println(f"{up}|{lo}|{rep}|{ch}|{pf}|{fconv}|{iconv}")
}
"#;
    let (prog, checked, diags) = check_source(src);
    assert!(diags.is_empty(), "diags: {diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);
    let out = run_parity(&ir, "main").unwrap();
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "ABC!|abc!|hahaha|89|-12.25|7.5|-3\n");
}

#[test]
fn parity_v3_concurrency_channels_and_zero_leak() {
    let src = r#"
pub fn run_once() -> i64 [pure] {
    let ch: Channel<i64> = chan_new()
    let t = spawn(|| {
        chan_send(ch, 19)
        chan_send(ch, 23)
        chan_close(ch)
        2
    })
    let n = join(t)
    let a = match chan_recv(ch) { some(v) => v, none => 0 }
    let b = match chan_recv(ch) { some(v) => v, none => 0 }
    let c = match chan_recv(ch) { some(v) => v, none => -1 }
    assert n == 2
    assert chan_is_closed(ch)
    assert chan_len(ch) == 0
    assert c == -1
    a + b
}

pub fn zero_leak_channel_and_spawn(idx: i64) -> i64 [pure] {
    let ch: Channel<i64> = chan_new()
    chan_send(ch, idx)
    chan_close(ch)
    let t = spawn(|| idx * 2)
    let v = join(t)
    assert task_is_done(t)
    v
}

pub fn main() [io] {
    let mut sum = 0
    for idx in 0..10 {
        sum = sum + run_once()
    }
    let base = heap_live_allocs()
    let mut clean_sum = 0
    for idx in 0..20 {
        clean_sum = clean_sum + zero_leak_channel_and_spawn(idx)
    }
    let leak = heap_live_allocs() - base
    println(f"sum={sum} clean={clean_sum} leak={leak}")
}
"#;
    let (prog, checked, diags) = check_source(src);
    assert!(diags.is_empty(), "diags: {diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);
    let out = run_parity(&ir, "main").unwrap();
    assert!(out.trap.is_none());
    assert_eq!(out.stdout, "sum=420 clean=380 leak=0\n");
}

#[test]
fn parity_v3_storage_fs_list_dir_and_loopback_http_server() {
    let _guard = spawn_lock();
    use ia_runtime::{run_module, Target};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    let tmp_dir = std::env::temp_dir().join(format!("ia_v3_fs_dir_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(tmp_dir.join("beta.txt"), "b").unwrap();
    std::fs::write(tmp_dir.join("alpha.txt"), "a").unwrap();
    let escaped_dir = tmp_dir.display().to_string().replace('\\', "\\\\");

    // Host server for testing `net_http_post` across WASM + Cranelift JIT
    let host_srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let host_port = host_srv.local_addr().unwrap().port();
    let host_srv_thread = std::thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut sock, _)) = host_srv.accept() {
                let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 1024];
                let mut expected_total: Option<usize> = None;
                while let Ok(n) = sock.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if expected_total.is_none()
                        && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let hdr = String::from_utf8_lossy(&raw[..pos]);
                        let cl = hdr
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    v.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        expected_total = Some(pos + 4 + cl);
                    }
                    if let Some(tot) = expected_total
                        && raw.len() >= tot
                    {
                        break;
                    }
                }
                let req = String::from_utf8_lossy(&raw);
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let resp_body = format!("posted:{body}");
                let msg = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(msg.as_bytes());
            }
        }
    });

    // Run WASM and Cranelift JIT sequentially, each on its own dedicated ephemeral port so
    // the second client can never race into the first listener's still-closing TCP backlog.
    let run_backend_check = |target: Target, run_idx: usize| -> (ia_runtime::RunOutcome, String) {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let ia_port = probe.local_addr().unwrap().port();
        drop(probe);

        let client_thread = std::thread::spawn(move || {
            let mut connected = None;
            for _ in 0..1000 {
                if let Ok(stream) = TcpStream::connect(("127.0.0.1", ia_port)) {
                    connected = Some(stream);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let mut sock = connected.expect("IA http_listen did not accept connection in time");
            let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(10)));
            let body = format!("req-{run_idx}");
            let raw_req = format!(
                "POST /items HTTP/1.1\r\nHost: 127.0.0.1:{ia_port}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(raw_req.as_bytes()).unwrap();
            let mut resp = String::new();
            sock.read_to_string(&mut resp).unwrap();
            resp
        });

        let src = format!(
            r#"
pub fn main() [io, fs, net] {{
    storage_set("theme", "dark")
    let t1 = match storage_get("theme") {{ some(v) => v, none => "miss" }}
    storage_remove("theme")
    let t2 = match storage_get("theme") {{ some(v) => v, none => "miss" }}

    let entries = match fs_list_dir("{escaped_dir}") {{ ok(xs) => xs, err(_) => [] }}
    let e0 = match list_get(entries, 0) {{ some(v) => v, none => "" }}
    let e1 = match list_get(entries, 1) {{ some(v) => v, none => "" }}

    let post_resp = match net_http_post("http://127.0.0.1:{host_port}/api", "hello-post", "text/plain") {{
        ok(s) => s,
        err(e) => "err:" + e,
    }}

    let srv = match http_listen("127.0.0.1:{ia_port}") {{ ok(s) => s, err(_) => -1 }}
    assert srv > 0
    assert http_local_port(srv) == {ia_port}
    let req = match http_accept(srv) {{ ok(r) => r, err(_) => -1 }}
    let m = http_req_method(req)
    let p = http_req_path(req)
    let b = http_req_body(req)
    let _ = http_respond(req, 201, "text/plain", f"{{m}}:{{p}}:{{b}}")
    http_close(srv)

    println(f"{{t1}}|{{t2}}|{{e0}},{{e1}}|{{post_resp}}|{{m}}:{{p}}")
}}
"#
        );

        let (prog, checked, diags) = check_source(&src);
        assert!(diags.is_empty(), "diags: {diags:#?}");
        let ir = ia_ir::lower(&prog, &checked);
        let out = run_module(&ir, "main", target).unwrap();
        let reply = client_thread.join().unwrap();
        (out, reply)
    };

    let (wasm_out, wasm_reply) = run_backend_check(Target::Wasm, 0);
    let (native_out, native_reply) = run_backend_check(Target::Native, 1);
    host_srv_thread.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);

    assert!(wasm_out.trap.is_none());
    assert!(native_out.trap.is_none());
    assert_eq!(wasm_out.stdout, native_out.stdout);
    assert_eq!(wasm_out.stdout, "dark|miss|alpha.txt,beta.txt|posted:hello-post|POST:/items\n");
    assert!(wasm_reply.contains("201 Created") && wasm_reply.ends_with("POST:/items:req-0"));
    assert!(native_reply.contains("201 Created") && native_reply.ends_with("POST:/items:req-1"));
}

#[test]
fn diagnostics_v3_e0401_match_exhaustiveness_patch() {
    let src = r#"
pub enum Color {
    Red,
    Green,
    Blue,
}

pub fn label(c: Color) -> str [pure] {
    match c {
        Color::Red => "r",
    }
}
"#;
    let (_, _, diags) = check_source(src);
    let d = diags
        .iter()
        .find(|d| d.code == "E0401")
        .expect("expected E0401 diagnostic");
    assert!(
        !d.suggested_patches.is_empty(),
        "expected SuggestedPatch on E0401: {d:#?}"
    );
    let patch_text = &d.suggested_patches[0].with;
    assert!(patch_text.contains("Color::Green =>"));
    assert!(patch_text.contains("Color::Blue =>"));
}

#[test]
fn parity_v3_all_eleven_new_examples() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();

    let contracted = [
        ("examples/calculator_ui.ia", true),
        ("examples/todo_ui.ia", true),
        ("examples/tic_tac_toe_ui.ia", true),
        ("examples/expense_tracker_ui.ia", false),
        ("examples/json_api_server.ia", false),
        ("examples/markdown_to_html.ia", true),
        ("examples/cli_csv_analyzer.ia", true),
        ("examples/kv_store.ia", false),
        ("examples/concurrency_pipeline.ia", true),
        ("examples/crypto_auth.ia", true),
        ("examples/game_of_life.ia", true),
    ];

    for (rel, do_fuzz) in contracted {
        let path = root.join(rel);
        let src = std::fs::read_to_string(&path).unwrap();
        let (prog, checked, diags) = check_source(&src);
        assert!(diags.is_empty(), "{rel} diagnostics: {diags:#?}");
        let ir = ia_ir::lower(&prog, &checked);

        let main_out = run_parity(&ir, "main").unwrap_or_else(|e| panic!("{rel} main: {e}"));
        assert!(main_out.trap.is_none(), "{rel} main trap: {main_out:?}");

        let test_names: Vec<String> = ir.tests.iter().map(|t| t.export_name.clone()).collect();
        assert!(!test_names.is_empty(), "{rel} should define tests");
        let outcomes = ia_runtime::run_parity_batch(&ir, &test_names).unwrap();
        for (tn, o) in test_names.iter().zip(outcomes.iter()) {
            assert!(o.trap.is_none(), "{rel} test `{tn}` trapped: {o:?}");
        }

        if do_fuzz {
            let frep = ia_runtime::fuzz::fuzz_contracts(
                &prog,
                &checked,
                &ir,
                &ia_runtime::fuzz::FuzzConfig {
                    cases_per_fn: 32,
                    seed: 2027,
                    target: ia_runtime::fuzz::FuzzTarget::Both,
                },
            )
            .unwrap_or_else(|e| panic!("{rel} fuzz err: {e}"));
            assert!(frep.ok, "{rel} fuzz failed: {frep:#?}");
        }
    }
}


#[test]
fn parity_v4_fresh_strings_are_freed_and_aliases_survive() {
    let out = eval_parity(
        r#"
fn mk(i: i64) -> str {
    let s = f"r{i}"
    s
}
pub fn main() [io] {
    let base = heap_live_allocs()
    for i in 0..50 {
        let s = f"item-{i}"
        let c = "a" + s
        let t = i64_to_str(i)
        let n = s.len() + str_len(c) + t.len()
        println(f"n={n}")
    }
    println(heap_live_allocs() - base)
    let xs: List<str> = []
    let mut last = "none"
    for i in 0..3 {
        let s = f"a{i}"
        let t = s
        list_push(xs, t)
        let u = f"b{i}"
        last = u
    }
    let a2 = list_get(xs, 2).unwrap_or("?")
    println(f"{a2}|{last}|{mk(7)}")
}
"#,
    );
    assert!(out.trap.is_none(), "{out:?}");
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines[50], "0", "string temporaries leaked: {out:?}");
    assert_eq!(lines[51], "a2|b2|r7");
}

#[test]
fn parity_v4_struct_string_fields_freed_and_moved_structs_survive() {
    let out = eval_parity(
        r#"
struct P { x: i64, name: str }
fn keep(i: i64) -> P {
    let p = P { x: i, name: f"k{i}" }
    p
}
pub fn main() [io] {
    let base = heap_live_allocs()
    for i in 0..20 {
        let p = P { x: i, name: f"n{i}" }
        let k = p.x + p.name.len()
        let t = (i, 2)
        let z = t.0 + k
    }
    println(heap_live_allocs() - base)
    let ps: List<P> = []
    let mut kept = P { x: 0, name: "z" }
    for i in 0..3 {
        let p = P { x: i, name: f"p{i}" }
        list_push(ps, p)
        let q = P { x: i, name: f"q{i}" }
        kept = q
    }
    match list_get(ps, 2) { some(v) => println(v.name), none => println("?") }
    println(f"{kept.name}|{keep(5).name}")
}
"#,
    );
    assert!(out.trap.is_none(), "{out:?}");
    assert_eq!(out.stdout, "0\np2\nq2|k5\n");
}

#[test]
fn parity_v4_fresh_string_args_freed_after_borrowing_calls() {
    let out = eval_parity(
        r#"
fn shout(s: str) [io] { println(s + "!") }
fn size(s: str) -> i64 { s.len() }
fn id(s: str) -> str { s }
fn store(xs: List<str>, s: str) { list_push(xs, s) }
pub fn main() [io] {
    let base = heap_live_allocs()
    let mut total = 0
    for i in 0..10 {
        shout(f"hi {i}")
        total = total + size(f"n{i}")
    }
    let leaked = heap_live_allocs() - base
    println(f"{total} leaked={leaked}")
    let xs: List<str> = []
    let kept = id(f"kept{1}")
    store(xs, f"stored{2}")
    let s0 = list_get(xs, 0).unwrap_or("?")
    println(f"{kept}|{s0}")
}
"#,
    );
    assert!(out.trap.is_none(), "{out:?}");
    assert!(out.stdout.ends_with("20 leaked=0\nkept1|stored2\n"), "{out:?}");
}

#[test]
fn parity_v4_char_at_method_matches_builtin_and_mutating_methods_free_receivers() {
    let out = eval_parity(
        r#"
pub fn main() [io] {
    let a = "abcd"
    let b = "abce"
    println(a.char_at(3) != b.char_at(3))
    println(a.char_at(0) == str_char_at(a, 0))
    let base = heap_live_allocs()
    for i in 0..50 {
        let xs = [i, i + 1]
        xs.push(i)
        let m: Map<i64, i64> = map_new()
        m.set(1, xs.len())
    }
    println(heap_live_allocs() - base)
}
"#,
    );
    assert!(out.trap.is_none(), "{out:?}");
    assert_eq!(out.stdout, "true\ntrue\n0\n");
}

#[test]
fn parity_v4_fresh_fn_results_and_binary_temporaries_freed() {
    let out = eval_parity(
        r##"
fn label(i: i64) -> str { f"#{i}" }
fn label2(i: i64) -> str {
    let s = "L" + label(i)
    s
}
fn pick(a: str, b: str, c: bool) -> str { if c { a } else { b } }
fn early(i: i64) -> str {
    if i > 100 { return "big" }
    f"n{i}"
}
pub fn main() [io] {
    let base = heap_live_allocs()
    for i in 0..20 {
        let a = label(i)
        let b = label2(i)
        println(label(i))
        let n = a.len() + b.len()
    }
    let leaked = heap_live_allocs() - base
    println(f"leaked={leaked}")
    let keep = label2(7)
    let xs: List<str> = []
    xs.push(label(8))
    let p = pick(keep, "x", true)
    println(f"{keep}|{xs.get(0).unwrap_or("?")}|{p}|{early(3)}")
}
"##,
    );
    assert!(out.trap.is_none(), "{out:?}");
    assert!(out.stdout.ends_with("leaked=0\nL#7|#8|L#7|n3\n"), "{out:?}");
}

#[test]
fn closure_bare_return_with_inferred_value_type_is_rejected() {
    let (_, _, diags) = check_source(
        "pub fn main() [io] {\n    let g = |x: i64| { if x > 9 { return }\n x + 1 }\n    println(g(1))\n}\n",
    );
    assert!(diags.iter().any(|d| d.code == "E0204"), "{diags:#?}");
    let out = eval_parity(
        "pub fn main() [io] {\n    let g = |x: i64| { if x > 0 { return x * 10 }\n 0 }\n    println(g(3))\n}\n",
    );
    assert_eq!(out.stdout, "30\n");
}

#[test]
fn parity_unit_tail_calls_are_executed() {
    let out = eval_parity(
        r#"
struct P { x: i64 }
fn keep(p: P, xs: List<P>) { xs.push(p) }
fn pass(p: P, xs: List<P>) { keep(p, xs) }
fn twice(xs: List<P>) { if xs.len() < 9 { pass(P { x: 1 }, xs) } else { pass(P { x: 2 }, xs) } }
fn by_match(o: Option<i64>, xs: List<P>) { match o { some(v) => pass(P { x: v }, xs), none => keep(P { x: 0 }, xs) } }
pub fn main() [io] {
    let xs: List<P> = []
    pass(P { x: 5 }, xs)
    twice(xs)
    by_match(some(7), xs)
    by_match(none, xs)
    let f = |q: P| keep(q, xs)
    f(P { x: 9 })
    for i in 0..2 { pass(P { x: i }, xs) }
    println(xs.len())
}

"#,
    );
    assert!(out.trap.is_none(), "{out:?}");
    assert_eq!(out.stdout, "7
");
}

#[test]
fn parity_structs_passed_to_read_only_params_are_freed() {
    let out = eval_parity(
        r#"
struct P { x: i64, y: i64 }
fn step(p: P, i: i64) -> P [pure] { P { x: p.y + i, y: (p.x * 3 + 1) % 1000003 } }
fn peek(p: P) -> i64 { p.x }
fn fwd(p: P) -> i64 { peek(p) }
pub fn main() [io] {
    let base = heap_live_allocs()
    let mut acc = 0
    for i in 0..200 {
        let p = P { x: i, y: i * 2 }
        let q = step(p, i)
        acc = acc + q.x + fwd(q)
    }
    let leaked = heap_live_allocs() - base
    println(f"{acc} leaked={leaked} ")
}
"#,
    );
    assert!(out.trap.is_none(), "{out:?}");
    assert!(out.stdout.contains(" leaked=0 "), "{out:?}");
}

#[test]
fn parity_hashed_map_matches_reference_and_options_do_not_leak() {
    let src = include_str!("data/map_stress.ia");
    let out = eval_parity(src);
    assert!(out.trap.is_none(), "{out:?}");
    // Reference values computed with Python dict semantics (see data/map_stress.ia).
    assert_eq!(out.stdout, "225 535453903 87 82235\nleaked=0\n");
}

#[test]
fn parity_coalesce_operator_is_lazy_and_leak_free() {
    let out = eval_parity(
        r#"
fn boom() -> i64 {
    println("evaluated")
    99
}
pub fn main() {
    let xs = [10, 20]
    let m: Map<str, str> = map_new()
    m.set("a", "alpha")
    println(xs.get(1) ?? boom())
    println(xs.get(5) ?? boom())
    println(m.get("a") ?? "none")
    println(m.get("z") ?? "none")
    println("x".parse_i64() ?? -1)
    let b = heap_live_allocs()
    for i in 0..100 {
        let v = xs.get(i % 3) ?? 0
    }
    println(heap_live_allocs() - b)
    println(xs.get(0) ?? 1 + 2)
}
"#,
    );
    assert!(out.trap.is_none(), "{out:?}");
    assert_eq!(out.stdout, "20\nevaluated\n99\nalpha\nnone\n-1\n0\n10\n");
}

#[test]
fn unannotated_fns_infer_effects_but_explicit_pure_is_enforced() {
    let (_, _, diags) = check_source(
        "fn a(x: i64) { println(x) }\nfn b(x: i64) { a(x + 1) }\npub fn main() { b(1) }\n",
    );
    assert!(diags.is_empty(), "{diags:#?}");
    let (_, _, diags) = check_source("fn d(x: i64) [pure] { println(x) }\npub fn main() { d(1) }\n");
    assert!(diags.iter().any(|d| d.code == "E0302"), "{diags:#?}");
}

#[test]
fn parity_struct_update_syntax_copies_unlisted_fields() {
    let out = eval_parity(
        r#"
struct S { a: i64, name: str, b: i64 }
fn bump(s: S) -> S { S { ..s, b: s.b + 1 } }
pub fn main() {
    let s = S { a: 1, name: f"n{1}", b: 2 }
    let t = S { ..s, b: 5 }
    let u = bump(bump(t))
    let w = S { name: "w", ..u }
    println(f"{t.a} {t.name} {t.b} {u.b} {w.name} {w.b} {s.name}")
}
"#,
    );
    assert_eq!(out.stdout, "1 n1 5 7 w 7 n1\n", "{out:?}");
}

#[test]
fn aot_pipeline_blocking_recv_and_allocator_are_race_free() {
    let _guard = spawn_lock();
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let src = std::fs::read_to_string(root.join("examples/concurrency_pipeline.ia")).expect("read example");
    let (prog, checked, diags) = check_source(&src);
    assert!(diags.is_empty(), "diagnostics: {diags:#?}");
    let ir = ia_ir::lower(&prog, &checked);
    let obj = ia_codegen_cranelift::compile_object(&ir).expect("compile native object");
    let raw = std::env::temp_dir().join(format!("ia_test_aot_pipe_{}", std::process::id()));
    let bin = ia_codegen_cranelift::link_native_executable(&obj, &raw).expect("link");
    // `chan_recv` used to return `none` on an empty channel: the result depended on thread timing.
    for _ in 0..25 {
        let run = std::process::Command::new(&bin).output().expect("run");
        let out = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success() && out.contains("sum of squares = 385"), "{out} {}", String::from_utf8_lossy(&run.stderr));
    }
    let _ = std::fs::remove_file(&bin);
}

#[test]
fn parity_integer_division_by_zero_traps_identically() {
    let out = run_parity(
        &{
            let (prog, checked, diags) = check_source(
                "fn d(a: i64, b: i64) -> i64 { a / b }\nfn r(a: i64, b: i64) -> i64 { a % b }\npub fn main() [io] {\n    println(d(7, 2) + r(7, 2))\n    println(d(1, 0))\n}\n",
            );
            assert!(diags.is_empty(), "{diags:#?}");
            ia_ir::lower(&prog, &checked)
        },
        "main",
    )
    .expect("backends agree");
    assert_eq!(out.stdout, "4\n");
    assert!(out.trap.as_deref().is_some_and(|t| t.contains("division by zero")), "{out:?}");
}

#[test]
fn parity_method_chains_free_intermediates_and_closure_envs() {
    let out = eval_parity(
        r#"
struct P { n: i64, name: str }
pub fn main() [io] {
    let b0 = heap_live_allocs()
    for i in 0..50 {
        let t = [1, 2, 3, 4].map(|x| x * 3).filter(|x| x % 2 == 0).fold(0, |a, x| a + x)
    }
    let leaked = heap_live_allocs() - b0
    println(f"leaked={leaked}")
    let base = 10
    let words = ["a", "bb", "ccc"]
    let f = |x: i64| x + base
    let ys = [1, 2, 3].map(f)
    let zs = ys.filter(|x| x > base + 1).map(|x| x * 2)
    let total = zs.fold(0, |a, x| a + x)
    let lens = words.map(|w| w.len()).filter(|n| n > 1)
    let ps = [P { n: 1, name: "x" }, P { n: 2, name: "y" }].filter(|p| p.n > 1)
    let first = ps.get(0)
    let hit = words.find(|w| w.len() == 2) ?? "none"
    let any3 = words.any(|w| w.len() == 3)
    let opt = some(4).map(|v| v + base).and_then(|v| if v > 5 { some(v) } else { none }) ?? 0
    println(f"{ys.len()} {zs.len()} {total} {lens.len()} {hit} {any3} {opt}")
    match first { some(p) => println(p.name), none => println("none") }
    println(f(1))
}
"#,
    );
    assert!(out.trap.is_none(), "{out:?}");
    assert_eq!(out.stdout, "leaked=0
3 2 50 2 bb true 14
y
11
", "{out:?}");
}
