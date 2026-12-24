use std::io::{Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lh_core::{Paths, UpdateOptions, load_state, update_state};
use lh_hook::{HookOutcome, run_hook};
use serde_json::{Value, json};

const SID: &str = "session_trace_cfg_repro";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct TempDir(PathBuf);
static SEED: AtomicU64 = AtomicU64::new(0);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEED.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-trace-cfg-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct L15Home {
    _tmp: TempDir,
    home: PathBuf,
    paths: Paths,
    cwd_str: String,
}

impl L15Home {
    fn new(tag: &str, trace_enabled: bool) -> Self {
        Self::new_with_tokens(tag, trace_enabled, 55_000, true)
    }

    fn new_with_tokens(tag: &str, trace_enabled: bool, tokens: i64, seed_compaction: bool) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.0.clone();
        std::fs::create_dir_all(home.join("lighthouse")).unwrap();
        std::fs::create_dir_all(home.join("sessions").join("wd_l15")).unwrap();
        let cfg = json!({
            "model_limit": 1_000_000, "governance_enabled": false, "launch": "none",
            "trace_enabled": trace_enabled, "threshold": 0.5,
        });
        let paths = Paths::new(&home);
        std::fs::write(
            &paths.config_file,
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();

        let cwd_dir = home.join("proj");
        std::fs::create_dir_all(cwd_dir.join(".lighthouse")).unwrap();
        std::fs::write(cwd_dir.join(".lighthouse").join("enabled"), "").unwrap();
        std::fs::write(cwd_dir.join(lh_core::ARCHIVE_FILENAME), "# 测试档案\n").unwrap();
        let cwd_str = cwd_dir.to_string_lossy().replace('\\', "/");
        let now = now_ms();
        let t_c = now - 60_000;

        let sdir = home.join("sessions").join("wd_l15").join(SID);
        std::fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
        std::fs::write(
            sdir.join("state.json"),
            json!({"id":SID,"cwd":cwd_str,"createdAt":now - 2000,"updatedAt":now}).to_string(),
        )
        .unwrap();
        std::fs::write(
            sdir.join("agents").join("main").join("wire.jsonl"),
            format!(
                "{}\n{}\n",
                json!({"type":"llm.request","modelAlias":"test/model","time":now - 1100}),
                json!({"type":"token_counting.measured","tokens":tokens,"time":now - 1000})
            ),
        )
        .unwrap();

        let p2 = paths.clone();
        let c2 = cwd_str.clone();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            lh_core::register_session(s, &p2, SID, Some(&c2), "session-start", "disk", now - 1000)
                .unwrap();
        })
        .unwrap()
        .unwrap();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            let sess = s.sessions.get_mut(SID).unwrap();
            if seed_compaction {
                sess.set_extra("last_compaction_at", Value::from(t_c));
            }
            sess.extra.remove("l15_postcompact_notice_for");
            sess.set_extra("id_announced", Value::Bool(true));
        })
        .unwrap()
        .unwrap();

        Self {
            _tmp: tmp,
            home,
            paths,
            cwd_str,
        }
    }

    fn write_mock_server_files(&self, port: u16) {
        let auth_name = ["server", "token"].join(".");
        std::fs::write(self.home.join(auth_name), "test-token-trace-cfg").unwrap();
        let inst_dir = self.home.join("server").join("instances");
        std::fs::create_dir_all(&inst_dir).unwrap();
        std::fs::write(
            inst_dir.join("mock-instance.json"),
            serde_json::to_string_pretty(&json!({
                "host": "127.0.0.1", "port": port, "heartbeat_at": now_ms(), "server_id": "mock-srv-trace-cfg",
            }))
            .unwrap(),
        )
        .unwrap();
    }

    fn run(&self, channel: &str, payload: &Value) -> HookOutcome {
        run_hook(channel, payload, &self.paths, now_ms())
    }
}

fn payload_post_tool(cwd: &str) -> Value {
    json!({
        "hook_event_name": "PostToolUse", "session_id": SID, "cwd": cwd,
        "tool_name": "Read", "tool_input": {"file_path": "demo.txt"}, "tool_output": "ok",
    })
}

struct MockServer {
    port: u16,
    reqs: Arc<Mutex<Vec<(String, String, String)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn handle_conn(mut stream: TcpStream, reqs: Arc<Mutex<Vec<(String, String, String)>>>) {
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
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse::<usize>().unwrap_or(0);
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
    reqs.lock().unwrap().push((
        method.clone(),
        path,
        String::from_utf8_lossy(&body).into_owned(),
    ));

    let resp_body = if method == "POST" {
        "{\"code\":0,\"data\":{\"ok\":true}}"
    } else {
        "{\"code\":0,\"data\":{\"id\":\"s\",\"activity\":\"turn\"}}"
    };
    let head = format!(
        "HTTP/1.1 200 Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp_body.len()
    );
    if stream.write_all(head.as_bytes()).is_ok() {
        let _ = stream.write_all(resp_body.as_bytes());
    }
    let _ = stream.flush();
}

impl MockServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock 127.0.0.1:0");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let reqs = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let reqs_t = reqs.clone();
        let stop_t = stop.clone();
        let handle = thread::spawn(move || {
            loop {
                if stop_t.load(Ordering::SeqCst) {
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        let r2 = reqs_t.clone();
                        thread::spawn(move || handle_conn(stream, r2));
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
            reqs,
            stop,
            handle: Some(handle),
        }
    }

    fn counts(&self) -> (usize, usize, Vec<String>) {
        let v = self.reqs.lock().unwrap();
        let gets = v.iter().filter(|r| r.0 == "GET").count();
        let posts: Vec<&(String, String, String)> = v.iter().filter(|r| r.0 == "POST").collect();
        let kinds = posts
            .iter()
            .map(|p| {
                serde_json::from_str::<Value>(&p.2)
                    .ok()
                    .and_then(|b| {
                        b.get("metadata")
                            .and_then(|m| m.get("kind"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "<non-json-or-no-kind>".into())
            })
            .collect();
        (gets, posts.len(), kinds)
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

#[test]
fn r_trace_cfg_01_trace_off_post_compact_stdout_empty() {
    let h = L15Home::new("trc-pc-off", false);
    let out = h.run(
        "post-compact",
        &json!({"hook_event_name":"PostCompact","session_id":SID,"cwd":h.cwd_str}),
    );
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.is_empty(),
        "trace_enabled=false must keep post-compact stdout empty"
    );
    assert!(out.stderr.is_empty());
}

#[test]
fn r_trace_cfg_02_trace_on_post_compact_external_silent() {
    // Adapted contract: dead fireAndForget post-compact stdout was removed; external hook output is
    // now exit 0 + empty stdout + empty stderr for trace_enabled=true too, and 0 HTTP on this channel.
    let h = L15Home::new("trc-pc-on", true);
    let mock = MockServer::start();
    h.write_mock_server_files(mock.port);
    let out = h.run(
        "post-compact",
        &json!({"hook_event_name":"PostCompact","session_id":SID,"cwd":h.cwd_str}),
    );
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.is_empty(),
        "post-compact external stdout must be empty (dead stdout removed)"
    );
    assert!(out.stderr.is_empty());
    assert_eq!(
        mock.counts().1,
        0,
        "post-compact channel itself sends 0 POST"
    );
}

#[test]
fn r_trace_cfg_03_trace_off_l15_post_compact_verify_sends_no_post() {
    let h = L15Home::new("trc-l15-off", false);
    let mock = MockServer::start();
    h.write_mock_server_files(mock.port);

    let out = h.run("post-tool-use", &payload_post_tool(&h.cwd_str));
    thread::sleep(Duration::from_millis(50));
    let (_gets, posts, kinds) = mock.counts();
    let postcompact_posts = kinds
        .iter()
        .filter(|k| k.as_str() == "post_compact_verify")
        .count();

    assert_eq!(
        postcompact_posts, 0,
        "trace_enabled=false suppresses L15 post_compact_verify /steer POST"
    );
    assert_eq!(
        posts, 0,
        "below threshold with postcompact suppressed -> 0 total POST"
    );
    assert_eq!(
        load_state(&h.paths)
            .unwrap()
            .sessions
            .get(SID)
            .and_then(|s| s.get_extra("l15_postcompact_notice_for"))
            .cloned(),
        None,
        "trace_enabled=false does not stamp l15_postcompact_notice_for"
    );
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
}

#[test]
fn r_trace_cfg_04_trace_on_l15_post_compact_verify_posts_control() {
    let h = L15Home::new("trc-l15-on", true);
    let mock = MockServer::start();
    h.write_mock_server_files(mock.port);

    let out = h.run("post-tool-use", &payload_post_tool(&h.cwd_str));
    thread::sleep(Duration::from_millis(50));
    let (_gets, _posts, kinds) = mock.counts();
    let postcompact_posts = kinds
        .iter()
        .filter(|k| k.as_str() == "post_compact_verify")
        .count();

    assert_eq!(out.exit_code, 0);
    assert_eq!(
        postcompact_posts, 1,
        "control: trace_enabled=true sends exactly 1 post_compact_verify POST"
    );
    let tc = load_state(&h.paths)
        .unwrap()
        .sessions
        .get(SID)
        .and_then(|s| s.get_extra("last_compaction_at"))
        .and_then(Value::as_i64)
        .unwrap();
    assert_eq!(
        load_state(&h.paths)
            .unwrap()
            .sessions
            .get(SID)
            .and_then(|s| s.get_extra("l15_postcompact_notice_for"))
            .and_then(Value::as_i64),
        Some(tc),
        "trace_enabled=true stamps l15_postcompact_notice_for == last_compaction_at"
    );
}

#[test]
fn trace_off_over_threshold_context_switch_still_posts_once() {
    // tokens 900_000 / model_limit 1_000_000 = 90% >= threshold 50%, trace_enabled=false.
    // Postcompact branch suppressed, but context_switch branch must still send 1 POST.
    let h = L15Home::new_with_tokens("trc-ctx-off", false, 900_000, false);
    let mock = MockServer::start();
    h.write_mock_server_files(mock.port);

    let out = h.run("post-tool-use", &payload_post_tool(&h.cwd_str));
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    let (gets, posts, kinds) = mock.counts();
    assert_eq!(gets, 1, "context_switch precheck GET performed");
    assert_eq!(
        posts, 1,
        "trace_enabled=false still sends 1 context_switch POST"
    );
    assert_eq!(kinds, vec!["context_switch".to_string()]);
}
