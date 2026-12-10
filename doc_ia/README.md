# IA Language — AI Coding Documentation (`doc_ia/`)

This directory contains **pure coding manuals** designed to be pasted or loaded directly into an AI assistant (Claude, ChatGPT, Gemini, Cursor, Windsurf, Antigravity, local LLMs, etc.) so it can immediately write valid, idiomatic **IA (`.ia`) v0.4** code — without wasting tokens on compiler internals.

## Choose Your Folder

| Folder | Purpose | Size / Token Cost | Best Used When |
| :--- | :--- | :--- | :--- |
| **[`full/`](full/)** | Complete, exhaustive coding manual covering **every** language construct, type, receiver method, stdlib API, effect, contract, `async`/`await`, `dyn Trait`, `@repr(C)`/FFI, SQLite, HTTP/TLS/WebSockets, regex, dates, MVU UI, CLI/packaging, error codes, and edge cases. | Large (complete coverage) | One-shot complex apps, long-context LLMs, RAG indexing, or full reference lookup. Give [`full/IA_FULL_MANUAL.md`](full/IA_FULL_MANUAL.md) (1 single file) or pick individual chapters `01`–`06`. |
| **[`lite/`](lite/)** | Tightly condensed cheat-sheet containing every essential syntax rule, type, method, effect, stdlib signature, and top AI pitfalls. | Small (~1.5k–2k tokens) | System prompts, fast iteration, tight context windows, or minimizing token usage per turn. Give [`lite/IA_LITE_MANUAL.md`](lite/IA_LITE_MANUAL.md). |

## Quick Usage for AI Assistants

- **Minimal tokens**: paste [`lite/IA_LITE_MANUAL.md`](lite/IA_LITE_MANUAL.md) into your prompt/context.
- **Full mastery (all edge cases & stdlib details)**: attach [`full/IA_FULL_MANUAL.md`](full/IA_FULL_MANUAL.md) (or only the chapter(s) you need in [`full/`](full/)).
- **Iterative verification loop**: run `ia check --json <file.ia>`, `ia fix <file.ia>`, `ia test --target both <file.ia>`, and `ia verify <file.ia>`.
