//! Built-in Hot Reload WebAssembly dev server (`ia dev <app.ia>`).
//!
//! Watches a `.ia` file, recompiles it in memory to validated WASM in `<20 ms`,
//! pushes reload events over Server-Sent Events (`/events`), and hosts a live
//! Elm/MVU browser harness that preserves `@hot_reload` `State` across reloads.

use ia_codegen_wasm::compile_wasm;
use ia_diagnostics::{Diagnostic, DiagnosticReport, Severity};
use serde::Serialize;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const IA_RUNTIME_JS: &str = include_str!("../../../web/playground/ia-runtime.js");

const DEV_INDEX_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>IA Dev Server — Hot Reload WASM</title>
  <style>
    :root {
      --bg: #0b1020; --panel: #11182c; --border: #253356; --text: #e6edf8;
      --muted: #8ea0c2; --accent: #7c5cff; --cyan: #22d3ee; --ok: #22c55e; --err: #ef4444;
      --mono: "JetBrains Mono", Consolas, monospace;
    }
    * { box-sizing: border-box; }
    body { margin: 0; background: var(--bg); color: var(--text); font-family: system-ui, sans-serif; }
    .bar {
      display: flex; align-items: center; justify-content: space-between; gap: 12px;
      padding: 12px 20px; background: var(--panel); border-bottom: 1px solid var(--border);
    }
    .pill {
      font-family: var(--mono); font-size: 12px; padding: 4px 10px; border-radius: 999px;
      border: 1px solid var(--border); background: #172038; color: var(--cyan);
    }
    .pill.ok { color: #86efac; border-color: rgba(34,197,94,0.45); background: rgba(34,197,94,0.12); }
    .pill.err { color: #fca5a5; border-color: rgba(239,68,68,0.45); background: rgba(239,68,68,0.14); }
    .grid { display: grid; grid-template-columns: 1.4fr 0.8fr; gap: 20px; max-width: 1120px; margin: 28px auto; padding: 0 20px; }
    @media (max-width: 820px) { .grid { grid-template-columns: 1fr; } }
    .card {
      border: 1px solid var(--border); border-radius: 14px; padding: 22px;
      background: radial-gradient(circle at top right, #182342, #0f162b);
    }
    .ia-card h1 { margin: 0 0 8px; font-size: 24px; }
    .ia-card p { color: var(--muted); line-height: 1.5; }
    .ia-counter { display: flex; align-items: baseline; gap: 14px; margin: 22px 0; }
    .ia-count-value { font-family: var(--mono); font-size: 54px; font-weight: 800; color: var(--cyan); }
    .ia-step-badge { font-size: 13px; padding: 4px 10px; border-radius: 999px; background: rgba(124,92,255,0.22); color: #d8ccff; }
    .ia-actions { display: flex; gap: 10px; margin-top: 12px; flex-wrap: wrap; }
    .ia-actions button {
      padding: 10px 16px; border-radius: 9px; border: 1px solid #354778;
      background: #1d2a4d; color: var(--text); font-weight: 600; cursor: pointer; font-size: 14px;
    }
    .ia-actions button:hover { background: var(--accent); border-color: transparent; }
    .ia-calc { max-width: 340px; margin: 0 auto; background: #0b1124; border: 1px solid #2b3a63; border-radius: 16px; padding: 16px; }
    .ia-calc-screen { background: #060a16; border: 1px solid #223055; border-radius: 12px; padding: 14px 16px; text-align: right; margin-bottom: 14px; }
    .ia-calc-expr { font-family: var(--mono); font-size: 13px; color: var(--muted); min-height: 18px; }
    .ia-calc-display { font-family: var(--mono); font-size: 32px; font-weight: 800; color: var(--text); overflow-wrap: anywhere; margin-top: 4px; }
    .ia-calc-grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 8px; }
    .ia-calc-btn { padding: 13px 8px; font-family: var(--mono); font-size: 15px; font-weight: 700; border-radius: 10px; border: 1px solid #2a3960; background: #17213d; color: var(--text); cursor: pointer; }
    .ia-calc-btn:hover { background: #23335d; border-color: var(--accent); }
    .ia-calc-op { background: rgba(124, 92, 255, 0.2); border-color: rgba(124, 92, 255, 0.45); color: #ddd2ff; }
    .ia-calc-op:hover { background: var(--accent); color: #fff; }
    .ia-calc-eq { background: linear-gradient(135deg, var(--accent), var(--cyan)); border-color: transparent; color: #fff; }
    .ia-calc-util { background: #1c243c; color: #9fb4da; }
    .ia-calc-zero { grid-column: span 2; }
    .ia-calc-hist { margin-top: 12px; border-top: 1px solid #223055; padding-top: 10px; font-family: var(--mono); font-size: 12px; color: var(--muted); }
    .ia-todo, .ia-expense { display: flex; flex-direction: column; gap: 12px; }
    .ia-input-row { display: flex; gap: 8px; flex-wrap: wrap; }
    .ia-input { flex: 1; min-width: 140px; padding: 9px 12px; border-radius: 8px; border: 1px solid #354778; background: #080d1a; color: var(--text); font-size: 13.5px; }
    .ia-input:focus { outline: none; border-color: var(--cyan); }
    .ia-filters { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; }
    .ia-pill { padding: 5px 11px; border-radius: 999px; font-size: 12px; border: 1px solid #354778; background: #141d38; color: var(--muted); cursor: pointer; }
    .ia-pill-active { background: var(--accent); border-color: transparent; color: #fff; }
    .ia-todo-list, .ia-tx-list { display: flex; flex-direction: column; gap: 8px; }
    .ia-todo-item, .ia-tx-row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 9px 12px; border-radius: 9px; background: #131c36; border: 1px solid #243258; }
    .ia-todo-done span { text-decoration: line-through; color: var(--muted); }
    .ia-ttt-status { font-size: 16px; font-weight: 700; color: var(--cyan); margin: 8px 0 12px; }
    .ia-ttt-scores { display: flex; gap: 10px; flex-wrap: wrap; margin-bottom: 12px; font-family: var(--mono); font-size: 12.5px; }
    .ia-ttt-board { display: grid; grid-template-columns: repeat(3, 76px); gap: 8px; margin: 12px 0; }
    .ia-ttt-cell { width: 76px; height: 76px; font-family: var(--mono); font-size: 28px; font-weight: 800; border-radius: 10px; border: 1px solid #354778; background: #141d38; color: var(--text); cursor: pointer; }
    .ia-ttt-x { color: var(--cyan); }
    .ia-ttt-o { color: #c084fc; }
    .ia-expense-summary { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10px; }
    .ia-stat-card { background: #111932; border: 1px solid #26355e; border-radius: 10px; padding: 10px 12px; }
    .ia-stat-label { font-size: 11px; text-transform: uppercase; color: var(--muted); }
    .ia-stat-val { font-family: var(--mono); font-size: 18px; font-weight: 800; margin-top: 4px; }
    .ia-pos { color: var(--ok); }
    .ia-neg { color: #f87171; }
    pre {
      margin: 0; padding: 14px; border-radius: 10px; background: #080d1a;
      border: 1px solid var(--border); font-family: var(--mono); font-size: 12.5px;
      white-space: pre-wrap; word-break: break-word;
    }
    h3 { margin: 0 0 10px; font-size: 12px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); }
    #error-overlay {
      display: none; max-width: 1120px; margin: 16px auto 0; padding: 16px 20px;
      border: 1px solid rgba(239,68,68,0.5); border-radius: 12px; background: rgba(239,68,68,0.1);
    }
  </style>
</head>
<body>
  <header class="bar">
    <strong>ia dev · Hot Reload WebAssembly</strong>
    <div style="display:flex;gap:8px;align-items:center;">
      <span id="latency-pill" class="pill">Connecting...</span>
      <span id="state-pill" class="pill">@hot_reload ready</span>
    </div>
  </header>

  <div id="error-overlay">
    <h3 style="color:#fca5a5;">Compile Diagnostics (previous live State preserved)</h3>
    <pre id="error-json"></pre>
  </div>

  <main class="grid">
    <section class="card">
      <h3>Live Application</h3>
      <div id="app">Loading WASM...</div>
    </section>
    <aside class="card">
      <h3>Preserved @hot_reload State</h3>
      <pre id="state-inspector">{}</pre>
      <h3 style="margin-top:18px;">Hot Reload Log</h3>
      <pre id="reload-log"></pre>
    </aside>
  </main>

  <script type="module">
    import { MvuHost, instantiateIaWasm } from "/ia-runtime.js";

    const latencyPill = document.getElementById("latency-pill");
    const statePill = document.getElementById("state-pill");
    const errorOverlay = document.getElementById("error-overlay");
    const errorJson = document.getElementById("error-json");
    const stateInspector = document.getElementById("state-inspector");
    const reloadLog = document.getElementById("reload-log");
    const appEl = document.getElementById("app");

    const host = new MvuHost(
      appEl,
      (plainState) => {
        stateInspector.textContent = JSON.stringify(plainState, null, 2);
      },
      (errMsg) => {
        errorOverlay.style.display = "block";
        errorJson.textContent = errMsg;
        latencyPill.textContent = "Runtime trap";
        latencyPill.className = "pill err";
        logLine(`runtime trap: ${errMsg}`);
      }
    );

    function logLine(msg) {
      const ts = new Date().toLocaleTimeString();
      reloadLog.textContent = `[${ts}] ${msg}\n` + reloadLog.textContent;
    }

    async function fetchAndReload(info, preserve) {
      try {
        const t0 = performance.now();
        const resp = await fetch(`/app.wasm?v=${info.version}`, { cache: "no-store" });
        if (!resp.ok) return;
        const bytes = new Uint8Array(await resp.arrayBuffer());
        errorOverlay.style.display = "none";

        if (info.has_mvu) {
          const { preservedFields } = await host.load(bytes, preserve);
          const swapMs = (performance.now() - t0).toFixed(2);
          latencyPill.textContent = `v${info.version} · compile ${info.compile_ms.toFixed(2)} ms · swap ${swapMs} ms`;
          latencyPill.className = "pill ok";
          statePill.textContent = preservedFields > 0
            ? `@hot_reload preserved ${preservedFields} field(s)`
            : `@hot_reload active`;
          logLine(`v${info.version} loaded (${bytes.length} B, compile ${info.compile_ms.toFixed(2)} ms, preserved ${preservedFields} field(s))`);
        } else {
          const rt = await instantiateIaWasm(bytes);
          const out = rt.callEntry("main");
          appEl.textContent = "";
          const pre = document.createElement("pre");
          pre.textContent = out.stdout || "(no stdout)";
          appEl.appendChild(pre);
          if (out.trap) {
            errorOverlay.style.display = "block";
            errorJson.textContent = `main() trapped: ${out.trap}`;
            latencyPill.textContent = `v${info.version} · runtime trap`;
            latencyPill.className = "pill err";
            logLine(`v${info.version} main() trapped: ${out.trap}`);
          } else {
            latencyPill.textContent = `v${info.version} · compile ${info.compile_ms.toFixed(2)} ms`;
            latencyPill.className = "pill ok";
            logLine(`v${info.version} ran main() (${bytes.length} B)`);
          }
        }
      } catch (err) {
        const msg = err && err.message ? err.message : String(err);
        errorOverlay.style.display = "block";
        errorJson.textContent = msg;
        latencyPill.textContent = "Reload error";
        latencyPill.className = "pill err";
        logLine(`reload error: ${msg}`);
      }
    }

    async function boot() {
      const st = await (await fetch("/status", { cache: "no-store" })).json();
      if (st.ok) {
        await fetchAndReload(st, false);
      } else {
        errorOverlay.style.display = "block";
        errorJson.textContent = JSON.stringify(st.diagnostics, null, 2);
        latencyPill.textContent = "Compile error";
        latencyPill.className = "pill err";
      }

      const es = new EventSource(`/events?since=${st.version}`);
      es.addEventListener("reload", async (ev) => {
        const info = JSON.parse(ev.data);
        await fetchAndReload(info, true);
      });
      es.addEventListener("error_diag", (ev) => {
        const report = JSON.parse(ev.data);
        errorOverlay.style.display = "block";
        errorJson.textContent = JSON.stringify(report, null, 2);
        latencyPill.textContent = `Compile error (${report.diagnostics.length})`;
        latencyPill.className = "pill err";
        logLine(`compile error (${report.diagnostics.length} diagnostic(s)) — State preserved`);
      });
    }

    boot();
  </script>
</body>
</html>
"#;

#[derive(Debug, Clone, Serialize)]
pub struct BuildSnapshot {
    pub version: u64,
    pub ok: bool,
    pub compile_ms: f64,
    pub wasm_bytes_len: usize,
    pub has_mvu: bool,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(skip)]
    pub wasm_bytes: Vec<u8>,
}

/// Compile a `.ia` source string to validated WASM in memory and measure exact latency.
pub fn compile_in_memory(source: &str, file: &str, version: u64) -> BuildSnapshot {
    let t0 = Instant::now();
    let parsed = ia_parser::parse(source, file);
    let mut diags = parsed.diagnostics;
    let checked = ia_typeck::check(&parsed.program, source, file);
    diags.extend(checked.diagnostics.clone());

    let has_err = diags.iter().any(|d| d.severity == Severity::Error);
    if has_err {
        return BuildSnapshot {
            version,
            ok: false,
            compile_ms: t0.elapsed().as_secs_f64() * 1000.0,
            wasm_bytes_len: 0,
            has_mvu: false,
            diagnostics: diags,
            wasm_bytes: Vec::new(),
        };
    }

    let ir = ia_ir::lower(&parsed.program, &checked);
    match compile_wasm(&ir) {
        Ok(wasm_bytes) => BuildSnapshot {
            version,
            ok: true,
            compile_ms: t0.elapsed().as_secs_f64() * 1000.0,
            wasm_bytes_len: wasm_bytes.len(),
            has_mvu: ir.has_mvu,
            diagnostics: diags,
            wasm_bytes,
        },
        Err(msg) => {
            diags.push(Diagnostic::error(
                "E0500",
                ia_diagnostics::DiagnosticCategory::Codegen,
                file,
                ia_diagnostics::Span::default(),
                msg,
            ));
            BuildSnapshot {
                version,
                ok: false,
                compile_ms: t0.elapsed().as_secs_f64() * 1000.0,
                wasm_bytes_len: 0,
                has_mvu: false,
                diagnostics: diags,
                wasm_bytes: Vec::new(),
            }
        }
    }
}

struct SharedDevState {
    snapshot: Mutex<BuildSnapshot>,
    version_cv: Condvar,
    shutdown: AtomicBool,
}

pub struct DevServerHandle {
    pub addr: SocketAddr,
    shared: Arc<SharedDevState>,
}

impl DevServerHandle {
    #[cfg(test)]
    pub fn stop(&self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.version_cv.notify_all();
    }
}

/// Start the hot-reload dev server in background threads and return its bound address.
pub fn start_dev_server(file: PathBuf, host: &str, port: u16) -> Result<DevServerHandle, String> {
    let initial_source =
        fs::read_to_string(&file).map_err(|e| format!("failed to read `{}`: {e}", file.display()))?;
    let file_str = file.display().to_string();
    let initial_snap = compile_in_memory(&initial_source, &file_str, 1);

    let listener = TcpListener::bind((host, port))
        .map_err(|e| format!("failed to bind {host}:{port}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking failed: {e}"))?;

    let shared = Arc::new(SharedDevState {
        snapshot: Mutex::new(initial_snap),
        version_cv: Condvar::new(),
        shutdown: AtomicBool::new(false),
    });

    // 1. File watcher thread (25ms poll on content string — reliable across Windows/WSL/Linux/macOS)
    let watch_shared = Arc::clone(&shared);
    let watch_path = file.clone();
    thread::spawn(move || {
        let mut last_content = initial_source;
        let path_str = watch_path.display().to_string();
        while !watch_shared.shutdown.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(25));
            if let Ok(content) = fs::read_to_string(&watch_path)
                && content != last_content
            {
                last_content = content;
                let next_ver = {
                    let guard = watch_shared.snapshot.lock().unwrap();
                    guard.version + 1
                };
                let snap = compile_in_memory(&last_content, &path_str, next_ver);
                if snap.ok {
                    eprintln!(
                        "[ia dev] v{} compiled in {:.2} ms ({} bytes WASM)",
                        snap.version, snap.compile_ms, snap.wasm_bytes_len
                    );
                } else {
                    eprintln!(
                        "[ia dev] v{} compile error ({} diagnostic(s)) in {:.2} ms",
                        snap.version,
                        snap.diagnostics.len(),
                        snap.compile_ms
                    );
                }
                {
                    let mut guard = watch_shared.snapshot.lock().unwrap();
                    // Keep previous valid WASM bytes if the new edit has compile errors
                    if !snap.ok && !guard.wasm_bytes.is_empty() {
                        let prev_bytes = guard.wasm_bytes.clone();
                        let mut err_snap = snap;
                        err_snap.wasm_bytes = prev_bytes;
                        *guard = err_snap;
                    } else {
                        *guard = snap;
                    }
                }
                watch_shared.version_cv.notify_all();
            }
        }
    });

    // 2. HTTP / SSE accept loop thread
    let net_shared = Arc::clone(&shared);
    thread::spawn(move || {
        while !net_shared.shutdown.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let conn_shared = Arc::clone(&net_shared);
                    thread::spawn(move || {
                        let _ = handle_connection(stream, conn_shared);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    Ok(DevServerHandle { addr, shared })
}

/// Blocking CLI entrypoint for `ia dev <app.ia>`.
pub fn run_dev_cli(file: &Path, host: &str, port: u16) -> Result<(), String> {
    run_dev_cli_with_open(file, host, port, false)
}

/// Blocking CLI entrypoint for `ia dev` or double-click MVU launch (optionally opening the browser).
pub fn run_dev_cli_with_open(
    file: &Path,
    host: &str,
    port: u16,
    auto_open_browser: bool,
) -> Result<(), String> {
    let handle = start_dev_server(file.to_path_buf(), host, port)?;
    let url = format!("http://{}", handle.addr);
    let snap = handle.shared.snapshot.lock().unwrap().clone();
    println!("IA Hot Reload dev server running at {url}");
    println!("Watching: {}", file.display());
    if snap.ok {
        println!(
            "Initial build: {:.2} ms ({} bytes WASM, mvu={})",
            snap.compile_ms, snap.wasm_bytes_len, snap.has_mvu
        );
    } else {
        println!(
            "Initial build failed with {} diagnostic(s) — waiting for fixes...",
            snap.diagnostics.len()
        );
    }
    if auto_open_browser {
        crate::assoc::open_browser(&url);
    }
    println!("Press Ctrl+C to stop.");

    // Block main thread cleanly until process termination
    while !handle.shared.shutdown.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn handle_connection(mut stream: TcpStream, shared: Arc<SharedDevState>) -> std::io::Result<()> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    // Drain headers
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }

    let raw_path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/");
    let (path, query) = raw_path.split_once('?').unwrap_or((raw_path, ""));

    match path {
        "/" | "/index.html" => {
            write_http_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                DEV_INDEX_HTML.as_bytes(),
                &[],
            )?;
        }
        "/ia-runtime.js" => {
            write_http_response(
                &mut stream,
                "200 OK",
                "application/javascript; charset=utf-8",
                IA_RUNTIME_JS.as_bytes(),
                &[],
            )?;
        }
        "/status" => {
            let snap = shared.snapshot.lock().unwrap().clone();
            let body = serde_json::to_vec(&snap).unwrap();
            write_http_response(&mut stream, "200 OK", "application/json", &body, &[])?;
        }
        "/app.wasm" => {
            let snap = shared.snapshot.lock().unwrap().clone();
            if snap.wasm_bytes.is_empty() {
                write_http_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"no valid wasm build available",
                    &[],
                )?;
            } else {
                let ver_hdr = snap.version.to_string();
                let ms_hdr = format!("{:.2}", snap.compile_ms);
                write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/wasm",
                    &snap.wasm_bytes,
                    &[("X-IA-Version", &ver_hdr), ("X-IA-Compile-Ms", &ms_hdr)],
                )?;
            }
        }
        "/events" => {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
            stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: connected\n\n",
            )?;
            stream.flush()?;

            let since_param: Option<u64> = query.split('&').find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                (k == "since").then(|| v.parse::<u64>().ok()).flatten()
            });
            let mut last_seen =
                since_param.unwrap_or_else(|| shared.snapshot.lock().unwrap().version);
            while !shared.shutdown.load(Ordering::Relaxed) {
                let snap = {
                    let mut guard = shared.snapshot.lock().unwrap();
                    if guard.version != last_seen {
                        last_seen = guard.version;
                        Some(guard.clone())
                    } else {
                        let res = shared
                            .version_cv
                            .wait_timeout(guard, Duration::from_secs(15))
                            .unwrap();
                        guard = res.0;
                        if guard.version == last_seen {
                            None
                        } else {
                            last_seen = guard.version;
                            Some(guard.clone())
                        }
                    }
                };

                if let Some(s) = snap {
                    if s.ok {
                        let payload = serde_json::to_string(&s).unwrap();
                        if write!(stream, "event: reload\ndata: {payload}\n\n").is_err()
                            || stream.flush().is_err()
                        {
                            break;
                        }
                    } else {
                        let report = DiagnosticReport::from_diagnostics(s.diagnostics);
                        let payload = serde_json::to_string(&report).unwrap();
                        if write!(stream, "event: error_diag\ndata: {payload}\n\n").is_err()
                            || stream.flush().is_err()
                        {
                            break;
                        }
                    }
                } else if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err()
                {
                    break;
                }
            }
        }
        _ => {
            write_http_response(&mut stream, "404 Not Found", "text/plain", b"not found", &[])?;
        }
    }

    Ok(())
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn http_get(addr: SocketAddr, path: &str) -> (String, Vec<u8>) {
        let mut s = TcpStream::connect(addr).expect("connect");
        write!(s, "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).unwrap();
        let sep = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("http header sep");
        let head = String::from_utf8_lossy(&buf[..sep]).into_owned();
        let body = buf[sep + 4..].to_vec();
        (head, body)
    }

    #[test]
    fn dev_server_compiles_under_20ms_and_hot_reloads_over_sse() {
        let tmp = std::env::temp_dir().join(format!("ia_dev_test_{}.ia", std::process::id()));
        let v1 = r#"
@hot_reload
pub struct State { count: i64 }
pub fn init() -> State [pure] { State { count: 0 } }
pub fn update(s: State, ev: str) -> State [pure] { State { count: s.count + 1 } }
pub fn view(s: State) -> Html [pure] { div("", [text("v1:" + i64_to_str(s.count))]) }
"#;
        fs::write(&tmp, v1).unwrap();

        let handle = start_dev_server(tmp.clone(), "127.0.0.1", 0).expect("start dev server");

        // 1. Verify /, /ia-runtime.js, /status, /app.wasm
        let (h_idx, b_idx) = http_get(handle.addr, "/");
        assert!(h_idx.contains("200 OK"));
        assert!(String::from_utf8_lossy(&b_idx).contains("MvuHost"));

        let (h_js, b_js) = http_get(handle.addr, "/ia-runtime.js");
        assert!(h_js.contains("200 OK"));
        assert!(String::from_utf8_lossy(&b_js).contains("hydrateMvuState"));

        let (_, b_status) = http_get(handle.addr, "/status");
        let status_json: serde_json::Value = serde_json::from_slice(&b_status).unwrap();
        assert_eq!(status_json["ok"], true);
        assert_eq!(status_json["has_mvu"], true);
        assert!(
            status_json["compile_ms"].as_f64().unwrap() < 20.0,
            "expected <20ms hot-reload compile, got {}",
            status_json["compile_ms"]
        );

        let (_, wasm1) = http_get(handle.addr, "/app.wasm");
        assert!(wasm1.starts_with(b"\0asm"));

        // 2. Connect SSE client, edit file on disk, assert reload event arrives!
        let mut sse = TcpStream::connect(handle.addr).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        write!(sse, "GET /events HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut reader = BufReader::new(sse);
        // Read SSE headers + initial `: connected`
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.contains("connected") {
                break;
            }
        }

        // Write v2 edit
        let v2 = v1.replace("v1:", "v2_reloaded:");
        fs::write(&tmp, v2).unwrap();

        let mut saw_reload = false;
        let mut reload_data = String::new();
        for _ in 0..20 {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            if line.starts_with("event: reload") {
                saw_reload = true;
            } else if saw_reload && line.starts_with("data: ") {
                reload_data = line.trim_start_matches("data: ").trim().to_string();
                break;
            }
        }

        assert!(saw_reload, "expected SSE reload event after file save");
        let ev_json: serde_json::Value = serde_json::from_str(&reload_data).unwrap();
        assert_eq!(ev_json["version"], 2);
        assert_eq!(ev_json["ok"], true);
        assert!(ev_json["compile_ms"].as_f64().unwrap() < 20.0);

        let (_, wasm2) = http_get(handle.addr, "/app.wasm");
        assert!(wasm2.starts_with(b"\0asm"));
        assert_ne!(wasm1, wasm2, "reloaded WASM binary should reflect v2 edit");

        // 3. Verify `/events?since=1` immediately delivers v2 even if client connects after the edit
        let mut late_sse = TcpStream::connect(handle.addr).unwrap();
        late_sse
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(
            late_sse,
            "GET /events?since=1 HTTP/1.1\r\nHost: localhost\r\n\r\n"
        )
        .unwrap();
        let mut late_reader = BufReader::new(late_sse);
        let mut saw_catchup = false;
        for _ in 0..20 {
            let mut line = String::new();
            if late_reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            if line.starts_with("data: ") && line.contains("\"version\":2") {
                saw_catchup = true;
                break;
            }
        }
        assert!(
            saw_catchup,
            "expected `/events?since=1` to immediately push missed v2 reload"
        );

        handle.stop();
        let _ = fs::remove_file(&tmp);
    }
}
