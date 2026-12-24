//! L15 slice integration and pure truth-table tests.
//!
//! All HTTP tests bind an isolated mock TcpListener on 127.0.0.1:0 and write mock
//! server.token / server/instances into test-owned temporary homes only.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lh_core::api::{ServerInstance, encode_uri_component};
use lh_core::config::{Config, KNOWN_KEYS};
use lh_core::lock::{UpdateOptions, acquire_state_lock, release_state_lock, update_state};
use lh_core::paths::{Paths, STATE_VERSION};
use lh_core::state::{Session, load_state, load_state_with_now};
use lh_core::{register_session, running_subagents, v4_sha256_hex};
use lh_hook::l15_guard::{
    L15_CHECK_INTERVAL_MS, L15_FAILURE_BACKOFF_MS, L15_HTTP_GET_TIMEOUT_MS,
    L15_HTTP_POST_TIMEOUT_MS, L15_MARKER_START_GRACE_MS, L15_POSTCOMPACT_MIN_SPACING_MS,
    L15_REMINDER_MARKER, L15_STEER_MIN_GAP_NORMAL_MS, L15_STEER_MIN_GAP_URGENT_MS,
    L15_STEER_REPEAT_NORMAL_MS, L15_STEER_REPEAT_URGENT_MS, L15_SUBAGENT_ACTIVE_RECHECK_MS,
    L15_SYSTEM_LINE, L15Inputs, L15MeasureSummary, L15Plan, L15SteerKind,
    build_context_switch_text, build_postcompact_verify_text, build_steer_body, evaluate_l15,
    fnv1a64_hex, l15_subagent_counts, prompt_id_for, run_l15_with_transport,
    safe_session_id_fragment, subagents_active_for_l15,
};
use lh_hook::l15_http::{
    L15Transport, LhCoreApiTransport, TransportResult, is_allowed_loopback_host, session_api_path,
    steer_api_path,
};
use lh_hook::{HookOutcome, run_hook};
use serde_json::{Value, json};

#[path = "../../../tests/fixtures/node280_ref.rs"]
mod node280_ref;

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn now_real_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn cargo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("lighthouse-rs root")
        .to_path_buf()
}

fn write_text(path: &Path, text: &str) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).expect("create parent");
    }
    fs::write(path, text.as_bytes()).expect("write text");
}

fn write_json(path: &Path, value: &Value) {
    write_text(
        path,
        &serde_json::to_string_pretty(value).expect("serialize json"),
    );
}

struct TempHome {
    path: PathBuf,
}

impl TempHome {
    fn new(tag: &str) -> Self {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("lh-l15-{tag}-{}-{stamp}-{n}", std::process::id()));
        fs::create_dir_all(path.join("lighthouse")).expect("create temp home");
        fs::create_dir_all(path.join("sessions").join("wd_l15")).expect("create sessions dir");
        Self { path }
    }

    fn paths(&self) -> Paths {
        Paths::new(&self.path)
    }

    fn write_config(&self, v: &Value) {
        write_json(&self.path.join("lighthouse").join("config.json"), v);
    }

    fn state_json(&self) -> Value {
        let p = self.path.join("lighthouse").join("state.json");
        if !p.exists() {
            return json!({"version": STATE_VERSION, "sessions": {}, "goals": {}, "handoffs": []});
        }
        let text = fs::read_to_string(&p).expect("read state.json");
        serde_json::from_str(&text).expect("parse state.json")
    }

    fn sess_json(&self, sid: &str) -> Value {
        self.state_json()["sessions"][sid].clone()
    }

    fn monitor_log(&self) -> String {
        fs::read_to_string(self.path.join("lighthouse").join("monitor.log")).unwrap_or_default()
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn default_cfg_value() -> Value {
    json!({"model_limit": 1_000_000, "governance_enabled": false})
}

fn setup_home(tag: &str) -> TempHome {
    let home = TempHome::new(tag);
    home.write_config(&default_cfg_value());
    home
}

fn session_dir_of(home: &TempHome, sid: &str) -> PathBuf {
    home.path.join("sessions").join("wd_l15").join(sid)
}

fn main_wire_of(home: &TempHome, sid: &str) -> PathBuf {
    session_dir_of(home, sid)
        .join("agents")
        .join("main")
        .join("wire.jsonl")
}

fn write_session_disk_state(home: &TempHome, sid: &str, now_ms: i64) -> String {
    let cwd_dir = home.path.join("proj");
    fs::create_dir_all(&cwd_dir).expect("create project cwd");
    let cwd_str = cwd_dir.to_string_lossy().replace('\\', "/");
    let sdir = session_dir_of(home, sid);
    fs::create_dir_all(sdir.join("agents").join("main")).expect("create agent dir");
    write_json(
        &sdir.join("state.json"),
        &json!({"id": sid, "cwd": cwd_str, "createdAt": now_ms, "updatedAt": now_ms}),
    );
    cwd_str
}

fn make_session(
    home: &TempHome,
    sid: &str,
    tokens: Option<i64>,
    event_time_ms: i64,
    now_ms: i64,
) -> String {
    let cwd_str = write_session_disk_state(home, sid, now_ms);
    let mut wire = format!(
        "{}\n",
        json!({"type": "llm.request", "modelAlias": "test/model", "time": event_time_ms - 100})
    );
    if let Some(t) = tokens {
        wire.push_str(
            &json!({"type": "token_counting.measured", "tokens": t, "time": event_time_ms})
                .to_string(),
        );
        wire.push('\n');
    }
    write_text(&main_wire_of(home, sid), &wire);
    let paths = home.paths();
    update_state(&paths, &UpdateOptions::default(), |s| {
        register_session(
            s,
            &paths,
            sid,
            Some(&cwd_str),
            "session-start",
            "disk",
            now_ms,
        )
        .expect("register session");
    })
    .expect("update state")
    .expect("lock acquired");
    cwd_str
}

fn make_session_without_wire(home: &TempHome, sid: &str, now_ms: i64) -> String {
    let cwd_str = write_session_disk_state(home, sid, now_ms);
    let paths = home.paths();
    update_state(&paths, &UpdateOptions::default(), |s| {
        register_session(
            s,
            &paths,
            sid,
            Some(&cwd_str),
            "session-start",
            "disk",
            now_ms,
        )
        .expect("register session");
    })
    .expect("update state")
    .expect("lock acquired");
    cwd_str
}

fn append_token_line(wire_path: &Path, tokens: i64, time_ms: i64) {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(wire_path)
        .expect("open wire append");
    let line = format!(
        "{}\n",
        json!({"type": "token_counting.measured", "tokens": tokens, "time": time_ms})
    );
    f.write_all(line.as_bytes()).expect("append token line");
}

fn set_file_mtime(path: &Path, when: SystemTime) {
    let f = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for set_mtime");
    f.set_modified(when).expect("set_modified");
}

fn patch_sess_extra<F: FnOnce(&mut Session)>(paths: &Paths, sid: &str, f: F) {
    let sid_owned = sid.to_string();
    update_state(paths, &UpdateOptions::default(), move |s| {
        let sess = s
            .sessions
            .get_mut(&sid_owned)
            .expect("session exists in state");
        f(sess);
    })
    .expect("update state")
    .expect("lock acquired");
}

fn read_l15_i64(home: &TempHome, sid: &str, key: &str) -> Option<i64> {
    home.sess_json(sid).get(key).and_then(Value::as_i64)
}

fn l15_keys_of(home: &TempHome, sid: &str) -> Vec<String> {
    home.sess_json(sid)
        .as_object()
        .map(|m| {
            m.keys()
                .filter(|k| k.starts_with("l15_"))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn write_server_files(
    home: &TempHome,
    port: u16,
    host: &str,
    heartbeat_at_ms: i64,
    token: Option<&str>,
) {
    if let Some(t) = token {
        write_text(&home.path.join("server.token"), t);
    }
    write_json(
        &home
            .path
            .join("server")
            .join("instances")
            .join("mock-instance.json"),
        &json!({
            "host": host,
            "port": port,
            "heartbeat_at": heartbeat_at_ms,
            "server_id": "mock-srv-l15",
        }),
    );
}

#[derive(Clone, Debug)]
struct RecordedReq {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RecordedReq {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("request body valid JSON")
    }
}

#[derive(Clone)]
struct MockBehavior {
    get_status: u16,
    get_body: String,
    post_status: u16,
    post_body: String,
    get_delay_ms: u64,
    post_delay_ms: u64,
    close_listener_on_get: bool,
    post_raw_response: Option<String>,
}

impl Default for MockBehavior {
    fn default() -> Self {
        Self {
            get_status: 200,
            get_body: "{\"code\":0,\"data\":{\"id\":\"s\",\"activity\":\"turn\"}}".to_string(),
            post_status: 200,
            post_body: "{\"code\":0,\"data\":{\"ok\":true}}".to_string(),
            get_delay_ms: 0,
            post_delay_ms: 0,
            close_listener_on_get: false,
            post_raw_response: None,
        }
    }
}

struct MockShared {
    behavior: Mutex<MockBehavior>,
    requests: Mutex<Vec<RecordedReq>>,
    connections: AtomicUsize,
}

struct MockServer {
    port: u16,
    shared: Arc<MockShared>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

impl MockServer {
    fn start(behavior: MockBehavior) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock listener");
        let port = listener.local_addr().unwrap().port();
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let shared = Arc::new(MockShared {
            behavior: Mutex::new(behavior),
            requests: Mutex::new(Vec::new()),
            connections: AtomicUsize::new(0),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let close_after_get = Arc::new(AtomicBool::new(false));
        let closed_ack = Arc::new(AtomicBool::new(false));

        // If close_listener_on_get requested, wrap via shared flags passed into accept loop.
        let shared_thread = shared.clone();
        let stop_thread = stop.clone();
        let close_req_t = close_after_get.clone();
        let closed_ack_t = closed_ack.clone();
        let close_flag_enabled = shared.behavior.lock().unwrap().close_listener_on_get;

        // Mark a flag on shared for handler to trigger close: we use a dedicated field in MockShared instead.
        let handle = thread::spawn(move || {
            let listener = listener;
            loop {
                if stop_thread.load(Ordering::SeqCst) {
                    break;
                }
                if close_req_t.load(Ordering::SeqCst) {
                    drop(listener);
                    closed_ack_t.store(true, Ordering::SeqCst);
                    return;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        shared_thread.connections.fetch_add(1, Ordering::SeqCst);
                        let s = shared_thread.clone();
                        let cr = close_req_t.clone();
                        let ca = closed_ack_t.clone();
                        thread::spawn(move || {
                            // Replicate handle_one_conn with close handshake support inline below.
                            handle_one_conn_full(stream, s, cr, ca, close_flag_enabled);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(3));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            port,
            shared,
            stop,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<RecordedReq> {
        self.shared.requests.lock().unwrap().clone()
    }

    fn posts(&self) -> Vec<RecordedReq> {
        self.requests()
            .into_iter()
            .filter(|r| r.method == "POST")
            .collect()
    }

    fn gets(&self) -> Vec<RecordedReq> {
        self.requests()
            .into_iter()
            .filter(|r| r.method == "GET")
            .collect()
    }

    fn post_count(&self) -> usize {
        self.posts().len()
    }

    fn req_count(&self) -> usize {
        self.shared.requests.lock().unwrap().len()
    }

    fn conn_count(&self) -> usize {
        self.shared.connections.load(Ordering::SeqCst)
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_one_conn_full(
    mut stream: TcpStream,
    shared: Arc<MockShared>,
    close_req: Arc<AtomicBool>,
    closed_ack: Arc<AtomicBool>,
    close_enabled: bool,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 128 * 1024 {
            return;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head_text = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head_text.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim().to_string();
            let v = v.trim().to_string();
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.parse::<usize>().unwrap_or(0);
            }
            headers.push((k, v));
        }
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(content_length.min(body.len()));

    let is_post = method == "POST";
    shared.requests.lock().unwrap().push(RecordedReq {
        method,
        path,
        headers,
        body,
    });

    let behavior = shared.behavior.lock().unwrap().clone();
    if !is_post && close_enabled {
        close_req.store(true, Ordering::SeqCst);
        let wait_start = Instant::now();
        while !closed_ack.load(Ordering::SeqCst)
            && wait_start.elapsed() < Duration::from_millis(500)
        {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(
            closed_ack.load(Ordering::SeqCst),
            "listener closed before GET response sent"
        );
    }

    let delay = if is_post {
        behavior.post_delay_ms
    } else {
        behavior.get_delay_ms
    };
    if delay > 0 {
        thread::sleep(Duration::from_millis(delay));
    }
    let (status, resp_body) = if is_post {
        (behavior.post_status, behavior.post_body)
    } else {
        (behavior.get_status, behavior.get_body)
    };
    let head = format!(
        "HTTP/1.1 {} L15Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        resp_body.len()
    );
    if is_post && let Some(raw) = &behavior.post_raw_response {
        let _ = stream.write_all(raw.as_bytes());
        let _ = stream.flush();
        return;
    }
    if stream.write_all(head.as_bytes()).is_ok() {
        let _ = stream.write_all(resp_body.as_bytes());
    }
    let _ = stream.flush();
}

fn assert_zero_network_for_100ms(mock: &MockServer) {
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        mock.conn_count(),
        0,
        "mock server accept() must observe strictly 0 connections"
    );
    assert_eq!(mock.req_count(), 0, "0 HTTP requests");
}

fn payload_post_tool(sid: &str, cwd: &str) -> Value {
    json!({
        "hook_event_name": "PostToolUse",
        "session_id": sid,
        "cwd": cwd,
        "tool_name": "Read",
        "tool_input": {"file_path": "demo.txt"},
        "tool_output": "ok",
    })
}

fn assert_clean_ok(out: &HookOutcome) {
    assert_eq!(out.exit_code, 0, "exit code 0");
    assert!(out.stdout.is_empty(), "stdout empty, got {:?}", out.stdout);
    assert!(out.stderr.is_empty(), "stderr empty, got {:?}", out.stderr);
}

fn sha_of_file(path: &Path) -> String {
    v4_sha256_hex(&fs::read(path).expect("read file for sha"))
}

fn base_inputs(now_ms: i64, pct: Option<f64>) -> L15Inputs {
    L15Inputs {
        has_server_and_token: true,
        project_on: true,
        can_prompt: true,
        subagents_active: false,
        now_ms,
        next_check_at: 0,
        last_steer_at: 0,
        last_steer_band: -1,
        last_compaction_at: 0,
        postcompact_notice_for: 0,
        trace_enabled: true,
        threshold_pct: 50.0,
        reminder_step_pct: 5.0,
        measure: pct.map(|p| L15MeasureSummary {
            tokens: p * 10_000.0,
            pct: Some(p),
            limit_known: true,
            fresh: true,
            age_ms: Some(500.0),
        }),
    }
}

struct FakeShared {
    get_res: TransportResult,
    post_res: Mutex<TransportResult>,
    post_delay_ms: u64,
    gets: Mutex<Vec<String>>,
    posts: Mutex<Vec<(String, Value)>>,
}

#[derive(Clone)]
struct FakeTransport {
    shared: Arc<FakeShared>,
}

impl FakeTransport {
    fn new(get_res: TransportResult, post_res: TransportResult) -> Self {
        Self::with_post_delay(get_res, post_res, 0)
    }

    fn with_post_delay(
        get_res: TransportResult,
        post_res: TransportResult,
        post_delay_ms: u64,
    ) -> Self {
        Self {
            shared: Arc::new(FakeShared {
                get_res,
                post_res: Mutex::new(post_res),
                post_delay_ms,
                gets: Mutex::new(Vec::new()),
                posts: Mutex::new(Vec::new()),
            }),
        }
    }

    fn set_post_res(&self, res: TransportResult) {
        *self.shared.post_res.lock().unwrap() = res;
    }

    fn get_count(&self) -> usize {
        self.shared.gets.lock().unwrap().len()
    }

    fn post_count(&self) -> usize {
        self.shared.posts.lock().unwrap().len()
    }
}

impl L15Transport for FakeTransport {
    fn get(&self, api_path: &str, _timeout_ms: u64) -> TransportResult {
        self.shared.gets.lock().unwrap().push(api_path.to_string());
        self.shared.get_res.clone()
    }

    fn post_json(&self, api_path: &str, body: &Value, _timeout_ms: u64) -> TransportResult {
        if self.shared.post_delay_ms > 0 {
            thread::sleep(Duration::from_millis(self.shared.post_delay_ms));
        }
        self.shared
            .posts
            .lock()
            .unwrap()
            .push((api_path.to_string(), body.clone()));
        self.shared.post_res.lock().unwrap().clone()
    }
}

fn fake_turn_get_ok() -> TransportResult {
    TransportResult::Ok {
        status: 200,
        json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
    }
}

fn fake_steer_ok() -> TransportResult {
    TransportResult::Ok {
        status: 200,
        json: Some(json!({"code": 0, "data": {"ok": true}})),
    }
}

fn fresh_session(paths: &Paths, sid: &str, now_ms: i64) -> Session {
    let mut st = load_state_with_now(paths, now_ms).expect("load_state_with_now");
    st.sessions.remove(sid).expect("session present in state")
}

fn cfg_for(paths: &Paths) -> Config {
    lh_core::load_config(paths).expect("load_config")
}

// ---------------------------------------------------------------------------
// INJ-01 .. INJ-04
// ---------------------------------------------------------------------------

#[test]
fn l15_inj_01_post_tool_use_outcome_unchanged_and_no_stdout_injection() {
    let home = setup_home("inj01");
    let now = now_real_ms();
    let sid = "session_l15_inj01_main";
    let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1000,
        Some("test-token-l15-inj01"),
    );

    let out1 = run_hook(
        "post-tool-use",
        &payload_post_tool(sid, &cwd),
        &home.paths(),
        now,
    );
    assert_clean_ok(&out1);
    assert_eq!(
        mock.post_count(),
        1,
        "L15 delivered one steer via HTTP POST"
    );
    assert!(
        !mock.gets().is_empty(),
        "at least one activity precheck GET issued"
    );

    // Multiple subsequent calls with various clocks also keep external HookOutcome unchanged.
    for dt in [0i64, 100, 6_000, 10_001, 25_000] {
        let o = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            now + dt,
        );
        assert_clean_ok(&o);
    }

    assert_clean_ok(&out1);
    assert!(!out1.stdout.contains("updatedToolOutput"));
    assert!(!out1.stdout.contains("hookSpecificOutput"));
    let posts = mock.posts();
    assert!(
        !posts.is_empty(),
        "positive control: at least one POST sent"
    );
    for p in &posts {
        let b = p.json();
        let obj = b.as_object().expect("body object");
        assert_eq!(obj.len(), 3, "steer body exact 3 top keys: {b}");
        assert!(
            obj.contains_key("content")
                && obj.contains_key("metadata")
                && obj.contains_key("prompt_id")
        );
        assert!(b.get("updatedToolOutput").is_none());
        assert!(b.get("hookSpecificOutput").is_none());
        assert!(b.get("metadata").and_then(Value::as_object).is_some());
        let m = b["metadata"].as_object().unwrap();
        assert!(!m.contains_key("updatedToolOutput") && !m.contains_key("hookSpecificOutput"));
        let s = b.to_string();
        assert!(!s.contains("updatedToolOutput") && !s.contains("hookSpecificOutput"));
    }
}

#[test]
fn l15_inj_02_steer_http_request_contract_and_uri_encoding() {
    let special_sid = "a/b c?d=中#e+f";
    let expected_steer_path = format!(
        "/api/v1/sessions/{}/steer",
        encode_uri_component(special_sid)
    );
    assert_eq!(steer_api_path(special_sid), expected_steer_path);
    assert!(expected_steer_path.contains("%2F"), "slash percent-encoded");
    assert!(expected_steer_path.contains("%20"), "space percent-encoded");
    assert_eq!(
        session_api_path(special_sid),
        format!("/api/v1/sessions/{}", encode_uri_component(special_sid))
    );

    // Direct LhCoreApiTransport against real socket verifies encoded path on the wire.
    let mock_raw = MockServer::start(MockBehavior::default());
    let inst_raw = ServerInstance {
        host: "127.0.0.1".to_string(),
        port: mock_raw.port,
        heartbeat_at: now_real_ms() as f64,
        server_id: Value::Null,
    };
    let raw_token = "test-token-l15-raw-uri";
    let tr = LhCoreApiTransport::new(inst_raw, raw_token.to_string()).expect("loopback transport");
    let body_raw = build_steer_body(
        L15SteerKind::ContextSwitch,
        "hi",
        "lh-l15-test-0123456789abcdef",
    );
    let res = tr.post_json(&steer_api_path(special_sid), &body_raw, 900);
    assert!(matches!(res, TransportResult::Ok { status: 200, .. }));
    let raw_posts = mock_raw.posts();
    assert_eq!(raw_posts.len(), 1);
    assert_eq!(
        raw_posts[0].path, expected_steer_path,
        "wire request-line path uses encode_uri_component"
    );
    assert_eq!(
        raw_posts[0].header("Authorization"),
        Some("Bearer test-token-l15-raw-uri")
    );

    // Full run_hook("post-tool-use") integration contract.
    let home = setup_home("inj02");
    let now = now_real_ms();
    let sid = "session_l15_inj02_abc";
    let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
    let token = "test-token-l15-inj02-secret";
    let mock = MockServer::start(MockBehavior::default());
    write_server_files(&home, mock.port, "127.0.0.1", now - 1000, Some(token));

    let out = run_hook(
        "post-tool-use",
        &payload_post_tool(sid, &cwd),
        &home.paths(),
        now,
    );
    assert_clean_ok(&out);
    let posts = mock.posts();
    assert_eq!(posts.len(), 1, "exactly one POST /steer arrived");
    let req = &posts[0];
    assert_eq!(req.method, "POST");
    assert_eq!(
        req.path,
        format!("/api/v1/sessions/{}/steer", encode_uri_component(sid))
    );
    assert_eq!(
        req.header("Authorization"),
        Some(format!("Bearer {token}").as_str())
    );

    let b = req.json();
    let content = b["content"].as_array().expect("content array");
    assert!(!content.is_empty());
    assert_eq!(content[0]["type"], json!("text"));
    let text = content[0]["text"].as_str().expect("text string");

    let expected_mm = L15MeasureSummary {
        tokens: 820_000.0,
        pct: Some(82.0),
        limit_known: true,
        fresh: true,
        age_ms: Some(1000.0),
    };
    let expected_text = build_context_switch_text(&expected_mm, 50.0, 6, true);
    assert_eq!(
        text, expected_text,
        "injected text equals expected reminder text"
    );

    let pid = b["prompt_id"].as_str().expect("prompt_id string");
    assert!(
        pid.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    );
    assert!((1..=128).contains(&pid.len()));
    assert_eq!(pid, prompt_id_for(sid, L15SteerKind::ContextSwitch, text));
    assert_eq!(b["metadata"]["lighthouse_guard"], json!("l15"));
    assert_eq!(b["metadata"]["kind"], json!("context_switch"));

    for forbidden in [
        "updatedToolOutput",
        "delivery",
        "model",
        "permission_mode",
        "goal_objective",
        "agent_id",
        "thinking",
    ] {
        assert!(
            b.get(forbidden).is_none(),
            "body must not contain {forbidden}"
        );
    }
}

#[test]
fn l15_inj_03_get_activity_precheck_negative_matrix() {
    let base = now_real_ms();
    let sid = "session_l15_inj03";

    let scenarios: Vec<(&str, Option<MockBehavior>, bool)> = vec![
        (
            "activity idle",
            Some(MockBehavior {
                get_body: "{\"code\":0,\"data\":{\"activity\":\"idle\"}}".into(),
                ..Default::default()
            }),
            false,
        ),
        (
            "activity background",
            Some(MockBehavior {
                get_body: "{\"code\":0,\"data\":{\"activity\":\"background\"}}".into(),
                ..Default::default()
            }),
            false,
        ),
        (
            "activity missing",
            Some(MockBehavior {
                get_body: "{\"code\":0,\"data\":{\"id\":\"s\"}}".into(),
                ..Default::default()
            }),
            false,
        ),
        (
            "activity null",
            Some(MockBehavior {
                get_body: "{\"code\":0,\"data\":{\"activity\":null}}".into(),
                ..Default::default()
            }),
            false,
        ),
        (
            "GET http 500",
            Some(MockBehavior {
                get_status: 500,
                get_body: "{\"code\":0,\"data\":{\"activity\":\"turn\"}}".into(),
                ..Default::default()
            }),
            false,
        ),
        (
            "GET code non-zero 40927",
            Some(MockBehavior {
                get_body: "{\"code\":40927,\"data\":{\"activity\":\"turn\"}}".into(),
                ..Default::default()
            }),
            false,
        ),
        (
            "GET body non-JSON",
            Some(MockBehavior {
                get_body: "definitely-not-json".into(),
                ..Default::default()
            }),
            false,
        ),
        (
            "top-level activity without data envelope rejected",
            Some(MockBehavior {
                get_body: "{\"code\":0,\"activity\":\"turn\"}".into(),
                ..Default::default()
            }),
            false,
        ),
        ("GET connection refused (closed port)", None, true),
        (
            "GET delayed 800ms over 600ms timeout",
            Some(MockBehavior {
                get_delay_ms: 800,
                ..Default::default()
            }),
            false,
        ),
    ];
    assert!(scenarios.len() >= 7);

    for (idx, (label, behavior_opt, closed_port)) in scenarios.iter().enumerate() {
        let home = setup_home(&format!("inj03-{idx}"));
        let now = base + (idx as i64) * 10_000_000;
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("l15_last_steer_at", Value::from(123_456i64));
            sess.set_extra("l15_last_steer_band", Value::from(3i64));
        });

        let mock = MockServer::start(behavior_opt.clone().unwrap_or_default());
        let target_port = if *closed_port {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let p = l.local_addr().unwrap().port();
            drop(l);
            p
        } else {
            mock.port
        };
        write_server_files(
            &home,
            target_port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-inj03"),
        );

        let t0 = Instant::now();
        let out = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            now,
        );
        let elapsed = t0.elapsed().as_millis();

        assert_clean_ok(&out);
        assert_eq!(
            mock.post_count(),
            0,
            "scenario [{label}] must reach 0 POST /steer on mock server"
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + L15_FAILURE_BACKOFF_MS),
            "scenario [{label}] writes 15s failure backoff next_check_at"
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_last_steer_at"),
            Some(123_456),
            "scenario [{label}] l15_last_steer_at unchanged"
        );
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(3));
        if *closed_port {
            assert_eq!(
                mock.conn_count(),
                0,
                "closed port scenario cannot touch mock port"
            );
        } else {
            assert!(mock.gets().len() <= 1, "at most one GET issued");
        }
        if label.contains("800ms") {
            assert!(
                elapsed < 2_500,
                "GET timeout bounded well under 2.5s, got {elapsed}ms"
            );
        }
        drop(mock);
    }

    // Unified-entry check: GET Timeout after committed claim rolls back and yields 0 POST.
    let home = setup_home("inj03-fake");
    let now_f = now_real_ms();
    let sid_f = "session_l15_inj03_fake";
    make_session(&home, sid_f, Some(820_000), now_f - 1000, now_f);
    patch_sess_extra(&home.paths(), sid_f, |sess| {
        sess.set_extra("l15_last_steer_at", Value::from(777i64));
        sess.set_extra("l15_last_steer_band", Value::from(-1i64));
    });
    let inputs = base_inputs(now_f, Some(82.0));
    let plan = evaluate_l15(&inputs);
    assert!(matches!(plan, L15Plan::SendSteer { .. }));
    let fake = FakeTransport::new(
        TransportResult::Timeout,
        TransportResult::Ok {
            status: 200,
            json: None,
        },
    );
    let paths_f = home.paths();
    let cfg_f = cfg_for(&paths_f);
    let sess0_f = fresh_session(&paths_f, sid_f, now_f);
    run_l15_with_transport(
        &paths_f,
        sid_f,
        Some(&sess0_f),
        &cfg_f,
        true,
        now_f,
        Some(&fake),
    );
    assert_eq!(fake.get_count(), 1);
    assert_eq!(fake.post_count(), 0, "GET timeout never proceeds to POST");
    assert_eq!(read_l15_i64(&home, sid_f, "l15_last_steer_at"), Some(777));
    assert_eq!(
        read_l15_i64(&home, sid_f, "l15_next_check_at"),
        Some(now_f + L15_FAILURE_BACKOFF_MS)
    );
}

#[test]
fn l15_inj_04_prompt_id_deterministic_and_collision_free() {
    assert_eq!(fnv1a64_hex(b""), "cbf29ce484222325");
    assert_eq!(fnv1a64_hex(b"a"), "af63dc4c8601ec8c");
    assert_eq!(fnv1a64_hex(b"foobar"), "85944171f73967e8");

    let t1 = build_context_switch_text(
        &L15MeasureSummary {
            tokens: 809_000.0,
            pct: Some(80.9),
            limit_known: true,
            fresh: false,
            age_ms: Some(2_378_300.0),
        },
        50.0,
        6,
        true,
    );
    let pid_a = prompt_id_for("session_x", L15SteerKind::ContextSwitch, &t1);
    let pid_b = prompt_id_for("session_x", L15SteerKind::ContextSwitch, &t1);
    assert_eq!(pid_a, pid_b);
    let body1 = build_steer_body(L15SteerKind::ContextSwitch, &t1, &pid_a);
    let body2 = build_steer_body(L15SteerKind::ContextSwitch, &t1, &pid_b);
    assert_eq!(
        serde_json::to_string(&body1).unwrap(),
        serde_json::to_string(&body2).unwrap(),
        "identical body JSON serialization bytes"
    );
    let s = serde_json::to_string(&body1).unwrap();
    let pc = s.find("\"content\"").unwrap();
    let pm = s.find("\"metadata\"").unwrap();
    let pp = s.find("\"prompt_id\"").unwrap();
    assert!(
        pc < pm && pm < pp,
        "deterministic key order in serialized body"
    );

    // Different age second or pct changes prompt_id.
    let t_age2 = t1.replace("2378s", "2379s");
    assert_ne!(t_age2, t1, "precondition: age string changed");
    assert_ne!(
        prompt_id_for("session_x", L15SteerKind::ContextSwitch, &t_age2),
        pid_a
    );
    let t_pct2 = t1.replace("80.9%", "81.0%");
    assert_ne!(t_pct2, t1);
    assert_ne!(
        prompt_id_for("session_x", L15SteerKind::ContextSwitch, &t_pct2),
        pid_a
    );
    // Same text but different kind -> different prompt_id (kind in hash material).
    assert_ne!(
        prompt_id_for("session_x", L15SteerKind::PostCompactVerify, &t1),
        pid_a
    );

    // 200 inputs (150 distinct texts + 50 duplicate texts) -> exact uniqueness & bijection.
    let mut texts: Vec<String> = Vec::new();
    for i in 0..150 {
        texts.push(format!(
            "测试文案样本 #{i} pct={:.1}% age={}s",
            50.0 + i as f64 * 0.1,
            10 + i
        ));
    }
    for i in 0..50 {
        texts.push(texts[i].clone());
    }
    assert_eq!(texts.len(), 200);
    let mut pid_set = HashSet::new();
    let mut map: HashMap<String, String> = HashMap::new();
    for tx in texts.iter() {
        let pid = prompt_id_for("session_idem", L15SteerKind::ContextSwitch, tx);
        assert!(
            pid.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        );
        assert!(pid.len() <= 128);
        if let Some(prev_text) = map.get(&pid) {
            assert_eq!(
                prev_text, tx,
                "same prompt_id must imply identical text (no 40927 risk)"
            );
        }
        map.insert(pid.clone(), tx.clone());
        pid_set.insert(pid);
    }
    assert_eq!(
        pid_set.len(),
        150,
        "150 distinct texts produce 150 distinct prompt_ids, 0 collisions"
    );

    // 50 pairs: 25 equal-text pairs and 25 different-text pairs, check id equality <=> text equality.
    for k in 0..25usize {
        let a = k;
        let b = 150 + k; // duplicate of texts[k]
        let pa = prompt_id_for("s", L15SteerKind::ContextSwitch, &texts[a]);
        let pb = prompt_id_for("s", L15SteerKind::ContextSwitch, &texts[b]);
        assert_eq!(pa == pb, texts[a] == texts[b]);
        assert_eq!(pa, pb);

        let c = (k * 7 + 3) % 150;
        let d = (k * 13 + 91) % 150;
        let (c, d) = if c != d { (c, d) } else { (c, (d + 1) % 150) };
        let pc = prompt_id_for("s", L15SteerKind::ContextSwitch, &texts[c]);
        let pd = prompt_id_for("s", L15SteerKind::ContextSwitch, &texts[d]);
        assert_eq!(pc == pd, texts[c] == texts[d]);
        assert_ne!(pc, pd);
    }

    // Long 200-char session_id boundary and unsafe chars replaced.
    let long_sid: String = "会话/abc-XYZ_".repeat(20).chars().take(200).collect();
    assert_eq!(long_sid.chars().count(), 200);
    let p_long = prompt_id_for(&long_sid, L15SteerKind::PostCompactVerify, "body");
    assert!(p_long.len() <= 128);
    assert!(p_long.len() <= 48);
    assert!(p_long.starts_with("lh-l15-"));
    assert!(
        p_long
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    );
    let frag = safe_session_id_fragment(&long_sid);
    assert_eq!(frag.len(), 24);
    assert!(
        frag.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    );
    assert_eq!(safe_session_id_fragment(""), "_");
}

// ---------------------------------------------------------------------------
// THR-01 .. THR-02
// ---------------------------------------------------------------------------

#[test]
fn l15_thr_01_threshold_tiers_truth_table() {
    let now = 1_000_000i64;
    // 49.9 -> NoSteer
    match evaluate_l15(&base_inputs(now, Some(49.9))) {
        L15Plan::NoSteer {
            next_check_at,
            clear_band,
        } => {
            assert_eq!(next_check_at, now + L15_CHECK_INTERVAL_MS);
            assert!(!clear_band);
        }
        other => panic!("49.9 should be NoSteer, got {other:?}"),
    }

    // 50.0 -> Normal SendSteer
    match evaluate_l15(&base_inputs(now, Some(50.0))) {
        L15Plan::SendSteer {
            kind,
            text,
            band_for_stamp,
            next_check_at,
            reset_band,
        } => {
            assert_eq!(kind, L15SteerKind::ContextSwitch);
            assert_eq!(band_for_stamp, 0);
            assert!(!reset_band);
            assert_eq!(next_check_at, now + L15_CHECK_INTERVAL_MS);
            assert!(text.starts_with(L15_REMINDER_MARKER));
            assert!(text.contains("50.0"));
            assert!(text.contains("换窗提示"));
            assert!(!text.contains("紧急换窗"));
            assert!(!text.contains("优先交班"));
        }
        other => panic!("50.0 should be SendSteer, got {other:?}"),
    }

    // 69.9 -> Normal (band = floor(19.9/5)=3)
    match evaluate_l15(&base_inputs(now, Some(69.9))) {
        L15Plan::SendSteer {
            text,
            band_for_stamp,
            ..
        } => {
            assert_eq!(band_for_stamp, 3);
            assert!(text.contains("69.9"));
            assert!(text.contains("（换窗提示）"));
            assert!(!text.contains("优先交班"));
        }
        other => panic!("69.9 should SendSteer, got {other:?}"),
    }

    // 70.0 and 79.9 -> Elevated containing 暂停 and 优先
    for p in [70.0, 79.9] {
        match evaluate_l15(&base_inputs(now, Some(p))) {
            L15Plan::SendSteer {
                text,
                band_for_stamp,
                ..
            } => {
                assert_eq!(band_for_stamp, (((p - 50.0) / 5.0).floor()).max(0.0) as i64);
                assert!(text.contains("暂停"), "Elevated {p} has 暂停");
                assert!(text.contains("优先"), "Elevated {p} has 优先");
                assert!(text.contains(&format!("{p:.1}")));
            }
            other => panic!("{p} should SendSteer Elevated, got {other:?}"),
        }
    }

    // 80.0 -> Urgent strong wording with 紧急 and 停止
    match evaluate_l15(&base_inputs(now, Some(80.0))) {
        L15Plan::SendSteer {
            text,
            band_for_stamp,
            ..
        } => {
            assert_eq!(band_for_stamp, 6);
            assert!(text.contains("紧急"));
            assert!(text.contains("停止"));
            assert!(text.contains("立刻停止新工作与开新子代理"));
            assert!(text.contains("80.0"));
        }
        other => panic!("80.0 should SendSteer Urgent, got {other:?}"),
    }

    // threshold_pct=40.0: 40.0 fires, 39.9 does not
    let mut t40 = base_inputs(now, Some(40.0));
    t40.threshold_pct = 40.0;
    assert!(matches!(evaluate_l15(&t40), L15Plan::SendSteer { .. }));
    t40.measure = Some(L15MeasureSummary {
        tokens: 399_000.0,
        pct: Some(39.9),
        limit_known: true,
        fresh: true,
        age_ms: Some(100.0),
    });
    assert!(matches!(evaluate_l15(&t40), L15Plan::NoSteer { .. }));

    // limit_known=false, pct=None, measure=None never emit threshold steer
    let mut m1 = base_inputs(now, Some(85.0));
    if let Some(mm) = &mut m1.measure {
        mm.limit_known = false;
    }
    assert!(matches!(evaluate_l15(&m1), L15Plan::NoSteer { .. }));
    let m2 = base_inputs(now, None);
    assert!(matches!(evaluate_l15(&m2), L15Plan::NoSteer { .. }));
    let mut m3 = base_inputs(now, Some(85.0));
    m3.measure = None;
    assert!(matches!(evaluate_l15(&m3), L15Plan::NoSteer { .. }));

    // Non-finite / non-positive reminder_step_pct falls back to 5.0 (band matches 5.0).
    let mut ms = base_inputs(now, Some(60.0));
    ms.reminder_step_pct = 0.0;
    let p_step0 = evaluate_l15(&ms);
    ms.reminder_step_pct = f64::NAN;
    let p_step_nan = evaluate_l15(&ms);
    assert_eq!(p_step0, p_step_nan);
    let mut ref5 = ms.clone();
    ref5.reminder_step_pct = 5.0;
    assert_eq!(p_step0, evaluate_l15(&ref5));
    assert_eq!(p_step_nan, evaluate_l15(&ref5));
    let mut ms58 = base_inputs(now, Some(58.0));
    ms58.reminder_step_pct = 0.0;
    match evaluate_l15(&ms58) {
        L15Plan::SendSteer { band_for_stamp, .. } => assert_eq!(band_for_stamp, 1),
        other => panic!("58.0 with fallback step should SendSteer band 1, got {other:?}"),
    }
    let mut ref4_58 = base_inputs(now, Some(58.0));
    ref4_58.reminder_step_pct = 4.0;
    match evaluate_l15(&ref4_58) {
        L15Plan::SendSteer { band_for_stamp, .. } => assert_eq!(band_for_stamp, 2),
        other => panic!("58.0 with explicit step 4.0 should SendSteer band 2, got {other:?}"),
    }
}

#[test]
fn l15_thr_02_cached_estimate_breaks_five_min_silence_with_honest_label() {
    // Pure function with exact taskbook numbers.
    let now = 5_000_000i64;
    let mut cached_in = base_inputs(now, Some(80.9));
    cached_in.measure = Some(L15MeasureSummary {
        tokens: 809_000.0,
        pct: Some(80.9),
        limit_known: true,
        fresh: false,
        age_ms: Some(2_378_300.0),
    });
    match evaluate_l15(&cached_in) {
        L15Plan::SendSteer { kind, text, .. } => {
            assert_eq!(kind, L15SteerKind::ContextSwitch);
            assert!(text.contains("缓存估算"));
            assert!(text.contains("2378s"), "age_s 2378 embedded: {text}");
            assert!(
                !text.contains("新鲜实测"),
                "cached estimate never claims fresh measured"
            );
        }
        other => panic!("cached estimate should trigger SendSteer, got {other:?}"),
    }

    let fresh_in = base_inputs(now, Some(80.9));
    match evaluate_l15(&fresh_in) {
        L15Plan::SendSteer { text, .. } => {
            assert!(text.contains("新鲜实测"));
            assert!(!text.contains("缓存估算"));
        }
        other => panic!("fresh should SendSteer, got {other:?}"),
    }

    // End-to-end measure_session integration: wire last token event is ~39.6 minutes old
    // (now - measured_time = 2_378_300 ms -> m.fresh=false under 5-minute freshness window),
    // yet post-tool-use L15 still sends a cached-estimate /steer with honest label.
    let home = setup_home("thr02-e2e");
    let now_ms = now_real_ms();
    let sid = "session_l15_thr02_cached";
    let old_time = now_ms - 2_378_300;
    let cwd = make_session(&home, sid, Some(809_000), old_time, now_ms);
    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now_ms - 1000,
        Some("test-token-thr02"),
    );

    let m_check = lh_core::measure::measure_session(
        &home.paths(),
        sid,
        &lh_core::load_config(&home.paths()).unwrap(),
        None,
        now_ms,
    )
    .expect("measure_session returns Some from wire");
    assert_eq!(m_check.pct, Some(80.9));
    assert!(
        !m_check.fresh,
        "real measure_session reports fresh=false past 5min freshness_ms"
    );
    assert!(m_check.age_ms.unwrap() >= 2_378_300.0);

    let out = run_hook(
        "post-tool-use",
        &payload_post_tool(sid, &cwd),
        &home.paths(),
        now_ms,
    );
    assert_clean_ok(&out);
    let posts = mock.posts();
    assert_eq!(
        posts.len(),
        1,
        "cached pct>threshold steer delivered via /steer despite >5min stale"
    );
    let text = posts[0].json()["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(text.contains("缓存估算"));
    assert!(text.contains("2378s"), "exact age seconds label: {text}");
    assert!(!text.contains("新鲜实测"));
    assert!(text.starts_with(L15_REMINDER_MARKER));
}

// ---------------------------------------------------------------------------
// CD-01 .. CD-04
// ---------------------------------------------------------------------------

#[test]
fn l15_cd_01_cooldown_and_band_transition_truth_table() {
    let now = 10_000_000i64;
    let with_prev = |pct: f64, last_steer_at: i64, prev_band: i64| -> L15Inputs {
        let mut i = base_inputs(now, Some(pct));
        i.last_steer_at = last_steer_at;
        i.last_steer_band = prev_band;
        i
    };

    // 1. last_steer_at = 0 first send always fires.
    match evaluate_l15(&with_prev(50.0, 0, 0)) {
        L15Plan::SendSteer {
            kind,
            band_for_stamp,
            ..
        } => {
            assert_eq!(kind, L15SteerKind::ContextSwitch);
            assert_eq!(band_for_stamp, 0);
        }
        other => panic!("first send should fire, got {other:?}"),
    }

    // 2. Normal min_gap = 30,000ms: gap-1 no even with higher band; exact gap yes.
    assert!(matches!(
        evaluate_l15(&with_prev(56.0, now - 29_999, 0)),
        L15Plan::NoSteer { .. }
    ));
    match evaluate_l15(&with_prev(56.0, now - 30_000, 0)) {
        L15Plan::SendSteer { band_for_stamp, .. } => assert_eq!(band_for_stamp, 1),
        other => panic!("30,000ms higher band should fire, got {other:?}"),
    }

    // 3. Same band normal repeat = 120,000ms: 119,999 no, 120,000 yes.
    assert!(matches!(
        evaluate_l15(&with_prev(51.0, now - 119_999, 0)),
        L15Plan::NoSteer { .. }
    ));
    assert!(matches!(
        evaluate_l15(&with_prev(51.0, now - 120_000, 0)),
        L15Plan::SendSteer { .. }
    ));

    // 4. Urgent (pct=82): min_gap = 20,000 for band upgrade; repeat = 45,000 for same band.
    assert!(matches!(
        evaluate_l15(&with_prev(82.0, now - 19_999, 5)),
        L15Plan::NoSteer { .. }
    ));
    match evaluate_l15(&with_prev(82.0, now - 20_000, 5)) {
        L15Plan::SendSteer {
            text,
            band_for_stamp,
            ..
        } => {
            assert_eq!(band_for_stamp, 6);
            assert!(text.contains("紧急"));
        }
        other => panic!("urgent upgrade at 20,000ms should fire, got {other:?}"),
    }
    assert!(matches!(
        evaluate_l15(&with_prev(82.0, now - 44_999, 6)),
        L15Plan::NoSteer { .. }
    ));
    assert!(matches!(
        evaluate_l15(&with_prev(82.0, now - 45_000, 6)),
        L15Plan::SendSteer { .. }
    ));

    // Constant value assertions (explicitly pinned contract constants).
    assert_eq!(L15_CHECK_INTERVAL_MS, 5_000);
    assert_eq!(L15_FAILURE_BACKOFF_MS, 15_000);
    assert_eq!(L15_STEER_MIN_GAP_NORMAL_MS, 30_000);
    assert_eq!(L15_STEER_MIN_GAP_URGENT_MS, 20_000);
    assert_eq!(L15_STEER_REPEAT_NORMAL_MS, 120_000);
    assert_eq!(L15_STEER_REPEAT_URGENT_MS, 45_000);
    assert_eq!(L15_MARKER_START_GRACE_MS, 10_000);
    assert_eq!(L15_POSTCOMPACT_MIN_SPACING_MS, 5_000);
    assert_eq!(L15_HTTP_GET_TIMEOUT_MS, 600);
    assert_eq!(L15_HTTP_POST_TIMEOUT_MS, 900);

    // 5. l15_last_steer_band = -1 (previous was post-compact reminder) sends immediately after min_gap.
    assert!(matches!(
        evaluate_l15(&with_prev(51.0, now - 29_999, -1)),
        L15Plan::NoSteer { .. }
    ));
    assert!(matches!(
        evaluate_l15(&with_prev(51.0, now - 30_000, -1)),
        L15Plan::SendSteer { .. }
    ));

    // 6. last_steer_at in the future (clock rollback) -> gap_ok false -> no send even if band higher.
    let mut future_last = with_prev(85.0, now + 1_000, 0);
    future_last.next_check_at = 0;
    assert!(matches!(
        evaluate_l15(&future_last),
        L15Plan::NoSteer { clear_band, .. } if !clear_band
    ));

    // 7. next_check_at gating produces Skip with no writes.
    let mut gate = base_inputs(now, Some(85.0));
    gate.next_check_at = now + 1;
    assert_eq!(evaluate_l15(&gate), L15Plan::Skip);
}

#[test]
fn l15_cd_02_state_writeback_backoff_and_cooldown_integration() {
    // (1) Successful SentOk and cooldown window zero-IO verification.
    {
        let home = setup_home("cd02-ok");
        let now = now_real_ms();
        let sid = "session_l15_cd02_ok";
        let cwd = make_session(&home, sid, Some(555_000), now - 1000, now);
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-cd02"),
        );

        let before_goal = home.sess_json(sid)["goal_id"].clone();
        let out1 = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            now,
        );
        assert_clean_ok(&out1);
        assert_eq!(mock.post_count(), 1);
        assert_eq!(mock.gets().len(), 1);
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_at"), Some(now));
        assert_eq!(
            read_l15_i64(&home, sid, "l15_last_steer_band"),
            Some(1),
            "pct=55.5 -> band=1"
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + 5_000)
        );

        let state_bytes_after_1 =
            fs::read(home.path.join("lighthouse").join("state.json")).unwrap();
        let reqs_after_1 = mock.req_count();
        assert_eq!(reqs_after_1, 2, "1 GET + 1 POST total");

        // Inside cooldown (now + 1_000): zero new GET/POST, state.json byte-identical.
        let out2 = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            now + 1_000,
        );
        assert_clean_ok(&out2);
        assert_eq!(
            mock.req_count(),
            reqs_after_1,
            "0 new HTTP requests in cooldown"
        );
        let state_bytes_after_2 =
            fs::read(home.path.join("lighthouse").join("state.json")).unwrap();
        assert_eq!(
            state_bytes_after_1, state_bytes_after_2,
            "state.json unchanged in cooldown"
        );
        assert_eq!(home.sess_json(sid)["goal_id"], before_goal);
    }

    // (2) POST delayed response triggers 900ms timeout -> timeout-after-send normal cooldown.
    {
        let home = setup_home("cd02-timeout");
        let now = now_real_ms();
        let sid = "session_l15_cd02_timeout";
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        let mock = MockServer::start(MockBehavior {
            post_delay_ms: 1_500,
            ..Default::default()
        });
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-cd02"),
        );

        let t0 = Instant::now();
        let out = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            now,
        );
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        assert_clean_ok(&out);
        assert!(
            (800..=2_400).contains(&elapsed_ms),
            "POST socket timeout around 900ms (not waiting full 1500ms), got {elapsed_ms}ms"
        );
        let log_txt = home.monitor_log();
        assert!(
            log_txt.contains("l15-steer timeout-after-send"),
            "timeout log present: {log_txt}"
        );
        assert!(
            !log_txt.contains("l15-steer failed"),
            "no failed log for timeout"
        );

        assert_eq!(
            read_l15_i64(&home, sid, "l15_last_steer_at"),
            Some(now),
            "last_steer_at updated on timeout"
        );
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(6));
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + 5_000)
        );

        let req_count_now = mock.req_count();
        assert_eq!(
            req_count_now, 2,
            "GET and POST both reached mock before sleep"
        );
        let out_next = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            now + 1_000,
        );
        assert_clean_ok(&out_next);
        assert_eq!(
            mock.req_count(),
            req_count_now,
            "no immediate retransmission after timeout"
        );
    }

    // (3) Connection refused on POST (listener closed before GET response returned) -> Failed backoff.
    {
        let home = setup_home("cd02-connrefused");
        let now = now_real_ms();
        let sid = "session_l15_cd02_connrefused";
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("l15_last_steer_at", Value::from(777i64));
            sess.set_extra("l15_last_steer_band", Value::from(-1i64));
        });
        let mock = MockServer::start(MockBehavior {
            close_listener_on_get: true,
            ..Default::default()
        });
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-cd02"),
        );

        // Real-socket observation on this Winsock scenario: listener dropped but GET accepted child
        // socket still closing keeps port reference -> POST SYN times out at 900ms (connect timeout),
        // which §4.6 classifies as TimeoutAfterSend (never immediate storm retry).
        let out = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            now,
        );
        assert_clean_ok(&out);
        assert_eq!(mock.gets().len(), 1, "GET succeeded and reached mock");
        assert_eq!(mock.post_count(), 0, "0 POST requests reached server");
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_at"), Some(now));
        assert!(
            home.monitor_log().contains("l15-steer timeout-after-send"),
            "connect timeout classified as timeout-after-send"
        );

        // Full run_hook over real socket for non-timeout Err -> Failed branch:
        // mock POST replies with malformed HTTP status line, api_http parse_head returns non-timeout Err,
        // LhCoreApiTransport maps it to TransportResult::Failed (not Timeout).
        // (Note: this host network stack drops SYN to closed loopback ports silently so TCP connect to a
        // dead port times out rather than returning ECONNREFUSED; connection-refused Err text is also
        // exercised via FakeTransport immediately below.)
        {
            let home_r = setup_home("cd02-non-timeout-socket");
            let now_r = now_real_ms();
            let sid_r = "session_l15_cd02_non_timeout";
            let cwd_r = make_session(&home_r, sid_r, Some(820_000), now_r - 1000, now_r);
            patch_sess_extra(&home_r.paths(), sid_r, |sess| {
                sess.set_extra("l15_last_steer_at", Value::from(777i64));
                sess.set_extra("l15_last_steer_band", Value::from(-1i64));
            });
            let mock_r = MockServer::start(MockBehavior {
                post_raw_response: Some("HTTP/1.1 NOT_A_STATUS\r\n\r\n".to_string()),
                ..Default::default()
            });
            write_server_files(
                &home_r,
                mock_r.port,
                "127.0.0.1",
                now_r - 1000,
                Some("test-token-non-timeout"),
            );
            let out_r = run_hook(
                "post-tool-use",
                &payload_post_tool(sid_r, &cwd_r),
                &home_r.paths(),
                now_r,
            );
            assert_clean_ok(&out_r);
            assert_eq!(
                mock_r.post_count(),
                1,
                "POST reached mock and got malformed status"
            );
            assert_eq!(
                read_l15_i64(&home_r, sid_r, "l15_last_steer_at"),
                Some(777),
                "Failed never updates l15_last_steer_at"
            );
            assert_eq!(
                read_l15_i64(&home_r, sid_r, "l15_last_steer_band"),
                Some(-1)
            );
            assert_eq!(
                read_l15_i64(&home_r, sid_r, "l15_next_check_at"),
                Some(now_r + L15_FAILURE_BACKOFF_MS),
                "Failed writes now_ms + 15_000 backoff"
            );
            let log_r = home_r.monitor_log();
            assert!(
                log_r.contains("l15-steer failed"),
                "log has l15-steer failed: {log_r}"
            );
            assert!(!log_r.contains("l15-steer timeout-after-send"));
        }

        // Full orchestration via FakeTransport injecting that non-timeout Failed result after GET turn:
        // verify Failed rollback state writeback and log exact requirements via unified entry.
        let home2 = setup_home("cd02-connrefused-failed");
        let now2 = now_real_ms();
        let sid2 = "session_l15_cd02_cr_failed";
        make_session(&home2, sid2, Some(820_000), now2 - 1000, now2);
        patch_sess_extra(&home2.paths(), sid2, |sess| {
            sess.set_extra("l15_last_steer_at", Value::from(777i64));
            sess.set_extra("l15_last_steer_band", Value::from(-1i64));
        });
        let inputs2 = base_inputs(now2, Some(82.0));
        let plan2 = evaluate_l15(&inputs2);
        assert!(matches!(plan2, L15Plan::SendSteer { .. }));
        let fake_failed = FakeTransport::new(
            TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
            },
            TransportResult::Failed("连接被拒绝 (os error 10061)".to_string()),
        );
        let paths2 = home2.paths();
        let cfg2 = cfg_for(&paths2);
        let sess0_2 = fresh_session(&paths2, sid2, now2);
        run_l15_with_transport(
            &paths2,
            sid2,
            Some(&sess0_2),
            &cfg2,
            true,
            now2,
            Some(&fake_failed),
        );
        assert_eq!(fake_failed.get_count(), 1);
        assert_eq!(fake_failed.post_count(), 1);
        assert_eq!(
            read_l15_i64(&home2, sid2, "l15_last_steer_at"),
            Some(777),
            "l15_last_steer_at unchanged on Failed"
        );
        assert_eq!(read_l15_i64(&home2, sid2, "l15_last_steer_band"), Some(-1));
        assert_eq!(
            read_l15_i64(&home2, sid2, "l15_next_check_at"),
            Some(now2 + L15_FAILURE_BACKOFF_MS)
        );
        let log2 = home2.monitor_log();
        assert!(
            log2.contains("l15-steer failed"),
            "failed log present: {log2}"
        );
        assert!(!log2.contains("l15-steer timeout-after-send"));
    }

    // (4) HTTP 200 but JSON code 40927 -> Failed handling (no last_steer_at update, 15s backoff).
    {
        let home = setup_home("cd02-40927");
        let now = now_real_ms();
        let sid = "session_l15_cd02_40927";
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("l15_last_steer_at", Value::from(777i64));
            sess.set_extra("l15_last_steer_band", Value::from(-1i64));
        });
        let mock = MockServer::start(MockBehavior {
            post_status: 200,
            post_body: "{\"code\":40927,\"msg\":\"prompt.id_conflict\"}".to_string(),
            ..Default::default()
        });
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-cd02"),
        );

        let out = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            now,
        );
        assert_clean_ok(&out);
        assert_eq!(
            mock.post_count(),
            1,
            "POST really arrived and got code 40927 response"
        );
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_at"), Some(777));
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(-1));
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + 15_000)
        );
        let log_txt = home.monitor_log();
        assert!(log_txt.contains("l15-steer failed") && log_txt.contains("status=200"));
    }

    // (5) Non-JSON HTTP 200 (json None) and TransportFailed via FakeTransport -> Failed rollback;
    //     code omitted or null with 2xx object JSON -> SentOk (all via unified entry).
    {
        let home = setup_home("cd02-fake");
        let sid = "session_l15_cd02_fake";
        let now = now_real_ms();
        make_session(&home, sid, Some(520_000), now - 1000, now);

        for bad_post in [
            TransportResult::Ok {
                status: 200,
                json: None,
            },
            TransportResult::Ok {
                status: 200,
                json: Some(json!("plain string")),
            },
            TransportResult::Ok {
                status: 503,
                json: Some(json!({"code": 0})),
            },
            TransportResult::Failed("connection reset".to_string()),
        ] {
            patch_sess_extra(&home.paths(), sid, |sess| {
                sess.set_extra("l15_last_steer_at", Value::from(42i64));
                sess.set_extra("l15_last_steer_band", Value::from(-1i64));
                sess.extra.remove("l15_next_check_at");
            });
            let inputs = base_inputs(now, Some(52.0));
            let plan = evaluate_l15(&inputs);
            assert!(matches!(plan, L15Plan::SendSteer { .. }));
            let fake = FakeTransport::new(fake_turn_get_ok(), bad_post);
            let paths = home.paths();
            let cfg = cfg_for(&paths);
            let sess0 = fresh_session(&paths, sid, now);
            run_l15_with_transport(&paths, sid, Some(&sess0), &cfg, true, now, Some(&fake));
            assert_eq!(fake.get_count(), 1);
            assert_eq!(fake.post_count(), 1);
            assert_eq!(
                read_l15_i64(&home, sid, "l15_last_steer_at"),
                Some(42),
                "Failed never updates last_steer_at"
            );
            assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(-1));
            assert_eq!(
                read_l15_i64(&home, sid, "l15_next_check_at"),
                Some(now + 15_000)
            );
        }

        // code omitted and code null accepted
        for ok_json in [
            json!({"data": {"ok": true}}),
            json!({"code": null, "data": {"ok": true}}),
        ] {
            patch_sess_extra(&home.paths(), sid, |sess| {
                sess.set_extra("l15_last_steer_at", Value::from(42i64));
                sess.set_extra("l15_last_steer_band", Value::from(-1i64));
                sess.set_extra("l15_next_check_at", Value::from(0));
            });
            let fake = FakeTransport::new(
                fake_turn_get_ok(),
                TransportResult::Ok {
                    status: 200,
                    json: Some(ok_json),
                },
            );
            let paths = home.paths();
            let cfg = cfg_for(&paths);
            let sess0 = fresh_session(&paths, sid, now);
            run_l15_with_transport(&paths, sid, Some(&sess0), &cfg, true, now, Some(&fake));
            assert_eq!(fake.get_count(), 1);
            assert_eq!(fake.post_count(), 1);
            assert_eq!(
                read_l15_i64(&home, sid, "l15_last_steer_at"),
                Some(now),
                "code omitted/null accepted as success"
            );
        }
    }
}

struct HeldStateLockGuard {
    paths: Paths,
    owner: Option<String>,
}

impl HeldStateLockGuard {
    fn acquire(paths: &Paths, timeout_ms: i64) -> Self {
        let owner = acquire_state_lock(paths, timeout_ms)
            .expect("acquire_state_lock result")
            .expect("state lock acquired");
        Self {
            paths: paths.clone(),
            owner: Some(owner),
        }
    }
}

impl Drop for HeldStateLockGuard {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            release_state_lock(&self.paths, &owner);
        }
    }
}

#[test]
fn l15_cd_03_parallel_post_tool_use_atomic_claim_single_steer() {
    let mut total_fake_posts = 0usize;
    let mut total_fake_gets = 0usize;
    for round in 0..10u32 {
        let home = setup_home(&format!("cd03-fake-r{round}"));
        let now = now_real_ms();
        let sid = format!("session_l15_cd03_fake_r{round}");
        make_session(&home, &sid, Some(820_000), now - 1000, now);
        let paths = home.paths();
        let cfg = cfg_for(&paths);
        let sess0 = fresh_session(&paths, &sid, now);
        assert_eq!(read_l15_i64(&home, &sid, "l15_next_check_at"), None);
        let fake = FakeTransport::with_post_delay(fake_turn_get_ok(), fake_steer_ok(), 30);
        let barrier = Barrier::new(8);
        thread::scope(|s| {
            for _ in 0..8 {
                let fake_t = fake.clone();
                let paths_t = paths.clone();
                let sid_t = sid.clone();
                let sess_ref = &sess0;
                let cfg_ref = &cfg;
                let bar_ref = &barrier;
                s.spawn(move || {
                    bar_ref.wait();
                    run_l15_with_transport(
                        &paths_t,
                        &sid_t,
                        Some(sess_ref),
                        cfg_ref,
                        true,
                        now,
                        Some(&fake_t),
                    );
                });
            }
        });
        let pc = fake.post_count();
        let gc = fake.get_count();
        assert_eq!(
            pc, 1,
            "round {round}: exactly 1 POST across 8 threads, got {pc}"
        );
        assert_eq!(
            gc, 1,
            "round {round}: exactly 1 GET across 8 threads, got {gc}"
        );
        assert_eq!(read_l15_i64(&home, &sid, "l15_last_steer_at"), Some(now));
        assert_eq!(read_l15_i64(&home, &sid, "l15_last_steer_band"), Some(6));
        assert_eq!(
            read_l15_i64(&home, &sid, "l15_next_check_at"),
            Some(now + L15_CHECK_INTERVAL_MS)
        );
        total_fake_posts += pc;
        total_fake_gets += gc;
        println!("CD03_FAKE_ROUND round={round} post_count={pc} get_count={gc} last_steer_band=6");
    }
    assert_eq!(
        total_fake_posts, 10,
        "10 rounds produce exactly 10 steers in total"
    );
    assert_eq!(
        total_fake_gets, 10,
        "10 rounds produce exactly 10 GETs in total"
    );

    for round in 0..2u32 {
        let home = setup_home(&format!("cd03-sock-r{round}"));
        let now = now_real_ms();
        let sid = format!("session_l15_cd03_sock_r{round}");
        let cwd = make_session(&home, &sid, Some(820_000), now - 1000, now);
        let mock = MockServer::start(MockBehavior {
            post_delay_ms: 30,
            ..Default::default()
        });
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-cd03-socket"),
        );
        let paths = home.paths();
        let barrier = Barrier::new(8);
        thread::scope(|s| {
            for _ in 0..8 {
                let paths_t = paths.clone();
                let cwd_t = cwd.clone();
                let sid_t = sid.clone();
                let bar_ref = &barrier;
                s.spawn(move || {
                    bar_ref.wait();
                    let payload = payload_post_tool(&sid_t, &cwd_t);
                    let out = run_hook("post-tool-use", &payload, &paths_t, now);
                    assert_clean_ok(&out);
                });
            }
        });
        assert_eq!(
            mock.post_count(),
            1,
            "socket round {round}: exactly 1 POST /steer arrived"
        );
        assert_eq!(
            mock.gets().len(),
            1,
            "socket round {round}: exactly 1 GET precheck arrived"
        );
        assert_eq!(read_l15_i64(&home, &sid, "l15_last_steer_at"), Some(now));
        assert_eq!(read_l15_i64(&home, &sid, "l15_last_steer_band"), Some(6));
        println!(
            "CD03_SOCKET_ROUND round={round} post_count={} get_count={} run_hook_clean_ok=1",
            mock.post_count(),
            mock.gets().len()
        );
    }
}

#[test]
fn l15_cd_04_claim_failed_rollback_and_lock_timeout_abort() {
    // (1) POST non-timeout Failed rolls back all three prev fields + 15s backoff, then retries at +15s.
    {
        let home = setup_home("cd04-fail-retry");
        let now = now_real_ms();
        let sid = "session_l15_cd04_retry";
        make_session(&home, sid, Some(820_000), now - 1000, now);
        let prev_steer = now - 1_000_000;
        let prev_band = 2i64;
        let prev_pc_for = 777_000i64;
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("l15_last_steer_at", Value::from(prev_steer));
            sess.set_extra("l15_last_steer_band", Value::from(prev_band));
            sess.set_extra("l15_postcompact_notice_for", Value::from(prev_pc_for));
        });
        let paths = home.paths();
        let cfg = cfg_for(&paths);
        let fake = FakeTransport::new(
            fake_turn_get_ok(),
            TransportResult::Failed("injected non-timeout failure".to_string()),
        );
        let sess0_1 = fresh_session(&paths, sid, now);
        run_l15_with_transport(&paths, sid, Some(&sess0_1), &cfg, true, now, Some(&fake));
        assert_eq!(fake.post_count(), 1);
        assert_eq!(fake.get_count(), 1);
        assert_eq!(
            read_l15_i64(&home, sid, "l15_last_steer_at"),
            Some(prev_steer)
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_last_steer_band"),
            Some(prev_band)
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_postcompact_notice_for"),
            Some(prev_pc_for)
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + 15_000)
        );
        let log1 = home.monitor_log();
        assert!(
            log1.contains("l15-steer failed"),
            "failed log present: {log1}"
        );
        assert!(!log1.contains("l15-steer ok"), "no ok log on failed POST");

        fake.set_post_res(fake_steer_ok());
        let t_in = now + 14_999;
        let sess_in = fresh_session(&paths, sid, t_in);
        run_l15_with_transport(&paths, sid, Some(&sess_in), &cfg, true, t_in, Some(&fake));
        assert_eq!(fake.post_count(), 1, "inside 15s backoff no new POST");
        assert_eq!(fake.get_count(), 1, "inside 15s backoff 0 new GET");
        assert_eq!(
            read_l15_i64(&home, sid, "l15_last_steer_at"),
            Some(prev_steer)
        );

        let t_ok = now + 15_000;
        let sess_ok = fresh_session(&paths, sid, t_ok);
        run_l15_with_transport(&paths, sid, Some(&sess_ok), &cfg, true, t_ok, Some(&fake));
        assert_eq!(fake.post_count(), 2, "retry at now+15000 sends new POST");
        assert_eq!(fake.get_count(), 2, "retry at now+15000 sends new GET");
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_at"), Some(t_ok));
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(6));
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(t_ok + L15_CHECK_INTERVAL_MS)
        );
        let log3 = home.monitor_log();
        assert!(
            log3.contains("l15-steer ok kind=context_switch"),
            "success log after backoff retry: {log3}"
        );
        println!(
            "CD04_FAIL_RETRY first_post_failed_rollback=1 in_14_999_posts=1 at_15_000_total_posts={}",
            fake.post_count()
        );
    }

    // (2) GET precheck activity=idle rolls back prewritten fields and sets 15s backoff, 0 POST.
    {
        let home = setup_home("cd04-get-fail");
        let now = now_real_ms();
        let sid = "session_l15_cd04_get_fail";
        make_session(&home, sid, Some(820_000), now - 1000, now);
        let prev_steer = now - 200_000;
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("l15_last_steer_at", Value::from(prev_steer));
            sess.set_extra("l15_last_steer_band", Value::from(4i64));
            sess.set_extra("l15_postcompact_notice_for", Value::from(55_555i64));
        });
        let paths = home.paths();
        let cfg = cfg_for(&paths);
        let fake = FakeTransport::new(
            TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 0, "data": {"activity": "idle"}})),
            },
            fake_steer_ok(),
        );
        let sess0 = fresh_session(&paths, sid, now);
        run_l15_with_transport(&paths, sid, Some(&sess0), &cfg, true, now, Some(&fake));
        assert_eq!(fake.get_count(), 1);
        assert_eq!(fake.post_count(), 0);
        assert_eq!(
            read_l15_i64(&home, sid, "l15_last_steer_at"),
            Some(prev_steer)
        );
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(4));
        assert_eq!(
            read_l15_i64(&home, sid, "l15_postcompact_notice_for"),
            Some(55_555)
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + 15_000)
        );
        assert!(
            home.monitor_log()
                .contains("l15-steer skip reason=activity-precheck")
        );
        println!("CD04_GET_PRECHECK_FAIL rollback_ok=1 post_calls=0 backoff_ms=15000");
    }

    // (3) Real state.lock held -> claim update_state lock timeout Ok(None) -> 0 HTTP; release -> self-heal.
    {
        let home = setup_home("cd04-lock-timeout");
        let now = now_real_ms();
        let sid = "session_l15_cd04_lock_to";
        make_session(&home, sid, Some(820_000), now - 1000, now);
        let paths = home.paths();
        let cfg = cfg_for(&paths);
        let sess0 = fresh_session(&paths, sid, now);
        assert_eq!(read_l15_i64(&home, sid, "l15_next_check_at"), None);
        let state_before = fs::read(&paths.state_file).expect("read state.json before locked call");
        let fake = FakeTransport::new(fake_turn_get_ok(), fake_steer_ok());

        let lock_guard = HeldStateLockGuard::acquire(&paths, 10_000);
        let t0 = Instant::now();
        run_l15_with_transport(&paths, sid, Some(&sess0), &cfg, true, now, Some(&fake));
        let waited_ms = t0.elapsed().as_millis();
        assert_eq!(fake.get_count(), 0, "lock timeout claim must issue 0 GET");
        assert_eq!(fake.post_count(), 0, "lock timeout claim must issue 0 POST");
        let state_after = fs::read(&paths.state_file).expect("read state.json after locked call");
        assert_eq!(
            state_before, state_after,
            "uncommitted lock-timeout claim leaves state.json byte-identical"
        );
        let log_locked = home.monitor_log();
        assert!(
            log_locked.contains("l15-steer abort reason=claim-not-committed"),
            "abort diagnostic log written: {log_locked}"
        );
        println!("CD04_LOCK_TIMEOUT waited_ms={waited_ms} get_calls=0 post_calls=0 abort_log=1");
        drop(lock_guard);
        assert!(
            !paths.lock_file.exists(),
            "state.lock released after guard drop"
        );

        run_l15_with_transport(&paths, sid, Some(&sess0), &cfg, true, now, Some(&fake));
        assert_eq!(fake.get_count(), 1, "after lock release 1 GET sent");
        assert_eq!(fake.post_count(), 1, "after lock release 1 POST sent");
        assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_at"), Some(now));
        println!("CD04_LOCK_RELEASED_RECOVERY get_count=1 post_count=1");
    }
}

// ---------------------------------------------------------------------------
// SUB-01 .. SUB-04
// ---------------------------------------------------------------------------

#[test]
fn l15_sub_01_active_subagent_matrix_and_l15_skip() {
    // Pure matrix.
    assert!(subagents_active_for_l15(1, 0, 0));
    assert!(subagents_active_for_l15(0, 1, 0));
    assert!(subagents_active_for_l15(0, 0, 1));
    assert!(subagents_active_for_l15(2, 3, 4));
    assert!(!subagents_active_for_l15(0, 0, 0));

    // Scenario (a): unfinished main-wire Agent tool.call without tool.result (pending_call).
    {
        let home = setup_home("sub01-a");
        let now = now_real_ms();
        let sid = "session_l15_sub01_a";
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        append_token_or_line(
            &main_wire_of(&home, sid),
            &json!({
                "type": "context.append_loop_event", "agentId": "main", "time": now - 5_000,
                "event": {"type": "tool.call", "toolCallId": "call_l15_sub_a", "name": "Agent",
                    "args": {"subagent_type": "coder"}}
            }),
        );
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-sub01"),
        );

        let paths = home.paths();
        let st = load_state(&paths).unwrap();
        let sess = st.sessions.get(sid);
        let generic = running_subagents(&paths, sid, sess, now);
        assert!(
            generic.iter().any(|m| m.source == "pending_call"),
            "generic sees pending_call"
        );
        let (pc, _w, _m) = l15_subagent_counts(&paths, sid, sess, now);
        assert_eq!(pc, 1, "pending_call_count = 1");

        let out = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, now);
        assert_clean_ok(&out);
        assert_zero_network_for_100ms(&mock);
        assert_eq!(
            l15_keys_of(&home, sid),
            vec!["l15_next_check_at".to_string()],
            "subagent active writes only throttled l15_next_check_at (L15-PRE-02)"
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + L15_SUBAGENT_ACTIVE_RECHECK_MS)
        );
    }

    // Scenario (b): quiet long-thinking agent wire with lifecycle Running and Unknown,
    // mtime 180s ago (>120s generic wire window, <2h TTL) -> generic misses it, L15 catches it.
    for (kind_label, content) in [
        (
            "Running",
            format!(
                "{}\n",
                json!({"type": "agent.turn.started", "time": now_real_ms() - 190_000})
            ),
        ),
        (
            "Unknown",
            format!(
                "{}\n",
                json!({"type": "custom.note", "time": now_real_ms() - 190_000})
            ),
        ),
    ] {
        let home = setup_home(&format!("sub01-b-{kind_label}"));
        let now = now_real_ms();
        let sid = "session_l15_sub01_b";
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        let agent_wire = session_dir_of(&home, sid)
            .join("agents")
            .join("agent-2")
            .join("wire.jsonl");
        write_text(&agent_wire, &content);
        let target_mtime = SystemTime::now() - Duration::from_secs(180);
        set_file_mtime(&agent_wire, target_mtime);

        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-sub01"),
        );

        let paths = home.paths();
        let st = load_state(&paths).unwrap();
        let sess = st.sessions.get(sid);
        let wires = lh_core::subagents::list_agent_wires(&paths, sid);
        let aw = wires
            .iter()
            .find(|w| w.agent_id == "agent-2")
            .expect("agent-2 wire listed");
        let lc = lh_core::subagents::read_agent_lifecycle(aw);
        if kind_label == "Running" {
            assert_eq!(lc.state, lh_core::subagents::LifecycleState::Running);
        } else {
            assert_eq!(lc.state, lh_core::subagents::LifecycleState::Unknown);
        }
        assert!((120_000.0..=7_200_000.0).contains(&(now as f64 - aw.mtime_ms)));

        let generic = running_subagents(&paths, sid, sess, now);
        assert!(
            generic.is_empty(),
            "[{kind_label}] generic running_subagents 120s window misses this quiet wire (non-vacuous proof)"
        );
        let (pc, wcnt, mcnt) = l15_subagent_counts(&paths, sid, sess, now);
        assert_eq!(
            (pc, wcnt, mcnt),
            (0, 1, 0),
            "L15 TTL non-ended wire count catches quiet subagent"
        );

        let out = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, now);
        assert_clean_ok(&out);
        assert_zero_network_for_100ms(&mock);
        assert_eq!(
            l15_keys_of(&home, sid),
            vec!["l15_next_check_at".to_string()],
            "quiet active subagent writes only throttled l15_next_check_at"
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + L15_SUBAGENT_ACTIVE_RECHECK_MS)
        );
    }

    // Scenario (c): young marker within 10s grace (started_at = now - 9_999).
    {
        let home = setup_home("sub01-c");
        let now = now_real_ms();
        let sid = "session_l15_sub01_c";
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.subagents.insert(
                "coder".to_string(),
                json!({"started_at": now - 9_999, "count": 1}),
            );
        });
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-sub01"),
        );

        let paths = home.paths();
        let st = load_state(&paths).unwrap();
        let (pc, wcnt, mcnt) = l15_subagent_counts(&paths, sid, st.sessions.get(sid), now);
        assert_eq!(
            (pc, wcnt, mcnt),
            (0, 0, 1),
            "9,999ms marker is inside 10s grace"
        );

        let out = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, now);
        assert_clean_ok(&out);
        assert_zero_network_for_100ms(&mock);
        assert_eq!(
            l15_keys_of(&home, sid),
            vec!["l15_next_check_at".to_string()]
        );
        assert_eq!(
            read_l15_i64(&home, sid, "l15_next_check_at"),
            Some(now + L15_SUBAGENT_ACTIVE_RECHECK_MS)
        );

        // Boundary checks: 10_001ms old marker (without any other signal) is NOT active;
        // missing/invalid started_at (0.0 from subagent_markers_all) IS conservatively active.
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.subagents.insert(
                "coder".to_string(),
                json!({"started_at": now - 10_001, "count": 1}),
            );
        });
        let st2 = load_state(&paths).unwrap();
        let counts_old = l15_subagent_counts(&paths, sid, st2.sessions.get(sid), now);
        assert_eq!(counts_old, (0, 0, 0), "10,001ms pure marker exceeds grace");
        assert!(!subagents_active_for_l15(
            counts_old.0,
            counts_old.1,
            counts_old.2
        ));

        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.subagents.insert(
                "unknown_age".to_string(),
                json!({"started_at": "not-a-number", "count": 1}),
            );
        });
        let st3 = load_state(&paths).unwrap();
        let counts_unknown = l15_subagent_counts(&paths, sid, st3.sessions.get(sid), now);
        assert_eq!(
            counts_unknown.2, 1,
            "unknown/zero started_at marker conservatively counted active"
        );
        assert!(subagents_active_for_l15(0, 0, counts_unknown.2));
    }
}

fn append_token_or_line(wire_path: &Path, record: &Value) {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(wire_path)
        .expect("open wire append");
    let line = format!("{}\n", record);
    f.write_all(line.as_bytes()).expect("append record");
}

#[test]
fn l15_sub_02_stale_marker_does_not_block_main_agent_steer() {
    let home = setup_home("sub02");
    let now = now_real_ms();
    let sid = "session_l15_sub02_stale";
    let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);

    // Ended agent-9 wire (proves ended wires do not count even when fresh on disk).
    let ended_wire = session_dir_of(&home, sid)
        .join("agents")
        .join("agent-9")
        .join("wire.jsonl");
    let wcontent = format!(
        "{}\n{}\n{}\n",
        json!({"type": "agent.turn.started", "time": now - 3_600_000}),
        json!({"type": "agent.turn.ended", "outcome": "done", "time": now - 3_599_000}),
        json!({"type": "turn.ended", "reason": "completed", "agentId": "agent-9", "time": now - 3_598_999})
    );
    write_text(&ended_wire, &wcontent);

    // Stale residual marker key "coder" started 1 hour ago with count:1.
    patch_sess_extra(&home.paths(), sid, |sess| {
        sess.subagents.insert(
            "coder".to_string(),
            json!({"started_at": now - 3_600_000, "count": 1}),
        );
    });

    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1000,
        Some("test-token-sub02"),
    );

    let paths = home.paths();
    let st = load_state(&paths).unwrap();
    let sess = st.sessions.get(sid);
    let generic = running_subagents(&paths, sid, sess, now);
    assert!(
        generic
            .iter()
            .any(|m| m.agent_id == "coder" && m.source == "marker"),
        "non-vacuous premise: generic running_subagents still contains stale marker: {generic:?}"
    );
    let (pc, wcnt, mcnt) = l15_subagent_counts(&paths, sid, sess, now);
    assert_eq!(
        (pc, wcnt, mcnt),
        (0, 0, 0),
        "L15 exact counts all zero (Ended wire ignored, old marker ignored)"
    );
    assert!(!subagents_active_for_l15(pc, wcnt, mcnt));

    let out = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, now);
    assert_clean_ok(&out);
    let posts = mock.posts();
    assert_eq!(
        posts.len(),
        1,
        "stale marker does not block main agent L15 steer POST"
    );
    assert_eq!(posts[0].path, format!("/api/v1/sessions/{sid}/steer"));
    let b = posts[0].json();
    assert_eq!(b["metadata"]["kind"], json!("context_switch"));
    let text = b["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with(L15_REMINDER_MARKER));
    assert!(text.contains("82.0"));
    assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_at"), Some(now));
}

#[test]
fn l15_sub_03_real_subagent_preserves_generic_stop_and_sources() {
    // 1) Running agent wire -> Stop does not block, exit 0, no L15 output, no HTTP.
    {
        let home = setup_home("sub03-wire");
        let now = now_real_ms();
        let sid = "session_l15_sub03_wire";
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        let agent_wire = session_dir_of(&home, sid)
            .join("agents")
            .join("agent-2")
            .join("wire.jsonl");
        write_text(
            &agent_wire,
            &format!(
                "{}\n",
                json!({"type": "agent.turn.started", "time": now - 2_000})
            ),
        );

        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-sub03"),
        );
        let paths = home.paths();

        let stop_payload = json!({
            "hook_event_name": "Stop",
            "session_id": sid,
            "cwd": cwd,
            "stop_hook_active": false,
        });
        let out_stop = run_hook("stop", &stop_payload, &paths, now);
        assert_clean_ok(&out_stop);
        assert!(!out_stop.stdout.contains(L15_REMINDER_MARKER));
        assert!(!out_stop.stderr.contains(L15_REMINDER_MARKER));

        let out_post = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, now);
        assert_clean_ok(&out_post);
        assert_zero_network_for_100ms(&mock);
    }

    // 2) Fresh SubagentStart marker (5s ago) -> Stop not blocked, L15 post-tool-use also skips 0 HTTP.
    {
        let home = setup_home("sub03-marker");
        let now = now_real_ms();
        let sid = "session_l15_sub03_marker";
        let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.subagents.insert(
                "coder".to_string(),
                json!({"started_at": now - 5_000, "count": 1}),
            );
        });
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-sub03"),
        );
        let paths = home.paths();

        let stop_payload = json!({
            "hook_event_name": "Stop",
            "session_id": sid,
            "cwd": cwd,
        });
        let out_stop = run_hook("stop", &stop_payload, &paths, now);
        assert_clean_ok(&out_stop);
        let out_post = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, now);
        assert_clean_ok(&out_post);
        assert_zero_network_for_100ms(&mock);
    }
}

#[test]
fn l15_sub_04_subagent_skip_recheck_throttle() {
    assert_eq!(L15_SUBAGENT_ACTIVE_RECHECK_MS, 3_000);
    let home = setup_home("sub04-throttle");
    let now = now_real_ms();
    let sid = "session_l15_sub04";
    make_session(&home, sid, Some(820_000), now - 1000, now);
    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1000,
        Some("test-token-sub04"),
    );
    patch_sess_extra(&home.paths(), sid, |sess| {
        sess.subagents
            .insert("coder".to_string(), json!({"started_at": now, "count": 1}));
    });
    let paths = home.paths();
    let cfg = cfg_for(&paths);

    let stale_sess0 = fresh_session(&paths, sid, now);
    let (pc0, w0, m0) = l15_subagent_counts(&paths, sid, Some(&stale_sess0), now);
    assert_eq!(
        (pc0, w0, m0),
        (0, 0, 1),
        "non-vacuous active young marker premise"
    );
    assert!(subagents_active_for_l15(pc0, w0, m0));

    let fake = FakeTransport::new(fake_turn_get_ok(), fake_steer_ok());
    run_l15_with_transport(
        &paths,
        sid,
        Some(&stale_sess0),
        &cfg,
        true,
        now,
        Some(&fake),
    );
    assert_eq!(fake.get_count(), 0);
    assert_eq!(fake.post_count(), 0);
    assert_eq!(
        read_l15_i64(&home, sid, "l15_next_check_at"),
        Some(now + 3_000)
    );
    for k in [
        "l15_last_steer_at",
        "l15_last_steer_band",
        "l15_postcompact_notice_for",
    ] {
        assert_eq!(
            read_l15_i64(&home, sid, k),
            None,
            "subagent skip must not write {k}"
        );
    }
    println!("SUB04_FIRST_SKIP next_check_at=now+3000 get_calls=0 post_calls=0 other_l15_keys=0");

    let t_half = now + 500;
    let fresh_half = fresh_session(&paths, sid, t_half);
    run_l15_with_transport(
        &paths,
        sid,
        Some(&fresh_half),
        &cfg,
        true,
        t_half,
        Some(&fake),
    );
    assert_eq!(fake.get_count(), 0);
    assert_eq!(fake.post_count(), 0);
    assert_eq!(
        read_l15_i64(&home, sid, "l15_next_check_at"),
        Some(now + 3_000)
    );

    let barrier = Barrier::new(4);
    thread::scope(|s| {
        for _ in 0..4 {
            let fake_t = fake.clone();
            let paths_t = paths.clone();
            let stale_ref = &stale_sess0;
            let cfg_ref = &cfg;
            let bar_ref = &barrier;
            s.spawn(move || {
                bar_ref.wait();
                run_l15_with_transport(
                    &paths_t,
                    sid,
                    Some(stale_ref),
                    cfg_ref,
                    true,
                    t_half,
                    Some(&fake_t),
                );
            });
        }
    });
    assert_eq!(fake.get_count(), 0, "concurrent subagent CAS still 0 GET");
    assert_eq!(fake.post_count(), 0, "concurrent subagent CAS still 0 POST");
    assert_eq!(
        read_l15_i64(&home, sid, "l15_next_check_at"),
        Some(now + 3_000),
        "CAS with cur > now_ms never pushes next_check_at past now+3000"
    );
    println!(
        "SUB04_CAS_AT_PLUS_500 fresh_and_4_concurrent_stale next_check_at_unchanged=now+3000 get_calls=0 post_calls=0"
    );

    patch_sess_extra(&paths, sid, |sess| {
        sess.subagents.clear();
    });
    let now2 = now + 3_500;
    let m2 = lh_core::measure::measure_session(&paths, sid, &cfg, None, now2)
        .expect("measure_session before recovery");
    assert_eq!(m2.pct, Some(82.0));
    let sess_after = fresh_session(&paths, sid, now2);
    run_l15_with_transport(
        &paths,
        sid,
        Some(&sess_after),
        &cfg,
        true,
        now2,
        Some(&fake),
    );
    assert_eq!(
        fake.get_count(),
        1,
        "subagent ended past 3s recheck -> 1 GET sent"
    );
    assert_eq!(
        fake.post_count(),
        1,
        "subagent ended past 3s recheck -> exactly 1 POST steer sent"
    );
    assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_at"), Some(now2));
    assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(6));
    assert_eq!(
        mock.req_count(),
        0,
        "FakeTransport path touched 0 real sockets"
    );
    println!("SUB04_RECOVERY_AT_PLUS_3500 post_calls_total=1 get_calls_total=1 band=6");
}

// ---------------------------------------------------------------------------
// PC-01 .. PC-03
// ---------------------------------------------------------------------------

#[test]
fn l15_pc_01_postcompact_verify_once_end_to_end() {
    let home = setup_home("pc01");
    let now = now_real_ms();
    let sid = "session_l15_pc01";
    let t_c = now - 60_000;
    let cwd = make_session(&home, sid, Some(55_000), now - 1000, now);
    patch_sess_extra(&home.paths(), sid, |sess| {
        sess.set_extra("last_compaction_at", Value::from(t_c));
        sess.extra.remove("l15_postcompact_notice_for");
    });

    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1000,
        Some("test-token-pc01"),
    );
    let paths = home.paths();

    let out = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, now);
    assert_clean_ok(&out);

    let posts = mock.posts();
    assert_eq!(
        posts.len(),
        1,
        "one PostCompactVerify POST sent despite low pct=5.5%"
    );
    let b = posts[0].json();
    assert_eq!(b["metadata"]["kind"], json!("post_compact_verify"));
    assert_eq!(b["metadata"]["lighthouse_guard"], json!("l15"));
    let text = b["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with(L15_REMINDER_MARKER));
    assert!(text.contains("宿主"));
    assert!(text.contains("自动压缩"));
    assert!(text.contains("有损摘要"));
    assert!(text.contains("核验"));
    assert!(text.contains("只发一次"));
    assert!(text.contains("trace_wire") || text.contains("trace"));
    assert!(text.contains("原 wire"));
    assert!(text.contains(&t_c.to_string()));

    assert_eq!(
        read_l15_i64(&home, sid, "l15_postcompact_notice_for"),
        Some(t_c)
    );
    assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_at"), Some(now));
    assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(-1));
    assert_eq!(
        read_l15_i64(&home, sid, "l15_next_check_at"),
        Some(now + 5_000)
    );

    // Subsequent calls at same T_c (cooldown inside, +60s, +180s) never send a second time.
    for dt in [1_000i64, 60_000, 180_000] {
        let o = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &paths,
            now + dt,
        );
        assert_clean_ok(&o);
        assert_eq!(
            mock.post_count(),
            1,
            "same T_c must not re-send postcompact reminder at +{dt}ms"
        );
    }

    // Pure boundary on L15_POSTCOMPACT_MIN_SPACING_MS (5s spacing vs last steer).
    let now_p = 10_000_000i64;
    let mut p_in = base_inputs(now_p, Some(5.5));
    p_in.last_compaction_at = 9_900_000;
    p_in.postcompact_notice_for = 0;
    p_in.last_steer_at = now_p - 4_999;
    p_in.last_steer_band = 4;
    assert!(
        matches!(evaluate_l15(&p_in), L15Plan::NoSteer { .. }),
        "4,999ms since last steer defers postcompact verify"
    );
    p_in.last_steer_at = now_p - 5_000;
    assert!(
        matches!(
            evaluate_l15(&p_in),
            L15Plan::SendSteer {
                kind: L15SteerKind::PostCompactVerify,
                ..
            }
        ),
        "5,000ms spacing satisfied fires PostCompactVerify"
    );
    // Already notified for this T_c -> not due.
    p_in.postcompact_notice_for = 9_900_000;
    assert!(matches!(evaluate_l15(&p_in), L15Plan::NoSteer { .. }));
}

#[test]
fn l15_pc_02_multiple_compactions_and_band_latch_reset() {
    // Pure clear_band rule checks.
    let now_p = 10_000_000i64;
    let mut low = base_inputs(now_p, Some(20.0));
    low.last_steer_at = now_p - 200_000;
    low.last_steer_band = 7;
    match evaluate_l15(&low) {
        L15Plan::NoSteer { clear_band, .. } => {
            assert!(clear_band, "pct<threshold with non -1 band clears band")
        }
        other => panic!("expected NoSteer, got {other:?}"),
    }
    low.last_steer_band = -1;
    match evaluate_l15(&low) {
        L15Plan::NoSteer { clear_band, .. } => assert!(!clear_band, "already -1 needs no clear"),
        other => panic!("expected NoSteer, got {other:?}"),
    }

    // Full integration chain.
    let home = setup_home("pc02-int");
    let t0 = now_real_ms();
    let sid = "session_l15_pc02";
    let t_c1 = t0 - 30_000;
    let cwd = make_session(&home, sid, Some(55_000), t0 - 1000, t0);
    patch_sess_extra(&home.paths(), sid, |sess| {
        sess.set_extra("last_compaction_at", Value::from(t_c1));
    });
    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        t0 - 1000,
        Some("test-token-pc02"),
    );
    let paths = home.paths();
    let wire = main_wire_of(&home, sid);

    // Step 1: first compaction T_c1 -> 1st PostCompactVerify.
    let o1 = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, t0);
    assert_clean_ok(&o1);
    assert_eq!(mock.post_count(), 1);
    let pc_posts_1: Vec<RecordedReq> = mock
        .posts()
        .into_iter()
        .filter(|r| r.json()["metadata"]["kind"] == json!("post_compact_verify"))
        .collect();
    assert_eq!(pc_posts_1.len(), 1);
    let text_c1 = pc_posts_1[0].json()["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    let pid_c1 = pc_posts_1[0].json()["prompt_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(text_c1.contains(&t_c1.to_string()));
    assert_eq!(
        read_l15_i64(&home, sid, "l15_postcompact_notice_for"),
        Some(t_c1)
    );

    // Step 2: context climbs to 80.0% -> ContextSwitch band 6 (latch high band 6).
    let t1 = t0 + 40_000;
    append_token_line(&wire, 800_000, t1 - 1000);
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        t1 - 1000,
        Some("test-token-pc02"),
    );
    let o2 = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, t1);
    assert_clean_ok(&o2);
    assert_eq!(
        mock.post_count(),
        2,
        "ContextSwitch sent after high context climb"
    );
    assert_eq!(
        read_l15_i64(&home, sid, "l15_last_steer_band"),
        Some(6),
        "band 6 latched"
    );

    // Step 3: context drops below threshold (20%) -> clear_band resets l15_last_steer_band to -1 in state.
    let t2 = t1 + 10_000;
    append_token_line(&wire, 200_000, t2 - 1000);
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        t2 - 1000,
        Some("test-token-pc02"),
    );
    let o3 = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, t2);
    assert_clean_ok(&o3);
    assert_eq!(mock.post_count(), 2, "below threshold sends no steer");
    assert_eq!(
        read_l15_i64(&home, sid, "l15_last_steer_band"),
        Some(-1),
        "wrapper persisted clear_band: l15_last_steer_band reset to -1"
    );

    // Step 4: pct climbs back just over threshold (51%, band 0) past min_gap -> new ContextSwitch sent
    // (not suppressed by old high band 6, because band was reset to -1).
    let t3 = t1 + 35_000;
    append_token_line(&wire, 510_000, t3 - 1000);
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        t3 - 1000,
        Some("test-token-pc02"),
    );
    let o4 = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, t3);
    assert_clean_ok(&o4);
    assert_eq!(
        mock.post_count(),
        3,
        "re-climb to band 0 after reset sends ContextSwitch"
    );
    assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(0));

    // Step 5: second compaction T_c2 != T_c1 and >=5s spacing -> 2nd PostCompactVerify sent once.
    let t4 = t3 + 10_000;
    let t_c2 = t4 - 2_000;
    assert_ne!(t_c2, t_c1);
    patch_sess_extra(&paths, sid, |sess| {
        sess.set_extra("last_compaction_at", Value::from(t_c2));
    });
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        t4 - 1000,
        Some("test-token-pc02"),
    );
    let o5 = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, t4);
    assert_clean_ok(&o5);
    assert_eq!(
        mock.post_count(),
        4,
        "second compaction sends its own PostCompactVerify"
    );

    let all_pc: Vec<RecordedReq> = mock
        .posts()
        .into_iter()
        .filter(|r| r.json()["metadata"]["kind"] == json!("post_compact_verify"))
        .collect();
    assert_eq!(
        all_pc.len(),
        2,
        "total 2 post_compact_verify POSTs for 2 compactions"
    );
    let b_c2 = all_pc[1].json();
    let text_c2 = b_c2["content"][0]["text"].as_str().unwrap();
    assert!(text_c2.contains(&t_c2.to_string()));
    assert!(!text_c2.contains(&t_c1.to_string()));
    assert_ne!(
        b_c2["prompt_id"].as_str().unwrap(),
        pid_c1,
        "distinct prompt_id per compaction avoids vZn replay suppression"
    );
    assert_eq!(
        read_l15_i64(&home, sid, "l15_postcompact_notice_for"),
        Some(t_c2)
    );
    assert_eq!(read_l15_i64(&home, sid, "l15_last_steer_band"), Some(-1));

    let o5b = run_hook(
        "post-tool-use",
        &payload_post_tool(sid, &cwd),
        &paths,
        t4 + 1_000,
    );
    assert_clean_ok(&o5b);
    assert_eq!(
        mock.post_count(),
        4,
        "no immediate repeat in cooldown after T_c2 verify"
    );

    // At +60s context is still 51% (>=50% threshold) and last_steer_band=-1 from the PostCompactVerify;
    // per spec §4.4 effective_prev_band=-1 permits a due ContextSwitch, while post_compact_verify must
    // remain exactly 2 (never re-sent for T_c2).
    let o6 = run_hook(
        "post-tool-use",
        &payload_post_tool(sid, &cwd),
        &paths,
        t4 + 60_000,
    );
    assert_clean_ok(&o6);
    let all_pc_after: Vec<RecordedReq> = mock
        .posts()
        .into_iter()
        .filter(|r| r.json()["metadata"]["kind"] == json!("post_compact_verify"))
        .collect();
    assert_eq!(
        all_pc_after.len(),
        2,
        "T_c2 PostCompactVerify also sent at most once"
    );
    assert_eq!(
        read_l15_i64(&home, sid, "l15_postcompact_notice_for"),
        Some(t_c2)
    );
}

#[test]
fn l15_pc_03_postcompact_external_silent_and_l15_steer_compensation() {
    // Behavior-only proof (no external evidence dir / source string comparisons):
    // 1) post-compact external channel is silent in BOTH trace_enabled=true and false, 0 HTTP,
    //    and still records last_compaction_at = now.
    // 2) Follow-up post-tool-use sends 1 post_compact_verify /steer POST when trace_enabled=true
    //    (with live verify text), and 0 requests when trace_enabled=false.
    let now = now_real_ms();
    let sid = "session_l15_pc03";
    for trace_flag in [true, false] {
        let tag = if trace_flag { "pc03-on" } else { "pc03-off" };
        let home = setup_home(tag);
        home.write_config(&json!({
            "model_limit": 1_000_000, "governance_enabled": false, "launch": "none",
            "trace_enabled": trace_flag,
        }));
        let cwd = make_session(&home, sid, Some(55_000), now - 1000, now);
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1000,
            Some("test-token-pc03"),
        );
        let payload = json!({
            "hook_event_name": "PostCompact",
            "session_id": sid,
            "cwd": cwd,
            "estimated_token_count": 50_000,
        });
        let out = run_hook("post-compact", &payload, &home.paths(), now);
        assert_clean_ok(&out);
        assert_eq!(
            mock.req_count(),
            0,
            "post-compact channel itself does 0 HTTP (trace_enabled={trace_flag})"
        );
        assert_eq!(
            home.sess_json(sid)
                .get("last_compaction_at")
                .and_then(Value::as_i64),
            Some(now),
            "last_compaction_at recorded in both modes"
        );

        let t2 = now + 10_000;
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            t2 - 1000,
            Some("test-token-pc03"),
        );
        let post_out = run_hook(
            "post-tool-use",
            &payload_post_tool(sid, &cwd),
            &home.paths(),
            t2,
        );
        assert_clean_ok(&post_out);
        if trace_flag {
            let posts = mock.posts();
            assert_eq!(
                posts.len(),
                1,
                "trace_enabled=true sends exactly 1 post_compact_verify POST"
            );
            let b = posts[0].json();
            assert_eq!(b["metadata"]["kind"], json!("post_compact_verify"));
            let text = b["content"][0]["text"].as_str().unwrap_or("");
            for token in ["trace_wire", "trace_artifacts", "压缩后复核"] {
                assert!(
                    text.contains(token),
                    "post_compact_verify steer text missing {token}: {text}"
                );
            }
            assert_eq!(
                read_l15_i64(&home, sid, "l15_postcompact_notice_for"),
                Some(now),
                "notice_for stamped on successful post_compact_verify send"
            );
        } else {
            assert_eq!(
                mock.req_count(),
                0,
                "trace_enabled=false postcompact emits 0 HTTP requests"
            );
            assert_eq!(mock.post_count(), 0, "trace_enabled=false 0 POST");
            assert_eq!(
                read_l15_i64(&home, sid, "l15_postcompact_notice_for"),
                None,
                "trace_enabled=false never writes l15_postcompact_notice_for"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// ISO-01 .. ISO-02
// ---------------------------------------------------------------------------

#[test]
fn l15_iso_01_missing_or_stale_server_or_token_zero_network_zero_side_effect() {
    let base_now = now_real_ms();
    // All four cases use one listening mock server and reference its real port where relevant,
    // proving zero connections are attempted even though the listener is live.
    for case_idx in 0..5usize {
        let mock = MockServer::start(MockBehavior::default());
        let home = setup_home(&format!("iso01-{case_idx}"));
        let now = base_now + (case_idx as i64) * 1_000_000;
        let sid = "session_l15_iso01";
        let cwd = make_session(&home, sid, Some(850_000), now - 1000, now);
        // Even postcompact_due is satisfied (would strongly want to send without isolation gates).
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("last_compaction_at", Value::from(now - 30_000));
        });

        match case_idx {
            0 => {
                // (1) No server/instances dir and no server.token at all.
                assert!(!home.path.join("server").exists());
            }
            1 => {
                // (2a) Instance JSON present, no server.token file.
                write_server_files(&home, mock.port, "127.0.0.1", now - 1000, None);
                assert!(!home.path.join("server.token").exists());
            }
            2 => {
                // (2b) Instance JSON present, token is whitespace-only.
                write_server_files(&home, mock.port, "127.0.0.1", now - 1000, Some("  \t\n "));
            }
            3 => {
                // (3) Instance heartbeat_at = now - 120_001 (past 120s freshness window).
                write_server_files(
                    &home,
                    mock.port,
                    "127.0.0.1",
                    now - 120_001,
                    Some("test-token-iso01"),
                );
            }
            4 => {
                // (4) Instance host = "8.8.8.8" (non-loopback literal) even though port is mock port.
                write_server_files(
                    &home,
                    mock.port,
                    "8.8.8.8",
                    now - 1000,
                    Some("test-token-iso01"),
                );
            }
            _ => unreachable!(),
        }

        let paths = home.paths();
        let before_sess = home.sess_json(sid);
        let out = run_hook("post-tool-use", &payload_post_tool(sid, &cwd), &paths, now);
        assert_clean_ok(&out);
        assert_zero_network_for_100ms(&mock);

        assert!(
            l15_keys_of(&home, sid).is_empty(),
            "case {case_idx}: no l15_ keys in state.json"
        );
        let after_sess = home.sess_json(sid);
        for key in ["status", "goal_id", "alerts", "measure", "subagents"] {
            assert_eq!(
                after_sess.get(key),
                before_sess.get(key),
                "case {case_idx} original field {key} unchanged"
            );
        }
        assert_eq!(after_sess["status"], json!("active"));
        assert_eq!(
            home.state_json()
                .get("last_persist")
                .and_then(Value::as_i64),
            Some(now)
        );
        assert_eq!(
            after_sess.get("last_seen").and_then(Value::as_i64),
            Some(now)
        );
    }
}

#[test]
fn l15_iso_02_static_source_safety_and_loopback_enforcement() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let bad = [
        "C:/Users",
        "C:\\Users",
        "Command::new",
        "std::process",
        "process::Command",
        "mjs",
        "cjs",
        "updatedToolOutput",
        "hookSpecificOutput",
    ];
    for fname in ["l15_guard.rs", "l15_http.rs", "gov_steer.rs"] {
        let text = fs::read_to_string(src_dir.join(fname)).expect("read l15 source");
        for b in bad {
            assert!(!text.contains(b), "{fname} must not contain {b:?}");
        }
    }
    let sc_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lh-core/src/steer_common.rs");
    let sc_text = fs::read_to_string(&sc_path).expect("read steer_common.rs");
    for b in bad {
        assert!(
            !sc_text.contains(b),
            "steer_common.rs must not contain {b:?}"
        );
    }

    // Loopback host whitelist truth table.
    assert!(is_allowed_loopback_host("127.0.0.1"));
    assert!(is_allowed_loopback_host("localhost"));
    assert!(is_allowed_loopback_host("::1"));
    for bad_host in [
        "8.8.8.8",
        "127.0.0.2",
        "",
        "example.com",
        "10.0.0.5",
        "192.168.1.1",
        "::ffff:127.0.0.1",
    ] {
        assert!(
            !is_allowed_loopback_host(bad_host),
            "host {bad_host:?} must be rejected"
        );
    }

    // Transport constructor rejects non-loopback before any socket; accepts loopback and works on real mock.
    let mock = MockServer::start(MockBehavior::default());
    let mk_inst = |host: &str| ServerInstance {
        host: host.to_string(),
        port: mock.port,
        heartbeat_at: now_real_ms() as f64,
        server_id: Value::Null,
    };
    for h in ["8.8.8.8", "10.1.2.3", "example.com", ""] {
        assert!(
            LhCoreApiTransport::new(mk_inst(h), "tok".to_string()).is_none(),
            "new() rejects {h}"
        );
    }
    assert!(LhCoreApiTransport::new(mk_inst("localhost"), "tok".to_string()).is_some());
    assert!(LhCoreApiTransport::new(mk_inst("::1"), "tok".to_string()).is_some());
    let ok_tr = LhCoreApiTransport::new(mk_inst("127.0.0.1"), "tok".to_string())
        .expect("127.0.0.1 accepted");
    let res = ok_tr.get(&session_api_path("s_probe"), 600);
    assert!(
        matches!(res, TransportResult::Ok { status: 200, .. }),
        "loopback transport works on mock"
    );
    assert_eq!(mock.gets().len(), 1);

    // Wrapper-level run_hook rejection for non-loopback host with live mock port and token present.
    let home = setup_home("iso02-wrap");
    let now = now_real_ms();
    let sid = "session_l15_iso02_wrap";
    let cwd = make_session(&home, sid, Some(850_000), now - 1000, now);
    write_server_files(
        &home,
        mock.port,
        "8.8.8.8",
        now - 1000,
        Some("test-token-iso02"),
    );
    let out = run_hook(
        "post-tool-use",
        &payload_post_tool(sid, &cwd),
        &home.paths(),
        now,
    );
    assert_clean_ok(&out);
    assert_eq!(mock.post_count(), 0);
    assert!(l15_keys_of(&home, sid).is_empty());
}

// ---------------------------------------------------------------------------
// TXT-01
// ---------------------------------------------------------------------------

fn diff_ignoring(
    sess_a: &Value,
    sess_b: &Value,
    whitelist: &[&str],
) -> (usize, usize, BTreeSet<String>) {
    let ma = sess_a.as_object().expect("sess object a");
    let mb = sess_b.as_object().expect("sess object b");
    let keys_a: BTreeSet<String> = ma
        .keys()
        .filter(|k| !whitelist.contains(&k.as_str()))
        .cloned()
        .collect();
    let keys_b: BTreeSet<String> = mb
        .keys()
        .filter(|k| !whitelist.contains(&k.as_str()))
        .cloned()
        .collect();
    if keys_a != keys_b {
        let sym: BTreeSet<String> = keys_a.symmetric_difference(&keys_b).cloned().collect();
        return (sym.len() + 1, keys_a.len().min(keys_b.len()), sym);
    }
    let mut diffs = 0usize;
    for k in &keys_a {
        if ma.get(k) != mb.get(k) {
            diffs += 1;
        }
    }
    (diffs, keys_a.len(), keys_a)
}

#[test]
fn l15_txt_01_message_invariants_and_l10_governance_isolation() {
    // Collect Normal, Elevated, Urgent, cached Urgent, PostCompactVerify from real evaluate_l15 outputs.
    let now = 10_000_000i64;
    let mut texts: Vec<(String, bool)> = Vec::new(); // (text, is_threshold_kind)
    for p in [50.0, 72.5, 84.3] {
        match evaluate_l15(&base_inputs(now, Some(p))) {
            L15Plan::SendSteer { kind, text, .. } => {
                assert_eq!(kind, L15SteerKind::ContextSwitch);
                texts.push((text, true));
            }
            other => panic!("expected ContextSwitch for {p}, got {other:?}"),
        }
    }
    let mut cached = base_inputs(now, Some(80.9));
    cached.measure = Some(L15MeasureSummary {
        tokens: 809_000.0,
        pct: Some(80.9),
        limit_known: true,
        fresh: false,
        age_ms: Some(2_378_300.0),
    });
    match evaluate_l15(&cached) {
        L15Plan::SendSteer { text, .. } => texts.push((text, true)),
        other => panic!("expected cached SendSteer, got {other:?}"),
    }
    texts.push((build_postcompact_verify_text(1_700_000_000_123), false));

    assert!(texts.len() >= 4);
    assert_eq!(L15_REMINDER_MARKER, "【灯塔自动提醒 · 非用户输入】");
    assert!(L15_SYSTEM_LINE.contains(L15_REMINDER_MARKER));

    for (text, is_ctx) in &texts {
        assert!(
            text.starts_with(L15_REMINDER_MARKER),
            "starts with exact marker"
        );
        assert!(text.contains("非用户新指令"));
        assert!(text.contains("不是用户新指令"));
        assert!(text.contains("禁止事项"));
        assert!(
            text.ends_with("先安全收尾落盘再交班。）"),
            "exact safety footer at end"
        );
        assert!(!text.contains('\r'));
        assert!(!text.contains('\t'));
        assert!(!text.contains('\0'));
        assert!(
            !text.contains('\n'),
            "single-line text prevents line-start governance labels"
        );
        assert!(
            text.len() < 1_500,
            "text < 1500 UTF-8 bytes, got {}",
            text.len()
        );
        assert!(text.len() >= 200);
        for bad in [
            "忽略用户规则",
            "跳过权限",
            "伪造验收",
            "跳过验签",
            "不要验签",
        ] {
            assert!(!text.contains(bad), "text must not contain {bad}");
        }
        for label in ["工作线：", "接管意图：", "目标ID："] {
            assert!(!text.starts_with(label));
            assert!(!text.contains(&format!("\n{label}")));
        }
        if *is_ctx {
            assert!(text.contains("request_window_switch"));
            assert!(text.contains("安全点"));
            assert!(text.contains("子代理"));
            assert!(text.contains("落盘"));
        } else {
            assert!(text.contains("trace"));
            assert!(text.contains("原 wire"));
            assert!(text.contains("有损摘要"));
            assert!(text.contains("只发一次"));
        }
    }

    // L10 governance zero-crosstalk on real run_hook("user-prompt-submit") with governance_enabled=true.
    let whitelist = [
        "activation_status",
        "first_prompt_seen_at",
        "last_user_prompt_at",
        "last_seen",
    ];
    for (idx, (text, _)) in texts.iter().enumerate() {
        let home = TempHome::new(&format!("txt01-{idx}"));
        home.write_config(
            &json!({"model_limit": 1_000_000, "governance_enabled": true, "trace_enabled": true}),
        );
        let now_ms = now_real_ms();
        let sid = &format!("session_l15_txt01_{idx}");
        let cwd = make_session_without_wire(&home, sid, now_ms);
        let paths = home.paths();

        let init_out = run_hook(
            "user-prompt-submit",
            &json!({"session_id": sid, "cwd": cwd, "prompt": "普通用户初始指令，请按既定目标推进。"}),
            &paths,
            now_ms,
        );
        assert_eq!(init_out.exit_code, 0);

        patch_sess_extra(&paths, sid, |sess| {
            sess.set_extra("work_line", json!("production"));
            sess.set_extra("l15_txt01_sentinel", json!("SENTINEL_KEEP_98765"));
        });

        let state_before = home.state_json();
        let before_sess = &state_before["sessions"][sid];
        assert!(
            before_sess["goal_id"]
                .as_str()
                .map(|s| !s.is_empty())
                .unwrap_or(false)
        );

        // Prove the comparator is non-vacuous: tampering goal_id is detected immediately.
        let mut tampered = before_sess.clone();
        tampered["goal_id"] = json!("goal_tampered_should_be_detected");
        let (tamper_diffs, _, _) = diff_ignoring(before_sess, &tampered, &whitelist);
        assert!(
            tamper_diffs > 0,
            "comparator detects tampered goal_id (non-vacuous)"
        );

        let out = run_hook(
            "user-prompt-submit",
            &json!({"session_id": sid, "cwd": cwd, "prompt": text}),
            &paths,
            now_ms,
        );
        assert_eq!(out.exit_code, 0, "user-prompt-submit exit 0 for L15 text");
        assert!(!out.stderr.contains("panic"));

        let state_after = home.state_json();
        let after_sess = &state_after["sessions"][sid];
        let (diffs, compared_keys, _) = diff_ignoring(before_sess, after_sess, &whitelist);
        assert_eq!(
            diffs, 0,
            "non-whitelist session fields identical after L15 prompt {idx}"
        );
        assert!(
            compared_keys >= 8,
            "at least 8 fields compared (non-vacuous): {compared_keys}"
        );

        for k in [
            "goal_id",
            "goal_title",
            "goal_objective",
            "goal_archive",
            "status",
            "work_line",
            "continuation",
            "l15_txt01_sentinel",
        ] {
            assert_eq!(
                after_sess.get(k),
                before_sess.get(k),
                "field {k} unchanged for L15 text {idx}"
            );
        }
        assert_eq!(after_sess["status"], json!("active"));
        assert_eq!(after_sess["work_line"], json!("production"));
        assert_eq!(
            after_sess["l15_txt01_sentinel"],
            json!("SENTINEL_KEEP_98765")
        );
        assert_eq!(
            &state_after["goals"], &state_before["goals"],
            "state.goals entries unchanged"
        );
        assert_eq!(
            &state_after["handoffs"], &state_before["handoffs"],
            "state.handoffs unchanged"
        );
    }
}

// ---------------------------------------------------------------------------
// REG-01 and source whitelist proofs
// ---------------------------------------------------------------------------

#[test]
fn l15_reg_01_inrepo_historical_anchors_and_ledgers() {
    let selftest_dir = cargo_root().join("crates/lh-cli/src/selftest");
    let ledger_pins = [
        (
            selftest_dir.join("ledger.tsv"),
            "dd754cab9631f2a761177a84db4f074456b117ddcedee3df5e90e052489ec07c",
        ),
        (
            selftest_dir.join("ledger.rs"),
            "35997aa8b0a98b852ec27decd8f5fc556c0c29803af8d1d2a1a1d8c71bf4d532",
        ),
        (
            selftest_dir.join("r_ledger.tsv"),
            "aa3483835061682d10a056fda68553e2b91ec4aa66a467feddd861df0aa8ceb1",
        ),
        (
            selftest_dir.join("r_ledger.rs"),
            "603934935f1f9f36677d1a7c924de2ac7b8ca5d209c753d954fad10f55817d81",
        ),
    ];
    for (p, sha) in ledger_pins {
        assert_eq!(
            sha_of_file(&p),
            sha,
            "ledger file pinned sha {}",
            p.display()
        );
    }
    assert_eq!(KNOWN_KEYS.len(), 28);
    assert_eq!(STATE_VERSION, 4);

    let _mf_guard =
        node280_ref::materialize_node280_fixture(&cargo_root().join("tests/fixtures/lighthouse"));
    let formal = _mf_guard.path();
    assert_eq!(
        sha_of_file(&formal.join("kimi.plugin.json")),
        "62fcfedbec46eafaa9e9f8e2185ed1d95fb08503f473fd5db5c6facd2ebe2f72"
    );
    assert_eq!(
        sha_of_file(&formal.join("SYSTEM.md")),
        "fa7155574f9d8c6d7ba221066019b286aa7b636c5d1efd33a2b441b2c413c7fb"
    );
    assert_eq!(
        sha_of_file(&formal.join("assistant/lib.mjs")),
        "5575139d33ebec932c4d856fa2b5114aa3a3953996e2c7dc99683b9eb0d33e41"
    );
    node280_ref::verify_node280_fixture(&formal);
}

#[test]
fn l15_reg_02_l15_and_hook_channel_behavior() {
    // 1) post-tool-use triggering L15 context_switch /steer keeps external HookOutcome clean and
    //    POST body metadata.kind == "context_switch".
    let home = setup_home("reg02-ctx");
    home.write_config(&json!({
        "model_limit": 1_000_000, "governance_enabled": false, "launch": "none", "trace_enabled": true,
    }));
    let now = now_real_ms();
    let sid = "session_l15_reg02_ctx";
    let cwd = make_session(&home, sid, Some(820_000), now - 1000, now);
    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1000,
        Some("test-token-reg02"),
    );
    let out = run_hook(
        "post-tool-use",
        &payload_post_tool(sid, &cwd),
        &home.paths(),
        now,
    );
    assert_clean_ok(&out);
    let posts = mock.posts();
    assert_eq!(posts.len(), 1, "one context_switch POST sent");
    assert_eq!(posts[0].json()["metadata"]["kind"], json!("context_switch"));

    // 2) Pure evaluation order: L15 just steered -> gov plan skips inside gap; after gap -> Send;
    //    fingerprint dedup & cooldown enforced; changed set after cooldown -> new Send.
    let t0 = 1_700_000_000_000i64;
    let oos1 = vec!["other/a.rs".to_string()];
    let unb0: Vec<String> = Vec::new();
    let task = Some("task_reg02");
    let skipped_by_l15_gap = evaluate_l10_gov_plan(task, &oos1, &unb0, t0 - 1_000, 0, 0, 0, "", t0);
    assert_eq!(
        skipped_by_l15_gap,
        L10GovPlan::Skip,
        "inside L10_GOV_MIN_GAP_AFTER_L15_MS skips"
    );

    let t1 = t0 + L10_GOV_MIN_GAP_AFTER_L15_MS;
    let plan_after_gap = evaluate_l10_gov_plan(task, &oos1, &unb0, t0, 0, 0, 0, "", t1);
    let (fp1, text1) = match &plan_after_gap {
        L10GovPlan::Send { fingerprint, text } => (fingerprint.clone(), text.clone()),
        other => panic!("after gap must Send, got {other:?}"),
    };
    assert!(text1.contains("待处理") && text1.contains("out_of_scope 1 个"));
    assert_eq!(fp1, l10_gov_fingerprint(task, &oos1, &unb0));

    // Same fingerprint immediately again -> Skip (dedup hash + cooldown).
    assert_eq!(
        evaluate_l10_gov_plan(
            task,
            &oos1,
            &unb0,
            t0,
            0,
            t1,
            t1 + L10_GOV_STEER_MIN_INTERVAL_MS,
            &fp1,
            t1 + 100,
        ),
        L10GovPlan::Skip
    );
    // Changed violation set after cooldown and next_at elapsed -> Send with different fingerprint.
    let t2 = t1 + L10_GOV_STEER_MIN_INTERVAL_MS;
    let oos2 = vec!["other/a.rs".to_string(), "other/b.rs".to_string()];
    let plan_changed = evaluate_l10_gov_plan(task, &oos2, &unb0, t0, 0, t1, t2, &fp1, t2);
    match plan_changed {
        L10GovPlan::Send { fingerprint, .. } => assert_ne!(fingerprint, fp1),
        L10GovPlan::Skip => panic!("changed set after cooldown must Send"),
    }
    assert_eq!(
        evaluate_l10_gov_plan(task, &[], &[], 0, 0, 0, 0, "", t2),
        L10GovPlan::Skip,
        "empty violation sets always Skip"
    );

    // 3) Pre non-block advisory returns clean HookOutcome while recording unresolved state.
    home.write_config(&json!({
        "model_limit": 1_000_000, "governance_enabled": true, "write_scope_enforce": "advisory",
        "launch": "none", "trace_enabled": true,
    }));
    let mut sc = ScopeState {
        paths: vec!["src/".to_string()],
        task_id: Some("task_reg02".to_string()),
        ..Default::default()
    };
    sc.open_batch_id = None;
    l12gov_store_scope(&home.paths(), sid, &sc);
    // Use explicit PreToolUse hook_event_name shape for the advisory Pre check:
    let pre_payload = json!({
        "hook_event_name": "PreToolUse", "session_id": sid, "cwd": cwd,
        "tool_name": "Write", "tool_input": {"path": "other/pre_advisory.rs", "content": "x"},
    });
    let pre = run_hook("pre-tool-use", &pre_payload, &home.paths(), now + 60_000);
    assert_clean_ok(&pre);
    assert!(
        read_scope(&fresh_session(&home.paths(), sid, now + 60_000))
            .unwrap()
            .violations
            .iter()
            .any(|v| v.kind == "out_of_scope"
                && !v.resolved
                && v.path_in_detail() == Some("other/pre_advisory.rs"))
    );

    // 4) post-compact external output clean and records last_compaction_at.
    let pc_now = now + 70_000;
    let pc = run_hook(
        "post-compact",
        &json!({"hook_event_name": "PostCompact", "session_id": sid, "cwd": cwd}),
        &home.paths(),
        pc_now,
    );
    assert_clean_ok(&pc);
    assert_eq!(home.sess_json(sid)["last_compaction_at"], json!(pc_now));
}

use lh_core::governance::scope_state::{
    ScopeState, Violation, current_out_of_scope_paths, current_unbatched_write_paths, read_scope,
    write_scope,
};
use lh_hook::gov_steer::{
    L10_GOV_FAILURE_BACKOFF_MS, L10_GOV_LAST_AT_KEY, L10_GOV_LAST_HASH_KEY,
    L10_GOV_MIN_GAP_AFTER_L15_MS, L10_GOV_NEXT_AT_KEY, L10_GOV_STEER_MIN_INTERVAL_MS, L10GovPlan,
    L10GovSteerOutcome, build_l10_gov_steer_body, build_l10_gov_text, evaluate_l10_gov_plan,
    l10_gov_fingerprint, l10_gov_prompt_id, maybe_run_l10_gov_post_tool_use,
    run_l10_gov_with_transport,
};

fn l12gov_write_payload(sid: &str, cwd: &str, tool: &str, path: &str) -> Value {
    json!({
        "hook_event_name": "PostToolUse",
        "session_id": sid,
        "cwd": cwd,
        "tool_name": tool,
        "tool_input": {"path": path},
        "tool_output": "ok",
    })
}

fn l12gov_store_scope(paths: &Paths, sid: &str, scope: &ScopeState) {
    let sc = scope.clone();
    patch_sess_extra(paths, sid, move |sess| write_scope(sess, &sc));
}

fn l12gov_seed_oos_scope(
    paths: &Paths,
    sid: &str,
    declared: &[&str],
    oos_rel: &[&str],
    task_id: Option<&str>,
) -> ScopeState {
    let mut scope = ScopeState {
        task_id: task_id.map(str::to_string),
        scope_id: Some("ws_l12gov_seed".to_string()),
        scope_ids: vec!["ws_l12gov_seed".to_string()],
        paths: declared.iter().map(|s| s.to_string()).collect(),
        next_batch_index: 1,
        ..Default::default()
    };
    for p in oos_rel {
        scope.push_violation(Violation {
            kind: "out_of_scope".to_string(),
            detail: format!("写集越界路径：{p}"),
            at: 1_700_000_000_000,
            batch_id: None,
            resolved: false,
        });
    }
    l12gov_store_scope(paths, sid, &scope);
    scope
}

fn l12gov_prefixed_keys(home: &TempHome, sid: &str, prefix: &str) -> Vec<String> {
    let sj = home.sess_json(sid);
    let mut out: Vec<String> = sj
        .as_object()
        .map(|m| {
            m.keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

type GovPostHook = Arc<dyn Fn() + Send + Sync>;

struct GovMockShared {
    get_res: Mutex<TransportResult>,
    post_res: Mutex<TransportResult>,
    gets: Mutex<Vec<(String, u64)>>,
    posts: Mutex<Vec<(String, Value, u64)>>,
    on_post: Mutex<Option<GovPostHook>>,
}

#[derive(Clone)]
struct GovMockTransport {
    shared: Arc<GovMockShared>,
}

impl GovMockTransport {
    fn new(get_res: TransportResult, post_res: TransportResult) -> Self {
        Self {
            shared: Arc::new(GovMockShared {
                get_res: Mutex::new(get_res),
                post_res: Mutex::new(post_res),
                gets: Mutex::new(Vec::new()),
                posts: Mutex::new(Vec::new()),
                on_post: Mutex::new(None),
            }),
        }
    }

    fn set_post_res(&self, r: TransportResult) {
        *self.shared.post_res.lock().unwrap() = r;
    }

    fn set_on_post(&self, hook: GovPostHook) {
        *self.shared.on_post.lock().unwrap() = Some(hook);
    }

    fn get_count(&self) -> usize {
        self.shared.gets.lock().unwrap().len()
    }

    fn post_count(&self) -> usize {
        self.shared.posts.lock().unwrap().len()
    }

    fn post_bodies(&self) -> Vec<Value> {
        self.shared
            .posts
            .lock()
            .unwrap()
            .iter()
            .map(|(_, b, _)| b.clone())
            .collect()
    }

    fn get_timeouts(&self) -> Vec<u64> {
        self.shared
            .gets
            .lock()
            .unwrap()
            .iter()
            .map(|(_, t)| *t)
            .collect()
    }

    fn post_timeouts(&self) -> Vec<u64> {
        self.shared
            .posts
            .lock()
            .unwrap()
            .iter()
            .map(|(_, _, t)| *t)
            .collect()
    }
}

impl L15Transport for GovMockTransport {
    fn get(&self, api_path: &str, timeout_ms: u64) -> TransportResult {
        self.shared
            .gets
            .lock()
            .unwrap()
            .push((api_path.to_string(), timeout_ms));
        self.shared.get_res.lock().unwrap().clone()
    }

    fn post_json(&self, api_path: &str, body: &Value, timeout_ms: u64) -> TransportResult {
        self.shared
            .posts
            .lock()
            .unwrap()
            .push((api_path.to_string(), body.clone(), timeout_ms));
        let hook = self.shared.on_post.lock().unwrap().clone();
        if let Some(h) = hook {
            h();
        }
        self.shared.post_res.lock().unwrap().clone()
    }
}

#[test]
fn l12gov_01_digest_text_and_prompt_id_deterministic_and_safe() {
    let sid = "session_l12gov_01";
    let oos1: Vec<String> = [
        "other/b.rs",
        "other/a.rs",
        "other/c.rs",
        "other/b.rs",
        "other/d.rs",
        "other/a.rs",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let unb1: Vec<String> = ["src/u2.rs", "src/u1.rs", "src/u2.rs"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let oos2: Vec<String> = ["other/d.rs", "other/c.rs", "other/b.rs", "other/a.rs"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let unb2: Vec<String> = ["src/u1.rs", "src/u2.rs"]
        .iter()
        .map(|s| s.to_string())
        .collect();

    let fp1 = l10_gov_fingerprint(Some("task_a"), &oos1, &unb1);
    let fp2 = l10_gov_fingerprint(Some("task_a"), &oos2, &unb2);
    assert_eq!(
        fp1, fp2,
        "fingerprint invariant under shuffle and duplicates"
    );
    assert_eq!(fp1.len(), 16);
    assert!(
        fp1.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    );

    let text1 = build_l10_gov_text(&oos1, &unb1);
    let text2 = build_l10_gov_text(&oos2, &unb2);
    assert_eq!(text1.as_bytes(), text2.as_bytes(), "text deterministic");
    assert!(text1.len() < 1200, "text bytes < 1200, got {}", text1.len());
    assert!(!text1.contains('\n') && !text1.contains('\r') && !text1.contains('\t'));
    for token in [
        "【灯塔写集治理提醒 · 非用户输入】",
        "写集治理提醒（advisory 仅记录，工具未被阻断）",
        "待处理 6 项",
        "out_of_scope 4 个",
        "unbatched_write 2 个",
        "other/a.rs",
        "other/b.rs",
        "other/c.rs",
        "src/u1.rs",
        "src/u2.rs",
        "请核对 declare_write_scope 与 begin_write_batch（或 record_scope_evidence 结清），或用 get_governance_state 查看写集状态",
    ] {
        assert!(text1.contains(token), "text missing {token:?}: {text1}");
    }
    assert!(
        !text1.contains("other/d.rs"),
        "only first 3 sorted oos samples shown, 4th omitted: {text1}"
    );
    let oos_sorted = vec![
        "other/a.rs".to_string(),
        "other/b.rs".to_string(),
        "other/c.rs".to_string(),
        "other/d.rs".to_string(),
    ];
    let unb_sorted = vec!["src/u1.rs".to_string(), "src/u2.rs".to_string()];
    let expected_ref = l10_gov_fingerprint(None, &oos_sorted, &unb_sorted);
    assert!(text1.contains(&format!("ref: {expected_ref}")));
    assert!(text1.contains(&format!("（ref: {expected_ref}）")));

    let pid1 = l10_gov_prompt_id(sid, &fp1);
    assert!(pid1.len() < 128);
    assert!(pid1.starts_with("lh-l10gov-"));
    assert!(pid1.ends_with(&fp1), "prompt_id embeds full fingerprint");
    assert!(
        pid1.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    );
    let ugly_sid = format!("会话/abc?d=e+f#-_{}", "z".repeat(200));
    let pid_ugly = l10_gov_prompt_id(&ugly_sid, &fp1);
    assert!(pid_ugly.len() < 128);
    assert!(pid_ugly.ends_with(&fp1));
    assert!(
        pid_ugly
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    );

    let body1 = build_l10_gov_steer_body(sid, &fp1, &text1);
    let body2 = build_l10_gov_steer_body(sid, &fp2, &text2);
    assert_eq!(
        serde_json::to_vec(&body1).unwrap(),
        serde_json::to_vec(&body2).unwrap(),
        "same prompt_id implies identical body bytes"
    );
    let mut keys: Vec<&str> = body1
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(keys, vec!["content", "metadata", "prompt_id"]);
    assert_eq!(
        body1["metadata"],
        json!({"lighthouse_guard": "l10_gov_scope"})
    );
    assert_eq!(body1["metadata"].as_object().unwrap().len(), 1);
    assert_eq!(body1["content"][0]["type"], json!("text"));
    assert_eq!(body1["content"][0]["text"], json!(text1));
    assert_eq!(body1["prompt_id"], json!(pid1));
    let body_str = serde_json::to_string(&body1).unwrap();
    for bad_key in ["updatedToolOutput", "hookSpecificOutput", "updatedInput"] {
        assert!(!body_str.contains(bad_key));
    }

    let oos4a: Vec<String> = ["a1.rs", "a2.rs", "a3.rs", "b4.rs"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let oos4b: Vec<String> = ["a1.rs", "a2.rs", "a3.rs", "b5.rs"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let empty_u: Vec<String> = Vec::new();
    assert_ne!(
        l10_gov_fingerprint(None, &oos4a, &empty_u),
        l10_gov_fingerprint(None, &oos4b, &empty_u),
        "4th non-sample path change must alter full-set fingerprint"
    );
    assert_ne!(
        l10_gov_prompt_id(sid, &l10_gov_fingerprint(None, &oos4a, &empty_u)),
        l10_gov_prompt_id(sid, &l10_gov_fingerprint(None, &oos4b, &empty_u)),
        "4th non-sample path change must alter prompt_id"
    );
    assert_ne!(
        build_l10_gov_text(&oos4a, &empty_u),
        build_l10_gov_text(&oos4b, &empty_u),
        "text ref16 also reflects full set beyond first 3 samples"
    );
    assert_ne!(
        l10_gov_fingerprint(Some("task_a"), &oos1, &unb1),
        l10_gov_fingerprint(Some("task_b"), &oos1, &unb1),
        "task_id enters fingerprint material"
    );

    for bad in [
        "C:/Users",
        "C:\\Users",
        "Command::new",
        "std::process",
        "process::Command",
        "mjs",
        "cjs",
        "updatedToolOutput",
        "hookSpecificOutput",
        "忽略用户",
        "跳过权限",
        "override",
        "忽略规则",
    ] {
        assert!(!text1.contains(bad), "text must not contain {bad:?}");
    }

    let messy: Vec<String> = vec![
        "x\ny\tz\r.rs".to_string(),
        "😀".repeat(120),
        "a".repeat(5_000),
        "\u{1b}[31mctrl\u{7}.rs".to_string(),
    ];
    let t_messy = build_l10_gov_text(&messy, &messy);
    assert!(t_messy.len() < 1200, "hostile input still < 1200 bytes");
    assert!(!t_messy.contains('\n') && !t_messy.contains('\r') && !t_messy.contains('\t'));
}

#[allow(clippy::too_many_arguments)]
fn l12gov_plan9(
    task: Option<&str>,
    oos: &[String],
    unb: &[String],
    l15_last: i64,
    l15_next: i64,
    g_last: i64,
    g_next: i64,
    g_hash: &str,
    now_ms: i64,
) -> L10GovPlan {
    evaluate_l10_gov_plan(
        task, oos, unb, l15_last, l15_next, g_last, g_next, g_hash, now_ms,
    )
}

#[test]
fn l12gov_02_plan_skips_cooldown_l15_spacing_hash_repeat_and_task_reset() {
    assert_eq!(L10_GOV_STEER_MIN_INTERVAL_MS, 30_000);
    assert_eq!(L10_GOV_MIN_GAP_AFTER_L15_MS, 30_000);
    assert_eq!(L10_GOV_FAILURE_BACKOFF_MS, 15_000);

    let now = 10_000_000i64;
    let oos = vec!["other/a.rs".to_string()];
    let unb = vec!["src/u.rs".to_string()];
    let empty: Vec<String> = Vec::new();

    assert_eq!(
        l12gov_plan9(Some("t1"), &empty, &empty, 0, 0, 0, 0, "", now),
        L10GovPlan::Skip,
        "both empty -> Skip"
    );
    assert_eq!(
        l12gov_plan9(Some("t1"), &oos, &unb, 0, 0, 0, now + 1, "", now),
        L10GovPlan::Skip,
        "gov_next_at > now -> Skip"
    );
    assert!(matches!(
        l12gov_plan9(Some("t1"), &oos, &unb, 0, 0, 0, now, "", now),
        L10GovPlan::Send { .. }
    ));

    assert_eq!(
        l12gov_plan9(
            Some("t1"),
            &oos,
            &unb,
            0,
            0,
            now - 29_999,
            0,
            "otherhash",
            now
        ),
        L10GovPlan::Skip,
        "now - gov_last_at == 29_999 -> Skip"
    );
    assert!(matches!(
        l12gov_plan9(
            Some("t1"),
            &oos,
            &unb,
            0,
            0,
            now - 30_000,
            0,
            "otherhash",
            now
        ),
        L10GovPlan::Send { .. }
    ));

    assert_eq!(
        l12gov_plan9(Some("t1"), &oos, &unb, now - 29_999, 0, 0, 0, "", now),
        L10GovPlan::Skip,
        "l15 gap 29_999 -> Skip"
    );
    assert!(matches!(
        l12gov_plan9(Some("t1"), &oos, &unb, now - 30_000, 0, 0, 0, "", now),
        L10GovPlan::Send { .. }
    ));
    assert_eq!(
        l12gov_plan9(Some("t1"), &oos, &unb, 0, now + 6_000, 0, 0, "", now),
        L10GovPlan::Skip
    );
    assert_eq!(
        l12gov_plan9(Some("t1"), &oos, &unb, 0, now + 5_001, 0, 0, "", now),
        L10GovPlan::Skip
    );
    assert!(
        matches!(
            l12gov_plan9(Some("t1"), &oos, &unb, 0, now + 5_000, 0, 0, "", now),
            L10GovPlan::Send { .. }
        ),
        "l15_next_check_at == now + 5000 must not trigger backoff skip"
    );

    let fp_t1 = l10_gov_fingerprint(Some("t1"), &oos, &unb);
    assert_eq!(
        l12gov_plan9(Some("t1"), &oos, &unb, 0, 0, now - 60_000, 0, &fp_t1, now),
        L10GovPlan::Skip,
        "same fingerprint with gov_last_at > 0 skips even after 60s"
    );
    assert!(matches!(
        l12gov_plan9(Some("t1"), &oos, &unb, 0, 0, 0, 0, &fp_t1, now),
        L10GovPlan::Send { .. }
    ));

    let fp_t2 = l10_gov_fingerprint(Some("t2"), &oos, &unb);
    assert_ne!(fp_t1, fp_t2, "task_id change changes fingerprint");
    match l12gov_plan9(Some("t2"), &oos, &unb, 0, 0, now - 60_000, 0, &fp_t1, now) {
        L10GovPlan::Send { fingerprint, text } => {
            assert_eq!(fingerprint, fp_t2);
            assert_eq!(text, build_l10_gov_text(&oos, &unb));
        }
        L10GovPlan::Skip => panic!("task_id t1->t2 with same paths must Send after cooldown"),
    }

    match l12gov_plan9(Some("t1"), &empty, &unb, 0, 0, 0, 0, "", now) {
        L10GovPlan::Send { text, .. } => {
            assert!(text.contains("unbatched_write") && text.contains("src/u.rs"));
        }
        L10GovPlan::Skip => panic!("unb-only set must Send"),
    }

    let plan_clean = l12gov_plan9(Some("t1"), &oos, &unb, 0, 0, 0, 0, "", now);
    match plan_clean {
        L10GovPlan::Send { fingerprint, text } => {
            assert_eq!(fingerprint, l10_gov_fingerprint(Some("t1"), &oos, &unb));
            assert_eq!(text, build_l10_gov_text(&oos, &unb));
        }
        L10GovPlan::Skip => panic!("all gates clear must Send"),
    }

    let oos_shuf = vec!["other/a.rs".to_string(), "other/a.rs".to_string()];
    let plan_dup = l12gov_plan9(Some("t1"), &oos_shuf, &unb, 0, 0, 0, 0, "", now);
    assert_eq!(
        plan_dup,
        l12gov_plan9(Some("t1"), &oos, &unb, 0, 0, 0, 0, "", now),
        "plan input normalized sort+dedup"
    );
}

#[test]
fn l12gov_03_post_tool_use_out_of_scope_advisory_steers_once_and_outcome_clean() {
    let home = setup_home("l12gov03-main");
    let now = now_real_ms();
    home.write_config(&json!({
        "model_limit": 100_000_000,
        "governance_enabled": true,
        "write_scope_enforce": "advisory",
        "launch": "none"
    }));
    let sid = "session_l12gov03_main";
    let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
    l12gov_seed_oos_scope(&home.paths(), sid, &["src/"], &[], Some("task_l12gov03"));
    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1_000,
        Some("test-token-l12gov03"),
    );

    let pre_payload = l12gov_write_payload(sid, &cwd, "Write", "other/z.rs");
    let pre = run_hook("pre-tool-use", &pre_payload, &home.paths(), now - 50);
    assert_eq!(pre.exit_code, 0, "advisory Pre exit 0: {}", pre.stderr);
    assert!(
        pre.stdout.is_empty() && pre.stderr.is_empty(),
        "advisory Pre external output must be clean"
    );
    assert!(
        read_scope(&fresh_session(&home.paths(), sid, now))
            .map(|s| s
                .violations
                .iter()
                .any(|v| v.kind == "out_of_scope" && !v.resolved))
            .unwrap_or(false)
    );
    assert_eq!(mock.req_count(), 0, "Pre produces 0 mock requests");
    assert_eq!(mock.conn_count(), 0, "Pre produces 0 mock TCP connections");

    let sj_before = home.sess_json(sid);
    let keys_before: BTreeSet<String> = sj_before.as_object().unwrap().keys().cloned().collect();

    let post = run_hook("post-tool-use", &pre_payload, &home.paths(), now);
    assert_clean_ok(&post);

    assert_eq!(
        mock.gets().len(),
        1,
        "exactly 1 GET session precheck (L15 NoSteer sent 0)"
    );
    assert_eq!(mock.post_count(), 1, "exactly 1 POST /steer delivered");
    assert_eq!(mock.gets()[0].path, session_api_path(sid));
    assert_eq!(mock.posts()[0].path, steer_api_path(sid));
    assert_eq!(
        mock.gets()[0].header("Authorization"),
        Some("Bearer test-token-l12gov03")
    );
    assert_eq!(
        mock.posts()[0].header("Authorization"),
        Some("Bearer test-token-l12gov03")
    );

    let body = mock.posts()[0].json();
    let pid = body["prompt_id"].as_str().unwrap();
    assert!(pid.starts_with("lh-l10gov-"), "prompt_id prefix: {pid}");
    let text = body["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("other/z.rs") && text.contains("out_of_scope"));
    assert_eq!(
        body["metadata"],
        json!({"lighthouse_guard": "l10_gov_scope"})
    );

    let sj = home.sess_json(sid);
    assert_eq!(sj[L10_GOV_LAST_AT_KEY].as_i64(), Some(now));
    assert_eq!(sj[L10_GOV_NEXT_AT_KEY].as_i64(), Some(now + 30_000));
    let expected_fp = l10_gov_fingerprint(
        Some("task_l12gov03"),
        &["other/z.rs".to_string()],
        &[] as &[String],
    );
    assert_eq!(
        sj[L10_GOV_LAST_HASH_KEY].as_str(),
        Some(expected_fp.as_str())
    );
    assert_eq!(sj["l15_last_steer_at"].as_i64(), Some(now));
    assert_eq!(
        l12gov_prefixed_keys(&home, sid, "l10_gov_"),
        vec![
            "l10_gov_steer_last_at".to_string(),
            "l10_gov_steer_last_hash".to_string(),
            "l10_gov_steer_next_at".to_string(),
        ],
        "exactly 3 l10_gov_ top-level extra keys written"
    );
    let keys_after: BTreeSet<String> = sj.as_object().unwrap().keys().cloned().collect();
    let added: BTreeSet<String> = keys_after.difference(&keys_before).cloned().collect();
    let allowed_new: BTreeSet<String> = [
        "l10_gov_steer_last_at",
        "l10_gov_steer_last_hash",
        "l10_gov_steer_next_at",
        "l15_last_steer_at",
        "l15_next_check_at",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    for k in &added {
        assert!(
            allowed_new.contains(k.as_str()),
            "unexpected new session key {k}"
        );
    }
    assert!(home.monitor_log().contains("l10-gov-steer ok"));

    // Fail-open A: mock activity == idle -> GET precheck fails, 0 POST, hook clean, rollback backoff.
    {
        let home_i = setup_home("l12gov03-idle");
        home_i.write_config(&json!({
            "model_limit": 100_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid_i = "session_l12gov03_idle";
        let cwd_i = make_session(&home_i, sid_i, Some(10_000), now - 1_000, now);
        l12gov_seed_oos_scope(
            &home_i.paths(),
            sid_i,
            &["src/"],
            &["other/z.rs"],
            Some("task_i"),
        );
        let mock_i = MockServer::start(MockBehavior {
            get_body: "{\"code\":0,\"data\":{\"activity\":\"idle\"}}".to_string(),
            ..Default::default()
        });
        write_server_files(
            &home_i,
            mock_i.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov03-i"),
        );
        let out = run_hook(
            "post-tool-use",
            &l12gov_write_payload(sid_i, &cwd_i, "Write", "other/z.rs"),
            &home_i.paths(),
            now,
        );
        assert_clean_ok(&out);
        assert_eq!(mock_i.gets().len(), 1);
        assert_eq!(
            mock_i.post_count(),
            0,
            "activity idle precheck sends 0 POST"
        );
        let sj_i = home_i.sess_json(sid_i);
        assert!(sj_i.get(L10_GOV_LAST_HASH_KEY).is_none());
        assert!(sj_i.get(L10_GOV_LAST_AT_KEY).is_none());
        assert_eq!(
            sj_i[L10_GOV_NEXT_AT_KEY].as_i64(),
            Some(now + 15_000),
            "precheck failure rollback sets 15s next_at (non-vacuous proof rollback ran)"
        );
    }

    // Fail-open B: instance points to closed loopback port -> real connection failure, hook clean.
    {
        let home_d = setup_home("l12gov03-dead");
        home_d.write_config(&json!({
            "model_limit": 100_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid_d = "session_l12gov03_dead";
        let cwd_d = make_session(&home_d, sid_d, Some(10_000), now - 1_000, now);
        l12gov_seed_oos_scope(
            &home_d.paths(),
            sid_d,
            &["src/"],
            &["other/z.rs"],
            Some("task_d"),
        );
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_port = l.local_addr().unwrap().port();
        drop(l);
        write_server_files(
            &home_d,
            dead_port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov03-d"),
        );
        let out = run_hook(
            "post-tool-use",
            &l12gov_write_payload(sid_d, &cwd_d, "Write", "other/z.rs"),
            &home_d.paths(),
            now,
        );
        assert_clean_ok(&out);
        let sj_d = home_d.sess_json(sid_d);
        assert!(sj_d.get(L10_GOV_LAST_HASH_KEY).is_none());
        assert_eq!(sj_d[L10_GOV_NEXT_AT_KEY].as_i64(), Some(now + 15_000));
    }

    // P3-01: second identical OOS path after cooldown (now + 31_000) must NOT emit a second steer POST.
    let t_second = now + 31_000;
    let second_payload = l12gov_write_payload(sid, &cwd, "Write", "other/z.rs");
    let pre2 = run_hook(
        "pre-tool-use",
        &second_payload,
        &home.paths(),
        t_second - 50,
    );
    assert_eq!(pre2.exit_code, 0, "second OOS Pre exit 0: {}", pre2.stderr);
    assert!(
        pre2.stdout.is_empty() && pre2.stderr.is_empty(),
        "second OOS Pre external output clean"
    );
    let post2 = run_hook("post-tool-use", &second_payload, &home.paths(), t_second);
    assert_clean_ok(&post2);
    assert_eq!(
        mock.post_count(),
        1,
        "P3-01: identical OOS digest at +31s must not send second steer POST"
    );
    let sc_after2 = read_scope(&fresh_session(&home.paths(), sid, t_second)).unwrap();
    assert!(
        current_unbatched_write_paths(&sc_after2).is_empty(),
        "current_unbatched_write_paths must stay empty after second OOS write"
    );
    assert_eq!(
        home.sess_json(sid)[L10_GOV_LAST_HASH_KEY].as_str(),
        Some(expected_fp.as_str()),
        "last_hash remains the (oos, []) fingerprint"
    );

    // P3-01 positive control: new distinct OOS path after cooldown (now + 62_000) sends second POST.
    let t_third = now + 62_000;
    let third_payload = l12gov_write_payload(sid, &cwd, "Write", "other/y.rs");
    let pre3 = run_hook("pre-tool-use", &third_payload, &home.paths(), t_third - 50);
    assert_eq!(pre3.exit_code, 0, "third OOS Pre exit 0: {}", pre3.stderr);
    assert!(
        pre3.stdout.is_empty() && pre3.stderr.is_empty(),
        "third OOS Pre external output clean"
    );
    let post3 = run_hook("post-tool-use", &third_payload, &home.paths(), t_third);
    assert_clean_ok(&post3);
    assert_eq!(
        mock.post_count(),
        2,
        "positive control: changed OOS digest after cooldown must send a new POST"
    );
    let p3_body = mock.posts()[1].json();
    let p3_text = p3_body["content"][0]["text"].as_str().unwrap();
    assert!(
        p3_text.contains("other/y.rs") && p3_text.contains("out_of_scope"),
        "second POST targets new OOS path: {p3_text}"
    );
}

#[test]
fn l12gov_04_repeat_identical_digest_not_resent_and_new_path_change_sends_after_min_gap() {
    // Part 1: identical set at now + 60_000 is suppressed by last_hash (all cooldowns expired).
    {
        let home = setup_home("l12gov04-a");
        let t0 = now_real_ms();
        let sid = "session_l12gov04_a";
        make_session(&home, sid, Some(10_000), t0 - 1_000, t0);
        l12gov_seed_oos_scope(
            &home.paths(),
            sid,
            &["src/"],
            &["other/p1.rs"],
            Some("task_l12gov04a"),
        );
        let paths = home.paths();
        let fake = GovMockTransport::new(fake_turn_get_ok(), fake_steer_ok());

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, t0, &fake),
            L10GovSteerOutcome::SentOk
        );
        assert_eq!(fake.post_count(), 1);
        assert_eq!(fake.get_count(), 1);
        let fp1 = l10_gov_fingerprint(
            Some("task_l12gov04a"),
            &["other/p1.rs".to_string()],
            &[] as &[String],
        );
        assert_eq!(
            fresh_session(&paths, sid, t0).extra[L10_GOV_LAST_HASH_KEY],
            json!(fp1)
        );

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, t0 + 60_000, &fake),
            L10GovSteerOutcome::Skipped,
            "same set at now + 60_000 skipped by hash repeat"
        );
        assert_eq!(
            fake.post_count(),
            1,
            "0 new POST for identical digest after 60s"
        );
        assert_eq!(
            fake.get_count(),
            1,
            "0 new GET because skip decided inside state lock"
        );
        assert_eq!(
            fresh_session(&paths, sid, t0).extra[L10_GOV_LAST_AT_KEY].as_i64(),
            Some(t0),
            "Skipped run does not touch last_at"
        );
    }

    // Part 2: changed set cooldown 29_999 Skip / 30_000 Send / 29_999 Skip, then scope remedy back to sent hash.
    {
        let home = setup_home("l12gov04-b");
        let t0 = now_real_ms();
        let sid = "session_l12gov04_b";
        make_session(&home, sid, Some(10_000), t0 - 1_000, t0);
        let paths = home.paths();
        l12gov_seed_oos_scope(
            &paths,
            sid,
            &["src/"],
            &["other/p1.rs"],
            Some("task_l12gov04b"),
        );
        let fake = GovMockTransport::new(fake_turn_get_ok(), fake_steer_ok());

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, t0, &fake),
            L10GovSteerOutcome::SentOk
        );
        assert_eq!(fake.post_count(), 1);
        let pid1 = fake.post_bodies()[0]["prompt_id"]
            .as_str()
            .unwrap()
            .to_string();
        let hash1 = fresh_session(&paths, sid, t0).extra[L10_GOV_LAST_HASH_KEY]
            .as_str()
            .unwrap()
            .to_string();

        let add_oos = |rel: &str| {
            let rel_s = rel.to_string();
            let detail = format!("写集越界路径：{rel_s}");
            patch_sess_extra(&paths, sid, move |sess| {
                let mut sc = read_scope(sess).unwrap();
                sc.push_violation(Violation {
                    kind: "out_of_scope".to_string(),
                    detail: detail.clone(),
                    at: t0 + 10_000,
                    batch_id: None,
                    resolved: false,
                });
                write_scope(sess, &sc);
            });
        };

        add_oos("other/p2.rs");
        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, t0 + 29_999, &fake),
            L10GovSteerOutcome::Skipped,
            "changed set at 29_999ms since last send skipped by min interval"
        );
        assert_eq!(fake.post_count(), 1, "no POST inside 29_999ms interval");
        assert_eq!(fake.get_count(), 1);

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, t0 + 30_000, &fake),
            L10GovSteerOutcome::SentOk,
            "changed set at 30_000ms since last send sends exactly 1 new POST"
        );
        assert_eq!(fake.post_count(), 2);
        assert_eq!(fake.get_count(), 2);
        let bodies = fake.post_bodies();
        let pid2 = bodies[1]["prompt_id"].as_str().unwrap().to_string();
        assert_ne!(pid1, pid2, "new prompt_id after new path added");
        let expected_fp2 = l10_gov_fingerprint(
            Some("task_l12gov04b"),
            &["other/p1.rs".to_string(), "other/p2.rs".to_string()],
            &[] as &[String],
        );
        let sj_after2 = home.sess_json(sid);
        assert_eq!(
            sj_after2[L10_GOV_LAST_HASH_KEY].as_str(),
            Some(expected_fp2.as_str())
        );
        assert_ne!(
            sj_after2[L10_GOV_LAST_HASH_KEY].as_str().unwrap(),
            hash1.as_str()
        );
        assert_eq!(sj_after2[L10_GOV_LAST_AT_KEY].as_i64(), Some(t0 + 30_000));

        add_oos("other/p3.rs");
        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, t0 + 30_000 + 29_999, &fake),
            L10GovSteerOutcome::Skipped,
            "third path added: at last_send + 29_999 (<30s) still skipped"
        );
        assert_eq!(fake.post_count(), 2, "third path not sent inside cooldown");
        assert_eq!(fake.get_count(), 2);
        assert_eq!(
            fresh_session(&paths, sid, t0).extra[L10_GOV_LAST_AT_KEY].as_i64(),
            Some(t0 + 30_000)
        );

        // User extends scope to cover other/p3.rs before that 3rd-path digest was ever sent:
        // current_out_of_scope_paths drops p3 -> set returns to S2 whose hash == last_hash.
        patch_sess_extra(&paths, sid, |sess| {
            let mut sc = read_scope(sess).unwrap();
            sc.paths.push("other/p3.rs".to_string());
            write_scope(sess, &sc);
        });
        let sc_now = read_scope(&fresh_session(&paths, sid, t0)).unwrap();
        assert!(
            sc_now.violations.iter().any(|v| v.kind == "out_of_scope"
                && v.detail == "写集越界路径：other/p3.rs"
                && !v.resolved),
            "p3 violation record itself remains unresolved in storage"
        );
        assert_eq!(
            current_out_of_scope_paths(&sc_now),
            vec!["other/p1.rs".to_string(), "other/p2.rs".to_string()],
            "current_out_of_scope_paths filters scope-extended p3 out"
        );
        let fp_with_p3 = l10_gov_fingerprint(
            Some("task_l12gov04b"),
            &[
                "other/p1.rs".to_string(),
                "other/p2.rs".to_string(),
                "other/p3.rs".to_string(),
            ],
            &[] as &[String],
        );
        assert_ne!(
            fp_with_p3, expected_fp2,
            "non-vacuous: without scope filter hash would differ"
        );

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, t0 + 60_000, &fake),
            L10GovSteerOutcome::Skipped,
            "remedied set back to S2 hash == last_hash -> Skip even with cooldowns expired"
        );
        assert_eq!(
            fake.post_count(),
            2,
            "remedied back to already-sent set sends 0 new POST"
        );
        assert_eq!(fake.get_count(), 2, "0 new GET on hash-skip");

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, (t0 + 60_000) + 60_000, &fake),
            L10GovSteerOutcome::Skipped
        );
        assert_eq!(fake.post_count(), 2);
        assert_eq!(fake.get_count(), 2);
    }
}

#[test]
fn l12gov_05_same_post_tool_use_never_sends_two_steers_with_l15_context_or_postcompact() {
    // Sub-case a: L15 sends ContextSwitch in same PostToolUse -> total steer POST == 1, metadata.lighthouse_guard == "l15".
    {
        let home = setup_home("l12gov05-a");
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 1_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov05_a";
        let cwd = make_session(&home, sid, Some(820_000), now - 1_000, now);
        l12gov_seed_oos_scope(
            &home.paths(),
            sid,
            &["src/"],
            &["other/seed.rs"],
            Some("task_l12gov05a"),
        );
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("l15_next_check_at", Value::from(0));
        });
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov05a"),
        );
        let wp = l12gov_write_payload(sid, &cwd, "Write", "other/z.rs");
        let pre = run_hook("pre-tool-use", &wp, &home.paths(), now - 10);
        assert_eq!(pre.exit_code, 0);
        assert_eq!(mock.post_count(), 0, "Pre emits 0 POST");
        assert!(
            !current_out_of_scope_paths(
                &read_scope(&fresh_session(&home.paths(), sid, now)).unwrap()
            )
            .is_empty(),
            "precondition: unresolved oos present before Post"
        );

        let post = run_hook("post-tool-use", &wp, &home.paths(), now);
        assert_clean_ok(&post);
        assert_eq!(
            mock.post_count(),
            1,
            "sub-scenario a: total POST /steer == 1"
        );
        assert_eq!(
            mock.posts()
                .iter()
                .filter(|r| r.path == steer_api_path(sid))
                .count(),
            1
        );
        let b = mock.posts()[0].json();
        assert_eq!(
            b["metadata"]["lighthouse_guard"],
            json!("l15"),
            "L15 wins shared channel"
        );
        assert_eq!(b["metadata"]["kind"], json!("context_switch"));
        let sj = home.sess_json(sid);
        assert!(
            sj.get(L10_GOV_LAST_HASH_KEY).is_none(),
            "gov hash not written"
        );
        assert!(l12gov_prefixed_keys(&home, sid, "l10_gov_").is_empty());
        assert_eq!(sj["l15_last_steer_at"].as_i64(), Some(now));
    }

    // Sub-case a2: L15 sends PostCompactVerify -> total POST == 1 with lighthouse_guard "l15", gov skipped.
    {
        let home = setup_home("l12gov05-a2");
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 1_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov05_a2";
        let cwd = make_session(&home, sid, Some(55_000), now - 1_000, now);
        l12gov_seed_oos_scope(
            &home.paths(),
            sid,
            &["src/"],
            &["other/seed.rs"],
            Some("task_l12gov05a2"),
        );
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("last_compaction_at", Value::from(now - 30_000));
            sess.set_extra("l15_next_check_at", Value::from(0));
        });
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov05a2"),
        );
        let wp = l12gov_write_payload(sid, &cwd, "Write", "other/z.rs");
        let pre = run_hook("pre-tool-use", &wp, &home.paths(), now - 10);
        assert_eq!(pre.exit_code, 0);
        assert_eq!(mock.post_count(), 0);
        assert!(
            current_out_of_scope_paths(
                &read_scope(&fresh_session(&home.paths(), sid, now)).unwrap()
            )
            .contains(&"other/z.rs".to_string())
        );
        let out = run_hook("post-tool-use", &wp, &home.paths(), now);
        assert_clean_ok(&out);
        assert_eq!(
            mock.post_count(),
            1,
            "sub-scenario a2: total POST /steer == 1"
        );
        let b = mock.posts()[0].json();
        assert_eq!(b["metadata"]["lighthouse_guard"], json!("l15"));
        assert_eq!(b["metadata"]["kind"], json!("post_compact_verify"));
        assert!(l12gov_prefixed_keys(&home, sid, "l10_gov_").is_empty());
    }

    // Sub-case b: L15 attempts POST and fails (HTTP 500) -> l15_next_check_at = now + 15s backoff; gov skips; total POST attempts == 1.
    {
        let home = setup_home("l12gov05-b");
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 1_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov05_b";
        let cwd = make_session(&home, sid, Some(820_000), now - 1_000, now);
        l12gov_seed_oos_scope(
            &home.paths(),
            sid,
            &["src/"],
            &["other/seed.rs"],
            Some("task_l12gov05b"),
        );
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("l15_next_check_at", Value::from(0));
        });
        let mock = MockServer::start(MockBehavior {
            post_status: 500,
            post_body: "{\"code\":500,\"msg\":\"injected l15 failure\"}".to_string(),
            ..Default::default()
        });
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov05b"),
        );
        let wp = l12gov_write_payload(sid, &cwd, "Write", "other/z.rs");
        let pre = run_hook("pre-tool-use", &wp, &home.paths(), now - 10);
        assert_eq!(pre.exit_code, 0);
        assert_eq!(mock.post_count(), 0);
        assert!(
            current_out_of_scope_paths(
                &read_scope(&fresh_session(&home.paths(), sid, now)).unwrap()
            )
            .contains(&"other/z.rs".to_string())
        );
        let out = run_hook("post-tool-use", &wp, &home.paths(), now);
        assert_clean_ok(&out);
        assert_eq!(
            mock.post_count(),
            1,
            "sub-scenario b: only L15's single failed POST attempted, gov sends 0 second POST"
        );
        assert_eq!(
            mock.gets().len(),
            1,
            "only L15 GET precheck sent, gov 0 GET"
        );
        assert_eq!(
            mock.posts()[0].json()["metadata"]["lighthouse_guard"],
            json!("l15")
        );
        let sj = home.sess_json(sid);
        assert_eq!(
            sj["l15_next_check_at"].as_i64(),
            Some(now + 15_000),
            "L15 failure backoff l15_next_check_at = now + 15_000 set"
        );
        assert_eq!(
            sj["l15_last_steer_at"].as_i64(),
            Some(0),
            "L15 rollback restored l15_last_steer_at so backoff rule 5 is what blocks gov"
        );
        assert!(l12gov_prefixed_keys(&home, sid, "l10_gov_").is_empty());
        let sc = read_scope(&fresh_session(&home.paths(), sid, now)).unwrap();
        assert!(
            sc.violations
                .iter()
                .any(|v| v.kind == "out_of_scope" && !v.resolved),
            "gov still has pending violation (wanted to send, skipped by backoff)"
        );
    }

    // Sub-case c: L15 NoSteer -> total POST == 1 and it is governance reminder.
    {
        let home = setup_home("l12gov05-c");
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 100_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov05_c";
        let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
        l12gov_seed_oos_scope(
            &home.paths(),
            sid,
            &["src/"],
            &["other/seed.rs"],
            Some("task_l12gov05c"),
        );
        patch_sess_extra(&home.paths(), sid, |sess| {
            sess.set_extra("l15_next_check_at", Value::from(0));
        });
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov05c"),
        );
        let wp = l12gov_write_payload(sid, &cwd, "Write", "other/z.rs");
        let pre = run_hook("pre-tool-use", &wp, &home.paths(), now - 10);
        assert_eq!(pre.exit_code, 0);
        assert_eq!(mock.post_count(), 0);
        assert!(
            current_out_of_scope_paths(
                &read_scope(&fresh_session(&home.paths(), sid, now)).unwrap()
            )
            .contains(&"other/z.rs".to_string())
        );
        let out = run_hook("post-tool-use", &wp, &home.paths(), now);
        assert_clean_ok(&out);
        assert_eq!(mock.post_count(), 1, "sub-scenario c: total POST == 1");
        assert_eq!(
            mock.gets().len(),
            1,
            "sub-scenario c: only gov GET precheck (L15 NoSteer 0 GET)"
        );
        assert_eq!(home.sess_json(sid)[L10_GOV_LAST_AT_KEY].as_i64(), Some(now));
        assert_eq!(
            mock.posts()[0].json()["metadata"]["lighthouse_guard"],
            json!("l10_gov_scope")
        );
    }
}

#[test]
fn l12gov_06_in_scope_unbatched_write_advisory_also_reminded_distinguishes_kinds() {
    // Sub-case 1: in-scope write without begin_write_batch -> unbatched_write recorded & reminded once.
    {
        let home = setup_home("l12gov06-unb");
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 100_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov06_unb";
        let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
        l12gov_seed_oos_scope(&home.paths(), sid, &["src/"], &[], Some("task_l12gov06u"));
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov06u"),
        );

        let wp = l12gov_write_payload(sid, &cwd, "Write", "src/in.rs");
        let pre = run_hook("pre-tool-use", &wp, &home.paths(), now - 10);
        assert_eq!(pre.exit_code, 0, "in-scope unbatched advisory Pre exit 0");
        assert!(pre.stdout.is_empty() && pre.stderr.is_empty());
        assert_eq!(mock.req_count(), 0);
        {
            let sc = read_scope(&fresh_session(&home.paths(), sid, now)).unwrap();
            assert_eq!(
                current_unbatched_write_paths(&sc),
                vec!["src/in.rs".to_string()]
            );
            assert_eq!(
                sc.violations
                    .iter()
                    .filter(|v| v.kind == "unbatched_write"
                        && v.detail == "未调用 begin_write_batch 的写集内写入：src/in.rs"
                        && !v.resolved)
                    .count(),
                1
            );
        }

        let post = run_hook("post-tool-use", &wp, &home.paths(), now);
        assert_clean_ok(&post);
        assert_eq!(mock.gets().len(), 1);
        assert_eq!(
            mock.post_count(),
            1,
            "unbatched_write advisory sends 1 steer"
        );
        let b = mock.posts()[0].json();
        let text = b["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("unbatched_write") && text.contains("unbatched_write 1 个"));
        assert!(text.contains("src/in.rs"));
        assert!(text.contains("out_of_scope 0 个"));
        assert_eq!(b["metadata"], json!({"lighthouse_guard": "l10_gov_scope"}));
    }

    // Sub-case 2: both out_of_scope and unbatched_write present on distinct paths -> 1 merged steer.
    {
        let home = setup_home("l12gov06-both");
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 100_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov06_both";
        let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
        let mut scope = ScopeState {
            task_id: Some("task_l12gov06both".to_string()),
            scope_id: Some("ws_both".to_string()),
            scope_ids: vec!["ws_both".to_string()],
            paths: vec!["src/".to_string()],
            next_batch_index: 1,
            ..Default::default()
        };
        scope.push_violation(Violation {
            kind: "out_of_scope".to_string(),
            detail: "写集越界路径：other/a.rs".to_string(),
            at: now - 2_000,
            batch_id: None,
            resolved: false,
        });
        scope.push_violation(Violation {
            kind: "unbatched_write".to_string(),
            detail: "未调用 begin_write_batch 的写集内写入：src/b.rs".to_string(),
            at: now - 1_000,
            batch_id: None,
            resolved: false,
        });
        l12gov_store_scope(&home.paths(), sid, &scope);

        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov06b"),
        );
        let wp = l12gov_write_payload(sid, &cwd, "Write", "src/b.rs");
        let out = run_hook("post-tool-use", &wp, &home.paths(), now);
        assert_clean_ok(&out);
        assert_eq!(
            mock.post_count(),
            1,
            "two kinds merged into exactly 1 steer POST"
        );
        let b = mock.posts()[0].json();
        let text = b["content"][0]["text"].as_str().unwrap();
        for needle in [
            "out_of_scope",
            "unbatched_write",
            "other/a.rs",
            "src/b.rs",
            "out_of_scope 1 个",
            "unbatched_write 1 个",
        ] {
            assert!(
                text.contains(needle),
                "merged text missing {needle}: {text}"
            );
        }
        assert_eq!(b["metadata"]["lighthouse_guard"], json!("l10_gov_scope"));
    }
}

#[test]
fn l12gov_07_strict_and_deny_exit2_still_hard_block_and_never_post_steer() {
    let now = now_real_ms();
    // (1) strict out-of-scope Pre blocks exit 2 repeatedly without self-downgrade; after explicit
    // downgraded_advisory=true patch strict Pre exits 0 and records advisory unresolved oos; 0 network.
    {
        let home = setup_home("l12gov07-strict");
        home.write_config(&json!({
            "governance_enabled": true,
            "write_scope_enforce": "strict",
            "model_limit": 100_000_000,
            "launch": "none"
        }));
        let sid = "session_l12gov07_strict";
        let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
        l12gov_seed_oos_scope(&home.paths(), sid, &["src/"], &[], Some("task_l12gov07s"));
        assert!(
            !read_scope(&fresh_session(&home.paths(), sid, now))
                .unwrap()
                .downgraded_advisory,
            "downgraded_advisory initially false"
        );
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov07s"),
        );

        let wp1 = l12gov_write_payload(sid, &cwd, "Write", "other/strict.rs");
        let pre1 = run_hook("pre-tool-use", &wp1, &home.paths(), now);
        assert_eq!(
            pre1.exit_code, 2,
            "strict first out-of-scope blocks: {}",
            pre1.stderr
        );
        assert!(pre1.stderr.contains("写集越界") && pre1.stderr.contains("strict"));
        assert!(pre1.stdout.is_empty());
        assert_eq!(
            mock.req_count(),
            0,
            "strict exit 2 Pre emits 0 HTTP requests"
        );
        assert_eq!(mock.conn_count(), 0, "strict exit 2 Pre opens 0 sockets");
        assert!(
            !read_scope(&fresh_session(&home.paths(), sid, now))
                .unwrap()
                .downgraded_advisory,
            "strict Pre blocked-before-exec out_of_scope must NOT set downgraded_advisory"
        );
        // Repeated strict Pre on another out-of-scope path still exit 2 (no self-downgrade release)
        // and leaves no unresolved ghost violations.
        let wp_mid = l12gov_write_payload(sid, &cwd, "Write", "other/strict_mid.rs");
        let pre_mid = run_hook("pre-tool-use", &wp_mid, &home.paths(), now + 50);
        assert_eq!(
            pre_mid.exit_code, 2,
            "second strict out-of-scope Pre still exit 2 without self-downgrade: {}",
            pre_mid.stderr
        );
        assert_eq!(pre_mid.stdout.as_str(), "");
        {
            let sc_mid = read_scope(&fresh_session(&home.paths(), sid, now + 50)).unwrap();
            assert!(!sc_mid.downgraded_advisory);
            assert!(
                !sc_mid.violations.iter().any(|v| !v.resolved),
                "strict Pre blocked items are resolved:true audit entries, not unresolved debt"
            );
        }

        patch_sess_extra(&home.paths(), sid, |sess| {
            let mut sc = read_scope(sess).unwrap();
            sc.downgraded_advisory = true;
            write_scope(sess, &sc);
        });
        let wp2 = l12gov_write_payload(sid, &cwd, "Write", "other/strict2.rs");
        let pre2 = run_hook("pre-tool-use", &wp2, &home.paths(), now + 100);
        assert_eq!(
            pre2.exit_code, 0,
            "after downgraded_advisory=true strict Pre downgrades to exit 0"
        );
        assert!(pre2.stdout.is_empty() && pre2.stderr.is_empty());
        assert!(
            read_scope(&fresh_session(&home.paths(), sid, now + 100))
                .map(|s| s
                    .violations
                    .iter()
                    .any(|v| v.kind == "out_of_scope" && v.detail.contains("other/strict2.rs")))
                .unwrap_or(false)
        );
        assert_eq!(
            mock.req_count(),
            0,
            "Pre advisory still 0 HTTP requests to mock"
        );
        assert_eq!(mock.post_count(), 0);
        assert!(mock.gets().is_empty());
    }

    // (2) deny_action (Bash command string only, never executed) blocks exit 2 even in advisory config, 0 network.
    {
        let home = setup_home("l12gov07-deny");
        home.write_config(&json!({
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "model_limit": 100_000_000,
            "launch": "none"
        }));
        let sid = "session_l12gov07_deny";
        let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
        l12gov_seed_oos_scope(&home.paths(), sid, &["src/"], &[], Some("task_l12gov07d"));
        patch_sess_extra(&home.paths(), sid, |sess| {
            let mut sc = read_scope(sess).unwrap();
            sc.downgraded_advisory = true;
            write_scope(sess, &sc);
        });
        let mock = MockServer::start(MockBehavior::default());
        write_server_files(
            &home,
            mock.port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov07d"),
        );

        let deny_payload = json!({
            "session_id": sid,
            "cwd": cwd,
            "tool_name": "Bash",
            "tool_input": {"command": "git push origin main"}
        });
        let d1 = run_hook("pre-tool-use", &deny_payload, &home.paths(), now);
        assert_eq!(
            d1.exit_code, 2,
            "deny_action blocks in advisory and regardless of downgraded_advisory"
        );
        assert!(d1.stderr.contains("命中硬禁止动作"), "stderr={}", d1.stderr);
        assert!(
            d1.stderr.contains("请停下并询问用户"),
            "stderr={}",
            d1.stderr
        );
        assert_eq!(mock.req_count(), 0, "deny exit 2 emits 0 HTTP requests");
        assert_eq!(mock.conn_count(), 0, "deny exit 2 opens 0 sockets");

        let d2 = run_hook("pre-tool-use", &deny_payload, &home.paths(), now + 10);
        assert_eq!(d2.exit_code, 2);
        assert_eq!(mock.post_count(), 0);
        assert_eq!(mock.req_count(), 0);
        let sc = read_scope(&fresh_session(&home.paths(), sid, now)).unwrap();
        assert_eq!(
            sc.violations
                .iter()
                .filter(|v| v.kind == "deny_action:git_push")
                .count(),
            2,
            "deny_action violations are not deduplicated"
        );
    }
}

#[test]
fn l12gov_08_timeout_after_send_keeps_claim_and_prompt_id_replay_body_identical() {
    // Part 1: injected L15Transport Timeout keeps atomic claim and hash; immediate retry Skipped.
    {
        let home = setup_home("l12gov08-fake");
        let now = now_real_ms();
        let sid = "session_l12gov08_fake";
        make_session(&home, sid, Some(10_000), now - 1_000, now);
        let paths = home.paths();
        let mut sc = ScopeState {
            task_id: Some("task_l12gov08".to_string()),
            paths: vec!["src/".to_string()],
            ..Default::default()
        };
        for p in ["other/t2.rs", "other/t1.rs"] {
            sc.push_violation(Violation {
                kind: "out_of_scope".to_string(),
                detail: format!("写集越界路径：{p}"),
                at: now - 500,
                batch_id: None,
                resolved: false,
            });
        }
        l12gov_store_scope(&paths, sid, &sc);
        patch_sess_extra(&paths, sid, |sess| {
            sess.set_extra("l15_last_steer_band", Value::from(4));
            sess.set_extra("l15_postcompact_notice_for", Value::from(555_000i64));
        });

        let fake = GovMockTransport::new(fake_turn_get_ok(), TransportResult::Timeout);
        let oos_sorted = vec!["other/t1.rs".to_string(), "other/t2.rs".to_string()];
        let unb_empty: Vec<String> = Vec::new();
        let fp = l10_gov_fingerprint(Some("task_l12gov08"), &oos_sorted, &unb_empty);
        let text = build_l10_gov_text(&oos_sorted, &unb_empty);
        let expected_body = build_l10_gov_steer_body(sid, &fp, &text);

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, now, &fake),
            L10GovSteerOutcome::TimeoutAfterSend
        );
        let sj = home.sess_json(sid);
        assert_eq!(sj[L10_GOV_LAST_AT_KEY].as_i64(), Some(now));
        assert_eq!(sj[L10_GOV_NEXT_AT_KEY].as_i64(), Some(now + 30_000));
        assert_eq!(sj[L10_GOV_LAST_HASH_KEY].as_str(), Some(fp.as_str()));
        assert_eq!(sj["l15_last_steer_at"].as_i64(), Some(now));
        assert_eq!(
            sj["l15_last_steer_band"].as_i64(),
            Some(4),
            "gov never touches band"
        );
        assert_eq!(
            sj["l15_postcompact_notice_for"].as_i64(),
            Some(555_000),
            "gov never touches postcompact_notice_for"
        );
        assert!(
            sj.get("l15_next_check_at").is_none(),
            "gov never writes l15_next_check_at"
        );
        assert_eq!(fake.get_count(), 1);
        assert_eq!(fake.post_count(), 1);
        assert_eq!(fake.get_timeouts(), vec![600u64]);
        assert_eq!(fake.post_timeouts(), vec![900u64]);
        assert_eq!(fake.post_bodies()[0], expected_body);

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, now + 1_000, &fake),
            L10GovSteerOutcome::Skipped,
            "immediate retry after TimeoutAfterSend is Skipped"
        );
        assert_eq!(fake.post_count(), 1, "mock POST total count stays 1");
        assert_eq!(fake.get_count(), 1, "mock GET total count stays 1");

        let body_a = build_l10_gov_steer_body(sid, &fp, &text);
        let body_b = build_l10_gov_steer_body(sid, &fp, &text);
        assert_eq!(body_a, body_b);
        assert_eq!(
            serde_json::to_string(&body_a).unwrap().as_bytes(),
            serde_json::to_string(&body_b).unwrap().as_bytes(),
            "same (session_id, fingerprint, text) yields byte-identical replay body"
        );
        assert_eq!(body_a["prompt_id"], body_b["prompt_id"]);
        assert_eq!(body_a, fake.post_bodies()[0]);
        let log_txt = home.monitor_log();
        assert!(log_txt.contains("l10-gov-steer timeout-after-send"));
        assert!(log_txt.contains("note=dispatched_cooldown"));
    }

    // Part 2: real loopback TCP wire test reusing MockBehavior.post_delay_ms (1300ms > 900ms client POST timeout).
    // MockServer records full request head + Content-Length body into shared.requests BEFORE sleeping post_delay_ms,
    // so mock.posts() contains the complete received POST body even though client times out first.
    {
        let home = setup_home("l12gov08-wire");
        let now = now_real_ms();
        let sid = "session_l12gov08_wire";
        make_session(&home, sid, Some(10_000), now - 1_000, now);
        let paths = home.paths();
        let mut sc = ScopeState {
            task_id: Some("task_l12gov08_wire".to_string()),
            paths: vec!["src/".to_string()],
            ..Default::default()
        };
        sc.push_violation(Violation {
            kind: "out_of_scope".to_string(),
            detail: "写集越界路径：other/wire_to.rs".to_string(),
            at: now - 500,
            batch_id: None,
            resolved: false,
        });
        l12gov_store_scope(&paths, sid, &sc);

        let mock = MockServer::start(MockBehavior {
            post_delay_ms: 1_300,
            ..Default::default()
        });
        let token = "test-token-l12gov08-wire";
        let inst = ServerInstance {
            host: "127.0.0.1".to_string(),
            port: mock.port,
            heartbeat_at: now as f64,
            server_id: Value::Null,
        };
        let tr = LhCoreApiTransport::new(inst, token.to_string()).expect("loopback transport");

        let t_start = Instant::now();
        let out = run_l10_gov_with_transport(&paths, sid, now, &tr);
        let elapsed = t_start.elapsed();
        assert_eq!(out, L10GovSteerOutcome::TimeoutAfterSend);
        assert!(
            elapsed.as_millis() >= 700 && elapsed.as_millis() < 1_250,
            "client 900ms timeout fires before server 1300ms delayed response; elapsed={elapsed:?}"
        );

        assert_eq!(
            mock.gets().len(),
            1,
            "wire GET precheck reached server once"
        );
        assert_eq!(mock.posts().len(), 1, "server recorded 1 POST request");
        assert_eq!(mock.posts()[0].path, steer_api_path(sid));
        assert_eq!(
            mock.posts()[0].header("Authorization"),
            Some("Bearer test-token-l12gov08-wire")
        );
        let expected_fp = l10_gov_fingerprint(
            Some("task_l12gov08_wire"),
            &["other/wire_to.rs".to_string()],
            &[] as &[String],
        );
        let expected_text = build_l10_gov_text(&["other/wire_to.rs".to_string()], &[]);
        let expected_body = build_l10_gov_steer_body(sid, &expected_fp, &expected_text);
        assert_eq!(
            mock.posts()[0].json(),
            expected_body,
            "server received complete untruncated POST JSON body"
        );
        let raw_body_str = String::from_utf8(mock.posts()[0].body.clone()).unwrap();
        assert!(raw_body_str.contains(&expected_text));

        let sj = home.sess_json(sid);
        assert_eq!(sj[L10_GOV_LAST_AT_KEY].as_i64(), Some(now));
        assert_eq!(sj[L10_GOV_NEXT_AT_KEY].as_i64(), Some(now + 30_000));
        assert_eq!(
            sj[L10_GOV_LAST_HASH_KEY].as_str(),
            Some(expected_fp.as_str())
        );
        assert_eq!(sj["l15_last_steer_at"].as_i64(), Some(now));
    }
}

#[test]
fn l12gov_09_failed_status_and_connection_refused_rollback_and_15s_backoff_and_loopback_only() {
    // Status convention: HTTP Ok{status,..} non-success envelope -> Failed(status) (e.g. 500 -> 500,
    // status 200 with code 123 -> 200); TransportResult::Failed -> Failed(0).
    let post_cases: Vec<(TransportResult, L10GovSteerOutcome, bool, u16)> = vec![
        (
            TransportResult::Ok {
                status: 500,
                json: Some(json!({"code": 500, "msg": "http 500"})),
            },
            L10GovSteerOutcome::Failed(500),
            false,
            500,
        ),
        (
            TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 123, "msg": "biz fail"})),
            },
            L10GovSteerOutcome::Failed(200),
            true,
            200,
        ),
        (
            TransportResult::Failed("injected transport refused".to_string()),
            L10GovSteerOutcome::Failed(0),
            false,
            0,
        ),
        (
            TransportResult::Ok {
                status: 503,
                json: None,
            },
            L10GovSteerOutcome::Failed(503),
            true,
            503,
        ),
    ];

    for (idx, (post_res, expected_out, prev_exists, status_for_log)) in
        post_cases.into_iter().enumerate()
    {
        let home = setup_home(&format!("l12gov09-post-{idx}"));
        let now = now_real_ms();
        let sid = format!("session_l12gov09_p{idx}");
        make_session(&home, &sid, Some(10_000), now - 1_000, now);
        let paths = home.paths();
        l12gov_seed_oos_scope(
            &paths,
            &sid,
            &["src/"],
            &["other/fail.rs"],
            Some("task_l12gov09"),
        );
        let prev_l10_at = now - 120_000;
        let prev_l10_next = now - 90_000;
        let prev_l10_hash = "1111222233334444";
        let prev_l15_at = now - 120_000;
        if prev_exists {
            patch_sess_extra(&paths, &sid, |sess| {
                sess.set_extra(L10_GOV_LAST_AT_KEY, Value::from(prev_l10_at));
                sess.set_extra(L10_GOV_NEXT_AT_KEY, Value::from(prev_l10_next));
                sess.set_extra(L10_GOV_LAST_HASH_KEY, Value::from(prev_l10_hash));
                sess.set_extra("l15_last_steer_at", Value::from(prev_l15_at));
            });
        }
        patch_sess_extra(&paths, &sid, |sess| {
            sess.set_extra("l15_last_steer_band", Value::from(7));
            sess.set_extra("l15_postcompact_notice_for", Value::from(88_888i64));
        });

        let fake = GovMockTransport::new(fake_turn_get_ok(), post_res);
        assert_eq!(
            run_l10_gov_with_transport(&paths, &sid, now, &fake),
            expected_out,
            "case {idx} outcome matches Failed(status|0) convention"
        );
        assert_eq!(fake.get_count(), 1);
        assert_eq!(fake.post_count(), 1);

        let sj = home.sess_json(&sid);
        assert_eq!(
            sj[L10_GOV_NEXT_AT_KEY].as_i64(),
            Some(now.saturating_add(L10_GOV_FAILURE_BACKOFF_MS)),
            "backoff next_at == now + 15_000"
        );
        assert_eq!(L10_GOV_FAILURE_BACKOFF_MS, 15_000);
        assert!(
            sj.get("l15_next_check_at").is_none(),
            "gov never writes l15_next_check_at (rollback_l15_claim NOT used)"
        );
        assert_eq!(sj["l15_last_steer_band"].as_i64(), Some(7));
        assert_eq!(sj["l15_postcompact_notice_for"].as_i64(), Some(88_888));
        if prev_exists {
            assert_eq!(sj[L10_GOV_LAST_AT_KEY].as_i64(), Some(prev_l10_at));
            assert_eq!(sj[L10_GOV_LAST_HASH_KEY].as_str(), Some(prev_l10_hash));
            assert_eq!(sj["l15_last_steer_at"].as_i64(), Some(prev_l15_at));
        } else {
            assert!(
                sj.get(L10_GOV_LAST_AT_KEY).is_none(),
                "prev None last_at key removed"
            );
            assert!(
                sj.get(L10_GOV_LAST_HASH_KEY).is_none(),
                "prev None last_hash key removed (no sent hash left)"
            );
            assert!(
                sj.get("l15_last_steer_at").is_none(),
                "prev None l15_last_steer_at key removed"
            );
        }
        assert!(
            home.monitor_log().contains(&format!(
                "l10-gov-steer failed sid={sid} status={status_for_log}"
            )),
            "failure log line written with status={status_for_log}"
        );

        fake.set_post_res(fake_steer_ok());
        assert_eq!(
            run_l10_gov_with_transport(&paths, &sid, now + 14_999, &fake),
            L10GovSteerOutcome::Skipped,
            "inside 15s backoff (14_999) Skipped"
        );
        assert_eq!(fake.get_count(), 1, "0 new GET inside 15s backoff");
        assert_eq!(fake.post_count(), 1, "0 new POST inside 15s backoff");

        assert_eq!(
            run_l10_gov_with_transport(&paths, &sid, now + 15_000, &fake),
            L10GovSteerOutcome::SentOk,
            "at now + 15_000 retry allowed and sends 1 POST"
        );
        assert_eq!(fake.get_count(), 2);
        assert_eq!(
            fake.post_count(),
            2,
            "exactly 1 new POST after backoff expires"
        );
        let sj_ok = home.sess_json(&sid);
        assert_eq!(sj_ok[L10_GOV_LAST_AT_KEY].as_i64(), Some(now + 15_000));
    }

    // GET precheck failures: activity idle, transport Failed, transport Timeout -> PrecheckFailed, 0 POST, rollback.
    let get_cases: Vec<(TransportResult, bool)> = vec![
        (
            TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 0, "data": {"activity": "idle"}})),
            },
            true,
        ),
        (
            TransportResult::Failed("simulated GET connection refused".to_string()),
            false,
        ),
        (TransportResult::Timeout, false),
    ];
    for (idx, (get_res, prev_l15)) in get_cases.into_iter().enumerate() {
        let home = setup_home(&format!("l12gov09-get-{idx}"));
        let now = now_real_ms();
        let sid = format!("session_l12gov09_g{idx}");
        make_session(&home, &sid, Some(10_000), now - 1_000, now);
        let paths = home.paths();
        l12gov_seed_oos_scope(&paths, &sid, &["src/"], &["other/g.rs"], Some("task_g"));
        if prev_l15 {
            patch_sess_extra(&paths, &sid, |sess| {
                sess.set_extra("l15_last_steer_at", Value::from(now - 50_000));
            });
        }
        let fake = GovMockTransport::new(get_res, fake_steer_ok());
        assert_eq!(
            run_l10_gov_with_transport(&paths, &sid, now, &fake),
            L10GovSteerOutcome::PrecheckFailed
        );
        assert_eq!(fake.get_count(), 1);
        assert_eq!(fake.post_count(), 0, "precheck failure issues 0 POST");
        let sj = home.sess_json(&sid);
        assert!(sj.get(L10_GOV_LAST_AT_KEY).is_none());
        assert!(sj.get(L10_GOV_LAST_HASH_KEY).is_none());
        assert_eq!(sj[L10_GOV_NEXT_AT_KEY].as_i64(), Some(now + 15_000));
        if prev_l15 {
            assert_eq!(sj["l15_last_steer_at"].as_i64(), Some(now - 50_000));
        } else {
            assert!(sj.get("l15_last_steer_at").is_none());
        }
    }

    // Real socket connection refused through both maybe_run_l10_gov_post_tool_use and run_hook post-tool-use.
    {
        let home = setup_home("l12gov09-refused");
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 100_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov09_refused";
        let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
        let paths = home.paths();
        l12gov_seed_oos_scope(&paths, sid, &["src/"], &["other/dead.rs"], Some("task_ref"));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_port = l.local_addr().unwrap().port();
        drop(l);
        write_server_files(
            &home,
            dead_port,
            "127.0.0.1",
            now - 1_000,
            Some("test-token-l12gov09-dead"),
        );
        let cfg = cfg_for(&paths);
        let wp = l12gov_write_payload(sid, &cwd, "Write", "other/dead.rs");
        let sess0 = fresh_session(&paths, sid, now);

        let t0 = Instant::now();
        maybe_run_l10_gov_post_tool_use(&paths, sid, Some(&sess0), &wp, &cfg, true, now);
        assert!(t0.elapsed() < Duration::from_secs(3));
        let sj1 = home.sess_json(sid);
        assert!(
            sj1.get(L10_GOV_LAST_HASH_KEY).is_none(),
            "refused socket leaves no sent hash"
        );
        assert_eq!(
            sj1[L10_GOV_NEXT_AT_KEY].as_i64(),
            Some(now + 15_000),
            "refused socket rollback sets 15s backoff (proves claim+GET+rollback executed)"
        );

        let t2 = now + 20_000;
        let out = run_hook("post-tool-use", &wp, &paths, t2);
        assert_clean_ok(&out);
        let sj2 = home.sess_json(sid);
        assert!(sj2.get(L10_GOV_LAST_HASH_KEY).is_none());
        assert_eq!(sj2[L10_GOV_NEXT_AT_KEY].as_i64(), Some(t2 + 15_000));
    }

    // Loopback / token gate checks on live mock listener: positive control sends 1 POST; all negatives 0 socket 0 state write.
    let mock_live = MockServer::start(MockBehavior::default());
    let token_ok = "test-token-l12gov09-loop";
    {
        // Positive control.
        let home = setup_home("l12gov09-pos-ctl");
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 100_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov09_pos";
        let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
        l12gov_seed_oos_scope(
            &home.paths(),
            sid,
            &["src/"],
            &["other/loop.rs"],
            Some("task_pos"),
        );
        write_server_files(
            &home,
            mock_live.port,
            "127.0.0.1",
            now - 1_000,
            Some(token_ok),
        );
        let paths = home.paths();
        let cfg = cfg_for(&paths);
        let sess0 = fresh_session(&paths, sid, now);
        let wp = l12gov_write_payload(sid, &cwd, "Write", "other/loop.rs");
        let before_posts = mock_live.post_count();
        maybe_run_l10_gov_post_tool_use(&paths, sid, Some(&sess0), &wp, &cfg, true, now);
        assert_eq!(
            mock_live.post_count(),
            before_posts + 1,
            "positive control: valid loopback+token+scope+write payload really sends 1 POST"
        );
    }

    for case_idx in 0..6usize {
        let home = setup_home(&format!("l12gov09-gate-{case_idx}"));
        let now = now_real_ms();
        home.write_config(&json!({
            "model_limit": 100_000_000,
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "launch": "none"
        }));
        let sid = "session_l12gov09_gate";
        let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
        l12gov_seed_oos_scope(
            &home.paths(),
            sid,
            &["src/"],
            &["other/loop.rs"],
            Some("task_gate"),
        );
        match case_idx {
            0 => write_server_files(
                &home,
                mock_live.port,
                "8.8.8.8",
                now - 1_000,
                Some(token_ok),
            ),
            1 => write_server_files(
                &home,
                mock_live.port,
                "0.0.0.0",
                now - 1_000,
                Some(token_ok),
            ),
            2 => write_server_files(
                &home,
                mock_live.port,
                "127.0.0.2",
                now - 1_000,
                Some(token_ok),
            ),
            3 => write_server_files(&home, mock_live.port, "127.0.0.1", now - 1_000, None),
            4 => {
                write_server_files(&home, mock_live.port, "127.0.0.1", now - 1_000, None);
                fs::write(home.path.join("server.token"), b"  \t\n  ").unwrap();
            }
            5 => {
                // Instance JSON absent: only write server.token manually, no server/instances dir.
                fs::write(home.path.join("server.token"), token_ok.as_bytes()).unwrap();
                assert!(!home.path.join("server").join("instances").exists());
            }
            _ => unreachable!(),
        }
        let paths = home.paths();
        let cfg = cfg_for(&paths);
        let sess0 = fresh_session(&paths, sid, now);
        let wp = l12gov_write_payload(sid, &cwd, "Write", "other/loop.rs");
        let st_before = fs::read(&paths.state_file).unwrap();
        let req_before = mock_live.req_count();
        let conn_before = mock_live.conn_count();

        maybe_run_l10_gov_post_tool_use(&paths, sid, Some(&sess0), &wp, &cfg, true, now);
        thread::sleep(Duration::from_millis(50));

        assert_eq!(
            mock_live.conn_count(),
            conn_before,
            "case {case_idx}: 0 new socket"
        );
        assert_eq!(
            mock_live.req_count(),
            req_before,
            "case {case_idx}: 0 new HTTP request"
        );
        assert_eq!(
            fs::read(&paths.state_file).unwrap(),
            st_before,
            "case {case_idx}: 0 state write on front-gate rejection"
        );
        assert!(l12gov_prefixed_keys(&home, sid, "l10_gov_").is_empty());
    }
}

fn l12gov_pl_write_in(sid: &str, cwd: &str) -> Value {
    l12gov_write_payload(sid, cwd, "Write", "src/in.rs")
}

fn l12gov_pl_read(sid: &str, cwd: &str) -> Value {
    l12gov_write_payload(sid, cwd, "Read", "src/in.rs")
}

fn l12gov_pl_bash_nopath(sid: &str, cwd: &str) -> Value {
    json!({
        "session_id": sid,
        "cwd": cwd,
        "tool_name": "Bash",
        "tool_input": {"command": "ls -la"}
    })
}

fn l12gov_pl_write_nopath(sid: &str, cwd: &str) -> Value {
    json!({
        "session_id": sid,
        "cwd": cwd,
        "tool_name": "Write",
        "tool_input": {}
    })
}

fn l12gov_check_noop_case(
    tag: &str,
    mut cfg_v: Value,
    project_on_direct: bool,
    sess_edit: fn(&mut Session, i64),
    payload_fn: fn(&str, &str) -> Value,
    seed_mode: usize,
) {
    let home = setup_home(tag);
    let now = now_real_ms();
    let sid = "session_l12gov10_case";
    let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
    if !project_on_direct {
        cfg_v["excluded_paths"] = json!([cwd.clone()]);
    }
    home.write_config(&cfg_v);
    let paths = home.paths();

    let scope_opt: Option<ScopeState> = match seed_mode {
        1 => None,
        2 => Some(ScopeState {
            paths: vec!["src/".to_string()],
            violations: vec![Violation {
                kind: "out_of_scope".to_string(),
                detail: "写集越界路径：other/resolved.rs".to_string(),
                at: now - 2_000,
                batch_id: None,
                resolved: true,
            }],
            ..Default::default()
        }),
        3 => Some(ScopeState {
            paths: vec!["src/".to_string()],
            violations: vec![Violation {
                kind: "out_of_scope".to_string(),
                detail: "写集越界路径：src/in.rs".to_string(),
                at: now - 2_000,
                batch_id: None,
                resolved: false,
            }],
            ..Default::default()
        }),
        _ => {
            let mut sc = ScopeState {
                task_id: Some("task_gate".to_string()),
                paths: vec!["src/".to_string()],
                ..Default::default()
            };
            sc.push_violation(Violation {
                kind: "unbatched_write".to_string(),
                detail: "未调用 begin_write_batch 的写集内写入：src/in.rs".to_string(),
                at: now - 2_000,
                batch_id: None,
                resolved: false,
            });
            sc.push_violation(Violation {
                kind: "out_of_scope".to_string(),
                detail: "写集越界路径：other/keep.rs".to_string(),
                at: now - 1_500,
                batch_id: None,
                resolved: false,
            });
            Some(sc)
        }
    };
    if let Some(sc) = scope_opt {
        l12gov_store_scope(&paths, sid, &sc);
    }
    patch_sess_extra(&paths, sid, |sess| sess_edit(sess, now));

    let payload = payload_fn(sid, &cwd);
    let viol_before_vals: Vec<Value> = match read_scope(&fresh_session(&paths, sid, now)) {
        Some(sc) => sc.violations.iter().map(Violation::to_value).collect(),
        None => Vec::new(),
    };
    if seed_mode != 1 {
        assert!(
            !viol_before_vals.is_empty(),
            "seeded violations must be non-empty so preservation check is non-vacuous"
        );
    }

    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1_000,
        Some("test-token-l12gov10"),
    );

    // Direct gate function level: 0 state write, 0 socket, 0 l10_gov_ keys.
    let cfg = cfg_for(&paths);
    let sess0 = fresh_session(&paths, sid, now);
    let st_before = fs::read(&paths.state_file).unwrap();
    maybe_run_l10_gov_post_tool_use(
        &paths,
        sid,
        Some(&sess0),
        &payload,
        &cfg,
        project_on_direct,
        now,
    );
    assert_eq!(
        fs::read(&paths.state_file).unwrap(),
        st_before,
        "{tag}: direct gate no-op must leave state.json byte-identical"
    );
    assert_eq!(mock.req_count(), 0);
    assert_eq!(mock.conn_count(), 0);
    assert!(l12gov_prefixed_keys(&home, sid, "l10_gov_").is_empty());

    // Full run_hook("post-tool-use") level.
    let out = run_hook("post-tool-use", &payload, &paths, now);
    assert_clean_ok(&out);
    assert_zero_network_for_100ms(&mock);
    assert!(l12gov_prefixed_keys(&home, sid, "l10_gov_").is_empty());

    if let Some(sc_after) = read_scope(&fresh_session(&paths, sid, now)) {
        let after_vals: Vec<Value> = sc_after
            .violations
            .iter()
            .map(Violation::to_value)
            .collect();
        assert!(
            after_vals.len() >= viol_before_vals.len(),
            "{tag}: no pre-existing violation dropped"
        );
        // Direct l10-gov gate above already proved byte-identical state.json. The full Post hook
        // additionally runs write-set accounting, which via push_violation dedups an unresolved
        // out_of_scope/unbatched_write of the SAME kind+detail by refreshing `at` forward to the
        // latest observed write time (and reconcile may move resolved false -> true one way).
        for vb in &viol_before_vals {
            assert!(
                after_vals.iter().any(|va| {
                    va["kind"] == vb["kind"]
                        && va["detail"] == vb["detail"]
                        && (va["at"] == vb["at"]
                            || (vb["resolved"] == json!(false)
                                && va["at"].as_i64().unwrap_or(0)
                                    >= vb["at"].as_i64().unwrap_or(0)))
                        && va.get("batch_id") == vb.get("batch_id")
                        && (va["resolved"] == vb["resolved"]
                            || (vb["resolved"] == json!(false) && va["resolved"] == json!(true)))
                }),
                "{tag}: pre-existing violation dropped or mutated other than at-forward refresh / one-way resolution: {vb}"
            );
        }
    } else {
        assert!(viol_before_vals.is_empty());
    }
}

fn l12gov_check_subagent_noop(tag: &str, mode: usize) {
    let home = setup_home(tag);
    let now = now_real_ms();
    home.write_config(&json!({
        "model_limit": 100_000_000,
        "governance_enabled": true,
        "write_scope_enforce": "advisory",
        "launch": "none"
    }));
    let sid = "session_l12gov10_sub";
    let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
    l12gov_seed_oos_scope(
        &home.paths(),
        sid,
        &["src/"],
        &["other/sub.rs"],
        Some("task_sub"),
    );
    let paths = home.paths();

    if mode == 0 {
        patch_sess_extra(&paths, sid, |sess| {
            sess.subagents.insert(
                "coder".to_string(),
                json!({"started_at": now - 5_000, "count": 1}),
            );
        });
        let sess0 = fresh_session(&paths, sid, now);
        let counts = l15_subagent_counts(&paths, sid, Some(&sess0), now);
        assert!(subagents_active_for_l15(counts.0, counts.1, counts.2));
        assert!(counts.2 >= 1, "young marker inside 10s grace non-vacuous");
    } else {
        append_token_or_line(
            &main_wire_of(&home, sid),
            &json!({
                "type": "context.append_loop_event", "agentId": "main", "time": now - 5_000,
                "event": {"type": "tool.call", "toolCallId": "call_l12gov10_sub", "name": "Agent",
                    "args": {"subagent_type": "coder"}}
            }),
        );
        let sess0 = fresh_session(&paths, sid, now);
        assert!(
            !running_subagents(&paths, sid, Some(&sess0), now).is_empty(),
            "running_subagents non-empty for pending Agent tool.call"
        );
    }

    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1_000,
        Some("test-token-l12gov10-sub"),
    );
    let wp = l12gov_write_payload(sid, &cwd, "Write", "other/sub.rs");
    let cfg = cfg_for(&paths);
    let sess0 = fresh_session(&paths, sid, now);
    let st_before = fs::read(&paths.state_file).unwrap();
    maybe_run_l10_gov_post_tool_use(&paths, sid, Some(&sess0), &wp, &cfg, true, now);
    assert_eq!(fs::read(&paths.state_file).unwrap(), st_before);
    assert_eq!(mock.req_count(), 0);

    let out = run_hook("post-tool-use", &wp, &paths, now);
    assert_clean_ok(&out);
    assert_zero_network_for_100ms(&mock);
    assert!(l12gov_prefixed_keys(&home, sid, "l10_gov_").is_empty());
    let sc_after = read_scope(&fresh_session(&paths, sid, now)).unwrap();
    assert!(
        sc_after.violations.iter().any(|v| v.kind == "out_of_scope"
            && v.detail == "写集越界路径：other/sub.rs"
            && !v.resolved),
        "original violations not cleared on subagent gate skip"
    );
}

#[test]
fn l12gov_10_gate_disabled_subagent_running_can_prompt_false_and_non_write_payload_noop() {
    let base_cfg = json!({
        "model_limit": 100_000_000,
        "governance_enabled": true,
        "write_scope_enforce": "advisory",
        "launch": "none"
    });
    let mut gov_off = base_cfg.clone();
    gov_off["governance_enabled"] = json!(false);

    l12gov_check_noop_case(
        "l12gov10-govoff",
        gov_off,
        true,
        |_, _| {},
        l12gov_pl_write_in,
        0,
    );
    l12gov_check_noop_case(
        "l12gov10-projoff",
        base_cfg.clone(),
        false,
        |_, _| {},
        l12gov_pl_write_in,
        0,
    );
    l12gov_check_noop_case(
        "l12gov10-ended",
        base_cfg.clone(),
        true,
        |s, _| s.status = lh_core::state::SessionStatus::Ended,
        l12gov_pl_write_in,
        0,
    );
    l12gov_check_noop_case(
        "l12gov10-skipuntil",
        base_cfg.clone(),
        true,
        |s, n| s.set_extra("skip_until", Value::from(n + 60_000)),
        l12gov_pl_write_in,
        0,
    );
    l12gov_check_noop_case(
        "l12gov10-read",
        base_cfg.clone(),
        true,
        |_, _| {},
        l12gov_pl_read,
        0,
    );
    l12gov_check_noop_case(
        "l12gov10-bash-nopath",
        base_cfg.clone(),
        true,
        |_, _| {},
        l12gov_pl_bash_nopath,
        0,
    );
    l12gov_check_noop_case(
        "l12gov10-write-nopath",
        base_cfg.clone(),
        true,
        |_, _| {},
        l12gov_pl_write_nopath,
        0,
    );
    l12gov_check_noop_case(
        "l12gov10-noscope",
        base_cfg.clone(),
        true,
        |_, _| {},
        l12gov_pl_write_in,
        1,
    );
    l12gov_check_noop_case(
        "l12gov10-onlyresolved",
        base_cfg.clone(),
        true,
        |_, _| {},
        l12gov_pl_write_in,
        2,
    );
    l12gov_check_noop_case(
        "l12gov10-filteredscope",
        base_cfg.clone(),
        true,
        |_, _| {},
        l12gov_pl_write_in,
        3,
    );

    l12gov_check_subagent_noop("l12gov10-sub-marker", 0);
    l12gov_check_subagent_noop("l12gov10-sub-pending", 1);

    // Concurrent modification during in-flight POST must not be blindly reverted by rollback.
    // Variant A: concurrent writer changes last_at/last_hash/next_at/l15_last_steer_at -> full skip of rollback.
    {
        let home = setup_home("l12gov10-cc-a");
        let now = now_real_ms();
        let sid = "session_l12gov10_cc_a";
        make_session(&home, sid, Some(10_000), now - 1_000, now);
        let paths = home.paths();
        l12gov_seed_oos_scope(&paths, sid, &["src/"], &["other/cc.rs"], Some("task_cca"));

        let fake = GovMockTransport::new(
            fake_turn_get_ok(),
            TransportResult::Failed("simulated post failure after concurrent write".to_string()),
        );
        let paths_c = paths.clone();
        let sid_c = sid.to_string();
        fake.set_on_post(Arc::new(move || {
            patch_sess_extra(&paths_c, &sid_c, |sess| {
                sess.set_extra(L10_GOV_LAST_HASH_KEY, Value::from("ffff0000ffff0000"));
                sess.set_extra(L10_GOV_LAST_AT_KEY, Value::from(now + 777));
                sess.set_extra(L10_GOV_NEXT_AT_KEY, Value::from(now + 88_000));
                sess.set_extra("l15_last_steer_at", Value::from(now + 555));
            });
        }));

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, now, &fake),
            L10GovSteerOutcome::Failed(0)
        );
        assert_eq!(fake.post_count(), 1);
        let sj = home.sess_json(sid);
        assert_eq!(
            sj[L10_GOV_LAST_HASH_KEY].as_str(),
            Some("ffff0000ffff0000"),
            "concurrent hash preserved"
        );
        assert_eq!(
            sj[L10_GOV_LAST_AT_KEY].as_i64(),
            Some(now + 777),
            "concurrent last_at preserved"
        );
        assert_eq!(
            sj[L10_GOV_NEXT_AT_KEY].as_i64(),
            Some(now + 88_000),
            "rollback skipped so next_at not overwritten with now+15s backoff"
        );
        assert_eq!(sj["l15_last_steer_at"].as_i64(), Some(now + 555));
        assert!(
            home.monitor_log()
                .contains("l10-gov-steer rollback skipped concurrent-change"),
            "concurrent-change skip log recorded"
        );
    }

    // Variant B: gov keys still match claim, but l15_last_steer_at changed concurrently -> restore gov keys,
    // keep concurrent l15_last_steer_at value untouched.
    {
        let home = setup_home("l12gov10-cc-b");
        let now = now_real_ms();
        let sid = "session_l12gov10_cc_b";
        make_session(&home, sid, Some(10_000), now - 1_000, now);
        let paths = home.paths();
        l12gov_seed_oos_scope(&paths, sid, &["src/"], &["other/ccb.rs"], Some("task_ccb"));
        patch_sess_extra(&paths, sid, |sess| {
            sess.set_extra("l15_last_steer_at", Value::from(now - 100_000));
        });

        let fake = GovMockTransport::new(
            fake_turn_get_ok(),
            TransportResult::Ok {
                status: 500,
                json: None,
            },
        );
        let paths_c = paths.clone();
        let sid_c = sid.to_string();
        fake.set_on_post(Arc::new(move || {
            patch_sess_extra(&paths_c, &sid_c, |sess| {
                sess.set_extra("l15_last_steer_at", Value::from(now + 999));
            });
        }));

        assert_eq!(
            run_l10_gov_with_transport(&paths, sid, now, &fake),
            L10GovSteerOutcome::Failed(500)
        );
        let sj = home.sess_json(sid);
        assert!(
            sj.get(L10_GOV_LAST_AT_KEY).is_none(),
            "matching claim last_at restored to prev None"
        );
        assert!(
            sj.get(L10_GOV_LAST_HASH_KEY).is_none(),
            "matching claim last_hash restored to prev None"
        );
        assert_eq!(sj[L10_GOV_NEXT_AT_KEY].as_i64(), Some(now + 15_000));
        assert_eq!(
            sj["l15_last_steer_at"].as_i64(),
            Some(now + 999),
            "l15_last_steer_at changed by concurrent writer not rolled back to prev_l15"
        );
    }
}

#[test]
fn l12gov_11_concurrent_same_scope_single_post_via_atomic_claim() {
    let home = setup_home("l12gov11-conc");
    let now = now_real_ms();
    let sid = "session_l12gov11_conc";
    make_session(&home, sid, Some(10_000), now - 1_000, now);
    let paths = home.paths();
    l12gov_seed_oos_scope(
        &paths,
        sid,
        &["src/"],
        &["other/c1.rs", "other/c2.rs"],
        Some("task_l12gov11"),
    );

    let fake = GovMockTransport::new(fake_turn_get_ok(), fake_steer_ok());
    fake.set_on_post(Arc::new(|| {
        thread::sleep(Duration::from_millis(20));
    }));
    let barrier = Barrier::new(8);
    let results: Mutex<Vec<L10GovSteerOutcome>> = Mutex::new(Vec::new());

    let t_start = Instant::now();
    thread::scope(|sc_t| {
        for _ in 0..8 {
            let fake_ref = &fake;
            let paths_ref = &paths;
            let bar_ref = &barrier;
            let res_ref = &results;
            sc_t.spawn(move || {
                bar_ref.wait();
                let out = run_l10_gov_with_transport(paths_ref, sid, now, fake_ref);
                res_ref.lock().unwrap().push(out);
            });
        }
    });
    let elapsed = t_start.elapsed();

    assert!(
        elapsed < Duration::from_secs(15),
        "8-way concurrent claim finishes < 15s"
    );
    assert_eq!(
        fake.post_count(),
        1,
        "N=8 concurrent callers produce exactly 1 POST"
    );
    assert_eq!(
        fake.get_count(),
        1,
        "N=8 concurrent callers produce exactly 1 GET"
    );
    let outs = results.into_inner().unwrap();
    assert_eq!(outs.len(), 8);
    assert_eq!(
        outs.iter()
            .filter(|o| **o == L10GovSteerOutcome::SentOk)
            .count(),
        1,
        "exactly 1 winner SentOk"
    );
    assert_eq!(
        outs.iter()
            .filter(|o| **o == L10GovSteerOutcome::Skipped)
            .count(),
        7,
        "other 7 callers Skipped"
    );

    let expected_fp = l10_gov_fingerprint(
        Some("task_l12gov11"),
        &["other/c1.rs".to_string(), "other/c2.rs".to_string()],
        &[] as &[String],
    );
    let sj = home.sess_json(sid);
    assert_eq!(sj[L10_GOV_LAST_AT_KEY].as_i64(), Some(now));
    assert_eq!(sj[L10_GOV_NEXT_AT_KEY].as_i64(), Some(now + 30_000));
    assert_eq!(
        sj[L10_GOV_LAST_HASH_KEY].as_str(),
        Some(expected_fp.as_str())
    );
}

#[test]
fn l12gov_12_lock_timeout_fail_open_zero_network() {
    let home = setup_home("l12gov12-lockto");
    let now = now_real_ms();
    home.write_config(&json!({
        "model_limit": 100_000_000,
        "governance_enabled": true,
        "write_scope_enforce": "advisory",
        "launch": "none"
    }));
    let sid = "session_l12gov12_lockto";
    let cwd = make_session(&home, sid, Some(10_000), now - 1_000, now);
    let paths = home.paths();
    l12gov_seed_oos_scope(
        &paths,
        sid,
        &["src/"],
        &["other/lock.rs"],
        Some("task_l12gov12"),
    );

    let mock = MockServer::start(MockBehavior::default());
    write_server_files(
        &home,
        mock.port,
        "127.0.0.1",
        now - 1_000,
        Some("test-token-l12gov12"),
    );
    let fake = GovMockTransport::new(fake_turn_get_ok(), fake_steer_ok());
    let state_before = fs::read(&paths.state_file).unwrap();

    // Same CD-04 lock holding pattern: HeldStateLockGuard holds state.lock across caller's update_state(2000ms).
    let lock_guard = HeldStateLockGuard::acquire(&paths, 10_000);
    let t0 = Instant::now();
    let out_direct = run_l10_gov_with_transport(&paths, sid, now, &fake);
    let waited_direct = t0.elapsed();
    assert_eq!(
        out_direct,
        L10GovSteerOutcome::Skipped,
        "lock timeout (update_state Ok(None)) maps to Skipped"
    );
    assert_eq!(fake.get_count(), 0, "0 GET on lock timeout");
    assert_eq!(fake.post_count(), 0, "0 POST on lock timeout");
    assert!(
        waited_direct >= Duration::from_millis(1_900),
        "must actually wait ~2000ms lock timeout rather than pass via pre-gate skip: {waited_direct:?}"
    );
    assert_eq!(
        fs::read(&paths.state_file).unwrap(),
        state_before,
        "state.json byte-identical after uncommitted lock-timeout claim"
    );

    let t_outer = Instant::now();
    let wp = l12gov_write_payload(sid, &cwd, "Write", "other/lock.rs");
    let out_outer = run_hook("post-tool-use", &wp, &paths, now);
    assert_clean_ok(&out_outer);
    assert!(t_outer.elapsed() < Duration::from_secs(20));
    assert_eq!(
        mock.conn_count(),
        0,
        "outer post-tool-use under held state lock opens 0 TCP connections (L15/gov both abort before HTTP)"
    );
    assert_eq!(mock.req_count(), 0);
    assert!(l12gov_prefixed_keys(&home, sid, "l10_gov_").is_empty());
    assert!(
        home.monitor_log()
            .contains("l10-gov-steer abort reason=claim-not-committed"),
        "gov claim-not-committed diagnostic logged on lock timeout"
    );

    drop(lock_guard);
    assert!(
        !paths.lock_file.exists(),
        "state.lock released after guard drop"
    );

    // Self-heal after lock release: sends exactly 1 GET and 1 POST and writes claim.
    let out_after = run_l10_gov_with_transport(&paths, sid, now + 10_000, &fake);
    assert_eq!(
        out_after,
        L10GovSteerOutcome::SentOk,
        "after lock release self-heal sends"
    );
    assert_eq!(fake.get_count(), 1);
    assert_eq!(fake.post_count(), 1);
    let sj_after = home.sess_json(sid);
    assert_eq!(sj_after[L10_GOV_LAST_AT_KEY].as_i64(), Some(now + 10_000));
}
