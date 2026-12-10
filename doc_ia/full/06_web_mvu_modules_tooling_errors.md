# Chapter 6: Elm/MVU Web Apps, Modules, CLI, Error Codes & Idiomatic Recipes

> Part of the IA (`.ia`) v0.4 Full Coding Manual.

---

## 6.1 Elm/MVU Web Apps & `@hot_reload`

An IA web application follows the pure Model-View-Update (Elm) architecture. When a file defines `init`, `update`, and `view -> Html`, both `ia dev <app.ia>` and double-clicking the `.ia` file automatically launch the `<20ms` Hot Reload browser server!

### Exact MVU Contract
1. Annotate `pub struct State` (and any nested structs stored inside `State`) with `@hot_reload`.
   - Every field of an `@hot_reload` struct MUST be serializable (`i64`, `u64`, `f64`, `bool`, `str`, `Option`, `List`, nested `@hot_reload` structs — otherwise `E0402`).
2. Define `pub enum Event { ... }` (or use `str` directly as the event type).
3. Define three strictly `[pure]` (`E0304`) functions:
   - `pub fn init() -> State [pure]`
   - `pub fn update(state: State, event: Event) -> State [pure]`
   - `pub fn view(state: State) -> Html [pure]`

### Action String Dispatch Format
Interactive elements (`btn`, `btn_attrs`, `input`, `on_click`, `on_input`, `on_submit`) dispatch string action payloads to `update(state, event)`:
- **Unit variant**: `"Reset"` -> `Event::Reset`
- **Single-payload variant**: `"Digit:7"` -> `Event::Digit("7")`, `"Toggle:3"` -> `Event::Toggle(3)`, `"SetFlag:true"` -> `Event::SetFlag(true)`, `"SetRate:3.5"` -> `Event::SetRate(3.5)`
- **Multi-payload variant**: `"Move:10,25"` -> `Event::Move(10, 25)`
- **`input(attrs, value, "SetDraft")`**: typing in the input automatically dispatches `"SetDraft:<current_input_value>"` -> `Event::SetDraft(val)`.
- **Raw `str` event**: if `update(s: State, e: str)` takes `str`, the entire string (including any colons) is passed untouched.

### Schema-Aware Hot Reload
When you edit `view()`, `update()`, or even **add a new field** to `@hot_reload struct State` while `ia dev` is running, existing field values are preserved in live memory while newly added fields initialize cleanly from `init()`.

```rust
@hot_reload
pub struct State {
    count: i64,
    draft: str,
}

pub enum Event {
    Inc(i64),
    SetDraft(str),
    Reset,
}

pub fn init() -> State [pure] {
    State { count: 0, draft: "" }
}

pub fn update(s: State, ev: Event) -> State [pure] {
    match ev {
        Event::Inc(d) => State { count: s.count + d, draft: s.draft },
        Event::SetDraft(v) => State { count: s.count, draft: v },
        Event::Reset => init(),
    }
}

pub fn view(s: State) -> Html [pure] {
    div(attr("class", "card"), [
        h1(f"Count: {s.count}"),
        input(attr("placeholder", "Note..."), s.draft, "SetDraft"),
        btn("+1", "Inc:1"),
        btn("+5", "Inc:5"),
        btn("Reset", "Reset"),
    ])
}
```

---

## 6.2 Multi-File Modules, `ia.toml` & Git/SemVer Dependencies

### Import Syntax (`use`)
```rust
use stats::{mean, Summary}   // selective import of pub symbols
use stats::mean              // single symbol import
use stats                    // module alias import: call as stats::mean(...)
```
- Only items marked `pub` can be imported from another module (`E0502` if private).
- Missing module file -> `E0501`; missing symbol -> `E0503` (with typo suggestions); circular import -> `E0504`.
- Lookup order for `use foo::bar`:
  1. `<current_dir>/foo.ia` or `<current_dir>/foo/mod.ia`
  2. `<project_root>/src/foo.ia` or `<project_root>/src/foo/mod.ia`
  3. Dependency `foo` declared in `ia.toml` -> `<dep_dir>/src/lib.ia` (or `<dep_dir>/lib.ia`, or `<dep_dir>/src/<subpath>.ia`).

### `ia.toml` Project Manifest
```toml
[package]
name = "my_app"
version = "0.1.0"
entry = "src/main.ia"

[dependencies]
local_kit = { path = "../local_kit" }
json_kit = { git = "https://github.com/org/json_kit.git", version = "^1.2.0" }
pinned = { git = "https://github.com/org/pinned.git", rev = "v0.4.0" }
```
Supported SemVer constraints in `version`: `^1.2.0`, `~1.2.0`, `>=1.0.0, <2.0.0`, `=1.2.3`, `>1.0.0`, `<=2.0.0`, `*`, or exact `1.2.3`.
Dependencies are cloned into `.ia/deps/<name>` and pinned with exact commit SHAs & checksums in `ia.lock`.

---

## 6.3 Complete CLI, REPL, Double-Click & Cross-Platform Packaging Reference

### Core Dev & Verification Commands
| Command | Purpose |
| :--- | :--- |
| `ia check [path] [--json]` | Type, effect, exhaustiveness, and contract check. `--json` emits structured diagnostics + `suggested_patches`. |
| `ia fix <file.ia> [--dry-run] [--json]` | Auto-applies compiler `suggested_patches` in up to 8 cascading passes. |
| `ia fmt <file.ia> [--check]` | Formats to canonical IA style (`--check` fails if diff exists). |
| `ia run [path] [--target wasm\|native]` | Compiles and executes `main()`. |
| `ia <file.ia>` | Direct shortcut to compile and launch a `.ia` file (runs MVU web app in browser, `main()`, or tests). |
| `ia test [path] [--target both\|wasm\|native] [--fuzz N] [--seed S] [--json]` | Runs inline `test` blocks (default: verifies WASM == Cranelift Native parity) + optional contract fuzzing. |
| `ia fuzz [path] [--cases 100] [--seed S] [--target both] [--json]` | Property-based fuzzer for all contracted `[pure]` functions. |
| `ia verify [path] [--json] [--smt2] [--z3]` | Static QF_LIA contract/division/bounds prover (`PROVED`/`REFUTED`/`UNKNOWN`, optional SMT-LIB2 & Z3 solver). |
| `ia watch [path] [--target both] [--fuzz N] [--once]` | Re-runs check + tests + fuzzer on file save. |
| `ia surface [path] [--all]` | Extracts compact public API signatures + effects + contracts (strips bodies to save 5x–10x LLM tokens). |
| `ia dev <app.ia> [--host 127.0.0.1] [--port 3000]` | Starts `<20ms` Hot Reload WebAssembly dev server for MVU web apps. |

### Interactive REPL (`ia repl [--target native|wasm]`)
REPL meta-commands:
- `:help` — show commands
- `:type <expr>` — inspect inferred type without running
- `:env` — list active session declarations & bindings
- `:target wasm|native` — switch execution backend
- `:load <file.ia>` — load declarations from a file
- `:clear` — reset session
- `:quit` / `:q` — exit

### Project & Package Management
- `ia new <dir> [--template cli|web|api]` — scaffold a new project.
- `ia add <name> --path <dir>` — add a local dependency.
- `ia add <name> --git <url> [--version "^1.2.0" | --rev <tag/sha>]` — clone/resolve Git dependency and update `ia.toml` + `ia.lock`.
- `ia install [dir]` — fetch & check out all dependencies from `ia.toml` and refresh `ia.lock`.

### Double-Click `.ia` Execution (Windows, macOS, Linux)
- `ia install-assoc` — registers `.ia` files for the current user (no admin/sudo needed):
  - **Windows**: HKCU Registry (`Double-click -> Run IA Program`, plus right-click menu for `Run IA Tests` and `Build Native Executable`).
  - **macOS**: creates `~/Applications/IA Runner.app` and registers with LaunchServices.
  - **Linux**: installs XDG MIME (`text/x-ia`) and `~/.local/share/applications/ia-runner.desktop`.
- `ia uninstall-assoc` — cleanly removes the user-level `.ia` association.

### Building & Cross-Platform Distributable Packaging
- `ia build [path] --target wasm [-o app.wasm]` — standalone WebAssembly binary.
- `ia build [path] --target native [--debug] [-o app]` — standalone native executable (with optional DWARF v4 debug info via `--debug`).
- `ia package [path] --format <fmt> [--name App] [--version 1.0.0] [--target <triple>] [--debug] [-o dist/App]`:
  - `--format macos-dmg` — macOS `.dmg` disk image (native Apple UDZO on macOS; pure-Rust mountable ISO-9660 `.dmg` on Windows/Linux).
  - `--format macos-app` — macOS `.app` bundle (`Contents/Info.plist`, `Contents/MacOS/<bin>`, `Contents/Resources/`).
  - `--format linux-app-image` — Linux `.AppImage` (SquashFS if `appimagetool` available, otherwise zero-FUSE self-extracting AppDir executable).
  - `--format linux-deb` — Linux Debian `.deb` package (`debian-binary` + `control.tar.gz` + `data.tar.gz` with `/usr/bin` & `.desktop`).
  - `--format linux-tar` — Linux `.tar.gz` tarball with `install.sh`.
  - `--format windows-zip` — Windows `.zip` bundle with standalone `.exe` (or portable `.cmd` + `.obj` when cross-packaged).
  - Supported `--target` triples include `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`.

### AI Agent & Editor Integration
- `ia mcp` — built-in stdio MCP server exposing `ia_check`, `ia_surface`, `ia_test`, `ia_fuzz`, `ia_run`, `ia_fix`, `ia_verify`.
- `ia mcp init --client claude|cursor|antigravity|generic [--write path.json]` — prints/writes MCP config JSON.
- `ia lsp` — built-in Language Server Protocol server (diagnostics, Quick Fix patches, hover, completion, formatting, symbols, go-to-definition).

---

## 6.4 Complete Compiler Diagnostic Reference (`E0001`–`E0504`)

| Code | Category | Meaning & How to Fix |
| :--- | :--- | :--- |
| `E0001` | Lexer | Unexpected character in source. |
| `E0002` | Lexer | Unterminated `/* ... */` block comment (remember block comments nest). |
| `E0003` | Lexer | Unknown string escape sequence (valid: `\n \r \t \\ \" \0`). |
| `E0004` | Lexer | Unterminated `"..."` or `f"..."` string literal. |
| `E0005` | Lexer | Invalid hexadecimal literal (`0x...`). |
| `E0006` | Lexer | Invalid floating-point literal. |
| `E0100` | Syntax | General parse error (unexpected token). |
| `E0101` | Syntax | Wrote `function`/`def`/`func` instead of `fn` *(auto-patchable via `ia fix`)*. |
| `E0102` | Syntax | Wrote `null`/`nil`/`undefined` instead of `none` *(auto-patchable via `ia fix`)*. |
| `E0201` | NameResolution | Unknown identifier, type, or trait in `dyn Trait` (includes closest in-scope suggestions). |
| `E0202` | NameResolution | Unknown struct field name. |
| `E0203` | TypeError | Wrong number of function/method arguments or generic type arguments. |
| `E0204` | TypeError | Type mismatch (or unsupported field type inside `@derive(Json)`). |
| `E0205` | TypeError | Assignment to immutable variable (`let` instead of `let mut`, *auto-patchable*), OR assignment to captured outer variable inside a closure. |
| `E0206` | TypeError | Invalid `?` operator (enclosing function return type is not matching `Result<_, E>` or `Option<_>`). |
| `E0207` | TypeError | `break` or `continue` used outside a loop. |
| `E0208` | TypeError | Missing required field in struct literal. |
| `E0210` | TypeError | Type does not satisfy required trait bound `<T: Trait>`. |
| `E0211` | TypeError | Missing required method in `impl Trait for Type`. |
| `E0212` | TypeError | Monomorphization depth exceeded (infinite generic recursion). |
| `E0301` | EffectViolation | Unknown effect name in `[...]` (valid: `pure`, `io`, `fs`, `net`, `unsafe`). |
| `E0302` | EffectViolation | Function calls a callee requiring undeclared effects *(auto-patchable via `ia fix`)*. |
| `E0303` | EffectViolation | Non-pure call inside a `requires(...)` or `ensures(...)` contract. |
| `E0304` | EffectViolation | `@hot_reload` or MVU (`init`/`update`/`view`) function is not `[pure]`. |
| `E0305` | EffectViolation | `extern "C" fn` declaration missing `[unsafe]`. |
| `E0401` | Exhaustiveness | Non-exhaustive `match` on `bool`/`Option`/`Result`/`enum` (lists missing variants, *auto-patchable*). |
| `E0402` | TypeError | Non-serializable field inside `@hot_reload struct`. |
| `E0500` | Codegen | Backend code generation error. |
| `E0501` | NameResolution | Imported module file not found (`use ...`). |
| `E0502` | NameResolution | Imported symbol is private (add `pub` in target module). |
| `E0503` | NameResolution | Imported symbol not found in module (includes closest suggestions). |
| `E0504` | NameResolution | Circular `use` import cycle detected. |

---

## 6.5 AI Pitfalls Checklist (Read Before Generating Code!)

1. **`s.char_at(i)` returns `Option<i64>` (byte value `0..=255`)**, NOT a character string! For UTF-8 characters, use `str_char_nth(s, i) -> Option<str>`, `s.chars()`, or `s.graphemes()`.
2. **No `..` wildcard in struct patterns**: write `Point { x } => ...`, NOT `Point { x, .. } => ...`.
3. **No `+=`, `-=`, `++`, `--`**: write `x = x + 1`.
4. **No implicit int-to-float conversion**: write `i64_to_f64(n) + 1.5`, NOT `n + 1.5`.
5. **No mutating captured outer variables in closures**: use `.fold(...)`, or mutate a `List`/`Map`/`Channel` via `.push()`/`.set()`/`.send()`.
6. **Always annotate empty `List`/`Map`/`Channel`**: `let mut xs: List<str> = []`, `let m: Map<str, i64> = map_new()`, `let ch: Channel<i64> = chan_new()`.
7. **Always use `f"..."` for interpolation**: `"count={n}"` is literal text; `f"count={n}"` interpolates `n`.
8. **Enum variants are always qualified**: `Color::Red`, never bare `Red`. (Only `some`, `none`, `ok`, `err` are bare keywords.)
9. **Give explicit closure parameter types in chains**: `xs.map(|x: i64| x * 2).filter(|x: i64| x > 4)`.
10. **`date_weekday` uses `0 = Monday .. 6 = Sunday`** (ISO convention, NOT `0 = Sunday`).
11. **`size_of::<T>()` and `align_of::<T>()` require turbofish `::<T>()`**.
12. **Struct literals with generics need explicit type arguments**: `Boxed<i64> { val: 42 }`.
13. **Keep `.method()` chains on a single line**: because newlines terminate statements in IA, putting `.map(...)` on a new line fails to parse (`E0100`). Write `xs.map(f).filter(p)` on one line (or bind intermediates with `let`).

---

## 6.6 End-to-End Idiomatic Recipes

### Recipe A: Verified REST JSON API + SQLite Persistence
```rust
@derive(Show, Json)
pub struct TaskItem {
    id: i64,
    title: str,
    done: bool,
}

pub fn init_db(path: str) -> Result<i64, str> [fs] {
    let db = db_open(path)?
    let _ = db_exec(db, "CREATE TABLE IF NOT EXISTS tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, done INTEGER NOT NULL)")?
    ok(db)
}

pub fn add_task(db: i64, title: str) -> Result<i64, str> [fs]
    requires(title.len() > 0)
{
    db_exec_params(db, "INSERT INTO tasks (title, done) VALUES (?, 0)", [title])
}

pub fn list_tasks_json(db: i64) -> Result<str, str> [fs] {
    db_query(db, "SELECT id, title, done FROM tasks ORDER BY id ASC")
}

test "sqlite recipe inserts and queries JSON rows" {
    let db = init_db(":memory:").unwrap()
    assert add_task(db, "Learn IA v0.4").is_ok()
    let rows_json = list_tasks_json(db).unwrap()
    assert rows_json.contains("Learn IA v0.4")
    db_close(db)
}
```

### Recipe B: Multi-Stage Concurrent + Async Data Pipeline
```rust
async fn normalize_word(w: str) -> str [pure] {
    await yield_now()
    w.trim().to_lower()
}

async fn clean_csv_line(line: str) -> str [pure] {
    let parts = line.split(",")
    let mut cleaned: List<str> = []
    for p in parts {
        let norm = await normalize_word(p)
        if !norm.is_empty() {
            cleaned.push(norm)
        }
    }
    cleaned.join("|")
}

test "async csv normalizer" {
    let out = block_on(clean_csv_line("  Alpha , , BETA , Gamma  "))
    assert out == "alpha|beta|gamma"
}
```
