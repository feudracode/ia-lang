//! Native machine-code backend (x86_64 / ARM64) powered by Cranelift in pure Rust.
//!
//! Supports two execution modes from the exact same `TypedIR`:
//! - **JIT execution** (`run_jit`): compiles directly to native machine code in memory
//!   with real OS multithreading (`std::thread::spawn`), `Mutex+Condvar` channels, native
//!   HTTPS/TLS (`rustls`), WebSockets (RFC 6455), SQLite (`rusqlite`), captured stdout,
//!   symbolic stack traces, and zero-leak cleanup.
//! - **AOT object compilation** (`compile_object`, `compile_object_for_target`): emits real
//!   ELF / Mach-O / COFF `.o` object files with optional DWARF debug info and cross-target triples.

pub mod db_sqlite;
pub mod debug_dwarf;
pub mod native_shim;
pub mod net_tls_ws;

pub use db_sqlite::{db_close_shared, db_exec_shared, db_open_shared, db_query_shared};
pub use native_shim::NATIVE_RUNTIME_SHIM_C;
pub use net_tls_ws::{
    http_accept_shared, http_close_shared, http_get_simple, http_listen_shared,
    http_local_port_shared, http_req_field_shared, http_req_header_shared,
    http_req_query_param_shared, http_request_full, http_request_simple,
    http_respond_headers_shared, http_respond_shared, http_try_accept_shared,
    http_upgrade_ws_shared, ws_close_shared, ws_connect_shared, ws_recv_shared,
    ws_send_shared,
};

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::types;
use cranelift_codegen::ir::{
    AbiParam, InstBuilder, MemFlagsData, StackSlot, StackSlotData, StackSlotKind, Value,
};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use ia_ir::*;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Result of running a function via native Cranelift JIT.
#[derive(Debug, Clone)]
pub struct NativeRunResult {
    pub stdout: String,
    pub trap: Option<String>,
}

/// Format a trap message with an optional symbolic stack backtrace identically on WASM and Native.
pub fn format_trap_with_trace(msg: &str, frames: &[String]) -> String {
    if frames.is_empty() {
        return msg.to_string();
    }
    let mut out = String::from(msg);
    out.push_str("\nstack backtrace:");
    for (idx, frame) in frames.iter().rev().enumerate() {
        out.push_str(&format!("\n  {idx}: {frame}"));
    }
    out
}

/// Return local timezone offset from UTC in minutes (e.g. +120 for UTC+02:00).
pub fn time_local_offset_min_shared() -> i64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTimeWin {
            year: u16,
            month: u16,
            dow: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        #[repr(C)]
        struct TimeZoneInfo {
            bias: i32,
            std_name: [u16; 32],
            std_date: SystemTimeWin,
            std_bias: i32,
            dst_name: [u16; 32],
            dst_date: SystemTimeWin,
            dst_bias: i32,
        }
        unsafe extern "system" {
            fn GetTimeZoneInformation(info: *mut TimeZoneInfo) -> u32;
        }
        let mut tz = std::mem::MaybeUninit::<TimeZoneInfo>::zeroed();
        let mode = unsafe { GetTimeZoneInformation(tz.as_mut_ptr()) };
        let tz = unsafe { tz.assume_init() };
        let extra = match mode {
            1 => tz.std_bias,
            2 => tz.dst_bias,
            _ => 0,
        };
        // Windows Bias is UTC = local + Bias, so local - UTC = -(Bias + extra)
        -i64::from(tz.bias + extra)
    }
    #[cfg(not(windows))]
    {
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: isize,
            tm_zone: *const i8,
        }
        unsafe extern "C" {
            fn time(t: *mut i64) -> i64;
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }
        let mut now: i64 = 0;
        unsafe { time(&mut now) };
        let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
        unsafe { localtime_r(&now, tm.as_mut_ptr()) };
        let tm = unsafe { tm.assume_init() };
        (tm.tm_gmtoff as i64) / 60
    }
}

struct JitChannel {
    queue: VecDeque<i64>,
    closed: bool,
}

struct JitTask {
    done: bool,
    result_bits: i64,
    handle: Option<JoinHandle<()>>,
}

/// Hasher for 8-byte-aligned heap addresses: one multiply instead of SipHash.
#[derive(Default)]
struct PtrHasher(u64);

impl std::hash::Hasher for PtrHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 << 8 | u64::from(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    fn write_i64(&mut self, v: i64) {
        self.0 = ((v as u64) >> 3).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

type PtrMap = HashMap<i64, usize, std::hash::BuildHasherDefault<PtrHasher>>;

struct JitState {
    stdout: String,
    trap: Option<String>,
    /// Live heap blocks (address -> byte size). Also lets `free` ignore static/foreign pointers.
    allocations: PtrMap,
    storage: HashMap<String, String>,
    live_allocs: i64,
    live_bytes: i64,
    channels: HashMap<i64, JitChannel>,
    tasks: HashMap<i64, JitTask>,
    next_handle: i64,
}

impl Drop for JitState {
    fn drop(&mut self) {
        self.free_all();
    }
}

fn heap_layout(bytes: usize) -> std::alloc::Layout {
    std::alloc::Layout::from_size_align(bytes, 8).expect("heap block layout")
}

impl JitState {
    fn free_all(&mut self) {
        for (ptr, bytes) in self.allocations.drain() {
            // SAFETY: every entry was produced by `alloc_zeroed` with this exact layout.
            unsafe { std::alloc::dealloc(ptr as *mut u8, heap_layout(bytes)) };
        }
    }

    fn new() -> Self {
        Self {
            stdout: String::new(),
            trap: None,
            allocations: PtrMap::default(),
            storage: HashMap::new(),
            live_allocs: 0,
            live_bytes: 0,
            channels: HashMap::new(),
            tasks: HashMap::new(),
            next_handle: 1,
        }
    }
}

struct SharedJitCtx {
    inner: Mutex<JitState>,
    fn_table_ptrs: Vec<usize>,
    active_threads: AtomicUsize,
    chan_condvar: Condvar,
}

impl SharedJitCtx {
    fn new(fn_table_ptrs: Vec<usize>) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(JitState::new()),
            fn_table_ptrs,
            active_threads: AtomicUsize::new(0),
            chan_condvar: Condvar::new(),
        })
    }
}

thread_local! {
    static JIT_CTX: RefCell<Option<Arc<SharedJitCtx>>> = const { RefCell::new(None) };
    static TRACE_STACK: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Lock the current thread's JIT state without cloning its `Arc` (hot path for alloc/free).
fn with_state<R>(f: impl FnOnce(&mut JitState) -> R) -> R {
    JIT_CTX.with(|c| {
        let mut opt = c.borrow_mut();
        let ctx = opt.get_or_insert_with(|| SharedJitCtx::new(Vec::new()));
        f(&mut ctx.inner.lock().unwrap())
    })
}

fn current_ctx() -> Arc<SharedJitCtx> {
    JIT_CTX.with(|c| {
        let mut opt = c.borrow_mut();
        Arc::clone(opt.get_or_insert_with(|| SharedJitCtx::new(Vec::new())))
    })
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

unsafe fn read_ia_str_list(ptr: i64) -> Vec<String> {
    if ptr == 0 {
        return Vec::new();
    }
    let raw = ptr as *const i64;
    let len = unsafe { *raw } as usize;
    let data = unsafe { *raw.add(2) } as *const i64;
    if data.is_null() || len == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let sp = unsafe { *data.add(i) };
        out.push(unsafe { read_ia_str(sp) });
    }
    out
}

extern "C" fn rt_print_i64(v: i64) {
    let ctx = current_ctx();
    ctx.inner.lock().unwrap().stdout.push_str(&v.to_string());
}

extern "C" fn rt_print_u64(v: i64) {
    let ctx = current_ctx();
    ctx.inner
        .lock()
        .unwrap()
        .stdout
        .push_str(&(v as u64).to_string());
}

extern "C" fn rt_print_f64(v: f64) {
    let ctx = current_ctx();
    ctx.inner
        .lock()
        .unwrap()
        .stdout
        .push_str(&format_f64_canonical(v));
}

extern "C" fn rt_print_bool(v: i64) {
    let ctx = current_ctx();
    ctx.inner
        .lock()
        .unwrap()
        .stdout
        .push_str(if v != 0 { "true" } else { "false" });
}

extern "C" fn rt_print_str(ptr: i64) {
    let s = unsafe { read_ia_str(ptr) };
    let ctx = current_ctx();
    ctx.inner.lock().unwrap().stdout.push_str(&s);
}

extern "C" fn rt_print_newline() {
    let ctx = current_ctx();
    ctx.inner.lock().unwrap().stdout.push('\n');
}

extern "C" fn rt_alloc(size: i64) -> i64 {
    let bytes = ((size.max(8) as usize) + 7) & !7;
    // SAFETY: non-zero size, valid power-of-two alignment.
    let raw = unsafe { std::alloc::alloc_zeroed(heap_layout(bytes)) };
    if raw.is_null() {
        std::alloc::handle_alloc_error(heap_layout(bytes));
    }
    let ptr = raw as i64;
    with_state(|st| {
        st.live_allocs += 1;
        st.live_bytes += bytes as i64;
        st.allocations.insert(ptr, bytes);
    });
    ptr
}

extern "C" fn rt_free(ptr: i64) {
    if ptr == 0 {
        return;
    }
    if let Some(bytes) = with_state(|st| {
        let bytes = st.allocations.remove(&ptr)?;
        st.live_allocs -= 1;
        st.live_bytes -= bytes as i64;
        Some(bytes)
    }) {
        // SAFETY: `ptr` was live in the registry, so it came from `rt_alloc` with this layout.
        unsafe { std::alloc::dealloc(ptr as *mut u8, heap_layout(bytes)) };
    }
}

extern "C" fn rt_is_live(ptr: i64) -> i64 {
    if ptr == 0 {
        return 0;
    }
    with_state(|st| i64::from(st.allocations.contains_key(&ptr)))
}

extern "C" fn rt_live_allocs() -> i64 {
    current_ctx().inner.lock().unwrap().live_allocs
}

extern "C" fn rt_live_bytes() -> i64 {
    current_ctx().inner.lock().unwrap().live_bytes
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

pub fn fs_walk_dir_sorted(path: &str) -> Result<Vec<String>, String> {
    fn walk(dir: &std::path::Path, out: &mut Vec<String>) -> Result<(), String> {
        let mut entries = std::fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let p = entry.path();
            out.push(p.to_string_lossy().replace('\\', "/"));
            if p.is_dir() {
                walk(&p, out)?;
            }
        }
        Ok(())
    }
    let root = std::path::Path::new(path);
    if !root.exists() {
        return Err(format!("path does not exist: {path}"));
    }
    let mut out = Vec::new();
    walk(root, &mut out)?;
    out.sort();
    Ok(out)
}

pub fn gzip_compress_bytes(input: &[u8]) -> Result<Vec<u8>, String> {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(input).map_err(|e| e.to_string())?;
    enc.finish().map_err(|e| e.to_string())
}

pub fn gzip_decompress_bytes(input: &[u8]) -> Result<String, String> {
    use flate2::read::GzDecoder;
    use std::io::Read;
    let mut dec = GzDecoder::new(input);
    let mut out = String::new();
    dec.read_to_string(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn cmd_run_shared(prog: &str, args: &[String]) -> Result<(i64, String, String), String> {
    let out = std::process::Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    let code = i64::from(out.status.code().unwrap_or(-1));
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    Ok((code, stdout, stderr))
}

pub fn stdin_read_line_shared() -> Result<String, String> {
    let mut line = String::new();
    let n = std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    if n == 0 {
        return Err("eof".into());
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}

extern "C" fn rt_trace_push(label_ptr: i64) {
    let label = unsafe { read_ia_str(label_ptr) };
    TRACE_STACK.with(|s| {
        let mut v = s.borrow_mut();
        if v.len() < 128 {
            v.push(label);
        }
    });
}

extern "C" fn rt_trace_pop() {
    TRACE_STACK.with(|s| {
        s.borrow_mut().pop();
    });
}

// === Real Multithreading & Mutex+Condvar Channels ===

extern "C" fn rt_chan_new() -> i64 {
    let ctx = current_ctx();
    let mut st = ctx.inner.lock().unwrap();
    let id = st.next_handle;
    st.next_handle += 1;
    st.channels.insert(
        id,
        JitChannel {
            queue: VecDeque::new(),
            closed: false,
        },
    );
    id
}

extern "C" fn rt_chan_send(ch: i64, val: i64) -> i64 {
    let ctx = current_ctx();
    let mut st = ctx.inner.lock().unwrap();
    if let Some(c) = st.channels.get_mut(&ch) {
        if c.closed {
            return 0;
        }
        c.queue.push_back(val);
        ctx.chan_condvar.notify_all();
        1
    } else {
        0
    }
}

extern "C" fn rt_chan_send_f64(ch: i64, val: f64) -> i64 {
    rt_chan_send(ch, val.to_bits() as i64)
}

extern "C" fn rt_chan_recv(ch: i64) -> i64 {
    let ctx = current_ctx();
    let mut st = ctx.inner.lock().unwrap();
    loop {
        if let Some(c) = st.channels.get_mut(&ch) {
            if let Some(val) = c.queue.pop_front() {
                drop(st);
                return alloc_ia_tagged_1(0, val);
            }
            if c.closed || ctx.active_threads.load(Ordering::SeqCst) == 0 {
                drop(st);
                return alloc_ia_none();
            }
            st = ctx.chan_condvar.wait(st).unwrap();
        } else {
            drop(st);
            return alloc_ia_none();
        }
    }
}

extern "C" fn rt_chan_try_recv(ch: i64) -> i64 {
    let ctx = current_ctx();
    let popped = {
        let mut st = ctx.inner.lock().unwrap();
        st.channels.get_mut(&ch).and_then(|c| c.queue.pop_front())
    };
    match popped {
        Some(v) => alloc_ia_tagged_1(0, v),
        None => alloc_ia_none(),
    }
}

extern "C" fn rt_chan_len(ch: i64) -> i64 {
    let ctx = current_ctx();
    let st = ctx.inner.lock().unwrap();
    st.channels
        .get(&ch)
        .map(|c| c.queue.len() as i64)
        .unwrap_or(0)
}

extern "C" fn rt_chan_close(ch: i64) {
    let ctx = current_ctx();
    let mut st = ctx.inner.lock().unwrap();
    if let Some(c) = st.channels.get_mut(&ch) {
        c.closed = true;
    }
    ctx.chan_condvar.notify_all();
}

extern "C" fn rt_chan_is_closed(ch: i64) -> i64 {
    let ctx = current_ctx();
    let st = ctx.inner.lock().unwrap();
    st.channels
        .get(&ch)
        .map(|c| i64::from(c.closed))
        .unwrap_or(1)
}

extern "C" fn rt_chan_free(ch: i64) {
    let ctx = current_ctx();
    let mut st = ctx.inner.lock().unwrap();
    st.channels.remove(&ch);
}

extern "C" fn rt_thread_spawn(env_ptr: i64, ret_kind: i64, free_env: i64) -> i64 {
    let ctx = current_ctx();
    let fn_idx = if env_ptr != 0 {
        unsafe { *(env_ptr as *const i64) as usize }
    } else {
        usize::MAX
    };
    let Some(&code_addr) = ctx.fn_table_ptrs.get(fn_idx) else {
        return 0;
    };

    let task_id = {
        let mut st = ctx.inner.lock().unwrap();
        let id = st.next_handle;
        st.next_handle += 1;
        st.tasks.insert(
            id,
            JitTask {
                done: false,
                result_bits: 0,
                handle: None,
            },
        );
        id
    };

    ctx.active_threads.fetch_add(1, Ordering::SeqCst);
    let worker_ctx = Arc::clone(&ctx);
    let handle = std::thread::spawn(move || {
        JIT_CTX.with(|c| *c.borrow_mut() = Some(Arc::clone(&worker_ctx)));
        TRACE_STACK.with(|s| s.borrow_mut().clear());

        let result_bits: i64 = match ret_kind {
            0 => {
                let f: extern "C" fn(i64) = unsafe { std::mem::transmute(code_addr) };
                f(env_ptr);
                0
            }
            2 => {
                let f: extern "C" fn(i64) -> f64 = unsafe { std::mem::transmute(code_addr) };
                f(env_ptr).to_bits() as i64
            }
            _ => {
                let f: extern "C" fn(i64) -> i64 = unsafe { std::mem::transmute(code_addr) };
                f(env_ptr)
            }
        };

        if free_env != 0 {
            rt_free(env_ptr);
        }

        {
            let mut st = worker_ctx.inner.lock().unwrap();
            if let Some(t) = st.tasks.get_mut(&task_id) {
                t.done = true;
                t.result_bits = result_bits;
            }
        }
        worker_ctx.active_threads.fetch_sub(1, Ordering::SeqCst);
        worker_ctx.chan_condvar.notify_all();
        JIT_CTX.with(|c| *c.borrow_mut() = None);
    });

    {
        let mut st = ctx.inner.lock().unwrap();
        if let Some(t) = st.tasks.get_mut(&task_id) {
            t.handle = Some(handle);
        }
    }
    task_id
}

extern "C" fn rt_thread_join(task_id: i64) -> i64 {
    let ctx = current_ctx();
    let handle = {
        let mut st = ctx.inner.lock().unwrap();
        st.tasks.get_mut(&task_id).and_then(|t| t.handle.take())
    };
    if let Some(h) = handle {
        let _ = h.join();
    }
    let st = ctx.inner.lock().unwrap();
    st.tasks.get(&task_id).map(|t| t.result_bits).unwrap_or(0)
}

extern "C" fn rt_thread_join_f64(task_id: i64) -> f64 {
    f64::from_bits(rt_thread_join(task_id) as u64)
}

extern "C" fn rt_thread_is_done(task_id: i64) -> i64 {
    let ctx = current_ctx();
    let st = ctx.inner.lock().unwrap();
    st.tasks
        .get(&task_id)
        .map(|t| i64::from(t.done))
        .unwrap_or(1)
}

extern "C" fn rt_thread_free(task_id: i64) {
    let ctx = current_ctx();
    let handle = {
        let mut st = ctx.inner.lock().unwrap();
        st.tasks.remove(&task_id).and_then(|mut t| t.handle.take())
    };
    if let Some(h) = handle {
        let _ = h.join();
    }
}

// === Host Runtime Builtins (FS, HTTP/HTTPS, WS, SQLite, Time, Storage, Env) ===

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

extern "C" fn rt_net_http_put(url_ptr: i64, body_ptr: i64, ct_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    let ct = unsafe { read_ia_str(ct_ptr) };
    match http_request_simple("PUT", &url, Some(&body), Some(&ct)) {
        Ok(resp) => alloc_ia_tagged_1(0, alloc_ia_str(&resp)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_net_http_patch(url_ptr: i64, body_ptr: i64, ct_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    let ct = unsafe { read_ia_str(ct_ptr) };
    match http_request_simple("PATCH", &url, Some(&body), Some(&ct)) {
        Ok(resp) => alloc_ia_tagged_1(0, alloc_ia_str(&resp)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_net_http_delete(url_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    match http_request_simple("DELETE", &url, None, None) {
        Ok(resp) => alloc_ia_tagged_1(0, alloc_ia_str(&resp)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_net_http_request(
    method_ptr: i64,
    url_ptr: i64,
    headers_ptr: i64,
    body_ptr: i64,
) -> i64 {
    let method = unsafe { read_ia_str(method_ptr) };
    let url = unsafe { read_ia_str(url_ptr) };
    let headers = unsafe { read_ia_str(headers_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    let body_opt = if body.is_empty() { None } else { Some(body.as_str()) };
    match http_request_full(&method, &url, &headers, body_opt, None) {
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

extern "C" fn rt_http_req_query(req: i64) -> i64 {
    alloc_ia_str(&http_req_field_shared(req, 3))
}

extern "C" fn rt_http_req_header(req: i64, name_ptr: i64) -> i64 {
    let name = unsafe { read_ia_str(name_ptr) };
    match http_req_header_shared(req, &name) {
        Some(v) => alloc_ia_tagged_1(0, alloc_ia_str(&v)),
        None => alloc_ia_none(),
    }
}

extern "C" fn rt_http_req_query_param(req: i64, key_ptr: i64) -> i64 {
    let key = unsafe { read_ia_str(key_ptr) };
    match http_req_query_param_shared(req, &key) {
        Some(v) => alloc_ia_tagged_1(0, alloc_ia_str(&v)),
        None => alloc_ia_none(),
    }
}

extern "C" fn rt_http_respond(req: i64, status: i64, ct_ptr: i64, body_ptr: i64) -> i64 {
    let ct = unsafe { read_ia_str(ct_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    match http_respond_shared(req, status, &ct, &body) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_http_respond_headers(req: i64, status: i64, hdr_ptr: i64, body_ptr: i64) -> i64 {
    let hdr = unsafe { read_ia_str(hdr_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    match http_respond_headers_shared(req, status, &hdr, &body) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_http_close(srv: i64) -> i64 {
    http_close_shared(srv);
    0
}

extern "C" fn rt_ws_connect(url_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    match ws_connect_shared(&url) {
        Ok(id) => alloc_ia_tagged_1(0, id),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_ws_send(ws: i64, msg_ptr: i64) -> i64 {
    let msg = unsafe { read_ia_str(msg_ptr) };
    match ws_send_shared(ws, &msg) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_ws_recv(ws: i64) -> i64 {
    match ws_recv_shared(ws) {
        Ok(msg) => alloc_ia_tagged_1(0, alloc_ia_str(&msg)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_ws_close(ws: i64) -> i64 {
    ws_close_shared(ws);
    0
}

extern "C" fn rt_http_upgrade_ws(req: i64) -> i64 {
    match http_upgrade_ws_shared(req) {
        Ok(id) => alloc_ia_tagged_1(0, id),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_db_open(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match db_open_shared(&path) {
        Ok(id) => alloc_ia_tagged_1(0, id),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_db_exec(db: i64, sql_ptr: i64) -> i64 {
    let sql = unsafe { read_ia_str(sql_ptr) };
    match db_exec_shared(db, &sql, &[]) {
        Ok(n) => alloc_ia_tagged_1(0, n),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_db_exec_params(db: i64, sql_ptr: i64, params_ptr: i64) -> i64 {
    let sql = unsafe { read_ia_str(sql_ptr) };
    let params = unsafe { read_ia_str_list(params_ptr) };
    match db_exec_shared(db, &sql, &params) {
        Ok(n) => alloc_ia_tagged_1(0, n),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_db_query(db: i64, sql_ptr: i64) -> i64 {
    let sql = unsafe { read_ia_str(sql_ptr) };
    match db_query_shared(db, &sql, &[]) {
        Ok(json) => alloc_ia_tagged_1(0, alloc_ia_str(&json)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_db_query_params(db: i64, sql_ptr: i64, params_ptr: i64) -> i64 {
    let sql = unsafe { read_ia_str(sql_ptr) };
    let params = unsafe { read_ia_str_list(params_ptr) };
    match db_query_shared(db, &sql, &params) {
        Ok(json) => alloc_ia_tagged_1(0, alloc_ia_str(&json)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_db_close(db: i64) -> i64 {
    db_close_shared(db);
    0
}

extern "C" fn rt_storage_set(k_ptr: i64, v_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(k_ptr) };
    let v = unsafe { read_ia_str(v_ptr) };
    current_ctx().inner.lock().unwrap().storage.insert(k, v);
    0
}

extern "C" fn rt_storage_get(k_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(k_ptr) };
    let found = current_ctx().inner.lock().unwrap().storage.get(&k).cloned();
    match found {
        Some(v) => alloc_ia_tagged_1(0, alloc_ia_str(&v)),
        None => alloc_ia_none(),
    }
}

extern "C" fn rt_storage_remove(k_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(k_ptr) };
    current_ctx().inner.lock().unwrap().storage.remove(&k);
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

extern "C" fn rt_time_local_offset_min() -> i64 {
    time_local_offset_min_shared()
}

extern "C" fn rt_sleep_ms(ms: i64) -> i64 {
    if ms > 0 {
        std::thread::sleep(Duration::from_millis(ms as u64));
    }
    0
}

extern "C" fn rt_math_sin(x: f64) -> f64 { x.sin() }
extern "C" fn rt_math_cos(x: f64) -> f64 { x.cos() }
extern "C" fn rt_math_tan(x: f64) -> f64 { x.tan() }
extern "C" fn rt_math_pow(a: f64, b: f64) -> f64 { a.powf(b) }
extern "C" fn rt_math_log(x: f64) -> f64 { x.ln() }
extern "C" fn rt_math_exp(x: f64) -> f64 { x.exp() }

extern "C" fn rt_gzip_compress(str_ptr: i64) -> i64 {
    let s = unsafe { read_ia_str(str_ptr) };
    match gzip_compress_bytes(s.as_bytes()) {
        Ok(bytes) => {
            let dptr = rt_alloc(bytes.len().max(1) as i64);
            unsafe {
                if !bytes.is_empty() {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), dptr as *mut u8, bytes.len());
                }
                let bptr = rt_alloc(16);
                let raw = bptr as *mut u8;
                std::ptr::copy_nonoverlapping(&dptr.to_le_bytes()[0], raw, 8);
                std::ptr::copy_nonoverlapping(&(bytes.len() as i64).to_le_bytes()[0], raw.add(8), 8);
                alloc_ia_tagged_1(0, bptr)
            }
        }
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_gzip_decompress(buf_ptr: i64) -> i64 {
    if buf_ptr == 0 {
        return alloc_ia_tagged_1(1, alloc_ia_str("null buffer"));
    }
    let slice = unsafe {
        let raw = buf_ptr as *const u8;
        let dptr = *(raw as *const i64) as *const u8;
        let len = (*(raw.add(8) as *const i64)).max(0) as usize;
        if dptr.is_null() || len == 0 { &[][..] } else { std::slice::from_raw_parts(dptr, len) }
    };
    match gzip_decompress_bytes(slice) {
        Ok(s) => alloc_ia_tagged_1(0, alloc_ia_str(&s)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_stdin_read_line() -> i64 {
    match stdin_read_line_shared() {
        Ok(s) => alloc_ia_tagged_1(0, alloc_ia_str(&s)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_cmd_run(prog_ptr: i64, args_ptr: i64) -> i64 {
    let prog = unsafe { read_ia_str(prog_ptr) };
    let args = unsafe { read_ia_str_list(args_ptr) };
    match cmd_run_shared(&prog, &args) {
        Ok((code, out_s, err_s)) => {
            let tup = rt_alloc(24);
            let out_p = alloc_ia_str(&out_s);
            let err_p = alloc_ia_str(&err_s);
            unsafe {
                let raw = tup as *mut u8;
                std::ptr::copy_nonoverlapping(&code.to_le_bytes()[0], raw, 8);
                std::ptr::copy_nonoverlapping(&out_p.to_le_bytes()[0], raw.add(8), 8);
                std::ptr::copy_nonoverlapping(&err_p.to_le_bytes()[0], raw.add(16), 8);
            }
            alloc_ia_tagged_1(0, tup)
        }
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_fs_mkdir(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match std::fs::create_dir_all(&path) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

extern "C" fn rt_fs_walk_dir(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match fs_walk_dir_sorted(&path) {
        Ok(paths) => alloc_ia_tagged_1(0, alloc_ia_str_list(&paths)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

extern "C" fn rt_fs_is_dir(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    i64::from(std::path::Path::new(&path).is_dir())
}

extern "C" fn rt_http_try_accept(srv: i64) -> i64 {
    match net_tls_ws::http_try_accept_shared(srv) {
        Some(rid) => alloc_ia_tagged_1(0, rid),
        None => alloc_ia_none(),
    }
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
    jit_builder.symbol("ia_rt_trace_push", rt_trace_push as *const u8);
    jit_builder.symbol("ia_rt_trace_pop", rt_trace_pop as *const u8);
    jit_builder.symbol("ia_rt_chan_new", rt_chan_new as *const u8);
    jit_builder.symbol("ia_rt_chan_send", rt_chan_send as *const u8);
    jit_builder.symbol("ia_rt_chan_send_f64", rt_chan_send_f64 as *const u8);
    jit_builder.symbol("ia_rt_chan_recv", rt_chan_recv as *const u8);
    jit_builder.symbol("ia_rt_chan_try_recv", rt_chan_try_recv as *const u8);
    jit_builder.symbol("ia_rt_chan_len", rt_chan_len as *const u8);
    jit_builder.symbol("ia_rt_chan_close", rt_chan_close as *const u8);
    jit_builder.symbol("ia_rt_chan_is_closed", rt_chan_is_closed as *const u8);
    jit_builder.symbol("ia_rt_chan_free", rt_chan_free as *const u8);
    jit_builder.symbol("ia_rt_thread_spawn", rt_thread_spawn as *const u8);
    jit_builder.symbol("ia_rt_thread_join", rt_thread_join as *const u8);
    jit_builder.symbol("ia_rt_thread_join_f64", rt_thread_join_f64 as *const u8);
    jit_builder.symbol("ia_rt_thread_is_done", rt_thread_is_done as *const u8);
    jit_builder.symbol("ia_rt_thread_free", rt_thread_free as *const u8);
    jit_builder.symbol("ia_rt_f64_to_str", rt_f64_to_str as *const u8);
    jit_builder.symbol("ia_rt_fs_read", rt_fs_read as *const u8);
    jit_builder.symbol("ia_rt_fs_write", rt_fs_write as *const u8);
    jit_builder.symbol("ia_rt_fs_exists", rt_fs_exists as *const u8);
    jit_builder.symbol("ia_rt_fs_remove", rt_fs_remove as *const u8);
    jit_builder.symbol("ia_rt_fs_list_dir", rt_fs_list_dir as *const u8);
    jit_builder.symbol("ia_rt_net_http_get", rt_net_http_get as *const u8);
    jit_builder.symbol("ia_rt_net_http_post", rt_net_http_post as *const u8);
    jit_builder.symbol("ia_rt_net_http_put", rt_net_http_put as *const u8);
    jit_builder.symbol("ia_rt_net_http_patch", rt_net_http_patch as *const u8);
    jit_builder.symbol("ia_rt_net_http_delete", rt_net_http_delete as *const u8);
    jit_builder.symbol("ia_rt_net_http_request", rt_net_http_request as *const u8);
    jit_builder.symbol("ia_rt_http_listen", rt_http_listen as *const u8);
    jit_builder.symbol("ia_rt_http_local_port", rt_http_local_port as *const u8);
    jit_builder.symbol("ia_rt_http_accept", rt_http_accept as *const u8);
    jit_builder.symbol("ia_rt_http_req_method", rt_http_req_method as *const u8);
    jit_builder.symbol("ia_rt_http_req_path", rt_http_req_path as *const u8);
    jit_builder.symbol("ia_rt_http_req_body", rt_http_req_body as *const u8);
    jit_builder.symbol("ia_rt_http_req_header", rt_http_req_header as *const u8);
    jit_builder.symbol("ia_rt_http_req_query", rt_http_req_query as *const u8);
    jit_builder.symbol("ia_rt_http_req_query_param", rt_http_req_query_param as *const u8);
    jit_builder.symbol("ia_rt_http_respond", rt_http_respond as *const u8);
    jit_builder.symbol("ia_rt_http_respond_headers", rt_http_respond_headers as *const u8);
    jit_builder.symbol("ia_rt_http_close", rt_http_close as *const u8);
    jit_builder.symbol("ia_rt_ws_connect", rt_ws_connect as *const u8);
    jit_builder.symbol("ia_rt_ws_send", rt_ws_send as *const u8);
    jit_builder.symbol("ia_rt_ws_recv", rt_ws_recv as *const u8);
    jit_builder.symbol("ia_rt_ws_close", rt_ws_close as *const u8);
    jit_builder.symbol("ia_rt_http_upgrade_ws", rt_http_upgrade_ws as *const u8);
    jit_builder.symbol("ia_rt_db_open", rt_db_open as *const u8);
    jit_builder.symbol("ia_rt_db_exec", rt_db_exec as *const u8);
    jit_builder.symbol("ia_rt_db_exec_params", rt_db_exec_params as *const u8);
    jit_builder.symbol("ia_rt_db_query", rt_db_query as *const u8);
    jit_builder.symbol("ia_rt_db_query_params", rt_db_query_params as *const u8);
    jit_builder.symbol("ia_rt_db_close", rt_db_close as *const u8);
    jit_builder.symbol("ia_rt_storage_set", rt_storage_set as *const u8);
    jit_builder.symbol("ia_rt_storage_get", rt_storage_get as *const u8);
    jit_builder.symbol("ia_rt_storage_remove", rt_storage_remove as *const u8);
    jit_builder.symbol("ia_rt_env_get", rt_env_get as *const u8);
    jit_builder.symbol("ia_rt_args_len", rt_args_len as *const u8);
    jit_builder.symbol("ia_rt_args_get", rt_args_get as *const u8);
    jit_builder.symbol("ia_rt_clock_ms", rt_clock_ms as *const u8);
    jit_builder.symbol("ia_rt_time_local_offset_min", rt_time_local_offset_min as *const u8);
    jit_builder.symbol("ia_rt_sleep_ms", rt_sleep_ms as *const u8);
    jit_builder.symbol("ia_rt_math_sin", rt_math_sin as *const u8);
    jit_builder.symbol("ia_rt_math_cos", rt_math_cos as *const u8);
    jit_builder.symbol("ia_rt_math_tan", rt_math_tan as *const u8);
    jit_builder.symbol("ia_rt_math_pow", rt_math_pow as *const u8);
    jit_builder.symbol("ia_rt_math_log", rt_math_log as *const u8);
    jit_builder.symbol("ia_rt_math_exp", rt_math_exp as *const u8);
    jit_builder.symbol("ia_rt_gzip_compress", rt_gzip_compress as *const u8);
    jit_builder.symbol("ia_rt_gzip_decompress", rt_gzip_decompress as *const u8);
    jit_builder.symbol("ia_rt_stdin_read_line", rt_stdin_read_line as *const u8);
    jit_builder.symbol("ia_rt_cmd_run", rt_cmd_run as *const u8);
    jit_builder.symbol("ia_rt_fs_mkdir", rt_fs_mkdir as *const u8);
    jit_builder.symbol("ia_rt_fs_walk_dir", rt_fs_walk_dir as *const u8);
    jit_builder.symbol("ia_rt_fs_is_dir", rt_fs_is_dir as *const u8);
    jit_builder.symbol("ia_rt_http_try_accept", rt_http_try_accept as *const u8);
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
    let full = TRACE_STACK.with(|s| format_trap_with_trace(&msg, &s.borrow()));
    let ctx = current_ctx();
    let mut st = ctx.inner.lock().unwrap();
    if st.trap.is_none() {
        st.trap = Some(full);
    }
}

extern "C" fn rt_is_trapped() -> i64 {
    let ctx = current_ctx();
    i64::from(ctx.inner.lock().unwrap().trap.is_some())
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

fn finish_jit_run(shared: &Arc<SharedJitCtx>) -> NativeRunResult {
    // Wait for any unjoined background OS threads before freeing JIT memory/code!
    let handles: Vec<JoinHandle<()>> = {
        let mut st = shared.inner.lock().unwrap();
        st.tasks
            .values_mut()
            .filter_map(|t| t.handle.take())
            .collect()
    };
    for h in handles {
        let _ = h.join();
    }
    JIT_CTX.with(|c| *c.borrow_mut() = None);
    TRACE_STACK.with(|s| s.borrow_mut().clear());

    let mut st = shared.inner.lock().unwrap();
    let res = NativeRunResult {
        stdout: std::mem::take(&mut st.stdout),
        trap: st.trap.take(),
    };
    st.free_all();
    st.channels.clear();
    st.tasks.clear();
    st.live_allocs = 0;
    st.live_bytes = 0;
    res
}

/// Compile `ir_module` to native machine code in memory via Cranelift JIT
/// and execute the exported zero-argument function `entry_name`.
pub fn run_jit(ir_module: &IrModule, entry_name: &str) -> Result<NativeRunResult, String> {
    let jit_builder = create_jit_builder()?;

    let mut module = JITModule::new(jit_builder);
    let (fn_ids, _) = compile_into_module(&mut module, ir_module, true)?;
    module.finalize_definitions().map_err(|e| e.to_string())?;

    let fn_table_ptrs: Vec<usize> = ir_module
        .fn_table
        .iter()
        .map(|fid| module.get_finalized_function(fn_ids[fid.0 as usize]) as usize)
        .collect();

    let target_ir = ir_module
        .functions
        .iter()
        .find(|f| f.name == entry_name)
        .ok_or_else(|| format!("entry function `{entry_name}` not found"))?;
    let func_id = fn_ids[target_ir.id.0 as usize];
    let code_ptr = module.get_finalized_function(func_id);

    let shared = SharedJitCtx::new(fn_table_ptrs);
    JIT_CTX.with(|c| *c.borrow_mut() = Some(Arc::clone(&shared)));
    TRACE_STACK.with(|s| s.borrow_mut().clear());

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

    Ok(finish_jit_run(&shared))
}

/// Compile `ir_module` ONCE via Cranelift JIT and execute each zero-argument entry function in `entries`.
pub fn run_jit_batch(
    ir_module: &IrModule,
    entries: &[String],
) -> Result<Vec<NativeRunResult>, String> {
    let jit_builder = create_jit_builder()?;

    let mut module = JITModule::new(jit_builder);
    let (fn_ids, _) = compile_into_module(&mut module, ir_module, true)?;
    module.finalize_definitions().map_err(|e| e.to_string())?;

    let fn_table_ptrs: Vec<usize> = ir_module
        .fn_table
        .iter()
        .map(|fid| module.get_finalized_function(fn_ids[fid.0 as usize]) as usize)
        .collect();

    let mut results = Vec::with_capacity(entries.len());
    for entry_name in entries {
        let target_ir = ir_module
            .functions
            .iter()
            .find(|f| f.name == *entry_name)
            .ok_or_else(|| format!("entry function `{entry_name}` not found"))?;
        let func_id = fn_ids[target_ir.id.0 as usize];
        let code_ptr = module.get_finalized_function(func_id);

        let shared = SharedJitCtx::new(fn_table_ptrs.clone());
        JIT_CTX.with(|c| *c.borrow_mut() = Some(Arc::clone(&shared)));
        TRACE_STACK.with(|s| s.borrow_mut().clear());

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
        results.push(finish_jit_run(&shared));
    }

    Ok(results)
}

/// Compile `ir_module` into a standalone native object file (`.o` ELF/Mach-O/COFF).
pub fn compile_object(ir_module: &IrModule) -> Result<Vec<u8>, String> {
    compile_object_for_target(ir_module, None, "", false)
}

/// Compile `ir_module` into a native object file for an optional cross-target triple
/// (e.g. `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`),
/// optionally emitting DWARF v4 debug sections (`.debug_info`/`.debug_line`/`.debug_abbrev`).
pub fn compile_object_for_target(
    ir_module: &IrModule,
    target_triple: Option<&str>,
    source_file: &str,
    debug_info: bool,
) -> Result<Vec<u8>, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("is_pic", "true")
        .map_err(|e| e.to_string())?;
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| e.to_string())?;

    let isa_builder = if let Some(triple_str) = target_triple {
        let triple = target_lexicon::Triple::from_str(triple_str)
            .map_err(|e| format!("invalid target triple `{triple_str}`: {e}"))?;
        cranelift_codegen::isa::lookup(triple)
            .map_err(|e| format!("unsupported Cranelift target `{triple_str}`: {e}"))?
    } else {
        cranelift_native::builder().map_err(|e| e.to_string())?
    };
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
    let (user_fn_ids, fn_line_rows) = compile_into_module(&mut module, ir_module, false)?;
    let mut product = module.finish();

    if debug_info {
        let mut fn_symbols = Vec::new();
        for (i, func) in ir_module.functions.iter().enumerate() {
            let fid = user_fn_ids[func.id.0 as usize];
            let sym_id = product.function_symbol(fid);
            let code_size = product.object.symbol(sym_id).size.max(1) as u32;
            let rows = fn_line_rows.get(i).cloned().unwrap_or_default();
            fn_symbols.push((
                func.name.clone(),
                sym_id,
                func.source_line as u32,
                func.source_col as u32,
                code_size,
                rows,
            ));
        }
        debug_dwarf::emit_dwarf_sections(&mut product.object, ir_module, source_file, &fn_symbols)?;
    }

    product.emit().map_err(|e| e.to_string())
}

const IA_RT_ENTRY_C: &str = r#"
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#include <stdio.h>
#endif
extern void ia_rt_set_args(int argc, char** argv);
extern void ia_user_main(void);
int main(int argc, char** argv) {
    ia_rt_set_args(argc, argv);
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    ia_user_main();
    return 0;
}
"#;

pub fn find_ia_rt_native_lib() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let names = ["ia_rt_native.lib", "libia_rt_native.a"];
    #[cfg(not(windows))]
    let names = ["libia_rt_native.a"];

    if let Some(p) = std::env::var_os("IA_RT_NATIVE_LIB") {
        let pb = std::path::PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(std::path::Path::to_path_buf);
        for _ in 0..7 {
            if let Some(dir) = cur {
                for name in &names {
                    let cand = dir.join(name);
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
                for sub in ["release", "debug"] {
                    for name in &names {
                        let cand = dir.join(sub).join(name);
                        if cand.is_file() {
                            return Some(cand);
                        }
                    }
                }
                cur = dir.parent().map(std::path::Path::to_path_buf);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let mut cur = Some(cwd);
        for _ in 0..5 {
            if let Some(dir) = cur {
                for rel in ["target/release", "target/debug"] {
                    for name in &names {
                        let cand = dir.join(rel).join(name);
                        if cand.is_file() {
                            return std::fs::canonicalize(&cand).ok().or(Some(cand));
                        }
                    }
                }
                cur = dir.parent().map(std::path::Path::to_path_buf);
            }
        }
    }
    None
}

/// Link a compiled Cranelift object file with the full `ia_rt_native` static library
/// (when available) or the embedded C runtime shim into a standalone native executable.
pub fn link_native_executable(
    obj_bytes: &[u8],
    out_path: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    use std::process::Command;
    use std::sync::atomic::AtomicU64;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let rt_staticlib = find_ia_rt_native_lib();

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
        let c_src = if rt_staticlib.is_some() {
            IA_RT_ENTRY_C
        } else {
            NATIVE_RUNTIME_SHIM_C
        };
        std::fs::write(&shim_path, c_src)
            .map_err(|e| format!("error writing runtime shim: {e}"))?;

        let cleanup = || {
            let _ = std::fs::remove_file(&obj_path);
            let _ = std::fs::remove_file(&shim_path);
            let _ = std::fs::remove_file(&shim_obj);
        };

        if rt_staticlib.is_none() {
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
        }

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
            let cl_cmd = if let Some(ref lib_path) = rt_staticlib {
                format!(
                    "cl /nologo /O2 /MD /Fo:\"{}\" /Fe:\"{}\" \"{}\" \"{}\" \"{}\" /link ws2_32.lib bcrypt.lib userenv.lib ntdll.lib advapi32.lib kernel32.lib crypt32.lib secur32.lib ncrypt.lib shell32.lib ole32.lib synchronization.lib",
                    shim_obj.display(),
                    out_abs.display(),
                    obj_path.display(),
                    shim_path.display(),
                    lib_path.display(),
                )
            } else {
                format!(
                    "cl /nologo /O2 /Fo:\"{}\" /Fe:\"{}\" \"{}\" \"{}\"",
                    shim_obj.display(),
                    out_abs.display(),
                    obj_path.display(),
                    shim_path.display(),
                )
            };
            let bat_content = format!(
                "@echo off\r\ncall \"{}\" >NUL 2>&1\r\n{cl_cmd}\r\n",
                vcvars.display(),
            );
            std::fs::write(&bat_path, bat_content)
                .map_err(|e| format!("error writing linker script: {e}"))?;
            Command::new("cmd").arg("/C").arg(&bat_path).output()
        } else {
            let mut cmd = Command::new("cl");
            cmd.arg("/nologo").arg("/O2");
            if rt_staticlib.is_some() {
                cmd.arg("/MD");
            }
            cmd.arg(format!("/Fo:{}", shim_obj.display()))
                .arg(format!("/Fe:{}", out_abs.display()))
                .arg(&obj_path)
                .arg(&shim_path);
            if let Some(ref lib_path) = rt_staticlib {
                cmd.arg(lib_path).args([
                    "/link",
                    "ws2_32.lib",
                    "bcrypt.lib",
                    "userenv.lib",
                    "ntdll.lib",
                    "advapi32.lib",
                    "kernel32.lib",
                    "crypt32.lib",
                    "secur32.lib",
                    "ncrypt.lib",
                    "shell32.lib",
                    "ole32.lib",
                    "synchronization.lib",
                ]);
            }
            cmd.output()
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
        let c_src = if rt_staticlib.is_some() {
            IA_RT_ENTRY_C
        } else {
            NATIVE_RUNTIME_SHIM_C
        };
        std::fs::write(&shim_path, c_src)
            .map_err(|e| format!("error writing runtime shim: {e}"))?;

        let mut cmd = Command::new("cc");
        cmd.arg(&obj_path).arg(&shim_path);
        if let Some(ref lib_path) = rt_staticlib {
            cmd.arg(lib_path);
            #[cfg(target_os = "macos")]
            cmd.args([
                "-lpthread",
                "-lm",
                "-liconv",
                "-framework",
                "Security",
                "-framework",
                "CoreFoundation",
            ]);
            #[cfg(not(target_os = "macos"))]
            cmd.args(["-lpthread", "-ldl", "-lm"]);
        } else {
            cmd.args(["-lm", "-lpthread"]);
        }
        let status = cmd.arg("-o").arg(out_path).status();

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
    trace_push: FuncId,
    trace_pop: FuncId,
    chan_new: FuncId,
    chan_send: FuncId,
    chan_send_f64: FuncId,
    chan_recv: FuncId,
    chan_try_recv: FuncId,
    chan_len: FuncId,
    chan_close: FuncId,
    chan_is_closed: FuncId,
    chan_free: FuncId,
    thread_spawn: FuncId,
    thread_join: FuncId,
    thread_join_f64: FuncId,
    thread_is_done: FuncId,
    thread_free: FuncId,
    f64_to_str: FuncId,
    fs_read: FuncId,
    fs_write: FuncId,
    fs_exists: FuncId,
    fs_remove: FuncId,
    fs_list_dir: FuncId,
    net_http_get: FuncId,
    net_http_post: FuncId,
    net_http_put: FuncId,
    net_http_patch: FuncId,
    net_http_delete: FuncId,
    net_http_request: FuncId,
    http_listen: FuncId,
    http_local_port: FuncId,
    http_accept: FuncId,
    http_req_method: FuncId,
    http_req_path: FuncId,
    http_req_body: FuncId,
    http_req_header: FuncId,
    http_req_query: FuncId,
    http_req_query_param: FuncId,
    http_respond: FuncId,
    http_respond_headers: FuncId,
    http_close: FuncId,
    ws_connect: FuncId,
    ws_send: FuncId,
    ws_recv: FuncId,
    ws_close: FuncId,
    http_upgrade_ws: FuncId,
    db_open: FuncId,
    db_exec: FuncId,
    db_exec_params: FuncId,
    db_query: FuncId,
    db_query_params: FuncId,
    db_close: FuncId,
    storage_set: FuncId,
    storage_get: FuncId,
    storage_remove: FuncId,
    env_get: FuncId,
    args_len: FuncId,
    args_get: FuncId,
    clock_ms: FuncId,
    time_local_offset_min: FuncId,
    sleep_ms: FuncId,
    math_sin: FuncId,
    math_cos: FuncId,
    math_tan: FuncId,
    math_pow: FuncId,
    math_log: FuncId,
    math_exp: FuncId,
    gzip_compress: FuncId,
    gzip_decompress: FuncId,
    stdin_read_line: FuncId,
    cmd_run: FuncId,
    fs_mkdir: FuncId,
    fs_walk_dir: FuncId,
    fs_is_dir: FuncId,
    http_try_accept: FuncId,
}

type CompiledModuleResult = (Vec<FuncId>, Vec<Vec<(u32, u32)>>);

fn compile_into_module<M: Module>(
    module: &mut M,
    ir_module: &IrModule,
    jit_mode: bool,
) -> Result<CompiledModuleResult, String> {
    let target_config = module.target_config();
    let ptr_ty = target_config.pointer_type();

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
        memcpy: declare_rt(module, "ia_rt_memcpy", &[types::I64, types::I64, types::I64], &[])?,
        trace_push: declare_rt(module, "ia_rt_trace_push", &[types::I64], &[])?,
        trace_pop: declare_rt(module, "ia_rt_trace_pop", &[], &[])?,
        chan_new: declare_rt(module, "ia_rt_chan_new", &[], &[types::I64])?,
        chan_send: declare_rt(module, "ia_rt_chan_send", &[types::I64, types::I64], &[types::I64])?,
        chan_send_f64: declare_rt(module, "ia_rt_chan_send_f64", &[types::I64, types::F64], &[types::I64])?,
        chan_recv: declare_rt(module, "ia_rt_chan_recv", &[types::I64], &[types::I64])?,
        chan_try_recv: declare_rt(module, "ia_rt_chan_try_recv", &[types::I64], &[types::I64])?,
        chan_len: declare_rt(module, "ia_rt_chan_len", &[types::I64], &[types::I64])?,
        chan_close: declare_rt(module, "ia_rt_chan_close", &[types::I64], &[])?,
        chan_is_closed: declare_rt(module, "ia_rt_chan_is_closed", &[types::I64], &[types::I64])?,
        chan_free: declare_rt(module, "ia_rt_chan_free", &[types::I64], &[])?,
        thread_spawn: declare_rt(module, "ia_rt_thread_spawn", &[types::I64, types::I64, types::I64], &[types::I64])?,
        thread_join: declare_rt(module, "ia_rt_thread_join", &[types::I64], &[types::I64])?,
        thread_join_f64: declare_rt(module, "ia_rt_thread_join_f64", &[types::I64], &[types::F64])?,
        thread_is_done: declare_rt(module, "ia_rt_thread_is_done", &[types::I64], &[types::I64])?,
        thread_free: declare_rt(module, "ia_rt_thread_free", &[types::I64], &[])?,
        f64_to_str: declare_rt(module, "ia_rt_f64_to_str", &[types::F64], &[types::I64])?,
        fs_read: declare_rt(module, "ia_rt_fs_read", &[types::I64], &[types::I64])?,
        fs_write: declare_rt(module, "ia_rt_fs_write", &[types::I64, types::I64], &[types::I64])?,
        fs_exists: declare_rt(module, "ia_rt_fs_exists", &[types::I64], &[types::I64])?,
        fs_remove: declare_rt(module, "ia_rt_fs_remove", &[types::I64], &[types::I64])?,
        fs_list_dir: declare_rt(module, "ia_rt_fs_list_dir", &[types::I64], &[types::I64])?,
        net_http_get: declare_rt(module, "ia_rt_net_http_get", &[types::I64], &[types::I64])?,
        net_http_post: declare_rt(module, "ia_rt_net_http_post", &[types::I64, types::I64, types::I64], &[types::I64])?,
        net_http_put: declare_rt(module, "ia_rt_net_http_put", &[types::I64, types::I64, types::I64], &[types::I64])?,
        net_http_patch: declare_rt(module, "ia_rt_net_http_patch", &[types::I64, types::I64, types::I64], &[types::I64])?,
        net_http_delete: declare_rt(module, "ia_rt_net_http_delete", &[types::I64], &[types::I64])?,
        net_http_request: declare_rt(module, "ia_rt_net_http_request", &[types::I64, types::I64, types::I64, types::I64], &[types::I64])?,
        http_listen: declare_rt(module, "ia_rt_http_listen", &[types::I64], &[types::I64])?,
        http_local_port: declare_rt(module, "ia_rt_http_local_port", &[types::I64], &[types::I64])?,
        http_accept: declare_rt(module, "ia_rt_http_accept", &[types::I64], &[types::I64])?,
        http_req_method: declare_rt(module, "ia_rt_http_req_method", &[types::I64], &[types::I64])?,
        http_req_path: declare_rt(module, "ia_rt_http_req_path", &[types::I64], &[types::I64])?,
        http_req_body: declare_rt(module, "ia_rt_http_req_body", &[types::I64], &[types::I64])?,
        http_req_header: declare_rt(module, "ia_rt_http_req_header", &[types::I64, types::I64], &[types::I64])?,
        http_req_query: declare_rt(module, "ia_rt_http_req_query", &[types::I64], &[types::I64])?,
        http_req_query_param: declare_rt(module, "ia_rt_http_req_query_param", &[types::I64, types::I64], &[types::I64])?,
        http_respond: declare_rt(module, "ia_rt_http_respond", &[types::I64, types::I64, types::I64, types::I64], &[types::I64])?,
        http_respond_headers: declare_rt(module, "ia_rt_http_respond_headers", &[types::I64, types::I64, types::I64, types::I64], &[types::I64])?,
        http_close: declare_rt(module, "ia_rt_http_close", &[types::I64], &[types::I64])?,
        ws_connect: declare_rt(module, "ia_rt_ws_connect", &[types::I64], &[types::I64])?,
        ws_send: declare_rt(module, "ia_rt_ws_send", &[types::I64, types::I64], &[types::I64])?,
        ws_recv: declare_rt(module, "ia_rt_ws_recv", &[types::I64], &[types::I64])?,
        ws_close: declare_rt(module, "ia_rt_ws_close", &[types::I64], &[types::I64])?,
        http_upgrade_ws: declare_rt(module, "ia_rt_http_upgrade_ws", &[types::I64], &[types::I64])?,
        db_open: declare_rt(module, "ia_rt_db_open", &[types::I64], &[types::I64])?,
        db_exec: declare_rt(module, "ia_rt_db_exec", &[types::I64, types::I64], &[types::I64])?,
        db_exec_params: declare_rt(module, "ia_rt_db_exec_params", &[types::I64, types::I64, types::I64], &[types::I64])?,
        db_query: declare_rt(module, "ia_rt_db_query", &[types::I64, types::I64], &[types::I64])?,
        db_query_params: declare_rt(module, "ia_rt_db_query_params", &[types::I64, types::I64, types::I64], &[types::I64])?,
        db_close: declare_rt(module, "ia_rt_db_close", &[types::I64], &[types::I64])?,
        storage_set: declare_rt(module, "ia_rt_storage_set", &[types::I64, types::I64], &[types::I64])?,
        storage_get: declare_rt(module, "ia_rt_storage_get", &[types::I64], &[types::I64])?,
        storage_remove: declare_rt(module, "ia_rt_storage_remove", &[types::I64], &[types::I64])?,
        env_get: declare_rt(module, "ia_rt_env_get", &[types::I64], &[types::I64])?,
        args_len: declare_rt(module, "ia_rt_args_len", &[], &[types::I64])?,
        args_get: declare_rt(module, "ia_rt_args_get", &[types::I64], &[types::I64])?,
        clock_ms: declare_rt(module, "ia_rt_clock_ms", &[], &[types::I64])?,
        time_local_offset_min: declare_rt(module, "ia_rt_time_local_offset_min", &[], &[types::I64])?,
        sleep_ms: declare_rt(module, "ia_rt_sleep_ms", &[types::I64], &[types::I64])?,
        math_sin: declare_rt(module, "ia_rt_math_sin", &[types::F64], &[types::F64])?,
        math_cos: declare_rt(module, "ia_rt_math_cos", &[types::F64], &[types::F64])?,
        math_tan: declare_rt(module, "ia_rt_math_tan", &[types::F64], &[types::F64])?,
        math_pow: declare_rt(module, "ia_rt_math_pow", &[types::F64, types::F64], &[types::F64])?,
        math_log: declare_rt(module, "ia_rt_math_log", &[types::F64], &[types::F64])?,
        math_exp: declare_rt(module, "ia_rt_math_exp", &[types::F64], &[types::F64])?,
        gzip_compress: declare_rt(module, "ia_rt_gzip_compress", &[types::I64], &[types::I64])?,
        gzip_decompress: declare_rt(module, "ia_rt_gzip_decompress", &[types::I64], &[types::I64])?,
        stdin_read_line: declare_rt(module, "ia_rt_stdin_read_line", &[], &[types::I64])?,
        cmd_run: declare_rt(module, "ia_rt_cmd_run", &[types::I64, types::I64], &[types::I64])?,
        fs_mkdir: declare_rt(module, "ia_rt_fs_mkdir", &[types::I64], &[types::I64])?,
        fs_walk_dir: declare_rt(module, "ia_rt_fs_walk_dir", &[types::I64], &[types::I64])?,
        fs_is_dir: declare_rt(module, "ia_rt_fs_is_dir", &[types::I64], &[types::I64])?,
        http_try_accept: declare_rt(module, "ia_rt_http_try_accept", &[types::I64], &[types::I64])?,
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
    let mut fn_line_rows: Vec<Vec<(u32, u32)>> = Vec::with_capacity(ir_module.functions.len());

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

        // Allocate stack slots from escape analysis
        let mut stack_slots = Vec::with_capacity(func.stack_slots.len());
        for &sz in &func.stack_slots {
            let aligned = (sz.max(8) + 7) & !7;
            let slot = builder.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                aligned,
                3,
            ));
            stack_slots.push(slot);
        }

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
            stack_slots,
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
        let mut rows: Vec<(u32, u32)> = Vec::new();
        if let Some(cc) = ctx.compiled_code() {
            for sl in cc.buffer.get_srclocs_sorted() {
                if sl.loc.is_abs() {
                    let abs_loc = sl.loc.as_abs();
                    let ln = abs_loc.bits();
                    if !abs_loc.is_default() && ln > 0 && rows.last().is_none_or(|&(_, prev)| prev != ln) {
                        rows.push((sl.start, ln));
                    }
                }
            }
        }
        fn_line_rows.push(rows);
        module.clear_context(&mut ctx);
    }

    // 5. In AOT mode, emit `ia_aot_dispatch_closure(fn_idx, env_ptr, ret_kind) -> i64`
    if !jit_mode {
        let mut sig = module.make_signature();
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I64));
        let disp_fid = module
            .declare_function("ia_aot_dispatch_closure", Linkage::Export, &sig)
            .map_err(|e| e.to_string())?;
        ctx.func.signature = sig;
        let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fn_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);
        let fn_idx_v = builder.block_params(entry)[0];
        let env_v = builder.block_params(entry)[1];
        for (tidx, &fid) in ir_module.fn_table.iter().enumerate() {
            let ir_fn = &ir_module.functions[fid.0 as usize];
            if ir_fn.params.len() != 1 || ir_fn.params[0].ty != IrType::I64 {
                continue;
            }
            let hit = builder.create_block();
            let next = builder.create_block();
            let cond = builder.ins().icmp_imm_s(IntCC::Equal, fn_idx_v, tidx as i64);
            builder.ins().brif(cond, hit, &[], next, &[]);
            builder.switch_to_block(hit);
            builder.seal_block(hit);
            let fref = module.declare_func_in_func(user_fn_ids[fid.0 as usize], builder.func);
            let call = builder.ins().call(fref, &[env_v]);
            let res_bits = match ir_fn.ret_ty {
                IrType::Void => builder.ins().iconst(types::I64, 0),
                IrType::I64 => builder.inst_results(call)[0],
                IrType::F64 => {
                    let fv = builder.inst_results(call)[0];
                    builder
                        .ins()
                        .bitcast(types::I64, MemFlagsData::new(), fv)
                }
            };
            builder.ins().return_(&[res_bits]);
            builder.switch_to_block(next);
            builder.seal_block(next);
        }
        let z = builder.ins().iconst(types::I64, 0);
        builder.ins().return_(&[z]);
        builder.finalize(target_config);
        module
            .define_function(disp_fid, &mut ctx)
            .map_err(|e| format!("Cranelift error in `ia_aot_dispatch_closure`: {e:?}"))?;
        module.clear_context(&mut ctx);
    }

    Ok((user_fn_ids, fn_line_rows))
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
    stack_slots: Vec<StackSlot>,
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
            IrStmt::StoreI32 { ptr, offset, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder
                        .ins()
                        .istore32(MemFlagsData::new(), v, p, *offset);
                }
            }
            IrStmt::StoreI16 { ptr, offset, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder
                        .ins()
                        .istore16(MemFlagsData::new(), v, p, *offset);
                }
            }
            IrStmt::StoreF32 { ptr, offset, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    let f32v = self.builder.ins().fdemote(types::F32, v);
                    self.builder
                        .ins()
                        .store(MemFlagsData::new(), f32v, p, *offset);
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
            IrStmt::SourceLine(line) => {
                self.builder
                    .set_srcloc(cranelift_codegen::ir::SourceLoc::new(*line));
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
            IrExpr::StackAddr(slot_idx) => {
                let slot = self.stack_slots[*slot_idx as usize];
                self.builder.ins().stack_addr(self.ptr_ty, slot, 0)
            }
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
                    self.builder.ins().load(types::I64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadF64(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder.ins().load(types::F64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadI32(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder.ins().sload32(MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadU32(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder.ins().uload32(MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadI16(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder.ins().sload16(types::I64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadU16(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder.ins().uload16(types::I64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadI8(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder.ins().sload8(types::I64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadF32(off) => {
                    let p = self.compile_expr(&args[0]);
                    let f32v = self.builder.ins().load(types::F32, MemFlagsData::new(), p, *off);
                    self.builder.ins().fpromote(types::F64, f32v)
                }
                BuiltinOp::LoadU8 => {
                    let p = self.compile_expr(&args[0]);
                    self.builder.ins().uload8(types::I64, MemFlagsData::new(), p, 0)
                }
                BuiltinOp::StrEq => {
                    let a = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.str_eq, &[a, b])[0]
                }
                BuiltinOp::StrLen => {
                    let p = self.compile_expr(&args[0]);
                    self.builder.ins().load(types::I64, MemFlagsData::new(), p, 0)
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
                BuiltinOp::TracePush => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.trace_push, &[p]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::TracePop => {
                    self.call_rt(self.rt.trace_pop, &[]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::ChanNew => self.call_rt(self.rt.chan_new, &[])[0],
                BuiltinOp::ChanSend => {
                    let c = self.compile_expr(&args[0]);
                    let v = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.chan_send, &[c, v])[0]
                }
                BuiltinOp::ChanSendF64 => {
                    let c = self.compile_expr(&args[0]);
                    let v = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.chan_send_f64, &[c, v])[0]
                }
                BuiltinOp::ChanRecv | BuiltinOp::ChanRecvF64 => {
                    let c = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.chan_recv, &[c])[0]
                }
                BuiltinOp::ChanTryRecv | BuiltinOp::ChanTryRecvF64 => {
                    let c = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.chan_try_recv, &[c])[0]
                }
                BuiltinOp::ChanLen => {
                    let c = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.chan_len, &[c])[0]
                }
                BuiltinOp::ChanClose => {
                    let c = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.chan_close, &[c]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::ChanIsClosed => {
                    let c = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.chan_is_closed, &[c])[0]
                }
                BuiltinOp::ChanFree => {
                    let c = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.chan_free, &[c]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::ThreadSpawn => {
                    let fp = self.compile_expr(&args[0]);
                    let rk = self.compile_expr(&args[1]);
                    let fe = self.compile_expr(&args[2]);
                    self.call_rt(self.rt.thread_spawn, &[fp, rk, fe])[0]
                }
                BuiltinOp::ThreadJoin => {
                    let t = self.compile_expr(&args[0]);
                    let v = self.call_rt(self.rt.thread_join, &[t])[0];
                    self.emit_jit_unwind_check();
                    v
                }
                BuiltinOp::ThreadJoinF64 => {
                    let t = self.compile_expr(&args[0]);
                    let v = self.call_rt(self.rt.thread_join_f64, &[t])[0];
                    self.emit_jit_unwind_check();
                    v
                }
                BuiltinOp::ThreadIsDone => {
                    let t = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.thread_is_done, &[t])[0]
                }
                BuiltinOp::ThreadFree => {
                    let t = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.thread_free, &[t]);
                    self.builder.ins().iconst(types::I64, 0)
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
                BuiltinOp::NetHttpPut => {
                    let u = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    let c = self.compile_expr(&args[2]);
                    self.call_rt(self.rt.net_http_put, &[u, b, c])[0]
                }
                BuiltinOp::NetHttpPatch => {
                    let u = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    let c = self.compile_expr(&args[2]);
                    self.call_rt(self.rt.net_http_patch, &[u, b, c])[0]
                }
                BuiltinOp::NetHttpDelete => {
                    let u = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.net_http_delete, &[u])[0]
                }
                BuiltinOp::NetHttpRequest => {
                    let m = self.compile_expr(&args[0]);
                    let u = self.compile_expr(&args[1]);
                    let h = self.compile_expr(&args[2]);
                    let b = self.compile_expr(&args[3]);
                    self.call_rt(self.rt.net_http_request, &[m, u, h, b])[0]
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
                BuiltinOp::HttpReqHeader => {
                    let r = self.compile_expr(&args[0]);
                    let n = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.http_req_header, &[r, n])[0]
                }
                BuiltinOp::HttpReqQuery => {
                    let r = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_req_query, &[r])[0]
                }
                BuiltinOp::HttpReqQueryParam => {
                    let r = self.compile_expr(&args[0]);
                    let k = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.http_req_query_param, &[r, k])[0]
                }
                BuiltinOp::HttpRespond => {
                    let r = self.compile_expr(&args[0]);
                    let st = self.compile_expr(&args[1]);
                    let ct = self.compile_expr(&args[2]);
                    let b = self.compile_expr(&args[3]);
                    self.call_rt(self.rt.http_respond, &[r, st, ct, b])[0]
                }
                BuiltinOp::HttpRespondHeaders => {
                    let r = self.compile_expr(&args[0]);
                    let st = self.compile_expr(&args[1]);
                    let h = self.compile_expr(&args[2]);
                    let b = self.compile_expr(&args[3]);
                    self.call_rt(self.rt.http_respond_headers, &[r, st, h, b])[0]
                }
                BuiltinOp::HttpClose => {
                    let s = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_close, &[s])[0]
                }
                BuiltinOp::WsConnect => {
                    let u = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.ws_connect, &[u])[0]
                }
                BuiltinOp::WsSend => {
                    let w = self.compile_expr(&args[0]);
                    let m = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.ws_send, &[w, m])[0]
                }
                BuiltinOp::WsRecv => {
                    let w = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.ws_recv, &[w])[0]
                }
                BuiltinOp::WsClose => {
                    let w = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.ws_close, &[w])[0]
                }
                BuiltinOp::HttpUpgradeWs => {
                    let r = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_upgrade_ws, &[r])[0]
                }
                BuiltinOp::DbOpen => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.db_open, &[p])[0]
                }
                BuiltinOp::DbExec => {
                    let d = self.compile_expr(&args[0]);
                    let s = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.db_exec, &[d, s])[0]
                }
                BuiltinOp::DbExecParams => {
                    let d = self.compile_expr(&args[0]);
                    let s = self.compile_expr(&args[1]);
                    let p = self.compile_expr(&args[2]);
                    self.call_rt(self.rt.db_exec_params, &[d, s, p])[0]
                }
                BuiltinOp::DbQuery => {
                    let d = self.compile_expr(&args[0]);
                    let s = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.db_query, &[d, s])[0]
                }
                BuiltinOp::DbQueryParams => {
                    let d = self.compile_expr(&args[0]);
                    let s = self.compile_expr(&args[1]);
                    let p = self.compile_expr(&args[2]);
                    self.call_rt(self.rt.db_query_params, &[d, s, p])[0]
                }
                BuiltinOp::DbClose => {
                    let d = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.db_close, &[d])[0]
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
                BuiltinOp::TimeLocalOffsetMin => {
                    self.call_rt(self.rt.time_local_offset_min, &[])[0]
                }
                BuiltinOp::SleepMs => {
                    let ms = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.sleep_ms, &[ms])[0]
                }
                BuiltinOp::MathAbs => {
                    let v = self.compile_expr(&args[0]);
                    self.builder.ins().fabs(v)
                }
                BuiltinOp::MathSqrt => {
                    let v = self.compile_expr(&args[0]);
                    self.builder.ins().sqrt(v)
                }
                BuiltinOp::MathFloor => {
                    let v = self.compile_expr(&args[0]);
                    self.builder.ins().floor(v)
                }
                BuiltinOp::MathCeil => {
                    let v = self.compile_expr(&args[0]);
                    self.builder.ins().ceil(v)
                }
                BuiltinOp::MathSin => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.math_sin, &[v])[0]
                }
                BuiltinOp::MathCos => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.math_cos, &[v])[0]
                }
                BuiltinOp::MathTan => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.math_tan, &[v])[0]
                }
                BuiltinOp::MathPow => {
                    let a = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.math_pow, &[a, b])[0]
                }
                BuiltinOp::MathLog => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.math_log, &[v])[0]
                }
                BuiltinOp::MathExp => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.math_exp, &[v])[0]
                }
                BuiltinOp::GzipCompress => {
                    let s = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.gzip_compress, &[s])[0]
                }
                BuiltinOp::GzipDecompress => {
                    let b = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.gzip_decompress, &[b])[0]
                }
                BuiltinOp::StdinReadLine => self.call_rt(self.rt.stdin_read_line, &[])[0],
                BuiltinOp::CmdRun => {
                    let p = self.compile_expr(&args[0]);
                    let a = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.cmd_run, &[p, a])[0]
                }
                BuiltinOp::FsMkdir => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.fs_mkdir, &[p])[0]
                }
                BuiltinOp::FsWalkDir => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.fs_walk_dir, &[p])[0]
                }
                BuiltinOp::FsIsDir => {
                    let p = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.fs_is_dir, &[p])[0]
                }
                BuiltinOp::HttpTryAccept => {
                    let srv = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.http_try_accept, &[srv])[0]
                }
            },
        }
    }
}
