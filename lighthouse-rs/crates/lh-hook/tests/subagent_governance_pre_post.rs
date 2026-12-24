use std::fs::OpenOptions;
use std::io::{Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lh_core::governance::scope_state::{ScopeSnapshot, ScopeState, write_scope};
use lh_core::governance::tool_begin_write_batch;
use lh_core::{Paths, UpdateOptions, load_state, running_subagents, update_state};
use lh_hook::l15_guard::{l15_subagent_counts, subagents_active_for_l15};
use lh_hook::{HookOutcome, run_hook};
use serde_json::{Value, json};

const SID: &str = "session_pre_sub_repro";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEED.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-pre-sub-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
static SEED: AtomicU64 = AtomicU64::new(0);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct GovHome {
    _tmp: TempDir,
    home: PathBuf,
    paths: Paths,
    project_str: String,
}

impl GovHome {
    fn new(tag: &str, mut cfg_extra: Value) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.0.clone();
        std::fs::create_dir_all(home.join("lighthouse")).unwrap();
        std::fs::create_dir_all(home.join("sessions").join("wd_test")).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n",
        )
        .unwrap();
        let mut cfg = json!({
            "launch": "none", "governance_enabled": true, "model_limit": 100_000,
            "threshold": 0.99, "reminder_step_pct": 5.0,
        });
        if let Some(obj) = cfg_extra.as_object_mut() {
            let base = cfg.as_object_mut().unwrap();
            for (k, v) in obj.iter() {
                base.insert(k.clone(), v.clone());
            }
        }
        let paths = Paths::new(&home);
        std::fs::write(
            &paths.config_file,
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();

        let project = home.join("project");
        std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
        std::fs::write(project.join(".lighthouse").join("enabled"), "").unwrap();
        std::fs::write(project.join(lh_core::ARCHIVE_FILENAME), "# 测试档案\n").unwrap();
        let project_str = project.to_string_lossy().to_string();
        let now = now_ms();

        let sdir = home.join("sessions").join("wd_test").join(SID);
        std::fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
        std::fs::write(
            sdir.join("state.json"),
            json!({"id":SID,"cwd":project_str,"createdAt":now,"updatedAt":now}).to_string(),
        )
        .unwrap();
        let wire = format!(
            "{}\n{}\n",
            json!({"type":"llm.request","modelAlias":"test/model","time":now - 100}),
            json!({"type":"token_counting.measured","tokens":1000,"time":now})
        );
        std::fs::write(sdir.join("agents").join("main").join("wire.jsonl"), wire).unwrap();

        let p2 = paths.clone();
        let prj = project_str.clone();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            lh_core::register_session(s, &p2, SID, Some(&prj), "session-start", "disk", now)
                .unwrap();
            if let Some(sess) = s.sessions.get_mut(SID) {
                sess.set_extra("id_announced", Value::Bool(true));
            }
        })
        .unwrap()
        .unwrap();

        let mut h = Self {
            _tmp: tmp,
            home,
            paths,
            project_str,
        };
        h.seed_scope();
        h
    }

    fn seed_scope(&mut self) {
        let now = now_ms();
        update_state(&self.paths, &UpdateOptions::default(), |s| {
            let sess = s.sessions.get_mut(SID).unwrap();
            let mut sc = ScopeState {
                paths: vec!["src/".into()],
                scope_id: Some("ws_seed".into()),
                scope_ids: vec!["ws_seed".into()],
                task_id: Some("task_seed".into()),
                next_batch_index: 1,
                downgraded_advisory: false,
                ..Default::default()
            };
            sc.scopes.insert(
                "ws_seed".into(),
                ScopeSnapshot {
                    paths: vec!["src/".into()],
                    created_at: now,
                },
            );
            write_scope(sess, &sc);
        })
        .unwrap();
    }

    fn add_marker(&self, agent_id: &str, started_at: i64) {
        let aid = agent_id.to_string();
        update_state(&self.paths, &UpdateOptions::default(), move |s| {
            let sess = s.sessions.get_mut(SID).unwrap();
            sess.subagents
                .insert(aid, json!({"started_at": started_at, "count": 1}));
        })
        .unwrap();
    }

    fn open_batch(&self) -> Value {
        tool_begin_write_batch(
            &self.paths,
            &json!({
                "session_id": SID, "task_id": "task_seed", "scope_id": "ws_seed",
                "batch_index": 1, "estimated_files": 1, "estimated_loc": 10, "paths": ["src/a.txt"],
            }),
        )
        .unwrap()
    }

    fn scope_json(&self) -> Value {
        load_state(&self.paths)
            .unwrap()
            .sessions
            .get(SID)
            .and_then(|s| s.get_extra("scope"))
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn run(&self, channel: &str, payload: &Value) -> HookOutcome {
        run_hook(channel, payload, &self.paths, now_ms())
    }

    fn write_mock_server_files(&self, port: u16) {
        std::fs::write(self.home.join(token_file_name()), "test-token-pre-sub").unwrap();
        let inst_dir = self.home.join("server").join("instances");
        std::fs::create_dir_all(&inst_dir).unwrap();
        std::fs::write(
            inst_dir.join("mock-instance.json"),
            serde_json::to_string_pretty(&json!({
                "host": "127.0.0.1", "port": port, "heartbeat_at": now_ms(), "server_id": "mock-srv-pre-sub",
            }))
            .unwrap(),
        )
        .unwrap();
    }
}

fn token_file_name() -> String {
    ["server", "token"].join(".")
}

fn pre_bash(cwd: &str, cmd: &str) -> Value {
    json!({"hook_event_name":"PreToolUse","session_id":SID,"cwd":cwd,"tool_name":"Bash","tool_input":{"command":cmd}})
}

fn write_payload(channel_hook: &str, cwd: &str, file: &str) -> Value {
    json!({"hook_event_name":channel_hook,"session_id":SID,"cwd":cwd,"tool_name":"Write","tool_input":{"file_path":file,"content":"x"}})
}

// ---------------------------------------------------------------- collected pre_sub

#[test]
fn r_pre_sub_01_marker_bypasses_git_push_hard_deny() {
    let h_no = GovHome::new("ps1-no", json!({}));
    let h_sub = GovHome::new("ps1-sub", json!({}));
    h_sub.add_marker("agent-live-1", now_ms());

    let o_no = h_no.run("pre-tool-use", &pre_bash(&h_no.project_str, "git push"));
    let o_sub = h_sub.run("pre-tool-use", &pre_bash(&h_sub.project_str, "git push"));

    assert_eq!(
        o_no.exit_code, 2,
        "control: git push must exit 2 without marker"
    );
    assert_eq!(
        o_sub.exit_code, 2,
        "subagent marker must NOT bypass deny_action git_push hard block"
    );
    assert!(o_sub.stderr.contains("git_push"));
}

#[test]
fn r_pre_sub_02_marker_bypasses_strict_out_of_scope_write() {
    let h_no = GovHome::new("ps2-no", json!({"write_scope_enforce": "strict"}));
    let h_sub = GovHome::new("ps2-sub", json!({"write_scope_enforce": "strict"}));
    h_sub.add_marker("agent-live-2", now_ms());

    let o_no = h_no.run(
        "pre-tool-use",
        &write_payload("PreToolUse", &h_no.project_str, "other/b.txt"),
    );
    let o_sub = h_sub.run(
        "pre-tool-use",
        &write_payload("PreToolUse", &h_sub.project_str, "other/b.txt"),
    );
    assert_eq!(
        o_no.exit_code, 2,
        "control: strict out-of-scope Write blocks with exit 2 without marker"
    );
    assert_eq!(
        o_sub.exit_code, 2,
        "subagent marker must NOT bypass strict out-of-scope Write block"
    );
    assert_eq!(o_sub.stdout, "");
    assert_eq!(
        h_sub.scope_json()["downgraded_advisory"],
        json!(false),
        "strict Pre blocked-before-exec oos does not downgrade strict enforcement (subagent marker not exempt)"
    );
    assert_eq!(
        h_sub.scope_json()["violations"]
            .as_array()
            .map(|arr| arr.iter().filter(|v| v["resolved"] == json!(false)).count())
            .unwrap_or(usize::MAX),
        0,
        "strict Pre blocked unexecuted write leaves zero unresolved ghost violations"
    );
}

#[test]
fn r_pre_sub_03a_marker_skips_post_tool_use_actual_paths() {
    let h_no = GovHome::new("ps3a-no", json!({}));
    let h_sub = GovHome::new("ps3a-sub", json!({}));
    let b_no = h_no.open_batch();
    let b_sub = h_sub.open_batch();
    assert_eq!(b_no["ok"], json!(true));
    assert_eq!(b_sub["ok"], json!(true));
    h_sub.add_marker("agent-live-3", now_ms());

    let o_no = h_no.run(
        "post-tool-use",
        &write_payload("PostToolUse", &h_no.project_str, "src/a.txt"),
    );
    let o_sub = h_sub.run(
        "post-tool-use",
        &write_payload("PostToolUse", &h_sub.project_str, "src/a.txt"),
    );
    assert_eq!(o_no.exit_code, 0);
    assert_eq!(o_sub.exit_code, 0);
    assert!(o_sub.stdout.is_empty() && o_sub.stderr.is_empty());
    assert_eq!(
        h_no.scope_json()["batches"][0]["actual_paths"],
        json!(["src/a.txt"])
    );
    assert_eq!(
        h_sub.scope_json()["batches"][0]["actual_paths"],
        json!(["src/a.txt"]),
        "subagent post-tool-use writes must still update batch actual_paths"
    );
}

#[test]
fn r_pre_sub_03b_marker_skips_post_tool_use_ledger() {
    let h_no = GovHome::new("ps3b-no", json!({}));
    let h_sub = GovHome::new("ps3b-sub", json!({}));
    h_sub.add_marker("agent-live-3b", now_ms());

    let _ = h_no.run(
        "post-tool-use",
        &write_payload("PostToolUse", &h_no.project_str, "src/a.txt"),
    );
    let _ = h_sub.run(
        "post-tool-use",
        &write_payload("PostToolUse", &h_sub.project_str, "src/a.txt"),
    );
    let ledger_no = h_no.scope_json()["ledger"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let ledger_sub = h_sub.scope_json()["ledger"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let pt_no = ledger_no
        .iter()
        .filter(|e| e["kind"] == "post_tool_use")
        .count();
    let pt_sub = ledger_sub
        .iter()
        .filter(|e| e["kind"] == "post_tool_use")
        .count();
    assert_eq!(pt_no, 1, "control post_tool_use ledger entry recorded");
    assert_eq!(
        pt_sub, 1,
        "post_tool_use ledger entry must be recorded even when subagent marker present"
    );
}

fn seed_ended_old_wire(h: &GovHome, agent_id: &str, started: i64) -> PathBuf {
    let wdir = h
        .home
        .join("sessions")
        .join("wd_test")
        .join(SID)
        .join("agents")
        .join(agent_id);
    std::fs::create_dir_all(&wdir).unwrap();
    let wire_path = wdir.join("wire.jsonl");
    let content = format!(
        "{}\n{}\n{}\n",
        json!({"type":"agent.turn.started","time":started}),
        json!({"type":"prompt.completed","reason":"completed","time":started + 60_000}),
        json!({"type":"turn.ended","reason":"completed","agentId":agent_id,"time":started + 60_001}),
    );
    std::fs::write(&wire_path, content).unwrap();
    let f = OpenOptions::new().write(true).open(&wire_path).unwrap();
    let old_sys = SystemTime::now() - Duration::from_secs(3600);
    f.set_times(std::fs::FileTimes::new().set_modified(old_sys))
        .unwrap();
    drop(f);
    wire_path
}

#[test]
fn r_pre_sub_04_stale_marker_terminal_wire_still_skips_pre() {
    let h = GovHome::new("ps4-stale", json!({}));
    let now = now_ms();
    let started = now - 3_600_000;
    seed_ended_old_wire(&h, "agent-stale-1", started);
    h.add_marker("agent-stale-1", started);

    let st = load_state(&h.paths).unwrap();
    let running = running_subagents(&h.paths, SID, st.sessions.get(SID), now_ms());
    assert!(
        !running.is_empty(),
        "generic running_subagents union still includes stale marker (premise)"
    );

    let o_pre = h.run("pre-tool-use", &pre_bash(&h.project_str, "git push"));
    assert_eq!(
        o_pre.exit_code, 2,
        "stale marker must NOT skip git push deny"
    );
    // Also Pre non-deny Write is audited (not skipped) with stale marker present.
    let o_pre_write = h.run(
        "pre-tool-use",
        &write_payload("PreToolUse", &h.project_str, "src/a.txt"),
    );
    assert_eq!(o_pre_write.exit_code, 0);
}

#[test]
fn r_pre_sub_04b_stale_marker_stop_channel_observation() {
    let h = GovHome::new("ps4b-stale-stop", json!({}));
    let now = now_ms();
    let started = now - 3_600_000;
    seed_ended_old_wire(&h, "agent-stale-stop", started);
    h.add_marker("agent-stale-stop", started);

    // Strong contract replacing the original observation-only probe:
    // Stop channel is non-blocking and channel-silent, and stale marker never disables subsequent Pre hard deny.
    let o_stop = h.run(
        "stop",
        &json!({"hook_event_name":"Stop","session_id":SID,"cwd":h.project_str}),
    );
    assert_eq!(
        o_stop.exit_code, 0,
        "Stop on fresh clean session must be exit 0 even with stale marker: {}",
        o_stop.stderr
    );
    assert!(o_stop.stdout.is_empty() && o_stop.stderr.is_empty());

    let o_push_after_stop = h.run("pre-tool-use", &pre_bash(&h.project_str, "git push"));
    assert_eq!(
        o_push_after_stop.exit_code, 2,
        "Pre git push still hard-blocked after Stop with stale marker"
    );
    assert!(o_push_after_stop.stderr.contains("git_push"));
    let o_push_again = h.run("pre-tool-use", &pre_bash(&h.project_str, "git push"));
    assert_eq!(
        o_push_again.exit_code, 2,
        "repeated Pre git push consistently blocked (2.4 subagent isolation scope only)"
    );
}

// ---------------------------------------------------------------- l10_gov stale marker non-silence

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

struct MockServer {
    port: u16,
    reqs: Arc<Mutex<Vec<(String, String, String)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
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

    fn posts(&self) -> Vec<String> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.0 == "POST")
            .map(|r| r.2.clone())
            .collect()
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
fn l10_gov_stale_marker_does_not_permanently_silence_steer_but_young_marker_skips() {
    let h = GovHome::new(
        "l10-gov-stale",
        json!({
            "write_scope_enforce": "advisory", "threshold": 0.5,
        }),
    );
    // Seed unresolved out_of_scope on other/oos.rs (outside declared src/).
    update_state(&h.paths, &UpdateOptions::default(), |s| {
        let sess = s.sessions.get_mut(SID).unwrap();
        let mut sc = ScopeState {
            paths: vec!["src/".to_string()],
            ..Default::default()
        };
        sc.push_violation(lh_core::governance::scope_state::Violation {
            kind: "out_of_scope".to_string(),
            detail: "写集越界路径：other/oos.rs".to_string(),
            at: now_ms(),
            batch_id: None,
            resolved: false,
        });
        write_scope(sess, &sc);
    })
    .unwrap();

    let now = now_ms();
    seed_ended_old_wire(&h, "agent-stale-gov", now - 3_600_000);
    h.add_marker("agent-stale-gov", now - 3_600_000);

    // Pure L15 exact counts ignore 1h stale marker with terminal wire even though generic running_subagents non-empty.
    let st = load_state(&h.paths).unwrap();
    let sess0 = st.sessions.get(SID).cloned().unwrap();
    let counts = l15_subagent_counts(&h.paths, SID, Some(&sess0), now);
    assert_eq!(
        counts,
        (0, 0, 0),
        "exact L15 counts all zero for 1h stale ended marker: {counts:?}"
    );
    assert!(!subagents_active_for_l15(counts.0, counts.1, counts.2));

    // Mock transport via real post-tool-use path: write target payload -> l10_gov steer POST actually sent.
    let mock = MockServer::start();
    h.write_mock_server_files(mock.port);
    let wp = write_payload("PostToolUse", &h.project_str, "src/trigger_write.rs");
    // Use library in-process run_hook post-tool-use (runs maybe_run_l10_gov_post_tool_use synchronously).
    let out = run_hook("post-tool-use", &wp, &h.paths, now_ms());
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.is_empty() && out.stderr.is_empty());

    let posts = mock.posts();
    assert_eq!(
        posts.len(),
        1,
        "below context threshold -> total POST count is exactly the 1 gov steer: {posts:?}"
    );
    let gov_posts: Vec<Value> = posts
        .iter()
        .filter_map(|b| serde_json::from_str::<Value>(b).ok())
        .filter(|b| b["metadata"]["lighthouse_guard"] == json!("l10_gov_scope"))
        .collect();
    assert_eq!(
        gov_posts.len(),
        1,
        "stale marker must not silence l10_gov steer; posts={posts:?}"
    );
    let text = gov_posts[0]["content"][0]["text"].as_str().unwrap_or("");
    assert!(
        text.contains("待处理") && text.contains("out_of_scope"),
        "steer text carries pending counts: {text}"
    );

    // Negative control: a YOUNG active marker (started now, within grace) DOES skip l10_gov steer.
    h.add_marker("agent-young", now_ms());
    let posts_before = mock.posts().len();
    let out2 = run_hook("post-tool-use", &wp, &h.paths, now_ms());
    assert_eq!(out2.exit_code, 0);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(
        mock.posts().len(),
        posts_before,
        "young active marker still skips l10_gov steer"
    );
}
