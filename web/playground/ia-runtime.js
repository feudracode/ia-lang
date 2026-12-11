// Shared WebAssembly runtime & schema-aware @hot_reload MVU engine for IA (.ia).
// Used by both `ia dev` and the zero-backend Browser Playground.

const textDecoder = new TextDecoder("utf-8");
const textEncoder = new TextEncoder();
const f64ConvBuf = new ArrayBuffer(8);
const f64ConvView = new DataView(f64ConvBuf);

function f64ToI64Bits(num) {
  f64ConvView.setFloat64(0, num, true);
  return f64ConvView.getBigInt64(0, true);
}

function encodeEventArg(inst, rawArg, fieldTy) {
  if (typeof fieldTy !== "string") return 0n;
  const trimmed = rawArg.trim();
  switch (fieldTy) {
    case "i64":
      return /^-?\d+$/.test(trimmed) ? BigInt.asIntN(64, BigInt(trimmed)) : 0n;
    case "u64":
      return /^\d+$/.test(trimmed) ? BigInt.asIntN(64, BigInt(trimmed)) : 0n;
    case "f64": {
      const n = Number(trimmed);
      return Number.isFinite(n) ? f64ToI64Bits(n) : 0n;
    }
    case "bool": {
      const lower = trimmed.toLowerCase();
      return lower === "true" || lower === "1" ? 1n : 0n;
    }
    case "str":
    case "Html":
      return writeIaStr(inst, rawArg);
    default:
      return 0n;
  }
}

function splitEventArgs(rawArg, count) {
  if (count <= 1) return [rawArg];
  const parts = [];
  let start = 0;
  for (let i = 0; i < count - 1; i++) {
    const idx = rawArg.indexOf(",", start);
    if (idx === -1) {
      parts.push(rawArg.slice(start));
      start = rawArg.length;
      break;
    }
    parts.push(rawArg.slice(start, idx));
    start = idx + 1;
  }
  if (parts.length < count) {
    parts.push(rawArg.slice(start));
  }
  while (parts.length < count) parts.push("");
  return parts;
}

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
  let traceStack = [];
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
        let msg = instanceRef ? readIaStr(instanceRef.exports.memory, ptr) : "runtime trap";
        if (traceStack.length > 0) {
          msg += "\nstack backtrace:";
          for (let i = traceStack.length - 1, idx = 0; i >= 0; i--, idx++) {
            msg += `\n  ${idx}: ${traceStack[i]}`;
          }
        }
        trap = msg;
      },
      trace_push(ptr) {
        if (instanceRef && traceStack.length < 128) {
          traceStack.push(readIaStr(instanceRef.exports.memory, ptr));
        }
      },
      trace_pop() {
        traceStack.pop();
      },
      f64_to_str(v) {
        if (!instanceRef) return 0n;
        const s = formatF64Canonical(v);
        const bytes = textEncoder.encode(s);
        const alloc = instanceRef.exports.__ia_alloc;
        if (typeof alloc !== "function") return 0n;
        const ptr = alloc(BigInt(8 + bytes.length));
        const view = new DataView(instanceRef.exports.memory.buffer);
        view.setBigInt64(Number(ptr), BigInt(bytes.length), true);
        new Uint8Array(instanceRef.exports.memory.buffer).set(bytes, Number(ptr) + 8);
        return ptr;
      },
      clock_ms() {
        return BigInt(Date.now());
      },
      time_local_offset_min() {
        return BigInt(-new Date().getTimezoneOffset());
      },
      sleep_ms() {
        return 0n;
      },
      math_sin(x) { return Math.sin(x); },
      math_cos(x) { return Math.cos(x); },
      math_tan(x) { return Math.tan(x); },
      math_pow(a, b) { return Math.pow(a, b); },
      math_log(x) { return Math.log(x); },
      math_exp(x) { return Math.exp(x); },
      gzip_compress() {
        return writeSandboxErr(instanceRef, "gzip unavailable in browser sandbox");
      },
      gzip_decompress() {
        return writeSandboxErr(instanceRef, "gzip unavailable in browser sandbox");
      },
      stdin_read_line() {
        return writeSandboxErr(instanceRef, "stdin unavailable in browser sandbox");
      },
      cmd_run() {
        return writeSandboxErr(instanceRef, "subprocesses unavailable in browser sandbox");
      },
      fs_mkdir() {
        return writeSandboxErr(instanceRef, "filesystem write unavailable in browser sandbox");
      },
      fs_walk_dir() {
        return writeSandboxErr(instanceRef, "filesystem walk unavailable in browser sandbox");
      },
      fs_is_dir() {
        return 0n;
      },
      http_try_accept() {
        return writeSandboxNone(instanceRef);
      },
      net_http_put() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      net_http_patch() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      net_http_delete() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      net_http_request() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      http_req_header() {
        return writeSandboxNone(instanceRef);
      },
      http_req_query() {
        return writeSandboxStr(instanceRef, "");
      },
      http_req_query_param() {
        return writeSandboxNone(instanceRef);
      },
      http_respond_headers() {
        return writeSandboxErr(instanceRef, "TCP listeners unavailable in browser sandbox");
      },
      ws_connect() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      ws_send() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      ws_recv() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      ws_close() {
        return 0n;
      },
      http_upgrade_ws() {
        return writeSandboxErr(instanceRef, "TCP listeners unavailable in browser sandbox");
      },
      db_open() {
        return writeSandboxErr(instanceRef, "SQLite unavailable in browser sandbox");
      },
      db_exec() {
        return writeSandboxErr(instanceRef, "SQLite unavailable in browser sandbox");
      },
      db_exec_params() {
        return writeSandboxErr(instanceRef, "SQLite unavailable in browser sandbox");
      },
      db_query() {
        return writeSandboxErr(instanceRef, "SQLite unavailable in browser sandbox");
      },
      db_query_params() {
        return writeSandboxErr(instanceRef, "SQLite unavailable in browser sandbox");
      },
      db_close() {
        return 0n;
      },
      args_len() {
        return 0n;
      },
      args_get() {
        return writeSandboxNone(instanceRef);
      },
      env_get() {
        return writeSandboxNone(instanceRef);
      },
      fs_exists() {
        return 0n;
      },
      fs_read() {
        return writeSandboxErr(instanceRef, "filesystem unavailable in browser sandbox");
      },
      fs_write() {
        return writeSandboxErr(instanceRef, "filesystem unavailable in browser sandbox");
      },
      fs_remove() {
        return writeSandboxErr(instanceRef, "filesystem unavailable in browser sandbox");
      },
      net_http_get() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      net_http_post() {
        return writeSandboxErr(instanceRef, "raw sockets unavailable in browser sandbox");
      },
      fs_list_dir() {
        return writeSandboxErr(instanceRef, "filesystem unavailable in browser sandbox");
      },
      http_listen() {
        return writeSandboxErr(instanceRef, "TCP listeners unavailable in browser sandbox");
      },
      http_local_port() {
        return 0n;
      },
      http_accept() {
        return writeSandboxErr(instanceRef, "TCP listeners unavailable in browser sandbox");
      },
      http_req_method() {
        return writeSandboxStr(instanceRef, "");
      },
      http_req_path() {
        return writeSandboxStr(instanceRef, "");
      },
      http_req_body() {
        return writeSandboxStr(instanceRef, "");
      },
      http_respond() {
        return writeSandboxErr(instanceRef, "TCP listeners unavailable in browser sandbox");
      },
      http_close() {
        return 0n;
      },
      storage_set(kPtr, vPtr) {
        if (!instanceRef) return 0n;
        const k = readIaStr(instanceRef.exports.memory, kPtr);
        const v = readIaStr(instanceRef.exports.memory, vPtr);
        if (typeof globalThis.localStorage !== "undefined") {
          try {
            globalThis.localStorage.setItem(`ia_storage:${k}`, v);
            return 0n;
          } catch (_) {}
        }
        memStorage.set(k, v);
        return 0n;
      },
      storage_get(kPtr) {
        if (!instanceRef) return 0n;
        const k = readIaStr(instanceRef.exports.memory, kPtr);
        let found = null;
        if (typeof globalThis.localStorage !== "undefined") {
          try {
            found = globalThis.localStorage.getItem(`ia_storage:${k}`);
          } catch (_) {}
        }
        if (found === null) {
          found = memStorage.has(k) ? memStorage.get(k) : null;
        }
        if (found === null || found === undefined) {
          return writeSandboxNone(instanceRef);
        }
        const sPtr = writeSandboxStr(instanceRef, String(found));
        return writeSandboxTagged1(instanceRef, 0n, sPtr);
      },
      storage_remove(kPtr) {
        if (!instanceRef) return 0n;
        const k = readIaStr(instanceRef.exports.memory, kPtr);
        if (typeof globalThis.localStorage !== "undefined") {
          try {
            globalThis.localStorage.removeItem(`ia_storage:${k}`);
          } catch (_) {}
        }
        memStorage.delete(k);
        return 0n;
      },
    },
    c_extern: {
      sqrt(x) { return Math.sqrt(x); },
      sin(x) { return Math.sin(x); },
      cos(x) { return Math.cos(x); },
      floor(x) { return Math.floor(x); },
      ceil(x) { return Math.ceil(x); },
      fabs(x) { return Math.abs(x); },
      pow(a, b) { return Math.pow(a, b); },
      labs(x) { const v = BigInt(x); return v < 0n ? -v : v; },
      strlen(ptr) {
        if (!instanceRef || !ptr) return 0n;
        const mem = new Uint8Array(instanceRef.exports.memory.buffer);
        let i = Number(ptr);
        let len = 0n;
        while (i < mem.length && mem[i] !== 0) {
          i++;
          len++;
        }
        return len;
      },
      memcmp(a, b, n) {
        if (!instanceRef || n <= 0n || a === b) return 0n;
        const mem = new Uint8Array(instanceRef.exports.memory.buffer);
        const ua = Number(a), ub = Number(b), un = Number(n);
        for (let i = 0; i < un; i++) {
          const da = mem[ua + i] || 0;
          const db = mem[ub + i] || 0;
          if (da !== db) return da < db ? -1n : 1n;
        }
        return 0n;
      },
    },
  };

  const memStorage = new Map();

  function writeSandboxStr(inst, msg) {
    if (!inst || typeof inst.exports.__ia_alloc !== "function") return 0n;
    const bytes = textEncoder.encode(msg);
    const sptr = inst.exports.__ia_alloc(BigInt(8 + bytes.length));
    const view = new DataView(inst.exports.memory.buffer);
    view.setBigInt64(Number(sptr), BigInt(bytes.length), true);
    new Uint8Array(inst.exports.memory.buffer).set(bytes, Number(sptr) + 8);
    return sptr;
  }

  function writeSandboxTagged1(inst, tag, valPtr) {
    if (!inst || typeof inst.exports.__ia_alloc !== "function") return 0n;
    const rptr = inst.exports.__ia_alloc(16n);
    const view = new DataView(inst.exports.memory.buffer);
    view.setBigInt64(Number(rptr), tag, true);
    view.setBigInt64(Number(rptr) + 8, valPtr, true);
    return rptr;
  }

  function writeSandboxNone(inst) {
    if (!inst || typeof inst.exports.__ia_alloc !== "function") return 0n;
    const ptr = inst.exports.__ia_alloc(8n);
    new DataView(inst.exports.memory.buffer).setBigInt64(Number(ptr), 1n, true);
    return ptr;
  }

  function writeSandboxErr(inst, msg) {
    const sptr = writeSandboxStr(inst, msg);
    return writeSandboxTagged1(inst, 1n, sptr);
  }

  const { instance } = await WebAssembly.instantiate(wasmBytes, imports);
  instanceRef = instance;

  return {
    instance,
    resetOutput() {
      stdout = "";
      trap = null;
      traceStack = [];
    },
    getOutput() {
      return { stdout, trap };
    },
    callEntry(name) {
      stdout = "";
      trap = null;
      traceStack = [];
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
  if (ty && ty.set) {
    const ptr = Number(view.getBigInt64(slotAddr, true));
    const len = Number(view.getBigInt64(ptr, true));
    const keysPtr = Number(view.getBigInt64(ptr + 16, true));
    const items = [];
    for (let i = 0; i < len; i++) {
      items.push(readTypedValue(memory, view, keysPtr + i * 8, ty.set, meta));
    }
    return { kind: "set", items };
  }
  if (ty && Array.isArray(ty.tuple)) {
    const ptr = Number(view.getBigInt64(slotAddr, true));
    const items = ty.tuple.map((et, idx) =>
      readTypedValue(memory, view, ptr + idx * 8, et, meta)
    );
    return { kind: "tuple", items };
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

function writeTypedValue(instance, slotAddr, snap, ty, meta, existingSlotValid = false) {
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
    if (existingSlotValid) {
      const existingPtr = Number(
        new DataView(instance.exports.memory.buffer).getBigInt64(slotAddr, true)
      );
      if (existingPtr > 0) {
        let anyHydrated = fieldsMeta.length === 0;
        for (const f of fieldsMeta) {
          if (snap.fields && Object.prototype.hasOwnProperty.call(snap.fields, f.name)) {
            if (
              writeTypedValue(instance, existingPtr + f.offset, snap.fields[f.name], f.type, meta, true)
            ) {
              anyHydrated = true;
            }
          }
        }
        return anyHydrated;
      }
    }
    // Allocating a brand-new struct (no fresh init() defaults): require ALL fields to hydrate cleanly
    // so we never commit uninitialized null pointers for newly added/changed fields.
    for (const f of fieldsMeta) {
      if (!snap.fields || !Object.prototype.hasOwnProperty.call(snap.fields, f.name)) {
        return false;
      }
    }
    const ptr = Number(alloc(BigInt(Math.max(1, fieldsMeta.length) * 8)));
    for (const f of fieldsMeta) {
      if (!writeTypedValue(instance, ptr + f.offset, snap.fields[f.name], f.type, meta, false)) {
        return false;
      }
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(ptr), true);
    return true;
  }

  if (ty && ty.enum && snap.kind === "enum") {
    const variants = (meta.enums && meta.enums[ty.enum]) || [];
    const variant = variants.find((v) => v.name === snap.variant);
    if (!variant || !Array.isArray(snap.args) || variant.fields.length !== snap.args.length) {
      return false;
    }
    const ptr = Number(alloc(BigInt((variant.fields.length + 1) * 8)));
    new DataView(instance.exports.memory.buffer).setBigInt64(ptr, BigInt(variant.tag), true);
    for (let i = 0; i < variant.fields.length; i++) {
      if (!writeTypedValue(instance, ptr + (i + 1) * 8, snap.args[i], variant.fields[i], meta, false)) {
        return false;
      }
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(ptr), true);
    return true;
  }

  if (ty && ty.option && snap.kind === "option") {
    const ptr = Number(alloc(snap.some ? 16n : 8n));
    new DataView(instance.exports.memory.buffer).setBigInt64(ptr, snap.some ? 0n : 1n, true);
    if (snap.some) {
      if (!writeTypedValue(instance, ptr + 8, snap.value, ty.option, meta, false)) {
        return false;
      }
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(ptr), true);
    return true;
  }

  if (ty && Array.isArray(ty.tuple) && snap.kind === "tuple") {
    const elems = snap.items || [];
    if (elems.length !== ty.tuple.length) return false;
    const ptr = Number(alloc(BigInt(Math.max(1, elems.length) * 8)));
    for (let i = 0; i < elems.length; i++) {
      if (!writeTypedValue(instance, ptr + i * 8, elems[i], ty.tuple[i], meta, false)) {
        return false;
      }
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(ptr), true);
    return true;
  }

  if (ty && ty.result && snap.kind === "result") {
    const ptr = Number(alloc(16n));
    new DataView(instance.exports.memory.buffer).setBigInt64(ptr, snap.ok ? 0n : 1n, true);
    if (
      !writeTypedValue(
        instance,
        ptr + 8,
        snap.value,
        snap.ok ? ty.result[0] : ty.result[1],
        meta,
        false
      )
    ) {
      return false;
    }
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
      if (!writeTypedValue(instance, data + i * 8, snap.items[i], ty.list, meta, false)) {
        return false;
      }
    }
    new DataView(instance.exports.memory.buffer).setBigInt64(slotAddr, BigInt(hdr), true);
    return true;
  }

  if (ty && ty.set && snap.kind === "set" && Array.isArray(snap.items)) {
    const len = snap.items.length;
    const cap = Math.max(8, len);
    const hdr = Number(alloc(32n));
    const kp = Number(alloc(BigInt(cap * 8)));
    const vp = Number(alloc(BigInt(cap * 8)));
    const view = new DataView(instance.exports.memory.buffer);
    view.setBigInt64(hdr, BigInt(len), true);
    view.setBigInt64(hdr + 8, BigInt(cap), true);
    view.setBigInt64(hdr + 16, BigInt(kp), true);
    view.setBigInt64(hdr + 24, BigInt(vp), true);
    for (let i = 0; i < len; i++) {
      if (!writeTypedValue(instance, kp + i * 8, snap.items[i], ty.set, meta, false)) {
        return false;
      }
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
    case "tuple":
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
          meta,
          true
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
  constructor(mountEl, onStateChange, onError) {
    this.mountEl = mountEl;
    this.onStateChange = onStateChange || (() => {});
    this.onError = onError || (() => {});
    this.runtime = null;
    this.meta = null;
    this.statePtr = 0n;
    this.lastSnapshot = null;

    this.mountEl.addEventListener("click", (ev) => {
      const target = ev.target && ev.target.closest ? ev.target.closest("[data-ia-click]") : null;
      if (!target || !this.runtime) return;
      const action = target.getAttribute("data-ia-click");
      if (!action) return;
      this.dispatch(action);
    });

    this.mountEl.addEventListener("input", (ev) => {
      const target = ev.target && ev.target.closest ? ev.target.closest("[data-ia-input]") : null;
      if (!target || !this.runtime) return;
      const action = target.getAttribute("data-ia-input");
      if (!action) return;
      const val = typeof target.value === "string" ? target.value : "";
      this.dispatch(`${action}:${val}`);
    });

    this.mountEl.addEventListener("keydown", (ev) => {
      if (ev.key !== "Enter") return;
      const target = ev.target && ev.target.closest ? ev.target.closest("[data-ia-submit]") : null;
      if (!target || !this.runtime) return;
      const action = target.getAttribute("data-ia-submit");
      if (!action) return;
      ev.preventDefault();
      this.dispatch(action);
    });

    this.mountEl.addEventListener("submit", (ev) => {
      const target = ev.target && ev.target.closest ? ev.target.closest("[data-ia-submit]") : null;
      if (!target || !this.runtime) return;
      const action = target.getAttribute("data-ia-submit");
      if (!action) return;
      ev.preventDefault();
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
    } else if (!preserveState) {
      this.lastSnapshot = null;
    }

    const rt = await instantiateIaWasm(wasmBytes);
    const exports = rt.instance.exports;
    if (typeof exports.__ia_mvu_init !== "function") {
      throw new Error("Compiled WASM module does not export MVU functions (init/update/view).");
    }

    const metaPtr = exports.__ia_mvu_meta();
    const meta = JSON.parse(readIaStr(exports.memory, metaPtr));

    let statePtr;
    rt.resetOutput();
    try {
      statePtr = exports.__ia_mvu_init();
    } catch (err) {
      const trapMsg = rt.getOutput().trap || (err && err.message) || String(err);
      throw new Error(`init() trapped: ${trapMsg}`);
    }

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
    const exports = inst.exports;
    const evTy = this.meta && this.meta.event_type;
    this.runtime.resetOutput();

    let nextState = this.statePtr;
    try {
      if (evTy === "str" || evTy === "Html") {
        // String events receive the complete action string untouched (colons preserved!).
        const actPtr = writeIaStr(inst, actionStr);
        nextState = exports.__ia_mvu_dispatch(this.statePtr, actPtr, 0n);
      } else if (evTy && evTy.enum) {
        const colonIdx = actionStr.indexOf(":");
        const variantName = colonIdx === -1 ? actionStr : actionStr.slice(0, colonIdx);
        const rawArg = colonIdx === -1 ? "" : actionStr.slice(colonIdx + 1);
        const variants = (this.meta.enums && this.meta.enums[evTy.enum]) || [];
        const variant = variants.find((v) => v.name === variantName);

        if (!variant) {
          return;
        }
        if (variant.fields.length === 0) {
          const actPtr = writeIaStr(inst, variantName);
          nextState = exports.__ia_mvu_dispatch(this.statePtr, actPtr, 0n);
        } else if (variant.fields.length === 1) {
          const argVal = encodeEventArg(inst, rawArg, variant.fields[0]);
          const actPtr = writeIaStr(inst, variantName);
          nextState = exports.__ia_mvu_dispatch(this.statePtr, actPtr, argVal);
        } else if (typeof exports.__ia_mvu_update === "function") {
          const parts = splitEventArgs(rawArg, variant.fields.length);
          const evPtr = Number(exports.__ia_mvu_alloc(BigInt((variant.fields.length + 1) * 8)));
          new DataView(exports.memory.buffer).setBigInt64(evPtr, BigInt(variant.tag), true);
          for (let i = 0; i < variant.fields.length; i++) {
            const encoded = encodeEventArg(inst, parts[i], variant.fields[i]);
            new DataView(exports.memory.buffer).setBigInt64(evPtr + (i + 1) * 8, encoded, true);
          }
          nextState = exports.__ia_mvu_update(this.statePtr, BigInt(evPtr));
        } else {
          const argVal = encodeEventArg(inst, rawArg, variant.fields[0]);
          const actPtr = writeIaStr(inst, variantName);
          nextState = exports.__ia_mvu_dispatch(this.statePtr, actPtr, argVal);
        }
      } else if (typeof exports.__ia_mvu_update === "function" && typeof evTy === "string") {
        if (evTy === "f64") {
          const n = Number(actionStr.trim());
          nextState = exports.__ia_mvu_update(this.statePtr, Number.isFinite(n) ? n : 0.0);
        } else {
          const argVal = encodeEventArg(inst, actionStr, evTy);
          nextState = exports.__ia_mvu_update(this.statePtr, argVal);
        }
      } else {
        const actPtr = writeIaStr(inst, actionStr);
        nextState = exports.__ia_mvu_dispatch(this.statePtr, actPtr, 0n);
      }
    } catch (err) {
      const trapMsg = this.runtime.getOutput().trap || (err && err.message) || String(err);
      this.onError(`update() trapped: ${trapMsg}`);
      return;
    }

    this.statePtr = nextState;
    this.render();
  }

  render() {
    if (!this.runtime) return;
    const inst = this.runtime.instance;
    this.runtime.resetOutput();
    let htmlPtr;
    try {
      htmlPtr = inst.exports.__ia_mvu_view(this.statePtr);
    } catch (err) {
      const trapMsg = this.runtime.getOutput().trap || (err && err.message) || String(err);
      this.onError(`view() trapped: ${trapMsg}`);
      return;
    }
    let focusInfo = null;
    if (typeof document !== "undefined") {
      const active = document.activeElement;
      if (active && this.mountEl.contains && this.mountEl.contains(active)) {
        const key = active.getAttribute ? active.getAttribute("data-ia-input") : null;
        if (key) {
          focusInfo = {
            key,
            start: typeof active.selectionStart === "number" ? active.selectionStart : null,
            end: typeof active.selectionEnd === "number" ? active.selectionEnd : null,
          };
        }
      }
    }

    const html = readIaStr(inst.exports.memory, htmlPtr);
    this.mountEl.innerHTML = html;

    if (focusInfo && this.mountEl.querySelectorAll) {
      const candidates = this.mountEl.querySelectorAll("[data-ia-input]");
      for (const el of candidates) {
        if (el.getAttribute && el.getAttribute("data-ia-input") === focusInfo.key) {
          if (typeof el.focus === "function") el.focus();
          if (
            focusInfo.start !== null &&
            focusInfo.end !== null &&
            typeof el.setSelectionRange === "function"
          ) {
            try {
              el.setSelectionRange(focusInfo.start, focusInfo.end);
            } catch (_) {}
          }
          break;
        }
      }
    }

    const snap = snapshotMvuState(inst, this.statePtr, this.meta);
    this.lastSnapshot = snap;
    this.onStateChange(snapshotToPlainJson(snap), this.meta);
  }
}
