//! Full-feature Native AOT Static Runtime (`libia_rt_native.a` / `ia_rt_native.lib`)
//! linked with Cranelift `.o` files to produce standalone native executables supporting
//! 100% of IA v0.5 features: `rustls` HTTPS, RFC 6455 WebSockets, bundled `rusqlite` SQLite,
//! `flate2` gzip, OS threads & condvar channels, subprocesses, FS walk/mkdir, HTTP server/client.

#[path = "../../ia-codegen-cranelift/src/db_sqlite.rs"]
mod db_sqlite;
#[path = "../../ia-codegen-cranelift/src/net_tls_ws.rs"]
mod net_tls_ws;

use db_sqlite::{db_close_shared, db_exec_shared, db_open_shared, db_query_shared};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use net_tls_ws::{
    http_accept_shared, http_close_shared, http_get_simple, http_listen_shared,
    http_local_port_shared, http_req_field_shared, http_req_header_shared,
    http_req_query_param_shared, http_request_full, http_request_simple,
    http_respond_headers_shared, http_respond_shared, http_try_accept_shared,
    http_upgrade_ws_shared, ws_close_shared, ws_connect_shared, ws_recv_shared, ws_send_shared,
};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, c_char};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(not(test))]
unsafe extern "C" {
    fn ia_aot_dispatch_closure(fn_idx: i64, env_ptr: i64, ret_kind: i64) -> i64;
}

#[cfg(test)]
#[unsafe(no_mangle)]
unsafe extern "C" fn ia_aot_dispatch_closure(_fn_idx: i64, _env_ptr: i64, _ret_kind: i64) -> i64 {
    0
}

thread_local! {
    static TRACE_STACK: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct RtChannel {
    queue: VecDeque<i64>,
    closed: bool,
}

struct RtTask {
    done: bool,
    result_bits: i64,
    handle: Option<JoinHandle<()>>,
}

struct RtGlobals {
    allocs: Mutex<HashMap<i64, usize>>,
    live_allocs: AtomicI64,
    live_bytes: AtomicI64,
    next_handle: AtomicI64,
    channels: Mutex<HashMap<i64, RtChannel>>,
    chan_cv: Condvar,
    tasks: Mutex<HashMap<i64, RtTask>>,
    active_threads: AtomicUsize,
    storage: Mutex<HashMap<String, String>>,
    args: Mutex<Vec<String>>,
}

fn globals() -> &'static RtGlobals {
    static G: OnceLock<RtGlobals> = OnceLock::new();
    G.get_or_init(|| RtGlobals {
        allocs: Mutex::new(HashMap::new()),
        live_allocs: AtomicI64::new(0),
        live_bytes: AtomicI64::new(0),
        next_handle: AtomicI64::new(1),
        channels: Mutex::new(HashMap::new()),
        chan_cv: Condvar::new(),
        tasks: Mutex::new(HashMap::new()),
        active_threads: AtomicUsize::new(0),
        storage: Mutex::new(HashMap::new()),
        args: Mutex::new(Vec::new()),
    })
}

unsafe fn read_ia_str(ptr: i64) -> String {
    if ptr == 0 {
        return String::new();
    }
    let raw = ptr as *const u8;
    let len = unsafe { std::ptr::read_unaligned(raw as *const i64) };
    if len <= 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(raw.add(8), len as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

unsafe fn read_ia_bytes(ptr: i64) -> Vec<u8> {
    if ptr == 0 {
        return Vec::new();
    }
    let raw = ptr as *const u8;
    let len = unsafe { std::ptr::read_unaligned(raw as *const i64) };
    if len <= 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(raw.add(8), len as usize).to_vec() }
}

unsafe fn read_ia_str_list(ptr: i64) -> Vec<String> {
    if ptr == 0 {
        return Vec::new();
    }
    let hdr = ptr as *const u8;
    let len = unsafe { std::ptr::read_unaligned(hdr as *const i64) };
    let data_ptr = unsafe { std::ptr::read_unaligned(hdr.add(16) as *const i64) };
    if len <= 0 || data_ptr == 0 {
        return Vec::new();
    }
    let data = data_ptr as *const u8;
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..(len as usize) {
        let sp = unsafe { std::ptr::read_unaligned(data.add(i * 8) as *const i64) };
        out.push(unsafe { read_ia_str(sp) });
    }
    out
}

fn alloc_ia_str(s: &str) -> i64 {
    let b = s.as_bytes();
    let ptr = ia_rt_alloc((8 + b.len()) as i64);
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
    let ptr = ia_rt_alloc(16);
    unsafe {
        let raw = ptr as *mut u8;
        std::ptr::copy_nonoverlapping(&tag.to_le_bytes()[0], raw, 8);
        std::ptr::copy_nonoverlapping(&val.to_le_bytes()[0], raw.add(8), 8);
    }
    ptr
}

fn alloc_ia_none() -> i64 {
    let ptr = ia_rt_alloc(8);
    unsafe {
        std::ptr::copy_nonoverlapping(&1i64.to_le_bytes()[0], ptr as *mut u8, 8);
    }
    ptr
}

fn alloc_ia_str_list(items: &[String]) -> i64 {
    let cap = items.len().max(4);
    let hdr = ia_rt_alloc(24);
    let data = ia_rt_alloc((cap * 8) as i64);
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

fn format_f64_canonical(v: f64) -> String {
    if v.fract() == 0.0 && v.is_finite() {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

/// Record CLI `argc`/`argv` from the C entrypoint before calling `ia_user_main`.
///
/// # Safety
/// `argv` must either be null or point to at least `argc` valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ia_rt_set_args(argc: i32, argv: *const *const c_char) {
    let mut list = Vec::new();
    if argc > 0 && !argv.is_null() {
        for i in 0..(argc as usize) {
            let p = unsafe { *argv.add(i) };
            if !p.is_null() {
                let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
                list.push(s);
            }
        }
    }
    *globals().args.lock().unwrap() = list;
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_alloc(size: i64) -> i64 {
    let sz = usize::try_from(size.max(8)).unwrap_or(8);
    let align = 16usize;
    let layout = std::alloc::Layout::from_size_align(sz, align)
        .unwrap_or_else(|_| std::alloc::Layout::from_size_align(8, 8).unwrap());
    let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
    if ptr.is_null() {
        std::alloc::handle_alloc_error(layout);
    }
    let addr = ptr as i64;
    let g = globals();
    g.allocs.lock().unwrap().insert(addr, sz);
    g.live_allocs.fetch_add(1, Ordering::Relaxed);
    g.live_bytes.fetch_add(sz as i64, Ordering::Relaxed);
    addr
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_free(ptr: i64) {
    if ptr == 0 {
        return;
    }
    let g = globals();
    if let Some(sz) = g.allocs.lock().unwrap().remove(&ptr) {
        g.live_allocs.fetch_sub(1, Ordering::Relaxed);
        g.live_bytes.fetch_sub(sz as i64, Ordering::Relaxed);
        let layout = std::alloc::Layout::from_size_align(sz, 16)
            .unwrap_or_else(|_| std::alloc::Layout::from_size_align(8, 8).unwrap());
        unsafe { std::alloc::dealloc(ptr as *mut u8, layout) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_is_live(ptr: i64) -> i64 {
    if ptr == 0 {
        return 0;
    }
    i64::from(globals().allocs.lock().unwrap().contains_key(&ptr))
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_live_allocs() -> i64 {
    globals().live_allocs.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_live_bytes() -> i64 {
    globals().live_bytes.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_str_eq(a: i64, b: i64) -> i64 {
    if a == b {
        return 1;
    }
    if a == 0 || b == 0 {
        return 0;
    }
    unsafe {
        let pa = a as *const u8;
        let pb = b as *const u8;
        let la = std::ptr::read_unaligned(pa as *const i64) as usize;
        let lb = std::ptr::read_unaligned(pb as *const i64) as usize;
        if la != lb {
            return 0;
        }
        let sa = std::slice::from_raw_parts(pa.add(8), la);
        let sb = std::slice::from_raw_parts(pb.add(8), lb);
        i64::from(sa == sb)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_memcpy(dst: i64, src: i64, len: i64) {
    if len <= 0 || dst == 0 || src == 0 {
        return;
    }
    unsafe {
        std::ptr::copy(src as *const u8, dst as *mut u8, len as usize);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_trace_push(label_ptr: i64) {
    let label = unsafe { read_ia_str(label_ptr) };
    TRACE_STACK.with(|s| {
        let mut v = s.borrow_mut();
        if v.len() < 128 {
            v.push(label);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_trace_pop() {
    TRACE_STACK.with(|s| {
        s.borrow_mut().pop();
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_trap(msg_ptr: i64) {
    let msg = unsafe { read_ia_str(msg_ptr) };
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(stderr, "ia runtime trap: {msg}");
    TRACE_STACK.with(|s| {
        let frames = s.borrow();
        if !frames.is_empty() {
            let _ = writeln!(stderr, "stack backtrace:");
            for (n, f) in frames.iter().rev().enumerate() {
                let _ = writeln!(stderr, "  {n}: {f}");
            }
        }
    });
    let _ = stderr.flush();
    std::process::exit(1);
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_is_trapped() -> i64 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_print_i64(v: i64) {
    print!("{v}");
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_print_u64(v: i64) {
    print!("{}", v as u64);
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_print_f64(v: f64) {
    print!("{}", format_f64_canonical(v));
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_print_bool(v: i64) {
    print!("{}", if v != 0 { "true" } else { "false" });
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_print_str(ptr: i64) {
    if ptr == 0 {
        return;
    }
    let b = unsafe { read_ia_bytes(ptr) };
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(&b);
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_print_newline() {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_f64_to_str(v: f64) -> i64 {
    alloc_ia_str(&format_f64_canonical(v))
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_new() -> i64 {
    let g = globals();
    let id = g.next_handle.fetch_add(1, Ordering::Relaxed);
    g.channels.lock().unwrap().insert(
        id,
        RtChannel {
            queue: VecDeque::new(),
            closed: false,
        },
    );
    id
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_send(ch: i64, val: i64) -> i64 {
    let g = globals();
    let mut map = g.channels.lock().unwrap();
    if let Some(c) = map.get_mut(&ch) {
        if c.closed {
            return 0;
        }
        c.queue.push_back(val);
        g.chan_cv.notify_all();
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_send_f64(ch: i64, val: f64) -> i64 {
    ia_rt_chan_send(ch, val.to_bits() as i64)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_recv(ch: i64) -> i64 {
    let g = globals();
    let mut map = g.channels.lock().unwrap();
    loop {
        if let Some(c) = map.get_mut(&ch) {
            if let Some(val) = c.queue.pop_front() {
                drop(map);
                return alloc_ia_tagged_1(0, val);
            }
            if c.closed || g.active_threads.load(Ordering::SeqCst) == 0 {
                drop(map);
                return alloc_ia_none();
            }
            map = g.chan_cv.wait(map).unwrap();
        } else {
            drop(map);
            return alloc_ia_none();
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_try_recv(ch: i64) -> i64 {
    let popped = {
        let mut map = globals().channels.lock().unwrap();
        map.get_mut(&ch).and_then(|c| c.queue.pop_front())
    };
    match popped {
        Some(v) => alloc_ia_tagged_1(0, v),
        None => alloc_ia_none(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_len(ch: i64) -> i64 {
    globals()
        .channels
        .lock()
        .unwrap()
        .get(&ch)
        .map(|c| c.queue.len() as i64)
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_close(ch: i64) {
    let g = globals();
    let mut map = g.channels.lock().unwrap();
    if let Some(c) = map.get_mut(&ch) {
        c.closed = true;
    }
    g.chan_cv.notify_all();
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_is_closed(ch: i64) -> i64 {
    globals()
        .channels
        .lock()
        .unwrap()
        .get(&ch)
        .map(|c| i64::from(c.closed))
        .unwrap_or(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_chan_free(ch: i64) {
    globals().channels.lock().unwrap().remove(&ch);
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_thread_spawn(env_ptr: i64, ret_kind: i64, free_env: i64) -> i64 {
    let g = globals();
    let fn_idx = if env_ptr != 0 {
        unsafe { std::ptr::read_unaligned(env_ptr as *const i64) }
    } else {
        -1
    };
    let task_id = g.next_handle.fetch_add(1, Ordering::Relaxed);
    g.tasks.lock().unwrap().insert(
        task_id,
        RtTask {
            done: false,
            result_bits: 0,
            handle: None,
        },
    );
    g.active_threads.fetch_add(1, Ordering::SeqCst);
    let handle = std::thread::spawn(move || {
        TRACE_STACK.with(|s| s.borrow_mut().clear());
        let result_bits = unsafe { ia_aot_dispatch_closure(fn_idx, env_ptr, ret_kind) };
        if free_env != 0 {
            ia_rt_free(env_ptr);
        }
        let g = globals();
        if let Some(t) = g.tasks.lock().unwrap().get_mut(&task_id) {
            t.done = true;
            t.result_bits = result_bits;
        }
        g.active_threads.fetch_sub(1, Ordering::SeqCst);
        g.chan_cv.notify_all();
    });
    if let Some(t) = g.tasks.lock().unwrap().get_mut(&task_id) {
        t.handle = Some(handle);
    }
    task_id
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_thread_join(task_id: i64) -> i64 {
    let handle = {
        let mut tasks = globals().tasks.lock().unwrap();
        tasks.get_mut(&task_id).and_then(|t| t.handle.take())
    };
    if let Some(h) = handle {
        let _ = h.join();
    }
    globals()
        .tasks
        .lock()
        .unwrap()
        .get(&task_id)
        .map(|t| t.result_bits)
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_thread_join_f64(task_id: i64) -> f64 {
    f64::from_bits(ia_rt_thread_join(task_id) as u64)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_thread_is_done(task_id: i64) -> i64 {
    globals()
        .tasks
        .lock()
        .unwrap()
        .get(&task_id)
        .map(|t| i64::from(t.done))
        .unwrap_or(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_thread_free(task_id: i64) {
    let handle = globals()
        .tasks
        .lock()
        .unwrap()
        .remove(&task_id)
        .and_then(|t| t.handle);
    if let Some(h) = handle {
        let _ = h.join();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_fs_read(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match std::fs::read_to_string(&path) {
        Ok(s) => alloc_ia_tagged_1(0, alloc_ia_str(&s)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_fs_write(path_ptr: i64, content_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    let content = unsafe { read_ia_bytes(content_ptr) };
    match std::fs::write(&path, &content) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_fs_exists(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    i64::from(std::path::Path::new(&path).exists())
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_fs_remove(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match std::fs::remove_file(&path) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_fs_list_dir(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match std::fs::read_dir(&path) {
        Ok(rd) => {
            let mut names = Vec::new();
            for entry in rd.flatten() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
            names.sort();
            alloc_ia_tagged_1(0, alloc_ia_str_list(&names))
        }
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_fs_mkdir(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match std::fs::create_dir_all(&path) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_fs_walk_dir(path_ptr: i64) -> i64 {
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
    let path = unsafe { read_ia_str(path_ptr) };
    let root = std::path::Path::new(&path);
    if !root.exists() {
        return alloc_ia_tagged_1(1, alloc_ia_str(&format!("path does not exist: {path}")));
    }
    let mut out = Vec::new();
    match walk(root, &mut out) {
        Ok(()) => {
            out.sort();
            alloc_ia_tagged_1(0, alloc_ia_str_list(&out))
        }
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_fs_is_dir(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    i64::from(std::path::Path::new(&path).is_dir())
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_net_http_get(url_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    match http_get_simple(&url) {
        Ok(body) => alloc_ia_tagged_1(0, alloc_ia_str(&body)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_net_http_post(url_ptr: i64, body_ptr: i64, ct_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    let ct = unsafe { read_ia_str(ct_ptr) };
    match http_request_simple("POST", &url, Some(&body), Some(&ct)) {
        Ok(resp) => alloc_ia_tagged_1(0, alloc_ia_str(&resp)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_net_http_put(url_ptr: i64, body_ptr: i64, ct_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    let ct = unsafe { read_ia_str(ct_ptr) };
    match http_request_simple("PUT", &url, Some(&body), Some(&ct)) {
        Ok(resp) => alloc_ia_tagged_1(0, alloc_ia_str(&resp)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_net_http_patch(url_ptr: i64, body_ptr: i64, ct_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    let ct = unsafe { read_ia_str(ct_ptr) };
    match http_request_simple("PATCH", &url, Some(&body), Some(&ct)) {
        Ok(resp) => alloc_ia_tagged_1(0, alloc_ia_str(&resp)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_net_http_delete(url_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    match http_request_simple("DELETE", &url, None, None) {
        Ok(resp) => alloc_ia_tagged_1(0, alloc_ia_str(&resp)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_net_http_request(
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

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_listen(addr_ptr: i64) -> i64 {
    let addr = unsafe { read_ia_str(addr_ptr) };
    match http_listen_shared(&addr) {
        Ok(id) => alloc_ia_tagged_1(0, id),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_local_port(srv: i64) -> i64 {
    http_local_port_shared(srv)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_accept(srv: i64) -> i64 {
    match http_accept_shared(srv) {
        Ok(rid) => alloc_ia_tagged_1(0, rid),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_try_accept(srv: i64) -> i64 {
    match http_try_accept_shared(srv) {
        Some(rid) => alloc_ia_tagged_1(0, rid),
        None => alloc_ia_none(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_req_method(req: i64) -> i64 {
    alloc_ia_str(&http_req_field_shared(req, 0))
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_req_path(req: i64) -> i64 {
    alloc_ia_str(&http_req_field_shared(req, 1))
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_req_body(req: i64) -> i64 {
    alloc_ia_str(&http_req_field_shared(req, 2))
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_req_query(req: i64) -> i64 {
    alloc_ia_str(&http_req_field_shared(req, 3))
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_req_header(req: i64, name_ptr: i64) -> i64 {
    let name = unsafe { read_ia_str(name_ptr) };
    match http_req_header_shared(req, &name) {
        Some(v) => alloc_ia_tagged_1(0, alloc_ia_str(&v)),
        None => alloc_ia_none(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_req_query_param(req: i64, key_ptr: i64) -> i64 {
    let key = unsafe { read_ia_str(key_ptr) };
    match http_req_query_param_shared(req, &key) {
        Some(v) => alloc_ia_tagged_1(0, alloc_ia_str(&v)),
        None => alloc_ia_none(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_respond(req: i64, status: i64, ct_ptr: i64, body_ptr: i64) -> i64 {
    let ct = unsafe { read_ia_str(ct_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    match http_respond_shared(req, status, &ct, &body) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_respond_headers(
    req: i64,
    status: i64,
    hdr_ptr: i64,
    body_ptr: i64,
) -> i64 {
    let hdr = unsafe { read_ia_str(hdr_ptr) };
    let body = unsafe { read_ia_str(body_ptr) };
    match http_respond_headers_shared(req, status, &hdr, &body) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_close(srv: i64) -> i64 {
    http_close_shared(srv);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_ws_connect(url_ptr: i64) -> i64 {
    let url = unsafe { read_ia_str(url_ptr) };
    match ws_connect_shared(&url) {
        Ok(id) => alloc_ia_tagged_1(0, id),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_ws_send(ws: i64, msg_ptr: i64) -> i64 {
    let msg = unsafe { read_ia_str(msg_ptr) };
    match ws_send_shared(ws, &msg) {
        Ok(()) => alloc_ia_tagged_1(0, 0),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_ws_recv(ws: i64) -> i64 {
    match ws_recv_shared(ws) {
        Ok(msg) => alloc_ia_tagged_1(0, alloc_ia_str(&msg)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_ws_close(ws: i64) -> i64 {
    ws_close_shared(ws);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_http_upgrade_ws(req: i64) -> i64 {
    match http_upgrade_ws_shared(req) {
        Ok(id) => alloc_ia_tagged_1(0, id),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_db_open(path_ptr: i64) -> i64 {
    let path = unsafe { read_ia_str(path_ptr) };
    match db_open_shared(&path) {
        Ok(id) => alloc_ia_tagged_1(0, id),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_db_exec(db: i64, sql_ptr: i64) -> i64 {
    let sql = unsafe { read_ia_str(sql_ptr) };
    match db_exec_shared(db, &sql, &[]) {
        Ok(n) => alloc_ia_tagged_1(0, n),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_db_exec_params(db: i64, sql_ptr: i64, params_ptr: i64) -> i64 {
    let sql = unsafe { read_ia_str(sql_ptr) };
    let params = unsafe { read_ia_str_list(params_ptr) };
    match db_exec_shared(db, &sql, &params) {
        Ok(n) => alloc_ia_tagged_1(0, n),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_db_query(db: i64, sql_ptr: i64) -> i64 {
    let sql = unsafe { read_ia_str(sql_ptr) };
    match db_query_shared(db, &sql, &[]) {
        Ok(json) => alloc_ia_tagged_1(0, alloc_ia_str(&json)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_db_query_params(db: i64, sql_ptr: i64, params_ptr: i64) -> i64 {
    let sql = unsafe { read_ia_str(sql_ptr) };
    let params = unsafe { read_ia_str_list(params_ptr) };
    match db_query_shared(db, &sql, &params) {
        Ok(json) => alloc_ia_tagged_1(0, alloc_ia_str(&json)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_db_close(db: i64) -> i64 {
    db_close_shared(db);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_storage_set(key_ptr: i64, val_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(key_ptr) };
    let v = unsafe { read_ia_str(val_ptr) };
    globals().storage.lock().unwrap().insert(k, v);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_storage_get(key_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(key_ptr) };
    let val = globals().storage.lock().unwrap().get(&k).cloned();
    match val {
        Some(v) => alloc_ia_tagged_1(0, alloc_ia_str(&v)),
        None => alloc_ia_none(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_storage_remove(key_ptr: i64) -> i64 {
    let k = unsafe { read_ia_str(key_ptr) };
    globals().storage.lock().unwrap().remove(&k);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_env_get(name_ptr: i64) -> i64 {
    let name = unsafe { read_ia_str(name_ptr) };
    match std::env::var(&name) {
        Ok(v) => alloc_ia_tagged_1(0, alloc_ia_str(&v)),
        Err(_) => alloc_ia_none(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_args_len() -> i64 {
    let g = globals();
    let list = g.args.lock().unwrap();
    if list.is_empty() {
        std::env::args().count() as i64
    } else {
        list.len() as i64
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_args_get(idx: i64) -> i64 {
    if idx < 0 {
        return alloc_ia_none();
    }
    let g = globals();
    let list = g.args.lock().unwrap();
    let item = if list.is_empty() {
        std::env::args().nth(idx as usize)
    } else {
        list.get(idx as usize).cloned()
    };
    match item {
        Some(a) => alloc_ia_tagged_1(0, alloc_ia_str(&a)),
        None => alloc_ia_none(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_clock_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_time_local_offset_min() -> i64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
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
            std_date: SystemTime,
            std_bias: i32,
            dl_name: [u16; 32],
            dl_date: SystemTime,
            dl_bias: i32,
        }
        unsafe extern "system" {
            fn GetTimeZoneInformation(lp: *mut TimeZoneInfo) -> u32;
        }
        let mut tz: TimeZoneInfo = unsafe { std::mem::zeroed() };
        let mode = unsafe { GetTimeZoneInformation(&mut tz) };
        let bias = match mode {
            1 => tz.bias + tz.std_bias,
            2 => tz.bias + tz.dl_bias,
            _ => tz.bias,
        };
        i64::from(-bias)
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
            tm_gmtoff: std::ffi::c_long,
            tm_zone: *const c_char,
        }
        unsafe extern "C" {
            fn time(t: *mut i64) -> i64;
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }
        let mut t = 0i64;
        unsafe { time(&mut t) };
        let mut tm: Tm = unsafe { std::mem::zeroed() };
        let res = unsafe { localtime_r(&t, &mut tm) };
        if res.is_null() {
            0
        } else {
            (tm.tm_gmtoff / 60) as i64
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_sleep_ms(ms: i64) -> i64 {
    if ms > 0 {
        std::thread::sleep(Duration::from_millis(ms as u64));
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_math_sin(x: f64) -> f64 { x.sin() }
#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_math_cos(x: f64) -> f64 { x.cos() }
#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_math_tan(x: f64) -> f64 { x.tan() }
#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_math_pow(a: f64, b: f64) -> f64 { a.powf(b) }
#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_math_log(x: f64) -> f64 { x.ln() }
#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_math_exp(x: f64) -> f64 { x.exp() }

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_gzip_compress(str_ptr: i64) -> i64 {
    let bytes = unsafe { read_ia_bytes(str_ptr) };
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    if let Err(e) = enc.write_all(&bytes) {
        return alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string()));
    }
    match enc.finish() {
        Ok(comp) => {
            let dptr = ia_rt_alloc(comp.len().max(1) as i64);
            unsafe {
                if !comp.is_empty() {
                    std::ptr::copy_nonoverlapping(comp.as_ptr(), dptr as *mut u8, comp.len());
                }
                let bptr = ia_rt_alloc(16);
                let raw = bptr as *mut u8;
                std::ptr::copy_nonoverlapping(&dptr.to_le_bytes()[0], raw, 8);
                std::ptr::copy_nonoverlapping(&(comp.len() as i64).to_le_bytes()[0], raw.add(8), 8);
                alloc_ia_tagged_1(0, bptr)
            }
        }
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_gzip_decompress(buf_ptr: i64) -> i64 {
    if buf_ptr == 0 {
        return alloc_ia_tagged_1(1, alloc_ia_str("null buffer"));
    }
    let slice = unsafe {
        let raw = buf_ptr as *const u8;
        let dptr = std::ptr::read_unaligned(raw as *const i64) as *const u8;
        let len = std::ptr::read_unaligned(raw.add(8) as *const i64).max(0) as usize;
        if dptr.is_null() || len == 0 {
            &[][..]
        } else {
            std::slice::from_raw_parts(dptr, len)
        }
    };
    let mut dec = GzDecoder::new(slice);
    let mut out = String::new();
    match dec.read_to_string(&mut out) {
        Ok(_) => alloc_ia_tagged_1(0, alloc_ia_str(&out)),
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_stdin_read_line() -> i64 {
    let mut line = String::new();
    match std::io::stdin().read_line(&mut line) {
        Ok(0) => alloc_ia_tagged_1(1, alloc_ia_str("eof")),
        Ok(_) => {
            while line.ends_with('\n') || line.ends_with('\r') {
                line.pop();
            }
            alloc_ia_tagged_1(0, alloc_ia_str(&line))
        }
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_rt_cmd_run(prog_ptr: i64, args_ptr: i64) -> i64 {
    let prog = unsafe { read_ia_str(prog_ptr) };
    let args = unsafe { read_ia_str_list(args_ptr) };
    match std::process::Command::new(&prog).args(&args).output() {
        Ok(out) => {
            let code = i64::from(out.status.code().unwrap_or(-1));
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let tup = ia_rt_alloc(24);
            let op = alloc_ia_str(&stdout);
            let ep = alloc_ia_str(&stderr);
            unsafe {
                let raw = tup as *mut u8;
                std::ptr::copy_nonoverlapping(&code.to_le_bytes()[0], raw, 8);
                std::ptr::copy_nonoverlapping(&op.to_le_bytes()[0], raw.add(8), 8);
                std::ptr::copy_nonoverlapping(&ep.to_le_bytes()[0], raw.add(16), 8);
            }
            alloc_ia_tagged_1(0, tup)
        }
        Err(e) => alloc_ia_tagged_1(1, alloc_ia_str(&e.to_string())),
    }
}
