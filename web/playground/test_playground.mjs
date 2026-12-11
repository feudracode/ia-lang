// End-to-end verification of the zero-backend Browser Playground WASM compiler
// and the schema-aware @hot_reload MVU engine in Node.js (V8 WebAssembly).

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  instantiateIaWasm,
  MvuHost,
  readIaStr,
  writeIaStr,
  snapshotMvuState,
  hydrateMvuState,
  snapshotToPlainJson,
} from "./ia-runtime.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(__dirname, "../..");
const wasmPath = path.join(__dirname, "ia_playground_wasm.wasm");

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8");

const compilerBytes = fs.readFileSync(wasmPath);
const { instance: compilerInst } = await WebAssembly.instantiate(compilerBytes, {});
const compiler = compilerInst.exports;

function callCompiler(fnName, source, extra = null) {
  const bytes = encoder.encode(source);
  const ptr = compiler.ia_alloc(bytes.length);
  new Uint8Array(compiler.memory.buffer, ptr, bytes.length).set(bytes);
  const ok =
    extra === null
      ? compiler[fnName](ptr, bytes.length)
      : compiler[fnName](ptr, bytes.length, extra);
  compiler.ia_dealloc(ptr, bytes.length);
  const rPtr = compiler.ia_result_ptr();
  const rLen = compiler.ia_result_len();
  return { ok: ok !== 0, bytes: new Uint8Array(compiler.memory.buffer, rPtr, rLen).slice() };
}

// 1. Compile and run examples/transfer.ia purely inside WASM!
const transferSrc = fs.readFileSync(path.join(rootDir, "examples/transfer.ia"), "utf8");
const t0 = performance.now();
const transferWasm = callCompiler("ia_compile_wasm", transferSrc);
const coldCompileMs = performance.now() - t0;
assert.equal(transferWasm.ok, true, "transfer.ia should compile inside browser WASM");
assert.ok(coldCompileMs < 250, `expected fast cold in-WASM compile, took ${coldCompileMs.toFixed(2)}ms`);
const t1 = performance.now();
const warmWasm = callCompiler("ia_compile_wasm", transferSrc);
const compileMs = performance.now() - t1;
assert.equal(warmWasm.ok, true);
assert.ok(compileMs < 50, `expected <50ms warm in-WASM compile, took ${compileMs.toFixed(2)}ms`);

const transferRt = await instantiateIaWasm(transferWasm.bytes);
const transferOut = transferRt.callEntry("main");
assert.equal(transferOut.trap, null);
assert.equal(transferOut.stdout, "Remaining balance: 25\n");

// 2. Check self-healing diagnostics JSON inside WASM
const badSrc = `fn bad(x: i64) -> i64 [pure] {\n    println(x)\n    x\n}\n`;
const badChk = callCompiler("ia_check_json", badSrc);
assert.equal(badChk.ok, false);
const badJson = JSON.parse(decoder.decode(badChk.bytes));
assert.equal(badJson.diagnostics[0].code, "E0302");
assert.ok(badJson.diagnostics[0].suggested_patches.length >= 1);

// 3. Surface extraction inside WASM
const surfRes = callCompiler("ia_surface", transferSrc, 0);
const surfObj = JSON.parse(decoder.decode(surfRes.bytes));
assert.ok(surfObj.reduction_pct > 50, `expected >50% reduction, got ${surfObj.reduction_pct}%`);

// 4. Live @hot_reload MVU schema evolution test (v1 -> dispatch clicks -> swap to v2 with NEW State field!)
const mvuV1Src = fs.readFileSync(path.join(rootDir, "examples/counter_mvu.ia"), "utf8");
const mvuV1Wasm = callCompiler("ia_compile_wasm", mvuV1Src);
assert.equal(mvuV1Wasm.ok, true, "counter_mvu.ia v1 should compile");

const rtV1 = await instantiateIaWasm(mvuV1Wasm.bytes);
const metaV1 = JSON.parse(readIaStr(rtV1.instance.exports.memory, rtV1.instance.exports.__ia_mvu_meta()));
assert.equal(metaV1.state_struct, "State");
assert.equal(metaV1.hot_reload, true);

let stateV1 = rtV1.instance.exports.__ia_mvu_init();
const stepUpPtr = writeIaStr(rtV1.instance, "StepUp");
const incPtr = writeIaStr(rtV1.instance, "Inc");
stateV1 = rtV1.instance.exports.__ia_mvu_dispatch(stateV1, stepUpPtr, 0n); // step = 2
stateV1 = rtV1.instance.exports.__ia_mvu_dispatch(stateV1, incPtr, 0n);    // count = 2
stateV1 = rtV1.instance.exports.__ia_mvu_dispatch(stateV1, incPtr, 0n);    // count = 4

const snap = snapshotMvuState(rtV1.instance, stateV1, metaV1);
const plainV1 = snapshotToPlainJson(snap);
assert.equal(plainV1.count, 4);
assert.equal(plainV1.step, 2);

// Modify v1 -> v2: add a brand-new `badge: str` field to @hot_reload struct State and change view()!
const mvuV2Src = `
@hot_reload
pub struct State {
    count: i64,
    step: i64,
    title: str,
    badge: str,
}

pub enum Event {
    Inc,
    Dec,
    Reset,
}

pub fn init() -> State [pure] {
    State { count: 0, step: 1, title: "v2", badge: "HOT-RELOADED" }
}

pub fn update(state: State, event: Event) -> State [pure] {
    match event {
        Event::Inc => State { count: state.count + state.step, step: state.step, title: state.title, badge: state.badge },
        Event::Dec => State { count: state.count - state.step, step: state.step, title: state.title, badge: state.badge },
        Event::Reset => State { count: 0, step: state.step, title: state.title, badge: state.badge },
    }
}

pub fn view(state: State) -> Html [pure] {
    div("", [text(state.badge + ":" + i64_to_str(state.count) + "/" + i64_to_str(state.step))])
}
`;

const tReload = performance.now();
const mvuV2Wasm = callCompiler("ia_compile_wasm", mvuV2Src);
assert.equal(mvuV2Wasm.ok, true, "mvu v2 should compile");
const rtV2 = await instantiateIaWasm(mvuV2Wasm.bytes);
const metaV2 = JSON.parse(readIaStr(rtV2.instance.exports.memory, rtV2.instance.exports.__ia_mvu_meta()));
const freshV2 = rtV2.instance.exports.__ia_mvu_init();
const { hydrated } = hydrateMvuState(rtV2.instance, freshV2, snap, metaV2);
const reloadMs = performance.now() - tReload;

assert.equal(hydrated, 3, "count, step, title should hydrate while badge keeps init() default");
const htmlV2 = readIaStr(rtV2.instance.exports.memory, rtV2.instance.exports.__ia_mvu_view(freshV2));
assert.equal(htmlV2, "<div>HOT-RELOADED:4/2</div>");

// 5. Nested struct schema evolution (v2 adds new str field inside nested struct — must preserve init() default, never NULL!)
const nestedV1 = `
@hot_reload
pub struct State { cfg: Cfg }
pub struct Cfg { n: i64 }
pub fn init() -> State [pure] { State { cfg: Cfg { n: 7 } } }
pub fn update(s: State, e: str) -> State [pure] { s }
pub fn view(s: State) -> Html [pure] { text(i64_to_str(s.cfg.n)) }
`;
const nestedV2 = `
@hot_reload
pub struct State { cfg: Cfg }
pub struct Cfg { n: i64, label: str }
pub fn init() -> State [pure] { State { cfg: Cfg { n: 0, label: "DEFAULT" } } }
pub fn update(s: State, e: str) -> State [pure] { s }
pub fn view(s: State) -> Html [pure] { text(s.cfg.label + ":" + i64_to_str(s.cfg.n)) }
`;
const rn1 = await instantiateIaWasm(callCompiler("ia_compile_wasm", nestedV1).bytes);
const mn1 = JSON.parse(readIaStr(rn1.instance.exports.memory, rn1.instance.exports.__ia_mvu_meta()));
const snapN1 = snapshotMvuState(rn1.instance, rn1.instance.exports.__ia_mvu_init(), mn1);
const rn2 = await instantiateIaWasm(callCompiler("ia_compile_wasm", nestedV2).bytes);
const mn2 = JSON.parse(readIaStr(rn2.instance.exports.memory, rn2.instance.exports.__ia_mvu_meta()));
const sn2 = rn2.instance.exports.__ia_mvu_init();
hydrateMvuState(rn2.instance, sn2, snapN1, mn2);
assert.equal(readIaStr(rn2.instance.exports.memory, rn2.instance.exports.__ia_mvu_view(sn2)), "DEFAULT:7");

// 6. Incompatible compound field type change (`List<i64>` -> `List<str>`) must NOT commit NULL pointers
const listV1 = `
@hot_reload
pub struct State { xs: List<i64> }
pub fn init() -> State [pure] { State { xs: [1, 2] } }
pub fn update(s: State, e: str) -> State [pure] { s }
pub fn view(s: State) -> Html [pure] { text(i64_to_str(list_len(s.xs))) }
`;
const listV2 = `
@hot_reload
pub struct State { xs: List<str> }
pub fn init() -> State [pure] { State { xs: ["ok"] } }
pub fn update(s: State, e: str) -> State [pure] { s }
pub fn view(s: State) -> Html [pure] { match list_get(s.xs, 0) { some(v) => text(v), none => text("empty") } }
`;
const rl1 = await instantiateIaWasm(callCompiler("ia_compile_wasm", listV1).bytes);
const ml1 = JSON.parse(readIaStr(rl1.instance.exports.memory, rl1.instance.exports.__ia_mvu_meta()));
const snapL1 = snapshotMvuState(rl1.instance, rl1.instance.exports.__ia_mvu_init(), ml1);
const rl2 = await instantiateIaWasm(callCompiler("ia_compile_wasm", listV2).bytes);
const ml2 = JSON.parse(readIaStr(rl2.instance.exports.memory, rl2.instance.exports.__ia_mvu_meta()));
const sl2 = rl2.instance.exports.__ia_mvu_init();
const hList = hydrateMvuState(rl2.instance, sl2, snapL1, ml2);
assert.equal(hList.hydrated, 0, "type-changed List<i64>->List<str> must keep init() default");
assert.equal(readIaStr(rl2.instance.exports.memory, rl2.instance.exports.__ia_mvu_view(sl2)), "ok");

// 7. Schema-aware MvuHost.dispatch (bool, numeric str, missing arg str, f64, multi-arg enum, str with colons, contract trap)
const richEvSrc = `
@hot_reload
pub struct State { out: str, total: i64 }
pub enum Event {
    SetName(str),
    Toggle(bool),
    SetRate(f64),
    Move(i64, i64),
    FailContract,
}
pub fn init() -> State [pure] { State { out: "init", total: 0 } }
pub fn update(s: State, e: Event) -> State [pure]
    ensures(next => next.total >= 0)
{
    match e {
        Event::SetName(n) => State { out: n, total: s.total },
        Event::Toggle(b) => State { out: bool_to_str(b), total: s.total },
        Event::SetRate(r) => State { out: if r == 3.5 { "3.5" } else { "other" }, total: s.total },
        Event::Move(dx, dy) => State { out: i64_to_str(dx + dy), total: s.total + dx + dy },
        Event::FailContract => State { out: "bad", total: -1 },
    }
}
pub fn view(s: State) -> Html [pure] { text(s.out) }
`;
let rendered = "";
let trappedErr = null;
const fakeMount = { addEventListener() {}, set innerHTML(v) { rendered = v; } };
const host = new MvuHost(fakeMount, () => {}, (e) => { trappedErr = e; });
await host.load(callCompiler("ia_compile_wasm", richEvSrc).bytes, false);
host.dispatch("Toggle:false");
assert.equal(rendered, "false");
host.dispatch("Toggle:true");
assert.equal(rendered, "true");
host.dispatch("SetName:42");
assert.equal(rendered, "42");
host.dispatch("SetName");
assert.equal(rendered, "");
host.dispatch("SetRate:3.5");
assert.equal(rendered, "3.5");
host.dispatch("Move:10,25");
assert.equal(rendered, "35");
host.dispatch("FailContract");
assert.ok(trappedErr && trappedErr.includes("postcondition"), `expected contract trap error, got: ${trappedErr}`);
assert.equal(rendered, "35", "previous live UI/state must remain intact after contract trap");

// String event with colons must not be split
const strEvSrc = `
@hot_reload
pub struct State { last: str }
pub fn init() -> State [pure] { State { last: "" } }
pub fn update(s: State, e: str) -> State [pure] { State { last: e } }
pub fn view(s: State) -> Html [pure] { text(s.last) }
`;
const hostStr = new MvuHost(fakeMount);
await hostStr.load(callCompiler("ia_compile_wasm", strEvSrc).bytes, false);
hostStr.dispatch("url:https://feudracode.github.io/ia-lang/");
assert.equal(rendered, "url:https://feudracode.github.io/ia-lang/");

// 8. v0.2 Systems Features inside Browser Playground WASM (generics, trait/impl, closures, f"...", extern "C", zero-leak)
const v2Src = `
extern "C" fn sqrt(x: f64) -> f64 [unsafe]
trait Show { fn show(self) -> str [pure] }
struct Boxed<T> { val: T }
impl Show for Boxed<i64> {
    fn show(self) -> str [pure] { f"box:{self.val}" }
}
fn render<T: Show>(v: T) -> str [pure] { v.show() }
pub fn main() [io, unsafe] {
    let b0 = heap_live_allocs()
    for i in 0..200 {
        let buf = buf_new(64)
        buf_set_i64(buf, 0, i)
        let tmp = [i, i + 1]
        let _ = list_len(tmp)
    }
    let leak = heap_live_allocs() - b0
    let xs = list_map([1, 2, 3], |n: i64| n * 10)
    let bx = Boxed<i64> { val: list_len(xs) }
    println(f"{render(bx)} sqrt={f64_to_str(sqrt(16.0))} leak={leak}")
}
`;
const v2Compiled = callCompiler("ia_compile_wasm", v2Src);
assert.equal(v2Compiled.ok, true, "v0.2 snippet should compile inside browser WASM");
const v2Rt = await instantiateIaWasm(v2Compiled.bytes);
const v2Out = v2Rt.callEntry("main");
assert.equal(v2Out.trap, null);
assert.equal(v2Out.stdout, "box:3 sqrt=4.0 leak=0\n");

// 9. v0.3 Real Interactive MVU Examples & Host Storage inside Browser Playground WASM
const calcSrc = fs.readFileSync(path.join(rootDir, "examples/calculator_ui.ia"), "utf8");
const calcCompiled = callCompiler("ia_compile_wasm", calcSrc);
assert.equal(calcCompiled.ok, true, "calculator_ui.ia should compile inside browser WASM");
let calcHtml = "";
let calcSnap = null;
const calcHost = new MvuHost(
  { addEventListener() {}, set innerHTML(v) { calcHtml = v; } },
  (snap) => { calcSnap = snap; },
  (e) => { throw new Error(`unexpected calculator error: ${e}`); }
);
await calcHost.load(calcCompiled.bytes, false);
for (const ev of ["Digit:1", "Digit:2", "Op:+", "Digit:3", "Digit:0", "Equals"]) {
  calcHost.dispatch(ev);
}
assert.ok(calcHtml.includes(">42<"), `expected display 42 in HTML: ${calcHtml}`);
assert.equal(calcSnap.display, "42");
assert.deepEqual(calcSnap.history, ["12 + 30 = 42"]);
// Hot-reload calculator while preserving 42 + history!
await calcHost.load(calcCompiled.bytes, true);
assert.equal(calcSnap.display, "42");
assert.deepEqual(calcSnap.history, ["12 + 30 = 42"]);
// Division by zero handled gracefully without trapping
for (const ev of ["Op:/", "Digit:0", "Equals"]) {
  calcHost.dispatch(ev);
}
assert.equal(calcSnap.display, "Error");

const todoSrc = fs.readFileSync(path.join(rootDir, "examples/todo_ui.ia"), "utf8");
const todoCompiled = callCompiler("ia_compile_wasm", todoSrc);
assert.equal(todoCompiled.ok, true, "todo_ui.ia should compile inside browser WASM");
let todoHtml = "";
let todoSnap = null;
const todoHost = new MvuHost(
  { addEventListener() {}, set innerHTML(v) { todoHtml = v; } },
  (snap) => { todoSnap = snap; },
  (e) => { throw new Error(`unexpected todo error: ${e}`); }
);
await todoHost.load(todoCompiled.bytes, false);
todoHost.dispatch("SetDraft:Ship Calculator");
todoHost.dispatch("Add");
assert.equal(todoSnap.items.length, 3);
assert.ok(todoHtml.includes("Ship Calculator"));
todoHost.dispatch("Toggle:3");
assert.equal(todoSnap.items[2].done, true);

const tttSrc = fs.readFileSync(path.join(rootDir, "examples/tic_tac_toe_ui.ia"), "utf8");
const tttCompiled = callCompiler("ia_compile_wasm", tttSrc);
assert.equal(tttCompiled.ok, true, "tic_tac_toe_ui.ia should compile inside browser WASM");
let tttSnap = null;
const tttHost = new MvuHost(
  { addEventListener() {}, set innerHTML(_v) {} },
  (snap) => { tttSnap = snap; },
  (e) => { throw new Error(`unexpected ttt error: ${e}`); }
);
await tttHost.load(tttCompiled.bytes, false);
for (const mv of ["Play:0", "Play:3", "Play:1", "Play:4", "Play:2"]) {
  tttHost.dispatch(mv);
}
assert.equal(tttSnap.winner, "X");
assert.equal(tttSnap.x_wins, 1);

const expSrc = fs.readFileSync(path.join(rootDir, "examples/expense_tracker_ui.ia"), "utf8");
const expCompiled = callCompiler("ia_compile_wasm", expSrc);
assert.equal(expCompiled.ok, true, "expense_tracker_ui.ia should compile inside browser WASM");
let expHtml = "";
let expSnap = null;
const expHost = new MvuHost(
  { addEventListener() {}, set innerHTML(v) { expHtml = v; } },
  (snap) => { expSnap = snap; },
  (e) => { throw new Error(`unexpected expense error: ${e}`); }
);
await expHost.load(expCompiled.bytes, false);
expHost.dispatch("SetLabel:Bonus");
expHost.dispatch("SetAmount:150.5");
expHost.dispatch("AddTransaction");
assert.equal(expSnap.items.length, 3);
assert.ok(expHtml.includes("Bonus"));

// Storage + @derive(Json, Show) + hash_sha256 inside browser WASM
const storageJsonSrc = `
@derive(Json, Show)
pub struct Prefs { theme: str, zoom: i64 }
pub fn main() [io] {
    let p = Prefs { theme: "midnight", zoom: 110 }
    storage_set("prefs", p.to_json())
    let raw = match storage_get("prefs") { some(s) => s, none => "{}" }
    let ok_theme = match Prefs::from_json(raw) { ok(v) => v.theme, err(_) => "err" }
    storage_remove("prefs")
    let after = match storage_get("prefs") { some(_) => "kept", none => "gone" }
    println(f"{ok_theme}:{after}:{hash_sha256(\"abc\")}")
}
`;
const sjCompiled = callCompiler("ia_compile_wasm", storageJsonSrc);
assert.equal(sjCompiled.ok, true, "storage+json+sha256 snippet should compile");
const sjRt = await instantiateIaWasm(sjCompiled.bytes);
const sjOut = sjRt.callEntry("main");
assert.equal(sjOut.trap, null);
assert.equal(
  sjOut.stdout,
  "midnight:gone:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n"
);

// 10. v0.4 Features inside Browser Playground WASM (receiver methods, dyn Trait, async/await, regex, dates)
const v4Src = `
trait Shape { fn area(self) -> i64 [pure] }
struct Sq { s: i64 }
struct Rect { w: i64, h: i64 }
impl Shape for Sq { fn area(self) -> i64 [pure] { self.s * self.s } }
impl Shape for Rect { fn area(self) -> i64 [pure] { self.w * self.h } }

async fn twice(x: i64) -> i64 [pure] {
    await yield_now()
    x * 2
}
async fn compute() -> i64 [pure] {
    let (a, b) = async_join(twice(10), twice(11))
    a + b
}

pub fn main() [io] {
    let words = "  vibe,code,ia  ".trim().split(",")
    let n = words.map(|w: str| w.len()).filter(|k: i64| k > 2).len()
    let shapes: List<dyn Shape> = [Sq { s: 3 }, Rect { w: 2, h: 5 }]
    let total = shapes.map(|s: dyn Shape| s.area()).fold(0, |a: i64, b: i64| a + b)
    let ok_re = "ia2026".regex_match("^[a-z]+\\\\d+$")
    let iso = date_format_iso(date_from_ymd_hms(2026, 4, 9, 12, 0, 0, 0), 0)
    println(f"{n}:{total}:{block_on(compute())}:{ok_re}:{iso}")
}
`;
const v4Compiled = callCompiler("ia_compile_wasm", v4Src);
assert.equal(v4Compiled.ok, true, "v0.4 snippet should compile inside browser WASM");
const v4Rt = await instantiateIaWasm(v4Compiled.bytes);
const v4Out = v4Rt.callEntry("main");
assert.equal(v4Out.trap, null);
assert.equal(v4Out.stdout, "2:19:42:true:2026-04-09T12:00:00Z\n");

// 11. v0.5 Features inside Browser Playground WASM (default/named args, f-string specs, Set<T>, sort/dedup, base64, math)
const v5Src = `
fn tag(name: str, val: f64, code: i64 = 7) -> str [pure] {
    f"[{code:03}] {name:<4} {val:.2f}"
}
pub fn main() [io] {
    let s: Set<i64> = set_new()
    let _ = s.insert(10)
    let _ = s.insert(20)
    let _ = s.insert(10)
    let xs = [4, 1, 4, 2].sort().dedup()
    let enc = base64_encode("hi")
    let rt = match base64_decode(enc) { ok(v) => v, err(_) => "" }
    let hyp = math_sqrt(9.0 + 16.0)
    let t = tag(val: 3.5, name: "ok")
    println(f"{t}|{s.len()}|{xs.sum()}|{rt}|{hyp:.1f}")
}
`;
const v5Compiled = callCompiler("ia_compile_wasm", v5Src);
assert.equal(v5Compiled.ok, true, "v0.5 snippet should compile inside browser WASM");
const v5Rt = await instantiateIaWasm(v5Compiled.bytes);
const v5Out = v5Rt.callEntry("main");
assert.equal(v5Out.trap, null);
assert.equal(v5Out.stdout, "[007] ok   3.50|2|7|hi|5.0\n");

console.log(
  `PASS: Browser Playground WASM (${(compilerBytes.length / 1024).toFixed(1)} KiB) verified end-to-end! ` +
  `transfer compile=${compileMs.toFixed(2)}ms, MVU hot-reload+schema-hydration=${reloadMs.toFixed(2)}ms`
);
