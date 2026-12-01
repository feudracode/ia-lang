// Shared WebAssembly runtime & schema-aware @hot_reload MVU engine for IA (.ia).
// Used by both `ia dev` and the zero-backend Browser Playground.

const textDecoder = new TextDecoder("utf-8");
const textEncoder = new TextEncoder();

export function formatF64Canonical(v) {
  if (Number.isFinite(v) && Math.trunc(v) === v) {
    return v.toFixed(1);
  }
  return String(v);
}

export function readIaStr(memory, ptrBigInt) {
  const ptr = Number(ptrBigInt);
  if (!ptr || ptr < 0) return "";
  const view = new DataView(memory.buffer);
  if (ptr + 8 > memory.buffer.byteLength) return "";
  const len = Number(view.getBigInt64(ptr, true));
  if (len <= 0 || ptr + 8 + len > memory.buffer.byteLength) return "";
  return textDecoder.decode(new Uint8Array(memory.buffer, ptr + 8, len));
}

export function writeIaStr(instance, str) {
  const bytes = textEncoder.encode(str);
  const ptr = instance.exports.__ia_mvu_alloc_str(BigInt(bytes.length));
  const mem = new Uint8Array(instance.exports.memory.buffer);
  mem.set(bytes, Number(ptr) + 8);
  return ptr;
}

/**
 * Instantiate a compiled IA WASM binary with stdout/trap capture.
 */
export async function instantiateIaWasm(wasmBytes) {
  let stdout = "";
  let trap = null;
  let instanceRef = null;

  const imports = {
    env: {
      print_i64(v) {
        stdout += BigInt(v).toString();
      },
      print_u64(v) {
        stdout += BigInt.asUintN(64, BigInt(v)).toString();
      },
      print_f64(v) {
        stdout += formatF64Canonical(v);
      },
      print_bool(v) {
        stdout += BigInt(v) !== 0n ? "true" : "false";
      },
      print_str(ptr) {
        if (instanceRef) {
          stdout += readIaStr(instanceRef.exports.memory, ptr);
        }
      },
      print_newline() {
        stdout += "\n";
      },
      trap(ptr) {
        if (instanceRef) {
          trap = readIaStr(instanceRef.exports.memory, ptr);
        } else {
          trap = "runtime trap";
        }
      },
    },
  };

  const { instance } = await WebAssembly.instantiate(wasmBytes, imports);
  instanceRef = instance;

  return {
    instance,
    resetOutput() {
      stdout = "";
      trap = null;
    },
    getOutput() {
      return { stdout, trap };
    },
    callEntry(name) {
      stdout = "";
      trap = null;
      const fn = instance.exports[name];
      if (typeof fn !== "function") {
        return { stdout: "", trap: `export \`${name}\` not found` };
      }
      try {
        fn();
      } catch (err) {
        if (!trap) trap = err && err.message ? err.message : String(err);
      }
      return { stdout, trap };
    },
  };
}

// === Schema-aware @hot_reload state snapshot & hydration ===

function readTypedValue(memory, view, slotAddr, ty, meta) {
  if (typeof ty === "string") {
    switch (ty) {
      case "i64":
        return { kind: "i64", value: view.getBigInt64(slotAddr, true).toString() };
      case "u64":
        return { kind: "u64", value: view.getBigUint64(slotAddr, true).toString() };
      case "f64":
        return { kind: "f64", value: view.getFloat64(slotAddr, true) };
      case "bool":
        return { kind: "bool", value: view.getBigInt64(slotAddr, true) !== 0n };
      case "str":
      case "Html": {
        const ptr = view.getBigInt64(slotAddr, true);
        return { kind: ty, value: readIaStr(memory, ptr) };
      }
      default:
        return null;
    }
  }
  if (ty && ty.struct) {
    const ptr = Number(view.getBigInt64(slotAddr, true));
    return { kind: "struct", name: ty.struct, fields: readStruct(memory, ptr, ty.struct, meta) };
  }
  if (ty && ty.enum) {
    const ptr = Number(view.getBigInt64(slotAddr, true));
    const variants = (meta.enums && meta.enums[ty.enum]) || [];
    const tag = Number(view.getBigInt64(ptr, true));
    const variant = variants.find((v) => v.tag === tag);
    if (!variant) return null;
    const args = variant.fields.map((ft, idx) =>
      readTypedValue(memory, view, ptr + (idx + 1) * 8, ft, meta)
    );
    return { kind: "enum", name: ty.enum, variant: variant.name, args };
  }
  if (ty && ty.option) {
    const ptr = Number(view.getBigInt64(slotAddr, true));
    const tag = Number(view.getBigInt64(ptr, true));
    if (tag === 1) return { kind: "option", some: false };
    return {
      kind: "option",
      some: true,
      value: readTypedValue(memory, view, ptr + 8, ty.option, meta),
    };
  }
  if (ty && ty.result) {
    const ptr = Number(view.getBigInt64(slotAddr, true));
    const tag = Number(view.getBigInt64(ptr, true));
    const innerTy = tag === 0 ? ty.result[0] : ty.result[1];
    return {
      kind: "result",
      ok: tag === 0,
      value: readTypedValue(memory, view, ptr + 8, innerTy, meta),
    };
  }
  if (ty && ty.list) {
    const ptr = Number(view.getBigInt64(slotAddr, true));
    const len = Number(view.getBigInt64(ptr, true));
    const dataPtr = Number(view.getBigInt64(ptr + 16, true));
    const items = [];
    for (let i = 0; i < len; i++) {
      items.push(readTypedValue(memory, view, dataPtr + i * 8, ty.list, meta));
    }
    return { kind: "list", items };
  }
  return null;
}

function readStruct(memory, structPtr, structName, meta) {
  const fieldsMeta = (meta.structs && meta.structs[structName]) || [];
  const view = new DataView(memory.buffer);
  const out = {};
  for (const f of fieldsMeta) {
    out[f.name] = readTypedValue(memory, view, structPtr + f.offset, f.type, meta);
  }
  return out;
}

function writeTypedValue(instance, slotAddr, snap, ty, meta) {
  if (!snap) return false;
  const alloc = instance.exports.__ia_mvu_alloc;
  if (typeof ty === "string") {
    const view = new DataView(instance.exports.memory.buffer);
    if (ty === "i64" && snap.kind === "i64") {
      view.setBigInt64(slotAddr, BigInt(snap.value), true);
      return true;
    }
    if (ty === "u64" && snap.kind === "u64") {
      view.setBigUint64(slotAddr, BigInt(snap.value), true);
      return true;
    }
    if (ty === "f64" && snap.kind === "f64") {
      view.setFloat64(slotAddr, Number(snap.value), true);
      return true;
    }
    if (ty === "bool" && snap.kind === "bool") {
      view.setBigInt64(slotAddr, snap.value ? 1n : 0n, true);
      return true;
    }
    if ((ty === "str" || ty === "Html") && (snap.kind === "str" || snap.kind === "Html")) {
      const sPtr = writeIaStr(instance, String(snap.value));
      new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, sPtr, true);
      return true;
    }
    return false;
  }

  if (ty && ty.struct && snap.kind === "struct") {
    const fieldsMeta = (meta.structs && meta.structs[ty.struct]) || [];
    const ptr = Number(alloc(BigInt(Math.max(1, fieldsMeta.length) * 8)));
    for (const f of fieldsMeta) {
      if (snap.fields && Object.prototype.hasOwnProperty.call(snap.fields, f.name)) {
        writeTypedValue(instance, ptr + f.offset, snap.fields[f.name], f.type, meta);
      }
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(ptr), true);
    return true;
  }

  if (ty && ty.enum && snap.kind === "enum") {
    const variants = (meta.enums && meta.enums[ty.enum]) || [];
    const variant = variants.find((v) => v.name === snap.variant);
    if (!variant || variant.fields.length !== snap.args.length) return false;
    const ptr = Number(alloc(BigInt((variant.fields.length + 1) * 8)));
    new DataView(instance.exports.memory.buffer).setBigInt64(ptr, BigInt(variant.tag), true);
    for (let i = 0; i < variant.fields.length; i++) {
      writeTypedValue(instance, ptr + (i + 1) * 8, snap.args[i], variant.fields[i], meta);
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(ptr), true);
    return true;
  }

  if (ty && ty.option && snap.kind === "option") {
    const ptr = Number(alloc(snap.some ? 16n : 8n));
    new DataView(instance.exports.memory.buffer).setBigInt64(ptr, snap.some ? 0n : 1n, true);
    if (snap.some) {
      writeTypedValue(instance, ptr + 8, snap.value, ty.option, meta);
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(ptr), true);
    return true;
  }

  if (ty && ty.result && snap.kind === "result") {
    const ptr = Number(alloc(16n));
    new DataView(instance.exports.memory.buffer).setBigInt64(ptr, snap.ok ? 0n : 1n, true);
    writeTypedValue(instance, ptr + 8, snap.value, snap.ok ? ty.result[0] : ty.result[1], meta);
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(ptr), true);
    return true;
  }

  if (ty && ty.list && snap.kind === "list" && Array.isArray(snap.items)) {
    const len = snap.items.length;
    const cap = Math.max(4, len);
    const hdr = Number(alloc(24n));
    const data = Number(alloc(BigInt(cap * 8)));
    const view = new DataView(instance.exports.memory.buffer);
    view.setBigInt64(hdr, BigInt(len), true);
    view.setBigInt64(hdr + 8, BigInt(cap), true);
    view.setBigInt64(hdr + 16, BigInt(data), true);
    for (let i = 0; i < len; i++) {
      writeTypedValue(instance, data + i * 8, snap.items[i], ty.list, meta);
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(hdr), true);
    return true;
  }

  return false;
}

/**
 * Snapshot the live @hot_reload MVU State into a plain JSON-serializable structure.
 */
export function snapshotMvuState(instance, statePtr, meta) {
  if (!meta || !meta.state_struct) return null;
  return {
    struct: meta.state_struct,
    fields: readStruct(instance.exports.memory, Number(statePtr), meta.state_struct, meta),
  };
}

/**
 * Pretty plain-JS projection of a snapshot for State Inspector panels.
 */
export function snapshotToPlainJson(snap) {
  if (!snap) return null;
  if (snap.fields) {
    const res = {};
    for (const [k, v] of Object.entries(snap.fields)) {
      res[k] = projectVal(v);
    }
    return res;
  }
  return projectVal(snap);
}

function projectVal(v) {
  if (!v) return null;
  switch (v.kind) {
    case "i64":
    case "u64":
      return Number.isSafeInteger(Number(v.value)) ? Number(v.value) : v.value;
    case "f64":
    case "bool":
    case "str":
    case "Html":
      return v.value;
    case "struct": {
      const o = {};
      for (const [k, fv] of Object.entries(v.fields || {})) o[k] = projectVal(fv);
      return o;
    }
    case "enum":
      return v.args && v.args.length > 0
        ? { [v.variant]: v.args.map(projectVal) }
        : v.variant;
    case "option":
      return v.some ? projectVal(v.value) : null;
    case "result":
      return v.ok ? { ok: projectVal(v.value) } : { err: projectVal(v.value) };
    case "list":
      return (v.items || []).map(projectVal);
    default:
      return v;
  }
}

/**
 * Hydrate matching fields from a previous snapshot into a freshly initialized v2 State.
 * Newly added fields keep their init() default values!
 */
export function hydrateMvuState(instance, freshStatePtr, snapshot, meta) {
  if (!snapshot || !meta || !meta.state_struct || !meta.hot_reload) {
    return { hydrated: 0 };
  }
  const fieldsMeta = (meta.structs && meta.structs[meta.state_struct]) || [];
  let hydrated = 0;
  for (const f of fieldsMeta) {
    if (snapshot.fields && Object.prototype.hasOwnProperty.call(snapshot.fields, f.name)) {
      if (
        writeTypedValue(
          instance,
          Number(freshStatePtr) + f.offset,
          snapshot.fields[f.name],
          f.type,
          meta
        )
      ) {
        hydrated++;
      }
    }
  }
  return { hydrated };
}

/**
 * High-level interactive MVU controller supporting <20ms hot reload with state preservation.
 */
export class MvuHost {
  constructor(mountEl, onStateChange) {
    this.mountEl = mountEl;
    this.onStateChange = onStateChange || (() => {});
    this.runtime = null;
    this.meta = null;
    this.statePtr = 0n;
    this.lastSnapshot = null;

    this.mountEl.addEventListener("click", (ev) => {
      const target = ev.target.closest("[data-ia-click]");
      if (!target || !this.runtime) return;
      const action = target.getAttribute("data-ia-click");
      if (!action) return;
      this.dispatch(action);
    });
  }

  async load(wasmBytes, preserveState = true) {
    // 1. Capture live state snapshot from previous module before swap
    if (preserveState && this.runtime && this.meta && this.meta.hot_reload) {
      this.lastSnapshot = snapshotMvuState(
        this.runtime.instance,
        this.statePtr,
        this.meta
      );
    }

    const rt = await instantiateIaWasm(wasmBytes);
    const exports = rt.instance.exports;
    if (typeof exports.__ia_mvu_init !== "function") {
      throw new Error("Compiled WASM module does not export MVU functions (init/update/view).");
    }

    const metaPtr = exports.__ia_mvu_meta();
    const meta = JSON.parse(readIaStr(exports.memory, metaPtr));
    const statePtr = exports.__ia_mvu_init();

    let preservedFields = 0;
    if (preserveState && this.lastSnapshot && meta.hot_reload) {
      const res = hydrateMvuState(rt.instance, statePtr, this.lastSnapshot, meta);
      preservedFields = res.hydrated;
    }

    this.runtime = rt;
    this.meta = meta;
    this.statePtr = statePtr;
    this.render();
    return { meta, preservedFields };
  }

  dispatch(actionStr) {
    if (!this.runtime) return;
    const inst = this.runtime.instance;
    const colonIdx = actionStr.indexOf(":");
    let actionName = actionStr;
    let argVal = 0n;
    if (colonIdx !== -1) {
      actionName = actionStr.slice(0, colonIdx);
      const rawArg = actionStr.slice(colonIdx + 1);
      if (/^-?\d+$/.test(rawArg)) {
        argVal = BigInt(rawArg);
      } else {
        argVal = writeIaStr(inst, rawArg);
      }
    }
    const actPtr = writeIaStr(inst, actionName);
    this.statePtr = inst.exports.__ia_mvu_dispatch(this.statePtr, actPtr, argVal);
    this.render();
  }

  render() {
    if (!this.runtime) return;
    const inst = this.runtime.instance;
    const htmlPtr = inst.exports.__ia_mvu_view(this.statePtr);
    const html = readIaStr(inst.exports.memory, htmlPtr);
    this.mountEl.innerHTML = html;

    const snap = snapshotMvuState(inst, this.statePtr, this.meta);
    this.lastSnapshot = snap;
    this.onStateChange(snapshotToPlainJson(snap), this.meta);
  }
}
