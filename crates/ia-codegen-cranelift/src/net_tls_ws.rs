//! Native TLS/HTTPS HTTP/1.1 client, full-featured HTTP server registry (headers & query params),
//! and RFC 6455 WebSocket client + server upgrade (`ws://` & `wss://`) shared by Cranelift JIT and Wasmtime.

use base64::Engine;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

static TLS_CONFIG: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("rustls safe TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(cfg)
});

enum Transport {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Transport::Plain(s) => s.read(buf),
            Transport::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Transport::Plain(s) => s.write(buf),
            Transport::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Transport::Plain(s) => s.flush(),
            Transport::Tls(s) => s.flush(),
        }
    }
}

fn connect_transport(host: &str, port: u16, use_tls: bool, timeout: Duration) -> Result<Transport, String> {
    let connect_target = format!("{host}:{port}");
    let addr = connect_target
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for `{connect_target}`: {e}"))?
        .next()
        .ok_or_else(|| format!("no socket address found for `{connect_target}`"))?;
    let stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("TCP connect failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if use_tls {
        let server_name = ServerName::try_from(host.to_string())
            .map_err(|e| format!("invalid TLS server name `{host}`: {e}"))?;
        let conn = ClientConnection::new(Arc::clone(&TLS_CONFIG), server_name)
            .map_err(|e| format!("TLS init failed: {e}"))?;
        Ok(Transport::Tls(Box::new(StreamOwned::new(conn, stream))))
    } else {
        Ok(Transport::Plain(stream))
    }
}

fn parse_url_parts(url: &str) -> Result<(bool, String, u16, String, String), String> {
    let (use_tls, default_port, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, 443u16, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, 80u16, r)
    } else if let Some(r) = url.strip_prefix("wss://") {
        (true, 443u16, r)
    } else if let Some(r) = url.strip_prefix("ws://") {
        (false, 80u16, r)
    } else {
        return Err("URL must start with `http://`, `https://`, `ws://`, or `wss://`".to_string());
    };
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
        let parsed = p
            .parse::<u16>()
            .map_err(|_| format!("invalid port `{p}` in URL"))?;
        (h.to_string(), parsed)
    } else {
        (host_port.to_string(), default_port)
    };
    Ok((use_tls, host, port, host_port.to_string(), path.to_string()))
}

fn decode_chunked_body(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = std::str::from_utf8(&raw[pos..pos + rel]).unwrap_or("").trim();
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(hex_part, 16) else {
            break;
        };
        pos += rel + 2;
        if chunk_len == 0 {
            break;
        }
        let end = (pos + chunk_len).min(raw.len());
        out.extend_from_slice(&raw[pos..end]);
        pos = end;
        if raw.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        }
    }
    out
}

/// Full HTTP/1.1 + HTTPS/TLS client supporting GET/POST/PUT/PATCH/DELETE and custom headers.
pub fn http_request_full(
    method: &str,
    url: &str,
    extra_headers: &str,
    body: Option<&str>,
    content_type: Option<&str>,
) -> Result<String, String> {
    let (use_tls, host, port, host_header, path) = parse_url_parts(url)?;
    let mut transport = connect_transport(&host, port, use_tls, Duration::from_secs(10))?;

    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: ia-lang/0.4\r\nAccept-Encoding: identity\r\nConnection: close\r\n"
    );
    let mut has_ct = false;
    for line in extra_headers.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, _)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-type")
        {
            has_ct = true;
        }
        req.push_str(trimmed);
        req.push_str("\r\n");
    }
    if let Some(b) = body {
        if !has_ct {
            let ct = content_type.unwrap_or("text/plain");
            req.push_str(&format!("Content-Type: {ct}\r\n"));
        }
        req.push_str(&format!("Content-Length: {}\r\n\r\n{b}", b.len()));
    } else {
        req.push_str("\r\n");
    }

    transport
        .write_all(req.as_bytes())
        .map_err(|e| format!("HTTP write failed: {e}"))?;
    let _ = transport.flush();

    let mut buf = Vec::new();
    match transport.read_to_end(&mut buf) {
        Ok(_) => {}
        Err(e) if !buf.is_empty() && e.kind() == std::io::ErrorKind::UnexpectedEof => {}
        Err(e) => return Err(format!("HTTP read failed: {e}")),
    }

    let (head_bytes, body_bytes) = if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        (&buf[..pos], &buf[pos + 4..])
    } else if let Some(pos) = buf.windows(2).position(|w| w == b"\n\n") {
        (&buf[..pos], &buf[pos + 2..])
    } else {
        (&[][..], &buf[..])
    };
    let head_str = String::from_utf8_lossy(head_bytes);
    let is_chunked = head_str
        .lines()
        .any(|l| l.to_ascii_lowercase().contains("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    if is_chunked {
        let decoded = decode_chunked_body(body_bytes);
        Ok(String::from_utf8_lossy(&decoded).into_owned())
    } else {
        Ok(String::from_utf8_lossy(body_bytes).into_owned())
    }
}

pub fn http_request_simple(
    method: &str,
    url: &str,
    body: Option<&str>,
    content_type: Option<&str>,
) -> Result<String, String> {
    http_request_full(method, url, "", body, content_type)
}

pub fn http_get_simple(url: &str) -> Result<String, String> {
    http_request_simple("GET", url, None, None)
}

// === HTTP Server Registry (with headers, query string & WebSocket upgrade) ===

struct PendingHttpReq {
    stream: TcpStream,
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: String,
}

struct HttpRegistry {
    listeners: HashMap<i64, TcpListener>,
    requests: HashMap<i64, PendingHttpReq>,
    next_id: i64,
}

static HTTP_REGISTRY: LazyLock<Mutex<HttpRegistry>> = LazyLock::new(|| {
    Mutex::new(HttpRegistry {
        listeners: HashMap::new(),
        requests: HashMap::new(),
        next_id: 1,
    })
});

pub fn http_listen_shared(addr: &str) -> Result<i64, String> {
    let mut last_err = None;
    let mut listener_opt = None;
    for attempt in 0..8 {
        match TcpListener::bind(addr) {
            Ok(l) => {
                listener_opt = Some(l);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && attempt < 7 => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    let listener = listener_opt.ok_or_else(|| {
        format!(
            "http_listen failed: {}",
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "bind failed".into())
        )
    })?;
    let mut reg = HTTP_REGISTRY.lock().unwrap();
    let id = reg.next_id;
    reg.next_id += 1;
    reg.listeners.insert(id, listener);
    Ok(id)
}

pub fn http_local_port_shared(srv: i64) -> i64 {
    let reg = HTTP_REGISTRY.lock().unwrap();
    reg.listeners
        .get(&srv)
        .and_then(|l| l.local_addr().ok())
        .map(|a| i64::from(a.port()))
        .unwrap_or(0)
}

pub fn http_accept_shared(srv: i64) -> Result<i64, String> {
    let listener = {
        let reg = HTTP_REGISTRY.lock().unwrap();
        let l = reg
            .listeners
            .get(&srv)
            .ok_or_else(|| "invalid http server handle".to_string())?;
        l.try_clone().map_err(|e| e.to_string())?
    };
    let (stream, _) = listener.accept().map_err(|e| format!("http_accept failed: {e}"))?;
    register_accepted_http_stream(stream)
}

pub fn http_try_accept_shared(srv: i64) -> Option<i64> {
    let listener = {
        let reg = HTTP_REGISTRY.lock().unwrap();
        reg.listeners.get(&srv).and_then(|l| l.try_clone().ok())
    }?;
    let _ = listener.set_nonblocking(true);
    let accepted = listener.accept();
    let _ = listener.set_nonblocking(false);
    match accepted {
        Ok((stream, _)) => {
            let _ = stream.set_nonblocking(false);
            register_accepted_http_stream(stream).ok()
        }
        Err(_) => None,
    }
}

fn register_accepted_http_stream(stream: TcpStream) -> Result<i64, String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut req_line = String::new();
    let _ = reader.read_line(&mut req_line);
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let raw_target = parts.next().unwrap_or("/");
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };

    let mut headers = Vec::new();
    let mut content_length: usize = 0;
    loop {
        let mut hline = String::new();
        match reader.read_line(&mut hline) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if hline == "\r\n" || hline == "\n" {
                    break;
                }
                if let Some((k, v)) = hline.split_once(':') {
                    let key = k.trim().to_string();
                    let val = v.trim().to_string();
                    if key.eq_ignore_ascii_case("content-length") {
                        content_length = val.parse::<usize>().unwrap_or(0);
                    }
                    headers.push((key, val));
                }
            }
        }
    }
    let body = if content_length > 0 && content_length <= 8 * 1024 * 1024 {
        let mut buf = vec![0u8; content_length];
        let _ = reader.read_exact(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    } else {
        String::new()
    };

    let mut reg = HTTP_REGISTRY.lock().unwrap();
    let rid = reg.next_id;
    reg.next_id += 1;
    reg.requests.insert(
        rid,
        PendingHttpReq {
            stream,
            method,
            path,
            query,
            headers,
            body,
        },
    );
    Ok(rid)
}

pub fn http_req_field_shared(req: i64, which: u8) -> String {
    let reg = HTTP_REGISTRY.lock().unwrap();
    match reg.requests.get(&req) {
        Some(r) => match which {
            0 => r.method.clone(),
            1 => r.path.clone(),
            2 => r.body.clone(),
            3 => r.query.clone(),
            _ => String::new(),
        },
        None => String::new(),
    }
}

pub fn http_req_header_shared(req: i64, name: &str) -> Option<String> {
    let reg = HTTP_REGISTRY.lock().unwrap();
    let r = reg.requests.get(&req)?;
    r.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(h) = std::str::from_utf8(&bytes[i + 1..i + 3])
                && let Ok(v) = u8::from_str_radix(h, 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(b'%');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn http_req_query_param_shared(req: i64, key: &str) -> Option<String> {
    let reg = HTTP_REGISTRY.lock().unwrap();
    let r = reg.requests.get(&req)?;
    for pair in r.query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(k) == key {
            return Some(percent_decode(v));
        }
    }
    None
}

fn http_status_reason(status: i64) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

pub fn http_respond_shared(
    req: i64,
    status: i64,
    content_type: &str,
    body: &str,
) -> Result<(), String> {
    let hdr = format!("Content-Type: {content_type}");
    http_respond_headers_shared(req, status, &hdr, body)
}

pub fn http_respond_headers_shared(
    req: i64,
    status: i64,
    headers: &str,
    body: &str,
) -> Result<(), String> {
    let mut pending = {
        let mut reg = HTTP_REGISTRY.lock().unwrap();
        reg.requests
            .remove(&req)
            .ok_or_else(|| "invalid http request handle".to_string())?
    };
    let reason = http_status_reason(status);
    let mut head = format!("HTTP/1.1 {status} {reason}\r\n");
    let mut has_cl = false;
    for line in headers.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some((k, _)) = t.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            has_cl = true;
        }
        head.push_str(t);
        head.push_str("\r\n");
    }
    if !has_cl {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    pending
        .stream
        .write_all(head.as_bytes())
        .map_err(|e| e.to_string())?;
    pending
        .stream
        .write_all(body.as_bytes())
        .map_err(|e| e.to_string())?;
    pending.stream.flush().map_err(|e| e.to_string())
}

pub fn http_close_shared(srv: i64) {
    let mut reg = HTTP_REGISTRY.lock().unwrap();
    reg.listeners.remove(&srv);
}

// === Pure-Rust SHA-1 (RFC 3174) for RFC 6455 WebSocket Handshake ===

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn ws_accept_key(sec_key: &str) -> String {
    let concat = format!("{}258EAFA5-E914-47DA-95CA-C5AB0DC85B11", sec_key.trim());
    let digest = sha1_digest(concat.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(digest)
}

// === RFC 6455 WebSocket Client & Upgraded Server Registry ===

struct WsConn {
    stream: Transport,
    is_client: bool,
    mask_seed: u32,
}

struct WsRegistry {
    conns: HashMap<i64, Arc<Mutex<WsConn>>>,
    next_id: i64,
}

static WS_REGISTRY: LazyLock<Mutex<WsRegistry>> = LazyLock::new(|| {
    Mutex::new(WsRegistry {
        conns: HashMap::new(),
        next_id: 1,
    })
});

fn ws_write_frame(conn: &mut WsConn, opcode: u8, payload: &[u8]) -> Result<(), String> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | (opcode & 0x0F));
    let mask_bit: u8 = if conn.is_client { 0x80 } else { 0x00 };
    if payload.len() < 126 {
        frame.push(mask_bit | (payload.len() as u8));
    } else if payload.len() <= 65535 {
        frame.push(mask_bit | 126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(mask_bit | 127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    if conn.is_client {
        conn.mask_seed = conn.mask_seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let mask = conn.mask_seed.to_be_bytes();
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
    } else {
        frame.extend_from_slice(payload);
    }
    conn.stream
        .write_all(&frame)
        .map_err(|e| format!("ws write failed: {e}"))?;
    conn.stream
        .flush()
        .map_err(|e| format!("ws flush failed: {e}"))
}

fn ws_read_frame(conn: &mut WsConn) -> Result<(u8, Vec<u8>), String> {
    let mut hdr = [0u8; 2];
    conn.stream
        .read_exact(&mut hdr)
        .map_err(|e| format!("ws read failed: {e}"))?;
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let len_code = hdr[1] & 0x7F;
    let len: usize = if len_code < 126 {
        len_code as usize
    } else if len_code == 126 {
        let mut b = [0u8; 2];
        conn.stream
            .read_exact(&mut b)
            .map_err(|e| format!("ws read len16 failed: {e}"))?;
        u16::from_be_bytes(b) as usize
    } else {
        let mut b = [0u8; 8];
        conn.stream
            .read_exact(&mut b)
            .map_err(|e| format!("ws read len64 failed: {e}"))?;
        u64::from_be_bytes(b) as usize
    };
    if len > 16 * 1024 * 1024 {
        return Err("ws frame too large (> 16 MiB)".to_string());
    }
    let mask = if masked {
        let mut m = [0u8; 4];
        conn.stream
            .read_exact(&mut m)
            .map_err(|e| format!("ws read mask failed: {e}"))?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len];
    if len > 0 {
        conn.stream
            .read_exact(&mut payload)
            .map_err(|e| format!("ws read payload failed: {e}"))?;
    }
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i & 3];
        }
    }
    Ok((opcode, payload))
}

pub fn ws_connect_shared(url: &str) -> Result<i64, String> {
    let (use_tls, host, port, host_header, path) = parse_url_parts(url)?;
    let mut transport = connect_transport(&host, port, use_tls, Duration::from_secs(10))?;
    let key_bytes = [0x49u8, 0x41, 0x2D, 0x57, 0x53, 0x2D, 0x4B, 0x45, 0x59, 0x2D, 0x30, 0x34, 0x21, 0x23, 0x24, 0x25];
    let sec_key = base64::engine::general_purpose::STANDARD.encode(key_bytes);
    let expected_accept = ws_accept_key(&sec_key);
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {sec_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    transport
        .write_all(req.as_bytes())
        .map_err(|e| format!("ws handshake write failed: {e}"))?;
    let _ = transport.flush();

    // Read handshake HTTP response byte-by-byte until \r\n\r\n so no frame bytes are over-read
    let mut resp = Vec::new();
    let mut byte = [0u8; 1];
    while resp.len() < 8192 {
        transport
            .read_exact(&mut byte)
            .map_err(|e| format!("ws handshake read failed: {e}"))?;
        resp.push(byte[0]);
        if resp.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let resp_str = String::from_utf8_lossy(&resp);
    let status_ok = resp_str.lines().next().is_some_and(|l| l.contains("101"));
    if !status_ok {
        return Err(format!("ws handshake rejected: {}", resp_str.lines().next().unwrap_or("")));
    }
    let accept_ok = resp_str.lines().any(|l| {
        if let Some((k, v)) = l.split_once(':') {
            k.trim().eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == expected_accept
        } else {
            false
        }
    });
    if !accept_ok {
        return Err("ws handshake invalid Sec-WebSocket-Accept".to_string());
    }

    let mut reg = WS_REGISTRY.lock().unwrap();
    let id = reg.next_id;
    reg.next_id += 1;
    reg.conns.insert(
        id,
        Arc::new(Mutex::new(WsConn {
            stream: transport,
            is_client: true,
            mask_seed: 0x1357_9BDF ^ (id as u32),
        })),
    );
    Ok(id)
}

pub fn http_upgrade_ws_shared(req: i64) -> Result<i64, String> {
    let mut pending = {
        let mut reg = HTTP_REGISTRY.lock().unwrap();
        reg.requests
            .remove(&req)
            .ok_or_else(|| "invalid http request handle".to_string())?
    };
    let sec_key = pending
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
        .map(|(_, v)| v.clone())
        .ok_or_else(|| "missing Sec-WebSocket-Key header".to_string())?;
    let accept = ws_accept_key(&sec_key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    pending
        .stream
        .write_all(resp.as_bytes())
        .map_err(|e| format!("ws upgrade write failed: {e}"))?;
    pending
        .stream
        .flush()
        .map_err(|e| format!("ws upgrade flush failed: {e}"))?;

    let mut reg = WS_REGISTRY.lock().unwrap();
    let id = reg.next_id;
    reg.next_id += 1;
    reg.conns.insert(
        id,
        Arc::new(Mutex::new(WsConn {
            stream: Transport::Plain(pending.stream),
            is_client: false,
            mask_seed: 0,
        })),
    );
    Ok(id)
}

pub fn ws_send_shared(ws: i64, msg: &str) -> Result<(), String> {
    let arc = {
        let reg = WS_REGISTRY.lock().unwrap();
        reg.conns
            .get(&ws)
            .cloned()
            .ok_or_else(|| "invalid websocket handle".to_string())?
    };
    let mut conn = arc.lock().unwrap();
    ws_write_frame(&mut conn, 0x1, msg.as_bytes())
}

pub fn ws_recv_shared(ws: i64) -> Result<String, String> {
    let arc = {
        let reg = WS_REGISTRY.lock().unwrap();
        reg.conns
            .get(&ws)
            .cloned()
            .ok_or_else(|| "invalid websocket handle".to_string())?
    };
    let mut conn = arc.lock().unwrap();
    loop {
        let (opcode, payload) = ws_read_frame(&mut conn)?;
        match opcode {
            0x1 | 0x2 => return Ok(String::from_utf8_lossy(&payload).into_owned()),
            0x8 => return Err("websocket closed".to_string()),
            0x9 => {
                // Ping -> reply with Pong
                let _ = ws_write_frame(&mut conn, 0xA, &payload);
            }
            0xA => continue, // Pong
            _ => continue,
        }
    }
}

pub fn ws_close_shared(ws: i64) {
    let removed = {
        let mut reg = WS_REGISTRY.lock().unwrap();
        reg.conns.remove(&ws)
    };
    if let Some(arc) = removed
        && let Ok(mut conn) = arc.lock()
    {
        let _ = ws_write_frame(&mut conn, 0x8, &[]);
    }
}
