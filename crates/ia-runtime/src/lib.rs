//! Unified execution runtime supporting both WebAssembly (`wasmtime`) and
//! native machine code (`cranelift-jit`), plus automatic backend parity verification
//! and property-based contract fuzzing.

pub mod fuzz;

use ia_codegen_cranelift::{format_f64_canonical, run_jit, run_jit_batch};
use ia_codegen_wasm::compile_wasm;
use ia_ir::IrModule;
use wasmtime::{Caller, Engine, Linker, Module, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Wasm,
    Native,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    pub stdout: String,
    pub trap: Option<String>,
}

struct WasmHostState {
    stdout: String,
    trap: Option<String>,
}

fn read_wasm_str(caller: &mut Caller<'_, WasmHostState>, ptr: i64) -> String {
    let Some(wasmtime::Extern::Memory(mem)) = caller.get_export("memory") else {
        return String::new();
    };
    let data = mem.data(caller);
    let addr = ptr as usize;
    if addr + 8 > data.len() {
        return String::new();
    }
    let len = i64::from_le_bytes(data[addr..addr + 8].try_into().unwrap()) as usize;
    if addr + 8 + len > data.len() {
        return String::new();
    }
    String::from_utf8_lossy(&data[addr + 8..addr + 8 + len]).into_owned()
}

fn build_wasm_linker(engine: &Engine) -> Result<Linker<WasmHostState>, String> {
    let mut linker: Linker<WasmHostState> = Linker::new(engine);

    linker
        .func_wrap("env", "print_i64", |mut c: Caller<'_, WasmHostState>, v: i64| {
            c.data_mut().stdout.push_str(&v.to_string());
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "print_u64", |mut c: Caller<'_, WasmHostState>, v: i64| {
            c.data_mut().stdout.push_str(&(v as u64).to_string());
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "print_f64", |mut c: Caller<'_, WasmHostState>, v: f64| {
            c.data_mut().stdout.push_str(&format_f64_canonical(v));
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "print_bool", |mut c: Caller<'_, WasmHostState>, v: i64| {
            c.data_mut()
                .stdout
                .push_str(if v != 0 { "true" } else { "false" });
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "print_str", |mut c: Caller<'_, WasmHostState>, ptr: i64| {
            let s = read_wasm_str(&mut c, ptr);
            c.data_mut().stdout.push_str(&s);
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "print_newline", |mut c: Caller<'_, WasmHostState>| {
            c.data_mut().stdout.push('\n');
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "trap", |mut c: Caller<'_, WasmHostState>, ptr: i64| {
            let msg = read_wasm_str(&mut c, ptr);
            c.data_mut().trap = Some(msg);
        })
        .map_err(|e| e.to_string())?;

    Ok(linker)
}

/// Execute a compiled WebAssembly binary via Wasmtime and capture stdout/traps.
pub fn run_wasm_bytes(wasm_bytes: &[u8], entry_name: &str) -> Result<RunOutcome, String> {
    let mut results = run_wasm_batch(wasm_bytes, &[entry_name.to_string()])?;
    Ok(results.pop().unwrap())
}

/// Compile a WebAssembly module ONCE and execute every entry function in `entries`
/// in a fresh isolated `Store`.
pub fn run_wasm_batch(wasm_bytes: &[u8], entries: &[String]) -> Result<Vec<RunOutcome>, String> {
    let engine = Engine::default();
    let module = Module::new(&engine, wasm_bytes).map_err(|e| format!("wasmtime load: {e}"))?;
    let linker = build_wasm_linker(&engine)?;

    let mut outcomes = Vec::with_capacity(entries.len());
    for entry_name in entries {
        let mut store = Store::new(
            &engine,
            WasmHostState {
                stdout: String::new(),
                trap: None,
            },
        );
        let instance = linker
            .instantiate(&mut store, &module)
            .map_err(|e| format!("wasmtime instantiate: {e}"))?;
        let func = instance
            .get_func(&mut store, entry_name)
            .ok_or_else(|| format!("exported function `{entry_name}` not found in WASM module"))?;
        let ty = func.ty(&store);
        let mut results = vec![wasmtime::Val::I64(0); ty.results().len()];
        let call_res = func.call(&mut store, &[], &mut results);

        let state = store.into_data();
        let trap = match (state.trap, call_res) {
            (Some(msg), _) => Some(msg),
            (None, Err(e)) => Some(e.to_string()),
            (None, Ok(())) => None,
        };
        outcomes.push(RunOutcome {
            stdout: state.stdout,
            trap,
        });
    }
    Ok(outcomes)
}

/// Compile and execute an `IrModule` entry function on the chosen backend.
pub fn run_module(module: &IrModule, entry_name: &str, target: Target) -> Result<RunOutcome, String> {
    match target {
        Target::Wasm => {
            let bytes = compile_wasm(module)?;
            run_wasm_bytes(&bytes, entry_name)
        }
        Target::Native => {
            let res = run_jit(module, entry_name)?;
            Ok(RunOutcome {
                stdout: res.stdout,
                trap: res.trap,
            })
        }
    }
}

/// Compile `module` once and execute all `entries` on the chosen backend.
pub fn run_batch(
    module: &IrModule,
    entries: &[String],
    target: Target,
) -> Result<Vec<RunOutcome>, String> {
    match target {
        Target::Wasm => {
            let bytes = compile_wasm(module)?;
            run_wasm_batch(&bytes, entries)
        }
        Target::Native => {
            let res = run_jit_batch(module, entries)?;
            Ok(res
                .into_iter()
                .map(|r| RunOutcome {
                    stdout: r.stdout,
                    trap: r.trap,
                })
                .collect())
        }
    }
}

/// Execute `entry_name` on BOTH WASM and Cranelift Native and assert identical results!
pub fn run_parity(module: &IrModule, entry_name: &str) -> Result<RunOutcome, String> {
    let wasm = run_module(module, entry_name, Target::Wasm)?;
    let native = run_module(module, entry_name, Target::Native)?;
    if wasm != native {
        return Err(format!(
            "backend parity mismatch for `{entry_name}`!\n  WASM:   {wasm:?}\n  Native: {native:?}"
        ));
    }
    Ok(wasm)
}

/// Execute all `entries` on BOTH WASM and Cranelift Native (compiling each once) and assert parity!
pub fn run_parity_batch(
    module: &IrModule,
    entries: &[String],
) -> Result<Vec<RunOutcome>, String> {
    let wasm = run_batch(module, entries, Target::Wasm)?;
    let native = run_batch(module, entries, Target::Native)?;
    for ((entry, w), n) in entries.iter().zip(wasm.iter()).zip(native.iter()) {
        if w != n {
            return Err(format!(
                "backend parity mismatch for `{entry}`!\n  WASM:   {w:?}\n  Native: {n:?}"
            ));
        }
    }
    Ok(wasm)
}
