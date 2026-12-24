mod l06_support;

use std::collections::BTreeSet;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use lh_core::api::{
    LaunchOptions, LaunchResult, PreflightResult, ServerInstance, launch_kimi_session,
    read_latest_session_thinking_effort, read_latest_session_thinking_effort_with,
};
use serde_json::{Value, json};

use l06_support::{L06Fixture, TempHome, mk_session, now_ms, overwrite_main_wire};

const SOURCE_MODEL: &str = "test/model";
const TARGET_ID: &str = "session_think_target";
const NO_EFFORT_WARNING_PART: &str = "未能从来源会话读取到明确的思考强度";
const ORIGINAL_FALLBACK_WARNING: &str =
    "完整 agent_config 被服务拒绝，已仅继承 model；权限模式等其他配置未确认继承。";

fn profile_bind(effort: &str, time: i64) -> Value {
    json!({
        "type": "profile.bind",
        "agentId": "main",
        "modelAlias": SOURCE_MODEL,
        "thinkingEffort": effort,
        "time": time,
    })
}

fn config_update(effort: Value, time: i64) -> Value {
    json!({
        "type": "config.update",
        "agentId": "main",
        "thinkingEffort": effort,
        "time": time,
    })
}

fn jsonl(lines: &[Value]) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(&serde_json::to_string(line).expect("serialize wire line"));
        out.push('\n');
    }
    out
}

fn write_source_wire(home: &TempHome, project: &str, session_id: &str, lines: &[Value]) -> PathBuf {
    let path = mk_session(home, session_id, project, Some(1000));
    overwrite_main_wire(home, session_id, &jsonl(lines));
    path
}

fn basic_info(session_id: &str) -> Value {
    json!({
        "id": session_id,
        "title": "思考强度源会话",
        "agent_config": {"model": SOURCE_MODEL, "permission_mode": "auto"},
        "workspace_id": "ws_good",
        "metadata": {"cwd": ""},
        "status": "idle",
        "last_prompt": "",
    })
}

fn base_opts<'a>(
    source_id: &'a str,
    cwd: &'a str,
    inst: &'a ServerInstance,
    info: Option<&'a Value>,
) -> LaunchOptions<'a> {
    LaunchOptions {
        session_id: source_id,
        cwd,
        handoff_prompt: "思考强度接力测试",
        session_info: info,
        instance: Some(inst),
        goal_title: None,
        handoff_id: Some("h_think_fix"),
        preflight: None,
        retry_delay_ms: 10,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileMode {
    EchoThinking,
    OmitAgentField,
    AgentWithoutThinking,
    NonStringAgentThinking,
    HighFirstThenEcho,
    HighFirstThenRetry500,
    HighFirstThenLow,
    RejectThinkingField,
    Always500,
}

struct FakeState {
    mode: ProfileMode,
    session_info: Value,
    target_id: String,
    profile_bodies: Vec<Value>,
    create_calls: usize,
    prompt_calls: usize,
    session_gets: usize,
    last_prompt: String,
}

impl FakeState {
    fn new(mode: ProfileMode, session_info: Value) -> Self {
        Self {
            mode,
            session_info,
            target_id: TARGET_ID.to_string(),
            profile_bodies: Vec::new(),
            create_calls: 0,
            prompt_calls: 0,
            session_gets: 0,
            last_prompt: String::new(),
        }
    }
}

fn ok_data(data: Value) -> Value {
    json!({"code": 0, "data": data})
}

fn route_request(
    method: &str,
    path: &str,
    body: &Value,
    shared: &Arc<Mutex<FakeState>>,
) -> (u16, Value) {
    if method == "GET" && path == "/api/v1/workspaces" {
        return (200, ok_data(json!({"items": [{"id": "ws_good"}]})));
    }
    let mut st = shared.lock().unwrap();
    if method == "GET" && path.starts_with("/api/v1/sessions/") {
        st.session_gets += 1;
        let mut info = st.session_info.clone();
        if let Some(map) = info.as_object_mut() {
            map.insert("last_prompt".into(), Value::String(st.last_prompt.clone()));
            if !map.contains_key("status") {
                map.insert("status".into(), Value::String("idle".into()));
            }
        }
        return (200, ok_data(info));
    }
    if method == "POST" && path == "/api/v1/sessions" {
        st.create_calls += 1;
        let tid = st.target_id.clone();
        return (200, ok_data(json!({"id": tid, "workspace_id": "ws_good"})));
    }
    if method == "POST" && path.ends_with("/profile") {
        let agent_config = body.get("agent_config").cloned().unwrap_or(Value::Null);
        st.profile_bodies.push(agent_config.clone());
        let n = st.profile_bodies.len();
        let mode = st.mode;
        let cid = st.target_id.clone();
        let eff = agent_config
            .get("thinking")
            .and_then(Value::as_str)
            .map(str::to_string);
        let echo_value = eff.map(Value::String).unwrap_or(Value::Null);
        return match mode {
            ProfileMode::EchoThinking => (
                200,
                ok_data(json!({"session": {"id": cid}, "agent": {"thinking": echo_value}})),
            ),
            ProfileMode::OmitAgentField => (200, ok_data(json!({"session": {"id": cid}}))),
            ProfileMode::AgentWithoutThinking => {
                (200, ok_data(json!({"session": {"id": cid}, "agent": {}})))
            }
            ProfileMode::NonStringAgentThinking => (
                200,
                ok_data(json!({"session": {"id": cid}, "agent": {"thinking": {"effort": "max"}}})),
            ),
            ProfileMode::HighFirstThenEcho => {
                let got = if n == 1 {
                    Value::String("high".to_string())
                } else {
                    echo_value
                };
                (
                    200,
                    ok_data(json!({"session": {"id": cid}, "agent": {"thinking": got}})),
                )
            }
            ProfileMode::HighFirstThenRetry500 => {
                if n == 1 {
                    (
                        200,
                        ok_data(json!({"session": {"id": cid}, "agent": {"thinking": "high"}})),
                    )
                } else {
                    (500, json!({"error": "retry profile failed"}))
                }
            }
            ProfileMode::HighFirstThenLow => {
                let got = if n == 1 { "high" } else { "low" };
                (
                    200,
                    ok_data(json!({"session": {"id": cid}, "agent": {"thinking": got}})),
                )
            }
            ProfileMode::RejectThinkingField => {
                if agent_config.get("thinking").is_some() {
                    (
                        400,
                        json!({"code": 40001, "msg": "unknown agent_config field thinking"}),
                    )
                } else {
                    (200, ok_data(json!({"session": {"id": cid}})))
                }
            }
            ProfileMode::Always500 => (500, json!({"error": "profile failed"})),
        };
    }
    if method == "POST" && path.ends_with("/prompts") {
        st.prompt_calls += 1;
        if let Some(text) = body.pointer("/content/0/text").and_then(Value::as_str) {
            st.last_prompt = text.to_string();
        }
        return (200, ok_data(json!({"status": "queued"})));
    }
    (404, json!({"error": "not found"}))
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

fn handle_connection(mut stream: TcpStream, shared: &Arc<Mutex<FakeState>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut buf: Vec<u8> = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut temp) {
            Ok(0) => return,
            Ok(n) => {
                buf.extend_from_slice(&temp[..n]);
                if let Some(pos) = find_bytes(&buf, b"\r\n\r\n") {
                    break pos;
                }
                if buf.len() > 256 * 1024 {
                    return;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((key, value)) = line.split_once(':')
            && key.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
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
    body_bytes.truncate(content_length.min(body_bytes.len()));
    let body_json: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
    let (status, resp_body) = route_request(&method, &path, &body_json, shared);
    let text = serde_json::to_string(&resp_body).unwrap_or_else(|_| "null".to_string());
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reason_phrase(status),
        text.len()
    );
    let mut out = head.into_bytes();
    out.extend_from_slice(text.as_bytes());
    let _ = stream.write_all(&out);
    let _ = stream.flush();
}

struct ThinkFakeServer {
    port: u16,
    state: Arc<Mutex<FakeState>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ThinkFakeServer {
    fn start(mode: ProfileMode, session_info: Value) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fake server");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(Mutex::new(FakeState::new(mode, session_info)));
        let state_thread = Arc::clone(&state);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        handle_connection(stream, &state_thread);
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
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn instance(&self) -> ServerInstance {
        ServerInstance {
            host: "127.0.0.1".to_string(),
            port: self.port,
            heartbeat_at: now_ms() as f64,
            server_id: Value::String("fake-think".to_string()),
        }
    }

    fn profile_bodies(&self) -> Vec<Value> {
        self.state.lock().unwrap().profile_bodies.clone()
    }

    fn create_calls(&self) -> usize {
        self.state.lock().unwrap().create_calls
    }

    fn session_gets(&self) -> usize {
        self.state.lock().unwrap().session_gets
    }
}

impl Drop for ThinkFakeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn has_warning(r: &LaunchResult, needle: &str) -> bool {
    r.warnings.iter().any(|w| w.contains(needle))
}

fn keys_of(v: &Value) -> BTreeSet<String> {
    v.as_object().expect("object").keys().cloned().collect()
}

fn key_set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn think_wire_latest_config_update_overrides_profile_bind() {
    let fx = L06Fixture::new("think-wire-1");
    let paths = fx.paths();
    let sid = "session_think_w1";
    write_source_wire(
        &fx.home,
        &fx.project,
        sid,
        &[
            json!({"type": "llm.request", "modelAlias": SOURCE_MODEL, "time": 10}),
            profile_bind("high", 100),
        ],
    );
    let first = read_latest_session_thinking_effort(&paths, sid).expect("profile.bind effort");
    assert_eq!(first.effort, "high");
    assert_eq!(first.source, "profile.bind");
    assert_eq!(first.time, Some(100.0));
    assert!(first.file.replace('\\', "/").ends_with("wire.jsonl"));

    append_line(&fx.home, sid, &config_update(json!("max"), 200));
    let second = read_latest_session_thinking_effort(&paths, sid).expect("config.update max");
    assert_eq!(second.effort, "max");
    assert_eq!(second.source, "config.update");
    assert_eq!(second.time, Some(200.0));

    append_line(&fx.home, sid, &config_update(json!("low"), 300));
    let third = read_latest_session_thinking_effort(&paths, sid).expect("config.update low");
    assert_eq!(third.effort, "low");
    assert_eq!(third.source, "config.update");
    assert_eq!(third.time, Some(300.0));

    assert!(read_latest_session_thinking_effort(&paths, "session_think_missing").is_none());
}

fn append_line(home: &TempHome, session_id: &str, line: &Value) {
    let path = home
        .path()
        .join("sessions")
        .join("wd_test")
        .join(session_id)
        .join("agents")
        .join("main")
        .join("wire.jsonl");
    let mut bytes = std::fs::read(&path).expect("read wire");
    bytes.extend_from_slice(serde_json::to_string(line).expect("serialize").as_bytes());
    bytes.push(b'\n');
    std::fs::write(path, bytes).expect("append wire");
}

#[test]
fn think_wire_ignores_subagent_spawned_and_non_main_agent() {
    let fx = L06Fixture::new("think-wire-2");
    let paths = fx.paths();
    let sid = "session_think_w2";
    write_source_wire(
        &fx.home,
        &fx.project,
        sid,
        &[
            profile_bind("high", 100),
            config_update(json!("max"), 200),
            json!({"type": "subagent.spawned", "thinkingEffort": "low", "time": 300}),
            json!({"type": "subagent.spawned", "agentId": "main", "thinkingEffort": "off", "time": 301}),
            json!({"type": "subagent.spawned", "agentId": "agent-1", "thinkingEffort": "low", "time": 302}),
            json!({"type": "config.update", "agentId": "agent-1", "thinkingEffort": "low", "time": 303}),
            json!({"type": "profile.bind", "agentId": "agent-2", "thinkingEffort": "xhigh", "time": 304}),
        ],
    );
    let got = read_latest_session_thinking_effort(&paths, sid).expect("main max");
    assert_eq!(got.effort, "max");
    assert_eq!(got.source, "config.update");

    append_line(
        &fx.home,
        sid,
        &json!({"type": "config.update", "agentId": "agent-9", "thinkingEffort": "off", "time": 400}),
    );
    append_line(
        &fx.home,
        sid,
        &json!({"type": "subagent.spawned", "thinkingEffort": "low", "time": 401}),
    );
    let still = read_latest_session_thinking_effort(&paths, sid).expect("still main max");
    assert_eq!(still.effort, "max");
    assert_eq!(still.source, "config.update");

    let sid2 = "session_think_w2_only_sub";
    write_source_wire(
        &fx.home,
        &fx.project,
        sid2,
        &[
            profile_bind("high", 10),
            json!({"type": "subagent.spawned", "thinkingEffort": "low", "time": 20}),
            json!({"type": "config.update", "agentId": "agent-1", "thinkingEffort": "low", "time": 21}),
        ],
    );
    let sub_only = read_latest_session_thinking_effort(&paths, sid2).expect("earlier main bind");
    assert_eq!(sub_only.effort, "high");
    assert_eq!(sub_only.source, "profile.bind");

    let sid3 = "session_think_w2_no_main_effort";
    write_source_wire(
        &fx.home,
        &fx.project,
        sid3,
        &[
            json!({"type": "subagent.spawned", "thinkingEffort": "low", "time": 20}),
            json!({"type": "config.update", "agentId": "agent-1", "thinkingEffort": "low", "time": 21}),
        ],
    );
    assert!(read_latest_session_thinking_effort(&paths, sid3).is_none());
}

#[test]
fn think_wire_skips_invalid_effort_and_broken_tail_line() {
    let fx = L06Fixture::new("think-wire-3");
    let paths = fx.paths();
    let sid = "session_think_w3";
    let path = write_source_wire(
        &fx.home,
        &fx.project,
        sid,
        &[
            profile_bind("high", 1000),
            config_update(json!("ultra"), 1010),
            config_update(json!("MAX"), 1020),
            Value::String("thinkingEffort".to_string()),
        ],
    );
    let mut raw = std::fs::read(&path).expect("read wire");
    raw.extend_from_slice(
        b"{\"type\":\"config.update\",\"agentId\":\"main\",\"thinkingEffort\":\"ma",
    );
    std::fs::write(&path, raw).expect("write broken tail");

    let got = read_latest_session_thinking_effort(&paths, sid).expect("fallback to earlier bind");
    assert_eq!(got.effort, "high");
    assert_eq!(got.source, "profile.bind");
    assert_eq!(got.time, Some(1000.0));

    let sid2 = "session_think_w3_invalid_only";
    let path2 = write_source_wire(
        &fx.home,
        &fx.project,
        sid2,
        &[
            config_update(json!("ultra"), 10),
            config_update(Value::Null, 11),
        ],
    );
    let mut raw2 = std::fs::read(&path2).expect("read wire");
    raw2.extend_from_slice(b"{\"type\":\"profile.bind\",\"thinkingEffort\":\"hi");
    std::fs::write(&path2, raw2).expect("write broken tail");
    assert!(read_latest_session_thinking_effort(&paths, sid2).is_none());
}

#[test]
fn think_wire_ignores_non_whitelist_and_blank() {
    let fx = L06Fixture::new("think-wire-4");
    let paths = fx.paths();
    let sid = "session_think_w4";
    let invalids = [
        json!(""),
        json!("   "),
        json!("\t\r\n"),
        json!("\u{00a0}"),
        json!(42),
        Value::Null,
        json!(true),
        json!({"effort": "max"}),
        json!(["max"]),
        json!("ultra"),
    ];
    let mut lines = vec![profile_bind("high", 50)];
    for (idx, bad) in invalids.iter().enumerate() {
        lines.push(config_update(bad.clone(), 100 + idx as i64));
    }
    write_source_wire(&fx.home, &fx.project, sid, &lines);
    let got = read_latest_session_thinking_effort(&paths, sid).expect("high preserved");
    assert_eq!(got.effort, "high");
    assert_eq!(got.source, "profile.bind");

    for (idx, level) in ["off", "on", "low", "medium", "high", "xhigh", "max"]
        .iter()
        .enumerate()
    {
        let mut with_level = lines.clone();
        with_level.push(config_update(json!(level), 1000 + idx as i64));
        overwrite_main_wire(&fx.home, sid, &jsonl(&with_level));
        let got = read_latest_session_thinking_effort(&paths, sid).expect("whitelist level");
        assert_eq!(&got.effort, level);
        assert_eq!(got.source, "config.update");
    }
}

#[test]
fn think_wire_scan_budget_and_deadline_bounds() {
    let fx = L06Fixture::new("think-wire-budget");
    let paths = fx.paths();
    let sid = "session_think_budget";
    let pad_line =
        json!({"type": "token_counting.measured", "tokens": 100, "pad": "x".repeat(1000)})
            .to_string();
    let mut raw = String::new();
    raw.push_str(&profile_bind("max", 1).to_string());
    raw.push('\n');
    for _ in 0..600 {
        raw.push_str(&pad_line);
        raw.push('\n');
    }
    assert!(raw.len() as u64 > 600 * 1024);
    let wire_path = mk_session(&fx.home, sid, &fx.project, Some(1000));
    std::fs::write(&wire_path, raw.as_bytes()).expect("write big wire");

    let t1 = 1000i64;
    let mut clock1 = move || t1;
    let small_budget =
        read_latest_session_thinking_effort_with(&paths, sid, 1024, 700, &mut clock1);
    assert!(
        small_budget.is_none(),
        "max_bytes=1024 must stop after first chunk"
    );

    let t2 = 1000i64;
    let mut clock2 = move || t2;
    let enough_budget =
        read_latest_session_thinking_effort_with(&paths, sid, 2 * 512 * 1024, 700, &mut clock2)
            .expect("budget covering two chunks reaches line 0");
    assert_eq!(enough_budget.effort, "max");

    let mut tick = 0i64;
    let mut advancing_clock = move || {
        tick += 1000;
        tick
    };
    let expired = read_latest_session_thinking_effort_with(
        &paths,
        sid,
        16 * 1024 * 1024,
        500,
        &mut advancing_clock,
    );
    assert!(expired.is_none(), "deadline exceeded before scan body runs");
}

#[test]
fn think_profile_sends_model_and_wire_thinking_when_api_omits_agent_config() {
    let fx = L06Fixture::new("think-prof-5");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p5";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[profile_bind("high", 100), config_update(json!("max"), 200)],
    );
    let info_no_agent = json!({
        "id": source,
        "title": "2.10.1 摘要无 agent_config",
        "workspace_id": "ws_good",
        "metadata": {"cwd": fx.project},
        "status": "idle",
    });
    let server = ThinkFakeServer::start(ProfileMode::EchoThinking, info_no_agent);
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, None);
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(r.ok, "{}", r.to_value());
    assert_eq!(r.model.as_deref(), Some(SOURCE_MODEL));
    assert!(
        server.session_gets() >= 1,
        "preflight must fetch info via HTTP"
    );

    let bodies = server.profile_bodies();
    assert_eq!(
        bodies.len(),
        1,
        "expected exactly one /profile call: {bodies:?}"
    );
    assert_eq!(bodies[0]["model"], json!(SOURCE_MODEL));
    assert_eq!(bodies[0]["thinking"], json!("max"));
    assert!(!has_warning(&r, "补写"), "warnings={:?}", r.warnings);
    assert!(!has_warning(&r, "思考强度"), "warnings={:?}", r.warnings);
}

#[test]
fn think_profile_uses_profile_bind_effort_when_no_config_update() {
    let fx = L06Fixture::new("think-prof-6");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p6";
    write_source_wire(&fx.home, &fx.project, source, &[profile_bind("high", 100)]);
    let info = basic_info(source);
    let server = ThinkFakeServer::start(ProfileMode::EchoThinking, info.clone());
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, Some(&info));
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(r.ok, "{}", r.to_value());
    let bodies = server.profile_bodies();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["thinking"], json!("high"));
    assert_eq!(bodies[0]["model"], json!(SOURCE_MODEL));
    assert!(r.warnings.is_empty(), "warnings={:?}", r.warnings);
}

#[test]
fn think_profile_falls_back_to_info_agent_config_thinking() {
    let fx = L06Fixture::new("think-prof-7");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p7";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[json!({"type": "usage.record", "agentId": "main", "model": SOURCE_MODEL, "time": 10})],
    );
    let mut info = basic_info(source);
    info["agent_config"]["thinking"] = json!("medium");
    let server = ThinkFakeServer::start(ProfileMode::EchoThinking, info.clone());
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, Some(&info));
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(r.ok, "{}", r.to_value());
    let bodies = server.profile_bodies();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["thinking"], json!("medium"));
    assert!(r.warnings.is_empty(), "warnings={:?}", r.warnings);
    drop(server);

    let info_trim = {
        let mut v = basic_info(source);
        v["agent_config"]["thinking"] = json!("  medium  ");
        v
    };
    let server2 = ThinkFakeServer::start(ProfileMode::EchoThinking, info_trim.clone());
    let inst2 = server2.instance();
    let opts2 = base_opts(source, &fx.project, &inst2, Some(&info_trim));
    let r2 = launch_kimi_session(&paths, &opts2, None).expect("launch result 2");
    assert!(r2.ok, "{}", r2.to_value());
    assert_eq!(server2.profile_bodies()[0]["thinking"], json!("medium"));
    drop(server2);

    let info_bad = {
        let mut v = basic_info(source);
        v["agent_config"]["thinking"] = json!("ultra");
        v
    };
    let server3 = ThinkFakeServer::start(ProfileMode::EchoThinking, info_bad.clone());
    let inst3 = server3.instance();
    let opts3 = base_opts(source, &fx.project, &inst3, Some(&info_bad));
    let r3 = launch_kimi_session(&paths, &opts3, None).expect("launch result 3");
    assert!(r3.ok, "{}", r3.to_value());
    assert_eq!(server3.profile_bodies().len(), 1);
    assert!(
        server3.profile_bodies()[0].get("thinking").is_none(),
        "非法 agent_config.thinking 必须剔除不透传: {:?}",
        server3.profile_bodies()
    );
    assert_eq!(
        server3.profile_bodies()[0]["permission_mode"],
        json!("auto"),
        "剔除非法 thinking 不应丢失 permission_mode"
    );
    assert!(
        has_warning(&r3, NO_EFFORT_WARNING_PART),
        "{:?}",
        r3.warnings
    );
    drop(server3);

    let source_bad_wire = "session_think_p7_bad_wire";
    write_source_wire(
        &fx.home,
        &fx.project,
        source_bad_wire,
        &[config_update(json!("ultra"), 20)],
    );
    let info_clean = basic_info(source_bad_wire);
    let server4 = ThinkFakeServer::start(ProfileMode::EchoThinking, info_clean.clone());
    let inst4 = server4.instance();
    let opts4 = base_opts(source_bad_wire, &fx.project, &inst4, Some(&info_clean));
    let r4 = launch_kimi_session(&paths, &opts4, None).expect("launch result 4");
    assert!(r4.ok, "{}", r4.to_value());
    let bodies4 = server4.profile_bodies();
    assert_eq!(bodies4.len(), 1);
    assert!(bodies4[0].get("thinking").is_none());
    assert!(
        has_warning(&r4, NO_EFFORT_WARNING_PART),
        "{:?}",
        r4.warnings
    );
}

#[test]
fn think_profile_corrects_mismatched_agent_thinking_once() {
    let fx = L06Fixture::new("think-prof-8");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p8";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[profile_bind("high", 100), config_update(json!("max"), 200)],
    );
    let info = basic_info(source);
    let server = ThinkFakeServer::start(ProfileMode::HighFirstThenEcho, info.clone());
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, Some(&info));
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(r.ok, "{}", r.to_value());
    assert_eq!(r.attempts, Some(1));
    assert_eq!(server.create_calls(), 1);

    let bodies = server.profile_bodies();
    assert_eq!(bodies.len(), 2, "expected retry once: {bodies:?}");
    assert_eq!(bodies[0]["thinking"], json!("max"));
    assert_eq!(bodies[1], json!({"model": SOURCE_MODEL, "thinking": "max"}));
    assert!(
        r.warnings
            .iter()
            .any(|w| w == "思考强度首次回执为 high，已自动补写为目标值 max。"),
        "warnings={:?}",
        r.warnings
    );
    assert!(!has_warning(&r, "自动补写失败"), "{:?}", r.warnings);
}

#[test]
fn think_profile_retry_write_failure_never_fails_launch() {
    let fx = L06Fixture::new("think-prof-9");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p9";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[config_update(json!("max"), 200)],
    );
    let info = basic_info(source);
    let server = ThinkFakeServer::start(ProfileMode::HighFirstThenRetry500, info.clone());
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, Some(&info));
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(r.ok, "补写 500 不得阻断交班：{}", r.to_value());
    assert_eq!(r.attempts, Some(1));
    assert_eq!(server.create_calls(), 1, "不得重复创建会话");
    assert_eq!(server.profile_bodies().len(), 2);

    let bodies = server.profile_bodies();
    assert_eq!(bodies[1], json!({"model": SOURCE_MODEL, "thinking": "max"}));
    assert!(has_warning(&r, "自动补写失败"), "{:?}", r.warnings);
    assert!(has_warning(&r, "max"), "{:?}", r.warnings);
    assert!(has_warning(&r, "high"), "{:?}", r.warnings);
}

#[test]
fn think_profile_schema_reject_falls_back_to_model_only_and_warns() {
    let fx = L06Fixture::new("think-prof-10");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p10";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[profile_bind("high", 100), config_update(json!("max"), 200)],
    );
    let info = basic_info(source);
    let server = ThinkFakeServer::start(ProfileMode::RejectThinkingField, info.clone());
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, Some(&info));
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(r.ok, "{}", r.to_value());

    let bodies = server.profile_bodies();
    assert_eq!(bodies.len(), 2, "expected initial + fallback: {bodies:?}");
    assert_eq!(bodies[0]["thinking"], json!("max"));
    assert_eq!(bodies[0]["model"], json!(SOURCE_MODEL));
    assert_eq!(bodies[1], json!({"model": SOURCE_MODEL}));
    assert!(bodies[1].get("thinking").is_none());

    assert!(
        r.warnings.iter().any(|w| w == ORIGINAL_FALLBACK_WARNING),
        "原 warning 文案必须逐字保留：{:?}",
        r.warnings
    );
    assert!(
        r.warnings.iter().any(|w| {
            w.contains("宿主 profile 接口拒绝了含 thinking 的完整配置")
                && w.contains("请在新窗口手动设为 max")
        }),
        "{:?}",
        r.warnings
    );
}

#[test]
fn think_profile_no_evidence_omits_thinking_and_warns() {
    let fx = L06Fixture::new("think-prof-11");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p11";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[json!({"type": "llm.request", "modelAlias": SOURCE_MODEL, "time": 10})],
    );
    let info = basic_info(source);
    let server = ThinkFakeServer::start(ProfileMode::EchoThinking, info.clone());
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, Some(&info));
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(r.ok, "{}", r.to_value());

    let bodies = server.profile_bodies();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].get("thinking").is_none(), "{bodies:?}");
    assert!(bodies[0].get("permission_mode").is_some());
    assert!(has_warning(&r, NO_EFFORT_WARNING_PART), "{:?}", r.warnings);
}

#[test]
fn think_profile_profile_500_still_hard_fails_without_model_only_fallback() {
    let fx = L06Fixture::new("think-prof-12");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p12";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[config_update(json!("max"), 200)],
    );
    let info = basic_info(source);
    let server = ThinkFakeServer::start(ProfileMode::Always500, info.clone());
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, Some(&info));
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(!r.ok, "profile 500 必须失败：{}", r.to_value());
    assert_eq!(r.outcome.as_deref(), Some("needs_recovery"));
    assert!(r.error.as_deref().unwrap_or("").contains("HTTP 500"));
    assert_eq!(server.create_calls(), 1);

    let bodies = server.profile_bodies();
    assert!(!bodies.is_empty());
    for cfg in &bodies {
        assert_eq!(cfg.get("thinking"), Some(&json!("max")), "{bodies:?}");
        assert_eq!(
            cfg.get("permission_mode"),
            Some(&json!("auto")),
            "不得降级为仅 model 极简包：{bodies:?}"
        );
    }
    assert!(!has_warning(&r, "仅继承"), "{:?}", r.warnings);
}

#[test]
fn think_switch_or_launch_result_keys_unchanged() {
    let fx = L06Fixture::new("think-keys-13");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p13";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[config_update(json!("max"), 200)],
    );
    let info = basic_info(source);

    let ok_server = ThinkFakeServer::start(ProfileMode::EchoThinking, info.clone());
    let ok_inst = ok_server.instance();
    let ok_opts = base_opts(source, &fx.project, &ok_inst, Some(&info));
    let r_ok = launch_kimi_session(&paths, &ok_opts, None).expect("ok launch");
    assert!(r_ok.ok, "{}", r_ok.to_value());
    assert_eq!(
        keys_of(&r_ok.to_value()),
        key_set(&[
            "ok",
            "mode",
            "session_id",
            "title",
            "workspace_id",
            "ws_note",
            "attempts",
            "model",
            "model_source",
            "handoff_id",
            "final_prompt",
            "warnings",
        ])
    );

    let fail_server = ThinkFakeServer::start(ProfileMode::Always500, info.clone());
    let fail_inst = fail_server.instance();
    let fail_opts = base_opts(source, &fx.project, &fail_inst, Some(&info));
    let r_fail = launch_kimi_session(&paths, &fail_opts, None).expect("fail launch");
    assert!(!r_fail.ok);
    assert_eq!(
        keys_of(&r_fail.to_value()),
        key_set(&["ok", "error", "partial_session_id", "outcome", "warnings"])
    );

    let pf = PreflightResult {
        ok: false,
        stage: Some("preflight".to_string()),
        outcome: Some("not_created".to_string()),
        error: Some("preflight refused".to_string()),
        instance: None,
        session_info: None,
        model: None,
        model_source: None,
        warnings: Vec::new(),
    };
    let pf_opts = LaunchOptions {
        preflight: Some(&pf),
        ..base_opts(source, &fx.project, &ok_inst, Some(&info))
    };
    let r_pf = launch_kimi_session(&paths, &pf_opts, None).expect("preflight failure result");
    assert!(!r_pf.ok);
    assert!(r_pf.preflight_failure);
    assert_eq!(
        keys_of(&r_pf.to_value()),
        key_set(&["ok", "error", "stage", "outcome"])
    );
}

#[test]
fn think_profile_receipt_without_agent_thinking_does_not_retry_or_warn() {
    let fx = L06Fixture::new("think-prof-14");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p14";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[config_update(json!("max"), 200)],
    );
    let info = basic_info(source);

    for mode in [
        ProfileMode::OmitAgentField,
        ProfileMode::AgentWithoutThinking,
        ProfileMode::NonStringAgentThinking,
    ] {
        let server = ThinkFakeServer::start(mode, info.clone());
        let inst = server.instance();
        let opts = base_opts(source, &fx.project, &inst, Some(&info));
        let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
        assert!(r.ok, "mode={mode:?} {}", r.to_value());
        let bodies = server.profile_bodies();
        assert_eq!(
            bodies.len(),
            1,
            "mode={mode:?} 未回执字符串不得补写: {bodies:?}"
        );
        assert_eq!(bodies[0]["thinking"], json!("max"));
        assert!(
            !has_warning(&r, "思考强度"),
            "mode={mode:?} warnings={:?}",
            r.warnings
        );
        assert!(
            !has_warning(&r, "补写"),
            "mode={mode:?} warnings={:?}",
            r.warnings
        );
    }
}

#[test]
fn think_profile_retry_unconfirmed_receipt_warns_without_failing_launch() {
    let fx = L06Fixture::new("think-prof-15");
    fx.enable_api(1);
    let paths = fx.paths();
    let source = "session_think_p15";
    write_source_wire(
        &fx.home,
        &fx.project,
        source,
        &[config_update(json!("max"), 200)],
    );
    let info = basic_info(source);
    let server = ThinkFakeServer::start(ProfileMode::HighFirstThenLow, info.clone());
    let inst = server.instance();
    let opts = base_opts(source, &fx.project, &inst, Some(&info));
    let r = launch_kimi_session(&paths, &opts, None).expect("launch result");
    assert!(r.ok, "补写回执不符仍须交班成功：{}", r.to_value());
    assert_eq!(server.create_calls(), 1);
    let bodies = server.profile_bodies();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[1], json!({"model": SOURCE_MODEL, "thinking": "max"}));
    assert!(
        r.warnings.iter().any(|w| {
            w.contains("思考强度首次回执为 high")
                && w.contains("已尝试补写为目标值 max")
                && w.contains("未从回执确认生效")
        }),
        "{:?}",
        r.warnings
    );
    assert!(
        !has_warning(&r, "已自动补写为目标值 max。"),
        "{:?}",
        r.warnings
    );
}

fn think_line_prefix(effort: &str) -> String {
    format!(
        "{{\"type\":\"profile.bind\",\"agentId\":\"main\",\"modelAlias\":\"{SOURCE_MODEL}\",\"profileName\":\"agent\",\"thinkingEffort\":\"{effort}\",\"systemPrompt\":\""
    )
}

fn profile_bind_exact_len(effort: &str, total_len: usize, time: i64, cjk: bool) -> Vec<u8> {
    let prefix = think_line_prefix(effort);
    let suffix = format!("\",\"time\":{time}}}");
    let base = prefix.len() + suffix.len();
    assert!(
        total_len >= base,
        "total_len {total_len} must >= base {base}"
    );
    let rem = total_len - base;
    let mut line = String::with_capacity(total_len);
    line.push_str(&prefix);
    if cjk {
        let n_cjk = rem / 3;
        let n_ascii = rem % 3;
        line.push_str(&"测".repeat(n_cjk));
        line.push_str(&"A".repeat(n_ascii));
    } else {
        line.push_str(&"A".repeat(rem));
    }
    line.push_str(&suffix);
    assert_eq!(line.len(), total_len);
    line.into_bytes()
}

fn pad_json_line_exact(head: &str, tail_with_nl: &str, total_with_nl: usize) -> Vec<u8> {
    assert!(total_with_nl >= head.len() + tail_with_nl.len());
    let mut line = Vec::with_capacity(total_with_nl);
    line.extend_from_slice(head.as_bytes());
    line.resize(total_with_nl - tail_with_nl.len(), b'x');
    line.extend_from_slice(tail_with_nl.as_bytes());
    assert_eq!(line.len(), total_with_nl);
    line
}

fn prefix_lines_to_size(target_len: u64, early_line: &str) -> Vec<u8> {
    let mut raw = Vec::new();
    raw.extend_from_slice(early_line.as_bytes());
    raw.push(b'\n');
    assert!((raw.len() as u64) < target_len);
    let rem = (target_len - raw.len() as u64) as usize;
    let pad = pad_json_line_exact("{\"type\":\"turn.recorded\",\"pad\":\"", "\"}\n", rem);
    raw.extend_from_slice(&pad);
    assert_eq!(raw.len() as u64, target_len);
    raw
}

fn write_raw_wire(home: &TempHome, project: &str, session_id: &str, raw: &[u8]) -> PathBuf {
    let path = mk_session(home, session_id, project, Some(1000));
    std::fs::write(&path, raw).expect("write raw main wire");
    path
}

#[test]
fn think_scan_long_profile_bind_across_chunk_boundary_never_misses() {
    const CHUNK: u64 = 512 * 1024;
    const L: usize = 80_000;
    let fx = L06Fixture::new("think-scan-f1-cross");
    let paths = fx.paths();
    let early = profile_bind("high", 100).to_string();

    let sid = "session_think_f1_primary";
    let s: u64 = CHUNK - 40_000;
    assert!(s < CHUNK);
    assert!((s + L as u64) - CHUNK > 16_384);
    assert!((s + L as u64) - CHUNK > 8_192);
    let mut raw = prefix_lines_to_size(s, &early);
    assert_eq!(raw.len() as u64, s);
    let long_line = profile_bind_exact_len("max", L, 2000, false);
    assert_eq!(long_line.len(), L);
    raw.extend_from_slice(&long_line);
    raw.push(b'\n');
    raw.extend_from_slice(b"{\"type\":\"turn.recorded\"}\n");
    let target_size = 2 * CHUNK;
    let tail_rem = (target_size - raw.len() as u64) as usize;
    raw.extend_from_slice(&pad_json_line_exact(
        "{\"type\":\"turn.recorded\",\"pad\":\"",
        "\"}\n",
        tail_rem,
    ));
    assert_eq!(raw.len() as u64, target_size);
    write_raw_wire(&fx.home, &fx.project, sid, &raw);
    let got = read_latest_session_thinking_effort(&paths, sid)
        .expect("must read long profile.bind max across 524288 boundary");
    assert_eq!(
        got.effort, "max",
        "primary case must read max, got {got:?} (s={s}, L={L})"
    );
    assert_eq!(got.source, "profile.bind");

    let phases = [
        10000u64, 15000, 20000, 30000, 40000, 50000, 60000, 70000, 79000, 81000, 120000, 200000,
    ];
    for (idx, d) in phases.iter().enumerate() {
        let s = CHUNK - *d;
        assert!(s < CHUNK);
        let crosses = s + L as u64 > CHUNK;
        let beyond_overlap = (s + L as u64).saturating_sub(CHUNK) > 8_192;
        if crosses && beyond_overlap {
            assert!((s + L as u64) - CHUNK > 8_192);
        }
        let mut raw_p = prefix_lines_to_size(s, &early);
        let long_p = profile_bind_exact_len("max", L, 3000 + idx as i64, false);
        assert_eq!(long_p.len(), L);
        raw_p.extend_from_slice(&long_p);
        raw_p.push(b'\n');
        let tail_rem_p = (target_size - raw_p.len() as u64) as usize;
        raw_p.extend_from_slice(&pad_json_line_exact(
            "{\"type\":\"turn.recorded\",\"pad\":\"",
            "\"}\n",
            tail_rem_p,
        ));
        assert_eq!(raw_p.len() as u64, target_size);
        let sid_p = format!("session_think_f1_phase_{idx}");
        write_raw_wire(&fx.home, &fx.project, &sid_p, &raw_p);
        let got_p = read_latest_session_thinking_effort(&paths, &sid_p);
        assert!(
            got_p
                .as_ref()
                .is_some_and(|g| g.effort == "max" && g.source == "profile.bind"),
            "phase {idx} (d={d}, s={s}, crosses={crosses}, beyond_overlap={beyond_overlap}) expected max/profile.bind, got {got_p:?}"
        );
    }
}

#[test]
fn think_scan_giant_line_larger_than_chunk_and_boundary_edge_cases() {
    const CHUNK: usize = 512 * 1024;
    let fx = L06Fixture::new("think-scan-f1-giant");
    let paths = fx.paths();

    let sid_a = "session_think_f1_giant_a";
    let mut raw_a = profile_bind("high", 10).to_string().into_bytes();
    raw_a.push(b'\n');
    let line600 = profile_bind_exact_len("max", 600_000, 20, false);
    assert_eq!(line600.len(), 600_000);
    raw_a.extend_from_slice(&line600);
    raw_a.push(b'\n');
    let log_line = pad_json_line_exact("{\"type\":\"log\",\"pad\":\"", "\"}\n", 700_000 + 1);
    raw_a.extend_from_slice(&log_line);
    let expected_a_len = profile_bind("high", 10).to_string().len() + 1 + 600_000 + 1 + 700_000 + 1;
    assert_eq!(raw_a.len(), expected_a_len);
    write_raw_wire(&fx.home, &fx.project, sid_a, &raw_a);
    let got_a = read_latest_session_thinking_effort(&paths, sid_a)
        .expect("must skip 700KB non-thinking line and cross 600KB profile.bind max");
    assert_eq!(got_a.effort, "max", "subcase A expected max, got {got_a:?}");
    assert_eq!(got_a.source, "profile.bind");

    let sid_b1 = "session_think_f1_k0_zero_hit";
    let early_b = profile_bind("high", 10).to_string();
    let mut raw_b1 = Vec::with_capacity(2 * CHUNK);
    raw_b1.extend_from_slice(early_b.as_bytes());
    raw_b1.push(b'\n');
    let pad_to_nl = pad_json_line_exact(
        "{\"type\":\"turn.recorded\",\"pad\":\"",
        "\"}\n",
        CHUNK + 1 - raw_b1.len(),
    );
    raw_b1.extend_from_slice(&pad_to_nl);
    assert_eq!(raw_b1.len(), CHUNK + 1);
    assert_eq!(raw_b1[CHUNK], b'\n');
    let max_b1 = profile_bind_exact_len("max", 80_000, 31, false);
    raw_b1.extend_from_slice(&max_b1);
    raw_b1.push(b'\n');
    let tail_b1_len = 2 * CHUNK - raw_b1.len();
    raw_b1.extend_from_slice(&pad_json_line_exact(
        "{\"type\":\"log\",\"pad\":\"",
        "\"}\n",
        tail_b1_len,
    ));
    assert_eq!(raw_b1.len(), 2 * CHUNK);
    write_raw_wire(&fx.home, &fx.project, sid_b1, &raw_b1);
    let got_b1 = read_latest_session_thinking_effort(&paths, sid_b1)
        .expect("k0==0 at lo=CHUNK must read right_part max");
    assert_eq!(
        got_b1.effort, "max",
        "subcase B1 expected max, got {got_b1:?}"
    );
    assert_eq!(got_b1.source, "profile.bind");

    let sid_b2 = "session_think_f1_k0_zero_walk_left";
    let max_b2 = profile_bind_exact_len("max", 90_000, 41, false);
    let mut raw_b2 = Vec::with_capacity(2 * CHUNK);
    raw_b2.extend_from_slice(&max_b2);
    raw_b2.push(b'\n');
    let pad_b2 = pad_json_line_exact(
        "{\"type\":\"turn.recorded\",\"pad\":\"",
        "\"}\n",
        CHUNK + 1 - raw_b2.len(),
    );
    raw_b2.extend_from_slice(&pad_b2);
    assert_eq!(raw_b2.len(), CHUNK + 1);
    assert_eq!(raw_b2[CHUNK], b'\n');
    let tail_b2_len = 2 * CHUNK - raw_b2.len();
    raw_b2.extend_from_slice(&pad_json_line_exact(
        "{\"type\":\"log\",\"pad\":\"",
        "\"}\n",
        tail_b2_len,
    ));
    assert_eq!(raw_b2.len(), 2 * CHUNK);
    write_raw_wire(&fx.home, &fx.project, sid_b2, &raw_b2);
    let got_b2 = read_latest_session_thinking_effort(&paths, sid_b2)
        .expect("k0==0 must advance cursor strictly left without skipping line 0 or looping");
    assert_eq!(
        got_b2.effort, "max",
        "subcase B2 expected max, got {got_b2:?}"
    );
    assert_eq!(got_b2.source, "profile.bind");

    let sid_c = "session_think_f1_crlf_utf8_split";
    let early_c = profile_bind("high", 10).to_string();
    let mut raw_c = Vec::new();
    raw_c.extend_from_slice(early_c.as_bytes());
    raw_c.extend_from_slice(b"\r\n");
    let s_line_c = raw_c.len() as u64;
    let lc: usize = 600_000;
    let nl1 = s_line_c + lc as u64 + 1;
    let lo2 = nl1 - CHUNK as u64;
    let prompt_start = s_line_c + think_line_prefix("max").len() as u64;
    assert!(lo2 > prompt_start + 1000 && lo2 < s_line_c + lc as u64 - 1000);
    let shift = (1i128 - ((lo2 - prompt_start) as i128 % 3)).rem_euclid(3) as usize;

    let prefix_c = think_line_prefix("max");
    let suffix_c = format!("\",\"time\":{}}}", 55);
    let rem_c = lc - (prefix_c.len() + suffix_c.len());
    let n_cjk = (rem_c - shift) / 3;
    let tail_ascii = rem_c - shift - 3 * n_cjk;
    let mut line_c = String::with_capacity(lc);
    line_c.push_str(&prefix_c);
    line_c.push_str(&"A".repeat(shift));
    line_c.push_str(&"测".repeat(n_cjk));
    line_c.push_str(&"B".repeat(tail_ascii));
    line_c.push_str(&suffix_c);
    assert_eq!(line_c.len(), lc);
    raw_c.extend_from_slice(line_c.as_bytes());
    raw_c.extend_from_slice(b"\r\n");
    assert_eq!(raw_c.len() as u64, nl1 + 1);
    assert_eq!(raw_c[nl1 as usize - 1], b'\r');
    assert_eq!(raw_c[nl1 as usize], b'\n');
    let tail_c = pad_json_line_exact("{\"type\":\"log\",\"pad\":\"", "\"}\r\n", 120);
    raw_c.extend_from_slice(&tail_c);
    let lo2_usize = lo2 as usize;
    assert_eq!(raw_c[lo2_usize - 1], 0xE6);
    assert_eq!(raw_c[lo2_usize], 0xB5);
    assert_eq!(raw_c[lo2_usize + 1], 0x8B);
    write_raw_wire(&fx.home, &fx.project, sid_c, &raw_c);
    let got_c = read_latest_session_thinking_effort(&paths, sid_c)
        .expect("CRLF + UTF-8 multibyte split across lo boundary must still parse max");
    assert_eq!(got_c.effort, "max", "subcase C expected max, got {got_c:?}");
    assert_eq!(got_c.source, "profile.bind");
}

#[test]
fn think_scan_oversize_line_skipped_and_recovers() {
    let fx = L06Fixture::new("think-scan-f1-oversize");
    let paths = fx.paths();
    let giant_len = 8 * 1024 * 1024 + 4096;
    let giant_low = profile_bind_exact_len("low", giant_len, 20, false);
    assert_eq!(giant_low.len(), giant_len);

    let sid1 = "session_think_f1_oversize_medium";
    let mut raw1 = profile_bind("high", 10).to_string().into_bytes();
    raw1.push(b'\n');
    raw1.extend_from_slice(&giant_low);
    raw1.push(b'\n');
    raw1.extend_from_slice(config_update(json!("medium"), 30).to_string().as_bytes());
    raw1.push(b'\n');
    write_raw_wire(&fx.home, &fx.project, sid1, &raw1);
    let got1 = read_latest_session_thinking_effort(&paths, sid1)
        .expect("newest medium after >8MiB line must be returned");
    assert_eq!(got1.effort, "medium");
    assert_eq!(got1.source, "config.update");

    let sid2 = "session_think_f1_oversize_recovers_high";
    let mut raw2 = profile_bind("high", 10).to_string().into_bytes();
    raw2.push(b'\n');
    raw2.extend_from_slice(&giant_low);
    raw2.push(b'\n');
    for _ in 0..4 {
        raw2.extend_from_slice(b"{\"type\":\"turn.recorded\"}\n");
    }
    write_raw_wire(&fx.home, &fx.project, sid2, &raw2);
    let got2 = read_latest_session_thinking_effort(&paths, sid2)
        .expect("must skip >8MiB low line without OOM/loop and recover older high");
    assert_eq!(
        got2.effort, "high",
        "oversize low must be skipped and older high recovered cleanly, got {got2:?}"
    );
    assert_eq!(got2.source, "profile.bind");
}
