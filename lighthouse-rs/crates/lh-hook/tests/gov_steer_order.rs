//! F2 behavior tests: PostToolUse L15-before-gov order & cooldown mutual exclusion, gov steer
//! body/unresolved filtering, subagent & switch guards, and presence-pid instance selection.

mod support;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use lh_core::config::Config;
use lh_core::governance::scope_state::{ScopeState, Violation, write_scope};
use lh_core::paths::Paths;
use lh_core::state::Session;
use lh_core::{UpdateOptions, load_state, register_session, update_state};
use serde_json::{Value, json};
use support::{CONFIG_TOML, TempHome, write_json, write_text};

struct MockHttp {
    port: u16,
    reqs: Arc<Mutex<Vec<(String, String, Value)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockHttp {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback 0");
        let port = listener.local_addr().unwrap().port();
        let reqs: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let reqs_t = Arc::clone(&reqs);
        let stop_t = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_t.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if stop_t.load(Ordering::SeqCst) {
                            break;
                        }
                        handle_conn(stream, &reqs_t);
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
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

    fn posts_steer(&self) -> Vec<Value> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "POST" && p.ends_with("/steer"))
            .map(|(_, _, b)| b.clone())
            .collect()
    }

    fn gets_count(&self) -> usize {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _, _)| m == "GET")
            .count()
    }

    fn total_count(&self) -> usize {
        self.reqs.lock().unwrap().len()
    }
}

impl Drop for MockHttp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

type SharedReqs = Arc<Mutex<Vec<(String, String, Value)>>>;

fn handle_conn(mut stream: TcpStream, reqs: &SharedReqs) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if buf.len() > 65_536 {
                    return;
                }
            }
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    if method.is_empty() {
        return;
    }
    let mut clen = 0usize;
    for l in lines {
        if let Some((k, v)) = l.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            clen = v.trim().parse::<usize>().unwrap_or(0);
        }
    }
    while buf.len() < header_end + clen {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    let body: Value = if clen > 0 && buf.len() >= header_end + clen {
        serde_json::from_slice(&buf[header_end..header_end + clen]).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    reqs.lock()
        .unwrap()
        .push((method.clone(), path.clone(), body));
    let payload = if method == "GET" {
        "{\"code\":0,\"data\":{\"activity\":\"turn\"}}"
    } else {
        "{\"code\":0}"
    };
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

struct Fx {
    home: TempHome,
    sid: String,
    project: String,
    now: i64,
}

impl Fx {
    fn new(tag: &str, tokens: i64, threshold: f64) -> Self {
        let home = TempHome::new(tag);
        write_text(&home.path().join("config.toml"), CONFIG_TOML);
        home.write_config(&json!({
            "launch": "none",
            "governance_enabled": true,
            "trace_enabled": false,
            "threshold": threshold,
        }));
        let project_dir = home.path().join("project");
        fs_create_dir(&project_dir.join(".lighthouse"));
        write_text(&project_dir.join(".lighthouse").join("enabled"), "");
        let project = project_dir.to_string_lossy().to_string();
        let sid = format!("session_f2_gov_{tag}");
        let now = lh_core::time_util::now_ms();
        let sdir = home.path().join("sessions").join("wd_test").join(&sid);
        fs_create_dir(&sdir.join("agents").join("main"));
        write_json(
            &sdir.join("state.json"),
            &json!({"id": sid, "cwd": project, "createdAt": now, "updatedAt": now}),
        );
        write_text(
            &sdir.join("agents").join("main").join("wire.jsonl"),
            &format!(
                "{}\n{}\n",
                json!({"type": "llm.request", "modelAlias": "test/model", "time": now - 200}),
                json!({"type": "token_counting.measured", "tokens": tokens, "time": now - 100})
            ),
        );
        let paths = home.paths();
        update_state(&paths, &UpdateOptions::default(), |s| {
            register_session(
                s,
                &paths,
                &sid,
                Some(&project),
                "session-start",
                "disk",
                now,
            )
            .expect("register session");
        })
        .unwrap()
        .unwrap();
        Self {
            home,
            sid,
            project,
            now,
        }
    }

    fn paths(&self) -> Paths {
        self.home.paths()
    }

    fn write_token_and_instance(&self, file: &str, port: u16, pid: i64, hb: i64) {
        let token_path = self.home.path().join(concat!("server.", "token"));
        write_text(&token_path, "tok-f2-gov-order");
        write_json(
            &self.home.path().join("server").join("instances").join(file),
            &json!({
                "host": "127.0.0.1",
                "port": port,
                "pid": pid,
                "heartbeat_at": hb,
                "server_id": format!("srv-{file}"),
            }),
        );
    }

    fn seed_scope_violations(&self) {
        let paths = self.paths();
        let sid = self.sid.clone();
        let now = self.now;
        update_state(&paths, &UpdateOptions::default(), move |s| {
            let sess = s.sessions.get_mut(&sid).unwrap();
            let mut scope = ScopeState {
                task_id: Some("task_f2_gov".to_string()),
                scope_id: Some("ws_f2_gov".to_string()),
                scope_ids: vec!["ws_f2_gov".to_string()],
                paths: vec!["src/allowed".to_string()],
                next_batch_index: 1,
                ..Default::default()
            };
            scope.push_violation(Violation {
                kind: "out_of_scope".to_string(),
                detail: "写集越界路径：other/open_bad.rs".to_string(),
                at: now,
                batch_id: None,
                resolved: false,
            });
            scope.push_violation(Violation {
                kind: "out_of_scope".to_string(),
                detail: "写集越界路径：other/fixed_bad.rs".to_string(),
                at: now,
                batch_id: None,
                resolved: true,
            });
            let current = lh_core::governance::scope_state::current_out_of_scope_paths(&scope);
            assert_eq!(current, vec!["other/open_bad.rs".to_string()]);
            write_scope(sess, &scope);
        })
        .unwrap()
        .unwrap();
    }

    fn write_payload(&self) -> Value {
        json!({
            "hook_event_name": "PostToolUse",
            "session_id": self.sid,
            "cwd": self.project,
            "tool_name": "Write",
            "tool_input": {"path": format!("{}/src/allowed/extra.rs", self.project)},
            "tool_output": "ok",
        })
    }
}

fn fs_create_dir(p: &Path) {
    std::fs::create_dir_all(p).unwrap();
}

fn cfg_of(fx: &Fx) -> Config {
    lh_core::load_config(&fx.paths()).unwrap()
}

#[test]
fn gov_order_post_tool_use_l15_first_then_mutual_exclusion_then_gov_send() {
    let fx = Fx::new("order", 82_000, 0.5);
    fx.seed_scope_violations();
    let mock = MockHttp::start();
    fx.write_token_and_instance("one.json", mock.port, 12345, fx.now - 500);
    let paths = fx.paths();

    let out1 = lh_hook::run_hook("post-tool-use", &fx.write_payload(), &paths, fx.now);
    assert_eq!(out1.exit_code, 0, "external exit 0: {}", out1.stderr);
    assert!(
        out1.stdout.is_empty() && out1.stderr.is_empty(),
        "external stdout/stderr must be clean"
    );

    let posts1 = mock.posts_steer();
    let l15_posts: Vec<&Value> = posts1
        .iter()
        .filter(|b| b["metadata"]["lighthouse_guard"] == json!("l15"))
        .collect();
    let gov_posts1: Vec<&Value> = posts1
        .iter()
        .filter(|b| b["metadata"]["lighthouse_guard"] == json!("l10_gov_scope"))
        .collect();
    assert_eq!(
        l15_posts.len(),
        1,
        "L15 context_switch steer must be sent: {posts1:?}"
    );
    assert_eq!(l15_posts[0]["metadata"]["kind"], json!("context_switch"));
    assert!(
        gov_posts1.is_empty(),
        "gov steer must not fire in same tick right after L15"
    );
    assert_eq!(posts1.len(), 1, "no same-tick double steer spam");
    let log1 = fx.home.monitor_log();
    assert!(
        log1.contains("l15-steer ok kind=context_switch")
            && log1.contains(&format!(" sid={}", fx.sid)),
        "l15-steer ok log carries sid: {log1}"
    );

    // Advance clock past L15 repeat window (urgent 45s -> advance 46s) and gov min gap (30s):
    // at +46s L15 is on cooldown repeat and gov still needs l15 gap >=30s (46s satisfies) and
    // gov fingerprint not sent yet -> gov can send once; set L15 min gap by choosing +46s:
    let t2 = fx.now + 46_000;
    // Ensure L15 does not emit again at t2 (same band, <120s repeat if normal or >=45s urgent):
    // clear l15_next_check_at stays <= t2; use direct gov trigger for deterministic single gov POST.
    let cfg = cfg_of(&fx);
    let st = load_state(&paths).unwrap();
    let sess = st.sessions.get(&fx.sid).cloned().unwrap_or_default();
    lh_hook::gov_steer::maybe_run_l10_gov_post_tool_use(
        &paths,
        &fx.sid,
        Some(&sess),
        &fx.write_payload(),
        &cfg,
        true,
        t2,
    );
    let posts2 = mock.posts_steer();
    let gov_posts: Vec<&Value> = posts2
        .iter()
        .filter(|b| b["metadata"]["lighthouse_guard"] == json!("l10_gov_scope"))
        .collect();
    assert_eq!(
        gov_posts.len(),
        1,
        "gov steer must send once after gap: {posts2:?}"
    );
    let gb = gov_posts[0];
    let gobj = gb.as_object().unwrap();
    assert_eq!(gobj.len(), 3, "gov steer body exact 3 top keys");
    assert!(
        gobj.contains_key("content")
            && gobj.contains_key("metadata")
            && gobj.contains_key("prompt_id")
    );
    assert!(
        gb["prompt_id"].as_str().unwrap().starts_with("lh-l10gov-"),
        "prompt_id prefix lh-l10gov-: {gb}"
    );
    let text = gb["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("other/open_bad.rs"),
        "gov text includes unresolved path: {text}"
    );
    assert!(
        !text.contains("other/fixed_bad.rs"),
        "gov text excludes resolved:true path: {text}"
    );
    assert!(gb["metadata"]["lighthouse_guard"] == json!("l10_gov_scope"));
}

#[test]
fn gov_boundaries_subagent_marker_and_switches_skip_then_positive_control() {
    let fx = Fx::new("bounds", 10_000, 0.5);
    fx.seed_scope_violations();
    let mock = MockHttp::start();
    fx.write_token_and_instance("b.json", mock.port, 12345, fx.now - 500);
    let paths = fx.paths();
    let payload = fx.write_payload();

    // Positive baseline first (clean sess, switches on) must send 1 GET + 1 POST via real loopback.
    let clean_sess = load_state(&paths)
        .unwrap()
        .sessions
        .get(&fx.sid)
        .cloned()
        .unwrap();
    let cfg = cfg_of(&fx);
    lh_hook::gov_steer::maybe_run_l10_gov_post_tool_use(
        &paths,
        &fx.sid,
        Some(&clean_sess),
        &payload,
        &cfg,
        true,
        fx.now,
    );
    assert_eq!(mock.gets_count(), 1, "baseline 1 precheck GET");
    assert_eq!(mock.posts_steer().len(), 1, "baseline 1 gov POST");
    assert_eq!(mock.total_count(), 2);

    // Subagent young marker in session extra -> 0 additional network requests.
    let mut marker_sess: Session = clean_sess.clone();
    marker_sess.subagents.insert(
        "agent-young".to_string(),
        json!({"started_at": fx.now, "count": 1}),
    );
    lh_hook::gov_steer::maybe_run_l10_gov_post_tool_use(
        &paths,
        &fx.sid,
        Some(&marker_sess),
        &payload,
        &cfg,
        true,
        fx.now + 100_000,
    );
    assert_eq!(
        mock.total_count(),
        2,
        "subagent young marker skips with 0 HTTP"
    );

    // governance_enabled=false -> 0 additional requests.
    let mut cfg_gov_off = cfg.clone();
    cfg_gov_off.governance_enabled = false;
    lh_hook::gov_steer::maybe_run_l10_gov_post_tool_use(
        &paths,
        &fx.sid,
        Some(&clean_sess),
        &payload,
        &cfg_gov_off,
        true,
        fx.now + 100_000,
    );
    assert_eq!(
        mock.total_count(),
        2,
        "governance_enabled=false skips with 0 HTTP"
    );

    // project_on=false -> 0 additional requests.
    lh_hook::gov_steer::maybe_run_l10_gov_post_tool_use(
        &paths,
        &fx.sid,
        Some(&clean_sess),
        &payload,
        &cfg,
        false,
        fx.now + 100_000,
    );
    assert_eq!(mock.total_count(), 2, "project_on=false skips with 0 HTTP");
}

#[test]
fn presence_pid_selects_session_instance_over_newer_heartbeat_for_l15_and_gov() {
    // L15 path (governance off so only L15 steer fires) targets instance A matching presence pid,
    // even though instance B has a newer heartbeat.
    let fx_l15 = Fx::new("inst-l15", 82_000, 0.5);
    fx_l15.home.write_config(&json!({
        "launch": "none", "governance_enabled": false, "trace_enabled": false, "threshold": 0.5,
    }));
    let mock_a = MockHttp::start();
    let mock_b = MockHttp::start();
    fx_l15.write_token_and_instance("instA.json", mock_a.port, 1111, fx_l15.now - 1_000);
    fx_l15.write_token_and_instance("instB.json", mock_b.port, 2222, fx_l15.now - 10);
    let sdir = fx_l15
        .home
        .path()
        .join("sessions")
        .join("wd_test")
        .join(&fx_l15.sid);
    write_json(
        &sdir.join("presence").join("1111-host.json"),
        &json!({"pid": 1111}),
    );

    let paths_l15 = fx_l15.paths();
    let st_l15 = load_state(&paths_l15).unwrap();
    let sess_l15 = st_l15.sessions.get(&fx_l15.sid).cloned().unwrap();
    let cfg_l15 = cfg_of(&fx_l15);
    // Use maybe_run_l15_post_tool_use directly to isolate L15 transport instance pick.
    lh_hook::l15_guard::maybe_run_l15_post_tool_use(
        &paths_l15,
        &fx_l15.sid,
        Some(&sess_l15),
        &cfg_l15,
        true,
        fx_l15.now,
    );
    assert_eq!(
        mock_a.posts_steer().len(),
        1,
        "L15 POST must go to presence-pid instance A"
    );
    assert_eq!(
        mock_a.gets_count(),
        1,
        "L15 GET precheck goes to instance A"
    );
    assert_eq!(
        mock_b.total_count(),
        0,
        "L15 must not touch newer-heartbeat instance B"
    );
    assert_eq!(
        mock_a.posts_steer()[0]["metadata"]["lighthouse_guard"],
        json!("l15")
    );
    let log_l15 = fx_l15.home.monitor_log();
    assert!(
        log_l15.contains("l15-steer ok kind=context_switch")
            && log_l15.contains(&format!(" sid={}", fx_l15.sid)),
        "l15-steer ok includes sid: {log_l15}"
    );

    // Gov path with threshold=0.99 so L15 at 82% does not send: gov picks instance A too.
    let fx_gov = Fx::new("inst-gov", 82_000, 0.99);
    fx_gov.seed_scope_violations();
    let ga = MockHttp::start();
    let gb = MockHttp::start();
    fx_gov.write_token_and_instance("instA.json", ga.port, 1111, fx_gov.now - 1_000);
    fx_gov.write_token_and_instance("instB.json", gb.port, 2222, fx_gov.now - 10);
    let sdir_g = fx_gov
        .home
        .path()
        .join("sessions")
        .join("wd_test")
        .join(&fx_gov.sid);
    write_json(
        &sdir_g.join("presence").join("1111-host.json"),
        &json!({"pid": 1111}),
    );
    let paths_g = fx_gov.paths();
    let out_g = lh_hook::run_hook(
        "post-tool-use",
        &fx_gov.write_payload(),
        &paths_g,
        fx_gov.now,
    );
    assert_eq!(out_g.exit_code, 0);
    assert!(out_g.stdout.is_empty() && out_g.stderr.is_empty());
    let ga_gov: Vec<Value> = ga
        .posts_steer()
        .into_iter()
        .filter(|b| b["metadata"]["lighthouse_guard"] == json!("l10_gov_scope"))
        .collect();
    assert_eq!(ga_gov.len(), 1, "gov POST goes to presence-pid instance A");
    assert_eq!(ga.gets_count(), 1, "gov precheck GET goes to instance A");
    assert_eq!(
        gb.total_count(),
        0,
        "gov must not touch newer-heartbeat instance B"
    );
}
