//! Content-addressed incremental AST cache (`.ia/cache/<hash>.ast.json`).
//!
//! Stores clean parsed `ia_ast::Program` JSON keyed by FNV-1a 64-bit hash of
//! `(file, source)` so unmodified modules skip lexing & parsing on rebuild.

use ia_ast::Program;
use std::fs;
use std::path::{Path, PathBuf};

fn content_hash_hex(file: &str, source: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in file.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^= 0xff;
    h = h.wrapping_mul(0x100000001b3);
    for &b in source.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn cache_entry_path(cache_dir: &Path, file: &str, source: &str) -> PathBuf {
    cache_dir.join(format!("v5_{}.ast.json", content_hash_hex(file, source)))
}

pub fn load_cached_program(cache_dir: Option<&Path>, file: &str, source: &str) -> Option<Program> {
    let dir = cache_dir?;
    let path = cache_entry_path(dir, file, source);
    let data = fs::read_to_string(path).ok()?;
    serde_json::from_str::<Program>(&data).ok()
}

pub fn save_cached_program(
    cache_dir: Option<&Path>,
    file: &str,
    source: &str,
    program: &Program,
) {
    let Some(dir) = cache_dir else {
        return;
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    if let Ok(json) = serde_json::to_string(program) {
        let _ = fs::write(cache_entry_path(dir, file, source), json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_ast_cache_hits_and_invalidates_on_edit() {
        let dir = std::env::temp_dir().join(format!("ia_cache_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let src1 = "pub fn answer() -> i64 { 42 }\n";
        let src2 = "pub fn answer() -> i64 { 43 }\n";
        let parsed1 = ia_parser::parse(src1, "mod.ia");
        assert!(parsed1.diagnostics.is_empty());

        save_cached_program(Some(&dir), "mod.ia", src1, &parsed1.program);
        let hit = load_cached_program(Some(&dir), "mod.ia", src1).expect("cache hit");
        assert_eq!(hit, parsed1.program);

        let miss = load_cached_program(Some(&dir), "mod.ia", src2);
        assert!(miss.is_none(), "modified source must miss cache");

        let _ = fs::remove_dir_all(&dir);
    }
}
