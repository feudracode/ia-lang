//! WebAssembly (WASM) code generator for IA `TypedIR`.
//!
//! Pure Rust (`wasm-encoder`), zero external dependencies, self-validated via
//! `wasmparser::Validator`. Can itself be compiled to `wasm32-unknown-unknown`
//! for the zero-backend browser Playground.

use ia_ir::*;
use std::collections::HashMap;
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, ElementSection, Elements, EntityType,
    ExportKind, ExportSection, Function, FunctionSection, GlobalSection, GlobalType, ImportSection,
    Instruction as W, MemArg, MemArgTarget, MemorySection, MemoryType, Module, RefType,
    TableSection, TableType, TypeSection, ValType,
};

const IMPORT_PRINT_I64: u32 = 0;
const IMPORT_PRINT_U64: u32 = 1;
const IMPORT_PRINT_F64: u32 = 2;
const IMPORT_PRINT_BOOL: u32 = 3;
const IMPORT_PRINT_STR: u32 = 4;
const IMPORT_PRINT_NEWLINE: u32 = 5;
const IMPORT_TRAP: u32 = 6;

const GLOBAL_HEAP_PTR: u32 = 0;
const GLOBAL_FREE_LIST: u32 = 1;
const GLOBAL_LIVE_ALLOCS: u32 = 2;
const GLOBAL_LIVE_BYTES: u32 = 3;

#[derive(Clone, PartialEq, Eq, Hash)]
struct SigKey {
    params: Vec<ValType>,
    results: Vec<ValType>,
}

fn intern_type(
    types: &mut TypeSection,
    type_map: &mut HashMap<SigKey, u32>,
    next_type_idx: &mut u32,
    params: Vec<ValType>,
    results: Vec<ValType>,
) -> u32 {
    let key = SigKey {
        params: params.clone(),
        results: results.clone(),
    };
    if let Some(&idx) = type_map.get(&key) {
        return idx;
    }
    let idx = *next_type_idx;
    *next_type_idx += 1;
    types.ty().function(params, results);
    type_map.insert(key, idx);
    idx
}

const NUM_OPT_BUILTINS: usize = 23;

fn optional_builtin_slot(op: BuiltinOp) -> Option<usize> {
    match op {
        BuiltinOp::F64ToStr => Some(0),
        BuiltinOp::FsRead => Some(1),
        BuiltinOp::FsWrite => Some(2),
        BuiltinOp::FsExists => Some(3),
        BuiltinOp::FsRemove => Some(4),
        BuiltinOp::NetHttpGet => Some(5),
        BuiltinOp::EnvGet => Some(6),
        BuiltinOp::ArgsLen => Some(7),
        BuiltinOp::ArgsGet => Some(8),
        BuiltinOp::ClockMs => Some(9),
        BuiltinOp::FsListDir => Some(10),
        BuiltinOp::NetHttpPost => Some(11),
        BuiltinOp::HttpListen => Some(12),
        BuiltinOp::HttpLocalPort => Some(13),
        BuiltinOp::HttpAccept => Some(14),
        BuiltinOp::HttpReqMethod => Some(15),
        BuiltinOp::HttpReqPath => Some(16),
        BuiltinOp::HttpReqBody => Some(17),
        BuiltinOp::HttpRespond => Some(18),
        BuiltinOp::HttpClose => Some(19),
        BuiltinOp::StorageSet => Some(20),
        BuiltinOp::StorageGet => Some(21),
        BuiltinOp::StorageRemove => Some(22),
        _ => None,
    }
}

fn scan_stmts_for_wasm_needs(
    stmts: &[IrStmt],
    used_opt: &mut [bool; NUM_OPT_BUILTINS],
    indirect_sigs: &mut Vec<(Vec<IrType>, IrType)>,
) {
    for s in stmts {
        match s {
            IrStmt::SetLocal { value, .. }
            | IrStmt::Expr(value)
            | IrStmt::TrapIfFalse { cond: value, .. } => {
                scan_expr_for_wasm_needs(value, used_opt, indirect_sigs);
            }
            IrStmt::StoreI64 { ptr, value, .. }
            | IrStmt::StoreF64 { ptr, value, .. }
            | IrStmt::StoreU8 { ptr, value } => {
                scan_expr_for_wasm_needs(ptr, used_opt, indirect_sigs);
                scan_expr_for_wasm_needs(value, used_opt, indirect_sigs);
            }
            IrStmt::MemCopy { dst, src, len } => {
                scan_expr_for_wasm_needs(dst, used_opt, indirect_sigs);
                scan_expr_for_wasm_needs(src, used_opt, indirect_sigs);
                scan_expr_for_wasm_needs(len, used_opt, indirect_sigs);
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                scan_expr_for_wasm_needs(cond, used_opt, indirect_sigs);
                scan_stmts_for_wasm_needs(then_body, used_opt, indirect_sigs);
                scan_stmts_for_wasm_needs(else_body, used_opt, indirect_sigs);
            }
            IrStmt::Loop(body) => scan_stmts_for_wasm_needs(body, used_opt, indirect_sigs),
            IrStmt::Return(Some(e)) => scan_expr_for_wasm_needs(e, used_opt, indirect_sigs),
            IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue => {}
        }
    }
}

fn scan_expr_for_wasm_needs(
    expr: &IrExpr,
    used_opt: &mut [bool; NUM_OPT_BUILTINS],
    indirect_sigs: &mut Vec<(Vec<IrType>, IrType)>,
) {
    match expr {
        IrExpr::Builtin { op, args } => {
            if let Some(slot) = optional_builtin_slot(*op) {
                used_opt[slot] = true;
            }
            for a in args {
                scan_expr_for_wasm_needs(a, used_opt, indirect_sigs);
            }
        }
        IrExpr::CallIndirect {
            fn_idx,
            args,
            param_tys,
            ret_ty,
        } => {
            indirect_sigs.push((param_tys.clone(), *ret_ty));
            scan_expr_for_wasm_needs(fn_idx, used_opt, indirect_sigs);
            for a in args {
                scan_expr_for_wasm_needs(a, used_opt, indirect_sigs);
            }
        }
        IrExpr::Call { args, .. } | IrExpr::CallExtern { args, .. } => {
            for a in args {
                scan_expr_for_wasm_needs(a, used_opt, indirect_sigs);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            scan_expr_for_wasm_needs(lhs, used_opt, indirect_sigs);
            scan_expr_for_wasm_needs(rhs, used_opt, indirect_sigs);
        }
        IrExpr::NegI64(e) | IrExpr::NegF64(e) | IrExpr::BoolNot(e) => {
            scan_expr_for_wasm_needs(e, used_opt, indirect_sigs);
        }
        _ => {}
    }
}

/// Compile an `IrModule` into a validated WebAssembly binary.
pub fn compile_wasm(module: &IrModule) -> Result<Vec<u8>, String> {
    // 1. Lay out static strings in linear memory starting at offset 8
    let mut data_bytes = Vec::new();
    let mut str_addrs = Vec::with_capacity(module.strings.len());
    let base_offset: u32 = 8;

    for s in &module.strings {
        while !(base_offset as usize + data_bytes.len()).is_multiple_of(8) {
            data_bytes.push(0);
        }
        let addr = base_offset + data_bytes.len() as u32;
        str_addrs.push(addr as i64);
        let bytes = s.as_bytes();
        data_bytes.extend_from_slice(&(bytes.len() as i64).to_le_bytes());
        data_bytes.extend_from_slice(bytes);
    }

    let heap_start: i32 = align_up_8((base_offset as usize + data_bytes.len()).max(64)) as i32;

    // Scan IR for optional host imports and CallIndirect signatures
    let mut used_opt = [false; NUM_OPT_BUILTINS];
    let mut indirect_sigs = Vec::new();
    for func in &module.functions {
        scan_stmts_for_wasm_needs(&func.body, &mut used_opt, &mut indirect_sigs);
    }

    // 2. Build WASM sections
    let mut wasm = Module::new();
    let mut types = TypeSection::new();
    let mut type_map: HashMap<SigKey, u32> = HashMap::new();
    let mut next_type_idx: u32 = 0;

    let mut imports = ImportSection::new();
    let mut functions = FunctionSection::new();
    let mut exports = ExportSection::new();
    let mut codes = CodeSection::new();

    let t_i64_v = intern_type(&mut types, &mut type_map, &mut next_type_idx, vec![ValType::I64], vec![]);
    let t_f64_v = intern_type(&mut types, &mut type_map, &mut next_type_idx, vec![ValType::F64], vec![]);
    let t_v_v = intern_type(&mut types, &mut type_map, &mut next_type_idx, vec![], vec![]);
    let t_i64_i64 = intern_type(
        &mut types,
        &mut type_map,
        &mut next_type_idx,
        vec![ValType::I64],
        vec![ValType::I64],
    );
    let t_i64i64_i64 = intern_type(
        &mut types,
        &mut type_map,
        &mut next_type_idx,
        vec![ValType::I64, ValType::I64],
        vec![ValType::I64],
    );
    let t_i64x3_v = intern_type(
        &mut types,
        &mut type_map,
        &mut next_type_idx,
        vec![ValType::I64, ValType::I64, ValType::I64],
        vec![],
    );

    // Core imports (indices 0..7)
    imports.import("env", "print_i64", EntityType::Function(t_i64_v));
    imports.import("env", "print_u64", EntityType::Function(t_i64_v));
    imports.import("env", "print_f64", EntityType::Function(t_f64_v));
    imports.import("env", "print_bool", EntityType::Function(t_i64_v));
    imports.import("env", "print_str", EntityType::Function(t_i64_v));
    imports.import("env", "print_newline", EntityType::Function(t_v_v));
    imports.import("env", "trap", EntityType::Function(t_i64_v));

    let mut next_import_idx: u32 = 7;

    // Optional host imports
    let opt_defs: [(&str, Vec<ValType>, Vec<ValType>); NUM_OPT_BUILTINS] = [
        ("f64_to_str", vec![ValType::F64], vec![ValType::I64]),
        ("fs_read", vec![ValType::I64], vec![ValType::I64]),
        ("fs_write", vec![ValType::I64, ValType::I64], vec![ValType::I64]),
        ("fs_exists", vec![ValType::I64], vec![ValType::I64]),
        ("fs_remove", vec![ValType::I64], vec![ValType::I64]),
        ("net_http_get", vec![ValType::I64], vec![ValType::I64]),
        ("env_get", vec![ValType::I64], vec![ValType::I64]),
        ("args_len", vec![], vec![ValType::I64]),
        ("args_get", vec![ValType::I64], vec![ValType::I64]),
        ("clock_ms", vec![], vec![ValType::I64]),
        ("fs_list_dir", vec![ValType::I64], vec![ValType::I64]),
        (
            "net_http_post",
            vec![ValType::I64, ValType::I64, ValType::I64],
            vec![ValType::I64],
        ),
        ("http_listen", vec![ValType::I64], vec![ValType::I64]),
        ("http_local_port", vec![ValType::I64], vec![ValType::I64]),
        ("http_accept", vec![ValType::I64], vec![ValType::I64]),
        ("http_req_method", vec![ValType::I64], vec![ValType::I64]),
        ("http_req_path", vec![ValType::I64], vec![ValType::I64]),
        ("http_req_body", vec![ValType::I64], vec![ValType::I64]),
        (
            "http_respond",
            vec![ValType::I64, ValType::I64, ValType::I64, ValType::I64],
            vec![ValType::I64],
        ),
        ("http_close", vec![ValType::I64], vec![ValType::I64]),
        ("storage_set", vec![ValType::I64, ValType::I64], vec![ValType::I64]),
        ("storage_get", vec![ValType::I64], vec![ValType::I64]),
        ("storage_remove", vec![ValType::I64], vec![ValType::I64]),
    ];
    let mut opt_imports: [Option<u32>; NUM_OPT_BUILTINS] = [None; NUM_OPT_BUILTINS];
    for (slot, ((name, params, results), used)) in opt_defs.into_iter().zip(used_opt).enumerate() {
        if used {
            let tidx = intern_type(&mut types, &mut type_map, &mut next_type_idx, params, results);
            imports.import("env", name, EntityType::Function(tidx));
            opt_imports[slot] = Some(next_import_idx);
            next_import_idx += 1;
        }
    }

    // External C FFI imports under `"c_extern"`
    let mut extern_fn_indices = Vec::with_capacity(module.extern_fns.len());
    for ext in &module.extern_fns {
        let params: Vec<ValType> = ext.params.iter().map(|t| ir_to_val_ty(*t)).collect();
        let results: Vec<ValType> = if ext.ret_ty == IrType::Void {
            vec![]
        } else {
            vec![ir_to_val_ty(ext.ret_ty)]
        };
        let tidx = intern_type(&mut types, &mut type_map, &mut next_type_idx, params, results);
        imports.import("c_extern", &ext.link_name, EntityType::Function(tidx));
        extern_fn_indices.push(next_import_idx);
        next_import_idx += 1;
    }

    // Internal runtime helpers
    let helper_alloc = next_import_idx;
    let helper_free = next_import_idx + 1;
    let helper_is_live = next_import_idx + 2;
    let helper_str_eq = next_import_idx + 3;
    let helper_abs_i64 = next_import_idx + 4;
    let helper_min_i64 = next_import_idx + 5;
    let helper_max_i64 = next_import_idx + 6;
    let helper_memcpy = next_import_idx + 7;
    let first_user_fn = next_import_idx + 8;

    functions.function(t_i64_i64); // __ia_alloc: (i64) -> i64
    functions.function(t_i64_v); // __ia_free: (i64) -> ()
    functions.function(t_i64_i64); // __ia_is_live: (i64) -> i64
    functions.function(t_i64i64_i64); // __ia_str_eq: (i64, i64) -> i64
    functions.function(t_i64_i64); // __ia_abs_i64: (i64) -> i64
    functions.function(t_i64i64_i64); // __ia_min_i64: (i64, i64) -> i64
    functions.function(t_i64i64_i64); // __ia_max_i64: (i64, i64) -> i64
    functions.function(t_i64x3_v); // __ia_memcpy: (i64, i64, i64) -> ()

    // User function types & declarations
    for func in &module.functions {
        let params: Vec<ValType> = func.params.iter().map(|p| ir_to_val_ty(p.ty)).collect();
        let results: Vec<ValType> = match func.ret_ty {
            IrType::Void => vec![],
            other => vec![ir_to_val_ty(other)],
        };
        let tidx = intern_type(&mut types, &mut type_map, &mut next_type_idx, params, results);
        functions.function(tidx);

        if func.exported {
            exports.export(&func.name, ExportKind::Func, first_user_fn + func.id.0);
        }
    }

    // Pre-intern all CallIndirect signature types before emitting CodeSection
    for (param_tys, ret_ty) in indirect_sigs {
        let params: Vec<ValType> = param_tys.iter().map(|t| ir_to_val_ty(*t)).collect();
        let results: Vec<ValType> = match ret_ty {
            IrType::Void => vec![],
            other => vec![ir_to_val_ty(other)],
        };
        intern_type(&mut types, &mut type_map, &mut next_type_idx, params, results);
    }

    // Export linear memory and host allocator helper
    exports.export("memory", ExportKind::Memory, 0);
    exports.export("__ia_alloc", ExportKind::Func, helper_alloc);

    // Indirect call table + elements if any fn_table entries exist
    let mut tables = TableSection::new();
    let mut elements = ElementSection::new();
    let has_table = !module.fn_table.is_empty();
    if has_table {
        let table_len = module.fn_table.len() as u64;
        tables.table(TableType {
            element_type: RefType::FUNCREF,
            table64: false,
            minimum: table_len,
            maximum: Some(table_len),
            shared: false,
        });
        let fn_indices: Vec<u32> = module
            .fn_table
            .iter()
            .map(|fid| first_user_fn + fid.0)
            .collect();
        elements.active(
            Some(0),
            &ConstExpr::i32_const(0),
            Elements::Functions(std::borrow::Cow::Borrowed(&fn_indices)),
        );
    }

    // Memory section (initial 16 pages = 1 MiB, growable)
    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 16,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });

    // Global section: heap pointer, free list head, live alloc count, live bytes
    let mut globals = GlobalSection::new();
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(heap_start),
    );
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(0),
    );
    globals.global(
        GlobalType {
            val_type: ValType::I64,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i64_const(0),
    );
    globals.global(
        GlobalType {
            val_type: ValType::I64,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i64_const(0),
    );

    // Emit helper function bodies
    codes.function(&emit_alloc_helper());
    codes.function(&emit_free_helper(heap_start));
    codes.function(&emit_is_live_helper(heap_start));
    codes.function(&emit_str_eq_helper());
    codes.function(&emit_abs_helper());
    codes.function(&emit_min_helper());
    codes.function(&emit_max_helper());
    codes.function(&emit_memcpy_helper());

    // Emit user function bodies
    for func in &module.functions {
        let mut emitter = FnEmitter {
            str_addrs: &str_addrs,
            ret_ty: func.ret_ty,
            wasm_fn: build_fn_locals(func),
            block_depth: 0,
            loop_depths: Vec::new(),
            type_map: &type_map,
            opt_imports: &opt_imports,
            extern_fn_indices: &extern_fn_indices,
            helper_alloc,
            helper_free,
            helper_is_live,
            helper_str_eq,
            helper_abs_i64,
            helper_min_i64,
            helper_max_i64,
            helper_memcpy,
            first_user_fn,
        };
        emitter.emit_stmts(&func.body);
        match func.ret_ty {
            IrType::Void => {}
            IrType::I64 => {
                emitter.wasm_fn.instruction(&W::I64Const(0));
            }
            IrType::F64 => {
                emitter.wasm_fn.instruction(&W::F64Const(0.0.into()));
            }
        }
        emitter.wasm_fn.instruction(&W::End);
        codes.function(&emitter.wasm_fn);
    }

    // Static data section
    let mut data = DataSection::new();
    if !data_bytes.is_empty() {
        data.active(0, &ConstExpr::i32_const(base_offset as i32), data_bytes);
    }

    // Strict WASM binary section order
    wasm.section(&types);
    wasm.section(&imports);
    wasm.section(&functions);
    if has_table {
        wasm.section(&tables);
    }
    wasm.section(&memories);
    wasm.section(&globals);
    wasm.section(&exports);
    if has_table {
        wasm.section(&elements);
    }
    wasm.section(&codes);
    wasm.section(&data);

    let bytes = wasm.finish();

    // Self-verify every generated module with wasmparser!
    wasmparser::Validator::new()
        .validate_all(&bytes)
        .map_err(|e| format!("internal WASM validation error: {e}"))?;

    Ok(bytes)
}

fn align_up_8(n: usize) -> usize {
    (n + 7) & !7
}

fn ir_to_val_ty(ty: IrType) -> ValType {
    match ty {
        IrType::F64 => ValType::F64,
        _ => ValType::I64,
    }
}

fn build_fn_locals(func: &IrFunction) -> Function {
    let locals: Vec<(u32, ValType)> = func
        .locals
        .iter()
        .map(|l| (1u32, ir_to_val_ty(l.ty)))
        .collect();
    Function::new(locals)
}

fn mem_arg(offset: u64, align: u32) -> MemArg {
    MemArg {
        offset,
        align,
        target: MemArgTarget::Memory(0),
        ordering: None,
    }
}

/// `__ia_alloc(size: i64) -> i64`: 8-byte aligned free-list allocator with 8-byte `{ cap_sz: i32, req_sz: i32 }` header.
fn emit_alloc_helper() -> Function {
    // param 0: size (i64)
    // local 1: aligned (i32)
    // local 2: prev (i32), local 3: cur (i32), local 4: cap_sz (i32), local 5: next (i32), local 6: zi (i32)
    // local 7: hdr (i32), local 8: ptr (i32), local 9: end (i32), local 10: cur_bytes (i32)
    let mut f = Function::new([(10, ValType::I32)]);

    // aligned = (((max(size, 8) as i32) + 7) & !7)
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I64Const(8));
    f.instruction(&W::I64LtS);
    f.instruction(&W::If(BlockType::Result(ValType::I64)));
    f.instruction(&W::I64Const(8));
    f.instruction(&W::Else);
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::End);
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::I32Const(7));
    f.instruction(&W::I32Add);
    f.instruction(&W::I32Const(-8));
    f.instruction(&W::I32And);
    f.instruction(&W::LocalSet(1));

    // Walk free list
    f.instruction(&W::I32Const(0));
    f.instruction(&W::LocalSet(2));
    f.instruction(&W::GlobalGet(GLOBAL_FREE_LIST));
    f.instruction(&W::LocalSet(3));
    f.instruction(&W::Block(BlockType::Empty));
    f.instruction(&W::Loop(BlockType::Empty));
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::I32Eqz);
    f.instruction(&W::BrIf(1));

    // cap_sz = i32[cur - 8]
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::I32Const(8));
    f.instruction(&W::I32Sub);
    f.instruction(&W::I32Load(mem_arg(0, 2)));
    f.instruction(&W::LocalTee(4));

    // cap_sz >= aligned && cap_sz <= (aligned << 1)
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32GeU);
    f.instruction(&W::LocalGet(4));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Const(1));
    f.instruction(&W::I32Shl);
    f.instruction(&W::I32LeU);
    f.instruction(&W::I32And);
    f.instruction(&W::If(BlockType::Empty));

    // next = i32[cur]
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::I32Load(mem_arg(0, 2)));
    f.instruction(&W::LocalSet(5));
    f.instruction(&W::LocalGet(2));
    f.instruction(&W::I32Eqz);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::LocalGet(5));
    f.instruction(&W::GlobalSet(GLOBAL_FREE_LIST));
    f.instruction(&W::Else);
    f.instruction(&W::LocalGet(2));
    f.instruction(&W::LocalGet(5));
    f.instruction(&W::I32Store(mem_arg(0, 2)));
    f.instruction(&W::End);

    // i32[cur - 4] = aligned (req_sz)
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::I32Const(4));
    f.instruction(&W::I32Sub);
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Store(mem_arg(0, 2)));

    // Zero [cur .. cur + aligned]
    f.instruction(&W::I32Const(0));
    f.instruction(&W::LocalSet(6));
    f.instruction(&W::Block(BlockType::Empty));
    f.instruction(&W::Loop(BlockType::Empty));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32GeU);
    f.instruction(&W::BrIf(1));
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::I32Add);
    f.instruction(&W::I64Const(0));
    f.instruction(&W::I64Store(mem_arg(0, 0)));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::I32Const(8));
    f.instruction(&W::I32Add);
    f.instruction(&W::LocalSet(6));
    f.instruction(&W::Br(0));
    f.instruction(&W::End);
    f.instruction(&W::End);

    // Update live counters
    f.instruction(&W::GlobalGet(GLOBAL_LIVE_ALLOCS));
    f.instruction(&W::I64Const(1));
    f.instruction(&W::I64Add);
    f.instruction(&W::GlobalSet(GLOBAL_LIVE_ALLOCS));
    f.instruction(&W::GlobalGet(GLOBAL_LIVE_BYTES));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I64ExtendI32U);
    f.instruction(&W::I64Add);
    f.instruction(&W::GlobalSet(GLOBAL_LIVE_BYTES));

    f.instruction(&W::LocalGet(3));
    f.instruction(&W::I64ExtendI32U);
    f.instruction(&W::Return);
    f.instruction(&W::End);

    // prev = cur; cur = i32[cur]
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::LocalSet(2));
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::I32Load(mem_arg(0, 2)));
    f.instruction(&W::LocalSet(3));
    f.instruction(&W::Br(0));
    f.instruction(&W::End);
    f.instruction(&W::End);

    // Bump allocation: hdr = heap_ptr, ptr = hdr + 8, end = ptr + aligned
    f.instruction(&W::GlobalGet(GLOBAL_HEAP_PTR));
    f.instruction(&W::LocalSet(7));
    f.instruction(&W::LocalGet(7));
    f.instruction(&W::I32Const(8));
    f.instruction(&W::I32Add);
    f.instruction(&W::LocalTee(8));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Add);
    f.instruction(&W::LocalTee(9));

    // cur_bytes = memory.size * 65536
    f.instruction(&W::MemorySize(0));
    f.instruction(&W::I32Const(16));
    f.instruction(&W::I32Shl);
    f.instruction(&W::LocalTee(10));

    // if end > cur_bytes { grow enough pages }
    f.instruction(&W::I32GtU);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::LocalGet(9));
    f.instruction(&W::LocalGet(10));
    f.instruction(&W::I32Sub);
    f.instruction(&W::I32Const(65535));
    f.instruction(&W::I32Add);
    f.instruction(&W::I32Const(16));
    f.instruction(&W::I32ShrU);
    f.instruction(&W::MemoryGrow(0));
    f.instruction(&W::Drop);
    f.instruction(&W::End);

    // heap_ptr = end
    f.instruction(&W::LocalGet(9));
    f.instruction(&W::GlobalSet(GLOBAL_HEAP_PTR));

    // Write 8-byte header { cap_sz, req_sz }
    f.instruction(&W::LocalGet(7));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Store(mem_arg(0, 2)));
    f.instruction(&W::LocalGet(7));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Store(mem_arg(4, 2)));

    // Update live counters
    f.instruction(&W::GlobalGet(GLOBAL_LIVE_ALLOCS));
    f.instruction(&W::I64Const(1));
    f.instruction(&W::I64Add);
    f.instruction(&W::GlobalSet(GLOBAL_LIVE_ALLOCS));
    f.instruction(&W::GlobalGet(GLOBAL_LIVE_BYTES));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I64ExtendI32U);
    f.instruction(&W::I64Add);
    f.instruction(&W::GlobalSet(GLOBAL_LIVE_BYTES));

    // return ptr as i64
    f.instruction(&W::LocalGet(8));
    f.instruction(&W::I64ExtendI32U);
    f.instruction(&W::End);
    f
}


/// `__ia_free(ptr: i64)`: safely returns heap blocks to free list; ignores null/static/double-free.
fn emit_free_helper(heap_start: i32) -> Function {
    // param 0: ptr64 (i64), local 1: p (i32), local 2: req (i32)
    let mut f = Function::new([(2, ValType::I32)]);

    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I64Const(i64::from(heap_start + 8)));
    f.instruction(&W::I64LtS);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    f.instruction(&W::LocalGet(0));
    f.instruction(&W::GlobalGet(GLOBAL_HEAP_PTR));
    f.instruction(&W::I64ExtendI32U);
    f.instruction(&W::I64GeS);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::LocalTee(1));
    f.instruction(&W::I32Const(7));
    f.instruction(&W::I32And);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    // req = i32[p - 4]; if req == 0 { return; }
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Const(4));
    f.instruction(&W::I32Sub);
    f.instruction(&W::I32Load(mem_arg(0, 2)));
    f.instruction(&W::LocalTee(2));
    f.instruction(&W::I32Eqz);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    // i32[p - 4] = 0; i32[p] = free_list; free_list = p
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Const(4));
    f.instruction(&W::I32Sub);
    f.instruction(&W::I32Const(0));
    f.instruction(&W::I32Store(mem_arg(0, 2)));

    f.instruction(&W::LocalGet(1));
    f.instruction(&W::GlobalGet(GLOBAL_FREE_LIST));
    f.instruction(&W::I32Store(mem_arg(0, 2)));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::GlobalSet(GLOBAL_FREE_LIST));

    // live_allocs -= 1; live_bytes -= req
    f.instruction(&W::GlobalGet(GLOBAL_LIVE_ALLOCS));
    f.instruction(&W::I64Const(1));
    f.instruction(&W::I64Sub);
    f.instruction(&W::GlobalSet(GLOBAL_LIVE_ALLOCS));
    f.instruction(&W::GlobalGet(GLOBAL_LIVE_BYTES));
    f.instruction(&W::LocalGet(2));
    f.instruction(&W::I64ExtendI32U);
    f.instruction(&W::I64Sub);
    f.instruction(&W::GlobalSet(GLOBAL_LIVE_BYTES));

    f.instruction(&W::End);
    f
}


/// `__ia_is_live(ptr: i64) -> i64`: returns 1 iff `ptr` is a currently live heap allocation.
fn emit_is_live_helper(heap_start: i32) -> Function {
    // param 0: ptr64 (i64), local 1: p (i32)
    let mut f = Function::new([(1, ValType::I32)]);

    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I64Const(i64::from(heap_start + 8)));
    f.instruction(&W::I64LtS);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::I64Const(0));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    f.instruction(&W::LocalGet(0));
    f.instruction(&W::GlobalGet(GLOBAL_HEAP_PTR));
    f.instruction(&W::I64ExtendI32U);
    f.instruction(&W::I64GeS);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::I64Const(0));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::LocalTee(1));
    f.instruction(&W::I32Const(7));
    f.instruction(&W::I32And);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::I64Const(0));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Const(4));
    f.instruction(&W::I32Sub);
    f.instruction(&W::I32Load(mem_arg(0, 2)));
    f.instruction(&W::I32Const(0));
    f.instruction(&W::I32Ne);
    f.instruction(&W::I64ExtendI32U);
    f.instruction(&W::End);
    f
}

/// `__ia_str_eq(a: i64, b: i64) -> i64`: compares `{ len: i64, bytes: [u8] }` strings.
fn emit_str_eq_helper() -> Function {
    // param 0: a (i64), param 1: b (i64)
    // local 2: a32 (i32), local 3: b32 (i32), local 4: len (i32), local 5: i (i32)
    let mut f = Function::new([(4, ValType::I32)]);

    // fast path: a == b
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I64Eq);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::I64Const(1));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::LocalSet(2));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::LocalSet(3));

    // compare lengths at offset 0
    f.instruction(&W::LocalGet(2));
    f.instruction(&W::I64Load(mem_arg(0, 3)));
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::I64Load(mem_arg(0, 3)));
    f.instruction(&W::I64Ne);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::I64Const(0));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    // len = len_a as i32
    f.instruction(&W::LocalGet(2));
    f.instruction(&W::I64Load(mem_arg(0, 3)));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::LocalSet(4));
    f.instruction(&W::I32Const(0));
    f.instruction(&W::LocalSet(5));

    // loop over bytes at offset 8 + i
    f.instruction(&W::Block(BlockType::Empty));
    f.instruction(&W::Loop(BlockType::Empty));
    f.instruction(&W::LocalGet(5));
    f.instruction(&W::LocalGet(4));
    f.instruction(&W::I32GeU);
    f.instruction(&W::BrIf(1));

    // compare byte a[8+i] vs b[8+i]
    f.instruction(&W::LocalGet(2));
    f.instruction(&W::LocalGet(5));
    f.instruction(&W::I32Add);
    f.instruction(&W::I32Load8U(mem_arg(8, 0)));
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::LocalGet(5));
    f.instruction(&W::I32Add);
    f.instruction(&W::I32Load8U(mem_arg(8, 0)));
    f.instruction(&W::I32Ne);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::I64Const(0));
    f.instruction(&W::Return);
    f.instruction(&W::End);

    f.instruction(&W::LocalGet(5));
    f.instruction(&W::I32Const(1));
    f.instruction(&W::I32Add);
    f.instruction(&W::LocalSet(5));
    f.instruction(&W::Br(0));
    f.instruction(&W::End);
    f.instruction(&W::End);

    f.instruction(&W::I64Const(1));
    f.instruction(&W::End);
    f
}


fn emit_abs_helper() -> Function {
    let mut f = Function::new([]);
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I64Const(0));
    f.instruction(&W::I64LtS);
    f.instruction(&W::If(BlockType::Result(ValType::I64)));
    f.instruction(&W::I64Const(0));
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I64Sub);
    f.instruction(&W::Else);
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::End);
    f.instruction(&W::End);
    f
}


fn emit_min_helper() -> Function {
    let mut f = Function::new([]);
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I64LtS);
    f.instruction(&W::Select);
    f.instruction(&W::End);
    f
}


fn emit_max_helper() -> Function {
    let mut f = Function::new([]);
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I64GtS);
    f.instruction(&W::Select);
    f.instruction(&W::End);
    f
}


/// `__ia_memcpy(dst: i64, src: i64, len: i64)` — overlap-safe byte copy (memmove).
fn emit_memcpy_helper() -> Function {
    // param 0: dst (i64), param 1: src (i64), param 2: len (i64)
    // local 3: d (i32), local 4: s (i32), local 5: n (i32), local 6: i (i32)
    let mut f = Function::new([(4, ValType::I32)]);
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::LocalSet(3));
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::LocalSet(4));
    f.instruction(&W::LocalGet(2));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::LocalSet(5));

    // if d < s: copy forward, else copy backward
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::LocalGet(4));
    f.instruction(&W::I32LtU);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::I32Const(0));
    f.instruction(&W::LocalSet(6));
    f.instruction(&W::Block(BlockType::Empty));
    f.instruction(&W::Loop(BlockType::Empty));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::LocalGet(5));
    f.instruction(&W::I32GeU);
    f.instruction(&W::BrIf(1));
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::I32Add);
    f.instruction(&W::LocalGet(4));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::I32Add);
    f.instruction(&W::I32Load8U(mem_arg(0, 0)));
    f.instruction(&W::I32Store8(mem_arg(0, 0)));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::I32Const(1));
    f.instruction(&W::I32Add);
    f.instruction(&W::LocalSet(6));
    f.instruction(&W::Br(0));
    f.instruction(&W::End);
    f.instruction(&W::End);
    f.instruction(&W::Else);
    f.instruction(&W::LocalGet(5));
    f.instruction(&W::LocalSet(6));
    f.instruction(&W::Block(BlockType::Empty));
    f.instruction(&W::Loop(BlockType::Empty));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::I32Eqz);
    f.instruction(&W::BrIf(1));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::I32Const(1));
    f.instruction(&W::I32Sub);
    f.instruction(&W::LocalTee(6));
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::I32Add);
    f.instruction(&W::LocalGet(4));
    f.instruction(&W::LocalGet(6));
    f.instruction(&W::I32Add);
    f.instruction(&W::I32Load8U(mem_arg(0, 0)));
    f.instruction(&W::I32Store8(mem_arg(0, 0)));
    f.instruction(&W::Br(0));
    f.instruction(&W::End);
    f.instruction(&W::End);
    f.instruction(&W::End);
    f.instruction(&W::End);
    f
}


struct FnEmitter<'a> {
    str_addrs: &'a [i64],
    ret_ty: IrType,
    wasm_fn: Function,
    block_depth: u32,
    /// Stack of `(continue_depth, break_depth)` recorded at entry to each `Loop`.
    loop_depths: Vec<(u32, u32)>,
    type_map: &'a HashMap<SigKey, u32>,
    opt_imports: &'a [Option<u32>; NUM_OPT_BUILTINS],
    extern_fn_indices: &'a [u32],
    helper_alloc: u32,
    helper_free: u32,
    helper_is_live: u32,
    helper_str_eq: u32,
    helper_abs_i64: u32,
    helper_min_i64: u32,
    helper_max_i64: u32,
    helper_memcpy: u32,
    first_user_fn: u32,
}

impl<'a> FnEmitter<'a> {
    fn emit_stmts(&mut self, stmts: &[IrStmt]) {
        for stmt in stmts {
            self.emit_stmt(stmt);
        }
    }

    fn emit_stmt(&mut self, stmt: &IrStmt) {
        match stmt {
            IrStmt::SetLocal { local, value } => {
                self.emit_expr(value);
                self.wasm_fn.instruction(&W::LocalSet(local.0));
            }
            IrStmt::StoreI64 { ptr, offset, value } => {
                self.emit_expr(ptr);
                self.wasm_fn.instruction(&W::I32WrapI64);
                self.emit_expr(value);
                self.wasm_fn
                    .instruction(&W::I64Store(mem_arg(*offset as u64, 0)));
            }
            IrStmt::StoreF64 { ptr, offset, value } => {
                self.emit_expr(ptr);
                self.wasm_fn.instruction(&W::I32WrapI64);
                self.emit_expr(value);
                self.wasm_fn
                    .instruction(&W::F64Store(mem_arg(*offset as u64, 0)));
            }
            IrStmt::StoreU8 { ptr, value } => {
                self.emit_expr(ptr);
                self.wasm_fn.instruction(&W::I32WrapI64);
                self.emit_expr(value);
                self.wasm_fn.instruction(&W::I32WrapI64);
                self.wasm_fn.instruction(&W::I32Store8(mem_arg(0, 0)));
            }
            IrStmt::MemCopy { dst, src, len } => {
                self.emit_expr(dst);
                self.emit_expr(src);
                self.emit_expr(len);
                self.wasm_fn.instruction(&W::Call(self.helper_memcpy));
            }
            IrStmt::Expr(expr) => {
                let produces_val = self.expr_produces_value(expr);
                self.emit_expr(expr);
                if produces_val {
                    self.wasm_fn.instruction(&W::Drop);
                }
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                self.emit_expr(cond);
                self.wasm_fn.instruction(&W::I32WrapI64);
                self.wasm_fn.instruction(&W::If(BlockType::Empty));
                self.block_depth += 1;
                self.emit_stmts(then_body);
                if !else_body.is_empty() {
                    self.wasm_fn.instruction(&W::Else);
                    self.emit_stmts(else_body);
                }
                self.block_depth -= 1;
                self.wasm_fn.instruction(&W::End);
            }
            IrStmt::Loop(body) => {
                // block $break { loop $continue { body; br $continue } }
                self.wasm_fn.instruction(&W::Block(BlockType::Empty));
                self.block_depth += 1;
                let break_depth = self.block_depth;
                self.wasm_fn.instruction(&W::Loop(BlockType::Empty));
                self.block_depth += 1;
                let continue_depth = self.block_depth;
                self.loop_depths.push((continue_depth, break_depth));

                self.emit_stmts(body);
                self.wasm_fn.instruction(&W::Br(0));

                self.loop_depths.pop();
                self.block_depth -= 2;
                self.wasm_fn.instruction(&W::End);
                self.wasm_fn.instruction(&W::End);
            }
            IrStmt::Break => {
                if let Some(&(_, break_depth)) = self.loop_depths.last() {
                    let rel = self.block_depth - break_depth;
                    self.wasm_fn.instruction(&W::Br(rel));
                }
            }
            IrStmt::Continue => {
                if let Some(&(cont_depth, _)) = self.loop_depths.last() {
                    let rel = self.block_depth - cont_depth;
                    self.wasm_fn.instruction(&W::Br(rel));
                }
            }
            IrStmt::Return(opt_val) => {
                if let Some(v) = opt_val
                    && self.ret_ty != IrType::Void
                {
                    self.emit_expr(v);
                }
                self.wasm_fn.instruction(&W::Return);
            }
            IrStmt::TrapIfFalse { cond, msg } => {
                self.emit_expr(cond);
                self.wasm_fn.instruction(&W::I64Eqz);
                self.wasm_fn.instruction(&W::If(BlockType::Empty));
                self.wasm_fn
                    .instruction(&W::I64Const(self.str_addrs[msg.0 as usize]));
                self.wasm_fn.instruction(&W::Call(IMPORT_TRAP));
                self.wasm_fn.instruction(&W::Unreachable);
                self.wasm_fn.instruction(&W::End);
            }
        }
    }

    fn expr_produces_value(&self, expr: &IrExpr) -> bool {
        match expr {
            IrExpr::Call { ret_ty, .. }
            | IrExpr::CallIndirect { ret_ty, .. }
            | IrExpr::CallExtern { ret_ty, .. } => *ret_ty != IrType::Void,
            IrExpr::Builtin { op, .. } => !matches!(
                op,
                BuiltinOp::PrintI64
                    | BuiltinOp::PrintU64
                    | BuiltinOp::PrintF64
                    | BuiltinOp::PrintBool
                    | BuiltinOp::PrintStr
                    | BuiltinOp::PrintNewline
                    | BuiltinOp::Free
            ),
            _ => true,
        }
    }

    fn emit_expr(&mut self, expr: &IrExpr) {
        match expr {
            IrExpr::ConstI64(v) => {
                self.wasm_fn.instruction(&W::I64Const(*v));
            }
            IrExpr::ConstF64(v) => {
                self.wasm_fn.instruction(&W::F64Const((*v).into()));
            }
            IrExpr::StrConst(sid) => {
                self.wasm_fn
                    .instruction(&W::I64Const(self.str_addrs[sid.0 as usize]));
            }
            IrExpr::LocalGet(lid) => {
                self.wasm_fn.instruction(&W::LocalGet(lid.0));
            }
            IrExpr::NegI64(e) => {
                self.wasm_fn.instruction(&W::I64Const(0));
                self.emit_expr(e);
                self.wasm_fn.instruction(&W::I64Sub);
            }
            IrExpr::NegF64(e) => {
                self.emit_expr(e);
                self.wasm_fn.instruction(&W::F64Neg);
            }
            IrExpr::BoolNot(e) => {
                self.emit_expr(e);
                self.wasm_fn.instruction(&W::I64Eqz);
                self.wasm_fn.instruction(&W::I64ExtendI32U);
            }
            IrExpr::BinOp { op, lhs, rhs } => {
                self.emit_expr(lhs);
                self.emit_expr(rhs);
                match op {
                    IrBinOp::I64Add => self.wasm_fn.instruction(&W::I64Add),
                    IrBinOp::I64Sub => self.wasm_fn.instruction(&W::I64Sub),
                    IrBinOp::I64Mul => self.wasm_fn.instruction(&W::I64Mul),
                    IrBinOp::I64SDiv => self.wasm_fn.instruction(&W::I64DivS),
                    IrBinOp::I64UDiv => self.wasm_fn.instruction(&W::I64DivU),
                    IrBinOp::I64SRem => self.wasm_fn.instruction(&W::I64RemS),
                    IrBinOp::I64URem => self.wasm_fn.instruction(&W::I64RemU),
                    IrBinOp::BitAnd => self.wasm_fn.instruction(&W::I64And),
                    IrBinOp::BitOr => self.wasm_fn.instruction(&W::I64Or),
                    IrBinOp::BitXor => self.wasm_fn.instruction(&W::I64Xor),
                    IrBinOp::Shl => self.wasm_fn.instruction(&W::I64Shl),
                    IrBinOp::ShrS => self.wasm_fn.instruction(&W::I64ShrS),
                    IrBinOp::ShrU => self.wasm_fn.instruction(&W::I64ShrU),
                    IrBinOp::F64Add => self.wasm_fn.instruction(&W::F64Add),
                    IrBinOp::F64Sub => self.wasm_fn.instruction(&W::F64Sub),
                    IrBinOp::F64Mul => self.wasm_fn.instruction(&W::F64Mul),
                    IrBinOp::F64Div => self.wasm_fn.instruction(&W::F64Div),
                    // Comparisons return i32 in WASM -> extend to i64
                    IrBinOp::I64Eq => {
                        self.wasm_fn.instruction(&W::I64Eq);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64Ne => {
                        self.wasm_fn.instruction(&W::I64Ne);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64SLt => {
                        self.wasm_fn.instruction(&W::I64LtS);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64SLe => {
                        self.wasm_fn.instruction(&W::I64LeS);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64SGt => {
                        self.wasm_fn.instruction(&W::I64GtS);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64SGe => {
                        self.wasm_fn.instruction(&W::I64GeS);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64ULt => {
                        self.wasm_fn.instruction(&W::I64LtU);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64ULe => {
                        self.wasm_fn.instruction(&W::I64LeU);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64UGt => {
                        self.wasm_fn.instruction(&W::I64GtU);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::I64UGe => {
                        self.wasm_fn.instruction(&W::I64GeU);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::F64Eq => {
                        self.wasm_fn.instruction(&W::F64Eq);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::F64Ne => {
                        self.wasm_fn.instruction(&W::F64Ne);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::F64Lt => {
                        self.wasm_fn.instruction(&W::F64Lt);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::F64Le => {
                        self.wasm_fn.instruction(&W::F64Le);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::F64Gt => {
                        self.wasm_fn.instruction(&W::F64Gt);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                    IrBinOp::F64Ge => {
                        self.wasm_fn.instruction(&W::F64Ge);
                        self.wasm_fn.instruction(&W::I64ExtendI32U)
                    }
                };
            }
            IrExpr::Call { fn_id, args, .. } => {
                for a in args {
                    self.emit_expr(a);
                }
                self.wasm_fn
                    .instruction(&W::Call(self.first_user_fn + fn_id.0));
            }
            IrExpr::CallIndirect {
                fn_idx,
                args,
                param_tys,
                ret_ty,
            } => {
                for a in args {
                    self.emit_expr(a);
                }
                self.emit_expr(fn_idx);
                self.wasm_fn.instruction(&W::I32WrapI64);
                let key = SigKey {
                    params: param_tys.iter().map(|t| ir_to_val_ty(*t)).collect(),
                    results: match ret_ty {
                        IrType::Void => vec![],
                        other => vec![ir_to_val_ty(*other)],
                    },
                };
                let type_index = self.type_map[&key];
                self.wasm_fn.instruction(&W::CallIndirect {
                    type_index,
                    table_index: 0,
                });
            }
            IrExpr::CallExtern {
                extern_id, args, ..
            } => {
                for a in args {
                    self.emit_expr(a);
                }
                let fn_idx = self.extern_fn_indices[*extern_id as usize];
                self.wasm_fn.instruction(&W::Call(fn_idx));
            }
            IrExpr::Builtin { op, args } => match op {
                BuiltinOp::PrintI64 => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(IMPORT_PRINT_I64));
                }
                BuiltinOp::PrintU64 => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(IMPORT_PRINT_U64));
                }
                BuiltinOp::PrintF64 => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(IMPORT_PRINT_F64));
                }
                BuiltinOp::PrintBool => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(IMPORT_PRINT_BOOL));
                }
                BuiltinOp::PrintStr => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(IMPORT_PRINT_STR));
                }
                BuiltinOp::PrintNewline => {
                    self.wasm_fn.instruction(&W::Call(IMPORT_PRINT_NEWLINE));
                }
                BuiltinOp::Alloc => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(self.helper_alloc));
                }
                BuiltinOp::Free => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(self.helper_free));
                }
                BuiltinOp::IsLivePtr => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(self.helper_is_live));
                }
                BuiltinOp::HeapLiveAllocs => {
                    self.wasm_fn.instruction(&W::GlobalGet(GLOBAL_LIVE_ALLOCS));
                }
                BuiltinOp::HeapLiveBytes => {
                    self.wasm_fn.instruction(&W::GlobalGet(GLOBAL_LIVE_BYTES));
                }
                BuiltinOp::LoadI64(off) => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::I32WrapI64);
                    self.wasm_fn
                        .instruction(&W::I64Load(mem_arg(*off as u64, 0)));
                }
                BuiltinOp::LoadF64(off) => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::I32WrapI64);
                    self.wasm_fn
                        .instruction(&W::F64Load(mem_arg(*off as u64, 0)));
                }
                BuiltinOp::LoadU8 => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::I32WrapI64);
                    self.wasm_fn.instruction(&W::I32Load8U(mem_arg(0, 0)));
                    self.wasm_fn.instruction(&W::I64ExtendI32U);
                }
                BuiltinOp::StrEq => {
                    self.emit_expr(&args[0]);
                    self.emit_expr(&args[1]);
                    self.wasm_fn.instruction(&W::Call(self.helper_str_eq));
                }
                BuiltinOp::StrLen => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::I32WrapI64);
                    self.wasm_fn.instruction(&W::I64Load(mem_arg(0, 3)));
                }
                BuiltinOp::AbsI64 => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(self.helper_abs_i64));
                }
                BuiltinOp::MinI64 => {
                    self.emit_expr(&args[0]);
                    self.emit_expr(&args[1]);
                    self.wasm_fn.instruction(&W::Call(self.helper_min_i64));
                }
                BuiltinOp::MaxI64 => {
                    self.emit_expr(&args[0]);
                    self.emit_expr(&args[1]);
                    self.wasm_fn.instruction(&W::Call(self.helper_max_i64));
                }
                BuiltinOp::I64ToF64 => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::F64ConvertI64S);
                }
                BuiltinOp::F64ToI64 => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::I64TruncSatF64S);
                }
                BuiltinOp::F64ToStr
                | BuiltinOp::FsRead
                | BuiltinOp::FsWrite
                | BuiltinOp::FsExists
                | BuiltinOp::FsRemove
                | BuiltinOp::FsListDir
                | BuiltinOp::NetHttpGet
                | BuiltinOp::NetHttpPost
                | BuiltinOp::HttpListen
                | BuiltinOp::HttpLocalPort
                | BuiltinOp::HttpAccept
                | BuiltinOp::HttpReqMethod
                | BuiltinOp::HttpReqPath
                | BuiltinOp::HttpReqBody
                | BuiltinOp::HttpRespond
                | BuiltinOp::HttpClose
                | BuiltinOp::StorageSet
                | BuiltinOp::StorageGet
                | BuiltinOp::StorageRemove
                | BuiltinOp::EnvGet
                | BuiltinOp::ArgsLen
                | BuiltinOp::ArgsGet
                | BuiltinOp::ClockMs => {
                    for a in args {
                        self.emit_expr(a);
                    }
                    if let Some(slot) = optional_builtin_slot(*op)
                        && let Some(idx) = self.opt_imports[slot]
                    {
                        self.wasm_fn.instruction(&W::Call(idx));
                    } else {
                        self.wasm_fn.instruction(&W::I64Const(0));
                    }
                }
            },
        }
    }
}
