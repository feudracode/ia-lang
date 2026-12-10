//! DWARF debug info generation (`.debug_info`, `.debug_abbrev`, `.debug_line`, `.debug_str`)
//! for Cranelift native object files using `gimli::write` + `object::write`.

use gimli::write::{
    Address, AttributeValue, DwarfUnit, EndianVec, LineProgram, LineString, Sections, Writer,
};
use gimli::{Encoding, Format, LineEncoding, LittleEndian};
use ia_ir::IrModule;
use object::write::{Object, Relocation, SectionId, StandardSegment, SymbolId};
use object::{BinaryFormat, RelocationEncoding, RelocationFlags, RelocationKind, SectionKind};

#[derive(Clone)]
struct DwarfReloc {
    offset: u64,
    size: u8,
    symbol: usize,
    addend: i64,
}

#[derive(Clone)]
struct DwarfWriter {
    buf: EndianVec<LittleEndian>,
    relocs: Vec<DwarfReloc>,
}

impl DwarfWriter {
    fn new() -> Self {
        Self {
            buf: EndianVec::new(LittleEndian),
            relocs: Vec::new(),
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
                    symbol,
                    addend,
                });
                self.buf.write(&0u64.to_le_bytes()[..sz])
            }
        }
    }
}

/// Append DWARF v4 debug sections (`.debug_info`, `.debug_abbrev`, `.debug_line`, `.debug_str`)
/// to a Cranelift `object::write::Object` describing all user functions and their IA source locations.
pub fn emit_dwarf_sections(
    obj: &mut Object<'_>,
    ir_module: &IrModule,
    source_file: &str,
    fn_symbols: &[(String, SymbolId, u32, u32, u32)], // (name, sym_id, line, col, code_size)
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
            AttributeValue::String(b"ia-lang 0.4 Cranelift".to_vec()),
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
    for (idx, (fname, _sym_id, line, col, code_size)) in fn_symbols.iter().enumerate() {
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
        line_program.row().file = file_id;
        line_program.row().line = line_num;
        line_program.row().column = col_num;
        line_program.row().address_offset = 0;
        line_program.generate_row();
        line_program.end_sequence(size);
    }

    dwarf.unit.line_program = line_program;

    let mut sections = Sections::new(DwarfWriter::new());
    dwarf
        .write(&mut sections)
        .map_err(|e| format!("DWARF write error: {e:?}"))?;

    let is_macho = obj.format() == BinaryFormat::MachO;
    let mut section_ids: Vec<(gimli::SectionId, SectionId)> = Vec::new();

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
        for reloc in &writer.relocs {
            if let Some(&(_, sym_id, _, _, _)) = fn_symbols.get(reloc.symbol) {
                let _ = obj.add_relocation(
                    sec_id,
                    Relocation {
                        offset: reloc.offset,
                        symbol: sym_id,
                        addend: reloc.addend,
                        flags: RelocationFlags::Generic {
                            kind: RelocationKind::Absolute,
                            encoding: RelocationEncoding::Generic,
                            size: reloc.size * 8,
                        },
                    },
                );
            }
        }
        section_ids.push((id, sec_id));
        Ok(())
    })?;

    Ok(())
}
