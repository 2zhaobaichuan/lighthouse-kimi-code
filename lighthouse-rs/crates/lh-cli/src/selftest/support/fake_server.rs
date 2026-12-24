//! Narrow HTTP/1.1 fake API server for selftest §9 / §14 / §17 / §18 (port of
//! `crates/lh-core/tests/l06_support/mod.rs` FakeServer, as a library module).

#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use lh_core::api::ServerInstance;
use serde_json::{Value, json};

use super::now_ms;

#[derive(Debug, Clone)]
pub struct FakeRequest {
    pub method: String,
    pub path: String,
    pub body: Option<String>,
    pub auth: Option<String>,
    pub headers: HashMap<String, String>,
}

impl FakeRequest {
    pub fn json(&self) -> Option<Value> {
        self.body
            .as_ref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
    }
}

pub enum FakeResponse {
    Json { status: u16, body: Value },
    Empty { status: u16 },
    Destroy,
}

impl FakeResponse {
    pub fn ok_data(data: Value) -> Self {
        FakeResponse::Json {
            status: 200,
            body: json!({"code": 0, "data": data}),
        }
    }

    pub fn business_fail(code: i64, msg: &str) -> Self {
        FakeResponse::Json {
            status: 200,
            body: json!({"code": code, "msg": msg}),
        }
    }

    pub fn status_json(status: u16, body: Value) -> Self {
        FakeResponse::Json { status, body }
    }
}

#[derive(Debug, Clone)]
pub struct RecordedCall {
    pub method: String,
    pub path: String,
    pub body: Option<Value>,
    pub body_text: Option<String>,
    pub auth: Option<String>,
}

pub type Handler = dyn Fn(FakeRequest) -> FakeResponse + Send + Sync;

pub struct FakeServer {
    pub port: u16,
    requests: Arc<Mutex<Vec<RecordedCall>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeServer {
    pub fn start<F>(handler: F) -> Self
    where
        F: Fn(FakeRequest) -> FakeResponse + Send + Sync + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fake server");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().expect("addr").port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handler: Arc<Handler> = Arc::new(handler);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_thread = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let handler = Arc::clone(&handler);
                        let requests = Arc::clone(&requests_thread);
                        thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            handle_connection(stream, &*handler, &requests);
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    pub fn calls(&self) -> Vec<RecordedCall> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

fn write_all_ignore(stream: &mut TcpStream, bytes: &[u8]) {
    let _ = stream.write_all(bytes);
    let _ = stream.flush();
}

fn respond(stream: &mut TcpStream, response: FakeResponse) {
    match response {
        FakeResponse::Destroy => {}
        FakeResponse::Empty { status } => {
            let head = format!(
                "HTTP/1.1 {status} {}\r\nConnection: close\r\n\r\n",
                reason_phrase(status)
            );
            write_all_ignore(stream, head.as_bytes());
        }
        FakeResponse::Json { status, body } => {
            let text = serde_json::to_string(&body).unwrap_or_else(|_| "null".to_string());
            let head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reason_phrase(status),
                text.len()
            );
            let mut bytes = head.into_bytes();
            bytes.extend_from_slice(text.as_bytes());
            write_all_ignore(stream, &bytes);
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    handler: &Handler,
    requests: &Mutex<Vec<RecordedCall>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buf: Vec<u8> = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end;
    loop {
        match stream.read(&mut temp) {
            Ok(0) => return,
            Ok(n) => {
                buf.extend_from_slice(&temp[..n]);
                if let Some(pos) = find_bytes(&buf, b"\r\n\r\n") {
                    header_end = pos;
                    break;
                }
                if buf.len() > 128 * 1024 {
                    return;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut content_length = 0usize;
    let mut auth = None;
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim().to_string();
            if key == "content-length" {
                content_length = value.parse().unwrap_or(0);
            }
            if key == "authorization" {
                auth = Some(value.clone());
            }
            headers.insert(key, value);
        }
    }
    let mut body_bytes = buf[header_end + 4..].to_vec();
    while body_bytes.len() < content_length {
        match stream.read(&mut temp) {
            Ok(0) => break,
            Ok(n) => body_bytes.extend_from_slice(&temp[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    if body_bytes.len() > content_length {
        body_bytes.truncate(content_length);
    }
    let body_text = if body_bytes.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(&body_bytes).into_owned())
    };
    let body_json = body_text
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    requests.lock().unwrap().push(RecordedCall {
        method: method.clone(),
        path: path.clone(),
        body: body_json,
        body_text: body_text.clone(),
        auth: auth.clone(),
    });
    let request = FakeRequest {
        method,
        path,
        body: body_text,
        auth,
        headers,
    };
    let response = handler(request);
    respond(&mut stream, response);
}

/// Build a raw HTTP/1.1 response with `Connection: close`.
pub fn raw_http(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason_phrase(status));
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

/// Chunked-encode the given parts (plus the terminating `0\r\n\r\n`).
pub fn chunked(parts: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(format!("{:X}\r\n", part.len()).as_bytes());
        out.extend_from_slice(part.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\n\r\n");
    out
}

/// Percent-decode a URI path segment (JS `decodeURIComponent` subset used by test ids).
pub fn decode_uri_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(value) = u8::from_str_radix(hex, 16)
        {
            out.push(value);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Manual `ServerInstance` for unit-level api tests.
pub fn instance_at(port: u16, host: &str) -> ServerInstance {
    ServerInstance {
        host: host.to_string(),
        port,
        heartbeat_at: now_ms() as f64,
        server_id: Value::String("manual".to_string()),
    }
}

/// Writes `<home>/server/instances/<name>.json` for `find_server_instances`.
pub fn add_instance_file(home: &Path, name: &str, port: u16, server_id: &str) {
    let dir = home.join("server").join("instances");
    let _ = std::fs::create_dir_all(&dir);
    let payload = json!({
        "host": "127.0.0.1",
        "port": port,
        "heartbeat_at": now_ms(),
        "server_id": server_id,
    });
    let _ = std::fs::write(dir.join(name), payload.to_string());
}

pub fn remove_instance_file(home: &Path, name: &str) {
    let _ = std::fs::remove_file(home.join("server").join("instances").join(name));
}
