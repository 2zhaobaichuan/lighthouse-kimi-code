#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lh_core::api::ServerInstance;
use lh_core::state::empty_alerts_map;
use lh_core::{Paths, State, load_state};
use serde_json::{Value, json};

pub const SWITCH_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";
pub const ADOPT_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__adopt_handoff";

pub const CONFIG_TOML: &str = "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n";

pub const ARCHIVE_TEXT: &str = "# 测试项目档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill（测试用）\n- MCP: test-mcp（测试用）\n\n## 八 用户长期指令与阶段目标\n- 第一阶段：完成 A 后暂停，等用户确认\n- 交付节奏：每卷写完暂停\n- 禁止事项：不要擅自改设定\n\n## 四 进度快照\n### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C\n";

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn next_tag() -> String {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{stamp}-{n}", std::process::id())
}

pub fn write_text(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    std::fs::write(path, content).expect("write file");
}

pub fn write_json(path: &Path, value: &Value) {
    write_text(path, &serde_json::to_string_pretty(value).expect("json"));
}

pub struct TempHome {
    path: PathBuf,
}

impl TempHome {
    pub fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("lh-l06-{tag}-{}", next_tag()));
        std::fs::create_dir_all(path.join("lighthouse")).expect("create home");
        std::fs::create_dir_all(path.join("sessions").join("wd_test")).expect("create sessions");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn paths(&self) -> Paths {
        Paths::new(&self.path)
    }

    pub fn s(&self) -> String {
        self.path.to_string_lossy().to_string()
    }

    pub fn write_config(&self, value: &Value) {
        write_json(&self.path.join("lighthouse").join("config.json"), value);
    }

    pub fn config_path(&self) -> PathBuf {
        self.path.join("lighthouse").join("config.json")
    }

    pub fn state_path(&self) -> PathBuf {
        self.path.join("lighthouse").join("state.json")
    }

    pub fn state(&self) -> State {
        load_state(&self.paths()).expect("load state")
    }

    pub fn read_state_json(&self) -> Value {
        let text = std::fs::read_to_string(self.state_path()).expect("read state.json");
        serde_json::from_str(&text).expect("parse state.json")
    }

    pub fn write_state_json(&self, value: &Value) {
        write_json(&self.state_path(), value);
    }

    pub fn update_state_json<F: FnOnce(&mut Value)>(&self, f: F) {
        let mut value = if self.state_path().exists() {
            self.read_state_json()
        } else {
            json!({"version": 3, "current": null, "sessions": {}, "goals": {}, "handoffs": []})
        };
        f(&mut value);
        self.write_state_json(&value);
    }

    pub fn write_token(&self, token: &str) {
        write_text(&self.path.join("server.token"), token);
    }

    pub fn add_instance(&self, name: &str, port: u16, heartbeat_at: i64) {
        write_json(
            &self.path.join("server").join("instances").join(name),
            &json!({
                "host": "127.0.0.1",
                "port": port,
                "heartbeat_at": heartbeat_at,
                "server_id": format!("fake-{name}"),
            }),
        );
    }

    pub fn monitor_log(&self) -> String {
        std::fs::read_to_string(self.path.join("lighthouse").join("monitor.log"))
            .unwrap_or_default()
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub struct L06Fixture {
    pub home: TempHome,
    pub project: String,
}

impl L06Fixture {
    pub fn new(tag: &str) -> Self {
        let home = TempHome::new(tag);
        let root = home.path().to_path_buf();
        let project = root.join("project").to_string_lossy().to_string();
        write_text(&root.join("config.toml"), CONFIG_TOML);
        write_text(
            &root.join("skills").join("test-skill").join("SKILL.md"),
            "# test skill\n",
        );
        write_json(
            &root.join("mcp.json"),
            &json!({"mcpServers": {"test-mcp": {"command": "x"}, "lighthouse-assistant": {"command": "node"}}}),
        );
        home.write_config(&json!({"launch": "none"}));
        std::fs::create_dir_all(Path::new(&project).join(".lighthouse")).expect("project meta");
        write_text(&Path::new(&project).join(".lighthouse").join("enabled"), "");
        write_text(
            &Path::new(&project).join(lh_core::ARCHIVE_FILENAME),
            ARCHIVE_TEXT,
        );
        Self { home, project }
    }

    pub fn paths(&self) -> Paths {
        self.home.paths()
    }

    pub fn relay_dir(&self) -> PathBuf {
        Path::new(&self.project).join(".lighthouse").join("relay")
    }

    pub fn consume_path(&self) -> PathBuf {
        Path::new(&self.project).join(lh_core::HANDOFF_FILENAME)
    }

    pub fn enable_api(&self, api_attempts: i64) {
        self.home.write_config(&json!({
            "launch": "api",
            "api_attempts": api_attempts,
        }));
        self.home.write_token("test-token");
    }
}

pub fn default_goal_id(session_id: &str) -> String {
    format!("goal_{session_id}")
}

pub fn default_archive(root: &str, goal_id: &str) -> String {
    lh_core::default_goal_archive(root, goal_id)
        .expect("default goal archive")
        .to_string_lossy()
        .to_string()
}

pub fn archive_path_in(root: &str) -> String {
    lh_core::join_node_path(Path::new(root), &[lh_core::ARCHIVE_FILENAME])
        .to_string_lossy()
        .to_string()
}

pub fn mk_session(home: &TempHome, id: &str, cwd: &str, tokens: Option<i64>) -> PathBuf {
    let now = now_ms();
    let root = home.path().join("sessions").join("wd_test").join(id);
    let main = root.join("agents").join("main");
    std::fs::create_dir_all(&main).expect("create session dir");
    let mut wire = String::new();
    wire.push_str(&json!({"type": "llm.request", "modelAlias": "test/model"}).to_string());
    wire.push('\n');
    if let Some(tokens) = tokens {
        wire.push_str(
            &json!({"type": "token_counting.measured", "tokens": tokens, "time": now}).to_string(),
        );
        wire.push('\n');
    }
    std::fs::write(main.join("wire.jsonl"), wire).expect("write wire");
    std::fs::write(
        root.join("state.json"),
        json!({"id": id, "cwd": cwd, "createdAt": now, "updatedAt": now}).to_string(),
    )
    .expect("write session state");
    main.join("wire.jsonl")
}

pub fn overwrite_main_wire(home: &TempHome, session_id: &str, content: &str) {
    let path = home
        .path()
        .join("sessions")
        .join("wd_test")
        .join(session_id)
        .join("agents")
        .join("main")
        .join("wire.jsonl");
    write_text(&path, content);
}

pub fn append_main_wire(home: &TempHome, session_id: &str, line: &Value) {
    let path = home
        .path()
        .join("sessions")
        .join("wd_test")
        .join(session_id)
        .join("agents")
        .join("main")
        .join("wire.jsonl");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    text.push_str(&line.to_string());
    text.push('\n');
    write_text(&path, &text);
}

fn user_prompt_turn_line(
    input: Vec<Value>,
    origin: Value,
    prompt_id: String,
    turn_id: i64,
) -> Value {
    json!({
        "type": "turn.prompt",
        "agentId": "main",
        "time": now_ms(),
        "origin": origin,
        "input": input,
        "promptId": prompt_id,
        "turnId": turn_id,
        "trigger": "normal",
    })
}

/// Appends a real-host-shaped user `turn.prompt` record to main wire for quote-verification
/// fixtures: `origin` is `{"kind":"user","clientMetadata":[{"display_text": text}]}` (NO top-level
/// `origin.display_text`), `input` is `[{"type":"text","text": text}]`.
pub fn append_user_prompt(home: &TempHome, session_id: &str, text: &str) {
    append_user_turn_with_optional_hook(home, session_id, None, text);
}

/// Appends a `turn.prompt` whose first `input` block is a hook injection
/// (`{"type":"text","text":hook_text,"meta":{"source":"user prompt submit hook"}}`), second block is
/// `{"type":"text","text":user_text}`, and `origin` is `{"kind":"user"}` (no `clientMetadata` or
/// `display_text`, so `extract_real_user_text` exercises the `input` fallback and skips hook blocks).
/// For `<hook_result>` prefix skipping pass a `hook_text` starting with `<hook_result`.
pub fn append_hook_injected_prompt(
    home: &TempHome,
    session_id: &str,
    hook_text: &str,
    user_text: &str,
) {
    append_user_turn_with_optional_hook(home, session_id, Some(hook_text), user_text);
}

fn append_user_turn_with_optional_hook(
    home: &TempHome,
    session_id: &str,
    hook_text: Option<&str>,
    text: &str,
) {
    let tag = next_tag();
    let turn_id = now_ms();
    let (mut input, origin) = match hook_text {
        Some(h) => (
            vec![json!({
                "type": "text",
                "text": h,
                "meta": {"contentType": "text/xml", "source": "user prompt submit hook"}
            })],
            json!({"kind": "user"}),
        ),
        None => (
            Vec::new(),
            json!({"kind": "user", "clientMetadata": [{"display_text": text}]}),
        ),
    };
    input.push(json!({"type": "text", "text": text}));
    let line = user_prompt_turn_line(input, origin, format!("msg_fixture_{tag}"), turn_id);
    append_main_wire(home, session_id, &line);
}

pub fn sess_entry(now: i64) -> Value {
    json!({
        "cwd": null,
        "cwd_source": null,
        "cwd_hint": "C:\\Program Files\\Kimi Code",
        "first_seen": now,
        "last_seen": now,
        "status": "active",
        "alerts": Value::Object(empty_alerts_map()),
        "measure": null,
        "id_announced": false,
        "skip_until": 0,
        "skip_reason": null,
        "subagents": {},
    })
}

/// Inserts an active session entry plus its default goal record and makes it `current`
/// (equivalent to the fixture state after a `user-prompt-submit` hook).
pub fn add_registered_session(home: &TempHome, session_id: &str, cwd: &str) {
    let now = now_ms();
    let root = lh_core::find_project_root(cwd)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| cwd.to_string());
    let gid = default_goal_id(session_id);
    let archive = default_archive(&root, &gid);
    home.update_state_json(|state| {
        let mut entry = sess_entry(now);
        {
            let obj = entry.as_object_mut().expect("entry");
            obj.insert("cwd".into(), json!(cwd));
            obj.insert("cwd_source".into(), json!("disk"));
            obj.insert("goal_id".into(), json!(gid));
            obj.insert("goal_title".into(), Value::Null);
            obj.insert("goal_objective".into(), Value::Null);
            obj.insert("goal_archive".into(), json!(archive));
        }
        state["sessions"][session_id] = entry;
        state["goals"][&gid] = json!({
            "id": gid,
            "project_root": root,
            "title": null,
            "objective": null,
            "archive_path": archive,
            "created_at": now,
            "updated_at": now,
            "last_session_id": session_id,
            "status": "active",
        });
        state["current"] = json!(session_id);
    });
}

pub fn append_tool_call(home: &TempHome, session_id: &str, name: &str, args: &Value, agent: &str) {
    let path = home
        .path()
        .join("sessions")
        .join("wd_test")
        .join(session_id)
        .join("agents")
        .join(agent)
        .join("wire.jsonl");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create agent dir");
    }
    let record = json!({
        "type": "context.append_loop_event",
        "agentId": agent,
        "event": {
            "type": "tool.call",
            "uuid": format!("u-{}", next_tag()),
            "turnId": "0",
            "step": 1,
            "toolCallId": format!("t-{}", next_tag()),
            "name": name,
            "args": args,
        },
        "time": now_ms(),
    });
    let mut handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("open wire");
    handle
        .write_all(record.to_string().as_bytes())
        .expect("append record");
    handle.write_all(b"\n").expect("append newline");
}

pub fn record_switch_call(home: &TempHome, session_id: &str, args: &Value) {
    append_tool_call(home, session_id, SWITCH_TOOL, args, "main");
}

pub fn record_adopt_call(home: &TempHome, session_id: &str, args: &Value) {
    append_tool_call(home, session_id, ADOPT_TOOL, args, "main");
}

pub fn api_args(session: &str, marker: &str) -> Value {
    json!({
        "session_id": session,
        "handoff_prompt": marker,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    })
}

pub fn with_extra(mut args: Value, extra: Value) -> Value {
    let obj = args.as_object_mut().expect("args object");
    for (k, v) in extra.as_object().expect("extra object") {
        obj.insert(k.clone(), v.clone());
    }
    args
}

pub fn err_text(result: lh_core::Result<Value>) -> String {
    match result {
        Ok(v) => panic!("expected error, got {v}"),
        Err(err) => err.message().to_string(),
    }
}

pub fn wait_until<F: Fn(&State) -> bool>(
    paths: &Paths,
    timeout_ms: u64,
    label: &str,
    predicate: F,
) {
    let start = Instant::now();
    loop {
        let state = load_state(paths).expect("load state while waiting");
        if predicate(&state) {
            return;
        }
        if start.elapsed().as_millis() > timeout_ms as u128 {
            panic!("timeout waiting for {label}");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn find_handoff<'a>(
    state: &'a State,
    needle_key: &str,
    needle: &str,
) -> Option<&'a lh_core::Handoff> {
    state.handoffs.iter().find(|h| {
        h.get(needle_key)
            .and_then(Value::as_str)
            .is_some_and(|v| v == needle)
    })
}

// ---------- fake HTTP server ----------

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
    Json {
        status: u16,
        body: Value,
    },
    Empty {
        status: u16,
    },
    Raw {
        bytes: Vec<u8>,
        hold_ms: u64,
    },
    DelayedJson {
        delay_ms: u64,
        status: u16,
        body: Value,
    },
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
        FakeResponse::DelayedJson {
            delay_ms,
            status,
            body,
        } => {
            thread::sleep(Duration::from_millis(delay_ms));
            respond(stream, FakeResponse::Json { status, body });
        }
        FakeResponse::Raw { bytes, hold_ms } => {
            write_all_ignore(stream, &bytes);
            if hold_ms > 0 {
                thread::sleep(Duration::from_millis(hold_ms));
            }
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

/// Manual `ServerInstance` for unit-level `api_http`/`api_call` tests.
pub fn instance_at(port: u16, host: &str) -> ServerInstance {
    ServerInstance {
        host: host.to_string(),
        port,
        heartbeat_at: now_ms() as f64,
        server_id: Value::String("manual".to_string()),
    }
}

// ---------- selftest §18 fake server replica ----------

#[derive(Default)]
pub struct Section18State {
    pub mode: String,
    pub mode_source: String,
    pub created_count: usize,
    pub profile_bodies: Vec<Option<Value>>,
}

pub fn start_section18_server(
    paths: &Paths,
    project: &str,
) -> (FakeServer, Arc<Mutex<Section18State>>) {
    let state = Arc::new(Mutex::new(Section18State::default()));
    let st = Arc::clone(&state);
    let paths = paths.clone();
    let project = project.to_string();
    let server = FakeServer::start(move |req| section18_handler(req, &paths, &project, &st));
    (server, state)
}

fn reload_state(paths: &Paths) -> State {
    load_state(paths).unwrap_or_else(|_| State::empty())
}

fn poll_until<F: Fn(&State) -> bool>(paths: &Paths, max_wait_ms: u64, predicate: F) -> bool {
    let started = Instant::now();
    loop {
        let state = reload_state(paths);
        if predicate(&state) {
            return true;
        }
        if started.elapsed().as_millis() > max_wait_ms as u128 {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn section18_handler(
    req: FakeRequest,
    paths: &Paths,
    project: &str,
    shared: &Arc<Mutex<Section18State>>,
) -> FakeResponse {
    let mode = shared.lock().unwrap().mode.clone();
    let mode_source = shared.lock().unwrap().mode_source.clone();
    let parsed = req.json();
    if req.method == "GET" && req.path == "/api/v1/workspaces" {
        return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
    }
    if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
        let id = decode_uri_component(req.path.rsplit('/').next().unwrap_or(""));
        let has_config = id == "session_api_create_reject";
        let agent_config = if has_config {
            json!({"model": "test/model", "permission_mode": "auto"})
        } else {
            Value::Null
        };
        return FakeResponse::ok_data(json!({
            "id": id,
            "title": "嵌套项目事故回归",
            "agent_config": agent_config,
            "workspace_id": "ws_good",
            "cwd": project,
            "status": "idle",
            "last_prompt": "",
        }));
    }
    if req.method == "POST" && req.path == "/api/v1/sessions" {
        let created_count = {
            let mut guard = shared.lock().unwrap();
            guard.created_count += 1;
            guard.created_count
        };
        let title = parsed
            .as_ref()
            .and_then(|v| v.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if mode == "drop-create" {
            return FakeResponse::Destroy;
        }
        if mode == "double-fail" && title.contains("H1双失败") {
            let ok = poll_until(paths, 8000, |s| {
                s.handoffs.iter().any(|h| {
                    h.get("goal_id").and_then(Value::as_str) == Some("goal_H2_double_failure")
                        && h.get("status").and_then(Value::as_str) == Some("launching")
                })
            });
            return if ok {
                FakeResponse::status_json(400, json!({"code": 400, "msg": "H1 fails first"}))
            } else {
                FakeResponse::status_json(500, json!({"error": "H2 never reached launching"}))
            };
        }
        if mode == "double-fail" && title.contains("H2双失败") {
            let ok = poll_until(paths, 8000, |s| {
                s.handoffs.iter().any(|h| {
                    h.get("goal_id").and_then(Value::as_str) == Some("goal_H1_double_failure")
                        && h.get("status").and_then(Value::as_str) == Some("failed")
                })
            });
            return if ok {
                FakeResponse::status_json(400, json!({"code": 400, "msg": "H2 fails second"}))
            } else {
                FakeResponse::status_json(500, json!({"error": "H1 never failed"}))
            };
        }
        if mode == "cross-handoff" && title.contains("H1慢失败") {
            let started = Instant::now();
            loop {
                let state = reload_state(paths);
                let h2_launched = state.handoffs.iter().any(|h| {
                    h.get("goal_id").and_then(Value::as_str) == Some("goal_H2_success")
                        && h.get("status").and_then(Value::as_str) == Some("launched")
                        && h.get("to")
                            .is_some_and(|v| !v.is_null() && v != &Value::String(String::new()))
                });
                if h2_launched {
                    return FakeResponse::status_json(
                        400,
                        json!({"code": 400, "msg": "H1 delayed rejection after H2 success"}),
                    );
                }
                if started.elapsed().as_millis() > 8000 {
                    return FakeResponse::status_json(500, json!({"error": "H2 did not complete"}));
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        if mode == "create-reject-delete-audit" {
            let relay_dir = Path::new(project).join(".lighthouse").join("relay");
            if let Ok(entries) = std::fs::read_dir(&relay_dir) {
                for entry in entries.flatten() {
                    let file = entry.path();
                    let text = std::fs::read_to_string(&file).unwrap_or_default();
                    if text.contains("审计删除仍回滚") {
                        let _ = std::fs::remove_file(&file);
                    }
                }
            }
        }
        if mode == "create-reject-revive" {
            let _ = lh_core::update_state_try(
                paths,
                &lh_core::UpdateOptions {
                    timeout_ms: None,
                    required: true,
                },
                |s| -> lh_core::Result<()> {
                    lh_core::register_session(
                        s,
                        paths,
                        &mode_source,
                        None,
                        "user-prompt-submit",
                        "disk",
                        now_ms(),
                    )
                },
            );
        }
        if mode == "create-reject-concurrent" {
            let _ = lh_core::update_state_try(
                paths,
                &lh_core::UpdateOptions {
                    timeout_ms: None,
                    required: true,
                },
                |s| -> lh_core::Result<()> {
                    if let Some(goal_id) = s
                        .sessions
                        .get(&mode_source)
                        .and_then(|sess| sess.get_extra("goal_id"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        && let Some(goal) = s.goals.get_mut(&goal_id)
                    {
                        goal.fields
                            .insert("title".into(), Value::String("并发更新标题".into()));
                    }
                    if let Some(sess) = s.sessions.get_mut(&mode_source) {
                        sess.set_extra("goal_title", Value::String("并发更新标题".into()));
                    }
                    Ok(())
                },
            );
        }
        if mode == "create-remove-handoff" {
            let _ = lh_core::update_state_try(
                paths,
                &lh_core::UpdateOptions {
                    timeout_ms: None,
                    required: true,
                },
                |s| -> lh_core::Result<()> {
                    s.handoffs.retain(|h| {
                        !(h.get("from").and_then(Value::as_str) == Some(mode_source.as_str())
                            && h.get("status").and_then(Value::as_str) == Some("launching"))
                    });
                    Ok(())
                },
            );
        }
        if [
            "create-reject",
            "create-reject-delete-audit",
            "create-reject-revive",
            "create-reject-concurrent",
        ]
        .contains(&mode.as_str())
        {
            return FakeResponse::status_json(
                400,
                json!({"code": 400, "msg": "explicit create rejection"}),
            );
        }
        if mode == "create-500-business" {
            return FakeResponse::status_json(
                500,
                json!({"code": 500, "msg": "server outcome unknown"}),
            );
        }
        if mode == "create-200-business" {
            return FakeResponse::status_json(
                200,
                json!({"code": 49999, "msg": "business outcome unknown"}),
            );
        }
        return FakeResponse::ok_data(json!({
            "id": format!("session_api_regression_target_{created_count}"),
            "workspace_id": "ws_good",
        }));
    }
    if req.method == "POST" && req.path.ends_with("/profile") {
        shared
            .lock()
            .unwrap()
            .profile_bodies
            .push(parsed.as_ref().and_then(|v| v.get("agent_config")).cloned());
        if mode == "profile-reject" {
            return FakeResponse::status_json(
                500,
                json!({"error": "profile rejected after create"}),
            );
        }
        return FakeResponse::ok_data(json!({}));
    }
    if req.method == "POST" && req.path.ends_with("/prompts") {
        if mode == "drop-prompt" {
            return FakeResponse::Destroy;
        }
        return FakeResponse::ok_data(json!({"status": "queued"}));
    }
    FakeResponse::status_json(404, json!({"error": "not found"}))
}
