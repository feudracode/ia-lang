# Chapter 5: Exhaustive Receiver Methods & Standard Library Reference

> Part of the IA (`.ia`) v0.4 Full Coding Manual.
> **Style rule:** Prefer receiver methods (`s.trim().split(",")`, `xs.map(f)`, `opt.unwrap_or(0)`) over free functions (`str_trim(s)`, `list_map(xs, f)`) — they chain cleanly and save 25–40% tokens.

---

## 5.1 Complete Receiver Methods by Type (All `[pure]`)

### `str` Methods
| Method | Signature | Behavior / Edge Cases |
| :--- | :--- | :--- |
| `.len()` | `-> i64` | **UTF-8 byte length** (not codepoint count). |
| `.is_empty()` | `-> bool` | `true` iff `.len() == 0`. |
| `.trim()` | `-> str` | Strips leading/trailing ASCII whitespace (`' '`, `'\t'`, `'\n'`, `'\r'`). |
| `.to_upper()` | `-> str` | Uppercases ASCII `a-z`. |
| `.to_lower()` | `-> str` | Lowercases ASCII `A-Z`. |
| `.contains(pat)` | `(str) -> bool` | Substring check. |
| `.starts_with(prefix)` | `(str) -> bool` | Prefix check. |
| `.ends_with(suffix)` | `(str) -> bool` | Suffix check. |
| `.split(sep)` | `(str) -> List<str>` | Splits by exact separator `sep`. |
| `.replace(from, to)` | `(str, str) -> str` | Replaces all occurrences of `from` with `to`. |
| `.slice(start, end)` | `(i64, i64) -> str` | **Byte** slice `[start..end)`, safely clamped to `[0, len]`. |
| `.index_of(pat)` | `(str) -> Option<i64>` | First **byte** offset of `pat`, or `none`. |
| `.repeat(n)` | `(i64) -> str` | Repeats string `n` times (`""` if `n <= 0`). |
| `.char_at(idx)` | `(i64) -> Option<i64>` | **Byte value (`0..=255`)** at byte offset `idx`, or `none` if OOB! *(Not a `str`!)* |
| `.chars_len()` | `-> i64` | Number of UTF-8 Unicode scalar values (codepoints). |
| `.chars()` | `-> List<str>` | Splits into 1-codepoint UTF-8 strings. |
| `.graphemes_len()` | `-> i64` | Number of extended grapheme clusters (handles combining marks, variation selectors, skin-tone modifiers). |
| `.graphemes()` | `-> List<str>` | Splits into extended grapheme cluster strings. |
| `.slice_chars(start, end)` | `(i64, i64) -> str` | Unicode-safe slice by **codepoint** indices `[start..end)`. |
| `.parse_i64()` | `-> Result<i64, str>` | Parses signed decimal integer (`"-42"` -> `ok(-42)`). |
| `.parse_f64()` | `-> Result<f64, str>` | Parses floating-point decimal (`"3.14"` -> `ok(3.14)`). |
| `.regex_match(pat)` | `(str) -> bool` | Regex match test (equivalent to `regex_is_match(pat, s)`). |
| `.regex_find(pat)` | `(str) -> Option<str>` | First regex match substring (`regex_find(pat, s)`). |
| `.regex_replace(pat, rep)` | `(str, str) -> str` | Replaces all regex matches (`regex_replace(pat, s, rep)`). |

### `List<T>` Methods
| Method | Signature | Behavior |
| :--- | :--- | :--- |
| `.len()` | `-> i64` | Element count. |
| `.is_empty()` | `-> bool` | `true` iff `.len() == 0`. |
| `.push(val)` | `(T) -> ()` | Appends element in place (mutates list contents). |
| `.pop()` | `-> Option<T>` | Removes and returns last element, or `none` if empty. |
| `.get(idx)` | `(i64) -> Option<T>` | Safe bounds-checked lookup (`none` if `< 0` or `>= len`). |
| `.set(idx, val)` | `(i64, T) -> ()` | Bounds-checked element overwrite (traps if OOB). |
| `.contains(val)` | `(T) -> bool` | Structural equality membership check. |
| `.reverse()` | `-> List<T>` | Returns a **new** reversed `List<T>` (does not mutate original). |
| `.slice(start, end)` | `(i64, i64) -> List<T>` | Returns a **new** sublist `[start..end)`, safely clamped. |
| `.as_slice()` | `-> [T]` | Zero-copy slice view `[T]` over the list buffer. |
| `.join(sep)` | `(str) -> str` | Available on `List<str>`: joins elements with `sep`. |
| `.map(f)` | `(fn(T) -> U) -> List<U>` | Transforms every element into a new list. |
| `.filter(pred)` | `(fn(T) -> bool) -> List<T>` | Keeps elements where `pred(el)` is `true`. |
| `.fold(init, f)` | `(A, fn(A, T) -> A) -> A` | Left fold from `init`. |
| `.find(pred)` | `(fn(T) -> bool) -> Option<T>` | First matching element or `none`. |
| `.any(pred)` | `(fn(T) -> bool) -> bool` | `true` if any element satisfies `pred`. |
| `.all(pred)` | `(fn(T) -> bool) -> bool` | `true` if all elements satisfy `pred` (`true` on empty list). |

*Indexing & Iteration:* `xs[i]` reads (traps on OOB), `xs[i] = v` writes (traps on OOB), `for x in xs { ... }` iterates in order.

### `Map<K, V>` Methods
Create with `let m: Map<K, V> = map_new()`. Insertion order is deterministically preserved.

| Method | Signature | Behavior |
| :--- | :--- | :--- |
| `.len()` | `-> i64` | Number of entries. |
| `.is_empty()` | `-> bool` | `true` iff `.len() == 0`. |
| `.set(k, v)` | `(K, V) -> ()` | Inserts or updates entry for `k`. |
| `.get(k)` | `(K) -> Option<V>` | Lookup value or `none`. |
| `.has(k)` | `(K) -> bool` | Key existence check. |
| `.remove(k)` | `(K) -> Option<V>` | Removes entry and returns previous value if present. |
| `.keys()` | `-> List<K>` | Returns list of keys in insertion order. |

### `Option<T>` Methods
| Method | Signature | Behavior |
| :--- | :--- | :--- |
| `.is_some()` | `-> bool` | `true` iff `some(_)`. |
| `.is_none()` | `-> bool` | `true` iff `none`. |
| `.unwrap()` | `-> T` | Extracts inner value; **traps** on `none`. |
| `.unwrap_or(default)` | `(T) -> T` | Returns inner value or `default`. |
| `.map(f)` | `(fn(T) -> U) -> Option<U>` | Maps `some(v)` to `some(f(v))`; leaves `none` as `none`. |
| `.and_then(f)` | `(fn(T) -> Option<U>) -> Option<U>` | Flat-maps `some(v)` to `f(v)`; leaves `none` as `none`. |

### `Result<T, E>` Methods
| Method | Signature | Behavior |
| :--- | :--- | :--- |
| `.is_ok()` | `-> bool` | `true` iff `ok(_)`. |
| `.is_err()` | `-> bool` | `true` iff `err(_)`. |
| `.unwrap()` | `-> T` | Extracts `ok` value; **traps** on `err(_)`. |
| `.unwrap_or(default)` | `(T) -> T` | Returns `ok` value or `default`. |
| `.map(f)` | `(fn(T) -> U) -> Result<U, E>` | Maps `ok(v)` to `ok(f(v))`; preserves `err(e)`. |

### Fixed Array `[T; N]` & Slice `[T]` Methods
| Method | Available On | Signature | Behavior |
| :--- | :--- | :--- | :--- |
| `.len()` | `[T; N]`, `[T]` | `-> i64` | Element count. |
| `.is_empty()` | `[T; N]`, `[T]` | `-> bool` | `true` iff `len == 0`. |
| `.get(idx)` | `[T; N]`, `[T]` | `(i64) -> Option<T>` | Safe bounds-checked lookup. |
| `.slice(start, end)` | `[T; N]`, `[T]` | `(i64, i64) -> [T]` | Clamped sub-slice view (also `arr[start..end]`). |
| `.as_slice()` | `[T; N]` | `-> [T]` | Full slice view. |

---

## 5.2 Math, Numeric Conversions & String Free Functions (`[pure]`)

- **Math**: `abs(x: i64) -> i64`, `min(a: i64, b: i64) -> i64`, `max(a: i64, b: i64) -> i64`
- **Conversions**:
  - `i64_to_f64(v: i64) -> f64`, `f64_to_i64(v: f64) -> i64` (saturating truncation)
  - `i64_to_str(n: i64) -> str`, `u64_to_str(n: u64) -> str`, `f64_to_str(v: f64) -> str` (whole floats format with `.0`, e.g. `4.0`), `bool_to_str(b: bool) -> str`
- **Unicode single scalar lookup**: `str_char_nth(s: str, idx: i64) -> Option<str>` (returns `idx`-th Unicode scalar as a 1-char `str`, unlike `.char_at(idx)` which returns a byte `Option<i64>`).
- **Free-function aliases** (equivalent to receiver methods above):
  - `str_len`, `str_concat`, `str_eq`, `str_slice`, `str_contains`, `str_starts_with`, `str_ends_with`, `str_trim`, `str_split`, `str_replace`, `str_index_of`, `str_parse_i64`, `str_parse_f64`, `str_to_upper`, `str_to_lower`, `str_repeat`, `str_char_at`, `str_chars_len`, `str_chars`, `str_graphemes_len`, `str_graphemes`, `str_slice_chars`
  - `list_new`, `list_push`, `list_pop`, `list_len`, `list_get`, `list_set`, `list_map`, `list_filter`, `list_fold`, `list_find`, `list_any`, `list_all`
  - `map_new`, `map_set`, `map_get`, `map_has`, `map_len`, `map_remove`

---

## 5.3 Pure Regex Engine (`[pure]`)

Runs identically on WASM, Browser Playground, and Native:
- `regex_is_match(pattern: str, text: str) -> bool` (or `text.regex_match(pattern)`)
- `regex_find(pattern: str, text: str) -> Option<str>` (or `text.regex_find(pattern)`)
- `regex_find_all(pattern: str, text: str) -> List<str>`
- `regex_replace(pattern: str, text: str, replacement: str) -> str` (or `text.regex_replace(pattern, replacement)`)

**Supported Regex Syntax:**
- Literal chars and `.` (any char except `\n`)
- Anchors: `^` (start), `$` (end)
- Alternation & grouping: `a|b`, `(foo|bar)+`
- Character classes: `[abc]`, `[a-z0-9_]`, negated `[^0-9]`
- Shorthand escapes: `\d` (digit), `\D`, `\w` (word), `\W`, `\s` (whitespace), `\S`, plus escaped metacharacters `\.`, `\+`, etc.
- Quantifiers: `*` (0+), `+` (1+), `?` (0 or 1), `{m}`, `{m,}`, `{m,n}`

```rust
test "pure regex operations" {
    assert "user42@ia.dev".regex_match("^[a-z]+\\d+@[a-z]+\\.[a-z]{2,}$")
    assert regex_find_all("\\d+", "a12 b345 c6") == ["12", "345", "6"]
    assert "foo 123 bar 456".regex_replace("\\d+", "#") == "foo # bar #"
}
```

---

## 5.4 Gregorian Dates & Timezones (`[pure]`)

All timestamps are signed `i64` milliseconds since `1970-01-01T00:00:00Z`.
`tz_offset_min` is signed minutes east of UTC (`0` = UTC, `60` = `+01:00`, `-300` = `-05:00`; get local offset via `time_local_offset_min()` `[io]`).

| Function | Signature | Behavior |
| :--- | :--- | :--- |
| `date_from_ymd_hms(y, m, d, h, min, s, tz)` | `(i64 x 7) -> i64` | Constructs Unix epoch ms from calendar date/time + TZ offset. |
| `date_parts(epoch_ms, tz)` | `(i64, i64) -> (i64, i64, i64, i64, i64, i64)` | Returns `(year, month, day, hour, minute, second)`. |
| `date_format_iso(epoch_ms, tz)` | `(i64, i64) -> str` | Formats ISO-8601 (`"2026-04-09T14:30:00Z"` or `"+02:00"` / `"-05:00"`). |
| `date_parse_iso(iso)` | `str -> Result<i64, str>` | Parses ISO-8601 date/datetime (with `Z` or `±HH:MM`) into epoch ms. |
| `date_weekday(epoch_ms, tz)` | `(i64, i64) -> i64` | Returns day of week: **`0` = Monday, `1` = Tuesday, ..., `5` = Saturday, `6` = Sunday**. |
| `date_add_days(epoch_ms, days)` | `(i64, i64) -> i64` | Adds `days * 86_400_000` ms (supports negative days). |

```rust
test "dates and timezones" {
    let ts = date_from_ymd_hms(2026, 1, 1, 12, 0, 0, 0)
    assert date_format_iso(ts, 0) == "2026-01-01T12:00:00Z"
    assert date_weekday(ts, 0) == 3 // Thursday (Mon=0..Sun=6)
    let (y, m, d, hh, mm, ss) = date_parts(date_add_days(ts, 31), 120)
    assert y == 2026 && m == 2 && d == 1 && hh == 14 && mm == 0 && ss == 0
}
```

---

## 5.5 URL Encoding & Query Parameters (`[pure]`)

- `url_encode(s: str) -> str` — RFC 3986 percent-encoding (`"hello world"` -> `"hello%20world"`).
- `url_decode(s: str) -> str` — Decodes `%XX` and `+` spaces.
- `url_query_get(url: str, key: str) -> Option<str>` — Extracts and URL-decodes query parameter `key` from a full URL or query string.

---

## 5.6 JSON & Cryptography (`[pure]`)

### JSON Helpers (`[pure]`)
- `json_is_valid(raw: str) -> bool` — Structural validity check.
- `json_escape(s: str) -> str` — Escapes quotes, backslashes, and control characters for embedding inside `"..."`.
- `json_get_str(raw: str, key: str) -> Result<str, str>`
- `json_get_i64(raw: str, key: str) -> Result<i64, str>`
- `json_get_f64(raw: str, key: str) -> Result<f64, str>`
- `json_get_bool(raw: str, key: str) -> Result<bool, str>`
- `json_get_raw(raw: str, key: str) -> Result<str, str>` — Extracts raw JSON token (object, array, primitive) for nested parsing.
- `json_array_items(raw: str) -> Result<List<str>, str>` — Splits top-level JSON array into raw element strings.

### Hashing & Deterministic PRNG (`[pure]`)
- `hash_sha256(s: str) -> str` — Lowercase 64-character FIPS 180-4 SHA-256 hex digest.
- `hash_fnv64(s: str) -> u64` — 64-bit FNV-1a hash.
- `rand_next(seed: u64) -> u64` — Deterministic SplitMix64 PRNG step (`seed = rand_next(seed)`).

---

## 5.7 Pure Web HTML DSL (`[pure]`)

All text content and attribute values passed to `text`, `h1`, `p`, `btn`, `btn_attrs`, `attr` are **automatically HTML-escaped** to prevent XSS:

| Function | Signature | Rendered Output |
| :--- | :--- | :--- |
| `text(s)` | `str -> Html` | Escaped text node |
| `el(tag, attrs, children)` | `(str, str, List<Html>) -> Html` | `<tag attrs>...children...</tag>` |
| `div(attrs, children)` | `(str, List<Html>) -> Html` | `<div attrs>...</div>` *(note: bare class string or `attr(...)`)* |
| `span(attrs, children)` | `(str, List<Html>) -> Html` | `<span attrs>...</span>` |
| `h1(content)` | `str -> Html` | `<h1>escaped</h1>` |
| `p(content)` | `str -> Html` | `<p>escaped</p>` |
| `btn(label, action)` | `(str, str) -> Html` | `<button data-ia-click="action">label</button>` |
| `btn_attrs(attrs, label, action)` | `(str, str, str) -> Html` | `<button attrs data-ia-click="action">label</button>` |
| `input(attrs, value, action)` | `(str, str, str) -> Html` | `<input attrs value="value" data-ia-input="action" />` |
| `on_click(action)` | `str -> str` | `data-ia-click="action"` |
| `on_input(action)` | `str -> str` | `data-ia-input="action"` |
| `on_submit(action)` | `str -> str` | `data-ia-submit="action"` |
| `attr(name, value)` | `(str, str) -> str` | `name="escaped_value"` |
| `attrs_join(list)` | `List<str> -> str` | Joins non-empty attribute fragments with single spaces |
| `html_to_str(h)` | `Html -> str` | Converts `Html` to raw HTML string |
