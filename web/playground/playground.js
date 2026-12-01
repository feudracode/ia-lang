import { instantiateIaWasm, MvuHost } from "./ia-runtime.js";

const EXAMPLES = {
  counter_mvu: `// Pure Elm/MVU web app with @hot_reload state preservation!
// Try clicking "+ Inc" several times, then edit the title or text below
// and click "Hot Reload" — your live counter State is preserved!

@hot_reload
pub struct State {
    count: i64,
    step: i64,
    title: str,
}

pub enum Event {
    Inc,
    Dec,
    Reset,
    StepUp,
    StepDown,
}

pub fn init() -> State [pure] {
    State {
        count: 0,
        step: 1,
        title: "IA Counter — Zero-Backend WASM",
    }
}

pub fn update(state: State, event: Event) -> State [pure]
    requires(state.step >= 1)
    ensures(next => next.step >= 1)
{
    match event {
        Event::Inc => State { count: state.count + state.step, step: state.step, title: state.title },
        Event::Dec => State { count: state.count - state.step, step: state.step, title: state.title },
        Event::Reset => State { count: 0, step: state.step, title: state.title },
        Event::StepUp => State { count: state.count, step: state.step + 1, title: state.title },
        Event::StepDown => State { count: state.count, step: max(1, state.step - 1), title: state.title },
    }
}

pub fn view(state: State) -> Html [pure]
    ensures(h => str_len(html_to_str(h)) > 0)
{
    div(attr("class", "ia-card"), [
        h1(state.title),
        p("Compiled directly inside your browser from .ia to validated WebAssembly!"),
        div(attr("class", "ia-counter"), [
            span(attr("class", "ia-count-value"), [text(i64_to_str(state.count))]),
            span(attr("class", "ia-step-badge"), [text("Step: " + i64_to_str(state.step))]),
        ]),
        div(attr("class", "ia-actions"), [
            btn("- Dec", "Dec"),
            btn("Reset", "Reset"),
            btn("+ Inc", "Inc"),
        ]),
        div(attr("class", "ia-actions"), [
            btn("Step -1", "StepDown"),
            btn("Step +1", "StepUp"),
        ]),
    ])
}

test "MVU update increments count by step" {
    let s0 = init()
    let s1 = update(s0, Event::Inc)
    assert s1.count == 1
    let s2 = update(s1, Event::StepUp)
    let s3 = update(s2, Event::Inc)
    assert s3.count == 3
}
`,

  transfer: `// Static effects, executable contracts, Result<T, E>, ? propagation & inline tests

pub struct Transfer {
    from: u64,
    to: u64,
    amount: u64,
}

pub fn apply_transfer(balance: u64, tx: Transfer) -> Result<u64, str> [pure]
    requires(tx.amount > 0)
    ensures(res => match res {
        ok(next) => next == balance - tx.amount,
        err(_) => tx.amount > balance,
    })
{
    if tx.amount > balance {
        return err("insufficient_funds")
    }
    ok(balance - tx.amount)
}

pub fn batch_two(balance: u64, a: Transfer, b: Transfer) -> Result<u64, str> [pure]
    requires(a.amount > 0 && b.amount > 0)
{
    let after_a = apply_transfer(balance, a)?
    let after_b = apply_transfer(after_a, b)?
    ok(after_b)
}

pub fn main() [io] {
    let t1 = Transfer { from: 1, to: 2, amount: 35 }
    let t2 = Transfer { from: 1, to: 3, amount: 40 }
    match batch_two(100, t1, t2) {
        ok(rem) => println("Remaining balance: " + u64_to_str(rem)),
        err(reason) => println("Transfer failed: " + reason),
    }
}

test "apply_transfer rejects overdraft" {
    let tx = Transfer { from: 1, to: 2, amount: 500 }
    assert apply_transfer(100, tx) == err("insufficient_funds")
}

test "batch_two succeeds" {
    let a = Transfer { from: 1, to: 2, amount: 25 }
    let b = Transfer { from: 1, to: 3, amount: 30 }
    assert batch_two(100, a, b) == ok(45)
}
`,

  hybrid_memory: `// Hybrid Memory: List<T>, Map<K, V>, deterministic Rc<T>, zero-GC Arena & [unsafe]

pub fn xor_checksum_unsafe(b: Buffer) -> u64 [unsafe] {
    let base = buf_ptr(b)
    let len = buf_len(b)
    let mut acc: u64 = 0
    for i in 0..len {
        acc = acc ^ ptr_read_u8(ptr_offset(base, i))
    }
    acc
}

pub fn main() [io, unsafe] {
    let nums = [10, 20, 30]
    list_push(nums, 40)
    println("List length: " + i64_to_str(list_len(nums)))

    let scores: Map<str, i64> = map_new()
    map_set(scores, "alice", 95)
    match map_get(scores, "alice") {
        some(v) => println("Alice score: " + i64_to_str(v)),
        none => println("not found"),
    }

    let r = rc_new(42)
    let alias = rc_clone(r)
    println("Rc count: " + i64_to_str(rc_count(r)))
    let _ = rc_drop(alias)

    let arena = arena_new(256)
    let a = arena_alloc(arena, 16)
    let b = arena_alloc(arena, 16)
    buf_set_u8(a, 0, 0xAA)
    buf_set_u8(a, 1, 0x55)
    mem_copy(buf_ptr(b), buf_ptr(a), 2)
    println("XOR checksum: " + u64_to_str(xor_checksum_unsafe(b)))
    arena_reset(arena)
}
`,

  self_healing: `// AI Self-Healing Diagnostics Demo!
// Open the "Diagnostics (--json)" tab and click "Apply Patch" on each error.

fn calc(x: i64) -> i64 [pure] {
    println(x)
    let total = x + 1
    total = total * 2
    total
}

fn find_none() -> Option<i64> [pure] {
    null
}

pub fn main() [io] {
    println(calc(20))
}
`,
};

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8");

let compiler = null;
let lastWasmBytes = null;
let mvuHost = null;

function callCompiler(fnName, source, extraArg = null) {
  const bytes = encoder.encode(source);
  const ptr = compiler.ia_alloc(bytes.length);
  new Uint8Array(compiler.memory.buffer, ptr, bytes.length).set(bytes);
  const ok =
    extraArg === null
      ? compiler[fnName](ptr, bytes.length)
      : compiler[fnName](ptr, bytes.length, extraArg);
  compiler.ia_dealloc(ptr, bytes.length);

  const resPtr = compiler.ia_result_ptr();
  const resLen = compiler.ia_result_len();
  const copy = new Uint8Array(compiler.memory.buffer, resPtr, resLen).slice();
  return { ok: ok !== 0, bytes: copy };
}

function setStatus(text, kind = "") {
  const el = document.getElementById("status-badge");
  el.textContent = text;
  el.className = "badge" + (kind ? ` ${kind}` : "");
}

function applyPatchToEditor(patch) {
  const editor = document.getElementById("editor");
  const lines = editor.value.split("\n");
  const idx = patch.line - 1;
  if (idx >= 0 && idx < lines.length) {
    if (lines[idx] === patch.replace) {
      lines[idx] = patch.with;
    } else if (lines[idx].includes(patch.replace)) {
      lines[idx] = lines[idx].replace(patch.replace, patch.with);
    } else {
      lines[idx] = patch.with;
    }
    editor.value = lines.join("\n");
    runAll(true);
  }
}

function renderDiagnostics(report) {
  const cardsEl = document.getElementById("diag-cards");
  const jsonEl = document.getElementById("diag-json");
  jsonEl.textContent = JSON.stringify(report, null, 2);
  cardsEl.innerHTML = "";

  if (!report.diagnostics || report.diagnostics.length === 0) {
    cardsEl.innerHTML = `<div class="test-row"><span class="test-pass">OK</span> Zero diagnostics — passed type, effect, exhaustiveness, and contract checks.</div>`;
    return;
  }

  for (const d of report.diagnostics) {
    const card = document.createElement("div");
    card.className = "diag-card";
    const head = document.createElement("div");
    head.className = "diag-head";
    head.innerHTML = `<span class="diag-code">${d.code} · ${d.category}</span><span class="badge err">line ${d.span.line}:${d.span.col}</span>`;
    card.appendChild(head);

    const msg = document.createElement("div");
    msg.textContent = d.message;
    card.appendChild(msg);

    if (d.suggested_patches && d.suggested_patches.length > 0) {
      for (const p of d.suggested_patches) {
        const box = document.createElement("div");
        box.className = "patch-box";
        const desc = document.createElement("span");
        desc.textContent = `Line ${p.line}: ${p.description} -> ${p.with}`;
        const btn = document.createElement("button");
        btn.className = "primary";
        btn.textContent = "Apply Patch";
        btn.onclick = () => applyPatchToEditor(p);
        box.appendChild(desc);
        box.appendChild(btn);
        card.appendChild(box);
      }
    }
    cardsEl.appendChild(card);
  }
}

async function runAll(preserveMvuState = true) {
  if (!compiler) return;
  const source = document.getElementById("editor").value;
  const t0 = performance.now();

  // 1. Check & Diagnostics
  const chk = callCompiler("ia_check_json", source);
  const diagReport = JSON.parse(decoder.decode(chk.bytes));
  renderDiagnostics(diagReport);

  // 2. Surface extraction
  const surf = callCompiler("ia_surface", source, 0);
  const surfData = JSON.parse(decoder.decode(surf.bytes));
  document.getElementById("surface-meta").textContent =
    `${surfData.surface_chars} chars (${surfData.reduction_pct}% smaller than ${surfData.source_chars} chars)`;
  document.getElementById("surface-out").textContent = surfData.surface;

  // 3. Compile info & WASM codegen
  const infoRes = callCompiler("ia_compile_info_json", source);
  const info = JSON.parse(decoder.decode(infoRes.bytes));
  const irRes = callCompiler("ia_ir", source);
  document.getElementById("ir-out").textContent = decoder.decode(irRes.bytes);

  const mvuWrap = document.getElementById("mvu-wrap");
  const stdoutEl = document.getElementById("stdout-out");
  const testsEl = document.getElementById("tests-out");
  testsEl.innerHTML = "";

  if (!info.ok) {
    const dt = (performance.now() - t0).toFixed(2);
    setStatus(`${diagReport.diagnostics.length} error(s) · ${dt} ms`, "err");
    stdoutEl.textContent = "Fix diagnostics to execute WebAssembly output.";
    return;
  }

  const wasmRes = callCompiler("ia_compile_wasm", source);
  const compileMs = (performance.now() - t0).toFixed(2);
  if (!wasmRes.ok) {
    setStatus("Codegen error", "err");
    return;
  }

  lastWasmBytes = wasmRes.bytes;
  setStatus(`WASM ${lastWasmBytes.length} B · ${compileMs} ms`, "ok");

  // 4. Live MVU preview with @hot_reload state preservation
  if (info.has_mvu) {
    mvuWrap.style.display = "block";
    if (!mvuHost) {
      mvuHost = new MvuHost(
        document.getElementById("mvu-mount"),
        (stateJson) => {
          document.getElementById("mvu-state-json").textContent = JSON.stringify(
            stateJson,
            null,
            2
          );
        },
        (errMsg) => {
          document.getElementById("mvu-reload-info").textContent = `Runtime trap: ${errMsg}`;
          stdoutEl.textContent = `[runtime trap]: ${errMsg}`;
        }
      );
    }
    try {
      const { preservedFields } = await mvuHost.load(lastWasmBytes, preserveMvuState);
      document.getElementById("mvu-reload-info").textContent =
        preservedFields > 0
          ? `Hot reloaded in ${compileMs} ms (${preservedFields} State field(s) preserved)`
          : `Mounted in ${compileMs} ms`;
    } catch (e) {
      document.getElementById("mvu-reload-info").textContent = `MVU error: ${e.message}`;
    }
  } else {
    mvuWrap.style.display = "none";
  }

  // 5. Run main() if present
  if (info.has_main) {
    const rt = await instantiateIaWasm(lastWasmBytes);
    const out = rt.callEntry("main");
    stdoutEl.textContent = out.trap
      ? `${out.stdout}\n[runtime trap]: ${out.trap}`
      : out.stdout || "(no stdout)";
  } else {
    stdoutEl.textContent = info.has_mvu
      ? "(Interactive Elm/MVU app — no main() required)"
      : "(no main() defined)";
  }

  // 6. Run inline tests
  if (info.tests && info.tests.length > 0) {
    for (const t of info.tests) {
      const rt = await instantiateIaWasm(lastWasmBytes);
      const res = rt.callEntry(t.export_name);
      const row = document.createElement("div");
      row.className = "test-row";
      const badge = document.createElement("span");
      badge.className = res.trap ? "test-fail" : "test-pass";
      badge.textContent = res.trap ? "FAIL" : "PASS";
      row.appendChild(badge);
      row.appendChild(
        document.createTextNode(
          res.trap ? ` ${t.display_name} — ${res.trap}` : ` ${t.display_name}`
        )
      );
      testsEl.appendChild(row);
    }
  } else {
    testsEl.innerHTML = `<div class="test-row" style="color:var(--muted)">No inline test "..." blocks in this file.</div>`;
  }
}

async function init() {
  const editor = document.getElementById("editor");
  const select = document.getElementById("example-select");
  editor.value = EXAMPLES[select.value];

  // Tabs
  document.querySelectorAll(".tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      document.querySelectorAll(".tab").forEach((t) => t.classList.remove("active"));
      document.querySelectorAll(".tab-panel").forEach((p) => p.classList.remove("active"));
      tab.classList.add("active");
      document.getElementById(tab.dataset.tab).classList.add("active");
    });
  });

  select.addEventListener("change", () => {
    editor.value = EXAMPLES[select.value];
    runAll(false);
  });

  document.getElementById("btn-run").addEventListener("click", () => runAll(true));
  document.getElementById("btn-reset-state").addEventListener("click", () => runAll(false));
  document.getElementById("btn-fmt").addEventListener("click", () => {
    if (!compiler) return;
    const res = callCompiler("ia_fmt", editor.value);
    if (res.ok) {
      editor.value = decoder.decode(res.bytes);
      runAll(true);
    }
  });
  document.getElementById("btn-download").addEventListener("click", () => {
    if (!lastWasmBytes) return;
    const blob = new Blob([lastWasmBytes], { type: "application/wasm" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = "program.wasm";
    a.click();
  });

  editor.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
      e.preventDefault();
      runAll(true);
    }
  });

  try {
    setStatus("Loading WASM compiler...");
    const resp = await fetch("./ia_playground_wasm.wasm");
    if (!resp.ok) throw new Error(`HTTP ${resp.status} loading ia_playground_wasm.wasm`);
    const buf = await resp.arrayBuffer();
    const { instance } = await WebAssembly.instantiate(buf, {});
    compiler = instance.exports;
    setStatus("Compiler ready (in-browser WASM)", "ok");
    await runAll(false);
  } catch (err) {
    setStatus("Compiler load failed", "err");
    document.getElementById("stdout-out").textContent =
      `Failed to load ia_playground_wasm.wasm: ${err.message}\n\nBuild it locally with:\n  cargo build --profile playground --target wasm32-unknown-unknown -p ia-playground-wasm\n  cp target/wasm32-unknown-unknown/playground/ia_playground_wasm.wasm web/playground/`;
  }
}

init();
