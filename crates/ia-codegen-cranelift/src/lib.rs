//! Native machine-code backend (x86_64 / ARM64) powered by Cranelift in pure Rust.
//!
//! Supports two execution modes from the exact same `TypedIR`:
//! - **JIT execution** (`run_jit`): compiles directly to native machine code in memory
//!   with captured stdout, thread-local arena allocation (zero leaks), and UB-free trap propagation.
//! - **AOT object compilation** (`compile_object`): emits a real ELF/Mach-O `.o` object file
//!   that can be linked into a standalone native executable.

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::types;
use cranelift_codegen::ir::{AbiParam, InstBuilder, MemFlagsData, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use ia_ir::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Result of running a function via native Cranelift JIT.
#[derive(Debug, Clone)]
pub struct NativeRunResult {
    pub stdout: String,
    pub trap: Option<String>,
}

// Thread-local execution context for safe, leak-free JIT execution.
struct JitCtx {
    stdout: String,
    trap: Option<String>,
    allocations: HashMap<i64, Box<[u8]>>,
    storage: HashMap<String, String>,
    live_allocs: i64,
    live_bytes: i64,
}

impl JitCtx {
    fn new() -> Self {
        Self {
            stdout: String::new(),
            trap: None,
            allocations: HashMap::new(),
            storage: HashMap::new(),
            live_allocs: 0,
            live_bytes: 0,
        }
    }
}

thread_local! {
    static JIT_CTX: RefCell<JitCtx> = RefCell::new(JitCtx::new());
}

unsafe fn read_ia_str(ptr: i64) -> String {
    if ptr == 0 {
        return String::new();
    }
    let raw = ptr as *const u8;
    let len = unsafe { *(raw as *const i64) } as usize;
    let slice = unsafe { std::slice::from_raw_parts(raw.add(8), len) };
    String::from_utf8_lossy(slice).into_owned()
}

extern "C" fn rt_print_i64(v: i64) {
    JIT_CTX.with(|c| c.borrow_mut().stdout.push_str(&v.to_string()));
}

extern "C" fn rt_print_u64(v: i64) {
    JIT_CTX.with(|c| c.borrow_mut().stdout.push_str(&(v as u64).to_string()));
}

extern "C" fn rt_print_f64(v: f64) {
    JIT_CTX.with(|c| c.borrow_mut().stdout.push_str(&format_f64_canonical(v)));
}

extern "C" fn rt_print_bool(v: i64) {
    JIT_CTX.with(|c| {
        c.borrow_mut()
            .stdout
            .push_str(if v != 0 { "true" } else { "false" })
    });
}

extern "C" fn rt_print_str(ptr: i64) {
    let s = unsafe { read_ia_str(ptr) };
    JIT_CTX.with(|c| c.borrow_mut().stdout.push_str(&s));
}

extern "C" fn rt_print_newline() {
    JIT_CTX.with(|c| c.borrow_mut().stdout.push('\n'));
}

extern "C" fn rt_alloc(size: i64) -> i64 {
    let bytes = ((size.max(8) as usize) + 7) & !7;
    let mut buf = vec![0u8; bytes].into_boxed_slice();
    let ptr = buf.as_mut_ptr() as i64;
    JIT_CTX.with(|c| {
        let mut ctx = c.borrow_mut();
        ctx.live_allocs += 1;
        ctx.live_bytes += bytes as i64;
        ctx.allocations.insert(ptr, buf);
    });
    ptr
}

extern "C" fn rt_free(ptr: i64) {
    if ptr == 0 {
        return;
    }
    JIT_CTX.with(|c| {
        let mut ctx = c.borrow_mut();
        if let Some(buf) = ctx.allocations.remove(&ptr) {
            ctx.live_allocs -= 1;
            ctx.live_bytes -= buf.len() as i64;
        }
    });
}

extern "C" fn rt_is_live(ptr: i64) -> i64 {
    if ptr == 0 {
        return 0;
    }
    JIT_CTX.with(|c| i64::from(c.borrow().allocations.contains_key(&ptr)))
}

extern "C" fn rt_live_allocs() -> i64 {
    JIT_CTX.with(|c| c.borrow().live_allocs)
}

extern "C" fn rt_live_bytes() -> i64 {
    JIT_CTX.with(|c| c.borrow().live_bytes)
}

fn alloc_ia_str(s: &str) -> i64 {
    let b = s.as_bytes();
    let ptr = rt_alloc((8 + b.len()) as i64);
    unsafe {
        let raw = ptr as *mut u8;
        std::ptr::copy_nonoverlapping(&(b.len() as i64).to_le_bytes()[0], raw, 8);
        if !b.is_empty() {
            std::ptr::copy_nonoverlapping(b.as_ptr(), raw.add(8), b.len());
        }
    }
    ptr
}

fn alloc_ia_tagged_1(tag: i64, val: i64) -> i64 {
    let ptr = rt_alloc(16);
    unsafe {
        let raw = ptr as *mut u8;
        std::ptr::copy_nonoverlapping(&tag.to_le_bytes()[0], raw, 8);
        std::ptr::copy_nonoverlapping(&val.to_le_bytes()[0], raw.add(8), 8);
    }
    ptr
}

fn alloc_ia_none() -> i64 {
    let ptr = rt_alloc(8);
    unsafe {
        std::ptr::copy_nonoverlapping(&1i64.to_le_bytes()[0], ptr as *mut u8, 8);
    }
    ptr
}

fn alloc_ia_str_list(items: &[String]) -> i64 {
    let cap = items.len().max(4);
    let hdr = rt_alloc(24);
    let data = rt_alloc((cap * 8) as i64);
    unsafe {
        let h = hdr as *mut u8;
        std::ptr::copy_nonoverlapping(&(items.len() as i64).to_le_bytes()[0], h, 8);
        std::ptr::copy_nonoverlapping(&(cap as i64).to_le_bytes()[0], h.add(8), 8);
        std::ptr::copy_nonoverlapping(&data.to_le_bytes()[0], h.add(16), 8);
        let d = data as *mut u8;
        for (i, s) in items.iter().enumerate() {
            let sp = alloc_ia_str(s);
            std::ptr::copy_nonoverlapping(&sp.to_le_bytes()[0], d.add(i * 8), 8);
        }
    }
    hdr
}

/// Minimal dependency-free HTTP/1.1 client shared by Cranelift JIT and Wasmtime runtime.
pub fn http_request_simple(
    method: &str,
    url: &str,
    body: Option<&str>,
    content_type: Option<&str>,
) -> Result<String, String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "net_http supports `http://` URLs only".to_string())?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let connect_target = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:80")
    };
    let timeout = Duration::from_secs(5);
    let addr = connect_target
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed: {e}"))?
        .next()
        .ok_or_else(|| "no socket address found".to_string())?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("HTTP connect failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n");
    if let Some(b) = body {
        let ct = content_type.unwrap_or("text/plain");
        req.push_str(&format!("Content-Type: {ct}\r\nContent-Length: {}\r\n\r\n{b}", b.len()));
    } else {
        req.push_str("\r\n");
    }
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("HTTP write failed: {e}"))?;
    let mut buf = Vec::new();
    stream
        .read_to_end(&mut buf)
        .map_err(|e| format!("HTTP read failed: {e}"))?;
    let raw = String::from_utf8_lossy(&buf);
    if let Some(pos) = raw.find("\r\n\r\n") {
        Ok(raw[pos + 4..].to_string())
    } else if let Some(pos) = raw.find("\n\n") {
        Ok(raw[pos + 2..].to_string())
    } else {
        Ok(raw.into_owned())
    }
}

pub fn http_get_simple(url: &str) -> Result<String, String> {
    http_request_simple("GET", url, None, None)
}

pub fn fs_list_dir_sorted(path: &str) -> Result<Vec<String>, String> {
    let entries = std::fs::read_dir(path).map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

struct PendingHttpReq {
    stream: TcpStream,
    method: String,
    path: String,
    body: String,
}

struct HttpRegistry {
    listeners: HashMap<i64, TcpListener>,
    requests: HashMap<i64, PendingHttpReq>,
    next_id: i64,
}

static HTTP_REGISTRY: LazyLock<Mutex<HttpRegistry>> = LazyLock::new(|| {
    Mutex::new(HttpRegistry {
        listeners: HashMap::new(),
        requests: HashMap::new(),
        next_id: 1,
    })
});

pub fn http_listen_shared(addr: &str) -> Result<i64, String> {
    let listener = TcpListener::bind(addr).map_err(|e| format!("http_listen failed: {e}"))?;
    let mut reg = HTTP_REGISTRY.lock().unwrap();
    let id = reg.next_id;
    reg.next_id += 1;
    reg.listeners.insert(id, listener);
    Ok(id)
}

pub fn http_local_port_shared(srv: i64) -> i64 {
    let reg = HTTP_REGISTRY.lock().unwrap();
    reg.listeners
        .get(&srv)
        .and_then(|l| l.local_addr().ok())
        .map(|a| i64::from(a.port()))
        .unwrap_or(0)
}

pub fn http_accept_shared(srv: i64) -> Result<i64, String> {
    let listener = {
        let reg = HTTP_REGISTRY.lock().unwrap();
        let l = reg
            .listeners
            .get(&srv)
            .ok_or_else(|| "invalid http server handle".to_string())?;
        l.try_clone().map_err(|e| e.to_string())?
    };
    let (stream, _) = listener.accept().map_err(|e| format!("http_accept failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut req_line = String::new();
    let _ = reader.read_line(&mut req_line);
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/").to_string();

    let mut content_length: usize = 0;
    loop {
        let mut hline = String::new();
        match reader.read_line(&mut hline) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if hline == "\r\n" || hline == "\n" {
                    break;
                }
                if let Some((k, v)) = hline.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_length = v.trim().parse::<usize>().unwrap_or(0);
                }
            }
        }
    }
    let body = if content_length > 0 && content_length <= 8 * 1024 * 1024 {
        let mut buf = vec![0u8; content_length];
        let _ = reader.read_exact(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    } else {
        String::new()
    };

    let mut reg = HTTP_REGISTRY.lock().unwrap();
    let rid = reg.next_id;
    reg.next_id += 1;
    reg.requests.insert(
        rid,
        PendingHttpReq {
            stream,
            method,
            path,
            body,
        },
    );
    Ok(rid)
}

pub fn http_req_field_shared(req: i64, which: u8) -> String {
    let reg = HTTP_REGISTRY.lock().unwrap();
    match reg.requests.get(&req) {
        Some(r) => match which {
            0 => r.method.clone(),
            1 => r.path.clone(),
            _ => r.body.clone(),
        },
        None => String::new(),
    }
}

pub fn http_respond_shared(
    req: i64,
    status: i64,
    content_type: &str,
    body: &str,
) -> Result<(), String> {
    let mut pending = {
        let mut reg = HTTP_REGISTRY.lock().unwrap();
        reg.requests
            .remove(&req)
            .ok_or_else(|| "invalid http request handle".to_string())?
    };
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    pending
        .stream
        .write_all(head.as_bytes())
        .map_err(|e| e.to_string())?;
    pending
        .stream
        .write_all(body.as_bytes())
        .map_err(|e| e.to_string())?;
    pending.stream.flush().map_err(|e| e.to_string())
}

pub fn http_close_shared(srv: i64) {
    let mut reg = HTTP_REGISTRY.lock().unwrap();
    reg.listeners.remove(&srv);
}

extern "C" fn rt_f64_to_str(v: f64) -> i64 {
    alloc_ia_str(&format_f64_canonical(v))
}

extern "C" fn rt_fs_read(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match std::fs::read_to_string(&path) {
        Ok(s) => alloc_ia_tagged_1(0, alloc_ia_str(&s)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

extern "C" fn rt_fs_write(path_ptr: i64, content_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    let content = unsafe { read_ia_str(content_ptr) };
    match std::fs::write(&path, content.as_bytes()) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

extern "C" fn rt_fs_exists(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    i64::from(std::path::Path::new(&path).exists())
}

extern "C" fn rt_fs_remove(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match std::fs::remove_file(&path) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

extern "C" fn rt_fs_list_dir(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match fs_list_dir_sorted(&path) {
        Ok(names) => alloc_ia_tagged_1(0, alloc_ia_str_list(&names)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_net_http_get(url_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    match http_get_simple(&url) {
        Ok(body) => alloc_ia_tagged_1(0, alloc_ia_str(&body)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_net_http_post(url_ptr: i64, body_ptr: i64, ct_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    let ct = unsafe { read_ia_str(ct_ptr) };
    match http_request_simple("POST", &url, Some(&body), Some(&ct)) {
        Ok(resp) => alloc_ia_tagged_1(0, alloc_ia_str(&resp)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_http_listen(addr_ptr: i64) -> i64 {
    let addr = unsafe { read_ia_str(addr_ptr) };
    match http_listen_shared(&addr) {
        Ok(id) => alloc_ia_tagged_1(0, id),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_http_local_port(srv: i64) -> i64 {
    http_local_port_shared(srv)
}

extern "C" fn rt_http_accept(srv: i64) -> i64 {
    match http_accept_shared(srv) {
        Ok(rid) => alloc_ia_tagged_1(0, rid),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_http_req_method(req: i64) -> i64 {
    alloc_ia_str(&http_req_field_shared(req, 0))
}

extern "C" fn rt_http_req_path(req: i64) -> i64 {
    alloc_ia_str(&http_req_field_shared(req, 1))
}

extern "C" fn rt_http_req_body(req: i64) -> i64 {
    alloc_ia_str(&http_req_field_shared(req, 2))
}

extern "C" fn rt_http_respond(req: i64, status: i64, ct_ptr: i64, body_ptr: i64) -> i64 {
    let ct = unsafe { read_ia_str(ct_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    match http_respond_shared(req, status, &ct, &body) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_http_close(srv: i64) -> i64 {
    http_close_shared(srv);
    0
}

extern "C" fn rt_storage_set(k_ptr: i64, v_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(k_ptr) };
    let v = unsafe { read_ia_str(v_ptr) };
    JIT_CTX.with(|c| {
        c.borrow_mut().storage.insert(k, v);
    });
    0
}

extern "C" fn rt_storage_get(k_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(k_ptr) };
    let found = JIT_CTX.with(|c| c.borrow().storage.get(&k).cloned());
    match found {
        Some(v) => alloc_ia_tagged_1(0, alloc_ia_str(&v)),
        None => alloc_ia_none(),
    }
}

extern "C" fn rt_storage_remove(k_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(k_ptr) };
    JIT_CTX.with(|c| {
        c.borrow_mut().storage.remove(&k);
    });
    0
}

extern "C" fn rt_env_get(name_ptr: i64) -> i64 {
    let name = unsafe { read_ia_str(name_ptr) };
    match std::env::var(&name) {
        Ok(val) => alloc_ia_tagged_1(0, alloc_ia_str(&val)),
        Err(_) => alloc_ia_none(),
    }
}

extern "C" fn rt_args_len() -> i64 {
    std::env::args().count() as i64
}

extern "C" fn rt_args_get(idx: i64) -> i64 {
    if idx < 0 {
        return alloc_ia_none();
    }
    match std::env::args().nth(idx as usize) {
        Some(a) => alloc_ia_tagged_1(0, alloc_ia_str(&a)),
        None => alloc_ia_none(),
    }
}

extern "C" fn rt_clock_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

extern "C" fn rt_c_sqrt(v: f64) -> f64 {
    v.sqrt()
}
extern "C" fn rt_c_sin(v: f64) -> f64 {
    v.sin()
}
extern "C" fn rt_c_cos(v: f64) -> f64 {
    v.cos()
}
extern "C" fn rt_c_floor(v: f64) -> f64 {
    v.floor()
}
extern "C" fn rt_c_ceil(v: f64) -> f64 {
    v.ceil()
}
extern "C" fn rt_c_fabs(v: f64) -> f64 {
    v.abs()
}
extern "C" fn rt_c_pow(a: f64, b: f64) -> f64 {
    a.powf(b)
}
extern "C" fn rt_c_labs(v: i64) -> i64 {
    v.wrapping_abs()
}
extern "C" fn rt_c_strlen(p: i64) -> i64 {
    if p == 0 {
        return 0;
    }
    let mut len = 0usize;
    let raw = p as *const u8;
    while unsafe { *raw.add(len) } != 0 {
        len += 1;
    }
    len as i64
}
extern "C" fn rt_c_memcmp(a: i64, b: i64, n: i64) -> i64 {
    if n <= 0 || a == b || a == 0 || b == 0 {
        return 0;
    }
    let sa = unsafe { std::slice::from_raw_parts(a as *const u8, n as usize) };
    let sb = unsafe { std::slice::from_raw_parts(b as *const u8, n as usize) };
    match sa.cmp(sb) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

fn register_jit_symbols(jit_builder: &mut JITBuilder) {
    jit_builder.symbol("ia_rt_print_i64", rt_print_i64 as *const u8);
    jit_builder.symbol("ia_rt_print_u64", rt_print_u64 as *const u8);
    jit_builder.symbol("ia_rt_print_f64", rt_print_f64 as *const u8);
    jit_builder.symbol("ia_rt_print_bool", rt_print_bool as *const u8);
    jit_builder.symbol("ia_rt_print_str", rt_print_str as *const u8);
    jit_builder.symbol("ia_rt_print_newline", rt_print_newline as *const u8);
    jit_builder.symbol("ia_rt_alloc", rt_alloc as *const u8);
    jit_builder.symbol("ia_rt_free", rt_free as *const u8);
    jit_builder.symbol("ia_rt_is_live", rt_is_live as *const u8);
    jit_builder.symbol("ia_rt_live_allocs", rt_live_allocs as *const u8);
    jit_builder.symbol("ia_rt_live_bytes", rt_live_bytes as *const u8);
    jit_builder.symbol("ia_rt_str_eq", rt_str_eq as *const u8);
    jit_builder.symbol("ia_rt_trap", rt_trap as *const u8);
    jit_builder.symbol("ia_rt_is_trapped", rt_is_trapped as *const u8);
    jit_builder.symbol("ia_rt_memcpy", rt_memcpy as *const u8);
    jit_builder.symbol("ia_rt_f64_to_str", rt_f64_to_str as *const u8);
    jit_builder.symbol("ia_rt_fs_read", rt_fs_read as *const u8);
    jit_builder.symbol("ia_rt_fs_write", rt_fs_write as *const u8);
    jit_builder.symbol("ia_rt_fs_exists", rt_fs_exists as *const u8);
    jit_builder.symbol("ia_rt_fs_remove", rt_fs_remove as *const u8);
    jit_builder.symbol("ia_rt_fs_list_dir", rt_fs_list_dir as *const u8);
    jit_builder.symbol("ia_rt_net_http_get", rt_net_http_get as *const u8);
    jit_builder.symbol("ia_rt_net_http_post", rt_net_http_post as *const u8);
    jit_builder.symbol("ia_rt_http_listen", rt_http_listen as *const u8);
    jit_builder.symbol("ia_rt_http_local_port", rt_http_local_port as *const u8);
    jit_builder.symbol("ia_rt_http_accept", rt_http_accept as *const u8);
    jit_builder.symbol("ia_rt_http_req_method", rt_http_req_method as *const u8);
    jit_builder.symbol("ia_rt_http_req_path", rt_http_req_path as *const u8);
    jit_builder.symbol("ia_rt_http_req_body", rt_http_req_body as *const u8);
    jit_builder.symbol("ia_rt_http_respond", rt_http_respond as *const u8);
    jit_builder.symbol("ia_rt_http_close", rt_http_close as *const u8);
    jit_builder.symbol("ia_rt_storage_set", rt_storage_set as *const u8);
    jit_builder.symbol("ia_rt_storage_get", rt_storage_get as *const u8);
    jit_builder.symbol("ia_rt_storage_remove", rt_storage_remove as *const u8);
    jit_builder.symbol("ia_rt_env_get", rt_env_get as *const u8);
    jit_builder.symbol("ia_rt_args_len", rt_args_len as *const u8);
    jit_builder.symbol("ia_rt_args_get", rt_args_get as *const u8);
    jit_builder.symbol("ia_rt_clock_ms", rt_clock_ms as *const u8);
    jit_builder.symbol("sqrt", rt_c_sqrt as *const u8);
    jit_builder.symbol("sin", rt_c_sin as *const u8);
    jit_builder.symbol("cos", rt_c_cos as *const u8);
    jit_builder.symbol("floor", rt_c_floor as *const u8);
    jit_builder.symbol("ceil", rt_c_ceil as *const u8);
    jit_builder.symbol("fabs", rt_c_fabs as *const u8);
    jit_builder.symbol("pow", rt_c_pow as *const u8);
    jit_builder.symbol("labs", rt_c_labs as *const u8);
    jit_builder.symbol("strlen", rt_c_strlen as *const u8);
    jit_builder.symbol("memcmp", rt_c_memcmp as *const u8);
}

extern "C" fn rt_str_eq(a: i64, b: i64) -> i64 {
    if a == b {
        return 1;
    }
    if a == 0 || b == 0 {
        return 0;
    }
    unsafe {
        let pa = a as *const u8;
        let pb = b as *const u8;
        let la = *(pa as *const i64) as usize;
        let lb = *(pb as *const i64) as usize;
        if la != lb {
            return 0;
        }
        let sa = std::slice::from_raw_parts(pa.add(8), la);
        let sb = std::slice::from_raw_parts(pb.add(8), lb);
        i64::from(sa == sb)
    }
}

extern "C" fn rt_trap(msg_ptr: i64) {
    let msg = unsafe { read_ia_str(msg_ptr) };
    JIT_CTX.with(|c| {
        let mut ctx = c.borrow_mut();
        if ctx.trap.is_none() {
            ctx.trap = Some(msg);
        }
    });
}

extern "C" fn rt_is_trapped() -> i64 {
    JIT_CTX.with(|c| i64::from(c.borrow().trap.is_some()))
}

extern "C" fn rt_memcpy(dst: i64, src: i64, len: i64) {
    if len <= 0 || dst == 0 || src == 0 {
        return;
    }
    unsafe {
        std::ptr::copy(src as *const u8, dst as *mut u8, len as usize);
    }
}

pub fn format_f64_canonical(v: f64) -> String {
    if v.fract() == 0.0 && v.is_finite() {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

fn create_jit_builder() -> Result<JITBuilder, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("use_colocated_libcalls", "false")
        .map_err(|e| e.to_string())?;
    let is_pic = if cfg!(target_arch = "x86_64") {
        "true"
    } else {
        "false"
    };
    flag_builder
        .set("is_pic", is_pic)
        .map_err(|e| e.to_string())?;
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| e.to_string())?;

    let isa_builder = cranelift_native::builder().map_err(|e| e.to_string())?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| e.to_string())?;

    let mut jit_builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    register_jit_symbols(&mut jit_builder);
    Ok(jit_builder)
}

/// Compile `ir_module` to native machine code in memory via Cranelift JIT
/// and execute the exported zero-argument function `entry_name`.
pub fn run_jit(ir_module: &IrModule, entry_name: &str) -> Result<NativeRunResult, String> {
    let jit_builder = create_jit_builder()?;

    let mut module = JITModule::new(jit_builder);
    let fn_ids = compile_into_module(&mut module, ir_module, true)?;
    module.finalize_definitions().map_err(|e| e.to_string())?;

    let target_ir = ir_module
        .functions
        .iter()
        .find(|f| f.name == entry_name)
        .ok_or_else(|| format!("entry function `{entry_name}` not found"))?;
    let func_id = fn_ids[target_ir.id.0 as usize];
    let code_ptr = module.get_finalized_function(func_id);

    // Reset thread-local runtime context
    JIT_CTX.with(|c| *c.borrow_mut() = JitCtx::new());

    match target_ir.ret_ty {
        IrType::Void => {
            let f: extern "C" fn() = unsafe { std::mem::transmute(code_ptr) };
            f();
        }
        IrType::I64 => {
            let f: extern "C" fn() -> i64 = unsafe { std::mem::transmute(code_ptr) };
            let _ = f();
        }
        IrType::F64 => {
            let f: extern "C" fn() -> f64 = unsafe { std::mem::transmute(code_ptr) };
            let _ = f();
        }
    }

    let result = JIT_CTX.with(|c| {
        let mut ctx = c.borrow_mut();
        let res = NativeRunResult {
            stdout: std::mem::take(&mut ctx.stdout),
            trap: ctx.trap.take(),
        };
        ctx.allocations.clear();
        ctx.live_allocs = 0;
        ctx.live_bytes = 0;
        res
    });

    Ok(result)
}

/// Compile `ir_module` ONCE via Cranelift JIT and execute each zero-argument entry function in `entries`.
pub fn run_jit_batch(
    ir_module: &IrModule,
    entries: &[String],
) -> Result<Vec<NativeRunResult>, String> {
    let jit_builder = create_jit_builder()?;

    let mut module = JITModule::new(jit_builder);
    let fn_ids = compile_into_module(&mut module, ir_module, true)?;
    module.finalize_definitions().map_err(|e| e.to_string())?;

    let mut results = Vec::with_capacity(entries.len());
    for entry_name in entries {
        let target_ir = ir_module
            .functions
            .iter()
            .find(|f| f.name == *entry_name)
            .ok_or_else(|| format!("entry function `{entry_name}` not found"))?;
        let func_id = fn_ids[target_ir.id.0 as usize];
        let code_ptr = module.get_finalized_function(func_id);

        JIT_CTX.with(|c| *c.borrow_mut() = JitCtx::new());
        match target_ir.ret_ty {
            IrType::Void => {
                let f: extern "C" fn() = unsafe { std::mem::transmute(code_ptr) };
                f();
            }
            IrType::I64 => {
                let f: extern "C" fn() -> i64 = unsafe { std::mem::transmute(code_ptr) };
                let _ = f();
            }
            IrType::F64 => {
                let f: extern "C" fn() -> f64 = unsafe { std::mem::transmute(code_ptr) };
                let _ = f();
            }
        }
        let res = JIT_CTX.with(|c| {
            let mut ctx = c.borrow_mut();
            let out = NativeRunResult {
                stdout: std::mem::take(&mut ctx.stdout),
                trap: ctx.trap.take(),
            };
            ctx.allocations.clear();
            ctx.live_allocs = 0;
            ctx.live_bytes = 0;
            out
        });
        results.push(res);
    }

    Ok(results)
}

/// Compile `ir_module` into a standalone native object file (`.o` ELF/Mach-O).
pub fn compile_object(ir_module: &IrModule) -> Result<Vec<u8>, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("is_pic", "true")
        .map_err(|e| e.to_string())?;
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| e.to_string())?;

    let isa_builder = cranelift_native::builder().map_err(|e| e.to_string())?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| e.to_string())?;

    let obj_builder = ObjectBuilder::new(
        isa,
        "ia_module",
        cranelift_module::default_libcall_names(),
    )
    .map_err(|e| e.to_string())?;

    let mut module = ObjectModule::new(obj_builder);
    compile_into_module(&mut module, ir_module, false)?;
    let product = module.finish();
    product.emit().map_err(|e| e.to_string())
}

/// Minimal C runtime shim source linked with Cranelift `.o` files to produce
/// a standalone native executable (`ia build --target native`).
pub const NATIVE_RUNTIME_SHIM_C: &str = r#"
#define _CRT_SECURE_NO_WARNINGS
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <fcntl.h>
#include <io.h>
#pragma comment(lib, "ws2_32.lib")
#else
#include <sys/time.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <netdb.h>
#include <dirent.h>
#include <unistd.h>
#endif
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

typedef struct {
    void* ptr;
    int64_t size;
    uint8_t state; /* 0 = empty, 1 = used, 2 = tombstone */
} IaAllocSlot;

static IaAllocSlot* g_alloc_tbl = NULL;
static size_t g_alloc_cap = 0;
static size_t g_alloc_used = 0;
static int64_t g_live_allocs = 0;
static int64_t g_live_bytes = 0;
static int g_argc = 0;
static char** g_argv = NULL;

static size_t ia_hash_ptr(void* p) {
    uintptr_t x = (uintptr_t)p;
    x = (x ^ (x >> 30)) * (uintptr_t)0xbf58476d1ce4e5b9ULL;
    x = (x ^ (x >> 27)) * (uintptr_t)0x94d049bb133111ebULL;
    return (size_t)(x ^ (x >> 31));
}

static void ia_alloc_rehash(size_t new_cap) {
    IaAllocSlot* old = g_alloc_tbl;
    size_t old_cap = g_alloc_cap;
    g_alloc_tbl = (IaAllocSlot*)calloc(new_cap, sizeof(IaAllocSlot));
    if (!g_alloc_tbl) { fprintf(stderr, "ia: out of memory\n"); exit(1); }
    g_alloc_cap = new_cap;
    g_alloc_used = 0;
    for (size_t i = 0; i < old_cap; i++) {
        if (old[i].state == 1) {
            size_t idx = ia_hash_ptr(old[i].ptr) & (new_cap - 1);
            while (g_alloc_tbl[idx].state == 1) idx = (idx + 1) & (new_cap - 1);
            g_alloc_tbl[idx] = old[i];
            g_alloc_used++;
        }
    }
    free(old);
}

void ia_rt_print_i64(int64_t v) { printf("%lld", (long long)v); }
void ia_rt_print_u64(int64_t v) { printf("%llu", (unsigned long long)(uint64_t)v); }
void ia_rt_print_f64(double v) {
    if (isfinite(v) && floor(v) == v) { printf("%.1f", v); }
    else { printf("%g", v); }
}
void ia_rt_print_bool(int64_t v) { fputs(v ? "true" : "false", stdout); }
void ia_rt_print_str(int64_t ptr) {
    if (!ptr) return;
    const uint8_t* raw = (const uint8_t*)(uintptr_t)ptr;
    int64_t len = *(const int64_t*)raw;
    fwrite(raw + 8, 1, (size_t)len, stdout);
}
void ia_rt_print_newline(void) { putchar('\n'); }

int64_t ia_rt_alloc(int64_t size) {
    size_t n = (size < 8) ? 8 : (size_t)((size + 7) & ~7);
    void* p = calloc(1, n);
    if (!p) { fprintf(stderr, "ia: out of memory\n"); exit(1); }
    if ((g_alloc_used + 1) * 2 >= g_alloc_cap) {
        ia_alloc_rehash(g_alloc_cap ? g_alloc_cap * 2 : 1024);
    }
    size_t idx = ia_hash_ptr(p) & (g_alloc_cap - 1);
    while (g_alloc_tbl[idx].state == 1) idx = (idx + 1) & (g_alloc_cap - 1);
    g_alloc_tbl[idx].ptr = p;
    g_alloc_tbl[idx].size = (int64_t)n;
    g_alloc_tbl[idx].state = 1;
    g_alloc_used++;
    g_live_allocs++;
    g_live_bytes += (int64_t)n;
    return (int64_t)(uintptr_t)p;
}

void ia_rt_free(int64_t ptr) {
    if (!ptr || !g_alloc_tbl || !g_alloc_cap) return;
    void* p = (void*)(uintptr_t)ptr;
    size_t idx = ia_hash_ptr(p) & (g_alloc_cap - 1);
    for (size_t probe = 0; probe < g_alloc_cap; probe++) {
        uint8_t st = g_alloc_tbl[idx].state;
        if (st == 0) return;
        if (st == 1 && g_alloc_tbl[idx].ptr == p) {
            g_live_allocs--;
            g_live_bytes -= g_alloc_tbl[idx].size;
            g_alloc_tbl[idx].state = 2;
            g_alloc_tbl[idx].ptr = NULL;
            free(p);
            return;
        }
        idx = (idx + 1) & (g_alloc_cap - 1);
    }
}

int64_t ia_rt_is_live(int64_t ptr) {
    if (!ptr || !g_alloc_tbl || !g_alloc_cap) return 0;
    void* p = (void*)(uintptr_t)ptr;
    size_t idx = ia_hash_ptr(p) & (g_alloc_cap - 1);
    for (size_t probe = 0; probe < g_alloc_cap; probe++) {
        uint8_t st = g_alloc_tbl[idx].state;
        if (st == 0) return 0;
        if (st == 1 && g_alloc_tbl[idx].ptr == p) return 1;
        idx = (idx + 1) & (g_alloc_cap - 1);
    }
    return 0;
}

int64_t ia_rt_live_allocs(void) { return g_live_allocs; }
int64_t ia_rt_live_bytes(void) { return g_live_bytes; }

static int64_t ia_alloc_str_bytes(const char* s, size_t len) {
    int64_t ptr = ia_rt_alloc((int64_t)(8 + len));
    uint8_t* raw = (uint8_t*)(uintptr_t)ptr;
    int64_t ilen = (int64_t)len;
    memcpy(raw, &ilen, 8);
    if (len > 0) memcpy(raw + 8, s, len);
    return ptr;
}
static int64_t ia_alloc_cstr(const char* s) { return ia_alloc_str_bytes(s, strlen(s)); }
static int64_t ia_alloc_tagged_1(int64_t tag, int64_t val) {
    int64_t ptr = ia_rt_alloc(16);
    int64_t* p = (int64_t*)(uintptr_t)ptr;
    p[0] = tag; p[1] = val;
    return ptr;
}
static int64_t ia_alloc_none(void) {
    int64_t ptr = ia_rt_alloc(8);
    *(int64_t*)(uintptr_t)ptr = 1;
    return ptr;
}
static char* ia_str_to_cstr(int64_t ptr) {
    if (!ptr) { char* z = (char*)calloc(1, 1); return z; }
    const uint8_t* raw = (const uint8_t*)(uintptr_t)ptr;
    int64_t len = *(const int64_t*)raw;
    char* s = (char*)malloc((size_t)len + 1);
    if (len > 0) memcpy(s, raw + 8, (size_t)len);
    s[len] = '\0';
    return s;
}

int64_t ia_rt_f64_to_str(double v) {
    char buf[64];
    if (isfinite(v) && floor(v) == v) snprintf(buf, sizeof(buf), "%.1f", v);
    else snprintf(buf, sizeof(buf), "%g", v);
    return ia_alloc_cstr(buf);
}

int64_t ia_rt_fs_read(int64_t path_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    FILE* f = fopen(path, "rb");
    free(path);
    if (!f) return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to open file"));
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    size_t len = sz > 0 ? (size_t)sz : 0;
    int64_t sp = ia_rt_alloc((int64_t)(8 + len));
    uint8_t* raw = (uint8_t*)(uintptr_t)sp;
    int64_t ilen = (int64_t)len;
    memcpy(raw, &ilen, 8);
    if (len > 0) { size_t n = fread(raw + 8, 1, len, f); (void)n; }
    fclose(f);
    return ia_alloc_tagged_1(0, sp);
}

int64_t ia_rt_fs_write(int64_t path_ptr, int64_t content_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    FILE* f = fopen(path, "wb");
    free(path);
    if (!f) return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to write file"));
    if (content_ptr) {
        const uint8_t* raw = (const uint8_t*)(uintptr_t)content_ptr;
        int64_t len = *(const int64_t*)raw;
        if (len > 0) fwrite(raw + 8, 1, (size_t)len, f);
    }
    fclose(f);
    return ia_alloc_tagged_1(0, 0);
}

int64_t ia_rt_fs_exists(int64_t path_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    FILE* f = fopen(path, "rb");
    free(path);
    if (f) { fclose(f); return 1; }
    return 0;
}

int64_t ia_rt_fs_remove(int64_t path_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    int rc = remove(path);
    free(path);
    if (rc == 0) return ia_alloc_tagged_1(0, 0);
    return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to remove file"));
}

static int ia_cmp_cstr(const void* a, const void* b) {
    return strcmp(*(const char* const*)a, *(const char* const*)b);
}

int64_t ia_rt_fs_list_dir(int64_t path_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    size_t cap = 16, len = 0;
    char** names = (char**)malloc(cap * sizeof(char*));
#ifdef _WIN32
    size_t plen = strlen(path);
    char* pattern = (char*)malloc(plen + 4);
    snprintf(pattern, plen + 4, "%s/*", path);
    WIN32_FIND_DATAA fd;
    HANDLE h = FindFirstFileA(pattern, &fd);
    free(pattern);
    if (h == INVALID_HANDLE_VALUE) {
        free(names); free(path);
        return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to list directory"));
    }
    do {
        if (strcmp(fd.cFileName, ".") == 0 || strcmp(fd.cFileName, "..") == 0) continue;
        if (len == cap) { cap *= 2; names = (char**)realloc(names, cap * sizeof(char*)); }
        names[len++] = _strdup(fd.cFileName);
    } while (FindNextFileA(h, &fd));
    FindClose(h);
#else
    DIR* d = opendir(path);
    if (!d) {
        free(names); free(path);
        return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to list directory"));
    }
    struct dirent* ent;
    while ((ent = readdir(d)) != NULL) {
        if (strcmp(ent->d_name, ".") == 0 || strcmp(ent->d_name, "..") == 0) continue;
        if (len == cap) { cap *= 2; names = (char**)realloc(names, cap * sizeof(char*)); }
        names[len++] = strdup(ent->d_name);
    }
    closedir(d);
#endif
    free(path);
    if (len > 1) qsort(names, len, sizeof(char*), ia_cmp_cstr);
    size_t lcap = len < 4 ? 4 : len;
    int64_t hdr = ia_rt_alloc(24);
    int64_t data = ia_rt_alloc((int64_t)(lcap * 8));
    int64_t* hp = (int64_t*)(uintptr_t)hdr;
    int64_t* dp = (int64_t*)(uintptr_t)data;
    hp[0] = (int64_t)len; hp[1] = (int64_t)lcap; hp[2] = data;
    for (size_t i = 0; i < len; i++) {
        dp[i] = ia_alloc_cstr(names[i]);
        free(names[i]);
    }
    free(names);
    return ia_alloc_tagged_1(0, hdr);
}

static int64_t ia_http_request_impl(const char* method, int64_t url_ptr, const char* body, size_t body_len, const char* ct) {
    char* url = ia_str_to_cstr(url_ptr);
    if (strncmp(url, "http://", 7) != 0) {
        free(url);
        return ia_alloc_tagged_1(1, ia_alloc_cstr("only http:// supported"));
    }
    char* rest = url + 7;
    char* slash = strchr(rest, '/');
    const char* path = slash ? slash : "/";
    size_t hp_len = slash ? (size_t)(slash - rest) : strlen(rest);
    char host[256]; char port[32];
    const char* colon = (const char*)memchr(rest, ':', hp_len);
    if (colon) {
        size_t hl = (size_t)(colon - rest);
        size_t pl = hp_len - hl - 1;
        if (hl >= sizeof(host) || pl >= sizeof(port)) { free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("host too long")); }
        memcpy(host, rest, hl); host[hl] = '\0';
        memcpy(port, colon + 1, pl); port[pl] = '\0';
    } else {
        if (hp_len >= sizeof(host)) { free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("host too long")); }
        memcpy(host, rest, hp_len); host[hp_len] = '\0';
        strcpy(port, "80");
    }
#ifdef _WIN32
    WSADATA wsa; WSAStartup(MAKEWORD(2, 2), &wsa);
#endif
    struct addrinfo hints; struct addrinfo* res = NULL;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    if (getaddrinfo(host, port, &hints, &res) != 0 || !res) {
        free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("DNS resolution failed"));
    }
#ifdef _WIN32
    SOCKET sock = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (sock == INVALID_SOCKET || connect(sock, res->ai_addr, (int)res->ai_addrlen) != 0) {
        if (sock != INVALID_SOCKET) closesocket(sock);
        freeaddrinfo(res); free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("HTTP connect failed"));
    }
#else
    int sock = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (sock < 0 || connect(sock, res->ai_addr, res->ai_addrlen) != 0) {
        if (sock >= 0) close(sock);
        freeaddrinfo(res); free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("HTTP connect failed"));
    }
#endif
    freeaddrinfo(res);
    char hdr[1536];
    int hdr_len = body
        ? snprintf(hdr, sizeof(hdr), "%s %s HTTP/1.1\r\nHost: %.*s\r\nContent-Type: %s\r\nContent-Length: %zu\r\nConnection: close\r\n\r\n", method, path, (int)hp_len, rest, ct ? ct : "text/plain", body_len)
        : snprintf(hdr, sizeof(hdr), "%s %s HTTP/1.1\r\nHost: %.*s\r\nConnection: close\r\n\r\n", method, path, (int)hp_len, rest);
    free(url);
    send(sock, hdr, hdr_len, 0);
    if (body && body_len > 0) send(sock, body, (int)body_len, 0);
    size_t cap = 4096, len = 0;
    char* buf = (char*)malloc(cap);
    for (;;) {
        if (len + 2048 > cap) { cap *= 2; buf = (char*)realloc(buf, cap); }
        int n = (int)recv(sock, buf + len, 2048, 0);
        if (n <= 0) break;
        len += (size_t)n;
    }
#ifdef _WIN32
    closesocket(sock);
#else
    close(sock);
#endif
    buf[len] = '\0';
    const char* sep = strstr(buf, "\r\n\r\n");
    const char* resp_body = sep ? sep + 4 : ((sep = strstr(buf, "\n\n")) ? sep + 2 : buf);
    int64_t out = ia_alloc_str_bytes(resp_body, len - (size_t)(resp_body - buf));
    free(buf);
    return ia_alloc_tagged_1(0, out);
}

int64_t ia_rt_net_http_get(int64_t url_ptr) {
    return ia_http_request_impl("GET", url_ptr, NULL, 0, NULL);
}

int64_t ia_rt_net_http_post(int64_t url_ptr, int64_t body_ptr, int64_t ct_ptr) {
    char* body = ia_str_to_cstr(body_ptr);
    char* ct = ia_str_to_cstr(ct_ptr);
    int64_t res = ia_http_request_impl("POST", url_ptr, body, strlen(body), ct);
    free(body); free(ct);
    return res;
}

typedef struct { int active; int64_t sock; uint16_t port; } IaHttpSrv;
typedef struct { int active; int64_t sock; char* method; char* path; char* body; } IaHttpReq;
static IaHttpSrv g_http_srvs[32];
static IaHttpReq g_http_reqs[64];

int64_t ia_rt_http_listen(int64_t addr_ptr) {
    char* addr_s = ia_str_to_cstr(addr_ptr);
    const char* colon = strrchr(addr_s, ':');
    int port = colon ? atoi(colon + 1) : 8080;
    free(addr_s);
#ifdef _WIN32
    WSADATA wsa; WSAStartup(MAKEWORD(2, 2), &wsa);
    SOCKET s = socket(AF_INET, SOCK_STREAM, 0);
    if (s == INVALID_SOCKET) return ia_alloc_tagged_1(1, ia_alloc_cstr("socket failed"));
#else
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (s < 0) return ia_alloc_tagged_1(1, ia_alloc_cstr("socket failed"));
#endif
    int yes = 1;
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, (const char*)&yes, sizeof(yes));
    struct sockaddr_in sa;
    memset(&sa, 0, sizeof(sa));
    sa.sin_family = AF_INET;
    sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    sa.sin_port = htons((uint16_t)port);
    if (bind(s, (struct sockaddr*)&sa, sizeof(sa)) != 0 || listen(s, 16) != 0) {
#ifdef _WIN32
        closesocket(s);
#else
        close(s);
#endif
        return ia_alloc_tagged_1(1, ia_alloc_cstr("bind/listen failed"));
    }
    struct sockaddr_in bound;
#ifdef _WIN32
    int blen = sizeof(bound);
#else
    socklen_t blen = sizeof(bound);
#endif
    uint16_t bport = (uint16_t)port;
    if (getsockname(s, (struct sockaddr*)&bound, &blen) == 0) bport = ntohs(bound.sin_port);
    for (int i = 0; i < 32; i++) {
        if (!g_http_srvs[i].active) {
            g_http_srvs[i].active = 1;
            g_http_srvs[i].sock = (int64_t)s;
            g_http_srvs[i].port = bport;
            return ia_alloc_tagged_1(0, (int64_t)(i + 1));
        }
    }
    return ia_alloc_tagged_1(1, ia_alloc_cstr("too many http servers"));
}

int64_t ia_rt_http_local_port(int64_t srv) {
    if (srv < 1 || srv > 32 || !g_http_srvs[srv - 1].active) return 0;
    return (int64_t)g_http_srvs[srv - 1].port;
}

int64_t ia_rt_http_accept(int64_t srv) {
    if (srv < 1 || srv > 32 || !g_http_srvs[srv - 1].active) return ia_alloc_tagged_1(1, ia_alloc_cstr("invalid server"));
#ifdef _WIN32
    SOCKET cs = accept((SOCKET)g_http_srvs[srv - 1].sock, NULL, NULL);
    if (cs == INVALID_SOCKET) return ia_alloc_tagged_1(1, ia_alloc_cstr("accept failed"));
#else
    int cs = accept((int)g_http_srvs[srv - 1].sock, NULL, NULL);
    if (cs < 0) return ia_alloc_tagged_1(1, ia_alloc_cstr("accept failed"));
#endif
    char buf[8192];
    int n = (int)recv(cs, buf, sizeof(buf) - 1, 0);
    if (n < 0) n = 0;
    buf[n] = '\0';
    char method[32] = "GET";
    char path[1024] = "/";
    sscanf(buf, "%31s %1023s", method, path);
    char* qm = strchr(path, '?');
    if (qm) *qm = '\0';
    const char* sep = strstr(buf, "\r\n\r\n");
    const char* bstart = sep ? sep + 4 : "";
    for (int i = 0; i < 64; i++) {
        if (!g_http_reqs[i].active) {
            g_http_reqs[i].active = 1;
            g_http_reqs[i].sock = (int64_t)cs;
#ifdef _WIN32
            g_http_reqs[i].method = _strdup(method);
            g_http_reqs[i].path = _strdup(path);
            g_http_reqs[i].body = _strdup(bstart);
#else
            g_http_reqs[i].method = strdup(method);
            g_http_reqs[i].path = strdup(path);
            g_http_reqs[i].body = strdup(bstart);
#endif
            return ia_alloc_tagged_1(0, (int64_t)(i + 1));
        }
    }
    return ia_alloc_tagged_1(1, ia_alloc_cstr("too many active requests"));
}

int64_t ia_rt_http_req_method(int64_t req) {
    if (req < 1 || req > 64 || !g_http_reqs[req - 1].active) return ia_alloc_cstr("");
    return ia_alloc_cstr(g_http_reqs[req - 1].method);
}
int64_t ia_rt_http_req_path(int64_t req) {
    if (req < 1 || req > 64 || !g_http_reqs[req - 1].active) return ia_alloc_cstr("");
    return ia_alloc_cstr(g_http_reqs[req - 1].path);
}
int64_t ia_rt_http_req_body(int64_t req) {
    if (req < 1 || req > 64 || !g_http_reqs[req - 1].active) return ia_alloc_cstr("");
    return ia_alloc_cstr(g_http_reqs[req - 1].body);
}
int64_t ia_rt_http_respond(int64_t req, int64_t status, int64_t ct_ptr, int64_t body_ptr) {
    if (req < 1 || req > 64 || !g_http_reqs[req - 1].active) return ia_alloc_tagged_1(1, ia_alloc_cstr("invalid request"));
    char* ct = ia_str_to_cstr(ct_ptr);
    char* body = ia_str_to_cstr(body_ptr);
    size_t blen = strlen(body);
    char hdr[512];
    int hl = snprintf(hdr, sizeof(hdr), "HTTP/1.1 %lld OK\r\nContent-Type: %s\r\nContent-Length: %zu\r\nConnection: close\r\n\r\n", (long long)status, ct, blen);
#ifdef _WIN32
    SOCKET cs = (SOCKET)g_http_reqs[req - 1].sock;
    send(cs, hdr, hl, 0);
    if (blen > 0) send(cs, body, (int)blen, 0);
    closesocket(cs);
#else
    int cs = (int)g_http_reqs[req - 1].sock;
    send(cs, hdr, hl, 0);
    if (blen > 0) send(cs, body, blen, 0);
    close(cs);
#endif
    free(ct); free(body);
    free(g_http_reqs[req - 1].method);
    free(g_http_reqs[req - 1].path);
    free(g_http_reqs[req - 1].body);
    g_http_reqs[req - 1].active = 0;
    return ia_alloc_tagged_1(0, 0);
}
int64_t ia_rt_http_close(int64_t srv) {
    if (srv >= 1 && srv <= 32 && g_http_srvs[srv - 1].active) {
#ifdef _WIN32
        closesocket((SOCKET)g_http_srvs[srv - 1].sock);
#else
        close((int)g_http_srvs[srv - 1].sock);
#endif
        g_http_srvs[srv - 1].active = 0;
    }
    return 0;
}

typedef struct { int used; char* k; char* v; } IaKV;
static IaKV g_kv[256];

int64_t ia_rt_storage_set(int64_t k_ptr, int64_t v_ptr) {
    char* k = ia_str_to_cstr(k_ptr);
    char* v = ia_str_to_cstr(v_ptr);
    for (int i = 0; i < 256; i++) {
        if (g_kv[i].used && strcmp(g_kv[i].k, k) == 0) { free(g_kv[i].v); free(k); g_kv[i].v = v; return 0; }
    }
    for (int i = 0; i < 256; i++) {
        if (!g_kv[i].used) { g_kv[i].used = 1; g_kv[i].k = k; g_kv[i].v = v; return 0; }
    }
    free(k); free(v); return 0;
}
int64_t ia_rt_storage_get(int64_t k_ptr) {
    char* k = ia_str_to_cstr(k_ptr);
    for (int i = 0; i < 256; i++) {
        if (g_kv[i].used && strcmp(g_kv[i].k, k) == 0) { free(k); return ia_alloc_tagged_1(0, ia_alloc_cstr(g_kv[i].v)); }
    }
    free(k);
    return ia_alloc_none();
}
int64_t ia_rt_storage_remove(int64_t k_ptr) {
    char* k = ia_str_to_cstr(k_ptr);
    for (int i = 0; i < 256; i++) {
        if (g_kv[i].used && strcmp(g_kv[i].k, k) == 0) { free(g_kv[i].k); free(g_kv[i].v); g_kv[i].used = 0; break; }
    }
    free(k);
    return 0;
}

int64_t ia_rt_env_get(int64_t name_ptr) {
    char* name = ia_str_to_cstr(name_ptr);
    const char* val = getenv(name);
    free(name);
    if (!val) return ia_alloc_none();
    return ia_alloc_tagged_1(0, ia_alloc_cstr(val));
}

int64_t ia_rt_args_len(void) { return (int64_t)g_argc; }
int64_t ia_rt_args_get(int64_t idx) {
    if (idx < 0 || idx >= g_argc || !g_argv) return ia_alloc_none();
    return ia_alloc_tagged_1(0, ia_alloc_cstr(g_argv[idx]));
}

int64_t ia_rt_clock_ms(void) {
#ifdef _WIN32
    FILETIME ft;
    GetSystemTimeAsFileTime(&ft);
    uint64_t t = (((uint64_t)ft.dwHighDateTime) << 32) | ft.dwLowDateTime;
    return (int64_t)((t - 116444736000000000ULL) / 10000ULL);
#else
    struct timeval tv;
    gettimeofday(&tv, NULL);
    return (int64_t)tv.tv_sec * 1000LL + (int64_t)tv.tv_usec / 1000LL;
#endif
}

int64_t ia_rt_str_eq(int64_t a, int64_t b) {
    if (a == b) return 1;
    if (!a || !b) return 0;
    const uint8_t* pa = (const uint8_t*)(uintptr_t)a;
    const uint8_t* pb = (const uint8_t*)(uintptr_t)b;
    int64_t la = *(const int64_t*)pa;
    int64_t lb = *(const int64_t*)pb;
    if (la != lb) return 0;
    return memcmp(pa + 8, pb + 8, (size_t)la) == 0 ? 1 : 0;
}
void ia_rt_trap(int64_t msg_ptr) {
    fputs("ia runtime trap: ", stderr);
    if (msg_ptr) {
        const uint8_t* raw = (const uint8_t*)(uintptr_t)msg_ptr;
        int64_t len = *(const int64_t*)raw;
        fwrite(raw + 8, 1, (size_t)len, stderr);
    }
    fputc('\n', stderr);
    exit(1);
}
int64_t ia_rt_is_trapped(void) { return 0; }
void ia_rt_memcpy(int64_t dst, int64_t src, int64_t len) {
    if (len <= 0 || !dst || !src) return;
    memmove((void*)(uintptr_t)dst, (const void*)(uintptr_t)src, (size_t)len);
}

extern void ia_user_main(void);
int main(int argc, char** argv) {
    g_argc = argc;
    g_argv = argv;
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    ia_user_main();
    return 0;
}
"#;

/// Link a compiled Cranelift object file with the C runtime shim into a standalone native executable.
/// Supports `cc` on Linux/macOS and automatically discovers MSVC (`cl.exe` via `vswhere.exe`) or `cc`/`clang`/`gcc` on Windows.
pub fn link_native_executable(
    obj_bytes: &[u8],
    out_path: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_dir = std::env::temp_dir();
    let pid = std::process::id();

    #[cfg(windows)]
    {
        let final_out = if out_path.extension().is_none() {
            out_path.with_extension("exe")
        } else {
            out_path.to_path_buf()
        };
        let obj_path = tmp_dir.join(format!("ia_build_{pid}_{seq}.obj"));
        let shim_path = tmp_dir.join(format!("ia_shim_{pid}_{seq}.c"));
        let shim_obj = tmp_dir.join(format!("ia_shim_{pid}_{seq}.obj"));

        std::fs::write(&obj_path, obj_bytes)
            .map_err(|e| format!("error writing object file: {e}"))?;
        std::fs::write(&shim_path, NATIVE_RUNTIME_SHIM_C)
            .map_err(|e| format!("error writing runtime shim: {e}"))?;

        let cleanup = || {
            let _ = std::fs::remove_file(&obj_path);
            let _ = std::fs::remove_file(&shim_path);
            let _ = std::fs::remove_file(&shim_obj);
        };

        // 1. Try POSIX-style compilers if present in PATH (`cc`, `clang`, `gcc`)
        for compiler in ["cc", "clang", "gcc"] {
            if let Ok(status) = Command::new(compiler)
                .arg(&obj_path)
                .arg(&shim_path)
                .arg("-lm")
                .arg("-lws2_32")
                .arg("-o")
                .arg(&final_out)
                .status()
            {
                cleanup();
                if status.success() {
                    return Ok(final_out);
                }
                return Err(format!("linker `{compiler}` exited with status {status}"));
            }
        }

        // 2. Discover Visual Studio MSVC toolchain via `vswhere.exe`
        let vswhere = std::path::Path::new(
            r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe",
        );
        let vs_install = if vswhere.exists() {
            Command::new(vswhere)
                .args([
                    "-latest",
                    "-products",
                    "*",
                    "-requires",
                    "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                    "-property",
                    "installationPath",
                ])
                .output()
                .ok()
                .and_then(|o| {
                    if o.status.success() {
                        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                        if s.is_empty() { None } else { Some(s) }
                    } else {
                        None
                    }
                })
        } else {
            None
        };

        let out_abs = if final_out.is_absolute() {
            final_out.clone()
        } else {
            std::env::current_dir()
                .map_err(|e| format!("cwd error: {e}"))?
                .join(&final_out)
        };

        let bat_path = tmp_dir.join(format!("ia_link_{pid}_{seq}.bat"));
        let status = if let Some(vs_root) = vs_install {
            let vcvars = std::path::PathBuf::from(&vs_root)
                .join("VC")
                .join("Auxiliary")
                .join("Build")
                .join("vcvars64.bat");
            let bat_content = format!(
                "@echo off\r\ncall \"{}\" >NUL 2>&1\r\ncl /nologo /O2 /Fo:\"{}\" /Fe:\"{}\" \"{}\" \"{}\"\r\n",
                vcvars.display(),
                shim_obj.display(),
                out_abs.display(),
                obj_path.display(),
                shim_path.display()
            );
            std::fs::write(&bat_path, bat_content)
                .map_err(|e| format!("error writing linker script: {e}"))?;
            Command::new("cmd").arg("/C").arg(&bat_path).output()
        } else {
            Command::new("cl")
                .arg("/nologo")
                .arg("/O2")
                .arg(format!("/Fo:{}", shim_obj.display()))
                .arg(format!("/Fe:{}", out_abs.display()))
                .arg(&obj_path)
                .arg(&shim_path)
                .output()
        };

        let _ = std::fs::remove_file(&bat_path);
        cleanup();

        match status {
            Ok(out) if out.status.success() => Ok(final_out),
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let stdout = String::from_utf8_lossy(&out.stdout);
                Err(format!(
                    "MSVC linker failed ({}):\n{stdout}\n{stderr}",
                    out.status
                ))
            }
            Err(e) => Err(format!(
                "failed to invoke native linker (`cc`/`cl.exe`): {e}"
            )),
        }
    }

    #[cfg(not(windows))]
    {
        let obj_path = tmp_dir.join(format!("ia_build_{pid}_{seq}.o"));
        let shim_path = tmp_dir.join(format!("ia_shim_{pid}_{seq}.c"));

        std::fs::write(&obj_path, obj_bytes)
            .map_err(|e| format!("error writing object file: {e}"))?;
        std::fs::write(&shim_path, NATIVE_RUNTIME_SHIM_C)
            .map_err(|e| format!("error writing runtime shim: {e}"))?;

        let status = Command::new("cc")
            .arg(&obj_path)
            .arg(&shim_path)
            .arg("-lm")
            .arg("-o")
            .arg(out_path)
            .status();

        let _ = std::fs::remove_file(&obj_path);
        let _ = std::fs::remove_file(&shim_path);

        match status {
            Ok(s) if s.success() => Ok(out_path.to_path_buf()),
            Ok(s) => Err(format!("linker exited with status {s}")),
            Err(e) => Err(format!("failed to invoke system linker `cc`: {e}")),
        }
    }
}

struct RtFuncs {
    print_i64: FuncId,
    print_u64: FuncId,
    print_f64: FuncId,
    print_bool: FuncId,
    print_str: FuncId,
    print_newline: FuncId,
    alloc: FuncId,
    free: FuncId,
    is_live: FuncId,
    live_allocs: FuncId,
    live_bytes: FuncId,
    str_eq: FuncId,
    trap: FuncId,
    is_trapped: FuncId,
    memcpy: FuncId,
    f64_to_str: FuncId,
    fs_read: FuncId,
    fs_write: FuncId,
    fs_exists: FuncId,
    fs_remove: FuncId,
    fs_list_dir: FuncId,
    net_http_get: FuncId,
    net_http_post: FuncId,
    http_listen: FuncId,
    http_local_port: FuncId,
    http_accept: FuncId,
    http_req_method: FuncId,
    http_req_path: FuncId,
    http_req_body: FuncId,
    http_respond: FuncId,
    http_close: FuncId,
    storage_set: FuncId,
    storage_get: FuncId,
    storage_remove: FuncId,
    env_get: FuncId,
    args_len: FuncId,
    args_get: FuncId,
    clock_ms: FuncId,
}

fn compile_into_module<M: Module>(
    module: &mut M,
    ir_module: &IrModule,
    jit_mode: bool,
) -> Result<Vec<FuncId>, String> {
    let target_config = module.target_config();
    let ptr_ty = target_config.pointer_type();

    // 1. Declare runtime helper imports & extern FFI functions
    let rt = RtFuncs {
        print_i64: declare_rt(module, "ia_rt_print_i64", &[types::I64], &[])?,
        print_u64: declare_rt(module, "ia_rt_print_u64", &[types::I64], &[])?,
        print_f64: declare_rt(module, "ia_rt_print_f64", &[types::F64], &[])?,
        print_bool: declare_rt(module, "ia_rt_print_bool", &[types::I64], &[])?,
        print_str: declare_rt(module, "ia_rt_print_str", &[types::I64], &[])?,
        print_newline: declare_rt(module, "ia_rt_print_newline", &[], &[])?,
        alloc: declare_rt(module, "ia_rt_alloc", &[types::I64], &[types::I64])?,
        free: declare_rt(module, "ia_rt_free", &[types::I64], &[])?,
        is_live: declare_rt(module, "ia_rt_is_live", &[types::I64], &[types::I64])?,
        live_allocs: declare_rt(module, "ia_rt_live_allocs", &[], &[types::I64])?,
        live_bytes: declare_rt(module, "ia_rt_live_bytes", &[], &[types::I64])?,
        str_eq: declare_rt(module, "ia_rt_str_eq", &[types::I64, types::I64], &[types::I64])?,
        trap: declare_rt(module, "ia_rt_trap", &[types::I64], &[])?,
        is_trapped: declare_rt(module, "ia_rt_is_trapped", &[], &[types::I64])?,
        memcpy: declare_rt(
            module,
            "ia_rt_memcpy",
            &[types::I64, types::I64, types::I64],
            &[],
        )?,
        f64_to_str: declare_rt(module, "ia_rt_f64_to_str", &[types::F64], &[types::I64])?,
        fs_read: declare_rt(module, "ia_rt_fs_read", &[types::I64], &[types::I64])?,
        fs_write: declare_rt(
            module,
            "ia_rt_fs_write",
            &[types::I64, types::I64],
            &[types::I64],
        )?,
        fs_exists: declare_rt(module, "ia_rt_fs_exists", &[types::I64], &[types::I64])?,
        fs_remove: declare_rt(module, "ia_rt_fs_remove", &[types::I64], &[types::I64])?,
        fs_list_dir: declare_rt(module, "ia_rt_fs_list_dir", &[types::I64], &[types::I64])?,
        net_http_get: declare_rt(module, "ia_rt_net_http_get", &[types::I64], &[types::I64])?,
        net_http_post: declare_rt(
            module,
            "ia_rt_net_http_post",
            &[types::I64, types::I64, types::I64],
            &[types::I64],
        )?,
        http_listen: declare_rt(module, "ia_rt_http_listen", &[types::I64], &[types::I64])?,
        http_local_port: declare_rt(module, "ia_rt_http_local_port", &[types::I64], &[types::I64])?,
        http_accept: declare_rt(module, "ia_rt_http_accept", &[types::I64], &[types::I64])?,
        http_req_method: declare_rt(module, "ia_rt_http_req_method", &[types::I64], &[types::I64])?,
        http_req_path: declare_rt(module, "ia_rt_http_req_path", &[types::I64], &[types::I64])?,
        http_req_body: declare_rt(module, "ia_rt_http_req_body", &[types::I64], &[types::I64])?,
        http_respond: declare_rt(
            module,
            "ia_rt_http_respond",
            &[types::I64, types::I64, types::I64, types::I64],
            &[types::I64],
        )?,
        http_close: declare_rt(module, "ia_rt_http_close", &[types::I64], &[types::I64])?,
        storage_set: declare_rt(
            module,
            "ia_rt_storage_set",
            &[types::I64, types::I64],
            &[types::I64],
        )?,
        storage_get: declare_rt(module, "ia_rt_storage_get", &[types::I64], &[types::I64])?,
        storage_remove: declare_rt(module, "ia_rt_storage_remove", &[types::I64], &[types::I64])?,
        env_get: declare_rt(module, "ia_rt_env_get", &[types::I64], &[types::I64])?,
        args_len: declare_rt(module, "ia_rt_args_len", &[], &[types::I64])?,
        args_get: declare_rt(module, "ia_rt_args_get", &[types::I64], &[types::I64])?,
        clock_ms: declare_rt(module, "ia_rt_clock_ms", &[], &[types::I64])?,
    };

    let mut extern_fn_ids = Vec::with_capacity(ir_module.extern_fns.len());
    for ext in &ir_module.extern_fns {
        let params: Vec<types::Type> = ext.params.iter().map(|t| ir_to_cl_ty(*t)).collect();
        let rets: Vec<types::Type> = if ext.ret_ty == IrType::Void {
            vec![]
        } else {
            vec![ir_to_cl_ty(ext.ret_ty)]
        };
        extern_fn_ids.push(declare_rt(module, &ext.link_name, &params, &rets)?);
    }

    // 2. Define static string data objects `{ len: i64, bytes: [u8] }`
    let mut data_ids: Vec<DataId> = Vec::with_capacity(ir_module.strings.len());
    for (i, s) in ir_module.strings.iter().enumerate() {
        let mut bytes = Vec::with_capacity(8 + s.len());
        bytes.extend_from_slice(&(s.len() as i64).to_le_bytes());
        bytes.extend_from_slice(s.as_bytes());
        let mut desc = DataDescription::new();
        desc.define(bytes.into_boxed_slice());
        desc.set_align(8);
        let did = module
            .declare_data(&format!("__ia_str_{i}"), Linkage::Local, false, false)
            .map_err(|e| e.to_string())?;
        module.define_data(did, &desc).map_err(|e| e.to_string())?;
        data_ids.push(did);
    }

    // 3. Declare all user functions
    let mut user_fn_ids = Vec::with_capacity(ir_module.functions.len());
    for func in &ir_module.functions {
        let mut sig = module.make_signature();
        for p in &func.params {
            sig.params.push(AbiParam::new(ir_to_cl_ty(p.ty)));
        }
        if func.ret_ty != IrType::Void {
            sig.returns.push(AbiParam::new(ir_to_cl_ty(func.ret_ty)));
        }
        let symbol_name = if !jit_mode && func.name == "main" {
            "ia_user_main".to_string()
        } else {
            func.name.clone()
        };
        let linkage = if func.exported {
            Linkage::Export
        } else {
            Linkage::Local
        };
        let fid = module
            .declare_function(&symbol_name, linkage, &sig)
            .map_err(|e| e.to_string())?;
        user_fn_ids.push(fid);
    }

    // 4. Compile each user function body
    let mut fn_ctx = FunctionBuilderContext::new();
    let mut ctx = module.make_context();

    for func in &ir_module.functions {
        ctx.func.signature = module.make_signature();
        for p in &func.params {
            ctx.func
                .signature
                .params
                .push(AbiParam::new(ir_to_cl_ty(p.ty)));
        }
        if func.ret_ty != IrType::Void {
            ctx.func
                .signature
                .returns
                .push(AbiParam::new(ir_to_cl_ty(func.ret_ty)));
        }

        let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fn_ctx);
        let entry_block = builder.create_block();
        builder.append_block_params_for_function_params(entry_block);
        builder.switch_to_block(entry_block);
        builder.seal_block(entry_block);

        // Declare variables for params + locals
        let total_vars = func.params.len() + func.locals.len();
        let mut vars = Vec::with_capacity(total_vars);

        for (i, p) in func.params.iter().enumerate() {
            let var = builder.declare_var(ir_to_cl_ty(p.ty));
            let val = builder.block_params(entry_block)[i];
            builder.def_var(var, val);
            vars.push(var);
        }
        for l in &func.locals {
            let cl_ty = ir_to_cl_ty(l.ty);
            let var = builder.declare_var(cl_ty);
            let zero = if cl_ty == types::F64 {
                builder.ins().f64const(0.0)
            } else {
                builder.ins().iconst(types::I64, 0)
            };
            builder.def_var(var, zero);
            vars.push(var);
        }

        let mut compiler = ClFnCompiler {
            module,
            builder,
            vars,
            rt: &rt,
            ir_module,
            user_fn_ids: &user_fn_ids,
            extern_fn_ids: &extern_fn_ids,
            data_ids: &data_ids,
            ptr_ty,
            ret_ty: func.ret_ty,
            jit_mode,
            terminated: false,
            loop_stack: Vec::new(),
        };

        compiler.compile_stmts(&func.body);

        if !compiler.terminated {
            compiler.emit_default_return();
        }

        compiler.builder.finalize(target_config);

        let fid = user_fn_ids[func.id.0 as usize];
        module
            .define_function(fid, &mut ctx)
            .map_err(|e| format!("Cranelift error in `{}`: {e:?}", func.name))?;
        module.clear_context(&mut ctx);
    }

    Ok(user_fn_ids)
}

fn declare_rt<M: Module>(
    module: &mut M,
    name: &str,
    params: &[types::Type],
    rets: &[types::Type],
) -> Result<FuncId, String> {
    let mut sig = module.make_signature();
    for &p in params {
        sig.params.push(AbiParam::new(p));
    }
    for &r in rets {
        sig.returns.push(AbiParam::new(r));
    }
    module
        .declare_function(name, Linkage::Import, &sig)
        .map_err(|e| e.to_string())
}

fn ir_to_cl_ty(ty: IrType) -> types::Type {
    match ty {
        IrType::F64 => types::F64,
        _ => types::I64,
    }
}

struct ClFnCompiler<'a, M: Module> {
    module: &'a mut M,
    builder: FunctionBuilder<'a>,
    vars: Vec<Variable>,
    rt: &'a RtFuncs,
    ir_module: &'a IrModule,
    user_fn_ids: &'a [FuncId],
    extern_fn_ids: &'a [FuncId],
    data_ids: &'a [DataId],
    ptr_ty: types::Type,
    ret_ty: IrType,
    jit_mode: bool,
    terminated: bool,
    loop_stack: Vec<(cranelift_codegen::ir::Block, cranelift_codegen::ir::Block)>,
}

impl<'a, M: Module> ClFnCompiler<'a, M> {
    fn emit_jit_unwind_check(&mut self) {
        if self.jit_mode {
            let trapped = self.call_rt(self.rt.is_trapped, &[])[0];
            let cont_blk = self.builder.create_block();
            let unwind_blk = self.builder.create_block();
            self.builder
                .ins()
                .brif(trapped, unwind_blk, &[], cont_blk, &[]);
            self.builder.switch_to_block(unwind_blk);
            self.builder.seal_block(unwind_blk);
            self.emit_default_return();
            self.builder.switch_to_block(cont_blk);
            self.builder.seal_block(cont_blk);
            self.terminated = false;
        }
    }
    fn emit_default_return(&mut self) {
        match self.ret_ty {
            IrType::Void => {
                self.builder.ins().return_(&[]);
            }
            IrType::I64 => {
                let z = self.builder.ins().iconst(types::I64, 0);
                self.builder.ins().return_(&[z]);
            }
            IrType::F64 => {
                let z = self.builder.ins().f64const(0.0);
                self.builder.ins().return_(&[z]);
            }
        }
        self.terminated = true;
    }

    fn call_rt(&mut self, fid: FuncId, args: &[Value]) -> Vec<Value> {
        let fref = self.module.declare_func_in_func(fid, self.builder.func);
        let call = self.builder.ins().call(fref, args);
        self.builder.inst_results(call).to_vec()
    }

    fn compile_stmts(&mut self, stmts: &[IrStmt]) {
        for stmt in stmts {
            if self.terminated {
                break;
            }
            self.compile_stmt(stmt);
        }
    }

    fn compile_stmt(&mut self, stmt: &IrStmt) {
        match stmt {
            IrStmt::SetLocal { local, value } => {
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder.def_var(self.vars[local.0 as usize], v);
                }
            }
            IrStmt::StoreI64 { ptr, offset, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder
                        .ins()
                        .store(MemFlagsData::new(), v, p, *offset);
                }
            }
            IrStmt::StoreF64 { ptr, offset, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder
                        .ins()
                        .store(MemFlagsData::new(), v, p, *offset);
                }
            }
            IrStmt::StoreU8 { ptr, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder.ins().istore8(MemFlagsData::new(), v, p, 0);
                }
            }
            IrStmt::MemCopy { dst, src, len } => {
                let d = self.compile_expr(dst);
                let s = self.compile_expr(src);
                let l = self.compile_expr(len);
                if !self.terminated {
                    self.call_rt(self.rt.memcpy, &[d, s, l]);
                }
            }
            IrStmt::Expr(expr) => {
                let _ = self.compile_expr(expr);
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let c = self.compile_expr(cond);
                if self.terminated {
                    return;
                }
                let then_blk = self.builder.create_block();
                let else_blk = self.builder.create_block();
                let merge_blk = self.builder.create_block();

                self.builder.ins().brif(c, then_blk, &[], else_blk, &[]);

                self.builder.switch_to_block(then_blk);
                self.builder.seal_block(then_blk);
                self.terminated = false;
                self.compile_stmts(then_body);
                let then_term = self.terminated;
                if !then_term {
                    self.builder.ins().jump(merge_blk, &[]);
                }

                self.builder.switch_to_block(else_blk);
                self.builder.seal_block(else_blk);
                self.terminated = false;
                self.compile_stmts(else_body);
                let else_term = self.terminated;
                if !else_term {
                    self.builder.ins().jump(merge_blk, &[]);
                }

                if !then_term || !else_term {
                    self.builder.switch_to_block(merge_blk);
                    self.builder.seal_block(merge_blk);
                    self.terminated = false;
                } else {
                    self.builder.seal_block(merge_blk);
                    self.terminated = true;
                }
            }
            IrStmt::Loop(body) => {
                let header_blk = self.builder.create_block();
                let exit_blk = self.builder.create_block();
                self.builder.ins().jump(header_blk, &[]);

                self.builder.switch_to_block(header_blk);
                self.loop_stack.push((header_blk, exit_blk));
                self.terminated = false;
                self.compile_stmts(body);
                if !self.terminated {
                    self.builder.ins().jump(header_blk, &[]);
                }
                self.loop_stack.pop();

                self.builder.seal_block(header_blk);
                self.builder.switch_to_block(exit_blk);
                self.builder.seal_block(exit_blk);
                self.terminated = false;
            }
            IrStmt::Break => {
                if let Some(&(_, exit_blk)) = self.loop_stack.last() {
                    self.builder.ins().jump(exit_blk, &[]);
                    self.terminated = true;
                }
            }
            IrStmt::Continue => {
                if let Some(&(header_blk, _)) = self.loop_stack.last() {
                    self.builder.ins().jump(header_blk, &[]);
                    self.terminated = true;
                }
            }
            IrStmt::Return(opt_val) => {
                if let Some(v) = opt_val
                    && self.ret_ty != IrType::Void
                {
                    let rv = self.compile_expr(v);
                    if !self.terminated {
                        self.builder.ins().return_(&[rv]);
                        self.terminated = true;
                    }
                    return;
                }
                self.builder.ins().return_(&[]);
                self.terminated = true;
            }
            IrStmt::TrapIfFalse { cond, msg } => {
                let c = self.compile_expr(cond);
                if self.terminated {
                    return;
                }
                let ok_blk = self.builder.create_block();
                let trap_blk = self.builder.create_block();
                self.builder.ins().brif(c, ok_blk, &[], trap_blk, &[]);

                self.builder.switch_to_block(trap_blk);
                self.builder.seal_block(trap_blk);
                let msg_val = self.emit_str_addr(*msg);
                self.call_rt(self.rt.trap, &[msg_val]);
                self.emit_default_return();

                self.builder.switch_to_block(ok_blk);
                self.builder.seal_block(ok_blk);
                self.terminated = false;
            }
        }
    }

    fn emit_str_addr(&mut self, sid: StrId) -> Value {
        let did = self.data_ids[sid.0 as usize];
        let gv = self.module.declare_data_in_func(did, self.builder.func);
        self.builder.ins().symbol_value(self.ptr_ty, gv)
    }

    fn compile_expr(&mut self, expr: &IrExpr) -> Value {
        if self.terminated {
            return self.builder.ins().iconst(types::I64, 0);
        }
        match expr {
            IrExpr::ConstI64(v) => self.builder.ins().iconst(types::I64, *v),
            IrExpr::ConstF64(v) => self.builder.ins().f64const(*v),
            IrExpr::StrConst(sid) => self.emit_str_addr(*sid),
            IrExpr::LocalGet(lid) => self.builder.use_var(self.vars[lid.0 as usize]),
            IrExpr::NegI64(e) => {
                let v = self.compile_expr(e);
                self.builder.ins().ineg(v)
            }
            IrExpr::NegF64(e) => {
                let v = self.compile_expr(e);
                self.builder.ins().fneg(v)
            }
            IrExpr::BoolNot(e) => {
                let v = self.compile_expr(e);
                let cmp = self.builder.ins().icmp_imm_s(IntCC::Equal, v, 0);
                self.builder.ins().uextend(types::I64, cmp)
            }
            IrExpr::BinOp { op, lhs, rhs } => {
                let l = self.compile_expr(lhs);
                let r = self.compile_expr(rhs);
                match op {
                    IrBinOp::I64Add => self.builder.ins().iadd(l, r),
                    IrBinOp::I64Sub => self.builder.ins().isub(l, r),
                    IrBinOp::I64Mul => self.builder.ins().imul(l, r),
                    IrBinOp::I64SDiv => self.builder.ins().sdiv(l, r),
                    IrBinOp::I64UDiv => self.builder.ins().udiv(l, r),
                    IrBinOp::I64SRem => self.builder.ins().srem(l, r),
                    IrBinOp::I64URem => self.builder.ins().urem(l, r),
                    IrBinOp::BitAnd => self.builder.ins().band(l, r),
                    IrBinOp::BitOr => self.builder.ins().bor(l, r),
                    IrBinOp::BitXor => self.builder.ins().bxor(l, r),
                    IrBinOp::Shl => self.builder.ins().ishl(l, r),
                    IrBinOp::ShrS => self.builder.ins().sshr(l, r),
                    IrBinOp::ShrU => self.builder.ins().ushr(l, r),
                    IrBinOp::F64Add => self.builder.ins().fadd(l, r),
                    IrBinOp::F64Sub => self.builder.ins().fsub(l, r),
                    IrBinOp::F64Mul => self.builder.ins().fmul(l, r),
                    IrBinOp::F64Div => self.builder.ins().fdiv(l, r),
                    IrBinOp::I64Eq => {
                        let b = self.builder.ins().icmp(IntCC::Equal, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64Ne => {
                        let b = self.builder.ins().icmp(IntCC::NotEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64SLt => {
                        let b = self.builder.ins().icmp(IntCC::SignedLessThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64SLe => {
                        let b = self.builder.ins().icmp(IntCC::SignedLessThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64SGt => {
                        let b = self.builder.ins().icmp(IntCC::SignedGreaterThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64SGe => {
                        let b = self
                            .builder
                            .ins()
                            .icmp(IntCC::SignedGreaterThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64ULt => {
                        let b = self.builder.ins().icmp(IntCC::UnsignedLessThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64ULe => {
                        let b = self
                            .builder
                            .ins()
                            .icmp(IntCC::UnsignedLessThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64UGt => {
                        let b = self.builder.ins().icmp(IntCC::UnsignedGreaterThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64UGe => {
                        let b = self
                            .builder
                            .ins()
                            .icmp(IntCC::UnsignedGreaterThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Eq => {
                        let b = self.builder.ins().fcmp(FloatCC::Equal, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Ne => {
                        let b = self.builder.ins().fcmp(FloatCC::NotEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Lt => {
                        let b = self.builder.ins().fcmp(FloatCC::LessThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Le => {
                        let b = self.builder.ins().fcmp(FloatCC::LessThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Gt => {
                        let b = self.builder.ins().fcmp(FloatCC::GreaterThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Ge => {
                        let b = self.builder.ins().fcmp(FloatCC::GreaterThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                }
            }
            IrExpr::Call { fn_id, args, .. } => {
                let arg_vals: Vec<Value> = args.iter().map(|a| self.compile_expr(a)).collect();
                let fid = self.user_fn_ids[fn_id.0 as usize];
                let fref = self.module.declare_func_in_func(fid, self.builder.func);
                let call = self.builder.ins().call(fref, &arg_vals);
                let results = self.builder.inst_results(call).to_vec();

                self.emit_jit_unwind_check();

                results
                    .first()
                    .copied()
                    .unwrap_or_else(|| self.builder.ins().iconst(types::I64, 0))
            }
            IrExpr::CallIndirect {
                fn_idx,
                args,
                param_tys,
                ret_ty,
            } => {
                let idx_val = self.compile_expr(fn_idx);
                let arg_vals: Vec<Value> = args.iter().map(|a| self.compile_expr(a)).collect();

                let res_var = if *ret_ty != IrType::Void {
                    let cl_ty = ir_to_cl_ty(*ret_ty);
                    let var = self.builder.declare_var(cl_ty);
                    let z = if cl_ty == types::F64 {
                        self.builder.ins().f64const(0.0)
                    } else {
                        self.builder.ins().iconst(types::I64, 0)
                    };
                    self.builder.def_var(var, z);
                    Some(var)
                } else {
                    None
                };

                let merge_blk = self.builder.create_block();
                for (tidx, &fid) in self.ir_module.fn_table.iter().enumerate() {
                    let ir_fn = &self.ir_module.functions[fid.0 as usize];
                    let sig_ok = ir_fn.ret_ty == *ret_ty
                        && ir_fn.params.len() == param_tys.len()
                        && ir_fn
                            .params
                            .iter()
                            .zip(param_tys.iter())
                            .all(|(p, pt)| p.ty == *pt);
                    if !sig_ok {
                        continue;
                    }
                    let hit_blk = self.builder.create_block();
                    let next_blk = self.builder.create_block();
                    let cond = self
                        .builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, idx_val, tidx as i64);
                    self.builder.ins().brif(cond, hit_blk, &[], next_blk, &[]);

                    self.builder.switch_to_block(hit_blk);
                    self.builder.seal_block(hit_blk);
                    let cl_fid = self.user_fn_ids[fid.0 as usize];
                    let fref = self.module.declare_func_in_func(cl_fid, self.builder.func);
                    let call = self.builder.ins().call(fref, &arg_vals);
                    let results = self.builder.inst_results(call).to_vec();
                    if let (Some(var), Some(&val)) = (res_var, results.first()) {
                        self.builder.def_var(var, val);
                    }
                    self.builder.ins().jump(merge_blk, &[]);

                    self.builder.switch_to_block(next_blk);
                    self.builder.seal_block(next_blk);
                }

                // Fallthrough trap if table index/signature mismatch
                let zero_msg = self.builder.ins().iconst(types::I64, 0);
                self.call_rt(self.rt.trap, &[zero_msg]);
                self.builder.ins().jump(merge_blk, &[]);

                self.builder.switch_to_block(merge_blk);
                self.builder.seal_block(merge_blk);
                self.terminated = false;
                self.emit_jit_unwind_check();

                match res_var {
                    Some(v) => self.builder.use_var(v),
                    None => self.builder.ins().iconst(types::I64, 0),
                }
            }
            IrExpr::CallExtern {
                extern_id,
                args,
                ret_ty,
            } => {
                let arg_vals: Vec<Value> = args.iter().map(|a| self.compile_expr(a)).collect();
                let fid = self.extern_fn_ids[*extern_id as usize];
                let results = self.call_rt(fid, &arg_vals);
                if *ret_ty == IrType::Void {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    results
                        .first()
                        .copied()
                        .unwrap_or_else(|| self.builder.ins().iconst(types::I64, 0))
                }
            }
            IrExpr::Builtin { op, args } => match op {
                BuiltinOp::PrintI64 => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_i64, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintU64 => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_u64, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintF64 => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_f64, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintBool => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_bool, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintStr => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_str, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintNewline => {
                    self.call_rt(self.rt.print_newline, &[]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::Alloc => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.alloc, &[v])[0]
                }
                BuiltinOp::Free => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.free, &[p]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::IsLivePtr => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.is_live, &[p])[0]
                }
                BuiltinOp::HeapLiveAllocs => self.call_rt(self.rt.live_allocs, &[])[0],
                BuiltinOp::HeapLiveBytes => self.call_rt(self.rt.live_bytes, &[])[0],
                BuiltinOp::LoadI64(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder
                        .ins()
                        .load(types::I64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadF64(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder
                        .ins()
                        .load(types::F64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadU8 => {
                    let p = self.compile_expr(&args[0]);
                    self.builder
                        .ins()
                        .uload8(types::I64, MemFlagsData::new(), p, 0)
                }
                BuiltinOp::StrEq => {
                    let a = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.str_eq, &[a, b])[0]
                }
                BuiltinOp::StrLen => {
                    let p = self.compile_expr(&args[0]);
                    self.builder
                        .ins()
                        .load(types::I64, MemFlagsData::new(), p, 0)
                }
                BuiltinOp::AbsI64 => {
                    let x = self.compile_expr(&args[0]);
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    let neg = self.builder.ins().ineg(x);
                    let is_neg = self.builder.ins().icmp(IntCC::SignedLessThan, x, zero);
                    self.builder.ins().select(is_neg, neg, x)
                }
                BuiltinOp::MinI64 => {
                    let a = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    let lt = self.builder.ins().icmp(IntCC::SignedLessThan, a, b);
                    self.builder.ins().select(lt, a, b)
                }
                BuiltinOp::MaxI64 => {
                    let a = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    let gt = self.builder.ins().icmp(IntCC::SignedGreaterThan, a, b);
                    self.builder.ins().select(gt, a, b)
                }
                BuiltinOp::F64ToStr => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.f64_to_str, &[v])[0]
                }
                BuiltinOp::I64ToF64 => {
                    let v = self.compile_expr(&args[0]);
                    self.builder.ins().fcvt_from_sint(types::F64, v)
                }
                BuiltinOp::F64ToI64 => {
                    let v = self.compile_expr(&args[0]);
                    self.builder.ins().fcvt_to_sint_sat(types::I64, v)
                }
                BuiltinOp::FsRead => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.fs_read, &[p])[0]
                }
                BuiltinOp::FsWrite => {
                    let p = self.compile_expr(&args[0]);
                    let c = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.fs_write, &[p, c])[0]
                }
                BuiltinOp::FsExists => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.fs_exists, &[p])[0]
                }
                BuiltinOp::FsRemove => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.fs_remove, &[p])[0]
                }
                BuiltinOp::FsListDir => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.fs_list_dir, &[p])[0]
                }
                BuiltinOp::NetHttpGet => {
                    let u = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.net_http_get, &[u])[0]
                }
                BuiltinOp::NetHttpPost => {
                    let u = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    let c = self.compile_expr(&args[2]);
                    self.call_rt(self.rt.net_http_post, &[u, b, c])[0]
                }
                BuiltinOp::HttpListen => {
                    let a = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_listen, &[a])[0]
                }
                BuiltinOp::HttpLocalPort => {
                    let s = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_local_port, &[s])[0]
                }
                BuiltinOp::HttpAccept => {
                    let s = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_accept, &[s])[0]
                }
                BuiltinOp::HttpReqMethod => {
                    let r = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_req_method, &[r])[0]
                }
                BuiltinOp::HttpReqPath => {
                    let r = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_req_path, &[r])[0]
                }
                BuiltinOp::HttpReqBody => {
                    let r = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_req_body, &[r])[0]
                }
                BuiltinOp::HttpRespond => {
                    let r = self.compile_expr(&args[0]);
                    let st = self.compile_expr(&args[1]);
                    let ct = self.compile_expr(&args[2]);
                    let b = self.compile_expr(&args[3]);
                    self.call_rt(self.rt.http_respond, &[r, st, ct, b])[0]
                }
                BuiltinOp::HttpClose => {
                    let s = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_close, &[s])[0]
                }
                BuiltinOp::StorageSet => {
                    let k = self.compile_expr(&args[0]);
                    let v = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.storage_set, &[k, v])[0]
                }
                BuiltinOp::StorageGet => {
                    let k = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.storage_get, &[k])[0]
                }
                BuiltinOp::StorageRemove => {
                    let k = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.storage_remove, &[k])[0]
                }
                BuiltinOp::EnvGet => {
                    let n = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.env_get, &[n])[0]
                }
                BuiltinOp::ArgsLen => self.call_rt(self.rt.args_len, &[])[0],
                BuiltinOp::ArgsGet => {
                    let i = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.args_get, &[i])[0]
                }
                BuiltinOp::ClockMs => self.call_rt(self.rt.clock_ms, &[])[0],
            },
        }
    }
}
