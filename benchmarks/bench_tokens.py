#!/usr/bin/env python3
"""
Milestone 5 — Empirical BPE Token Efficiency & `ia surface` Context Reduction Benchmark.

Compares identical programs across IA (.ia), Rust (.rs), TypeScript (.ts), and Python (.py),
and measures `ia surface` context compression across all flagship `.ia` examples.
Uses real `tiktoken` (`o200k_base` / `cl100k_base`) when installed, or falls back to a
transparent GPT-style subword regex estimator.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOKEN_DIR = ROOT / "benchmarks" / "programs" / "tokens"
EXAMPLES_DIR = ROOT / "examples"
OUT_JSON = ROOT / "benchmarks" / "results_tokens.json"


def find_ia_bin() -> list[str]:
    for rel in ["target/release/ia.exe", "target/release/ia", "target/debug/ia.exe", "target/debug/ia"]:
        p = ROOT / rel
        if p.exists():
            return [str(p)]
    return ["cargo", "run", "-q", "-p", "ia-cli", "--"]


def load_tokenizer():
    try:
        import tiktoken  # type: ignore

        enc = tiktoken.get_encoding("o200k_base")
        return "tiktoken:o200k_base", lambda text: len(enc.encode(text))
    except Exception:
        # Deterministic GPT-style pre-tokenization approximation (splits identifiers,
        # numeric literals, punctuation/operators, and newline/indent groups).
        pattern = re.compile(
            r"""'s|'t|'re|'ve|'m|'ll|'d| ?[A-Za-z_][A-Za-z0-9_]*| ?[0-9]{1,3}| ?[^\sA-Za-z0-9_]+|\s+(?!\S)|\s+"""
        )
        return "regex-bpe-approx", lambda text: len(pattern.findall(text))


def main() -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")

    tok_name, count_tokens = load_tokenizer()
    programs = ["transfer", "shapes_and_fib", "counter_mvu"]
    langs = [("IA (.ia)", "ia"), ("Rust (.rs)", "rs"), ("TypeScript (.ts)", "ts"), ("Python (.py)", "py")]

    comparison = []
    print(f"=== BPE Token Efficiency Benchmark (tokenizer: {tok_name}) ===\n")
    print(f"| Program | IA (.ia) | Rust (.rs) | TypeScript (.ts) | Python (.py) | IA vs Rust | IA vs TS | IA vs Py |")
    print(f"| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")

    totals = {ext: 0 for _, ext in langs}
    for prog in programs:
        row = {"program": prog, "counts": {}}
        for label, ext in langs:
            text = (TOKEN_DIR / f"{prog}.{ext}").read_text(encoding="utf-8")
            toks = count_tokens(text)
            row["counts"][ext] = {
                "tokens": toks,
                "chars": len(text),
                "lines": len(text.splitlines()),
            }
            totals[ext] += toks

        ia_t = row["counts"]["ia"]["tokens"]
        rs_t = row["counts"]["rs"]["tokens"]
        ts_t = row["counts"]["ts"]["tokens"]
        py_t = row["counts"]["py"]["tokens"]
        vs_rs = 100.0 * (ia_t - rs_t) / rs_t
        vs_ts = 100.0 * (ia_t - ts_t) / ts_t
        vs_py = 100.0 * (ia_t - py_t) / py_t
        row["delta_pct"] = {
            "vs_rs": round(vs_rs, 1),
            "vs_ts": round(vs_ts, 1),
            "vs_py": round(vs_py, 1),
        }
        comparison.append(row)
        print(
            f"| `{prog}` | **{ia_t}** | {rs_t} | {ts_t} | {py_t} | {vs_rs:+.1f}% | {vs_ts:+.1f}% | {vs_py:+.1f}% |"
        )

    tot_vs_rs = 100.0 * (totals["ia"] - totals["rs"]) / totals["rs"]
    tot_vs_ts = 100.0 * (totals["ia"] - totals["ts"]) / totals["ts"]
    tot_vs_py = 100.0 * (totals["ia"] - totals["py"]) / totals["py"]
    print(
        f"| **Total** | **{totals['ia']}** | {totals['rs']} | {totals['ts']} | {totals['py']} "
        f"| **{tot_vs_rs:+.1f}%** | **{tot_vs_ts:+.1f}%** | **{tot_vs_py:+.1f}%** |"
    )

    # Measure `ia surface` context compression across examples/*.ia
    ia_cmd = find_ia_bin()
    surface_rows = []
    print(f"\n=== LLM Context Compression (`ia surface`) ===\n")
    print(f"| File | Full Tokens | Surface Tokens | Token Reduction | Char Reduction |")
    print(f"| :--- | ---: | ---: | ---: | ---: |")

    for ia_file in sorted(EXAMPLES_DIR.glob("*.ia")):
        full_src = ia_file.read_text(encoding="utf-8")
        proc = subprocess.run(
            [*ia_cmd, "surface", str(ia_file)],
            cwd=ROOT,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=True,
        )
        # Drop the leading `// surface: ...` header line for fair token measurement
        surf_lines = [l for l in proc.stdout.splitlines() if not l.startswith("// surface:")]
        surf_src = "\n".join(surf_lines).strip() + "\n"

        full_t = count_tokens(full_src)
        surf_t = count_tokens(surf_src)
        tok_red = 100.0 * (1.0 - surf_t / full_t)
        char_red = 100.0 * (1.0 - len(surf_src) / len(full_src))
        surface_rows.append(
            {
                "file": f"examples/{ia_file.name}",
                "full_tokens": full_t,
                "surface_tokens": surf_t,
                "token_reduction_pct": round(tok_red, 1),
                "full_chars": len(full_src),
                "surface_chars": len(surf_src),
                "char_reduction_pct": round(char_red, 1),
            }
        )
        print(
            f"| `examples/{ia_file.name}` | {full_t} | **{surf_t}** | **-{tok_red:.1f}%** | -{char_red:.1f}% |"
        )

    payload = {
        "tokenizer": tok_name,
        "programs": comparison,
        "totals": totals,
        "surface_compression": surface_rows,
    }
    OUT_JSON.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print(f"\nSaved JSON report to {OUT_JSON.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
