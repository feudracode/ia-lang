//! DWARF debug info generation (`.debug_info`, `.debug_abbrev`, `.debug_line`, `.debug_str`)
//! for Cranelift native object files using `gimli::write` + `object::write`.

use gimli::write::{
    Address, AttributeValue, DwarfUnit, EndianVec, LineProgram, LineString, Sections, Writer,
};
use gimli::{Encoding, Format, LineEncoding, LittleEndian};
use ia_ir::IrModule;
use object::write::{Object, Relocation, SectionId, StandardSegment, SymbolId};
use object::{BinaryFormat, RelocationEncoding, RelocationFlags, RelocationKind, SectionKind};
use std::collections::HashMap;

#[derive(Clone)]
enum DwarfRelocTarget {
    FuncSymbol(usize),
    Section(gimli::SectionId),
}

#[derive(Clone)]
struct DwarfReloc {
    offset: u64,
    size: u8,
    target: DwarfRelocTarget,
    addend: i64,
}

#[derive(Clone)]
struct DwarfWriter {
    buf: EndianVec<LittleEndian>,
    relocs: Vec<DwarfReloc>,
    emit_section_relocs: bool,
}

impl DwarfWriter {
    fn new(emit_section_relocs: bool) -> Self {
        Self {
            buf: EndianVec::new(LittleEndian),
            relocs: Vec::new(),
            emit_section_relocs,
        }
    }
}

impl Writer for DwarfWriter {
    type Endian = LittleEndian;

    fn endian(&self) -> Self::Endian {
        LittleEndian
    }

    fn len(&self) -> usize {
        self.buf.len()
    }

    fn write(&mut self, bytes: &[u8]) -> gimli::write::Result<()> {
        self.buf.write(bytes)
    }

    fn write_at(&mut self, offset: usize, bytes: &[u8]) -> gimli::write::Result<()> {
        self.buf.write_at(offset, bytes)
    }

    fn write_address(&mut self, address: Address, size: u8) -> gimli::write::Result<()> {
        let sz = usize::from(size).min(8);
        match address {
            Address::Constant(val) => self.buf.write(&val.to_le_bytes()[..sz]),
            Address::Symbol { symbol, addend } => {
                let offset = self.len() as u64;
                self.relocs.push(DwarfReloc {
                    offset,
                    size,
                    target: DwarfRelocTarget::FuncSymbol(symbol),
                    addend,
                });
                self.buf.write(&0u64.to_le_bytes()[..sz])
            }
        }
    }

    fn write_offset(
        &mut self,
        val: usize,
        section: gimli::SectionId,
        size: u8,
    ) -> gimli::write::Result<()> {
        if self.emit_section_relocs {
            let offset = self.len() as u64;
            let sz = usize::from(size).min(8);
            self.relocs.push(DwarfReloc {
                offset,
                size,
                target: DwarfRelocTarget::Section(section),
                addend: val as i64,
            });
            self.buf.write(&0u64.to_le_bytes()[..sz])
        } else {
            self.write_udata(val as u64, size)
        }
    }

    fn write_offset_at(
        &mut self,
        offset: usize,
        val: usize,
        section: gimli::SectionId,
        size: u8,
    ) -> gimli::write::Result<()> {
        if self.emit_section_relocs {
            let sz = usize::from(size).min(8);
            self.relocs.push(DwarfReloc {
                offset: offset as u64,
                size,
                target: DwarfRelocTarget::Section(section),
                addend: val as i64,
            });
            self.buf.write_at(offset, &0u64.to_le_bytes()[..sz])
        } else {
            self.write_udata_at(offset, val as u64, size)
        }
    }
}

/// `(name, sym_id, line, col, code_size, [(offset, line)])`
pub type DwarfFnSymbol = (String, SymbolId, u32, u32, u32, Vec<(u32, u32)>);

/// Append DWARF v4 debug sections (`.debug_info`, `.debug_abbrev`, `.debug_line`, `.debug_str`)
/// to a Cranelift `object::write::Object` describing all user functions and their IA source locations.
pub fn emit_dwarf_sections(
    obj: &mut Object<'_>,
    ir_module: &IrModule,
    source_file: &str,
    fn_symbols: &[DwarfFnSymbol],
) -> Result<(), String> {
    let encoding = Encoding {
        format: Format::Dwarf32,
        version: 4,
        address_size: 8,
    };

    let mut dwarf = DwarfUnit::new(encoding);
    let comp_dir = ".";
    let file_name = if source_file.is_empty() {
        "main.ia"
    } else {
        source_file
    };

    let line_encoding = LineEncoding::default();
    let mut line_program = LineProgram::new(
        encoding,
        line_encoding,
        LineString::new(comp_dir.as_bytes(), encoding, &mut dwarf.line_strings),
        None,
        LineString::new(file_name.as_bytes(), encoding, &mut dwarf.line_strings),
        None,
    );
    let dir_id = line_program.default_directory();
    let file_id = line_program.add_file(
        LineString::new(file_name.as_bytes(), encoding, &mut dwarf.line_strings),
        dir_id,
        None,
    );

    let root = dwarf.unit.root();
    {
        let root_entry = dwarf.unit.get_mut(root);
        root_entry.set(
            gimli::DW_AT_producer,
            AttributeValue::String(b"ia-lang 0.5 Cranelift".to_vec()),
        );
        root_entry.set(
            gimli::DW_AT_name,
            AttributeValue::String(file_name.as_bytes().to_vec()),
        );
        root_entry.set(
            gimli::DW_AT_comp_dir,
            AttributeValue::String(comp_dir.as_bytes().to_vec()),
        );
        root_entry.set(
            gimli::DW_AT_language,
            AttributeValue::Language(gimli::DW_LANG_Rust),
        );
    }

    let _ = ir_module;
    for (idx, (fname, _sym_id, line, col, code_size, line_rows)) in fn_symbols.iter().enumerate() {
        let line_num = (*line).max(1) as u64;
        let col_num = (*col).max(1) as u64;
        let size = (*code_size).max(1) as u64;

        let sub = dwarf.unit.add(root, gimli::DW_TAG_subprogram);
        let entry = dwarf.unit.get_mut(sub);
        entry.set(
            gimli::DW_AT_name,
            AttributeValue::String(fname.as_bytes().to_vec()),
        );
        entry.set(gimli::DW_AT_decl_file, AttributeValue::FileIndex(Some(file_id)));
        entry.set(gimli::DW_AT_decl_line, AttributeValue::Udata(line_num));
        entry.set(gimli::DW_AT_decl_column, AttributeValue::Udata(col_num));
        entry.set(
            gimli::DW_AT_low_pc,
            AttributeValue::Address(Address::Symbol {
                symbol: idx,
                addend: 0,
            }),
        );
        entry.set(gimli::DW_AT_high_pc, AttributeValue::Udata(size));

        line_program.begin_sequence(Some(Address::Symbol {
            symbol: idx,
            addend: 0,
        }));
        if line_rows.is_empty() {
            line_program.row().file = file_id;
            line_program.row().line = line_num;
            line_program.row().column = col_num;
            line_program.row().address_offset = 0;
            line_program.generate_row();
        } else {
            for &(off, row_line) in line_rows {
                if u64::from(off) < size {
                    line_program.row().file = file_id;
                    line_program.row().line = u64::from(row_line.max(1));
                    line_program.row().column = col_num;
                    line_program.row().address_offset = u64::from(off);
                    line_program.generate_row();
                }
            }
        }
        line_program.end_sequence(size);
    }

    dwarf.unit.line_program = line_program;

    let format = obj.format();
    let is_macho = format == BinaryFormat::MachO;
    let is_coff = format == BinaryFormat::Coff;

    // On ELF and COFF, cross-section DWARF offsets (e.g. `debug_abbrev_offset`, `DW_AT_stmt_list`,
    // `DW_FORM_strp`) must carry section relocations so linking after another `-g` object does not
    // mispoint offsets into the first object's DWARF sections. Mach-O keeps DWARF per `.o` file.
    let mut sections = Sections::new(DwarfWriter::new(!is_macho));
    dwarf
        .write(&mut sections)
        .map_err(|e| format!("DWARF write error: {e:?}"))?;

    // Pass 1: create every non-empty debug section and append its raw bytes.
    let mut section_ids: HashMap<gimli::SectionId, SectionId> = HashMap::new();
    sections.for_each(|id, writer| -> Result<(), String> {
        let data = writer.buf.slice();
        if data.is_empty() {
            return Ok(());
        }
        let name = if is_macho {
            id.name().replace(".debug_", "__debug_")
        } else {
            id.name().to_string()
        };
        let segment = if is_macho {
            b"__DWARF".to_vec()
        } else {
            obj.segment_name(StandardSegment::Debug).to_vec()
        };
        let sec_id = obj.add_section(segment, name.into_bytes(), SectionKind::Debug);
        obj.append_section_data(sec_id, data, 1);
        section_ids.insert(id, sec_id);
        Ok(())
    })?;

    // Pass 2: emit both function-address and cross-section offset relocations.
    sections.for_each(|id, writer| -> Result<(), String> {
        let Some(&sec_id) = section_ids.get(&id) else {
            return Ok(());
        };
        for reloc in &writer.relocs {
            match reloc.target {
                DwarfRelocTarget::FuncSymbol(idx) => {
                    if let Some((_, sym_id, _, _, _, _)) = fn_symbols.get(idx) {
                        obj.add_relocation(
                            sec_id,
                            Relocation {
                                offset: reloc.offset,
                                symbol: *sym_id,
                                addend: reloc.addend,
                                flags: RelocationFlags::Generic {
                                    kind: RelocationKind::Absolute,
                                    encoding: RelocationEncoding::Generic,
                                    size: reloc.size * 8,
                                },
                            },
                        )
                        .map_err(|e| format!("DWARF symbol relocation error: {e}"))?;
                    }
                }
                DwarfRelocTarget::Section(target_id) => {
                    if let Some(&target_sec) = section_ids.get(&target_id) {
                        let target_sym = obj.section_symbol(target_sec);
                        let kind = if is_coff {
                            RelocationKind::SectionOffset
                        } else {
                            RelocationKind::Absolute
                        };
                        obj.add_relocation(
                            sec_id,
                            Relocation {
                                offset: reloc.offset,
                                symbol: target_sym,
                                addend: reloc.addend,
                                flags: RelocationFlags::Generic {
                                    kind,
                                    encoding: RelocationEncoding::Generic,
                                    size: reloc.size * 8,
                                },
                            },
                        )
                        .map_err(|e| format!("DWARF section relocation error: {e}"))?;
                    }
                }
            }
        }
        Ok(())
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ia_ir::{FnId, IrExpr, IrFunction, IrLocal, IrStmt, IrType, LocalId};
    use object::{Object as _, ObjectSection as _};

    #[test]
    fn emits_per_statement_dwarf_line_rows() {
        let ir = IrModule {
            strings: Vec::new(),
            extern_fns: Vec::new(),
            fn_table: Vec::new(),
            tests: Vec::new(),
            main_fn: None,
            has_mvu: false,
            opt_stats: ia_ir::opt::OptStats::default(),
            functions: vec![IrFunction {
                id: FnId(0),
                name: "multi_line".into(),
                exported: true,
                params: vec![IrLocal { id: LocalId(0), name: "x".into(), ty: IrType::I64 }],
                locals: vec![
                    IrLocal { id: LocalId(1), name: "a".into(), ty: IrType::I64 },
                    IrLocal { id: LocalId(2), name: "b".into(), ty: IrType::I64 },
                ],
                stack_slots: Vec::new(),
                source_file: "multi.ia".into(),
                source_line: 10,
                source_col: 1,
                ret_ty: IrType::I64,
                body: vec![
                    IrStmt::SourceLine(11),
                    IrStmt::Expr(IrExpr::Builtin {
                        op: ia_ir::BuiltinOp::PrintI64,
                        args: vec![IrExpr::LocalGet(LocalId(0))],
                    }),
                    IrStmt::SourceLine(12),
                    IrStmt::Expr(IrExpr::Builtin {
                        op: ia_ir::BuiltinOp::PrintI64,
                        args: vec![IrExpr::BinOp {
                            op: ia_ir::IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(LocalId(0))),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        }],
                    }),
                    IrStmt::SourceLine(13),
                    IrStmt::Return(Some(IrExpr::BinOp {
                        op: ia_ir::IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(LocalId(0))),
                        rhs: Box::new(IrExpr::ConstI64(2)),
                    })),
                ],
            }],
        };

        let obj_bytes = crate::compile_object_for_target(&ir, None, "multi.ia", true)
            .expect("compile_object_for_target");
        let parsed = object::File::parse(&*obj_bytes).expect("parse object");
        let line_sec = parsed
            .sections()
            .find(|s| s.name().map(|n| n.ends_with("debug_line")).unwrap_or(false))
            .expect("debug_line section present");
        let data = line_sec.data().expect("debug_line bytes");
        assert!(!data.is_empty());

        let debug_line = gimli::DebugLine::new(data, gimli::LittleEndian);
        let prog = debug_line
            .program(gimli::DebugLineOffset(0), 8, None, None)
            .expect("parse DWARF line program");
        let mut lines = Vec::new();
        let mut rows = prog.rows();
        while let Ok(Some((_, row))) = rows.next_row() {
            if let Some(ln) = row.line() {
                lines.push(ln.get());
            }
        }
        assert!(lines.contains(&11), "expected line 11 in {lines:?}");
        assert!(lines.contains(&12), "expected line 12 in {lines:?}");
        assert!(lines.contains(&13), "expected line 13 in {lines:?}");
    }
}
