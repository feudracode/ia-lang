//! Native SQLite structured storage backend (`rusqlite` bundled), shared by Cranelift JIT and Wasmtime.

use rusqlite::types::ValueRef;
use rusqlite::{Connection, params_from_iter};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

struct DbRegistry {
    conns: HashMap<i64, Arc<Mutex<Connection>>>,
    next_id: i64,
}

static DB_REGISTRY: LazyLock<Mutex<DbRegistry>> = LazyLock::new(|| {
    Mutex::new(DbRegistry {
        conns: HashMap::new(),
        next_id: 1,
    })
});

pub fn db_open_shared(path: &str) -> Result<i64, String> {
    let conn = if path == ":memory:" || path.is_empty() {
        Connection::open_in_memory()
    } else {
        Connection::open(path)
    }
    .map_err(|e| format!("sqlite open failed: {e}"))?;
    let mut reg = DB_REGISTRY.lock().unwrap();
    let id = reg.next_id;
    reg.next_id += 1;
    reg.conns.insert(id, Arc::new(Mutex::new(conn)));
    Ok(id)
}

pub fn db_exec_shared(db: i64, sql: &str, params: &[String]) -> Result<i64, String> {
    let arc = {
        let reg = DB_REGISTRY.lock().unwrap();
        reg.conns
            .get(&db)
            .cloned()
            .ok_or_else(|| "invalid sqlite database handle".to_string())?
    };
    let conn = arc.lock().unwrap();
    if params.is_empty() {
        // Support multi-statement DDL scripts when no bind params are passed
        if sql.trim().contains(';') && sql.trim().matches(';').count() > 1 {
            conn.execute_batch(sql)
                .map_err(|e| format!("sqlite exec error: {e}"))?;
            return Ok(conn.changes() as i64);
        }
        let changed = conn
            .execute(sql, [])
            .map_err(|e| format!("sqlite exec error: {e}"))?;
        Ok(changed as i64)
    } else {
        let changed = conn
            .execute(sql, params_from_iter(params.iter().map(|s| s.as_str())))
            .map_err(|e| format!("sqlite exec error: {e}"))?;
        Ok(changed as i64)
    }
}

fn json_escape(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn db_query_shared(db: i64, sql: &str, params: &[String]) -> Result<String, String> {
    let arc = {
        let reg = DB_REGISTRY.lock().unwrap();
        reg.conns
            .get(&db)
            .cloned()
            .ok_or_else(|| "invalid sqlite database handle".to_string())?
    };
    let conn = arc.lock().unwrap();
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("sqlite prepare error: {e}"))?;
    let col_names: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    let mut rows = stmt
        .query(params_from_iter(params.iter().map(|s| s.as_str())))
        .map_err(|e| format!("sqlite query error: {e}"))?;

    let mut out = String::from("[");
    let mut first_row = true;
    while let Some(row) = rows.next().map_err(|e| format!("sqlite row error: {e}"))? {
        if !first_row {
            out.push(',');
        }
        first_row = false;
        out.push('{');
        for (idx, col) in col_names.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            json_escape(col, &mut out);
            out.push(':');
            match row
                .get_ref(idx)
                .map_err(|e| format!("sqlite value error: {e}"))?
            {
                ValueRef::Null => out.push_str("null"),
                ValueRef::Integer(i) => out.push_str(&i.to_string()),
                ValueRef::Real(f) => {
                    if f.is_finite() {
                        out.push_str(&f.to_string());
                    } else {
                        out.push_str("null");
                    }
                }
                ValueRef::Text(bytes) => {
                    let s = String::from_utf8_lossy(bytes);
                    json_escape(&s, &mut out);
                }
                ValueRef::Blob(bytes) => {
                    let mut hex = String::with_capacity(bytes.len() * 2);
                    for b in bytes {
                        hex.push_str(&format!("{b:02x}"));
                    }
                    json_escape(&hex, &mut out);
                }
            }
        }
        out.push('}');
    }
    out.push(']');
    Ok(out)
}

pub fn db_close_shared(db: i64) {
    let mut reg = DB_REGISTRY.lock().unwrap();
    reg.conns.remove(&db);
}
