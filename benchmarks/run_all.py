#!/usr/bin/env python3
"""Run all Milestone 5 empirical benchmarks (Tokens, Execution Speed, AI Self-Healing)."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def main() -> int:
    scripts = [
        ROOT / "benchmarks" / "bench_tokens.py",
        ROOT / "benchmarks" / "bench_speed.py",
        ROOT / "benchmarks" / "bench_ai_accuracy.py",
    ]
    for script in scripts:
        print(f"\n{'=' * 72}\nRunning {script.relative_to(ROOT)}\n{'=' * 72}")
        subprocess.run([sys.executable, str(script)], cwd=ROOT, check=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
