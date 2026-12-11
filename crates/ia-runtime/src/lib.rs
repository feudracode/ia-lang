//! Unified execution runtime supporting both WebAssembly (`wasmtime`) and
//! native machine code (`cranelift-jit`), plus automatic backend parity verification
//! and property-based contract fuzzing.

pub mod fuzz;

use ia_codegen_cranelift::{
    cmd_run_shared, db_close_shared, db_exec_shared, db_open_shared, db_query_shared,
    format_f64_canonical, fs_list_dir_sorted, fs_walk_dir_sorted, gzip_compress_bytes,
    gzip_decompress_bytes, http_accept_shared, http_close_shared, http_listen_shared,
    http_local_port_shared, http_req_field_shared, http_req_header_shared,
    http_req_query_param_shared, http_request_full, http_request_simple,
    http_respond_headers_shared, http_respond_shared, http_try_accept_shared,
    http_upgrade_ws_shared, run_jit, run_jit_batch, stdin_read_line_shared,
    time_local_offset_min_shared, ws_close_shared, ws_connect_shared, ws_recv_shared,
    ws_send_shared,
};
use ia_codegen_wasm::compile_wasm;
use ia_ir::IrModule;
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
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
    storage: HashMap<String, String>,
}

fn read_wasm_str_list(caller: &mut Caller<'_, WasmHostState>, ptr: i64) -> Vec<String> {
    let Some(wasmtime::Extern::Memory(mem)) = caller.get_export("memory") else {
        return Vec::new();
    };
    let (len, data_ptr) = {
        let data = mem.data(&*caller);
        let addr = ptr as usize;
        if ptr <= 0 || addr + 24 > data.len() {
            return Vec::new();
        }
        let len = i64::from_le_bytes(data[addr..addr + 8].try_into().unwrap()) as usize;
        let data_ptr = i64::from_le_bytes(data[addr + 16..addr + 24].try_into().unwrap()) as usize;
        (len, data_ptr)
    };
    let mut ptrs = Vec::with_capacity(len);
    {
        let data = mem.data(&*caller);
        if data_ptr + len * 8 > data.len() {
            return Vec::new();
        }
        for i in 0..len {
            let p = i64::from_le_bytes(data[data_ptr + i * 8..data_ptr + (i + 1) * 8].try_into().unwrap());
            ptrs.push(p);
        }
    }
    ptrs.into_iter().map(|p| read_wasm_str(caller, p)).collect()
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

fn alloc_wasm_bytes(c: &mut Caller<'_, WasmHostState>, size: i64) -> Option<(wasmtime::Memory, i64)> {
    let Some(wasmtime::Extern::Memory(mem)) = c.get_export("memory") else {
        return None;
    };
    let Some(wasmtime::Extern::Func(alloc_fn)) = c.get_export("__ia_alloc") else {
        return None;
    };
    let typed = alloc_fn.typed::<i64, i64>(&*c).ok()?;
    let ptr = typed.call(&mut *c, size).ok()?;
    Some((mem, ptr))
}

fn write_wasm_str(c: &mut Caller<'_, WasmHostState>, s: &str) -> i64 {
    let b = s.as_bytes();
    let Some((mem, ptr)) = alloc_wasm_bytes(c, (8 + b.len()) as i64) else {
        return 0;
    };
    let addr = ptr as usize;
    let data = mem.data_mut(c);
    data[addr..addr + 8].copy_from_slice(&(b.len() as i64).to_le_bytes());
    data[addr + 8..addr + 8 + b.len()].copy_from_slice(b);
    ptr
}

fn write_wasm_tagged_1(c: &mut Caller<'_, WasmHostState>, tag: i64, val: i64) -> i64 {
    let Some((mem, ptr)) = alloc_wasm_bytes(c, 16) else {
        return 0;
    };
    let addr = ptr as usize;
    let data = mem.data_mut(c);
    data[addr..addr + 8].copy_from_slice(&tag.to_le_bytes());
    data[addr + 8..addr + 16].copy_from_slice(&val.to_le_bytes());
    ptr
}

fn write_wasm_none(c: &mut Caller<'_, WasmHostState>) -> i64 {
    let Some((mem, ptr)) = alloc_wasm_bytes(c, 8) else {
        return 0;
    };
    let addr = ptr as usize;
    mem.data_mut(c)[addr..addr + 8].copy_from_slice(&1i64.to_le_bytes());
    ptr
}

fn write_wasm_str_list(c: &mut Caller<'_, WasmHostState>, items: &[String]) -> i64 {
    let mut ptrs = Vec::with_capacity(items.len());
    for s in items {
        ptrs.push(write_wasm_str(c, s));
    }
    let cap = items.len().max(4);
    let Some((mem_data, data_ptr)) = alloc_wasm_bytes(c, (cap * 8) as i64) else {
        return 0;
    };
    {
        let data = mem_data.data_mut(&mut *c);
        let daddr = data_ptr as usize;
        for (i, p) in ptrs.iter().enumerate() {
            data[daddr + i * 8..daddr + (i + 1) * 8].copy_from_slice(&p.to_le_bytes());
        }
    }
    let Some((mem_hdr, hdr_ptr)) = alloc_wasm_bytes(c, 24) else {
        return 0;
    };
    let data = mem_hdr.data_mut(c);
    let haddr = hdr_ptr as usize;
    data[haddr..haddr + 8].copy_from_slice(&(items.len() as i64).to_le_bytes());
    data[haddr + 8..haddr + 16].copy_from_slice(&(cap as i64).to_le_bytes());
    data[haddr + 16..haddr + 24].copy_from_slice(&data_ptr.to_le_bytes());
    hdr_ptr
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

    // Optional v0.2 host stdlib imports
    linker
        .func_wrap("env", "f64_to_str", |mut c: Caller<'_, WasmHostState>, v: f64| -> i64 {
            let s = format_f64_canonical(v);
            write_wasm_str(&mut c, &s)
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "fs_read", |mut c: Caller<'_, WasmHostState>, path_ptr: i64| -> i64 {
            let path = read_wasm_str(&mut c, path_ptr);
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let sptr = write_wasm_str(&mut c, &text);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e.to_string());
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "fs_write",
            |mut c: Caller<'_, WasmHostState>, path_ptr: i64, content_ptr: i64| -> i64 {
                let path = read_wasm_str(&mut c, path_ptr);
                let content = read_wasm_str(&mut c, content_ptr);
                match std::fs::write(&path, content.as_bytes()) {
                    Ok(()) => write_wasm_tagged_1(&mut c, 0, 0),
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e.to_string());
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "fs_exists", |mut c: Caller<'_, WasmHostState>, path_ptr: i64| -> i64 {
            let path = read_wasm_str(&mut c, path_ptr);
            i64::from(std::path::Path::new(&path).exists())
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "fs_remove", |mut c: Caller<'_, WasmHostState>, path_ptr: i64| -> i64 {
            let path = read_wasm_str(&mut c, path_ptr);
            match std::fs::remove_file(&path) {
                Ok(()) => write_wasm_tagged_1(&mut c, 0, 0),
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e.to_string());
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "net_http_get", |mut c: Caller<'_, WasmHostState>, url_ptr: i64| -> i64 {
            let url = read_wasm_str(&mut c, url_ptr);
            match http_request_simple("GET", &url, None, None) {
                Ok(body) => {
                    let sptr = write_wasm_str(&mut c, &body);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "net_http_post",
            |mut c: Caller<'_, WasmHostState>, url_ptr: i64, body_ptr: i64, ct_ptr: i64| -> i64 {
                let url = read_wasm_str(&mut c, url_ptr);
                let body = read_wasm_str(&mut c, body_ptr);
                let ct = read_wasm_str(&mut c, ct_ptr);
                match http_request_simple("POST", &url, Some(&body), Some(&ct)) {
                    Ok(resp) => {
                        let sptr = write_wasm_str(&mut c, &resp);
                        write_wasm_tagged_1(&mut c, 0, sptr)
                    }
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "fs_list_dir", |mut c: Caller<'_, WasmHostState>, path_ptr: i64| -> i64 {
            let path = read_wasm_str(&mut c, path_ptr);
            match fs_list_dir_sorted(&path) {
                Ok(names) => {
                    let lptr = write_wasm_str_list(&mut c, &names);
                    write_wasm_tagged_1(&mut c, 0, lptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_listen", |mut c: Caller<'_, WasmHostState>, addr_ptr: i64| -> i64 {
            let addr = read_wasm_str(&mut c, addr_ptr);
            match http_listen_shared(&addr) {
                Ok(id) => write_wasm_tagged_1(&mut c, 0, id),
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_local_port", |srv: i64| -> i64 {
            http_local_port_shared(srv)
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_accept", |mut c: Caller<'_, WasmHostState>, srv: i64| -> i64 {
            match http_accept_shared(srv) {
                Ok(rid) => write_wasm_tagged_1(&mut c, 0, rid),
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_req_method", |mut c: Caller<'_, WasmHostState>, req: i64| -> i64 {
            let s = http_req_field_shared(req, 0);
            write_wasm_str(&mut c, &s)
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_req_path", |mut c: Caller<'_, WasmHostState>, req: i64| -> i64 {
            let s = http_req_field_shared(req, 1);
            write_wasm_str(&mut c, &s)
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_req_body", |mut c: Caller<'_, WasmHostState>, req: i64| -> i64 {
            let s = http_req_field_shared(req, 2);
            write_wasm_str(&mut c, &s)
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "http_respond",
            |mut c: Caller<'_, WasmHostState>, req: i64, status: i64, ct_ptr: i64, body_ptr: i64| -> i64 {
                let ct = read_wasm_str(&mut c, ct_ptr);
                let body = read_wasm_str(&mut c, body_ptr);
                match http_respond_shared(req, status, &ct, &body) {
                    Ok(()) => write_wasm_tagged_1(&mut c, 0, 0),
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_close", |srv: i64| -> i64 {
            http_close_shared(srv);
            0
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "storage_set", |mut c: Caller<'_, WasmHostState>, k_ptr: i64, v_ptr: i64| -> i64 {
            let k = read_wasm_str(&mut c, k_ptr);
            let v = read_wasm_str(&mut c, v_ptr);
            c.data_mut().storage.insert(k, v);
            0
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "storage_get", |mut c: Caller<'_, WasmHostState>, k_ptr: i64| -> i64 {
            let k = read_wasm_str(&mut c, k_ptr);
            let found = c.data().storage.get(&k).cloned();
            match found {
                Some(v) => {
                    let sptr = write_wasm_str(&mut c, &v);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                None => write_wasm_none(&mut c),
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "storage_remove", |mut c: Caller<'_, WasmHostState>, k_ptr: i64| -> i64 {
            let k = read_wasm_str(&mut c, k_ptr);
            c.data_mut().storage.remove(&k);
            0
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "env_get", |mut c: Caller<'_, WasmHostState>, name_ptr: i64| -> i64 {
            let name = read_wasm_str(&mut c, name_ptr);
            match std::env::var(&name) {
                Ok(val) => {
                    let sptr = write_wasm_str(&mut c, &val);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                Err(_) => write_wasm_none(&mut c),
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "args_len", || -> i64 {
            std::env::args().count() as i64
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "args_get", |mut c: Caller<'_, WasmHostState>, idx: i64| -> i64 {
            if idx < 0 {
                return write_wasm_none(&mut c);
            }
            match std::env::args().nth(idx as usize) {
                Some(a) => {
                    let sptr = write_wasm_str(&mut c, &a);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                None => write_wasm_none(&mut c),
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "clock_ms", || -> i64 {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "time_local_offset_min", || -> i64 {
            time_local_offset_min_shared()
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "sleep_ms", |ms: i64| -> i64 {
            if ms > 0 {
                std::thread::sleep(Duration::from_millis(ms as u64));
            }
            0
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "net_http_put",
            |mut c: Caller<'_, WasmHostState>, url_ptr: i64, body_ptr: i64, ct_ptr: i64| -> i64 {
                let url = read_wasm_str(&mut c, url_ptr);
                let body = read_wasm_str(&mut c, body_ptr);
                let ct = read_wasm_str(&mut c, ct_ptr);
                match http_request_simple("PUT", &url, Some(&body), Some(&ct)) {
                    Ok(resp) => {
                        let sptr = write_wasm_str(&mut c, &resp);
                        write_wasm_tagged_1(&mut c, 0, sptr)
                    }
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "net_http_patch",
            |mut c: Caller<'_, WasmHostState>, url_ptr: i64, body_ptr: i64, ct_ptr: i64| -> i64 {
                let url = read_wasm_str(&mut c, url_ptr);
                let body = read_wasm_str(&mut c, body_ptr);
                let ct = read_wasm_str(&mut c, ct_ptr);
                match http_request_simple("PATCH", &url, Some(&body), Some(&ct)) {
                    Ok(resp) => {
                        let sptr = write_wasm_str(&mut c, &resp);
                        write_wasm_tagged_1(&mut c, 0, sptr)
                    }
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "net_http_delete", |mut c: Caller<'_, WasmHostState>, url_ptr: i64| -> i64 {
            let url = read_wasm_str(&mut c, url_ptr);
            match http_request_simple("DELETE", &url, None, None) {
                Ok(resp) => {
                    let sptr = write_wasm_str(&mut c, &resp);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "net_http_request",
            |mut c: Caller<'_, WasmHostState>, m_ptr: i64, url_ptr: i64, h_ptr: i64, b_ptr: i64| -> i64 {
                let method = read_wasm_str(&mut c, m_ptr);
                let url = read_wasm_str(&mut c, url_ptr);
                let headers = read_wasm_str(&mut c, h_ptr);
                let body = read_wasm_str(&mut c, b_ptr);
                let body_opt = if body.is_empty() { None } else { Some(body.as_str()) };
                match http_request_full(&method, &url, &headers, body_opt, None) {
                    Ok(resp) => {
                        let sptr = write_wasm_str(&mut c, &resp);
                        write_wasm_tagged_1(&mut c, 0, sptr)
                    }
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "http_req_header",
            |mut c: Caller<'_, WasmHostState>, req: i64, name_ptr: i64| -> i64 {
                let name = read_wasm_str(&mut c, name_ptr);
                match http_req_header_shared(req, &name) {
                    Some(v) => {
                        let sptr = write_wasm_str(&mut c, &v);
                        write_wasm_tagged_1(&mut c, 0, sptr)
                    }
                    None => write_wasm_none(&mut c),
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_req_query", |mut c: Caller<'_, WasmHostState>, req: i64| -> i64 {
            let q = http_req_field_shared(req, 3);
            write_wasm_str(&mut c, &q)
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "http_req_query_param",
            |mut c: Caller<'_, WasmHostState>, req: i64, key_ptr: i64| -> i64 {
                let key = read_wasm_str(&mut c, key_ptr);
                match http_req_query_param_shared(req, &key) {
                    Some(v) => {
                        let sptr = write_wasm_str(&mut c, &v);
                        write_wasm_tagged_1(&mut c, 0, sptr)
                    }
                    None => write_wasm_none(&mut c),
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "http_respond_headers",
            |mut c: Caller<'_, WasmHostState>, req: i64, status: i64, h_ptr: i64, body_ptr: i64| -> i64 {
                let hdrs = read_wasm_str(&mut c, h_ptr);
                let body = read_wasm_str(&mut c, body_ptr);
                match http_respond_headers_shared(req, status, &hdrs, &body) {
                    Ok(()) => write_wasm_tagged_1(&mut c, 0, 0),
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "ws_connect", |mut c: Caller<'_, WasmHostState>, url_ptr: i64| -> i64 {
            let url = read_wasm_str(&mut c, url_ptr);
            match ws_connect_shared(&url) {
                Ok(id) => write_wasm_tagged_1(&mut c, 0, id),
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "ws_send",
            |mut c: Caller<'_, WasmHostState>, ws: i64, msg_ptr: i64| -> i64 {
                let msg = read_wasm_str(&mut c, msg_ptr);
                match ws_send_shared(ws, &msg) {
                    Ok(()) => write_wasm_tagged_1(&mut c, 0, 0),
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "ws_recv", |mut c: Caller<'_, WasmHostState>, ws: i64| -> i64 {
            match ws_recv_shared(ws) {
                Ok(msg) => {
                    let sptr = write_wasm_str(&mut c, &msg);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "ws_close", |ws: i64| -> i64 {
            ws_close_shared(ws);
            0
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_upgrade_ws", |mut c: Caller<'_, WasmHostState>, req: i64| -> i64 {
            match http_upgrade_ws_shared(req) {
                Ok(id) => write_wasm_tagged_1(&mut c, 0, id),
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "db_open", |mut c: Caller<'_, WasmHostState>, path_ptr: i64| -> i64 {
            let path = read_wasm_str(&mut c, path_ptr);
            match db_open_shared(&path) {
                Ok(id) => write_wasm_tagged_1(&mut c, 0, id),
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "db_exec",
            |mut c: Caller<'_, WasmHostState>, db: i64, sql_ptr: i64| -> i64 {
                let sql = read_wasm_str(&mut c, sql_ptr);
                match db_exec_shared(db, &sql, &[]) {
                    Ok(n) => write_wasm_tagged_1(&mut c, 0, n),
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "db_exec_params",
            |mut c: Caller<'_, WasmHostState>, db: i64, sql_ptr: i64, params_ptr: i64| -> i64 {
                let sql = read_wasm_str(&mut c, sql_ptr);
                let params = read_wasm_str_list(&mut c, params_ptr);
                match db_exec_shared(db, &sql, &params) {
                    Ok(n) => write_wasm_tagged_1(&mut c, 0, n),
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "db_query",
            |mut c: Caller<'_, WasmHostState>, db: i64, sql_ptr: i64| -> i64 {
                let sql = read_wasm_str(&mut c, sql_ptr);
                match db_query_shared(db, &sql, &[]) {
                    Ok(json) => {
                        let sptr = write_wasm_str(&mut c, &json);
                        write_wasm_tagged_1(&mut c, 0, sptr)
                    }
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "db_query_params",
            |mut c: Caller<'_, WasmHostState>, db: i64, sql_ptr: i64, params_ptr: i64| -> i64 {
                let sql = read_wasm_str(&mut c, sql_ptr);
                let params = read_wasm_str_list(&mut c, params_ptr);
                match db_query_shared(db, &sql, &params) {
                    Ok(json) => {
                        let sptr = write_wasm_str(&mut c, &json);
                        write_wasm_tagged_1(&mut c, 0, sptr)
                    }
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "db_close", |db: i64| -> i64 {
            db_close_shared(db);
            0
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "math_sin", |x: f64| -> f64 { x.sin() })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "math_cos", |x: f64| -> f64 { x.cos() })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "math_tan", |x: f64| -> f64 { x.tan() })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "math_pow", |a: f64, b: f64| -> f64 { a.powf(b) })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "math_log", |x: f64| -> f64 { x.ln() })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "math_exp", |x: f64| -> f64 { x.exp() })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "gzip_compress", |mut c: Caller<'_, WasmHostState>, str_ptr: i64| -> i64 {
            let bytes = {
                let Some(wasmtime::Extern::Memory(mem)) = c.get_export("memory") else {
                    return 0;
                };
                let data = mem.data(&c);
                let addr = str_ptr as usize;
                if addr + 8 > data.len() {
                    Vec::new()
                } else {
                    let len = i64::from_le_bytes(data[addr..addr + 8].try_into().unwrap()).max(0) as usize;
                    if addr + 8 + len > data.len() {
                        Vec::new()
                    } else {
                        data[addr + 8..addr + 8 + len].to_vec()
                    }
                }
            };
            match gzip_compress_bytes(&bytes) {
                Ok(comp) => {
                    let Some((mem_d, dptr)) = alloc_wasm_bytes(&mut c, comp.len().max(1) as i64) else {
                        return 0;
                    };
                    if !comp.is_empty() {
                        mem_d.data_mut(&mut c)[dptr as usize..dptr as usize + comp.len()].copy_from_slice(&comp);
                    }
                    let Some((mem_b, bptr)) = alloc_wasm_bytes(&mut c, 16) else {
                        return 0;
                    };
                    {
                        let d = mem_b.data_mut(&mut c);
                        let ba = bptr as usize;
                        d[ba..ba + 8].copy_from_slice(&dptr.to_le_bytes());
                        d[ba + 8..ba + 16].copy_from_slice(&(comp.len() as i64).to_le_bytes());
                    }
                    write_wasm_tagged_1(&mut c, 0, bptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "gzip_decompress", |mut c: Caller<'_, WasmHostState>, buf_ptr: i64| -> i64 {
            let bytes = {
                let Some(wasmtime::Extern::Memory(mem)) = c.get_export("memory") else {
                    return 0;
                };
                let data = mem.data(&c);
                let addr = buf_ptr as usize;
                if addr + 16 > data.len() {
                    Vec::new()
                } else {
                    let dptr = i64::from_le_bytes(data[addr..addr + 8].try_into().unwrap()) as usize;
                    let len = i64::from_le_bytes(data[addr + 8..addr + 16].try_into().unwrap()).max(0) as usize;
                    if dptr + len > data.len() {
                        Vec::new()
                    } else {
                        data[dptr..dptr + len].to_vec()
                    }
                }
            };
            match gzip_decompress_bytes(&bytes) {
                Ok(s) => {
                    let sptr = write_wasm_str(&mut c, &s);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "stdin_read_line", |mut c: Caller<'_, WasmHostState>| -> i64 {
            match stdin_read_line_shared() {
                Ok(s) => {
                    let sptr = write_wasm_str(&mut c, &s);
                    write_wasm_tagged_1(&mut c, 0, sptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "env",
            "cmd_run",
            |mut c: Caller<'_, WasmHostState>, prog_ptr: i64, args_ptr: i64| -> i64 {
                let prog = read_wasm_str(&mut c, prog_ptr);
                let args = read_wasm_str_list(&mut c, args_ptr);
                match cmd_run_shared(&prog, &args) {
                    Ok((code, out_s, err_s)) => {
                        let op = write_wasm_str(&mut c, &out_s);
                        let ep = write_wasm_str(&mut c, &err_s);
                        let Some((mem_t, tptr)) = alloc_wasm_bytes(&mut c, 24) else {
                            return 0;
                        };
                        {
                            let d = mem_t.data_mut(&mut c);
                            let ta = tptr as usize;
                            d[ta..ta + 8].copy_from_slice(&code.to_le_bytes());
                            d[ta + 8..ta + 16].copy_from_slice(&op.to_le_bytes());
                            d[ta + 16..ta + 24].copy_from_slice(&ep.to_le_bytes());
                        }
                        write_wasm_tagged_1(&mut c, 0, tptr)
                    }
                    Err(e) => {
                        let eptr = write_wasm_str(&mut c, &e);
                        write_wasm_tagged_1(&mut c, 1, eptr)
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "fs_mkdir", |mut c: Caller<'_, WasmHostState>, path_ptr: i64| -> i64 {
            let path = read_wasm_str(&mut c, path_ptr);
            match std::fs::create_dir_all(&path) {
                Ok(()) => write_wasm_tagged_1(&mut c, 0, 0),
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e.to_string());
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "fs_walk_dir", |mut c: Caller<'_, WasmHostState>, path_ptr: i64| -> i64 {
            let path = read_wasm_str(&mut c, path_ptr);
            match fs_walk_dir_sorted(&path) {
                Ok(paths) => {
                    let lptr = write_wasm_str_list(&mut c, &paths);
                    write_wasm_tagged_1(&mut c, 0, lptr)
                }
                Err(e) => {
                    let eptr = write_wasm_str(&mut c, &e);
                    write_wasm_tagged_1(&mut c, 1, eptr)
                }
            }
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "fs_is_dir", |mut c: Caller<'_, WasmHostState>, path_ptr: i64| -> i64 {
            let path = read_wasm_str(&mut c, path_ptr);
            i64::from(std::path::Path::new(&path).is_dir())
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("env", "http_try_accept", |mut c: Caller<'_, WasmHostState>, srv: i64| -> i64 {
            match http_try_accept_shared(srv) {
                Some(rid) => write_wasm_tagged_1(&mut c, 0, rid),
                None => write_wasm_none(&mut c),
            }
        })
        .map_err(|e| e.to_string())?;

    // C FFI mirrors under `"c_extern"`
    linker
        .func_wrap("c_extern", "sqrt", |x: f64| x.sqrt())
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("c_extern", "sin", |x: f64| x.sin())
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("c_extern", "cos", |x: f64| x.cos())
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("c_extern", "floor", |x: f64| x.floor())
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("c_extern", "ceil", |x: f64| x.ceil())
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("c_extern", "fabs", |x: f64| x.abs())
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("c_extern", "pow", |a: f64, b: f64| a.powf(b))
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("c_extern", "labs", |x: i64| x.wrapping_abs())
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap("c_extern", "strlen", |mut c: Caller<'_, WasmHostState>, p: i64| -> i64 {
            if p <= 0 {
                return 0;
            }
            let Some(wasmtime::Extern::Memory(mem)) = c.get_export("memory") else {
                return 0;
            };
            let data = mem.data(&c);
            let mut idx = p as usize;
            let mut len = 0i64;
            while idx < data.len() && data[idx] != 0 {
                idx += 1;
                len += 1;
            }
            len
        })
        .map_err(|e| e.to_string())?;
    linker
        .func_wrap(
            "c_extern",
            "memcmp",
            |mut c: Caller<'_, WasmHostState>, a: i64, b: i64, n: i64| -> i64 {
                if n <= 0 || a == b || a <= 0 || b <= 0 {
                    return 0;
                }
                let Some(wasmtime::Extern::Memory(mem)) = c.get_export("memory") else {
                    return 0;
                };
                let data = mem.data(&c);
                let ua = a as usize;
                let ub = b as usize;
                let un = n as usize;
                if ua + un > data.len() || ub + un > data.len() {
                    return 0;
                }
                match data[ua..ua + un].cmp(&data[ub..ub + un]) {
                    std::cmp::Ordering::Less => -1,
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Greater => 1,
                }
            },
        )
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
                storage: HashMap::new(),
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
