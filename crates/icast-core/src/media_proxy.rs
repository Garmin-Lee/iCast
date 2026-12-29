// SPDX-License-Identifier: GPL-3.0-only
//! 本地媒体代理：把 AirPlay `/play` 与 DLNA 上游地址签成仅本机可访问的回环 URL，
//! 经 WinHTTP 拉取后转给 WebView2，并对 HLS 清单做同源重写。

use std::io::{Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs,
};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use sha2::{Digest, Sha256};

const MAX_URL_LEN: usize = 16384;
const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_PLAYLIST_BYTES: usize = 4 * 1024 * 1024;
const STREAM_CHUNK: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_CONNECTIONS: usize = 24;
const HMAC_BLOCK: usize = 64;
const SECRET_LEN: usize = 32;

const IPHONE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";
const CORS_HEADERS: &str = "Access-Control-Allow-Origin: *\r\n\
Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n\
Access-Control-Allow-Headers: Range\r\n\
Access-Control-Expose-Headers: Content-Length, Content-Range, Content-Type, Accept-Ranges, X-ICast-Kind\r\n";

/// 注册上游播放地址后交给界面的代理结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedMedia {
    pub proxy_url: String,
    pub kind: String,
    pub likely_live: bool,
    pub source_label: String,
}

/// 仅监听 127.0.0.1 的签名媒体代理。
pub struct MediaProxy {
    inner: Arc<Inner>,
    accept_thread: Mutex<Option<JoinHandle<()>>>,
}

struct Inner {
    port: u16,
    secret: [u8; SECRET_LEN],
    generation: AtomicU64,
    stop: AtomicBool,
    active: AtomicUsize,
    allow_loopback: AtomicBool,
}

#[derive(Clone)]
struct Signer {
    port: u16,
    generation: u64,
    secret: [u8; SECRET_LEN],
    allow_loopback: bool,
}

#[derive(Debug, Clone)]
struct ParsedUrl {
    https: bool,
    host: String,
    port: u16,
    path_and_query: String,
    private_lan: bool,
    loopback: bool,
}

struct HttpRequest {
    method: String,
    target: String,
    range: Option<String>,
}

struct UpstreamMeta {
    status: u32,
    final_url: String,
    content_type: Option<String>,
    content_length: Option<u64>,
    content_range: Option<String>,
    accept_ranges: Option<String>,
}

impl MediaProxy {
    /// 绑定 `127.0.0.1:0` 并启动接受循环。
    pub fn start() -> Result<Self, String> {
        let listener =
            TcpListener::bind("127.0.0.1:0").map_err(|e| format!("媒体代理监听失败：{e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("读取媒体代理端口失败：{e}"))?
            .port();
        let secret = generate_secret()?;
        let inner = Arc::new(Inner {
            port,
            secret,
            generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            allow_loopback: AtomicBool::new(false),
        });
        let thread_inner = Arc::clone(&inner);
        let accept_thread = thread::Builder::new()
            .name("icast-media-proxy".into())
            .spawn(move || accept_loop(listener, thread_inner))
            .map_err(|e| format!("媒体代理线程启动失败：{e}"))?;
        Ok(Self {
            inner,
            accept_thread: Mutex::new(Some(accept_thread)),
        })
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    /// 校验上游地址、提升会话代际，并返回当前代际的签名代理 URL。
    pub fn register_play_url(&self, upstream_url: &str) -> Result<PreparedMedia, String> {
        let url = upstream_url.trim();
        let parsed = validate_upstream_url(url, self.inner.allow_loopback.load(Ordering::SeqCst))?;
        let generation = self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let signer = Signer {
            port: self.inner.port,
            generation,
            secret: self.inner.secret,
            allow_loopback: self.inner.allow_loopback.load(Ordering::SeqCst),
        };
        let (kind, likely_live, source_label) = classify_media(url, &parsed);
        Ok(PreparedMedia {
            proxy_url: signer.sign_url(url),
            kind,
            likely_live,
            source_label,
        })
    }

    /// 提升代际，使旧代理 URL 与进行中的旧会话传输立即失效。
    pub fn clear_session(&self) {
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
    }

    #[cfg(test)]
    fn allow_test_loopback(&self) {
        self.inner.allow_loopback.store(true, Ordering::SeqCst);
    }
}

impl Drop for MediaProxy {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, self.inner.port));
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(20));
        if let Ok(mut guard) = self.accept_thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

fn generate_secret() -> Result<[u8; SECRET_LEN], String> {
    let mut secret = [0u8; SECRET_LEN];
    #[cfg(windows)]
    {
        use windows::Win32::Security::Cryptography::{
            BCryptGenRandom, BCRYPT_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        };
        let status = unsafe {
            BCryptGenRandom(
                BCRYPT_ALG_HANDLE::default(),
                &mut secret,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status.0 != 0 {
            return Err("无法生成媒体代理会话密钥。".to_string());
        }
        if secret.iter().all(|&b| b == 0) {
            return Err("媒体代理会话密钥无效。".to_string());
        }
        Ok(secret)
    }
    #[cfg(not(windows))]
    {
        let _ = &mut secret;
        Err("媒体代理仅支持 Windows。".to_string())
    }
}

fn accept_loop(listener: TcpListener, inner: Arc<Inner>) {
    while !inner.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, addr)) => {
                if inner.stop.load(Ordering::SeqCst) {
                    let _ = stream.shutdown(Shutdown::Both);
                    break;
                }
                if !addr.ip().is_loopback() {
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                let current = inner.active.fetch_add(1, Ordering::SeqCst) + 1;
                if current > MAX_CONNECTIONS {
                    inner.active.fetch_sub(1, Ordering::SeqCst);
                    let mut stream = stream;
                    let _ = write_simple(
                        &mut stream,
                        503,
                        "Service Unavailable",
                        "text/plain; charset=utf-8",
                        b"busy",
                    );
                    continue;
                }
                let worker_inner = Arc::clone(&inner);
                let spawn = thread::Builder::new()
                    .name("icast-media-conn".into())
                    .spawn(move || {
                        let _guard = ConnGuard(Arc::clone(&worker_inner));
                        handle_client(stream, worker_inner);
                    });
                if spawn.is_err() {
                    inner.active.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(_) => {
                if inner.stop.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

struct ConnGuard(Arc<Inner>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

fn handle_client(mut stream: TcpStream, inner: Arc<Inner>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let request = match read_http_request(&mut stream) {
        Ok(req) => req,
        Err(_) => {
            let _ = write_simple(
                &mut stream,
                400,
                "Bad Request",
                "text/plain; charset=utf-8",
                b"bad request",
            );
            return;
        }
    };
    let method = request.method.to_ascii_uppercase();
    if method == "OPTIONS" {
        let _ = write_headers_only(&mut stream, 204, "No Content", &[], None);
        return;
    }
    if method != "GET" && method != "HEAD" {
        let _ = write_simple(
            &mut stream,
            405,
            "Method Not Allowed",
            "text/plain; charset=utf-8",
            b"method not allowed",
        );
        return;
    }
    let (path, query) = split_target(&request.target);
    if path != "/media" {
        let _ = write_simple(
            &mut stream,
            404,
            "Not Found",
            "text/plain; charset=utf-8",
            b"not found",
        );
        return;
    }
    let params = parse_query(query);
    let generation = match params.get("g").and_then(|v| v.parse::<u64>().ok()) {
        Some(v) => v,
        None => {
            let _ = write_forbidden(&mut stream);
            return;
        }
    };
    let encoded = match params.get("u") {
        Some(v) if !v.is_empty() => v,
        _ => {
            let _ = write_forbidden(&mut stream);
            return;
        }
    };
    let signature = match params.get("s") {
        Some(v) if !v.is_empty() => v,
        _ => {
            let _ = write_forbidden(&mut stream);
            return;
        }
    };
    let upstream = match base64url_decode(encoded) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => {
                let _ = write_forbidden(&mut stream);
                return;
            }
        },
        Err(_) => {
            let _ = write_forbidden(&mut stream);
            return;
        }
    };
    if !verify_signature(&inner.secret, generation, &upstream, signature) {
        let _ = write_forbidden(&mut stream);
        return;
    }
    if generation != inner.generation.load(Ordering::SeqCst) {
        let _ = write_forbidden(&mut stream);
        return;
    }
    let allow_loopback = inner.allow_loopback.load(Ordering::SeqCst);
    if validate_upstream_url(&upstream, allow_loopback).is_err() {
        let _ = write_forbidden(&mut stream);
        return;
    }
    if session_aborted(&inner, generation) {
        let _ = write_forbidden(&mut stream);
        return;
    }

    let url_kind = hint_kind_from_url(&upstream);
    let playlist_request = url_kind == "hls" || looks_like_playlist_url(&upstream);
    let forward_range = if playlist_request {
        None
    } else {
        request.range.as_deref()
    };

    #[cfg(windows)]
    {
        if let Err(err) = proxy_upstream(
            &mut stream,
            &inner,
            generation,
            &method,
            &upstream,
            forward_range,
            playlist_request,
        ) {
            if !session_aborted(&inner, generation) {
                let body = err.as_bytes();
                let _ = write_simple(
                    &mut stream,
                    502,
                    "Bad Gateway",
                    "text/plain; charset=utf-8",
                    body,
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (forward_range, playlist_request, generation);
        let _ = write_simple(
            &mut stream,
            502,
            "Bad Gateway",
            "text/plain; charset=utf-8",
            "媒体代理仅支持 Windows。".as_bytes(),
        );
    }
}

fn session_aborted(inner: &Inner, generation: u64) -> bool {
    inner.stop.load(Ordering::SeqCst) || inner.generation.load(Ordering::SeqCst) != generation
}

fn write_forbidden(stream: &mut TcpStream) -> std::io::Result<()> {
    write_simple(
        stream,
        403,
        "Forbidden",
        "text/plain; charset=utf-8",
        b"forbidden",
    )
}

fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, String> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream
            .read(&mut tmp)
            .map_err(|e| format!("读取请求失败：{e}"))?;
        if n == 0 {
            return Err("连接已关闭。".to_string());
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > MAX_HEADER_BYTES {
            return Err("请求头过大。".to_string());
        }
        if find_header_end(&buf).is_some() {
            break;
        }
    }
    let header_end = find_header_end(&buf).ok_or_else(|| "请求头不完整。".to_string())?;
    let header_text =
        std::str::from_utf8(&buf[..header_end]).map_err(|_| "请求头不是有效文本。".to_string())?;
    let mut lines = header_text.split('\n');
    let request_line = lines
        .next()
        .ok_or_else(|| "缺少请求行。".to_string())?
        .trim_end_matches('\r');
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "缺少方法。".to_string())?
        .to_string();
    let target = parts
        .next()
        .ok_or_else(|| "缺少路径。".to_string())?
        .to_string();
    let mut range = None;
    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("Range") {
                range = Some(value.trim().to_string());
            }
        }
    }
    Ok(HttpRequest {
        method,
        target,
        range,
    })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .or_else(|| buf.windows(2).position(|w| w == b"\n\n").map(|i| i + 2))
}

fn split_target(target: &str) -> (&str, &str) {
    let path_query = if let Some(rest) = target.strip_prefix("http://") {
        rest.find('/').map(|i| &rest[i..]).unwrap_or("/")
    } else if let Some(rest) = target.strip_prefix("https://") {
        rest.find('/').map(|i| &rest[i..]).unwrap_or("/")
    } else {
        target
    };
    match path_query.split_once('?') {
        Some((path, query)) => (path, query),
        None => (path_query, ""),
    }
}

fn parse_query(query: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b'+');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn write_simple(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write_headers_only(
        stream,
        status,
        reason,
        &[
            ("Content-Type", content_type.to_string()),
            ("Content-Length", body.len().to_string()),
            ("Cache-Control", "no-store".to_string()),
        ],
        None,
    )?;
    stream.write_all(body)?;
    stream.flush()
}

fn write_headers_only(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    extra: &[(&str, String)],
    kind: Option<&str>,
) -> std::io::Result<()> {
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n{CORS_HEADERS}");
    if let Some(kind) = kind {
        out.push_str("X-ICast-Kind: ");
        out.push_str(kind);
        out.push_str("\r\n");
    }
    for (name, value) in extra {
        if value.bytes().any(|b| b < 0x20 || b == 0x7f) {
            continue;
        }
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    stream.write_all(out.as_bytes())?;
    stream.flush()
}

fn status_reason(status: u32) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        416 => "Range Not Satisfiable",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

// --- HMAC / base64url -------------------------------------------------------

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; HMAC_BLOCK];
    if key.len() > HMAC_BLOCK {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; HMAC_BLOCK];
    let mut opad = [0x5cu8; HMAC_BLOCK];
    for i in 0..HMAC_BLOCK {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let digest = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn sign_message(secret: &[u8; SECRET_LEN], generation: u64, upstream_url: &str) -> [u8; 32] {
    let message = format!("{generation}|{upstream_url}");
    hmac_sha256(secret, message.as_bytes())
}

fn verify_signature(
    secret: &[u8; SECRET_LEN],
    generation: u64,
    upstream_url: &str,
    signature_hex: &str,
) -> bool {
    let expected = sign_message(secret, generation, upstream_url);
    let provided = match hex::decode(signature_hex) {
        Ok(bytes) => bytes,
        Err(_) => return false,
    };
    ct_eq(&expected, &provided)
}

fn base64url_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((data.len() * 4 + 2) / 3);
    let mut i = 0;
    while i + 3 <= data.len() {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | (data[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    match data.len() - i {
        1 => {
            let n = (data[i] as u32) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
        }
        2 => {
            let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        _ => {}
    }
    out
}

fn base64url_decode(input: &str) -> Result<Vec<u8>, String> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }
    let mut cleaned = Vec::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b == b'=' {
            break;
        }
        if val(b).is_none() {
            return Err("base64url 无效。".to_string());
        }
        cleaned.push(b);
    }
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut i = 0;
    while i + 4 <= cleaned.len() {
        let n = ((val(cleaned[i]).unwrap() as u32) << 18)
            | ((val(cleaned[i + 1]).unwrap() as u32) << 12)
            | ((val(cleaned[i + 2]).unwrap() as u32) << 6)
            | (val(cleaned[i + 3]).unwrap() as u32);
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
        i += 4;
    }
    match cleaned.len() - i {
        0 => {}
        2 => {
            let n = ((val(cleaned[i]).unwrap() as u32) << 18)
                | ((val(cleaned[i + 1]).unwrap() as u32) << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        3 => {
            let n = ((val(cleaned[i]).unwrap() as u32) << 18)
                | ((val(cleaned[i + 1]).unwrap() as u32) << 12)
                | ((val(cleaned[i + 2]).unwrap() as u32) << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => return Err("base64url 长度无效。".to_string()),
    }
    Ok(out)
}

impl Signer {
    fn sign_url(&self, upstream_url: &str) -> String {
        let mac = sign_message(&self.secret, self.generation, upstream_url);
        format!(
            "http://127.0.0.1:{}/media?g={}&u={}&s={}",
            self.port,
            self.generation,
            base64url_encode(upstream_url.as_bytes()),
            hex::encode(mac)
        )
    }
}

// --- URL 解析与安全校验 -----------------------------------------------------

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn validate_upstream_url(url: &str, allow_loopback: bool) -> Result<ParsedUrl, String> {
    if url.is_empty() || url.len() > MAX_URL_LEN {
        return Err("上游地址长度无效。".to_string());
    }
    if has_control_chars(url) {
        return Err("上游地址包含非法字符。".to_string());
    }
    let parsed = parse_http_url(url)?;
    if host_is_blocked(&parsed.host, parsed.loopback, allow_loopback) {
        return Err("上游地址指向了不允许的主机。".to_string());
    }
    if let Ok(ip) = parsed.host.parse::<IpAddr>() {
        if ip_is_blocked(ip, allow_loopback) {
            return Err("上游地址指向了不允许的主机。".to_string());
        }
    } else if let Ok(addrs) = (parsed.host.as_str(), parsed.port).to_socket_addrs() {
        for addr in addrs {
            if ip_is_blocked(addr.ip(), allow_loopback) {
                return Err("上游地址指向了不允许的主机。".to_string());
            }
        }
    }
    Ok(parsed)
}

fn host_is_blocked(host: &str, loopback: bool, allow_loopback: bool) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return !allow_loopback;
    }
    if loopback {
        return !allow_loopback;
    }
    false
}

fn ip_is_blocked(ip: IpAddr, allow_loopback: bool) -> bool {
    match canonicalize_ip(ip) {
        IpAddr::V4(v4) => {
            if v4.is_unspecified() || v4.octets() == [169, 254, 169, 254] {
                return true;
            }
            if v4.is_loopback() {
                return !allow_loopback;
            }
            false
        }
        IpAddr::V6(v6) => {
            if v6.is_unspecified() {
                return true;
            }
            if v6.is_loopback() {
                return !allow_loopback;
            }
            false
        }
    }
}

fn canonicalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                IpAddr::V4(v4)
            } else {
                IpAddr::V6(v6)
            }
        }
        other => other,
    }
}

fn ip_is_private_lan(ip: IpAddr) -> bool {
    match canonicalize_ip(ip) {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 10 || (o[0] == 172 && (o[1] & 0xf0) == 16) || (o[0] == 192 && o[1] == 168)
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            (segs[0] & 0xffc0) == 0xfe80 || (segs[0] & 0xfe00) == 0xfc00
        }
    }
}

fn parse_http_url(url: &str) -> Result<ParsedUrl, String> {
    let url = url.split('#').next().unwrap_or(url);
    let (https, rest) = if let Some(rest) = strip_prefix_ignore_ascii_case(url, "https://") {
        (true, rest)
    } else if let Some(rest) = strip_prefix_ignore_ascii_case(url, "http://") {
        (false, rest)
    } else {
        return Err("仅允许 http 或 https 上游地址。".to_string());
    };
    if rest.is_empty() {
        return Err("上游地址缺少主机。".to_string());
    }
    let (authority, path_and_query) = split_authority(rest);
    if authority.is_empty() {
        return Err("上游地址缺少主机。".to_string());
    }
    if authority.contains('@') {
        return Err("上游地址不允许包含用户信息。".to_string());
    }
    let (host, port) = parse_host_port(authority, https)?;
    if host.is_empty() {
        return Err("上游地址缺少主机。".to_string());
    }
    let host_norm = host.trim_end_matches('.').to_string();
    let loopback = {
        let lower = host_norm.to_ascii_lowercase();
        lower == "localhost"
            || lower.ends_with(".localhost")
            || host_norm
                .parse::<IpAddr>()
                .map(|ip| canonicalize_ip(ip).is_loopback())
                .unwrap_or(false)
    };
    let private_lan = host_norm
        .parse::<IpAddr>()
        .map(ip_is_private_lan)
        .unwrap_or(false);
    let path = if path_and_query.is_empty() {
        "/".to_string()
    } else if path_and_query.starts_with('/') {
        path_and_query.to_string()
    } else if path_and_query.starts_with('?') {
        format!("/{path_and_query}")
    } else {
        return Err("上游地址路径无效。".to_string());
    };
    Ok(ParsedUrl {
        https,
        host: host_norm,
        port,
        path_and_query: path,
        private_lan,
        loopback,
    })
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn split_authority(rest: &str) -> (&str, &str) {
    let idx = rest.find(|c| c == '/' || c == '?').unwrap_or(rest.len());
    (&rest[..idx], &rest[idx..])
}

fn parse_host_port(authority: &str, https: bool) -> Result<(String, u16), String> {
    let default_port = if https { 443 } else { 80 };
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest
            .find(']')
            .ok_or_else(|| "IPv6 主机格式无效。".to_string())?;
        let host = &rest[..end];
        if host.parse::<Ipv6Addr>().is_err() {
            return Err("IPv6 主机格式无效。".to_string());
        }
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            default_port
        } else if let Some(p) = after.strip_prefix(':') {
            parse_port(p)?
        } else {
            return Err("上游地址主机格式无效。".to_string());
        };
        return Ok((host.to_string(), port));
    }
    if authority.bytes().filter(|&b| b == b':').count() > 1 {
        return Err("IPv6 主机必须使用方括号。".to_string());
    }
    if let Some((host, port)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return Err("上游地址缺少主机。".to_string());
        }
        if port.chars().all(|c| c.is_ascii_digit()) {
            return Ok((host.to_string(), parse_port(port)?));
        }
    }
    if !host_chars_ok(authority) {
        return Err("上游地址主机格式无效。".to_string());
    }
    Ok((authority.to_string(), default_port))
}

fn parse_port(text: &str) -> Result<u16, String> {
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return Err("上游地址端口无效。".to_string());
    }
    let port: u16 = text.parse().map_err(|_| "上游地址端口无效。".to_string())?;
    if port == 0 {
        return Err("上游地址端口无效。".to_string());
    }
    Ok(port)
}

fn host_chars_ok(host: &str) -> bool {
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

fn resolve_relative_url(base: &str, reference: &str) -> Result<String, String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err("相对地址为空。".to_string());
    }
    if has_control_chars(reference) {
        return Err("相对地址包含非法字符。".to_string());
    }
    if strip_prefix_ignore_ascii_case(reference, "http://").is_some()
        || strip_prefix_ignore_ascii_case(reference, "https://").is_some()
    {
        let parsed = parse_http_url(reference)?;
        return Ok(rebuild_url(&parsed));
    }
    if reference.contains("://") {
        return Err("仅允许 http 或 https 上游地址。".to_string());
    }
    let base_parsed = parse_http_url(base)?;
    if let Some(rest) = reference.strip_prefix("//") {
        let scheme = if base_parsed.https {
            "https://"
        } else {
            "http://"
        };
        let combined = format!("{scheme}{rest}");
        let parsed = parse_http_url(&combined)?;
        return Ok(rebuild_url(&parsed));
    }
    let (base_path, _) = split_path_query(&base_parsed.path_and_query);
    if let Some(query) = reference.strip_prefix('?') {
        let mut parsed = base_parsed.clone();
        parsed.path_and_query = format!("{base_path}?{query}");
        return Ok(rebuild_url(&parsed));
    }
    let (ref_path, ref_query) = split_path_query(reference);
    let merged = if ref_path.starts_with('/') {
        normalize_url_path(ref_path)
    } else {
        let joined = merge_url_path(base_path, ref_path);
        normalize_url_path(&joined)
    };
    let mut parsed = base_parsed;
    parsed.path_and_query = if let Some(q) = ref_query {
        format!("{merged}?{q}")
    } else {
        merged
    };
    Ok(rebuild_url(&parsed))
}

fn split_path_query(value: &str) -> (&str, Option<&str>) {
    match value.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (value, None),
    }
}

fn merge_url_path(base_path: &str, ref_path: &str) -> String {
    if base_path.is_empty() {
        return format!("/{ref_path}");
    }
    match base_path.rfind('/') {
        Some(idx) => format!("{}{ref_path}", &base_path[..=idx]),
        None => format!("/{ref_path}"),
    }
}

fn normalize_url_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/') && path.len() > 1;
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop();
            continue;
        }
        parts.push(seg);
    }
    let mut out = String::new();
    if absolute {
        out.push('/');
    }
    out.push_str(&parts.join("/"));
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

fn rebuild_url(parsed: &ParsedUrl) -> String {
    let scheme = if parsed.https { "https" } else { "http" };
    let default_port = if parsed.https { 443 } else { 80 };
    let host = if parsed.host.parse::<Ipv6Addr>().is_ok() {
        format!("[{}]", parsed.host)
    } else {
        parsed.host.clone()
    };
    if parsed.port == default_port {
        format!("{scheme}://{host}{}", parsed.path_and_query)
    } else {
        format!("{scheme}://{host}:{}{}", parsed.port, parsed.path_and_query)
    }
}

fn use_direct_connection(parsed: &ParsedUrl, allow_loopback: bool) -> bool {
    if parsed.private_lan || parsed.loopback {
        return true;
    }
    if let Ok(ip) = parsed.host.parse::<IpAddr>() {
        return ip_is_private_lan(ip) || (allow_loopback && canonicalize_ip(ip).is_loopback());
    }
    if let Ok(addrs) = (parsed.host.as_str(), parsed.port).to_socket_addrs() {
        let mut any = false;
        let mut all_local = true;
        for addr in addrs {
            any = true;
            let ip = canonicalize_ip(addr.ip());
            if !(ip_is_private_lan(ip) || ip.is_loopback()) {
                all_local = false;
                break;
            }
        }
        return any && all_local;
    }
    false
}

// --- 分类 / 嗅探 / 清单重写 -------------------------------------------------

fn path_of_url(url: &str) -> String {
    parse_http_url(url)
        .map(|p| p.path_and_query)
        .unwrap_or_else(|_| url.to_string())
}

fn hint_kind_from_url(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let path = path_of_url(url).to_ascii_lowercase();
    let path_only = path.split('?').next().unwrap_or(&path);
    if path_only.ends_with(".m3u8")
        || path_only.ends_with(".m3u")
        || lower.contains("format=hls")
        || path.contains("format=hls")
    {
        "hls".to_string()
    } else if path_only.ends_with(".flv") {
        "flv".to_string()
    } else if path_only.ends_with(".ts") {
        "ts".to_string()
    } else if path_only.ends_with(".mp4")
        || path_only.ends_with(".mov")
        || path_only.ends_with(".m4v")
        || path_only.ends_with(".webm")
    {
        "mp4".to_string()
    } else {
        "auto".to_string()
    }
}

fn looks_like_playlist_url(url: &str) -> bool {
    hint_kind_from_url(url) == "hls"
}

fn classify_media(url: &str, parsed: &ParsedUrl) -> (String, bool, String) {
    let kind = hint_kind_from_url(url);
    let lower = url.to_ascii_lowercase();
    let path = parsed.path_and_query.to_ascii_lowercase();
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let likely_live = (kind == "hls" && (lower.contains("/live/") || path.contains("/live/")))
        || kind == "flv"
        || query.contains("live")
        || query.contains("stream")
        || lower.contains("live=")
        || path.contains("/live/");
    let path_only = path.split('?').next().unwrap_or(&path);
    let album = parsed.private_lan || path_only.ends_with(".mov");
    let source_label = if likely_live {
        "直播流".to_string()
    } else if album {
        "相册视频".to_string()
    } else {
        "视频流".to_string()
    };
    (kind, likely_live, source_label)
}

fn normalize_content_type(content_type: &str) -> String {
    let trimmed = content_type.trim();
    let main = trimmed
        .split(';')
        .next()
        .unwrap_or(trimmed)
        .trim()
        .to_ascii_lowercase();
    if main == "video/quicktime" {
        "video/mp4".to_string()
    } else {
        trimmed.to_string()
    }
}

fn sniff_kind(url_hint: &str, content_type: Option<&str>, first_bytes: &[u8]) -> String {
    let ct = content_type.unwrap_or("").to_ascii_lowercase();
    if ct.contains("mpegurl") || first_bytes.starts_with(b"#EXTM3U") {
        return "hls".to_string();
    }
    if ct.contains("x-flv") || first_bytes.starts_with(b"FLV") {
        return "flv".to_string();
    }
    if ct.contains("mp2t") {
        return "ts".to_string();
    }
    if url_hint == "hls" && first_bytes.is_empty() {
        return "hls".to_string();
    }
    if url_hint == "flv" && first_bytes.is_empty() {
        return "flv".to_string();
    }
    if url_hint == "ts" && first_bytes.is_empty() {
        return "ts".to_string();
    }
    if url_hint == "hls" || url_hint == "flv" || url_hint == "ts" {
        if first_bytes.is_empty() {
            return url_hint.to_string();
        }
    }
    if !first_bytes.is_empty() {
        return "mp4".to_string();
    }
    if url_hint == "mp4" || url_hint == "auto" || url_hint.is_empty() {
        if url_hint == "mp4" {
            "mp4".to_string()
        } else {
            "mp4".to_string()
        }
    } else {
        url_hint.to_string()
    }
}

fn rewrite_playlist(body: &str, final_url: &str, signer: &Signer) -> Result<String, String> {
    let mut out = String::with_capacity(body.len() + 128);
    let mut rest = body;
    if rest.starts_with('\u{feff}') {
        rest = &rest['\u{feff}'.len_utf8()..];
    }
    while !rest.is_empty() {
        let (line, ending, next) = split_keep_ending(rest);
        let rewritten = rewrite_playlist_line(line, final_url, signer)?;
        out.push_str(&rewritten);
        out.push_str(ending);
        rest = next;
    }
    Ok(out)
}

fn split_keep_ending(input: &str) -> (&str, &str, &str) {
    if let Some(idx) = input.find('\n') {
        let (line_with, next) = input.split_at(idx + 1);
        if let Some(stripped) = line_with.strip_suffix("\r\n") {
            (stripped, "\r\n", next)
        } else {
            (&line_with[..line_with.len() - 1], "\n", next)
        }
    } else {
        (input, "", "")
    }
}

fn rewrite_playlist_line(line: &str, final_url: &str, signer: &Signer) -> Result<String, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(line.to_string());
    }
    if trimmed.starts_with('#') {
        return rewrite_uri_attributes(line, final_url, signer);
    }
    let absolute = resolve_relative_url(final_url, trimmed)?;
    validate_upstream_url(&absolute, signer.allow_loopback)?;
    Ok(signer.sign_url(&absolute))
}

fn rewrite_uri_attributes(line: &str, final_url: &str, signer: &Signer) -> Result<String, String> {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len() + 64);
    let mut i = 0;
    while i < bytes.len() {
        if i + 4 <= bytes.len() && bytes[i..i + 4].eq_ignore_ascii_case(b"URI=") {
            out.push_str(&line[i..i + 4]);
            i += 4;
            if i >= bytes.len() {
                break;
            }
            let quote = bytes[i];
            if quote == b'"' || quote == b'\'' {
                out.push(quote as char);
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                let uri = &line[start..i];
                if !uri.is_empty() {
                    let absolute = resolve_relative_url(final_url, uri)?;
                    validate_upstream_url(&absolute, signer.allow_loopback)?;
                    out.push_str(&signer.sign_url(&absolute));
                }
                if i < bytes.len() && bytes[i] == quote {
                    out.push(quote as char);
                    i += 1;
                }
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(out)
}

// --- 上游拉取与转发 ---------------------------------------------------------

#[cfg(windows)]
fn proxy_upstream(
    stream: &mut TcpStream,
    inner: &Inner,
    generation: u64,
    method: &str,
    upstream: &str,
    range: Option<&str>,
    playlist_request: bool,
) -> Result<(), String> {
    let allow_loopback = inner.allow_loopback.load(Ordering::SeqCst);
    let mut response = winhttp::fetch(method, upstream, range, allow_loopback, inner, generation)?;
    if session_aborted(inner, generation) {
        return Err("会话已失效。".to_string());
    }
    let url_hint = hint_kind_from_url(&response.meta.final_url);
    if method == "HEAD" {
        let kind = sniff_kind(&url_hint, response.meta.content_type.as_deref(), &[]);
        write_upstream_headers(stream, &response.meta, &kind, None)
            .map_err(|e| format!("写入 HEAD 响应失败：{e}"))?;
        return Ok(());
    }

    let mut first = vec![0u8; STREAM_CHUNK];
    let first_n = response.read_chunk(&mut first, inner, generation)?;
    first.truncate(first_n);
    let kind = sniff_kind(&url_hint, response.meta.content_type.as_deref(), &first);
    let treat_as_playlist = playlist_request
        || kind == "hls"
        || response
            .meta
            .content_type
            .as_deref()
            .map(|ct| ct.to_ascii_lowercase().contains("mpegurl"))
            .unwrap_or(false)
        || first.starts_with(b"#EXTM3U");

    if treat_as_playlist {
        let mut body = first;
        while body.len() < MAX_PLAYLIST_BYTES {
            if session_aborted(inner, generation) {
                return Err("会话已失效。".to_string());
            }
            let mut chunk = vec![0u8; STREAM_CHUNK];
            let n = response.read_chunk(&mut chunk, inner, generation)?;
            if n == 0 {
                break;
            }
            if body.len() + n > MAX_PLAYLIST_BYTES {
                return Err("播放清单超出大小上限。".to_string());
            }
            body.extend_from_slice(&chunk[..n]);
        }
        if body.len() >= MAX_PLAYLIST_BYTES {
            let mut extra = [0u8; 1];
            if response.read_chunk(&mut extra, inner, generation)? > 0 {
                return Err("播放清单超出大小上限。".to_string());
            }
        }
        let text = String::from_utf8_lossy(&body);
        let signer = Signer {
            port: inner.port,
            generation,
            secret: inner.secret,
            allow_loopback,
        };
        let rewritten = rewrite_playlist(&text, &response.meta.final_url, &signer)?;
        let bytes = rewritten.into_bytes();
        write_headers_only(
            stream,
            200,
            "OK",
            &[
                ("Content-Type", "application/vnd.apple.mpegurl".to_string()),
                ("Content-Length", bytes.len().to_string()),
                ("Cache-Control", "no-store".to_string()),
            ],
            Some("hls"),
        )
        .map_err(|e| format!("写入清单响应失败：{e}"))?;
        stream
            .write_all(&bytes)
            .map_err(|e| format!("写入清单正文失败：{e}"))?;
        let _ = stream.flush();
        return Ok(());
    }

    write_upstream_headers(stream, &response.meta, &kind, None)
        .map_err(|e| format!("写入响应头失败：{e}"))?;
    if !first.is_empty() {
        stream
            .write_all(&first)
            .map_err(|e| format!("写入媒体数据失败：{e}"))?;
    }
    loop {
        if session_aborted(inner, generation) {
            let _ = stream.shutdown(Shutdown::Both);
            return Ok(());
        }
        let mut chunk = [0u8; STREAM_CHUNK];
        let n = response.read_chunk(&mut chunk, inner, generation)?;
        if n == 0 {
            break;
        }
        stream
            .write_all(&chunk[..n])
            .map_err(|e| format!("写入媒体数据失败：{e}"))?;
    }
    let _ = stream.flush();
    Ok(())
}

#[cfg(windows)]
fn write_upstream_headers(
    stream: &mut TcpStream,
    meta: &UpstreamMeta,
    kind: &str,
    override_length: Option<usize>,
) -> std::io::Result<()> {
    let mut extra = Vec::new();
    if let Some(ct) = &meta.content_type {
        extra.push(("Content-Type", normalize_content_type(ct)));
    }
    if let Some(len) = override_length {
        extra.push(("Content-Length", len.to_string()));
    } else if let Some(len) = meta.content_length {
        extra.push(("Content-Length", len.to_string()));
    }
    if let Some(cr) = &meta.content_range {
        extra.push(("Content-Range", cr.clone()));
    }
    if let Some(ar) = &meta.accept_ranges {
        extra.push(("Accept-Ranges", ar.clone()));
    }
    write_headers_only(
        stream,
        meta.status as u16,
        status_reason(meta.status),
        &extra,
        Some(kind),
    )
}

#[cfg(windows)]
mod winhttp {
    use super::*;
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
        WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
        WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_ACCEPT_RANGES,
        WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CONTENT_RANGE, WINHTTP_QUERY_CONTENT_TYPE,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    };

    const ERROR_WINHTTP_TIMEOUT: u32 = 12002;

    struct WinHttpHandle(*mut c_void);

    impl Drop for WinHttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    pub struct UpstreamResponse {
        _session: WinHttpHandle,
        _connect: WinHttpHandle,
        request: WinHttpHandle,
        pub meta: UpstreamMeta,
    }

    impl UpstreamResponse {
        pub fn read_chunk(
            &mut self,
            buf: &mut [u8],
            inner: &Inner,
            generation: u64,
        ) -> Result<usize, String> {
            loop {
                if session_aborted(inner, generation) {
                    return Err("会话已失效。".to_string());
                }
                let mut available = 0u32;
                let avail_ok = unsafe { WinHttpQueryDataAvailable(self.request.0, &mut available) };
                if let Err(err) = avail_ok {
                    if is_timeout(&err) {
                        continue;
                    }
                    return Err(format!("读取上游数据失败：{err}"));
                }
                if available == 0 {
                    return Ok(0);
                }
                let want = (available as usize).min(buf.len()) as u32;
                let mut read = 0u32;
                let read_ok = unsafe {
                    WinHttpReadData(
                        self.request.0,
                        buf.as_mut_ptr() as *mut c_void,
                        want,
                        &mut read,
                    )
                };
                if let Err(err) = read_ok {
                    if is_timeout(&err) {
                        continue;
                    }
                    return Err(format!("读取上游数据失败：{err}"));
                }
                return Ok(read as usize);
            }
        }
    }

    fn is_timeout(err: &windows::core::Error) -> bool {
        let code = err.code().0 as u32;
        code == ERROR_WINHTTP_TIMEOUT
            || code == (0x8007_0000 | ERROR_WINHTTP_TIMEOUT)
            || (code & 0xffff) == ERROR_WINHTTP_TIMEOUT
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn query_header_string(request: *mut c_void, info: u32) -> Option<String> {
        query_header_named(request, info, PCWSTR::null())
    }

    fn query_header_named(request: *mut c_void, info: u32, name: PCWSTR) -> Option<String> {
        let mut buf = vec![0u16; 256];
        loop {
            let mut len = (buf.len() * 2) as u32;
            let result = unsafe {
                WinHttpQueryHeaders(
                    request,
                    info,
                    name,
                    Some(buf.as_mut_ptr() as *mut c_void),
                    &mut len,
                    std::ptr::null_mut(),
                )
            };
            match result {
                Ok(()) => {
                    let mut units = (len as usize) / 2;
                    if units > 0 && buf[units - 1] == 0 {
                        units -= 1;
                    }
                    let text = String::from_utf16_lossy(&buf[..units]).trim().to_string();
                    if text.is_empty() {
                        return None;
                    }
                    return Some(text);
                }
                Err(_) => {
                    let needed = (len as usize + 1) / 2;
                    if needed > buf.len() && needed < 16 * 1024 {
                        buf.resize(needed, 0);
                        continue;
                    }
                    return None;
                }
            }
        }
    }

    fn query_status(request: *mut c_void) -> Result<u32, String> {
        let mut status_code = 0u32;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        unsafe {
            WinHttpQueryHeaders(
                request,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status_code as *mut u32 as *mut c_void),
                &mut status_len,
                std::ptr::null_mut(),
            )
            .map_err(|e| format!("读取上游状态码失败：{e}"))?;
        }
        Ok(status_code)
    }

    fn is_redirect(status: u32) -> bool {
        matches!(status, 301 | 302 | 303 | 307 | 308)
    }

    pub fn fetch(
        method: &str,
        url: &str,
        range: Option<&str>,
        allow_loopback: bool,
        inner: &Inner,
        generation: u64,
    ) -> Result<UpstreamResponse, String> {
        let mut current = url.to_string();
        let mut hops = 0usize;
        loop {
            if session_aborted(inner, generation) {
                return Err("会话已失效。".to_string());
            }
            let parsed = validate_upstream_url(&current, allow_loopback)?;
            let opened = open_request(method, &parsed, range, allow_loopback)?;
            let status = query_status(opened.request.0)?;
            if is_redirect(status) {
                hops += 1;
                if hops > MAX_REDIRECTS {
                    return Err("上游重定向次数过多。".to_string());
                }
                let location = query_header_string(opened.request.0, WINHTTP_QUERY_LOCATION)
                    .ok_or_else(|| "上游重定向缺少 Location。".to_string())?;
                current = resolve_relative_url(&current, location.trim())?;
                continue;
            }
            let content_type = query_header_string(opened.request.0, WINHTTP_QUERY_CONTENT_TYPE);
            let content_length =
                query_header_string(opened.request.0, WINHTTP_QUERY_CONTENT_LENGTH)
                    .and_then(|s| s.parse::<u64>().ok());
            let content_range = query_header_string(opened.request.0, WINHTTP_QUERY_CONTENT_RANGE);
            let accept_ranges = query_header_string(opened.request.0, WINHTTP_QUERY_ACCEPT_RANGES);
            return Ok(UpstreamResponse {
                _session: opened.session,
                _connect: opened.connect,
                request: opened.request,
                meta: UpstreamMeta {
                    status,
                    final_url: current,
                    content_type,
                    content_length,
                    content_range,
                    accept_ranges,
                },
            });
        }
    }

    struct Opened {
        session: WinHttpHandle,
        connect: WinHttpHandle,
        request: WinHttpHandle,
    }

    fn open_request(
        method: &str,
        parsed: &ParsedUrl,
        range: Option<&str>,
        allow_loopback: bool,
    ) -> Result<Opened, String> {
        let ua = wide_nul(IPHONE_UA);
        let access = if use_direct_connection(parsed, allow_loopback) {
            WINHTTP_ACCESS_TYPE_NO_PROXY
        } else {
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
        };
        let session = unsafe {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                access,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if session.is_null() {
            return Err(format!(
                "WinHttpOpen 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let session = WinHttpHandle(session);
        unsafe {
            let _ = WinHttpSetTimeouts(session.0, 10_000, 15_000, 30_000, 2_000);
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            let _ = WinHttpSetOption(
                Some(session.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy.to_ne_bytes()),
            );
            let disable = WINHTTP_DISABLE_REDIRECTS;
            let _ = WinHttpSetOption(
                Some(session.0),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&disable.to_ne_bytes()),
            );
        }
        let host_w = wide_nul(&parsed.host);
        let connect = unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), parsed.port, 0) };
        if connect.is_null() {
            return Err(format!(
                "WinHttpConnect 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let connect = WinHttpHandle(connect);
        let method_w = wide_nul(method);
        let path_w = wide_nul(&parsed.path_and_query);
        let flags = if parsed.https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS::default()
        };
        let request = unsafe {
            WinHttpOpenRequest(
                connect.0,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            )
        };
        if request.is_null() {
            return Err(format!(
                "WinHttpOpenRequest 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let request = WinHttpHandle(request);
        unsafe {
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            let _ = WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy.to_ne_bytes()),
            );
            let disable = WINHTTP_DISABLE_REDIRECTS;
            let _ = WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&disable.to_ne_bytes()),
            );
        }
        let mut headers =
            String::from("Accept: */*\r\nAccept-Language: zh-CN,zh;q=0.9,en;q=0.8\r\n");
        if let Some(range) = range {
            if range.bytes().all(|b| b >= 0x20 && b != 0x7f) {
                headers.push_str("Range: ");
                headers.push_str(range);
                headers.push_str("\r\n");
            }
        }
        let headers_w = wide_nul(&headers);
        let header_slice = &headers_w[..headers_w.len().saturating_sub(1)];
        unsafe {
            WinHttpSendRequest(request.0, Some(header_slice), None, 0, 0, 0)
                .map_err(|e| format!("WinHttpSendRequest 失败：{e}"))?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut())
                .map_err(|e| format!("WinHttpReceiveResponse 失败：{e}"))?;
        }
        Ok(Opened {
            session,
            connect,
            request,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    fn test_signer() -> Signer {
        Signer {
            port: 19090,
            generation: 7,
            secret: [0x11; 32],
            allow_loopback: false,
        }
    }

    #[test]
    fn url_security_allows_lan_and_rejects_loopback_metadata_file() {
        assert!(validate_upstream_url("http://192.168.1.20:8080/asset.mov", false).is_ok());
        assert!(validate_upstream_url("http://10.0.0.8/video.mp4", false).is_ok());
        assert!(validate_upstream_url("http://172.16.5.9/a.m3u8", false).is_ok());
        assert!(validate_upstream_url("http://[fe80::1]/live.ts", false).is_ok());
        assert!(validate_upstream_url("http://[fd12:3456:789a::1]/a.mp4", false).is_ok());
        assert!(validate_upstream_url("https://example.com/play.m3u8", false).is_ok());

        assert!(validate_upstream_url("http://127.0.0.1/secret", false).is_err());
        assert!(validate_upstream_url("http://localhost/secret", false).is_err());
        assert!(validate_upstream_url("http://[::1]/secret", false).is_err());
        assert!(validate_upstream_url("http://0.0.0.0/secret", false).is_err());
        assert!(validate_upstream_url("http://169.254.169.254/latest/meta-data", false).is_err());
        assert!(validate_upstream_url("file:///C:/Windows/notepad.exe", false).is_err());
        assert!(validate_upstream_url("ftp://example.com/a.mp4", false).is_err());
        assert!(validate_upstream_url("http://user@192.168.1.2/a.mov", false).is_err());
        assert!(validate_upstream_url("http://127.0.0.1/ok", true).is_ok());
    }

    #[test]
    fn base64url_roundtrip_without_padding() {
        let samples: [&[u8]; 5] = [b"", b"f", b"fo", b"foo", b"http://192.168.0.2/asset.mov"];
        for sample in samples {
            let encoded = base64url_encode(sample);
            assert!(!encoded.contains('='));
            assert!(!encoded.contains('+'));
            assert!(!encoded.contains('/'));
            assert_eq!(base64url_decode(&encoded).unwrap(), sample);
        }
        assert_eq!(base64url_encode(b"foo"), "Zm9v");
        assert_eq!(base64url_decode("Zm9v").unwrap(), b"foo");
    }

    #[test]
    fn hmac_detects_tamper_and_generation_mismatch() {
        let secret = [0x22u8; 32];
        let url = "https://cdn.example.com/live/index.m3u8";
        let mac = sign_message(&secret, 3, url);
        let hex_mac = hex::encode(mac);
        assert!(verify_signature(&secret, 3, url, &hex_mac));
        assert!(!verify_signature(&secret, 4, url, &hex_mac));
        assert!(!verify_signature(
            &secret,
            3,
            "https://cdn.example.com/live/other.m3u8",
            &hex_mac
        ));
        let mut tampered = hex_mac.clone();
        tampered.replace_range(0..1, if hex_mac.starts_with('a') { "b" } else { "a" });
        assert!(!verify_signature(&secret, 3, url, &tampered));

        let rfc = hmac_sha256(b"key", b"The quick brown fox jumps over the lazy dog");
        assert_eq!(
            hex::encode(rfc),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
    }

    #[test]
    fn resolve_relative_url_covers_common_forms() {
        let base = "https://cdn.example.com/live/path/index.m3u8?token=1";
        assert_eq!(
            resolve_relative_url(base, "https://other.example/a.ts").unwrap(),
            "https://other.example/a.ts"
        );
        assert_eq!(
            resolve_relative_url(base, "//img.example.com/a.ts").unwrap(),
            "https://img.example.com/a.ts"
        );
        assert_eq!(
            resolve_relative_url(base, "/root/a.ts").unwrap(),
            "https://cdn.example.com/root/a.ts"
        );
        assert_eq!(
            resolve_relative_url(base, "seg0.ts").unwrap(),
            "https://cdn.example.com/live/path/seg0.ts"
        );
        assert_eq!(
            resolve_relative_url(base, "../hi.ts").unwrap(),
            "https://cdn.example.com/live/hi.ts"
        );
        assert_eq!(
            resolve_relative_url(base, "?next=2").unwrap(),
            "https://cdn.example.com/live/path/index.m3u8?next=2"
        );
        assert_eq!(
            resolve_relative_url(base, "seg0.ts?k=9").unwrap(),
            "https://cdn.example.com/live/path/seg0.ts?k=9"
        );
    }

    #[test]
    fn rewrite_m3u8_signs_keys_maps_media_and_segments() {
        let signer = test_signer();
        let body = "\
#EXTM3U
#EXT-X-KEY:METHOD=AES-128,URI=\"https://cdn.example.com/key.bin\"
#EXT-X-MAP:URI=\"init.mp4\"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"main\",URI=\"audio.m3u8\"
#EXTINF:1.0,
seg0.ts
#EXTINF:1.0,
/abs/seg1.ts
";
        let rewritten =
            rewrite_playlist(body, "https://cdn.example.com/live/index.m3u8", &signer).unwrap();
        assert!(rewritten.contains("#EXTM3U"));
        assert!(rewritten.contains("URI=\"http://127.0.0.1:19090/media?g=7&u="));
        assert!(!rewritten.contains("https://cdn.example.com/key.bin"));
        assert!(!rewritten.contains("\nseg0.ts"));
        assert!(!rewritten.contains("init.mp4\""));
        let key_url = resolve_relative_url(
            "https://cdn.example.com/live/index.m3u8",
            "https://cdn.example.com/key.bin",
        )
        .unwrap();
        assert!(rewritten.contains(&signer.sign_url(&key_url)));
        let init_url =
            resolve_relative_url("https://cdn.example.com/live/index.m3u8", "init.mp4").unwrap();
        assert!(rewritten.contains(&signer.sign_url(&init_url)));
        let audio_url =
            resolve_relative_url("https://cdn.example.com/live/index.m3u8", "audio.m3u8").unwrap();
        assert!(rewritten.contains(&signer.sign_url(&audio_url)));
        let seg_url =
            resolve_relative_url("https://cdn.example.com/live/index.m3u8", "seg0.ts").unwrap();
        assert!(rewritten.contains(&signer.sign_url(&seg_url)));
        let abs_url =
            resolve_relative_url("https://cdn.example.com/live/index.m3u8", "/abs/seg1.ts")
                .unwrap();
        assert!(rewritten.contains(&signer.sign_url(&abs_url)));
    }

    #[test]
    fn quicktime_content_type_normalizes_to_mp4() {
        assert_eq!(normalize_content_type("video/quicktime"), "video/mp4");
        assert_eq!(
            normalize_content_type("video/quicktime; codecs=avc1"),
            "video/mp4"
        );
        assert_eq!(normalize_content_type("video/mp4"), "video/mp4");
    }

    #[test]
    fn classify_album_live_and_generic_streams() {
        let lan = validate_upstream_url("http://192.168.0.15:54321/asset.mov", false).unwrap();
        let prepared = classify_media("http://192.168.0.15:54321/asset.mov", &lan);
        assert_eq!(prepared.0, "mp4");
        assert!(!prepared.1);
        assert_eq!(prepared.2, "相册视频");

        let live = validate_upstream_url("https://cdn.example.com/live/index.m3u8", false).unwrap();
        let prepared = classify_media("https://cdn.example.com/live/index.m3u8", &live);
        assert_eq!(prepared.0, "hls");
        assert!(prepared.1);
        assert_eq!(prepared.2, "直播流");

        let vod = validate_upstream_url("https://cdn.example.com/vod/movie.mp4", false).unwrap();
        let prepared = classify_media("https://cdn.example.com/vod/movie.mp4", &vod);
        assert_eq!(prepared.2, "视频流");
    }

    struct MockOrigin {
        port: u16,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for MockOrigin {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(20));
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    fn start_mock_origin() -> MockOrigin {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if stop_thread.load(Ordering::SeqCst) {
                            break;
                        }
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = serve_mock_request(&mut stream, port);
                    }
                    Err(_) => break,
                }
            }
        });
        MockOrigin {
            port,
            stop,
            thread: Some(thread),
        }
    }

    fn serve_mock_request(stream: &mut TcpStream, port: u16) -> std::io::Result<()> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&tmp[..n]);
            if find_header_end(&buf).is_some() {
                break;
            }
        }
        let text = String::from_utf8_lossy(&buf);
        let mut lines = text.split('\n');
        let request_line = lines.next().unwrap_or("").trim_end_matches('\r');
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("GET");
        let target = parts.next().unwrap_or("/");
        let path = target.split('?').next().unwrap_or(target);
        let mut range = None;
        for line in lines {
            let line = line.trim_end_matches('\r');
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("Range") {
                    range = Some(value.trim().to_string());
                }
            }
        }
        if path.ends_with("/playlist.m3u8") {
            let body = format!(
                "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"audio.m3u8\"\n#EXTINF:1.0,\nseg0.ts\n"
            );
            let _ = port;
            write_mock(
                stream,
                method,
                200,
                "application/vnd.apple.mpegurl",
                body.as_bytes(),
                None,
            )
        } else if path.ends_with("/seg0.ts") {
            write_mock(stream, method, 200, "video/mp2t", b"SEGMENT-DATA", None)
        } else if path.ends_with("/clip.mp4") {
            let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
            if let Some(range) = range {
                if range.contains("bytes=0-9") {
                    return write_mock(
                        stream,
                        method,
                        206,
                        "video/mp4",
                        &payload[..10],
                        Some("bytes 0-9/36"),
                    );
                }
            }
            write_mock(stream, method, 200, "video/quicktime", payload, None)
        } else if path.ends_with("/key.bin")
            || path.ends_with("/init.mp4")
            || path.ends_with("/audio.m3u8")
        {
            write_mock(stream, method, 200, "application/octet-stream", b"OK", None)
        } else {
            write_mock(stream, method, 404, "text/plain", b"missing", None)
        }
    }

    fn write_mock(
        stream: &mut TcpStream,
        method: &str,
        status: u16,
        content_type: &str,
        body: &[u8],
        content_range: Option<&str>,
    ) -> std::io::Result<()> {
        let reason = if status == 206 {
            "Partial Content"
        } else if status == 404 {
            "Not Found"
        } else {
            "OK"
        };
        let mut headers = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n",
            body.len()
        );
        if let Some(cr) = content_range {
            headers.push_str(&format!("Content-Range: {cr}\r\n"));
        }
        headers.push_str("\r\n");
        stream.write_all(headers.as_bytes())?;
        if method != "HEAD" {
            stream.write_all(body)?;
        }
        stream.flush()
    }

    fn http_exchange(port: u16, request: &str) -> (u16, String, Vec<u8>) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).unwrap();
        let header_end = find_header_end(&buf).unwrap_or(buf.len());
        let header = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let status = header
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body = buf[header_end..].to_vec();
        (status, header, body)
    }

    fn proxy_path(proxy_url: &str) -> String {
        let parsed = proxy_url.strip_prefix("http://").unwrap();
        let idx = parsed.find('/').unwrap();
        parsed[idx..].to_string()
    }

    #[test]
    fn end_to_end_proxy_rewrites_hls_forwards_range_and_expires_session() {
        let origin = start_mock_origin();
        let proxy = MediaProxy::start().expect("proxy start");
        proxy.allow_test_loopback();
        let playlist = format!("http://127.0.0.1:{}/playlist.m3u8", origin.port);
        let prepared = proxy
            .register_play_url(&playlist)
            .expect("register playlist");
        assert_eq!(prepared.kind, "hls");

        let path = proxy_path(&prepared.proxy_url);
        let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
        let (status, headers, body) = http_exchange(proxy.port(), &req);
        assert_eq!(status, 200, "playlist status headers={headers}");
        assert!(headers
            .to_ascii_lowercase()
            .contains("access-control-allow-origin: *"));
        assert!(headers.contains("X-ICast-Kind: hls") || headers.contains("X-ICast-Kind:hls"));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("#EXTM3U"));
        assert!(text.contains("http://127.0.0.1:"));
        assert!(!text.contains("\nseg0.ts"));
        let seg_line = text
            .lines()
            .find(|line| line.starts_with("http://127.0.0.1:"))
            .expect("rewritten segment");
        let seg_path = proxy_path(seg_line);
        let seg_req =
            format!("GET {seg_path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
        let (seg_status, _, seg_body) = http_exchange(proxy.port(), &seg_req);
        assert_eq!(seg_status, 200);
        assert_eq!(seg_body, b"SEGMENT-DATA");

        let clip = format!("http://127.0.0.1:{}/clip.mp4", origin.port);
        let prepared_clip = proxy.register_play_url(&clip).expect("register clip");
        let clip_path = proxy_path(&prepared_clip.proxy_url);
        let range_req = format!(
            "GET {clip_path} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=0-9\r\nConnection: close\r\n\r\n"
        );
        let (range_status, range_headers, range_body) = http_exchange(proxy.port(), &range_req);
        assert_eq!(range_status, 206, "range headers={range_headers}");
        assert!(
            range_headers.contains("Content-Range: bytes 0-9/36")
                || range_headers
                    .to_ascii_lowercase()
                    .contains("content-range: bytes 0-9/36")
        );
        assert_eq!(range_body, b"0123456789");
        assert!(
            range_headers
                .to_ascii_lowercase()
                .contains("content-type: video/mp4")
                || range_headers.contains("video/mp4")
        );

        let mut tampered = prepared_clip.proxy_url.clone();
        if let Some(idx) = tampered.rfind("&s=") {
            let sig = tampered.split_off(idx + 3);
            let mut chars: Vec<char> = sig.chars().collect();
            chars[0] = if chars[0] == 'a' { 'b' } else { 'a' };
            tampered.push_str(&chars.into_iter().collect::<String>());
        }
        let bad_path = proxy_path(&tampered);
        let bad_req =
            format!("GET {bad_path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
        let (bad_status, _, _) = http_exchange(proxy.port(), &bad_req);
        assert_eq!(bad_status, 403);

        proxy.clear_session();
        let expired_req =
            format!("GET {clip_path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
        let (expired_status, _, _) = http_exchange(proxy.port(), &expired_req);
        assert_eq!(expired_status, 403);
    }
}
