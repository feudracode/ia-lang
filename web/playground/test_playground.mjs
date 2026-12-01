// End-to-end verification of the zero-backend Browser Playground WASM compiler
// and the schema-aware @hot_reload MVU engine in Node.js (V8 WebAssembly).

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  instantiateIaWasm,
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
const compileMs = performance.now() - t0;
assert.equal(transferWasm.ok, true, "transfer.ia should compile inside browser WASM");
assert.ok(compileMs < 50, `expected fast in-WASM compile, took ${compileMs.toFixed(2)}ms`);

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

console.log(
  `PASS: Browser Playground WASM (${(compilerBytes.length / 1024).toFixed(1)} KiB) verified end-to-end! ` +
  `transfer compile=${compileMs.toFixed(2)}ms, MVU hot-reload+schema-hydration=${reloadMs.toFixed(2)}ms`
);
