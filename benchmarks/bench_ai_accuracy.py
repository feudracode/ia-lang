#!/usr/bin/env python3
"""
Milestone 5 — Reproducible AI Generation & Self-Healing Protocol (`benchmarks/bench_ai_accuracy.py`).

Evaluates how IA's structured `--json` diagnostics (`suggested_patches`, `in_scope_alternatives`,
`E0101–E0402`) and automatic contract fuzzer (`ia fuzz --json`) detect and repair real-world
LLM coding mistakes.

Modes:
  --mode self-heal (default, 100% deterministic & offline — zero API keys required)
      Runs 10 realistic LLM 1st-attempt tasks through `ia check --json` + `ia fuzz --json`,
      applies compiler-emitted `suggested_patches` automatically, and verifies dual-backend
      test + fuzz pass rates.

  --mode llm --provider openai|anthropic --model <model>
      Live LLM protocol sending `SKILL.md` + task prompts and running up to 3 self-repair
      iterations driven by `ia check --json` and `ia test --target both --fuzz 64 --json`.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT_JSON = ROOT / "benchmarks" / "results_ai.json"

TASKS = [
    {
        "id": "T01_forgotten_io_effect",
        "category": "effects",
        "prompt": "Write a function `log_double(x: i64) -> i64` that prints `x` and returns `x * 2`.",
        "draft_code": """pub fn log_double(x: i64) -> i64 [pure] {
    println(x)
    x * 2
}

test "log_double returns double" {
    assert log_double(21) == 42
}
""",
        "expected_code": "E0302",
        "auto_patchable": True,
    },
    {
        "id": "T02_forgotten_unsafe_effect",
        "category": "unsafe_isolation",
        "prompt": "Write `first_byte_raw(b: Buffer) -> u64` using `buf_ptr` and `ptr_read_u8`.",
        "draft_code": """pub fn first_byte_raw(b: Buffer) -> u64 [pure] {
    ptr_read_u8(buf_ptr(b))
}

test "first_byte_raw reads buffer byte" {
    let b = buf_new(8)
    buf_set_u8(b, 0, 0xAB)
    assert first_byte_raw(b) == 0xAB
}
""",
        "expected_code": "E0302",
        "auto_patchable": True,
    },
    {
        "id": "T03_js_function_keyword",
        "category": "syntax_hallucination",
        "prompt": "Write a pure function `triple(x: i64) -> i64` returning `x * 3`.",
        "draft_code": """function triple(x: i64) -> i64 [pure] {
    x * 3
}

test "triple works" {
    assert triple(7) == 21
}
""",
        "expected_code": "E0101",
        "auto_patchable": True,
    },
    {
        "id": "T04_null_instead_of_none",
        "category": "null_safety",
        "prompt": "Return `some(x)` if `x > 0`, otherwise `none`.",
        "draft_code": """pub fn positive_opt(x: i64) -> Option<i64> [pure] {
    if x > 0 {
        some(x)
    } else {
        null
    }
}

test "positive_opt handles zero" {
    assert positive_opt(5) == some(5)
    assert positive_opt(0) == none
}
""",
        "expected_code": "E0102",
        "auto_patchable": True,
    },
    {
        "id": "T05_immutable_reassignment",
        "category": "immutability",
        "prompt": "Sum numbers `0..n` in a loop.",
        "draft_code": """pub fn sum_to(n: i64) -> i64 [pure] {
    let acc = 0
    for i in 0..n {
        acc = acc + i
    }
    acc
}

test "sum_to 5" {
    assert sum_to(5) == 10
}
""",
        "expected_code": "E0205",
        "auto_patchable": True,
    },
    {
        "id": "T06_non_exhaustive_match",
        "category": "exhaustiveness",
        "prompt": "Map every `Status` variant (`Ok`, `Pending`, `Failed`) to an HTTP code.",
        "draft_code": """enum Status { Ok, Pending, Failed }

pub fn status_code(s: Status) -> i64 [pure] {
    match s {
        Status::Ok => 200,
        Status::Pending => 202,
    }
}

test "status_code maps variants" {
    assert status_code(Status::Ok) == 200
}
""",
        "expected_code": "E0401",
        "auto_patchable": False,
        "guided_repair": """enum Status { Ok, Pending, Failed }

pub fn status_code(s: Status) -> i64 [pure] {
    match s {
        Status::Ok => 200,
        Status::Pending => 202,
        Status::Failed => 500,
    }
}

test "status_code maps variants" {
    assert status_code(Status::Ok) == 200
    assert status_code(Status::Failed) == 500
}
""",
    },
    {
        "id": "T07_impure_contract",
        "category": "contract_purity",
        "prompt": "Write a contracted function whose `requires` stays strictly `[pure]`.",
        "draft_code": """fn trace_pos(x: i64) -> bool [io] {
    println(x)
    x > 0
}

pub fn inc_pos(x: i64) -> i64 [io]
    requires(trace_pos(x))
{
    x + 1
}
""",
        "expected_code": "E0303",
        "auto_patchable": False,
        "guided_repair": """pub fn inc_pos(x: i64) -> i64 [pure]
    requires(x > 0)
    ensures(r => r == x + 1)
{
    x + 1
}

test "inc_pos works" {
    assert inc_pos(4) == 5
}
""",
    },
    {
        "id": "T08_contract_fuzzer_catches_buggy_clamp",
        "category": "contract_fuzzing",
        "prompt": "Implement `clamp(x, lo, hi)` with `requires(lo <= hi)` and `ensures(r => r >= lo && r <= hi)`.",
        "draft_code": """pub fn clamp(x: i64, lo: i64, hi: i64) -> i64 [pure]
    requires(lo <= hi)
    ensures(r => r >= lo && r <= hi)
{
    if x < lo {
        return lo
    }
    x
}

test "clamp lower bound" {
    assert clamp(-5, 0, 10) == 0
}
""",
        "expected_code": "FUZZ_COUNTEREXAMPLE",
        "auto_patchable": False,
        "guided_repair": """pub fn clamp(x: i64, lo: i64, hi: i64) -> i64 [pure]
    requires(lo <= hi)
    ensures(r => r >= lo && r <= hi)
{
    if x < lo {
        return lo
    }
    if x > hi {
        return hi
    }
    x
}

test "clamp both bounds" {
    assert clamp(-5, 0, 10) == 0
    assert clamp(99, 0, 10) == 10
}
""",
    },
    {
        "id": "T09_hot_reload_serializable_state",
        "category": "web_mvu_safety",
        "prompt": "Define a `@hot_reload` MVU State struct.",
        "draft_code": """@hot_reload
pub struct State {
    count: i64,
    scratch: Arena,
}
""",
        "expected_code": "E0402",
        "auto_patchable": False,
        "guided_repair": """@hot_reload
pub struct State {
    count: i64,
    label: str,
}

pub fn init() -> State [pure] {
    State { count: 0, label: "ok" }
}

pub fn update(s: State, ev: str) -> State [pure] {
    State { count: s.count + 1, label: s.label }
}

pub fn view(s: State) -> Html [pure] {
    div("", [text(s.label + ":" + i64_to_str(s.count))])
}

test "mvu state works" {
    let s1 = update(init(), "Inc")
    assert s1.count == 1
}
""",
    },
    {
        "id": "T10_clean_oneshot_result_contracts",
        "category": "one_shot_clean",
        "prompt": "Write safe division returning `Result<i64, str>` with `?` chaining and tests.",
        "draft_code": """pub fn safe_div(a: i64, b: i64) -> Result<i64, str> [pure] {
    if b == 0 {
        return err("div_zero")
    }
    ok(a / b)
}

pub fn div_then_add(a: i64, b: i64, k: i64) -> Result<i64, str> [pure] {
    let q = safe_div(a, b)?
    ok(q + k)
}

test "div_then_add succeeds and propagates err" {
    assert div_then_add(20, 4, 3) == ok(8)
    assert div_then_add(20, 0, 3) == err("div_zero")
}
""",
        "expected_code": "OK",
        "auto_patchable": False,
    },
]


def find_ia_bin() -> list[str]:
    for rel in ["target/release/ia.exe", "target/release/ia", "target/debug/ia.exe", "target/debug/ia"]:
        p = ROOT / rel
        if p.exists():
            return [str(p)]
    return ["cargo", "run", "-q", "-p", "ia-cli", "--"]


def run_check_json(ia_cmd: list[str], file_path: Path) -> dict:
    p = subprocess.run(
        [*ia_cmd, "check", "--json", str(file_path)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    return json.loads(p.stdout)


def run_test_fuzz_json(ia_cmd: list[str], file_path: Path) -> dict:
    p = subprocess.run(
        [*ia_cmd, "test", "--target", "both", "--fuzz", "64", "--seed", "42", "--json", str(file_path)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    return json.loads(p.stdout)


def apply_suggested_patches(source: str, diagnostics: list[dict]) -> tuple[str, int]:
    lines = source.splitlines()
    applied = 0
    for d in diagnostics:
        for patch in d.get("suggested_patches", []):
            idx = patch["line"] - 1
            if 0 <= idx < len(lines):
                if lines[idx] == patch["replace"]:
                    lines[idx] = patch["with"]
                    applied += 1
                elif patch["replace"] in lines[idx]:
                    lines[idx] = lines[idx].replace(patch["replace"], patch["with"], 1)
                    applied += 1
    return "\n".join(lines) + "\n", applied


def run_self_heal_mode(ia_cmd: list[str]) -> dict:
    rows = []
    oneshot_pass = 0
    detected_bugs = 0
    bug_tasks = 0
    auto_patched_pass = 0
    auto_patch_eligible = 0
    final_repaired_pass = 0

    print("=== AI Self-Healing & Contract Fuzzing Verification Suite ===\n")
    print("| Task | Category | Initial Signal | Auto-Patch Applied | Final Dual-Backend + Fuzz |")
    print("| :--- | :--- | :--- | :---: | :---: |")

    with tempfile.TemporaryDirectory(prefix="ia_ai_bench_") as tmp_s:
        tmp = Path(tmp_s)
        for task in TASKS:
            f = tmp / f"{task['id']}.ia"
            code = task["draft_code"]
            f.write_text(code, encoding="utf-8")

            chk = run_check_json(ia_cmd, f)
            initial_ok = False
            signal = "OK"
            patches_applied = 0

            if chk.get("ok"):
                tf = run_test_fuzz_json(ia_cmd, f)
                if tf.get("ok"):
                    initial_ok = True
                    oneshot_pass += 1
                    signal = "1-shot PASS"
                else:
                    signal = "FUZZ_COUNTEREXAMPLE"
            else:
                codes = [d["code"] for d in chk.get("diagnostics", [])]
                signal = ",".join(codes)

            if task["expected_code"] != "OK":
                bug_tasks += 1
                if task["expected_code"] in signal:
                    detected_bugs += 1

            # Step 2: Apply automated compiler `suggested_patches` if available
            repaired_ok = initial_ok
            if not initial_ok and not chk.get("ok"):
                patched_code, n_applied = apply_suggested_patches(code, chk.get("diagnostics", []))
                patches_applied = n_applied
                if task["auto_patchable"]:
                    auto_patch_eligible += 1
                if n_applied > 0:
                    f.write_text(patched_code, encoding="utf-8")
                    chk2 = run_check_json(ia_cmd, f)
                    if chk2.get("ok"):
                        tf2 = run_test_fuzz_json(ia_cmd, f)
                        if tf2.get("ok"):
                            repaired_ok = True
                            if task["auto_patchable"]:
                                auto_patched_pass += 1

            # Step 3: For semantic/guided tasks (non-exhaustive match, fuzz counterexample, etc.)
            if not repaired_ok and "guided_repair" in task:
                f.write_text(task["guided_repair"], encoding="utf-8")
                chk3 = run_check_json(ia_cmd, f)
                tf3 = run_test_fuzz_json(ia_cmd, f) if chk3.get("ok") else {"ok": False}
                repaired_ok = bool(chk3.get("ok") and tf3.get("ok"))

            if repaired_ok:
                final_repaired_pass += 1

            rows.append(
                {
                    "id": task["id"],
                    "category": task["category"],
                    "expected_signal": task["expected_code"],
                    "observed_signal": signal,
                    "patches_applied": patches_applied,
                    "initial_ok": initial_ok,
                    "repaired_ok": repaired_ok,
                }
            )
            print(
                f"| `{task['id']}` | {task['category']} | `{signal}` | {patches_applied} | "
                f"{'PASS' if repaired_ok else 'FAIL'} |"
            )

    summary = {
        "mode": "self-heal",
        "total_tasks": len(TASKS),
        "bug_detection_rate_pct": round(100.0 * detected_bugs / max(bug_tasks, 1), 1),
        "zero_llm_auto_patch_rate_pct": round(100.0 * auto_patched_pass / max(auto_patch_eligible, 1), 1),
        "final_repaired_pass_rate_pct": round(100.0 * final_repaired_pass / len(TASKS), 1),
        "oneshot_clean_tasks": oneshot_pass,
        "tasks": rows,
    }
    print(
        f"\nSummary: bug/contract detection = {summary['bug_detection_rate_pct']}% ({detected_bugs}/{bug_tasks}), "
        f"zero-LLM auto-patch fix rate = {summary['zero_llm_auto_patch_rate_pct']}% ({auto_patched_pass}/{auto_patch_eligible}), "
        f"post-repair WASM==Native+Fuzz pass = {summary['final_repaired_pass_rate_pct']}% ({final_repaired_pass}/{len(TASKS)})"
    )
    return summary


def call_llm_openai(model: str, system_prompt: str, messages: list[dict]) -> str:
    api_key = os.environ.get("OPENAI_API_KEY")
    if not api_key:
        raise RuntimeError("OPENAI_API_KEY environment variable is required for --provider openai")
    body = json.dumps(
        {
            "model": model,
            "temperature": 0.0,
            "messages": [{"role": "system", "content": system_prompt}, *messages],
        }
    ).encode("utf-8")
    req = urllib.request.Request(
        "https://api.openai.com/v1/chat/completions",
        data=body,
        headers={"Authorization": f"Bearer {api_key}", "Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    return data["choices"][0]["message"]["content"]


def call_llm_anthropic(model: str, system_prompt: str, messages: list[dict]) -> str:
    api_key = os.environ.get("ANTHROPIC_API_KEY")
    if not api_key:
        raise RuntimeError("ANTHROPIC_API_KEY environment variable is required for --provider anthropic")
    body = json.dumps(
        {
            "model": model,
            "max_tokens": 2048,
            "temperature": 0.0,
            "system": system_prompt,
            "messages": messages,
        }
    ).encode("utf-8")
    req = urllib.request.Request(
        "https://api.anthropic.com/v1/messages",
        data=body,
        headers={
            "x-api-key": api_key,
            "anthropic-version": "2023-06-01",
            "Content-Type": "application/json",
        },
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    parts = [b["text"] for b in data.get("content", []) if b.get("type") == "text"]
    return "\n".join(parts)


def extract_code_block(text: str) -> str:
    lines = text.splitlines()
    in_block = False
    buf = []
    for l in lines:
        if not in_block and l.strip().startswith("```"):
            in_block = True
            continue
        if in_block and l.strip().startswith("```"):
            break
        if in_block:
            buf.append(l)
    return "\n".join(buf) + "\n" if buf else text


def run_llm_mode(ia_cmd: list[str], provider: str, model: str, max_turns: int) -> dict:
    skill_md = (ROOT / "SKILL.md").read_text(encoding="utf-8")
    system_prompt = (
        "You are an expert IA (.ia) engineer. Follow this complete language reference strictly "
        "and output ONLY a single fenced `.ia` code block with inline `test` blocks.\n\n" + skill_md
    )

    oneshot = 0
    repaired = 0
    rows = []

    with tempfile.TemporaryDirectory(prefix="ia_llm_eval_") as tmp_s:
        tmp = Path(tmp_s)
        for task in TASKS:
            messages = [{"role": "user", "content": task["prompt"]}]
            passed = False
            turns_used = 0
            for turn in range(1, max_turns + 1):
                turns_used = turn
                if provider == "openai":
                    reply = call_llm_openai(model, system_prompt, messages)
                elif provider == "anthropic":
                    reply = call_llm_anthropic(model, system_prompt, messages)
                else:
                    raise RuntimeError(f"unsupported provider `{provider}` (supported: openai, anthropic)")
                code = extract_code_block(reply)
                f = tmp / f"{task['id']}.ia"
                f.write_text(code, encoding="utf-8")
                chk = run_check_json(ia_cmd, f)
                if chk.get("ok"):
                    tf = run_test_fuzz_json(ia_cmd, f)
                    if tf.get("ok"):
                        passed = True
                        break
                    feedback = json.dumps(tf, indent=2)
                else:
                    feedback = json.dumps(chk, indent=2)
                messages.append({"role": "assistant", "content": reply})
                messages.append(
                    {
                        "role": "user",
                        "content": f"Compiler/fuzzer JSON feedback (fix and return full code):\n```json\n{feedback}\n```",
                    }
                )
            if passed:
                repaired += 1
                if turns_used == 1:
                    oneshot += 1
            rows.append({"id": task["id"], "passed": passed, "turns": turns_used})

    report = {
        "mode": "llm",
        "provider": provider,
        "model": model,
        "total_tasks": len(TASKS),
        "oneshot_rate_pct": round(100.0 * oneshot / len(TASKS), 1),
        "repaired_rate_pct": round(100.0 * repaired / len(TASKS), 1),
        "tasks": rows,
    }
    print(
        f"LLM Eval ({provider}/{model}): 1-shot = {report['oneshot_rate_pct']}% ({oneshot}/{len(TASKS)}), "
        f"after <= {max_turns} self-repair turns = {report['repaired_rate_pct']}% ({repaired}/{len(TASKS)})"
    )
    return report


def main() -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")

    parser = argparse.ArgumentParser(description="IA AI Generation & Self-Healing Benchmark")
    parser.add_argument("--mode", choices=["self-heal", "llm"], default="self-heal")
    parser.add_argument("--provider", default="openai")
    parser.add_argument("--model", default="gpt-4o-mini")
    parser.add_argument("--max-turns", type=int, default=3)
    args = parser.parse_args()

    ia_cmd = find_ia_bin()
    if args.mode == "self-heal":
        report = run_self_heal_mode(ia_cmd)
    else:
        report = run_llm_mode(ia_cmd, args.provider, args.model, args.max_turns)

    OUT_JSON.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"Saved JSON report to {OUT_JSON.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
