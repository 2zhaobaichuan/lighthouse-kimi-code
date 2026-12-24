//! Local Kimi Code API mode (L06): server instance discovery, token auth, a loopback-only
//! HTTP/1.1 client over `std::net::TcpStream`, envelope decoding, effective-model
//! resolution, preflight and `launchKimiSession` (lib.mjs:851-881, 1460-1804).

use std::collections::BTreeSet;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::config::load_config;
use crate::error::{Error, Result};
use crate::js::{
    format_js_number, js_number, js_string, js_trim, js_truthy, slice_utf16, utf16_len,
};
use crate::log::log;
use crate::paths::{Paths, join_node_path, resolve_path};
use crate::sessions::find_wire_file;
use crate::time_util::now_ms;
use crate::wire::{
    DEFAULT_SCAN_DEADLINE_MS, DEFAULT_SCAN_MAX_BYTES, SCAN_CHUNK, SCAN_OVERLAP,
    is_main_agent_event, read_range,
};

/// Fresh instance heartbeat window (lib.mjs:1473): `now - hb > 120000` is stale.
pub const INSTANCE_MAX_AGE_MS: f64 = 120_000.0;
/// Hard response-body cap enforced by the Rust HTTP client (Node has no cap).
pub const MAX_API_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// Default delay between `launchKimiSession` attempts (lib.mjs:1790).
pub const DEFAULT_LAUNCH_RETRY_DELAY_MS: u64 = 3000;
const MAX_HEADER_BYTES: usize = 256 * 1024;

// ---------- structured API error ----------

/// Error with the JS `err.httpStatus` / `err.apiCode` classification fields that
/// `launchKimiSession` decisions depend on.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    message: String,
    http_status: Option<u16>,
    api_code: Option<Value>,
}

impl ApiError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            http_status: None,
            api_code: None,
        }
    }

    fn with_classification(
        message: String,
        http_status: Option<u16>,
        api_code: Option<Value>,
    ) -> Self {
        Self {
            message,
            http_status,
            api_code,
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn http_status(&self) -> Option<u16> {
        self.http_status
    }

    pub fn api_code(&self) -> Option<&Value> {
        self.api_code.as_ref()
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<ApiError> for Error {
    fn from(err: ApiError) -> Self {
        Error::new(err.message)
    }
}

// ---------- server instances and token (lib.mjs:1463-1494) ----------

#[derive(Debug, Clone, PartialEq)]
pub struct ServerInstance {
    pub host: String,
    pub port: u16,
    pub heartbeat_at: f64,
    /// `d.server_id || null` (Null when absent or falsy).
    pub server_id: Value,
}

fn instances_dir(paths: &Paths) -> std::path::PathBuf {
    join_node_path(&paths.home, &["server", "instances"])
}

fn load_json_lenient(path: &std::path::Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_str(&text).ok()
}

fn port_from_number(n: f64) -> u16 {
    if n.is_finite() && (0.0..=65535.0).contains(&n) {
        n as u16
    } else {
        0
    }
}

fn load_fresh_instance_entries(paths: &Paths, now_ms: i64) -> Vec<(ServerInstance, Option<i64>)> {
    let Ok(entries) = std::fs::read_dir(instances_dir(paths)) else {
        return Vec::new();
    };
    let now = now_ms as f64;
    let mut list: Vec<(ServerInstance, Option<i64>)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".json") {
            continue;
        }
        let Some(d) = load_json_lenient(&entry.path()) else {
            continue;
        };
        let Some(obj) = d.as_object() else {
            continue;
        };
        let port_val = obj.get("port");
        if !port_val.is_some_and(js_truthy) {
            continue;
        }
        let hb = obj.get("heartbeat_at").map(js_number).unwrap_or(f64::NAN);
        let hb = if hb != 0.0 && !hb.is_nan() { hb } else { 0.0 };
        if hb == 0.0 || now - hb > INSTANCE_MAX_AGE_MS {
            continue;
        }
        let host = obj
            .get("host")
            .filter(|v| js_truthy(v))
            .map(js_string)
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let port = port_from_number(port_val.map(js_number).unwrap_or(f64::NAN));
        let server_id = obj
            .get("server_id")
            .filter(|v| js_truthy(v))
            .cloned()
            .unwrap_or(Value::Null);
        let pid = obj.get("pid").and_then(Value::as_i64).filter(|p| *p > 0);
        list.push((
            ServerInstance {
                host,
                port,
                heartbeat_at: hb,
                server_id,
            },
            pid,
        ));
    }
    list.sort_by(|a, b| {
        b.0.heartbeat_at
            .partial_cmp(&a.0.heartbeat_at)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    list
}

/// `findServerInstances()` (lib.mjs:1463-1483): fresh (120 s) instances, newest heartbeat
/// first, stable for equal keys; never cached.
pub fn find_server_instances(paths: &Paths, now_ms: i64) -> Vec<ServerInstance> {
    load_fresh_instance_entries(paths, now_ms)
        .into_iter()
        .map(|(inst, _)| inst)
        .collect()
}

/// `findServerInstance()` (lib.mjs:1485-1487).
pub fn find_server_instance(paths: &Paths, now_ms: i64) -> Option<ServerInstance> {
    find_server_instances(paths, now_ms).into_iter().next()
}

/// Picks the fresh server instance whose `pid` appears in this session's `presence`
/// directory; falls back to the newest-heartbeat fresh instance when no presence pid matches.
pub fn find_server_instance_for_session(
    paths: &Paths,
    session_id: &str,
    now_ms: i64,
) -> Option<ServerInstance> {
    let fresh = load_fresh_instance_entries(paths, now_ms);
    if fresh.is_empty() {
        return None;
    }
    let mut pids = BTreeSet::new();
    if let Some(dir) = crate::sessions::find_session_dir(paths, session_id) {
        let pdir = dir.join("presence");
        if let Ok(rd) = std::fs::read_dir(&pdir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                if let Some(v) = load_json_lenient(&p)
                    && let Some(pid) = v.get("pid").and_then(Value::as_i64).filter(|x| *x > 0)
                {
                    pids.insert(pid);
                }
            }
        }
    }
    if !pids.is_empty() {
        let found = fresh
            .iter()
            .find(|(_, pid_opt)| pid_opt.is_some_and(|p| pids.contains(&p)))
            .map(|(inst, _)| inst.clone());
        if found.is_some() {
            return found;
        }
    }
    fresh.into_iter().next().map(|(inst, _)| inst)
}

/// `readServerToken()` (lib.mjs:1489-1494): `<HOME>/server.token`, trimmed; empty → None.
pub fn read_server_token(paths: &Paths) -> Option<String> {
    let bytes = std::fs::read(paths.home.join("server.token")).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = js_trim(&text);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// ---------- HTTP/1.1 client (lib.mjs:1496-1522) ----------

#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub json: Option<Value>,
    pub text: String,
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn response_too_large() -> ApiError {
    ApiError::new(format!(
        "本地 API 响应过大（超过 {MAX_API_RESPONSE_BYTES} 字节上限）"
    ))
}

fn loopback_ip(host: &str) -> Option<IpAddr> {
    match host {
        "127.0.0.1" | "localhost" => Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        "::1" => Some(IpAddr::V6(Ipv6Addr::LOCALHOST)),
        _ => None,
    }
}

struct HeadInfo {
    status: u16,
    content_length: Option<usize>,
    chunked: bool,
}

fn parse_head(head: &[u8]) -> std::result::Result<HeadInfo, ApiError> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let _proto = parts.next().unwrap_or("");
    let status_str = parts.next().unwrap_or("");
    let status: u16 = status_str
        .parse()
        .map_err(|_| ApiError::new(format!("本地 API 响应状态行无效：{status_line}")))?;
    let mut content_length = None;
    let mut chunked = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            let lname = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if lname == "content-length" {
                if let Ok(len) = value.parse::<usize>() {
                    content_length = Some(len);
                }
            } else if lname == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
    }
    Ok(HeadInfo {
        status,
        content_length,
        chunked,
    })
}

/// Decode a chunked body: `Ok(None)` means "need more bytes".
fn decode_chunked(data: &[u8]) -> std::result::Result<Option<Vec<u8>>, ApiError> {
    let mut out: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    loop {
        let Some(rel) = find_subslice(&data[pos..], b"\r\n") else {
            return Ok(None);
        };
        let line = String::from_utf8_lossy(&data[pos..pos + rel]).into_owned();
        let size_part = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_part, 16)
            .map_err(|_| ApiError::new(format!("本地 API 分块响应格式无效：{line}")))?;
        pos += rel + 2;
        if size > MAX_API_RESPONSE_BYTES.saturating_sub(out.len()) {
            return Err(response_too_large());
        }
        if size == 0 {
            loop {
                let Some(trel) = find_subslice(&data[pos..], b"\r\n") else {
                    return Ok(None);
                };
                if trel == 0 {
                    return Ok(Some(out));
                }
                pos += trel + 2;
            }
        }
        let Some(chunk_end) = pos.checked_add(size).and_then(|end| end.checked_add(2)) else {
            return Err(response_too_large());
        };
        if data.len() < chunk_end {
            return Ok(None);
        }
        out.extend_from_slice(&data[pos..pos + size]);
        if out.len() > MAX_API_RESPONSE_BYTES {
            return Err(response_too_large());
        }
        pos += size;
        if &data[pos..pos + 2] != b"\r\n" {
            return Err(ApiError::new("本地 API 分块响应格式无效：缺少块结束符"));
        }
        pos += 2;
    }
}

fn build_response(status: u16, body: &[u8]) -> HttpResponse {
    let text = String::from_utf8_lossy(body).into_owned();
    let json = serde_json::from_str::<Value>(&text).ok();
    HttpResponse { status, json, text }
}

/// `apiHttp(instance, token, method, apiPath, body, timeoutMs)` (lib.mjs:1496-1522).
///
/// Rust-only restriction: only loopback hosts (`127.0.0.1`, `localhost`, `::1`) may be
/// dialled; the body is capped at [`MAX_API_RESPONSE_BYTES`].
pub fn api_http(
    instance: &ServerInstance,
    token: &str,
    method: &str,
    api_path: &str,
    body: Option<&Value>,
    timeout_ms: u64,
) -> std::result::Result<HttpResponse, ApiError> {
    let host = instance.host.as_str();
    let Some(ip) = loopback_ip(host) else {
        return Err(ApiError::new(format!(
            "本地 API 仅允许回环地址（拒绝 host={host}）"
        )));
    };
    let timeout_msg = format!("请求超时（{timeout_ms}ms）：{method} {api_path}");
    let dur = Duration::from_millis(timeout_ms.clamp(1, u32::MAX as u64));
    let addr = SocketAddr::new(ip, instance.port);
    let mut stream = TcpStream::connect_timeout(&addr, dur).map_err(|err| {
        if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
            ApiError::new(timeout_msg.clone())
        } else {
            ApiError::new(err.to_string())
        }
    })?;
    let _ = stream.set_read_timeout(Some(dur));
    let _ = stream.set_write_timeout(Some(dur));

    let payload = body.map(|b| serde_json::to_string(b).unwrap_or_else(|_| "null".to_string()));
    let mut head = format!(
        "{} {api_path} HTTP/1.1\r\nHost: {host}:{}\r\nAuthorization: Bearer {token}\r\n",
        method.to_uppercase(),
        instance.port
    );
    if let Some(payload) = &payload {
        head.push_str("Content-Type: application/json\r\n");
        head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    let mut request_bytes = head.into_bytes();
    if let Some(payload) = &payload {
        request_bytes.extend_from_slice(payload.as_bytes());
    }
    if let Err(err) = stream
        .write_all(&request_bytes)
        .and_then(|_| stream.flush())
    {
        if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
            return Err(ApiError::new(timeout_msg));
        }
        return Err(ApiError::new(err.to_string()));
    }

    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut head_info: Option<(usize, HeadInfo)> = None;
    loop {
        if head_info.is_none()
            && let Some(pos) = find_subslice(&buf, b"\r\n\r\n")
        {
            let info = parse_head(&buf[..pos])?;
            head_info = Some((pos + 4, info));
        }
        if let Some((body_start, info)) = &head_info {
            let body = &buf[*body_start..];
            if body.len() > MAX_API_RESPONSE_BYTES {
                return Err(response_too_large());
            }
            if info.chunked {
                if let Some(decoded) = decode_chunked(body)? {
                    return Ok(build_response(info.status, &decoded));
                }
            } else if let Some(len) = info.content_length
                && body.len() >= len
            {
                if len > MAX_API_RESPONSE_BYTES {
                    return Err(response_too_large());
                }
                return Ok(build_response(info.status, &body[..len]));
            }
        } else if buf.len() > MAX_HEADER_BYTES {
            return Err(ApiError::new("本地 API 响应头过大"));
        }

        match stream.read(&mut chunk) {
            Ok(0) => {
                return match &head_info {
                    None => Err(ApiError::new("连接在响应头完成前关闭")),
                    Some((body_start, info)) => {
                        let body = &buf[*body_start..];
                        if info.chunked {
                            match decode_chunked(body)? {
                                Some(decoded) => Ok(build_response(info.status, &decoded)),
                                None => Err(ApiError::new("响应在分块编码完成前关闭")),
                            }
                        } else if let Some(len) = info.content_length {
                            if body.len() >= len {
                                if len > MAX_API_RESPONSE_BYTES {
                                    return Err(response_too_large());
                                }
                                Ok(build_response(info.status, &body[..len]))
                            } else {
                                Err(ApiError::new("响应在正文完成前关闭"))
                            }
                        } else {
                            Ok(build_response(info.status, body))
                        }
                    }
                };
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => {
                if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
                    return Err(ApiError::new(timeout_msg));
                }
                return Err(ApiError::new(err.to_string()));
            }
        }
    }
}

// ---------- apiCall envelope (lib.mjs:1526-1579) ----------

#[derive(Debug, Clone)]
pub struct ApiCallOptions<'a> {
    pub timeout_ms: Option<u64>,
    pub try_all: bool,
    pub instance: Option<&'a ServerInstance>,
}

impl Default for ApiCallOptions<'_> {
    fn default() -> Self {
        Self {
            timeout_ms: None,
            try_all: true,
            instance: None,
        }
    }
}

fn is_js_zero(value: &Value) -> bool {
    matches!(value, Value::Number(n) if n.as_f64() == Some(0.0))
}

/// JS strict equality `value === expected` for a number.
fn is_strict_number(value: Option<&Value>, expected: f64) -> bool {
    matches!(value, Some(Value::Number(n)) if n.as_f64() == Some(expected))
}

enum ApiStep {
    Value(Value),
    Retry(ApiError),
    Fail(ApiError),
}

#[allow(clippy::too_many_arguments)]
fn api_call_attempt(
    inst: &ServerInstance,
    token: &str,
    method: &str,
    api_path: &str,
    body: Option<&Value>,
    timeout_ms: u64,
    try_all: bool,
) -> ApiStep {
    let r = match api_http(inst, token, method, api_path, body, timeout_ms) {
        Ok(r) => r,
        Err(err) => return ApiStep::Fail(err),
    };
    let status = r.status;
    let json = r.json.as_ref();
    if !(200..300).contains(&status) {
        let json_msg = json.filter(|j| js_truthy(j)).and_then(|j| match j {
            Value::Object(map) => ["msg", "message", "error"]
                .iter()
                .find_map(|key| map.get(*key).filter(|v| js_truthy(v)).map(js_string)),
            _ => None,
        });
        let message = json_msg
            .or_else(|| {
                let sliced = slice_utf16(&r.text, 200);
                if sliced.is_empty() {
                    None
                } else {
                    Some(sliced)
                }
            })
            .unwrap_or_else(|| format!("HTTP {status}"));
        let api_code = json.filter(|j| js_truthy(j)).and_then(|j| match j {
            Value::Object(map) => map.get("code").filter(|v| !v.is_null()).cloned(),
            _ => None,
        });
        let err = ApiError::with_classification(
            format!("本地 API HTTP {status}：{message}"),
            Some(status),
            api_code,
        );
        if try_all && status == 404 {
            return ApiStep::Retry(err);
        }
        return ApiStep::Fail(err);
    }
    if js_trim(&r.text).is_empty() {
        return ApiStep::Value(Value::Null);
    }
    let Some(Value::Object(obj)) = json else {
        return ApiStep::Fail(ApiError::new(format!(
            "本地 API 返回非 JSON 对象（HTTP {status}）：{}",
            slice_utf16(&r.text, 200)
        )));
    };
    if let Some(code) = obj.get("code").filter(|v| !v.is_null())
        && !is_js_zero(code)
    {
        let msg = obj
            .get("msg")
            .filter(|v| js_truthy(v))
            .map(js_string)
            .unwrap_or_else(|| "(无消息)".to_string());
        let err = ApiError::with_classification(
            format!("本地 API 错误 {}：{msg}", js_string(code)),
            Some(status),
            Some(code.clone()),
        );
        if try_all && (is_strict_number(Some(code), 404.0) || status == 404) {
            return ApiStep::Retry(err);
        }
        return ApiStep::Fail(err);
    }
    if let Some(data) = obj.get("data").filter(|v| !v.is_null()) {
        return ApiStep::Value(data.clone());
    }
    if obj.get("code").is_some_and(is_js_zero) {
        return ApiStep::Value(Value::Object(Map::new()));
    }
    ApiStep::Value(Value::Object(obj.clone()))
}

/// `apiCall(method, apiPath, body, {timeoutMs, tryAll, instance})` (lib.mjs:1526-1575).
pub fn api_call(
    paths: &Paths,
    method: &str,
    api_path: &str,
    body: Option<&Value>,
    opts: &ApiCallOptions<'_>,
    now_ms: i64,
) -> std::result::Result<Value, ApiError> {
    let cfg = load_config(paths).map_err(|err| ApiError::new(err.message().to_string()))?;
    let timeout_ms = opts.timeout_ms.unwrap_or(cfg.api_timeout_ms);
    let instances: Vec<ServerInstance> = match opts.instance {
        Some(inst) => vec![inst.clone()],
        None => find_server_instances(paths, now_ms),
    };
    if instances.is_empty() {
        return Err(ApiError::new(
            "未发现运行中的 Kimi Code 本地服务（~/.kimi-code/server/instances 无新鲜心跳）。api 模式需要 Kimi Code 桌面客户端（或带本地服务的环境）在运行；纯 TUI 环境请在 ~/.kimi-code/lighthouse/config.json 里设 \"launch\": \"cli\"。",
        ));
    }
    let Some(token) = read_server_token(paths) else {
        return Err(ApiError::new(format!(
            "缺少鉴权文件 {}，无法调用本地 API。",
            paths.home.join("server.token").display()
        )));
    };
    let mut last_err: Option<ApiError> = None;
    for inst in &instances {
        match api_call_attempt(
            inst,
            &token,
            method,
            api_path,
            body,
            timeout_ms,
            opts.try_all,
        ) {
            ApiStep::Value(value) => return Ok(value),
            ApiStep::Retry(err) => last_err = Some(err),
            ApiStep::Fail(err) => {
                last_err = Some(err.clone());
                if !opts.try_all {
                    return Err(err);
                }
                if let Some(code) = err.api_code()
                    && !is_strict_number(Some(code), 404.0)
                {
                    return Err(err);
                }
                if matches!(err.http_status(), Some(s) if s != 0 && s != 404) {
                    return Err(err);
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| ApiError::new("本地 API 调用失败")))
}

/// JS `encodeURIComponent`: keeps `A-Za-z0-9-_.!~*'()`; everything else UTF-8 percent-encoded.
pub fn encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let b = *byte;
        let keep = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct FetchSessionInfoOptions<'a> {
    pub try_all: bool,
    pub instance: Option<&'a ServerInstance>,
    pub timeout_ms: Option<u64>,
}

impl Default for FetchSessionInfoOptions<'_> {
    fn default() -> Self {
        Self {
            try_all: true,
            instance: None,
            timeout_ms: None,
        }
    }
}

/// `fetchSessionInfo(sessionId, opts)` (lib.mjs:1577-1579): `GET /api/v1/sessions/<enc>`.
pub fn fetch_session_info(
    paths: &Paths,
    session_id: &str,
    opts: &FetchSessionInfoOptions<'_>,
    now_ms: i64,
) -> std::result::Result<Value, ApiError> {
    let api_path = format!("/api/v1/sessions/{}", encode_uri_component(session_id));
    let call_opts = ApiCallOptions {
        timeout_ms: opts.timeout_ms,
        try_all: opts.try_all,
        instance: opts.instance,
    };
    let v = api_call(paths, "GET", &api_path, None, &call_opts, now_ms)?;
    if !v.is_object() {
        return Err(ApiError::new(
            "本地 API 会话信息响应非 JSON object（session_info 非对象）".to_string(),
        ));
    }
    Ok(v)
}

/// `normalizeCwdForApi(cwd)` (lib.mjs:1629-1632): backslashes become slashes on Windows only.
pub fn normalize_cwd_for_api(cwd: &str) -> String {
    #[cfg(windows)]
    {
        cwd.replace('\\', "/")
    }
    #[cfg(not(windows))]
    {
        cwd.to_string()
    }
}

// ---------- effective model (lib.mjs:851-881, 1581-1596) ----------

#[derive(Debug, Clone, PartialEq)]
pub struct LatestSessionModel {
    pub model: String,
    pub source: String,
    pub time: Option<f64>,
    pub file: String,
}

impl LatestSessionModel {
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("model".into(), Value::String(self.model.clone()));
        map.insert("source".into(), Value::String(self.source.clone()));
        map.insert(
            "time".into(),
            self.time
                .map(crate::measure::js_num_value)
                .unwrap_or(Value::Null),
        );
        map.insert("file".into(), Value::String(self.file.clone()));
        Value::Object(map)
    }
}

fn event_time(e: &Value) -> Option<f64> {
    let n = e.get("time").map(js_number).unwrap_or(f64::NAN);
    if n != 0.0 && !n.is_nan() && !n.is_infinite() {
        Some(n)
    } else {
        None
    }
}

/// `readLatestSessionModel(sessionId, {maxBytes, deadlineMs})` (lib.mjs:851-881).
pub fn read_latest_session_model(paths: &Paths, session_id: &str) -> Option<LatestSessionModel> {
    let mut clock = now_ms;
    read_latest_session_model_with(
        paths,
        session_id,
        DEFAULT_SCAN_MAX_BYTES,
        DEFAULT_SCAN_DEADLINE_MS,
        &mut clock,
    )
}

/// Same as [`read_latest_session_model`] with injectable limits and clock.
pub fn read_latest_session_model_with(
    paths: &Paths,
    session_id: &str,
    max_bytes: u64,
    deadline_ms: u64,
    now_fn: &mut dyn FnMut() -> i64,
) -> Option<LatestSessionModel> {
    let file = find_wire_file(paths, session_id)?;
    let size = std::fs::metadata(&file).ok()?.len();
    let started = now_fn();
    let mut hi = size;
    let mut scanned: u64 = 0;
    let file_str = file.to_string_lossy().to_string();
    while hi > 0 && scanned < max_bytes && now_fn() - started < deadline_ms as i64 {
        let chunk = SCAN_CHUNK.min(hi);
        let lo = hi - chunk;
        let read_hi = size.min(hi.saturating_add(SCAN_OVERLAP));
        let text = read_range(&file, lo, read_hi);
        for line in text.split('\n').rev() {
            if line.is_empty() {
                continue;
            }
            if !line.contains("\"modelAlias\"") && !line.contains("\"usage.record\"") {
                continue;
            }
            let Ok(e) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if !js_truthy(&e) || !is_main_agent_event(&e) {
                continue;
            }
            if let Some(alias) = e.get("modelAlias").and_then(Value::as_str) {
                let trimmed = js_trim(alias);
                if !trimmed.is_empty() {
                    return Some(LatestSessionModel {
                        model: trimmed.to_string(),
                        source: "modelAlias".to_string(),
                        time: event_time(&e),
                        file: file_str,
                    });
                }
            }
            if e.get("type").and_then(Value::as_str) == Some("usage.record")
                && let Some(model) = e.get("model").and_then(Value::as_str)
            {
                let trimmed = js_trim(model);
                if !trimmed.is_empty() {
                    return Some(LatestSessionModel {
                        model: trimmed.to_string(),
                        source: "usage.record".to_string(),
                        time: event_time(&e),
                        file: file_str,
                    });
                }
            }
        }
        scanned += chunk;
        hi = lo;
    }
    None
}

const THINKING_EFFORT_LEVELS: [&str; 7] = ["off", "on", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq)]
pub struct LatestThinkingEffort {
    pub effort: String,
    pub source: String,
    pub time: Option<f64>,
    pub file: String,
}

/// Latest main-agent thinking effort from `config.update` / `profile.bind` wire records.
pub fn read_latest_session_thinking_effort(
    paths: &Paths,
    session_id: &str,
) -> Option<LatestThinkingEffort> {
    let mut clock = now_ms;
    read_latest_session_thinking_effort_with(
        paths,
        session_id,
        DEFAULT_SCAN_MAX_BYTES,
        DEFAULT_SCAN_DEADLINE_MS,
        &mut clock,
    )
}

fn read_range_bytes(file: &std::path::Path, lo: u64, end: u64) -> Option<Vec<u8>> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(file).ok()?;
    file.seek(SeekFrom::Start(lo)).ok()?;
    let mut buf = Vec::new();
    file.take(end - lo).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Same as [`read_latest_session_thinking_effort`] with injectable limits and clock.
pub fn read_latest_session_thinking_effort_with(
    paths: &Paths,
    session_id: &str,
    max_bytes: u64,
    deadline_ms: u64,
    now_fn: &mut dyn FnMut() -> i64,
) -> Option<LatestThinkingEffort> {
    const THINK_CHUNK: u64 = 512 * 1024;
    const THINK_MAX_LINE: usize = 8 * 1024 * 1024;

    let file = find_wire_file(paths, session_id)?;
    let size = std::fs::metadata(&file).ok()?.len();
    let mut cursor = size;
    let mut carry: Vec<u8> = Vec::new();
    let mut carry_oversize = false;
    let mut scanned: u64 = 0;
    let started = now_fn();
    let file_str = file.to_string_lossy().to_string();

    let check_segment = |seg_bytes: &[u8]| -> Option<LatestThinkingEffort> {
        let s = std::str::from_utf8(seg_bytes).ok()?;
        if !s.contains("\"thinkingEffort\"") {
            return None;
        }
        let Ok(e) = serde_json::from_str::<Value>(s) else {
            return None;
        };
        if !js_truthy(&e) || !is_main_agent_event(&e) {
            return None;
        }
        let Some(type_str @ ("config.update" | "profile.bind")) =
            e.get("type").and_then(Value::as_str)
        else {
            return None;
        };
        let raw = e.get("thinkingEffort").and_then(Value::as_str)?;
        let trimmed = js_trim(raw);
        if trimmed.is_empty() || !THINKING_EFFORT_LEVELS.contains(&trimmed) {
            return None;
        }
        Some(LatestThinkingEffort {
            effort: trimmed.to_string(),
            source: type_str.to_string(),
            time: event_time(&e),
            file: file_str.clone(),
        })
    };

    while cursor > 0 && scanned < max_bytes && now_fn() - started < deadline_ms as i64 {
        let remaining_budget = max_bytes - scanned;
        let step = THINK_CHUNK.min(remaining_budget);
        let lo = cursor.saturating_sub(step);

        let buf = read_range_bytes(&file, lo, cursor)?;
        let buf_len = buf.len();
        if buf_len == 0 {
            break;
        }
        scanned += buf_len as u64;

        let first_nl = buf.iter().position(|&b| b == b'\n');
        if let Some(k0) = first_nl {
            let right_part = &buf[k0 + 1..];
            if !carry.is_empty() && !carry_oversize {
                let k_last = buf.iter().rposition(|&b| b == b'\n').unwrap_or(k0);
                let left_tail = &buf[k_last + 1..];
                let mut full_line = Vec::with_capacity(left_tail.len() + carry.len());
                full_line.extend_from_slice(left_tail);
                full_line.extend_from_slice(&carry);
                if full_line.len() <= THINK_MAX_LINE
                    && let Some(hit) = check_segment(&full_line)
                {
                    return Some(hit);
                }
            }
            for seg in right_part.split(|&b| b == b'\n').rev() {
                if let Some(hit) = check_segment(seg) {
                    return Some(hit);
                }
            }
            carry.clear();
            carry_oversize = false;
            cursor = lo + k0 as u64;
        } else {
            if !carry_oversize {
                if carry.len() + buf_len <= THINK_MAX_LINE {
                    let mut new_carry = Vec::with_capacity(buf_len + carry.len());
                    new_carry.extend_from_slice(&buf);
                    new_carry.extend_from_slice(&carry);
                    carry = new_carry;
                } else {
                    carry.clear();
                    carry_oversize = true;
                }
            }
            cursor = lo;
        }
    }

    if cursor == 0
        && !carry.is_empty()
        && !carry_oversize
        && carry.len() <= THINK_MAX_LINE
        && let Some(hit) = check_segment(&carry)
    {
        return Some(hit);
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelEvidence {
    pub source: String,
    pub time: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveModel {
    pub model: Option<String>,
    pub source: String,
    pub evidence: Option<ModelEvidence>,
    pub warnings: Vec<String>,
}

/// `resolveEffectiveModel(sessionId, sessionInfo, sessionState)` (lib.mjs:1581-1596).
pub fn resolve_effective_model(
    paths: &Paths,
    session_id: &str,
    session_info: Option<&Value>,
    _session_state: Option<&Value>,
) -> EffectiveModel {
    let configured = session_info
        .filter(|v| js_truthy(v))
        .and_then(|info| info.get("agent_config").filter(|v| js_truthy(v)))
        .and_then(|cfg| cfg.get("model"));
    if let Some(Value::String(s)) = configured {
        let trimmed = js_trim(s);
        if !trimmed.is_empty() {
            return EffectiveModel {
                model: Some(trimmed.to_string()),
                source: "agent_config".to_string(),
                evidence: None,
                warnings: Vec::new(),
            };
        }
    }
    if let Some(actual) = read_latest_session_model(paths, session_id) {
        let warning = format!(
            "来源会话未暴露 agent_config.model；已按主 wire 最新模型证据 {}（{}）建窗。",
            actual.model, actual.source
        );
        return EffectiveModel {
            model: Some(actual.model.clone()),
            source: "wire".to_string(),
            evidence: Some(ModelEvidence {
                source: actual.source.clone(),
                time: actual.time,
            }),
            warnings: vec![warning],
        };
    }
    EffectiveModel {
        model: None,
        source: "unavailable".to_string(),
        evidence: None,
        warnings: Vec::new(),
    }
}

// ---------- preflight (lib.mjs:1598-1625) ----------

#[derive(Debug, Clone)]
pub struct PreflightOptions<'a> {
    pub session_id: &'a str,
    pub session_info: Option<&'a Value>,
    pub instance: Option<&'a ServerInstance>,
    pub session_state: Option<&'a Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreflightResult {
    pub ok: bool,
    pub stage: Option<String>,
    pub outcome: Option<String>,
    pub error: Option<String>,
    pub instance: Option<ServerInstance>,
    pub session_info: Option<Value>,
    pub model: Option<String>,
    pub model_source: Option<String>,
    pub warnings: Vec<String>,
}

impl PreflightResult {
    fn failure(error: String) -> Self {
        Self {
            ok: false,
            stage: Some("preflight".to_string()),
            outcome: Some("not_created".to_string()),
            error: Some(error),
            instance: None,
            session_info: None,
            model: None,
            model_source: None,
            warnings: Vec::new(),
        }
    }

    /// JS-shaped value: failure `{ok:false, stage, outcome, error}` / success
    /// `{ok:true, instance, sessionInfo, model, model_source, warnings}`.
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("ok".into(), Value::Bool(self.ok));
        if !self.ok {
            map.insert(
                "stage".into(),
                self.stage.clone().map(Value::String).unwrap_or(Value::Null),
            );
            map.insert(
                "outcome".into(),
                self.outcome
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            map.insert(
                "error".into(),
                self.error.clone().map(Value::String).unwrap_or(Value::Null),
            );
            return Value::Object(map);
        }
        let instance = self.instance.as_ref().map(|inst| {
            let mut m = Map::new();
            m.insert("host".into(), Value::String(inst.host.clone()));
            m.insert("port".into(), Value::from(inst.port));
            m.insert(
                "heartbeat_at".into(),
                crate::measure::js_num_value(inst.heartbeat_at),
            );
            m.insert("server_id".into(), inst.server_id.clone());
            Value::Object(m)
        });
        map.insert("instance".into(), instance.unwrap_or(Value::Null));
        map.insert(
            "sessionInfo".into(),
            self.session_info.clone().unwrap_or(Value::Null),
        );
        map.insert(
            "model".into(),
            self.model.clone().map(Value::String).unwrap_or(Value::Null),
        );
        map.insert(
            "model_source".into(),
            self.model_source
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "warnings".into(),
            Value::Array(self.warnings.iter().cloned().map(Value::String).collect()),
        );
        Value::Object(map)
    }
}

/// `preflightKimiSession({sessionId, sessionInfo, instance, sessionState})` (lib.mjs:1598-1625).
pub fn preflight_kimi_session(paths: &Paths, opts: &PreflightOptions<'_>) -> PreflightResult {
    let pinned = opts
        .instance
        .cloned()
        .or_else(|| find_server_instance(paths, now_ms()));
    let Some(pinned) = pinned else {
        return PreflightResult::failure(
            "未发现运行中的 Kimi Code 本地服务（无新鲜实例心跳）；api 模式已拒绝启动。".to_string(),
        );
    };
    let mut info: Option<Value> = opts.session_info.filter(|v| js_truthy(v)).cloned();
    if info.is_none() {
        let fetch_opts = FetchSessionInfoOptions {
            try_all: false,
            instance: Some(&pinned),
            timeout_ms: None,
        };
        match fetch_session_info(paths, opts.session_id, &fetch_opts, now_ms()) {
            Ok(v) => info = Some(v),
            Err(err) => {
                return PreflightResult::failure(format!("读取会话信息失败：{}", err.message()));
            }
        }
    }
    if info.as_ref().is_some_and(|v| !v.is_object()) {
        return PreflightResult::failure(
            "读取会话信息失败：session_info 非 JSON object（拒绝继续预检）".to_string(),
        );
    }
    let effective =
        resolve_effective_model(paths, opts.session_id, info.as_ref(), opts.session_state);
    let Some(model) = effective.model else {
        return PreflightResult::failure(format!(
            "旧会话 {} 无法确定有效模型：agent_config.model 与 wire 实际模型均为空，拒绝裸跑新会话。",
            opts.session_id
        ));
    };
    PreflightResult {
        ok: true,
        stage: None,
        outcome: None,
        error: None,
        instance: Some(pinned),
        session_info: info,
        model: Some(model),
        model_source: Some(effective.source),
        warnings: effective.warnings,
    }
}

// ---------- launchKimiSession (lib.mjs:1634-1804) ----------

/// `path.basename(cwd)` (Node platform semantics).
#[cfg(windows)]
fn node_basename(p: &str) -> &str {
    let bytes = p.as_bytes();
    let mut end = p.len();
    while end > 0 && matches!(bytes[end - 1], b'\\' | b'/') {
        end -= 1;
    }
    let trimmed = &p[..end];
    if trimmed.is_empty() {
        return "";
    }
    if trimmed.len() == 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
    {
        return "";
    }
    match trimmed.rfind(['\\', '/']) {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

#[cfg(not(windows))]
fn node_basename(p: &str) -> &str {
    let bytes = p.as_bytes();
    let mut end = p.len();
    while end > 0 && bytes[end - 1] == b'/' {
        end -= 1;
    }
    if end == 0 {
        return if p.starts_with('/') { "" } else { "" };
    }
    let trimmed = &p[..end];
    match trimmed.rfind('/') {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

/// Strip a trailing `（接力 N）` suffix (JS `/（接力 \d+）$/`).
fn strip_relay_suffix(s: &str) -> &str {
    if let Some(rest) = s.strip_suffix('）')
        && let Some(idx) = rest.rfind("（接力 ")
    {
        let digits = &rest[idx + "（接力 ".len()..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return &s[..idx];
        }
    }
    s
}

fn relay_suffix_number(s: &str) -> Option<f64> {
    let rest = s.strip_suffix('）')?;
    let idx = rest.rfind("（接力 ")?;
    let digits = &rest[idx + "（接力 ".len()..];
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        digits.parse::<f64>().ok()
    } else {
        None
    }
}

/// Relay session title (lib.mjs:1647-1655): `「base（接力 N）」`.
pub fn relay_session_title(old_title: &str, goal_title: Option<&Value>, cwd: &str) -> String {
    let old_title = js_trim(old_title).to_string();
    let old_base = js_trim(strip_relay_suffix(&old_title)).to_string();
    let requested_raw = match goal_title {
        Some(v) if js_truthy(v) => js_string(v),
        _ => String::new(),
    };
    let requested_trimmed = js_trim(&requested_raw).to_string();
    let requested_base = js_trim(strip_relay_suffix(&requested_trimmed)).to_string();
    let relay_no = match relay_suffix_number(&old_title) {
        Some(num) if requested_base.is_empty() || requested_base == old_base => num + 1.0,
        _ => 1.0,
    };
    let mut base = if !requested_base.is_empty() {
        requested_base
    } else {
        old_base
    };
    if utf16_len(&base) > 36 {
        base = format!("{}…", slice_utf16(&base, 36));
    }
    if base.is_empty() {
        let name = node_basename(cwd);
        base = if name.is_empty() {
            "未命名项目".to_string()
        } else {
            name.to_string()
        };
    }
    format!("{base}（接力 {}）", format_js_number(relay_no))
}

fn split_js_lines(message: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in message.char_indices() {
        if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            lines.push(&message[start..idx]);
            start = idx + ch.len_utf8();
        }
    }
    lines.push(&message[start..]);
    lines
}

/// Case-insensitive equivalent of `/first.*second/i` (`.` excludes JS line terminators).
fn line_matches_between(message: &str, first: &str, second: &str) -> bool {
    let f = first.to_ascii_lowercase();
    let s = second.to_ascii_lowercase();
    for line in split_js_lines(message) {
        let lower = line.to_ascii_lowercase();
        if let Some(idx) = lower.find(&f)
            && lower[idx + f.len()..].contains(&s)
        {
            return true;
        }
    }
    false
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

fn is_schema_mismatch_message(message: &str) -> bool {
    contains_ascii_ci(message, "agent_config")
        || contains_ascii_ci(message, "field")
        || contains_ascii_ci(message, "schema")
        || message.contains("不支持")
        || message.contains("字段")
}

pub struct LaunchOptions<'a> {
    pub session_id: &'a str,
    pub cwd: &'a str,
    pub handoff_prompt: &'a str,
    pub session_info: Option<&'a Value>,
    pub instance: Option<&'a ServerInstance>,
    pub goal_title: Option<&'a Value>,
    pub handoff_id: Option<&'a str>,
    pub preflight: Option<&'a PreflightResult>,
    /// Production path always passes [`DEFAULT_LAUNCH_RETRY_DELAY_MS`]; tests may inject.
    pub retry_delay_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaunchResult {
    pub ok: bool,
    pub error: Option<String>,
    pub partial_session_id: Option<String>,
    pub outcome: Option<String>,
    pub warnings: Vec<String>,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub workspace_id: Value,
    pub ws_note: Option<String>,
    pub attempts: Option<usize>,
    pub model: Option<String>,
    pub model_source: Option<String>,
    pub handoff_id: Option<String>,
    pub final_prompt: Option<String>,
    /// True when the launch never ran because the preflight itself failed
    /// (`return prepared`, lib.mjs:1642).
    pub preflight_failure: bool,
}

impl LaunchResult {
    fn preflight_failure(prepared: &PreflightResult) -> Self {
        Self {
            ok: false,
            error: prepared.error.clone(),
            partial_session_id: None,
            outcome: prepared
                .outcome
                .clone()
                .or_else(|| Some("not_created".to_string())),
            warnings: Vec::new(),
            session_id: None,
            title: None,
            workspace_id: Value::Null,
            ws_note: None,
            attempts: None,
            model: None,
            model_source: None,
            handoff_id: None,
            final_prompt: None,
            preflight_failure: true,
        }
    }

    /// JS-shaped value of the launched session payload (success or failure).
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("ok".into(), Value::Bool(self.ok));
        if !self.ok {
            map.insert(
                "error".into(),
                self.error.clone().map(Value::String).unwrap_or(Value::Null),
            );
            if self.preflight_failure {
                // preflight failure shape: `{ok:false, stage:'preflight', outcome, error}`.
                map.insert("stage".into(), Value::String("preflight".to_string()));
                map.insert(
                    "outcome".into(),
                    self.outcome
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
                return Value::Object(map);
            }
            map.insert(
                "partial_session_id".into(),
                self.partial_session_id
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            map.insert(
                "outcome".into(),
                self.outcome
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            map.insert(
                "warnings".into(),
                Value::Array(self.warnings.iter().cloned().map(Value::String).collect()),
            );
            return Value::Object(map);
        }
        map.insert("mode".into(), Value::String("api".to_string()));
        map.insert(
            "session_id".into(),
            self.session_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "title".into(),
            self.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        map.insert("workspace_id".into(), self.workspace_id.clone());
        map.insert(
            "ws_note".into(),
            self.ws_note
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "attempts".into(),
            self.attempts
                .map(|a| Value::from(a as u64))
                .unwrap_or(Value::Null),
        );
        map.insert(
            "model".into(),
            self.model.clone().map(Value::String).unwrap_or(Value::Null),
        );
        map.insert(
            "model_source".into(),
            self.model_source
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "handoff_id".into(),
            self.handoff_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "final_prompt".into(),
            self.final_prompt
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "warnings".into(),
            Value::Array(self.warnings.iter().cloned().map(Value::String).collect()),
        );
        Value::Object(map)
    }
}

struct LaunchState {
    warnings: Vec<String>,
    workspace_id: Value,
    ws_note: String,
    cwd_candidates: Vec<String>,
    cwd_index: usize,
    created_ws: Value,
    model: String,
    source_thinking_effort: Option<String>,
    info: Value,
    pinned: ServerInstance,
    title: String,
    cwd: String,
    handoff_prompt: String,
    handoff_id: Option<String>,
}

type AttemptError = (&'static str, ApiError);
/// `onCreated({sessionId, cwd, workspaceId})` callback (lib.mjs:1696).
pub type CreatedCallback<'a> =
    dyn FnMut(&str, &str, Option<&Value>) -> std::result::Result<(), ApiError> + 'a;

fn launch_attempt(
    paths: &Paths,
    st: &mut LaunchState,
    current_id: &mut Option<String>,
    on_created: &mut Option<&mut CreatedCallback<'_>>,
) -> std::result::Result<String, AttemptError> {
    let mut stage: &'static str = "create";
    if current_id.is_none() {
        let mut metadata = Map::new();
        metadata.insert(
            "cwd".into(),
            Value::String(st.cwd_candidates[st.cwd_index].clone()),
        );
        let mut body = Map::new();
        body.insert("metadata".into(), Value::Object(metadata));
        body.insert("title".into(), Value::String(st.title.clone()));
        if js_truthy(&st.workspace_id) {
            body.insert("workspace_id".into(), st.workspace_id.clone());
        }
        let call_opts = ApiCallOptions {
            timeout_ms: None,
            try_all: false,
            instance: Some(&st.pinned),
        };
        let created = api_call(
            paths,
            "POST",
            "/api/v1/sessions",
            Some(&Value::Object(body)),
            &call_opts,
            now_ms(),
        )
        .map_err(|err| (stage, err))?;
        let id_val = created.get("id").cloned().unwrap_or(Value::Null);
        *current_id = if js_truthy(&id_val) {
            Some(js_string(&id_val))
        } else {
            None
        };
        st.created_ws = created
            .get("workspace_id")
            .filter(|v| js_truthy(v))
            .cloned()
            .unwrap_or(Value::Null);
        let Some(cid) = current_id.clone() else {
            let created_json =
                serde_json::to_string(&created).unwrap_or_else(|_| "null".to_string());
            return Err((
                stage,
                ApiError::new(format!(
                    "创建会话响应缺少 id：{}",
                    slice_utf16(&created_json, 160)
                )),
            ));
        };
        if let Some(cb) = on_created.as_mut() {
            stage = "register";
            let ws_arg: Option<&Value> = if js_truthy(&st.created_ws) {
                Some(&st.created_ws)
            } else if js_truthy(&st.workspace_id) {
                Some(&st.workspace_id)
            } else {
                None
            };
            cb(&cid, &st.cwd, ws_arg).map_err(|err| (stage, err))?;
        }
    }
    let cid = current_id
        .clone()
        .expect("current_id is set after create or from an earlier attempt");

    stage = "profile";
    let mut full_agent_config: Map<String, Value> = match st.info.get("agent_config") {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    full_agent_config.insert("model".into(), Value::String(st.model.clone()));
    if let Some(eff) = &st.source_thinking_effort {
        full_agent_config.insert("thinking".into(), Value::String(eff.clone()));
    } else {
        full_agent_config.remove("thinking");
    }
    let profile_path = format!("/api/v1/sessions/{}/profile", encode_uri_component(&cid));
    let profile_opts = ApiCallOptions {
        timeout_ms: None,
        try_all: false,
        instance: Some(&st.pinned),
    };
    let mut profile_body = Map::new();
    profile_body.insert("agent_config".into(), Value::Object(full_agent_config));
    match api_call(
        paths,
        "POST",
        &profile_path,
        Some(&Value::Object(profile_body)),
        &profile_opts,
        now_ms(),
    ) {
        Ok(prof_res) => {
            let mismatch_eff = st.source_thinking_effort.as_deref().and_then(|eff| {
                prof_res
                    .get("agent")
                    .and_then(|a| a.get("thinking"))
                    .and_then(Value::as_str)
                    .filter(|got| *got != eff)
                    .map(|got| (got.to_string(), eff.to_string()))
            });
            if let Some((got, eff)) = mismatch_eff {
                let mut retry_config = Map::new();
                retry_config.insert("model".into(), Value::String(st.model.clone()));
                retry_config.insert("thinking".into(), Value::String(eff.clone()));
                let mut retry_body = Map::new();
                retry_body.insert("agent_config".into(), Value::Object(retry_config));
                match api_call(
                    paths,
                    "POST",
                    &profile_path,
                    Some(&Value::Object(retry_body)),
                    &profile_opts,
                    now_ms(),
                ) {
                    Ok(retry_res) => {
                        let confirmed = retry_res
                            .get("agent")
                            .and_then(|a| a.get("thinking"))
                            .and_then(Value::as_str)
                            == Some(eff.as_str());
                        if confirmed {
                            st.warnings.push(format!(
                                "思考强度首次回执为 {got}，已自动补写为目标值 {eff}。"
                            ));
                        } else {
                            st.warnings.push(format!(
                                "思考强度首次回执为 {got}，已尝试补写为目标值 {eff}，但未从回执确认生效，请在新窗口手动核对思考强度。"
                            ));
                        }
                    }
                    Err(retry_err) => {
                        st.warnings.push(format!(
                            "思考强度回执为 {got}（期望 {eff}），自动补写失败（{}），请在新窗口手动核对思考强度。",
                            retry_err.message()
                        ));
                    }
                }
            }
        }
        Err(err) => {
            let schema_mismatch = matches!(err.http_status(), Some(400) | Some(422))
                || is_strict_number(err.api_code(), 400.0)
                || is_strict_number(err.api_code(), 422.0)
                || is_schema_mismatch_message(err.message());
            if !schema_mismatch {
                return Err((stage, err));
            }
            let mut minimal_config = Map::new();
            minimal_config.insert("model".into(), Value::String(st.model.clone()));
            let mut minimal_body = Map::new();
            minimal_body.insert("agent_config".into(), Value::Object(minimal_config));
            api_call(
                paths,
                "POST",
                &profile_path,
                Some(&Value::Object(minimal_body)),
                &profile_opts,
                now_ms(),
            )
            .map_err(|err| (stage, err))?;
            st.warnings.push(
                "完整 agent_config 被服务拒绝，已仅继承 model；权限模式等其他配置未确认继承。"
                    .to_string(),
            );
            if let Some(eff) = &st.source_thinking_effort {
                st.warnings.push(format!(
                    "宿主 profile 接口拒绝了含 thinking 的完整配置，已回退仅 model 保底完成交班；源思考强度 {eff} 未自动写入，请在新窗口手动设为 {eff}。"
                ));
            }
        }
    }

    stage = "prompt";
    let targeted_prompt = format!(
        "{}\n\n【本次交接投递凭证】\n目标会话ID（即本窗口 session_id）：{}\n交接ID：{}\n本窗口必须沿用上方目标ID；如需查询，优先使用本窗口 session_id，避免同项目多窗口歧义。",
        st.handoff_prompt,
        cid,
        st.handoff_id.as_deref().unwrap_or("未分配")
    );
    let mut content_item = Map::new();
    content_item.insert("type".into(), Value::String("text".to_string()));
    content_item.insert("text".into(), Value::String(targeted_prompt.clone()));
    let mut prompt_body = Map::new();
    prompt_body.insert(
        "content".into(),
        Value::Array(vec![Value::Object(content_item)]),
    );
    prompt_body.insert("model".into(), Value::String(st.model.clone()));
    let prompts_path = format!("/api/v1/sessions/{}/prompts", encode_uri_component(&cid));
    let prompt_opts = ApiCallOptions {
        timeout_ms: None,
        try_all: false,
        instance: Some(&st.pinned),
    };
    let mut pr: Option<Value> = None;
    let mut recovered = false;
    let mut recovered_status: Value = Value::Null;
    let mut prompt_err: Option<ApiError> = match api_call(
        paths,
        "POST",
        &prompts_path,
        Some(&Value::Object(prompt_body)),
        &prompt_opts,
        now_ms(),
    ) {
        Ok(value) => {
            if value.is_null() {
                Some(ApiError::new(
                    "prompts 返回空 2xx，没有接力包已接受的明确证据。",
                ))
            } else {
                pr = Some(value);
                None
            }
        }
        Err(err) => Some(err),
    };
    if let Some(err) = prompt_err.take() {
        let explicit = matches!(err.http_status(), Some(s) if s != 0) || err.api_code().is_some();
        if explicit {
            return Err((stage, err));
        }
        let info_opts = FetchSessionInfoOptions {
            try_all: false,
            instance: Some(&st.pinned),
            timeout_ms: None,
        };
        let mut accepted = false;
        if let Ok(st_info) = fetch_session_info(paths, &cid, &info_opts, now_ms()) {
            let status_val = st_info.get("status").cloned().unwrap_or(Value::Null);
            let last_val: Value = match st_info.get("last_prompt").filter(|v| js_truthy(v)) {
                Some(v) => v.clone(),
                None => st_info.get("lastPrompt").cloned().unwrap_or(Value::Null),
            };
            let last_text: String = match &last_val {
                Value::String(s) => s.clone(),
                other if js_truthy(other) => serde_json::to_string(other).unwrap_or_default(),
                _ => String::new(),
            };
            let exact_prompt = st
                .handoff_id
                .as_deref()
                .is_some_and(|hid| last_text.contains(hid));
            let status_is = |expected: &str| status_val.as_str() == Some(expected);
            if status_is("running") || status_is("queued") || exact_prompt {
                let status_log = if js_truthy(&status_val) {
                    js_string(&status_val)
                } else {
                    "exact handoff".to_string()
                };
                log(
                    paths,
                    &format!(
                        "launchKimiSession prompt accepted after lost response: {} {}",
                        cid, status_log
                    ),
                );
                recovered_status = if js_truthy(&status_val) {
                    status_val.clone()
                } else {
                    Value::String("running".to_string())
                };
                recovered = true;
                accepted = true;
            }
        }
        if !accepted {
            return Err((stage, err));
        }
    }
    let status_value = if recovered {
        recovered_status.clone()
    } else {
        pr.as_ref()
            .and_then(|v| v.get("status"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    if matches!(status_value.as_str(), Some("failed") | Some("error")) {
        let json_text = if recovered {
            format!(
                "{{\"status\":{},\"recovered\":true}}",
                serde_json::to_string(&recovered_status).unwrap_or_else(|_| "null".to_string())
            )
        } else {
            pr.as_ref()
                .and_then(|v| serde_json::to_string(v).ok())
                .unwrap_or_else(|| "undefined".to_string())
        };
        return Err((
            stage,
            ApiError::new(format!(
                "prompts 返回失败状态：{}",
                slice_utf16(&json_text, 160)
            )),
        ));
    }
    log(
        paths,
        &format!(
            "launchKimiSession ok: {} {} model= {} cwd= {} | {} | recovered= {}",
            cid, st.title, st.model, st.cwd, st.ws_note, recovered
        ),
    );
    Ok(targeted_prompt)
}

fn number_in_known_create_refusal_codes(value: Option<&Value>) -> bool {
    let n = match value {
        Some(v) => js_number(v),
        None => f64::NAN,
    };
    [400.0, 40001.0, 40409.0, 40410.0].contains(&n)
}

/// `launchKimiSession({sessionId, cwd, handoffPrompt, sessionInfo, instance, onCreated,
/// goalTitle, handoffId, preflight})` (lib.mjs:1634-1804).
pub fn launch_kimi_session(
    paths: &Paths,
    opts: &LaunchOptions<'_>,
    mut on_created: Option<&mut CreatedCallback<'_>>,
) -> Result<LaunchResult> {
    let cfg = load_config(paths)?;
    let prepared_owned: PreflightResult;
    let prepared: &PreflightResult = match opts.preflight {
        Some(preflight) => preflight,
        None => {
            prepared_owned = preflight_kimi_session(
                paths,
                &PreflightOptions {
                    session_id: opts.session_id,
                    session_info: opts.session_info,
                    instance: opts.instance,
                    session_state: None,
                },
            );
            &prepared_owned
        }
    };
    if !prepared.ok {
        return Ok(LaunchResult::preflight_failure(prepared));
    }
    let Some(pinned) = prepared.instance.clone() else {
        return Err(Error::new("api 预检结果缺少 instance"));
    };
    let Some(info) = prepared.session_info.clone() else {
        return Err(Error::new("api 预检结果缺少 sessionInfo"));
    };
    if !info.is_object() {
        return Err(Error::new(
            "api 预检 sessionInfo 非 JSON object，拒绝继续建会话".to_string(),
        ));
    }
    let Some(model) = prepared.model.clone() else {
        return Err(Error::new("api 预检结果缺少 model"));
    };

    let old_title_raw = info
        .get("title")
        .filter(|v| js_truthy(v))
        .map(js_string)
        .unwrap_or_default();
    let title = relay_session_title(&old_title_raw, opts.goal_title, opts.cwd);
    let mut source_thinking_effort =
        read_latest_session_thinking_effort(paths, opts.session_id).map(|r| r.effort);
    if source_thinking_effort.is_none()
        && let Some(raw) = info
            .get("agent_config")
            .and_then(|c| c.get("thinking"))
            .and_then(Value::as_str)
    {
        let trimmed = js_trim(raw);
        if THINKING_EFFORT_LEVELS.contains(&trimmed) {
            source_thinking_effort = Some(trimmed.to_string());
        }
    }
    let mut init_warnings = prepared.warnings.clone();
    if let Some(eff) = &source_thinking_effort {
        log(
            paths,
            &format!("launchKimiSession source thinkingEffort={eff}"),
        );
    } else {
        init_warnings.push(
            "未能从来源会话读取到明确的思考强度（thinkingEffort）证据，新窗口将使用模型/全局默认思考强度，请在新窗口核对。"
                .to_string(),
        );
    }
    let mut st = LaunchState {
        warnings: init_warnings,
        workspace_id: info
            .get("workspace_id")
            .filter(|v| js_truthy(v))
            .cloned()
            .unwrap_or(Value::Null),
        ws_note: String::new(),
        cwd_candidates: Vec::new(),
        cwd_index: 0,
        created_ws: Value::Null,
        model,
        source_thinking_effort,
        info,
        pinned,
        title,
        cwd: opts.cwd.to_string(),
        handoff_prompt: opts.handoff_prompt.to_string(),
        handoff_id: opts
            .handoff_id
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };
    st.ws_note = if js_truthy(&st.workspace_id) {
        "沿用旧会话 workspace".to_string()
    } else {
        "旧会话无 workspace，交服务端按 cwd 派生".to_string()
    };
    if js_truthy(&st.workspace_id) {
        let call_opts = ApiCallOptions {
            timeout_ms: None,
            try_all: false,
            instance: Some(&st.pinned),
        };
        if let Ok(list) = api_call(
            paths,
            "GET",
            "/api/v1/workspaces",
            None,
            &call_opts,
            now_ms(),
        ) {
            let ids: Option<Vec<Option<Value>>> = match &list {
                Value::Object(map) => match map.get("items") {
                    Some(v) if js_truthy(v) => v
                        .as_array()
                        .map(|arr| arr.iter().map(|w| w.get("id").cloned()).collect()),
                    _ => Some(Vec::new()),
                },
                _ => Some(Vec::new()),
            };
            if let Some(ids) = ids {
                let found = ids.iter().any(|id| id.as_ref() == Some(&st.workspace_id));
                if !found {
                    st.ws_note = format!(
                        "旧 workspace {} 已不存在，改由服务端按 cwd 派生",
                        js_string(&st.workspace_id)
                    );
                    st.workspace_id = Value::Null;
                }
            }
        }
    }

    let native_cwd = resolve_path(opts.cwd).to_string_lossy().to_string();
    let forward_cwd = normalize_cwd_for_api(opts.cwd);
    st.cwd_candidates = if forward_cwd == native_cwd {
        vec![native_cwd]
    } else {
        vec![native_cwd, forward_cwd]
    };
    let attempts: usize =
        cfg.api_attempts.clamp(1, 5) as usize + st.cwd_candidates.len().saturating_sub(1);
    let mut current_id: Option<String> = None;
    let mut last_err: Option<ApiError> = None;
    let mut last_stage: &'static str = "preflight";
    let mut attempted: usize = 0;

    for attempt in 1..=attempts {
        attempted = attempt;
        match launch_attempt(paths, &mut st, &mut current_id, &mut on_created) {
            Ok(final_prompt) => {
                let session_id = current_id.clone().unwrap_or_default();
                let workspace_out = if js_truthy(&st.created_ws) {
                    st.created_ws.clone()
                } else {
                    st.workspace_id.clone()
                };
                return Ok(LaunchResult {
                    ok: true,
                    error: None,
                    partial_session_id: None,
                    outcome: None,
                    warnings: st.warnings.clone(),
                    session_id: Some(session_id),
                    title: Some(st.title.clone()),
                    workspace_id: workspace_out,
                    ws_note: Some(st.ws_note.clone()),
                    attempts: Some(attempt),
                    model: Some(st.model.clone()),
                    model_source: prepared.model_source.clone(),
                    handoff_id: opts.handoff_id.map(str::to_string),
                    final_prompt: Some(final_prompt),
                    preflight_failure: false,
                });
            }
            Err((stage, err)) => {
                log(
                    paths,
                    &format!(
                        "launchKimiSession 第 {attempt}/{attempts} 次失败（{stage}）： {}",
                        err.message()
                    ),
                );
                let api_code_null = err.api_code().is_none();
                last_err = Some(err.clone());
                last_stage = stage;
                if (stage == "create" && api_code_null) || stage == "prompt" || stage == "register"
                {
                    break;
                }
                let message = err.message().to_string();
                let cwd_mismatch = current_id.is_none()
                    && (is_strict_number(err.api_code(), 40001.0)
                        || line_matches_between(
                            &message,
                            "metadata.cwd",
                            "must equal workspace root",
                        ));
                let mut retryable = false;
                if cwd_mismatch && st.cwd_index + 1 < st.cwd_candidates.len() {
                    st.cwd_index += 1;
                    st.created_ws = Value::Null;
                    let next_cwd = st.cwd_candidates[st.cwd_index].clone();
                    st.ws_note = format!(
                        "cwd 格式不被本地服务接受，回退为 {}",
                        if next_cwd.contains('\\') {
                            "原生反斜杠"
                        } else {
                            "正斜杠"
                        }
                    );
                    retryable = true;
                } else if current_id.is_none()
                    && is_strict_number(err.api_code(), 40409.0)
                    && js_truthy(&st.workspace_id)
                {
                    st.ws_note = "40409：workspace 派生失败，去掉 workspace_id 后重试".to_string();
                    st.workspace_id = Value::Null;
                    retryable = true;
                } else if current_id.is_none()
                    && js_truthy(&st.workspace_id)
                    && (is_strict_number(err.api_code(), 40410.0)
                        || line_matches_between(&message, "workspace ", " does not exist"))
                {
                    st.ws_note = format!(
                        "workspace {} 无效，改由服务端按 cwd 派生",
                        js_string(&st.workspace_id)
                    );
                    st.workspace_id = Value::Null;
                    retryable = true;
                } else if stage == "profile" && current_id.is_some() {
                    retryable = true;
                }
                if !retryable {
                    break;
                }
                if attempt < attempts {
                    std::thread::sleep(Duration::from_millis(opts.retry_delay_ms));
                }
            }
        }
    }

    let current_is_some = current_id.is_some();
    let explicit_create_rejection = !current_is_some
        && last_stage == "create"
        && last_err.as_ref().is_some_and(|err| {
            matches!(err.http_status(), Some(s) if (400..500).contains(&s))
                || (err.http_status().is_none()
                    && number_in_known_create_refusal_codes(err.api_code()))
        });
    let outcome = if current_is_some {
        "needs_recovery"
    } else if explicit_create_rejection {
        "not_created"
    } else {
        "unknown"
    };
    let last_message = match &last_err {
        Some(err) => err.message().to_string(),
        None => "null".to_string(),
    };
    Ok(LaunchResult {
        ok: false,
        error: Some(format!(
            "接力启动在第 {attempted} 次尝试后停止（fail-closed）：{last_message}"
        )),
        partial_session_id: current_id,
        outcome: Some(outcome.to_string()),
        warnings: st.warnings,
        session_id: None,
        title: None,
        workspace_id: Value::Null,
        ws_note: None,
        attempts: None,
        model: None,
        model_source: None,
        handoff_id: None,
        final_prompt: None,
        preflight_failure: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encode_uri_component_matches_js() {
        assert_eq!(
            encode_uri_component("session_relay_test"),
            "session_relay_test"
        );
        assert_eq!(encode_uri_component("a b/c?d=1&e"), "a%20b%2Fc%3Fd%3D1%26e");
        assert_eq!(encode_uri_component("-_.!~*'()"), "-_.!~*'()");
        assert_eq!(encode_uri_component("会话"), "%E4%BC%9A%E8%AF%9D");
    }

    #[test]
    fn relay_title_rules() {
        assert_eq!(
            relay_session_title("测试会话", None, "/p"),
            "测试会话（接力 1）"
        );
        assert_eq!(
            relay_session_title("测试会话（接力 3）", None, "/p"),
            "测试会话（接力 4）"
        );
        assert_eq!(
            relay_session_title("测试会话（接力 3）", Some(&json!("别的目标")), "/p"),
            "别的目标（接力 1）"
        );
        assert_eq!(
            relay_session_title("测试会话（接力 3）", Some(&json!("测试会话")), "/p"),
            "测试会话（接力 4）"
        );
        let long = "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七八九"; // 40 chars
        let t = relay_session_title(long, None, "/p");
        assert_eq!(t, format!("{}…（接力 1）", slice_utf16(long, 36)));
        let base = node_basename("/tmp/proj-dir/");
        assert_eq!(base, "proj-dir");
        assert_eq!(
            relay_session_title("", None, "/tmp/proj-dir/sub"),
            "sub（接力 1）"
        );
        assert_eq!(
            relay_session_title("", None, "/tmp/proj-dir/"),
            "proj-dir（接力 1）"
        );
        assert_eq!(relay_session_title("", None, "/"), "未命名项目（接力 1）");
    }

    #[test]
    fn js_regex_helpers_match_numbers_and_messages() {
        assert!(is_strict_number(Some(&json!(404)), 404.0));
        assert!(!is_strict_number(Some(&json!("404")), 404.0));
        assert!(!is_strict_number(Some(&json!(null)), 0.0));
        assert!(is_js_zero(&json!(0)));
        assert!(!is_js_zero(&json!("0")));
        assert!(is_schema_mismatch_message("Unknown FIELD in body"));
        assert!(is_schema_mismatch_message("不支持该配置"));
        assert!(!is_schema_mismatch_message("internal error"));
        assert!(line_matches_between(
            "metadata.cwd must equal workspace root",
            "metadata.cwd",
            "must equal workspace root"
        ));
        assert!(!line_matches_between(
            "metadata.cwd\nmust equal workspace root",
            "metadata.cwd",
            "must equal workspace root"
        ));
        assert!(line_matches_between(
            "error: workspace abc does not exist",
            "workspace ",
            " does not exist"
        ));
        assert!(!line_matches_between(
            "workspace does not exist",
            "workspace ",
            " does not exist"
        ));
        assert!(number_in_known_create_refusal_codes(Some(&json!("40409"))));
        assert!(number_in_known_create_refusal_codes(Some(&json!(400))));
        assert!(!number_in_known_create_refusal_codes(Some(&json!(500))));
        assert!(!number_in_known_create_refusal_codes(None));
    }
}
