# Chapter 4: Async/Await, Concurrency, Filesystem, SQLite, HTTP/TLS, WebSockets & Host I/O

> Part of the IA (`.ia`) v0.4 Full Coding Manual.

---

## 4.1 Asynchronous Programming (`async fn`, `await`, `Future<T>`)

Every `async fn` returns a `Future<T>` state machine that runs identically on both WebAssembly and Cranelift Native:

```rust
async fn compute(x: i64) -> i64 [pure] {
    await yield_now()
    x * 2
}

async fn pipeline(a: i64, b: i64) -> i64 [pure] {
    let first = await compute(a)
    let second = await compute(b)
    first + second
}

async fn concurrent_pair() -> (i64, i64) [pure] {
    // Poll two futures concurrently until both complete
    async_join(compute(10), compute(21))
}

test "async await, yield_now, async_join, block_on" {
    assert block_on(pipeline(10, 11)) == 42
    let (x, y) = block_on(concurrent_pair())
    assert x == 20 && y == 42
}
```

### Async API Summary (all `[pure]` unless the async body declares side effects)
| Construct / Builtin | Signature | Behavior |
| :--- | :--- | :--- |
| `async fn f(args...) -> T [eff]` | returns `Future<T>` | Creates a lazy state-machine `Future<T>`. |
| `await expr` | `Future<T> -> T` | Suspends enclosing `async fn` until `expr` completes; valid inside `async fn`. |
| `yield_now()` | `-> Future<()>` | Yields control once before completing with `()`. |
| `block_on(fut)` | `Future<T> -> T` | Drives a `Future<T>` to completion from synchronous code. |
| `async_join(f1, f2)` | `(Future<A>, Future<B>) -> (A, B)` | Polls both futures to completion and returns `(A, B)`. |

---

## 4.2 Threads, Tasks & Typed Channels (`spawn`, `Task<T>`, `Channel<T>`)

IA provides deterministic typed FIFO channels (`Channel<T>`) and concurrent tasks (`Task<T>`):
- On **Cranelift Native**, `spawn(|| ...)` runs on a real OS thread with mutex/condvar synchronization.
- On **WebAssembly**, `spawn(|| ...)` runs cooperatively with identical observable semantics.

```rust
pub fn worker_sum(n: i64) -> i64 [pure] {
    let ch: Channel<i64> = chan_new()

    let producer = spawn(|| {
        for i in 1..=n {
            ch.send(i * i)
        }
        ch.close()
        n
    })

    let _count = producer.join()
    let mut total = 0
    while let some(val) = ch.recv() {
        total = total + val
    }
    total
}

test "channel and spawn pipeline" {
    assert worker_sum(5) == 55
}
```

### `Channel<T>` & `Task<T>` APIs (all `[pure]`)
| Receiver Method | Free Function Equivalent | Signature & Semantics |
| :--- | :--- | :--- |
| — | `chan_new()` | `-> Channel<T>` (annotate binding type: `let ch: Channel<i64> = chan_new()`). |
| `ch.send(v)` | `chan_send(ch, v)` | `-> bool` (`true` if enqueued, `false` if channel already closed). |
| `ch.recv()` | `chan_recv(ch)` | `-> Option<T>` (blocks until item arrives; returns `none` when closed & empty). |
| `ch.try_recv()` | `chan_try_recv(ch)` | `-> Option<T>` (non-blocking pop; `none` if currently empty). |
| `ch.len()` | `chan_len(ch)` | `-> i64` (number of queued items). |
| `ch.close()` | `chan_close(ch)` | `-> ()` (closes channel for further sends). |
| `ch.is_closed()` | `chan_is_closed(ch)` | `-> bool` |
| — | `spawn(f)` | `fn() -> T -> Task<T>` |
| `task.join()` | `join(task)` | `-> T` (awaits completion and returns result). |
| `task.is_done()` | `task_is_done(task)` | `-> bool` |

---

## 4.3 Filesystem API (`[fs]`)

Requires `[fs]` effect on the calling function:

| Function | Signature | Notes |
| :--- | :--- | :--- |
| `fs_read(path)` | `str -> Result<str, str>` | Reads full UTF-8 text file. |
| `fs_write(path, content)` | `(str, str) -> Result<(), str>` | Creates or overwrites UTF-8 text file. |
| `fs_exists(path)` | `str -> bool` | Checks if file or directory exists. |
| `fs_remove(path)` | `str -> Result<(), str>` | Deletes a file. |
| `fs_list_dir(path)` | `str -> Result<List<str>, str>` | Returns sorted list of entry names in directory. |

```rust
pub fn save_and_load(path: str, text: str) -> Result<str, str> [fs] {
    fs_write(path, text)?
    if !fs_exists(path) {
        return err("write failed")
    }
    let out = fs_read(path)?
    let _ = fs_remove(path)
    ok(out)
}
```

---

## 4.4 Embedded SQLite Database (`[fs]`)

SQLite is built into the runtime (no external server or driver setup needed). Requires `[fs]`:

| Function | Signature | Behavior |
| :--- | :--- | :--- |
| `db_open(path)` | `str -> Result<i64, str>` | Opens file DB or `":memory:"` (or `""`) in-memory DB; returns connection handle `i64`. |
| `db_exec(db, sql)` | `(i64, str) -> Result<i64, str>` | Executes DDL/DML SQL (supports multi-statement `;` scripts when no params); returns rows changed. |
| `db_exec_params(db, sql, params)` | `(i64, str, List<str>) -> Result<i64, str>` | Parameterized `INSERT`/`UPDATE`/`DELETE` with `?` placeholders (prevents SQL injection). |
| `db_query(db, sql)` | `(i64, str) -> Result<str, str>` | Executes `SELECT` and returns a JSON array of row objects: `[{"col1":1,"col2":"val"}, ...]`. |
| `db_query_params(db, sql, params)` | `(i64, str, List<str>) -> Result<str, str>` | Parameterized `SELECT` returning JSON array of row objects. |
| `db_close(db)` | `i64 -> ()` | Closes the SQLite handle. |

```rust
pub fn sqlite_demo() -> Result<str, str> [fs] {
    let db = db_open(":memory:")?
    let _ = db_exec(db, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, score INTEGER)")?
    let _ = db_exec_params(db, "INSERT INTO users (name, score) VALUES (?, ?)", ["Ada", "99"])?
    let _ = db_exec_params(db, "INSERT INTO users (name, score) VALUES (?, ?)", ["Linus", "95"])?
    let json_rows = db_query_params(db, "SELECT name, score FROM users WHERE score >= ? ORDER BY score DESC", ["90"])?
    db_close(db)
    ok(json_rows)
}
```
Parse returned rows cleanly using `json_array_items(json_rows)?` and `json_get_str`/`json_get_i64` (or `@derive(Json)` `Struct::from_json(row)`).

---

## 4.5 HTTP/HTTPS (TLS) Client, HTTP/1.1 Server & WebSockets (`[net]`)

All networking functions require `[net]`. Both `http://` and `https://` (via rustls TLS) and `ws://` / `wss://` are supported natively.

### HTTP / HTTPS Client (`[net]`)
| Function | Signature | Notes |
| :--- | :--- | :--- |
| `net_http_get(url)` | `str -> Result<str, str>` | HTTP/HTTPS `GET`, returns response body (chunked decoding handled automatically). |
| `net_http_post(url, body, content_type)` | `(str, str, str) -> Result<str, str>` | HTTP/HTTPS `POST`. |
| `net_http_put(url, body, content_type)` | `(str, str, str) -> Result<str, str>` | HTTP/HTTPS `PUT`. |
| `net_http_patch(url, body, content_type)` | `(str, str, str) -> Result<str, str>` | HTTP/HTTPS `PATCH`. |
| `net_http_delete(url)` | `str -> Result<str, str>` | HTTP/HTTPS `DELETE`. |
| `net_http_request(method, url, headers, body)` | `(str, str, str, str) -> Result<str, str>` | Full custom request. `headers` is newline-separated `"Key: Value\nKey2: Value2"`. Pass `""` for no headers/body. |

### HTTP/1.1 Server (`[net]`)
| Function | Signature | Notes |
| :--- | :--- | :--- |
| `http_listen(addr)` | `str -> Result<i64, str>` | Binds TCP listener (e.g. `"127.0.0.1:8080"` or `"127.0.0.1:0"` for OS-assigned ephemeral port). |
| `http_local_port(srv)` | `i64 -> i64` | Returns bound port number (useful with `:0`). |
| `http_accept(srv)` | `i64 -> Result<i64, str>` | Blocks until next HTTP request arrives; returns request handle `req`. |
| `http_req_method(req)` | `i64 -> str` | `"GET"`, `"POST"`, `"PUT"`, etc. |
| `http_req_path(req)` | `i64 -> str` | Request path without query string (e.g. `"/api/items"`). |
| `http_req_body(req)` | `i64 -> str` | Raw request body string. |
| `http_req_header(req, name)` | `(i64, str) -> Option<str>` | Case-insensitive header lookup (e.g. `"Authorization"`). |
| `http_req_query(req)` | `i64 -> str` | Raw query string (without `?`). |
| `http_req_query_param(req, key)` | `(i64, str) -> Option<str>` | Decoded query parameter value for `key`. |
| `http_respond(req, status, content_type, body)` | `(i64, i64, str, str) -> Result<(), str>` | Sends HTTP response with `Content-Type` and closes socket. |
| `http_respond_headers(req, status, headers, body)` | `(i64, i64, str, str) -> Result<(), str>` | Sends response with custom newline-separated headers (`"Content-Type: application/json\nX-App: IA"`). |
| `http_close(srv)` | `i64 -> ()` | Closes the server listener handle. |

### WebSockets (RFC 6455, `[net]`)
| Function | Signature | Notes |
| :--- | :--- | :--- |
| `ws_connect(url)` | `str -> Result<i64, str>` | Connects to `ws://` or `wss://` endpoint; returns WebSocket handle. |
| `http_upgrade_ws(req)` | `i64 -> Result<i64, str>` | Upgrades an accepted HTTP request (`http_accept`) to a server-side WebSocket handle. |
| `ws_send(ws, msg)` | `(i64, str) -> Result<(), str>` | Sends a UTF-8 text frame. |
| `ws_recv(ws)` | `i64 -> Result<str, str>` | Receives the next text message frame. |
| `ws_close(ws)` | `i64 -> ()` | Closes the WebSocket connection. |

---

## 4.6 Console, Process, Time & Host Storage (`[io]`)

Requires `[io]` effect:

| Function | Signature | Notes |
| :--- | :--- | :--- |
| `print(val)` | `(i64\|u64\|f64\|bool\|str\|Html) -> ()` | Prints to stdout without newline. |
| `println(val)` | `(i64\|u64\|f64\|bool\|str\|Html) -> ()` | Prints to stdout with trailing `\n`. |
| `env_get(name)` | `str -> Option<str>` | Reads OS environment variable. |
| `args_len()` | `() -> i64` | Number of CLI arguments. |
| `args_get(idx)` | `i64 -> Option<str>` | Argument at 0-based index `idx`. |
| `clock_ms()` | `() -> i64` | Current Unix epoch timestamp in milliseconds. |
| `time_now_ms()` | `() -> i64` | Alias for Unix epoch timestamp in milliseconds. |
| `time_local_offset_min()` | `() -> i64` | Local OS/browser timezone offset from UTC in minutes (e.g. `+120` for UTC+02:00, `-300` for UTC-05:00). |
| `sleep_ms(ms)` | `i64 -> ()` | Sleeps current thread for `ms` milliseconds. |
| `storage_set(key, val)` | `(str, str) -> ()` | Persists string key-value pair (browser `localStorage` in web playground, in-process store in native/WASM CLI). |
| `storage_get(key)` | `str -> Option<str>` | Reads key from storage. |
| `storage_remove(key)` | `str -> ()` | Removes key from storage. |
