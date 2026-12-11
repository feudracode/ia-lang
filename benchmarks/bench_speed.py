#!/usr/bin/env python3
"""
Milestone 5 — Reproducible Execution Speed Benchmark.

Measures wall-clock execution latency (median of N trials) across:
  - IA (Cranelift Native AOT)
  - IA (WebAssembly via Wasmtime CLI / Node.js V8 WASM)
  - Rust (`rustc -O`)
  - Node.js (V8)
  - Python 3

Every runtime's stdout checksum is strictly asserted identical to guarantee fairness.
"""

from __future__ import annotations

import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SPEED_DIR = ROOT / "benchmarks" / "programs" / "speed"
OUT_JSON = ROOT / "benchmarks" / "results_speed.json"

NODE_WASM_RUNNER = """
import fs from "node:fs";
const bytes = fs.readFileSync(process.argv[2]);
let out = "";
let inst;
const dec = new TextDecoder();
const { instance } = await WebAssembly.instantiate(bytes, {
  env: {
    print_i64(v) { out += BigInt(v).toString(); },
    print_u64(v) { out += BigInt.asUintN(64, BigInt(v)).toString(); },
    print_f64(v) { out += String(v); },
    print_bool(v) { out += v !== 0n ? "true" : "false"; },
    print_str(p) {
      const mem = inst.exports.memory.buffer;
      const len = Number(new DataView(mem).getBigInt64(Number(p), true));
      out += dec.decode(new Uint8Array(mem, Number(p) + 8, len));
    },
    print_newline() { out += "\\n"; },
    trap(p) { throw new Error("trap"); },
  }
});
inst = instance;
inst.exports.main();
process.stdout.write(out);
"""


def ensure_release_ia() -> Path:
    print("Building release `ia` CLI (`cargo build --release -p ia-cli`)...")
    subprocess.run(
        ["cargo", "build", "--release", "-p", "ia-cli"],
        cwd=ROOT,
        check=True,
    )
    exe = ROOT / "target" / "release" / ("ia.exe" if os.name == "nt" else "ia")
    assert exe.exists(), f"missing {exe}"
    return exe


def measure_cmd(cmd: list[str], runs: int = 5, warmup: int = 1) -> tuple[str, dict]:
    expected = None
    for _ in range(warmup):
        p = subprocess.run(cmd, capture_output=True, text=True, check=True)
        expected = p.stdout.strip()

    times_ms = []
    for _ in range(runs):
        t0 = time.perf_counter()
        p = subprocess.run(cmd, capture_output=True, text=True, check=True)
        dt = (time.perf_counter() - t0) * 1000.0
        out = p.stdout.strip()
        assert out == expected, f"non-deterministic stdout: {out!r} != {expected!r}"
        times_ms.append(dt)

    return expected or "", {
        "median_ms": round(statistics.median(times_ms), 2),
        "min_ms": round(min(times_ms), 2),
        "mean_ms": round(statistics.mean(times_ms), 2),
        "samples_ms": [round(x, 2) for x in times_ms],
    }


def main() -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")

    ia_bin = ensure_release_ia()
    has_rustc = shutil.which("rustc") is not None
    has_node = shutil.which("node") is not None

    workloads = ["fib35", "loop_sum", "arena_buf", "strings", "pipeline", "wordcount", "structs"]
    results = []

    with tempfile.TemporaryDirectory(prefix="ia_bench_") as tmp_s:
        tmp = Path(tmp_s)
        wasm_runner_js = tmp / "run_wasm.mjs"
        wasm_runner_js.write_text(NODE_WASM_RUNNER, encoding="utf-8")

        print("\n=== Execution Speed Benchmark (median ms, lower is faster) ===\n")
        print(
            "| Workload | Checksum | IA Native (Cranelift) | IA WASM (Wasmtime) | IA WASM (V8/Node) | Rust (`-O`) | Node.js (JS) | Python 3 | IA Native vs Python |"
        )
        print("| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")

        for name in workloads:
            ia_src = SPEED_DIR / f"{name}.ia"
            rs_src = SPEED_DIR / f"{name}.rs"
            js_src = SPEED_DIR / f"{name}.js"
            py_src = SPEED_DIR / f"{name}.py"

            # Build IA Native AOT executable & IA .wasm module
            ia_native_bin = tmp / (f"{name}_ia.exe" if os.name == "nt" else f"{name}_ia")
            ia_wasm_file = tmp / f"{name}.wasm"
            subprocess.run(
                [str(ia_bin), "build", "--target", "native", str(ia_src), "-o", str(ia_native_bin)],
                check=True,
                capture_output=True,
            )
            subprocess.run(
                [str(ia_bin), "build", "--target", "wasm", str(ia_src), "-o", str(ia_wasm_file)],
                check=True,
                capture_output=True,
            )

            entry = {"workload": name, "runtimes": {}}

            # 1. IA Native (Cranelift AOT)
            out_ia_nat, stats_ia_nat = measure_cmd([str(ia_native_bin)], runs=5)
            entry["checksum"] = out_ia_nat
            entry["runtimes"]["ia_native"] = stats_ia_nat

            # 2. IA WASM (via `ia run --target wasm`, includes compile+Wasmtime)
            out_ia_wasm, stats_ia_wasm = measure_cmd([str(ia_bin), "run", "--target", "wasm", str(ia_src)], runs=5)
            assert out_ia_wasm == out_ia_nat, f"checksum mismatch IA WASM: {out_ia_wasm} != {out_ia_nat}"
            entry["runtimes"]["ia_wasm_wasmtime"] = stats_ia_wasm

            # 3. IA WASM (precompiled .wasm executed in Node V8)
            stats_ia_v8 = None
            if has_node:
                out_v8, stats_ia_v8 = measure_cmd(["node", str(wasm_runner_js), str(ia_wasm_file)], runs=5)
                assert out_v8 == out_ia_nat, f"checksum mismatch IA WASM V8: {out_v8} != {out_ia_nat}"
                entry["runtimes"]["ia_wasm_v8"] = stats_ia_v8

            # 4. Rust (`rustc -O`)
            stats_rs = None
            if has_rustc:
                rs_bin = tmp / (f"{name}_rs.exe" if os.name == "nt" else f"{name}_rs")
                subprocess.run(
                    ["rustc", "--edition=2024", "-O", str(rs_src), "-o", str(rs_bin)],
                    check=True,
                    capture_output=True,
                )
                out_rs, stats_rs = measure_cmd([str(rs_bin)], runs=5)
                assert out_rs == out_ia_nat, f"checksum mismatch Rust: {out_rs} != {out_ia_nat}"
                entry["runtimes"]["rust_opt"] = stats_rs

            # 5. Node.js (JS)
            stats_js = None
            if has_node:
                out_js, stats_js = measure_cmd(["node", str(js_src)], runs=5)
                assert out_js == out_ia_nat, f"checksum mismatch Node.js: {out_js} != {out_ia_nat}"
                entry["runtimes"]["nodejs"] = stats_js

            # 6. Python 3
            py_runs = 3 if name in ("fib35", "loop_sum", "structs", "pipeline") else 5
            out_py, stats_py = measure_cmd([sys.executable, str(py_src)], runs=py_runs, warmup=1)
            assert out_py == out_ia_nat, f"checksum mismatch Python: {out_py} != {out_ia_nat}"
            entry["runtimes"]["python"] = stats_py

            speedup_vs_py = stats_py["median_ms"] / max(stats_ia_nat["median_ms"], 0.01)
            entry["ia_native_vs_python_x"] = round(speedup_vs_py, 1)
            results.append(entry)

            fmt = lambda d: f"{d['median_ms']:.2f} ms" if d else "n/a"
            print(
                f"| `{name}` | `{out_ia_nat}` | **{fmt(stats_ia_nat)}** | {fmt(stats_ia_wasm)} "
                f"| {fmt(stats_ia_v8)} | {fmt(stats_rs)} | {fmt(stats_js)} | {fmt(stats_py)} "
                f"| **{speedup_vs_py:.1f}x faster** |"
            )

    payload = {
        "platform": platform.platform(),
        "machine": platform.machine(),
        "python_version": platform.python_version(),
        "workloads": results,
    }
    OUT_JSON.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print(f"\nSaved JSON report to {OUT_JSON.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
