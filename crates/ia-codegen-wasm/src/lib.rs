//! WebAssembly (WASM) code generator for IA `TypedIR`.
//!
//! Pure Rust (`wasm-encoder`), zero external dependencies, self-validated via
//! `wasmparser::Validator`. Can itself be compiled to `wasm32-unknown-unknown`
//! for the zero-backend browser Playground.

use ia_ir::*;
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection,
    Function, FunctionSection, GlobalSection, GlobalType, ImportSection, Instruction as W,
    MemArg, MemArgTarget, MemorySection, MemoryType, Module, TypeSection, ValType,
};

const IMPORT_PRINT_I64: u32 = 0;
const IMPORT_PRINT_U64: u32 = 1;
const IMPORT_PRINT_F64: u32 = 2;
const IMPORT_PRINT_BOOL: u32 = 3;
const IMPORT_PRINT_STR: u32 = 4;
const IMPORT_PRINT_NEWLINE: u32 = 5;
const IMPORT_TRAP: u32 = 6;
const NUM_IMPORTS: u32 = 7;

const HELPER_ALLOC: u32 = NUM_IMPORTS;
const HELPER_STR_EQ: u32 = NUM_IMPORTS + 1;
const HELPER_ABS_I64: u32 = NUM_IMPORTS + 2;
const HELPER_MIN_I64: u32 = NUM_IMPORTS + 3;
const HELPER_MAX_I64: u32 = NUM_IMPORTS + 4;
const HELPER_MEMCPY: u32 = NUM_IMPORTS + 5;
const FIRST_USER_FN: u32 = NUM_IMPORTS + 6;

const GLOBAL_HEAP_PTR: u32 = 0;

/// Compile an `IrModule` into a validated WebAssembly binary.
pub fn compile_wasm(module: &IrModule) -> Result<Vec<u8>, String> {
    // 1. Lay out static strings in linear memory starting at offset 8
    let mut data_bytes = Vec::new();
    let mut str_addrs = Vec::with_capacity(module.strings.len());
    let base_offset: u32 = 8;

    for s in &module.strings {
        // Align to 8 bytes
        while (base_offset as usize + data_bytes.len()) % 8 != 0 {
            data_bytes.push(0);
        }
        let addr = base_offset + data_bytes.len() as u32;
        str_addrs.push(addr as i64);
        let bytes = s.as_bytes();
        data_bytes.extend_from_slice(&(bytes.len() as i64).to_le_bytes());
        data_bytes.extend_from_slice(bytes);
    }

    let heap_start: i32 = align_up_8((base_offset as usize + data_bytes.len()).max(64)) as i32;

    // 2. Build WASM sections
    let mut wasm = Module::new();
    let mut types = TypeSection::new();
    let mut imports = ImportSection::new();
    let mut functions = FunctionSection::new();
    let mut exports = ExportSection::new();
    let mut codes = CodeSection::new();

    // Common signatures for imports and helpers:
    // type 0: (i64) -> ()
    types.ty().function([ValType::I64], []);
    // type 1: (f64) -> ()
    types.ty().function([ValType::F64], []);
    // type 2: () -> ()
    types.ty().function([], []);
    // type 3: (i64) -> (i64)
    types.ty().function([ValType::I64], [ValType::I64]);
    // type 4: (i64, i64) -> (i64)
    types.ty().function([ValType::I64, ValType::I64], [ValType::I64]);
    // type 5: (i64, i64, i64) -> ()
    types
        .ty()
        .function([ValType::I64, ValType::I64, ValType::I64], []);

    let mut next_type_idx = 6u32;

    // Imports (indices 0..7)
    imports.import("env", "print_i64", EntityType::Function(0));
    imports.import("env", "print_u64", EntityType::Function(0));
    imports.import("env", "print_f64", EntityType::Function(1));
    imports.import("env", "print_bool", EntityType::Function(0));
    imports.import("env", "print_str", EntityType::Function(0));
    imports.import("env", "print_newline", EntityType::Function(2));
    imports.import("env", "trap", EntityType::Function(0));

    // Helper function declarations
    functions.function(3); // __ia_alloc: (i64) -> i64
    functions.function(4); // __ia_str_eq: (i64, i64) -> i64
    functions.function(3); // __ia_abs_i64: (i64) -> i64
    functions.function(4); // __ia_min_i64: (i64, i64) -> i64
    functions.function(4); // __ia_max_i64: (i64, i64) -> i64
    functions.function(5); // __ia_memcpy: (i64, i64, i64) -> ()

    // User function types & declarations
    for func in &module.functions {
        let params: Vec<ValType> = func.params.iter().map(|p| ir_to_val_ty(p.ty)).collect();
        let results: Vec<ValType> = match func.ret_ty {
            IrType::Void => vec![],
            other => vec![ir_to_val_ty(other)],
        };
        types.ty().function(params, results);
        functions.function(next_type_idx);
        next_type_idx += 1;

        if func.exported {
            exports.export(&func.name, ExportKind::Func, FIRST_USER_FN + func.id.0);
        }
    }

    // Export linear memory so host can read strings
    exports.export("memory", ExportKind::Memory, 0);

    // Memory section (initial 16 pages = 1 MiB, growable)
    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 16,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });

    // Global section: mutable heap pointer
    let mut globals = GlobalSection::new();
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(heap_start),
    );

    // Emit helper function bodies
    codes.function(&emit_alloc_helper());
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
        };
        emitter.emit_stmts(&func.body);
        // Ensure a valid default return if control falls off end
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

    wasm.section(&types);
    wasm.section(&imports);
    wasm.section(&functions);
    wasm.section(&memories);
    wasm.section(&globals);
    wasm.section(&exports);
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

/// `__ia_alloc(size: i64) -> i64`: 8-byte aligned linear bump allocator with automatic memory.grow.
fn emit_alloc_helper() -> Function {
    // param 0: size (i64)
    // local 1: aligned_size (i32)
    // local 2: ptr (i32)
    // local 3: end (i32)
    // local 4: cur_bytes (i32)
    let mut f = Function::new([(4, ValType::I32)]);
    // aligned_size = ((size as i32) + 7) & !7
    f.instruction(&W::LocalGet(0));
    f.instruction(&W::I32WrapI64);
    f.instruction(&W::I32Const(7));
    f.instruction(&W::I32Add);
    f.instruction(&W::I32Const(-8));
    f.instruction(&W::I32And);
    f.instruction(&W::LocalSet(1));

    // ptr = heap_ptr
    f.instruction(&W::GlobalGet(GLOBAL_HEAP_PTR));
    f.instruction(&W::LocalTee(2));
    // end = ptr + aligned_size
    f.instruction(&W::LocalGet(1));
    f.instruction(&W::I32Add);
    f.instruction(&W::LocalTee(3));

    // cur_bytes = memory.size * 65536
    f.instruction(&W::MemorySize(0));
    f.instruction(&W::I32Const(16));
    f.instruction(&W::I32Shl);
    f.instruction(&W::LocalTee(4));

    // if end > cur_bytes { grow enough pages }
    f.instruction(&W::I32GtU);
    f.instruction(&W::If(BlockType::Empty));
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::LocalGet(4));
    f.instruction(&W::I32Sub);
    f.instruction(&W::I32Const(65535));
    f.instruction(&W::I32Add);
    f.instruction(&W::I32Const(16));
    f.instruction(&W::I32ShrU);
    f.instruction(&W::MemoryGrow(0));
    f.instruction(&W::Drop);
    f.instruction(&W::End);

    // heap_ptr = end
    f.instruction(&W::LocalGet(3));
    f.instruction(&W::GlobalSet(GLOBAL_HEAP_PTR));

    // return ptr as i64 (unsigned extend)
    f.instruction(&W::LocalGet(2));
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
                self.wasm_fn.instruction(&W::Call(HELPER_MEMCPY));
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
                if let Some(v) = opt_val {
                    if self.ret_ty != IrType::Void {
                        self.emit_expr(v);
                    }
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
            IrExpr::Call { ret_ty, .. } => *ret_ty != IrType::Void,
            IrExpr::Builtin { op, .. } => !matches!(
                op,
                BuiltinOp::PrintI64
                    | BuiltinOp::PrintU64
                    | BuiltinOp::PrintF64
                    | BuiltinOp::PrintBool
                    | BuiltinOp::PrintStr
                    | BuiltinOp::PrintNewline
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
                self.wasm_fn.instruction(&W::Call(FIRST_USER_FN + fn_id.0));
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
                    self.wasm_fn.instruction(&W::Call(HELPER_ALLOC));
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
                    self.wasm_fn.instruction(&W::Call(HELPER_STR_EQ));
                }
                BuiltinOp::StrLen => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::I32WrapI64);
                    self.wasm_fn.instruction(&W::I64Load(mem_arg(0, 3)));
                }
                BuiltinOp::AbsI64 => {
                    self.emit_expr(&args[0]);
                    self.wasm_fn.instruction(&W::Call(HELPER_ABS_I64));
                }
                BuiltinOp::MinI64 => {
                    self.emit_expr(&args[0]);
                    self.emit_expr(&args[1]);
                    self.wasm_fn.instruction(&W::Call(HELPER_MIN_I64));
                }
                BuiltinOp::MaxI64 => {
                    self.emit_expr(&args[0]);
                    self.emit_expr(&args[1]);
                    self.wasm_fn.instruction(&W::Call(HELPER_MAX_I64));
                }
            },
        }
    }
}
