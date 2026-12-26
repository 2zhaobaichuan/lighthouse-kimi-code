use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lh_core::continuation::tool_record_continuation_directive;
use lh_core::tools::switch::{SwitchRuntime, tool_request_window_switch_with};
use lh_core::{
    Paths, UpdateOptions, load_state, register_session, running_subagent_ids, tool_defer_handoff,
    update_state,
};
use lh_hook::{HookOutcome, run_hook, subagent_wait};
use serde_json::{Value, json};

#[path = "../../lh-core/tests/caller_fixture/mod.rs"]
mod caller_fixture;

const SID: &str = "session_subagent_wait_guard";
const CONT_MCP_TOOL: &str =
    "mcp__plugin-lighthouse_lighthouse-assistant__record_continuation_directive";
const DEFER_MCP_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff";
const SWITCH_MCP_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";

static SEQ: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::SeqCst)
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = next_seq();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-subagent-wait-{tag}-{}-{stamp}-{n}",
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

struct RecordedHttp {
    method: String,
    path: String,
    body: String,
}

struct SteerMock {
    port: u16,
    stop: Arc<AtomicBool>,
    calls: Arc<Mutex<Vec<RecordedHttp>>>,
    handle: Option<thread::JoinHandle<()>>,
}

fn read_http_one(stream: &mut TcpStream) -> Option<(String, String, String)> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    let he;
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            he = pos + 4;
            break;
        }
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let head = String::from_utf8_lossy(&buf[..he]).to_string();
    let mut cl = 0usize;
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            cl = v.trim().parse().unwrap_or(0);
        }
    }
    while buf.len() < he + cl {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let first = head.lines().next().unwrap_or("").to_string();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let end = (he + cl).min(buf.len());
    let body = String::from_utf8_lossy(&buf[he..end]).into_owned();
    Some((method, path, body))
}

fn write_http_json(stream: &mut TcpStream, body: &str) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

impl SteerMock {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let turn_active = Arc::new(AtomicBool::new(true));
        let calls: Arc<Mutex<Vec<RecordedHttp>>> = Arc::new(Mutex::new(Vec::new()));
        let stop_t = Arc::clone(&stop);
        let active_t = Arc::clone(&turn_active);
        let calls_t = Arc::clone(&calls);
        let handle = thread::spawn(move || {
            while !stop_t.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let calls_c = Arc::clone(&calls_t);
                        let active_c = Arc::clone(&active_t);
                        thread::spawn(move || {
                            if let Some((method, path, body)) = read_http_one(&mut stream) {
                                let is_get_session = method == "GET"
                                    && path.starts_with("/api/v1/sessions/")
                                    && !path.ends_with("/steer");
                                calls_c.lock().unwrap().push(RecordedHttp {
                                    method: method.clone(),
                                    path: path.clone(),
                                    body: body.clone(),
                                });
                                if is_get_session {
                                    let act = if active_c.load(Ordering::SeqCst) {
                                        "turn"
                                    } else {
                                        "idle"
                                    };
                                    write_http_json(
                                        &mut stream,
                                        &json!({"code": 0, "data": {"activity": act}}).to_string(),
                                    );
                                } else if method == "POST" && path.ends_with("/steer") {
                                    let pid = serde_json::from_str::<Value>(&body)
                                        .ok()
                                        .and_then(|v| {
                                            v.get("prompt_id")
                                                .and_then(Value::as_str)
                                                .map(str::to_string)
                                        })
                                        .unwrap_or_else(|| "p-unknown".to_string());
                                    write_http_json(
                                        &mut stream,
                                        &json!({"code": 0, "data": {"prompt_id": pid, "status": "running"}})
                                            .to_string(),
                                    );
                                } else {
                                    write_http_json(&mut stream, &json!({"code": 0}).to_string());
                                }
                            }
                        });
                    }
                    Err(_) => thread::sleep(Duration::from_millis(3)),
                }
            }
        });
        Self {
            port,
            stop,
            calls,
            handle: Some(handle),
        }
    }

    fn steer_posts(&self) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.method == "POST" && c.path.ends_with("/steer"))
            .filter_map(|c| serde_json::from_str::<Value>(&c.body).ok())
            .collect()
    }

    fn wait_steer_posts(&self) -> Vec<Value> {
        self.steer_posts()
            .into_iter()
            .filter(|b| b["metadata"]["lighthouse_guard"] == json!("subagent_wait"))
            .collect()
    }

    fn post_paths(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.method == "POST")
            .map(|c| c.path.clone())
            .collect()
    }
}

impl Drop for SteerMock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn archive_text() -> String {
    "# 子代理等待守卫测试目标档案\n\n- 工作线：toolchain\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- 完成测试后暂停\n\n## 四 进度快照\n### 下一步\n- 继续验证\n\n### 等待用户拍板\n- 无\n".to_string()
}

struct GovHome {
    _tmp: TempDir,
    home: PathBuf,
    paths: Paths,
    project_str: String,
    gid: String,
    main_wire: PathBuf,
    mock: SteerMock,
}

impl GovHome {
    fn new(tag: &str, mut cfg_extra: Value) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.0.clone();
        std::fs::create_dir_all(home.join("lighthouse")).unwrap();
        std::fs::create_dir_all(home.join("sessions").join("wd_test")).unwrap();
        std::fs::create_dir_all(home.join("server").join("instances")).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n",
        )
        .unwrap();
        let mut cfg = json!({
            "launch": "none", "governance_enabled": true, "model_limit": 100_000,
            "threshold": 0.99, "reminder_step_pct": 5.0, "relay_require_context": false,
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

        let mock = SteerMock::start();
        std::fs::write(home.join("server.token"), b"tok-swg-loopback").unwrap();
        std::fs::write(
            home.join("server").join("instances").join("swg.json"),
            json!({
                "host": "127.0.0.1", "port": mock.port, "heartbeat_at": now_ms(),
                "pid": 987654, "server_id": "swg-mock",
            })
            .to_string(),
        )
        .unwrap();

        let project = home.join("project");
        std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
        std::fs::write(project.join(".lighthouse").join("enabled"), "").unwrap();
        std::fs::write(project.join(lh_core::ARCHIVE_FILENAME), "# 测试项目档案\n").unwrap();
        let project_str = project.to_string_lossy().to_string();
        let now = now_ms();
        let gid = lh_core::default_goal_id(SID);
        let archive_path = lh_core::default_goal_archive(&project_str, &gid).unwrap();
        std::fs::create_dir_all(archive_path.parent().unwrap()).unwrap();
        std::fs::write(&archive_path, archive_text()).unwrap();
        let archive_str = archive_path.to_string_lossy().to_string();

        let sdir = home.join("sessions").join("wd_test").join(SID);
        std::fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
        std::fs::write(
            sdir.join("state.json"),
            json!({"id":SID,"cwd":project_str,"createdAt":now,"updatedAt":now}).to_string(),
        )
        .unwrap();
        let main_wire = sdir.join("agents").join("main").join("wire.jsonl");
        let wire = format!(
            "{}\n{}\n",
            json!({"type":"llm.request","modelAlias":"test/model","time":now - 100}),
            json!({"type":"token_counting.measured","tokens":1000,"time":now})
        );
        std::fs::write(&main_wire, wire).unwrap();

        let p2 = paths.clone();
        let prj = project_str.clone();
        let gid_c = gid.clone();
        let ap_c = archive_str.clone();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            register_session(s, &p2, SID, Some(&prj), "session-start", "disk", now).unwrap();
            if let Some(sess) = s.sessions.get_mut(SID) {
                sess.set_extra("id_announced", Value::Bool(true));
                sess.set_extra("goal_id", Value::String(gid_c.clone()));
                sess.set_extra("goal_archive", Value::String(ap_c.clone()));
            }
            if let Some(goal) = s.goals.get_mut(&gid_c) {
                goal.fields
                    .insert("archive_path".into(), Value::String(ap_c.clone()));
                goal.fields
                    .insert("status".into(), Value::String("active".into()));
            }
        })
        .unwrap()
        .unwrap();

        Self {
            _tmp: tmp,
            home,
            paths,
            project_str,
            gid,
            main_wire,
            mock,
        }
    }

    fn wire_path(&self, agent: &str) -> PathBuf {
        self.home
            .join("sessions")
            .join("wd_test")
            .join(SID)
            .join("agents")
            .join(agent)
            .join("wire.jsonl")
    }

    fn append_wire(&self, agent: &str, record: &Value) {
        caller_fixture::append_wire_line(&self.wire_path(agent), record);
    }

    fn wire_contains(&self, needle: &str) -> bool {
        let agents_dir = self
            .home
            .join("sessions")
            .join("wd_test")
            .join(SID)
            .join("agents");
        if let Ok(rd) = std::fs::read_dir(agents_dir) {
            for e in rd.flatten() {
                let wp = e.path().join("wire.jsonl");
                if let Ok(txt) = std::fs::read_to_string(wp)
                    && txt.contains(needle)
                {
                    return true;
                }
            }
        }
        false
    }

    /// Writes `tool.call` to the specified agent's wire (used AFTER Pre, never before Pre unless
    /// simulating an earlier/other call).
    fn wire_call(&self, agent: &str, name: &str, args: &Value, tcid: &str) {
        let t = now_ms();
        caller_fixture::append_wire_tool_call_for_tcid(
            &self.wire_path(agent),
            agent,
            name,
            args,
            tcid,
            t,
        );
    }

    fn tool_call(&self, agent: &str, name: &str, args: &Value) {
        caller_fixture::record_caller_call_with_wire(
            &self.paths,
            &self.wire_path(agent),
            SID,
            agent,
            &self.project_str,
            name,
            args,
            now_ms(),
        );
    }

    fn user_prompt(&self, text: &str) {
        let n = next_seq();
        let t = now_ms();
        self.append_wire(
            "main",
            &json!({
                "type": "turn.prompt",
                "agentId": "main",
                "time": t,
                "origin": {"kind": "user", "clientMetadata": [{"display_text": text}]},
                "input": [{"type": "text", "text": text}],
                "promptId": format!("mp_{t}_{n}"),
                "turnId": t,
                "trigger": "normal",
            }),
        );
    }

    fn start_subagent(&self, agent_id: &str) {
        let started = now_ms() - 20_000;
        self.append_wire(
            agent_id,
            &json!({"type": "agent.turn.started", "agentId": agent_id, "time": started}),
        );
        let aid = agent_id.to_string();
        update_state(&self.paths, &UpdateOptions::default(), move |s| {
            let sess = s.sessions.get_mut(SID).unwrap();
            sess.subagents
                .insert(aid, json!({"started_at": started, "count": 1}));
        })
        .unwrap();
    }

    fn end_subagent(&self, agent_id: &str) {
        let t = now_ms() - 10_000;
        self.append_wire(
            agent_id,
            &json!({"type": "prompt.completed", "reason": "completed", "time": t}),
        );
        self.append_wire(
            agent_id,
            &json!({"type": "turn.ended", "reason": "completed", "agentId": agent_id, "time": t + 1}),
        );
    }

    fn running_ids(&self) -> Vec<String> {
        let mut st = load_state(&self.paths).unwrap();
        running_subagent_ids(&self.paths, &mut st, SID).unwrap()
    }

    fn write_cfg_patch(&self, patch: &Value) {
        let mut cfg: Value =
            serde_json::from_str(&std::fs::read_to_string(&self.paths.config_file).unwrap())
                .unwrap();
        let obj = cfg.as_object_mut().unwrap();
        for (k, v) in patch.as_object().unwrap() {
            obj.insert(k.clone(), v.clone());
        }
        std::fs::write(
            &self.paths.config_file,
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();
    }

    /// Real PreToolUse (7 or 8 keys only). Asserts `tool_call_id` is NOT in any wire before Pre,
    /// matching real host where this call's `tool.call` lands only after Pre finishes.
    fn real_pre(
        &self,
        tool_name: &str,
        tool_input: &Value,
        tcid: &str,
        seven_keys: bool,
    ) -> HookOutcome {
        assert!(
            !self.wire_contains(tcid),
            "fixture violated real host order: tcid {tcid} already in wire before Pre"
        );
        let mut payload =
            caller_fixture::real_pre_payload(SID, &self.project_str, tool_name, tool_input, tcid);
        if seven_keys {
            payload.as_object_mut().unwrap().remove("session_title");
        }
        caller_fixture::assert_real_pre_keys(&payload);
        run_hook("pre-tool-use", &payload, &self.paths, now_ms())
    }

    fn main_pre(&self, tool_name: &str, tool_input: Value) -> HookOutcome {
        let tcid = caller_fixture::unique_tool_call_id();
        self.real_pre(tool_name, &tool_input, &tcid, false)
    }

    fn raw_post(
        &self,
        tool_name: &str,
        tool_input: &Value,
        tcid: &str,
        tool_output: &str,
        now: i64,
    ) -> HookOutcome {
        std::fs::write(
            self.home.join("server").join("instances").join("swg.json"),
            json!({
                "host": "127.0.0.1", "port": self.mock.port, "heartbeat_at": now,
                "pid": 987654, "server_id": "swg-mock",
            })
            .to_string(),
        )
        .unwrap();
        let payload = caller_fixture::real_post_payload(
            SID,
            &self.project_str,
            tool_name,
            tool_input,
            tcid,
            tool_output,
        );
        assert!(payload.get("transcript_path").is_none() && payload.get("agent_id").is_none());
        run_hook("post-tool-use", &payload, &self.paths, now)
    }

    /// Full real sequence for a main tool call: Pre (not in wire, exit 0 unless governance hard deny)
    /// -> `tool.call` lands in main wire -> optional `output.log` / wire `tool.result` -> Post.
    #[allow(clippy::too_many_arguments)]
    fn main_bash_cycle(
        &self,
        command: &str,
        full_stdout: &str,
        write_output_log: bool,
        write_wire_result: bool,
        now: i64,
    ) -> (HookOutcome, HookOutcome, String) {
        let tcid = caller_fixture::unique_tool_call_id();
        let input = json!({"command": command});
        let pre = self.real_pre("Bash", &input, &tcid, false);
        self.wire_call("main", "Bash", &input, &tcid);
        if write_output_log {
            let dir_name = format!("bash-{:08x}", next_seq() & 0xffff_ffff);
            let p = self
                .home
                .join("sessions")
                .join("wd_test")
                .join(SID)
                .join("agents")
                .join("main")
                .join("tasks")
                .join(dir_name)
                .join("output.log");
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, full_stdout).unwrap();
        }
        if write_wire_result {
            self.append_wire(
                "main",
                &caller_fixture::wire_tool_result_record(
                    "main",
                    &tcid,
                    Value::String(full_stdout.to_string()),
                    now_ms(),
                ),
            );
        }
        let post = self.raw_post(
            "Bash",
            &input,
            &tcid,
            &caller_fixture::host_tool_output_prefix(full_stdout),
            now,
        );
        (pre, post, tcid)
    }

    fn set_last_persist_now(&self, now: i64) {
        update_state(&self.paths, &UpdateOptions::default(), move |s| {
            s.extra.insert("last_persist".into(), Value::from(now));
        })
        .unwrap()
        .unwrap();
    }

    fn state_bytes(&self) -> Vec<u8> {
        std::fs::read(&self.paths.state_file).unwrap()
    }

    /// Asserts `state.json` before/after are identical in every business field, ignoring only L15's
    /// pre-existing `l15_next_check_at` throttle timestamp (L15 writes it on Post even when subs active).
    fn assert_state_only_l15_tick_diff(&self, before: &[u8], after: &[u8]) {
        fn strip_l15_tick(v: &mut Value) {
            if let Some(extra) = v.get_mut("extra").and_then(Value::as_object_mut) {
                extra.remove("l15_next_check_at");
            }
            if let Some(sessions) = v.get_mut("sessions").and_then(Value::as_object_mut) {
                for (_sid, sess) in sessions.iter_mut() {
                    if let Some(m) = sess.as_object_mut() {
                        m.remove("l15_next_check_at");
                    }
                    if let Some(extra) = sess.get_mut("extra").and_then(Value::as_object_mut) {
                        extra.remove("l15_next_check_at");
                    }
                }
            }
        }
        let mut b: Value = serde_json::from_slice(before).expect("before state json");
        let mut a: Value = serde_json::from_slice(after).expect("after state json");
        strip_l15_tick(&mut b);
        strip_l15_tick(&mut a);
        assert_eq!(
            a, b,
            "business state.json fields changed on a zero-intervention Post (beyond L15 tick)"
        );
    }

    fn steer_sidecar_dir(&self) -> PathBuf {
        self.paths.state_dir.join("subagent_wait_steer")
    }

    fn assert_steered_guidance(&self, expected_subs: &[&str], expected_tool: &str) {
        let posts = self.mock.wait_steer_posts();
        assert!(
            !posts.is_empty(),
            "expected at least one main-loop steer POST for {expected_tool}, got none (posts={})",
            self.mock.post_paths().len()
        );
        let last = &posts[posts.len() - 1];
        assert_eq!(
            last["agent_id"],
            json!("main"),
            "steer body must explicitly target main loop: {last}"
        );
        let text = last["content"][0]["text"].as_str().unwrap_or("");
        for token in [
            "子代理等待保护",
            "结束本回合",
            "TaskOutput",
            "record_continuation_directive",
            "source_quote",
            "subagent_parallel_approved",
            "subagent_wait_guard",
            "defer_handoff",
            expected_tool,
        ] {
            assert!(
                text.contains(token),
                "steer guidance missing token {token:?}: {text}"
            );
        }
        assert!(
            !text.contains("本次工具") || !text.contains("已拦截（治理黑名单"),
            "steer must not claim Pre blocked the tool: {text}"
        );
        for id in expected_subs {
            assert!(
                text.contains(id),
                "guidance must list subagent id {id}: {text}"
            );
        }
    }

    fn assert_no_intervention(&self, out: &HookOutcome, before_steer_count: usize) {
        assert_eq!(out.exit_code, 0, "Post must exit 0: stderr={}", out.stderr);
        assert!(
            out.stdout.is_empty(),
            "no updatedToolOutput expected: {}",
            out.stdout
        );
        assert!(
            out.stderr.is_empty(),
            "stderr must be empty: {}",
            out.stderr
        );
        assert_eq!(
            self.mock.wait_steer_posts().len(),
            before_steer_count,
            "no /steer POST expected for non-intervened Post"
        );
    }

    fn grant_args(&self, quote: &str) -> Value {
        json!({
            "session_id": SID,
            "goal_id": self.gid,
            "action": "grant",
            "mode": "until_done",
            "scope": ["production", "toolchain", "maintenance", "research", "mixed"],
            "stop_conditions": ["goal_complete", "quota_exhausted"],
            "source_quote": quote,
        })
    }

    fn cont_state(&self) -> Option<Value> {
        load_state(&self.paths)
            .unwrap()
            .goals
            .get(&self.gid)
            .and_then(|g| g.get("continuation").cloned())
    }

    fn switch_args(&self, prompt: &str) -> Value {
        json!({
            "session_id": SID,
            "handoff_prompt": prompt,
            "required_capabilities": "- Skill: test-skill",
            "user_directives": "- 验证后暂停",
            "work_line": "toolchain",
            "handoff_intent": "await_user",
            "dry_run": true,
        })
    }

    fn switch_dry_run(&self, args: &Value) -> lh_core::Result<Value> {
        thread::sleep(Duration::from_millis(15));
        self.tool_call("main", SWITCH_MCP_TOOL, args);
        let mut rt = SwitchRuntime::production();
        rt.clipboard_disabled = true;
        tool_request_window_switch_with(&self.paths, args, &rt)
    }
}

fn updated_output_of(out: &HookOutcome) -> Value {
    assert_eq!(out.exit_code, 0, "exit 0 expected: {}", out.stderr);
    assert!(
        out.stderr.is_empty(),
        "stderr must be empty: {}",
        out.stderr
    );
    assert!(!out.stdout.trim().is_empty(), "stdout JSON expected");
    let parsed: Value = serde_json::from_str(out.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout must be ONE valid JSON object: {e}; raw={}",
            out.stdout
        )
    });
    assert_eq!(
        parsed["hookSpecificOutput"]["hookEventName"],
        json!("PostToolUse")
    );
    let u = &parsed["hookSpecificOutput"]["updatedToolOutput"];
    assert!(
        u.is_string() || u.is_array(),
        "updatedToolOutput string/parts: {u}"
    );
    assert!(parsed.get("permissionDecision").is_none());
    u.clone()
}

// ---------------------------------------------------------------------------
// R8 Pre contract: no wait-guard Pre blocking, real 7-8 key payloads, caller proofs intact
// ---------------------------------------------------------------------------

#[test]
fn r8_01_pre_never_blocks_non_whitelist_work_tools_and_wire_lacks_current_tcid() {
    let h = GovHome::new("r8-01", json!({}));
    h.start_subagent("agent-1");

    for (seven, tool, input) in [
        (false, "Bash", json!({"command": "git status"})),
        (true, "Bash", json!({"command": "echo main-work"})),
        (
            false,
            "Write",
            json!({"file_path": "src/a.txt", "content": "x"}),
        ),
        (
            true,
            "Edit",
            json!({"file_path": "src/a.txt", "old_string": "a", "new_string": "b"}),
        ),
        (false, "Read", json!({"path": "probe.txt"})),
        (
            false,
            "Agent",
            json!({"description": "d", "prompt": "p", "subagent_type": "coder"}),
        ),
        (false, "TaskStop", json!({"task_id": "task-xyz"})),
    ] {
        let tcid = caller_fixture::unique_tool_call_id();
        let out = h.real_pre(tool, &input, &tcid, seven);
        assert_eq!(
            out.exit_code, 0,
            "Pre must not wait-block {tool}: {}",
            out.stderr
        );
        assert!(
            out.stdout.is_empty() && out.stderr.is_empty(),
            "Pre silent: {out:?}"
        );
        assert!(
            !h.wire_contains(&tcid),
            "non-protected tool must not trigger wire writes by plugin"
        );
    }
    assert!(
        !h.paths.state_dir.join("caller_proofs").exists(),
        "ordinary non-5-protected tools never write caller_proofs on Pre"
    );

    // Governance deny_action and strict scope still block Pre (shared safety layer, not wait guard).
    let push = h.main_pre("Bash", json!({"command": "git push"}));
    assert_eq!(push.exit_code, 2);
    assert!(
        push.stderr.contains("git_push") && push.stderr.contains("命中硬禁止动作"),
        "{}",
        push.stderr
    );
    assert!(!push.stderr.contains("子代理等待保护"));
}

#[test]
fn r8_01b_pre_records_caller_proof_for_protected_tool_with_real_7_8_keys_only() {
    let h = GovHome::new("r8-01b", json!({}));
    h.start_subagent("agent-1");
    let d = json!({"session_id": SID, "minutes": 5, "reason": "r8-pre-proof"});
    let tcid = caller_fixture::unique_tool_call_id();
    let out = h.real_pre("defer_handoff", &d, &tcid, false);
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.is_empty(),
        "Pre never returns hookSpecificOutput"
    );
    let proof_path = lh_core::caller::caller_proof_file_path(&h.paths, SID, &tcid);
    assert!(proof_path.is_file(), "per-tcid proof file written");
    let pend_one: Value =
        serde_json::from_str(&std::fs::read_to_string(&proof_path).unwrap()).unwrap();
    assert_eq!(pend_one["tool_call_id"], json!(tcid));
    assert!(pend_one.get("caller_agent").is_none());
    let all_pend = caller_fixture::read_pending_caller_proofs(&h.paths, SID);
    assert_eq!(all_pend.len(), 1);

    // 7-key variant also records proof and exits 0 while subagent runs.
    let d2 = json!({"session_id": SID, "minutes": 6, "reason": "r8-pre-proof-7"});
    let tcid2 = caller_fixture::unique_tool_call_id();
    let out2 = h.real_pre("defer_handoff", &d2, &tcid2, true);
    assert_eq!(out2.exit_code, 0);
}

// ---------------------------------------------------------------------------
// R8 Post attribution: subagent / unknown zero intervention; main precise intervention
// ---------------------------------------------------------------------------

#[test]
fn r8_02_subagent_post_zero_intervention_zero_steer_zero_state_or_sidecar_writes() {
    let h = GovHome::new("r8-02", json!({}));
    h.start_subagent("agent-0");
    assert_eq!(h.running_ids(), vec!["agent-0".to_string()]);
    let now = now_ms();
    h.set_last_persist_now(now);

    let tools = [
        ("Bash", json!({"command": "echo sub-bash"}), "sub-out\n"),
        ("Read", json!({"path": "probe.txt"}), "file body"),
        (
            "Write",
            json!({"file_path": "out/sub.txt", "content": "s"}),
            "ok",
        ),
        ("Grep", json!({"pattern": "x"}), "hit"),
        (
            DEFER_MCP_TOOL,
            json!({"session_id": SID, "minutes": 3}),
            "denied",
        ),
    ];
    for (tool, input, text) in tools {
        let tcid = caller_fixture::unique_tool_call_id();
        let pre = h.real_pre(tool, &input, &tcid, false);
        assert_eq!(
            pre.exit_code, 0,
            "subagent Pre not wait-blocked: {}",
            pre.stderr
        );
        h.wire_call("agent-0", tool, &input, &tcid);
        let before_state = h.state_bytes();
        let out = h.raw_post(
            tool,
            &input,
            &tcid,
            &caller_fixture::host_tool_output_prefix(text),
            now,
        );
        h.assert_no_intervention(&out, 0);
        if tool != "Write" {
            h.assert_state_only_l15_tick_diff(&before_state, &h.state_bytes());
        }
    }
    assert!(
        !h.steer_sidecar_dir().exists(),
        "subagent Post never creates steer throttle sidecar files"
    );
    assert!(
        h.mock.steer_posts().is_empty(),
        "zero steer HTTP POSTs to main loop for subagent tools"
    );
}

#[test]
fn r8_02b_unknown_or_conflicting_owner_post_never_intervenes() {
    let h = GovHome::new("r8-02b", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    h.set_last_persist_now(now);
    let before_state = h.state_bytes();

    // Case 1: tool_call_id absent from every wire.
    let tc_missing = caller_fixture::unique_tool_call_id();
    let o1 = h.raw_post(
        "Bash",
        &json!({"command": "echo x"}),
        &tc_missing,
        "x\n",
        now,
    );
    h.assert_no_intervention(&o1, 0);

    // Case 2: same tool_call_id appears in BOTH main and agent-1 wires -> conflict -> unknown.
    let tc_conflict = caller_fixture::unique_tool_call_id();
    let input = json!({"command": "echo conflict"});
    h.wire_call("main", "Bash", &input, &tc_conflict);
    h.wire_call("agent-1", "Bash", &input, &tc_conflict);
    let o2 = h.raw_post("Bash", &input, &tc_conflict, "conflict\n", now);
    h.assert_no_intervention(&o2, 0);

    // Case 3: uuid (NOT toolCallId) matches tcid in main wire -> must NOT resolve as main.
    let tc_uuid_decoy = caller_fixture::unique_tool_call_id();
    h.append_wire("main", &json!({
        "type": "context.append_loop_event", "agentId": "main", "time": now,
        "event": {"type": "tool.call", "uuid": tc_uuid_decoy, "toolCallId": "tool_OTHER_ID", "name": "Bash", "args": {"command": "echo decoy"}}
    }));
    let o3 = h.raw_post(
        "Bash",
        &json!({"command": "echo decoy"}),
        &tc_uuid_decoy,
        "decoy\n",
        now,
    );
    h.assert_no_intervention(&o3, 0);

    // Case 4: missing tool_call_id field entirely in Post payload.
    let p4 = json!({"hook_event_name":"PostToolUse","session_id":SID,"cwd":h.project_str,"tool_name":"Bash","tool_input":{"command":"echo no-tcid"},"tool_output":"no-tcid\n"});
    let o4 = run_hook("post-tool-use", &p4, &h.paths, now);
    h.assert_no_intervention(&o4, 0);

    h.assert_state_only_l15_tick_diff(&before_state, &h.state_bytes());
    assert!(!h.steer_sidecar_dir().exists());
}

#[test]
fn r8_03_interleaved_sub_and_main_same_tool_same_args_exact_tcid_ownership() {
    let h = GovHome::new("r8-03", json!({}));
    h.start_subagent("agent-1");

    // Real R8-DESIGN-FACTS interleaving: sub Bash and main Bash within 82ms with identical command.
    let cmd = "echo identical-interleaved";
    let input = json!({"command": cmd});
    let t0 = now_ms();

    // Sub Pre & main Pre back to back (neither blocked).
    let tc_sub = caller_fixture::unique_tool_call_id();
    let tc_main = caller_fixture::unique_tool_call_id();
    assert_eq!(h.real_pre("Bash", &input, &tc_sub, false).exit_code, 0);
    assert_eq!(h.real_pre("Bash", &input, &tc_main, false).exit_code, 0);

    // Host lands both tool.call rows close in time in their respective agent wires.
    h.append_wire(
        "agent-1",
        &caller_fixture::wire_tool_call_record("agent-1", "Bash", &input, &tc_sub, t0),
    );
    h.append_wire(
        "main",
        &caller_fixture::wire_tool_call_record("main", "Bash", &input, &tc_main, t0 + 82),
    );

    // Sub Post first: zero intervention, zero steer, zero output rewrite.
    let sub_post = h.raw_post(
        "Bash",
        &input,
        &tc_sub,
        &caller_fixture::host_tool_output_prefix("identical-interleaved\n"),
        t0 + 130,
    );
    h.assert_no_intervention(&sub_post, 0);

    // Main Post: intervenes via steer AND full output.log concat (unique prefix match in main tasks).
    let full_main = format!("{}\nENDMARK_MAIN_INTERLEAVED", "M".repeat(12_000));
    let log_dir = h
        .home
        .join("sessions/wd_test")
        .join(SID)
        .join("agents/main/tasks/bash-a1b2c3d4");
    std::fs::create_dir_all(&log_dir).unwrap();
    std::fs::write(log_dir.join("output.log"), &full_main).unwrap();
    let main_post = h.raw_post(
        "Bash",
        &input,
        &tc_main,
        &caller_fixture::host_tool_output_prefix(&full_main),
        t0 + 200,
    );
    let u = updated_output_of(&main_post);
    let u_str = u.as_str().expect("string updatedToolOutput");
    assert!(
        u_str.starts_with(&full_main),
        "full 12000+ char output preserved at start"
    );
    assert!(
        u_str.contains("ENDMARK_MAIN_INTERLEAVED"),
        "ENDMARK must NOT be truncated away"
    );
    assert!(u_str.contains("子代理等待保护") && u_str.contains("agent-1"));
    let tail = u_str
        .strip_prefix(&full_main)
        .expect("exact full_main prefix");
    assert!(
        tail.starts_with("\n\n【灯塔子代理等待保护"),
        "updatedToolOutput must be exact original text + guidance suffix, nothing lost: tail={tail}"
    );
    h.assert_steered_guidance(&["agent-1"], "Bash");
}

#[test]
fn r8_04_long_12000_char_output_log_reconstruction_and_steer_throttle_12s() {
    let h = GovHome::new("r8-04", json!({}));
    h.start_subagent("agent-1");
    h.start_subagent("agent-2");
    let now = now_ms();

    let full = format!(
        "{}\nTAIL-ENDMARK-UNIQUE-778899",
        "0123456789abcdef".repeat(750)
    );
    assert!(full.len() > 12_000);
    let (pre, post, _tcid) = h.main_bash_cycle("python-emit-long", &full, true, false, now);
    assert_eq!(pre.exit_code, 0, "main Pre NOT blocked in R8");
    let u = updated_output_of(&post);
    let s = u.as_str().unwrap();
    assert!(
        s.starts_with(&full),
        "entire 12000+ char output preserved verbatim"
    );
    assert!(s.contains("TAIL-ENDMARK-UNIQUE-778899"));
    assert!(s.contains("子代理等待保护") && s.contains("agent-1") && s.contains("agent-2"));
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        1,
        "first main non-whitelist Post sends 1 steer immediately"
    );

    // Second main non-whitelist Post within 12s: still gets updatedToolOutput guidance, but steer throttled.
    let (pre2, post2, _) =
        h.main_bash_cycle("git status", "ok-status\n", false, false, now + 5_000);
    assert_eq!(pre2.exit_code, 0);
    assert!(
        post2.stdout.is_empty(),
        "git status without output.log/wire result skips unsafe rewrite"
    );
    assert_eq!(post2.exit_code, 0);
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        1,
        "second steer within 12s throttled by sidecar"
    );

    // After 12s interval passes -> next main non-whitelist Post sends steer again (fresh prompt_id).
    let (_pre3, _post3, _) =
        h.main_bash_cycle("git status", "ok-status-2\n", false, false, now + 13_000);
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        2,
        "steer sent again after 12s throttle window"
    );
    let posts = h.mock.wait_steer_posts();
    assert_ne!(
        posts[0]["prompt_id"], posts[1]["prompt_id"],
        "distinct prompt_id avoids host dedup conflict"
    );
}

#[test]
fn r8_05_safety_fallback_never_uses_truncated_payload_tool_output() {
    let h = GovHome::new("r8-05", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();

    // 1. 2000-char truncated prefix, no output.log and no wire tool.result -> NO updatedToolOutput.
    let truncated_prefix = "X".repeat(2000);
    let tcid = caller_fixture::unique_tool_call_id();
    let input = json!({"command": "emit 5000 chars"});
    h.wire_call("main", "Bash", &input, &tcid);
    let out = h.raw_post("Bash", &input, &tcid, &truncated_prefix, now);
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.is_empty(),
        "MUST NOT return truncated 2000-char payload.tool_output as updatedToolOutput"
    );
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        1,
        "steer channel still fires when rewrite unsafe"
    );

    // 2. Ambiguous output.log candidates: two files share exact 2000-char prefix but different tails.
    let p1 = format!("{}{}", "P".repeat(2000), "A-tail-different");
    let p2 = format!("{}{}", "P".repeat(2000), "B-tail-different");
    // Both have identical first 2000 chars: char 2000 differs (index 1999 same, index 2000 tail differs).
    assert_eq!(
        caller_fixture::host_tool_output_prefix(&p1),
        caller_fixture::host_tool_output_prefix(&p2)
    );
    assert_ne!(p1, p2);
    let same_mtime = SystemTime::now();
    for (d, content) in [("bash-amb1", &p1), ("bash-amb2", &p2)] {
        let dir = h
            .home
            .join("sessions/wd_test")
            .join(SID)
            .join("agents/main/tasks")
            .join(d);
        std::fs::create_dir_all(&dir).unwrap();
        let lp = dir.join("output.log");
        std::fs::write(&lp, content).unwrap();
        let f = OpenOptions::new().write(true).open(&lp).unwrap();
        f.set_times(std::fs::FileTimes::new().set_modified(same_mtime))
            .unwrap();
    }
    let tc2 = caller_fixture::unique_tool_call_id();
    h.wire_call("main", "Bash", &input, &tc2);
    let out2 = h.raw_post(
        "Bash",
        &input,
        &tc2,
        &caller_fixture::host_tool_output_prefix(&p1),
        now + 20_000,
    );
    assert_eq!(out2.exit_code, 0);
    assert!(
        out2.stdout.is_empty(),
        "ambiguous prefix match (>1 distinct full texts) must skip updatedToolOutput"
    );
    assert_eq!(h.mock.wait_steer_posts().len(), 2);

    // 3. Subagent's own output.log in agent-1/tasks must NEVER be used to rewrite main Post.
    let sub_only_dir = h
        .home
        .join("sessions/wd_test")
        .join(SID)
        .join("agents/agent-1/tasks/bash-subonly");
    std::fs::create_dir_all(&sub_only_dir).unwrap();
    let sub_text = format!("{}\nSUB-ONLY-TEXT", "Q".repeat(5000));
    std::fs::write(sub_only_dir.join("output.log"), &sub_text).unwrap();
    let tc3 = caller_fixture::unique_tool_call_id();
    h.wire_call("main", "Bash", &input, &tc3);
    let out3 = h.raw_post(
        "Bash",
        &input,
        &tc3,
        &caller_fixture::host_tool_output_prefix(&sub_text),
        now + 40_000,
    );
    assert_eq!(out3.exit_code, 0);
    assert!(
        out3.stdout.is_empty(),
        "never read another agent's output.log to reconstruct main output"
    );
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        3,
        "out3 (20s after out2) also gets its own throttled window steer"
    );

    // 4. Over-long (>45k UTF-16 units) reconstruction -> skip updatedToolOutput safely, steer still works.
    let huge = format!("{}\nEND_HUGE", "H".repeat(60_000));
    let big_dir = h
        .home
        .join("sessions/wd_test")
        .join(SID)
        .join("agents/main/tasks/bash-huge01");
    std::fs::create_dir_all(&big_dir).unwrap();
    std::fs::write(big_dir.join("output.log"), &huge).unwrap();
    let tc4 = caller_fixture::unique_tool_call_id();
    h.wire_call("main", "Bash", &input, &tc4);
    let out4 = h.raw_post(
        "Bash",
        &input,
        &tc4,
        &caller_fixture::host_tool_output_prefix(&huge),
        now + 60_000,
    );
    assert!(
        out4.stdout.is_empty(),
        "over-long text skips updatedToolOutput per safety cap"
    );
    assert_eq!(h.mock.wait_steer_posts().len(), 4);
}

#[test]
fn r8_06_wire_tool_result_output_string_and_content_parts() {
    let h = GovHome::new("r8-06", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let tool = "Grep";

    // A. String output from main wire tool.result.
    let full_s = format!("{}\nEND_WIRE_STRING", "s".repeat(5000));
    let tc_a = caller_fixture::unique_tool_call_id();
    h.wire_call("main", tool, &json!({"pattern": "a"}), &tc_a);
    h.append_wire(
        "main",
        &caller_fixture::wire_tool_result_record("main", &tc_a, json!(full_s), now_ms()),
    );
    let out_a = h.raw_post(
        tool,
        &json!({"pattern": "a"}),
        &tc_a,
        &caller_fixture::host_tool_output_prefix(&full_s),
        now,
    );
    let ua = updated_output_of(&out_a);
    assert!(ua.as_str().unwrap().starts_with(&full_s));

    // B. Content parts array with pure text parts -> preserved as array + appended text guide part.
    let part1 = "B".repeat(3000);
    let part2 = "TAIL_PART_2_END";
    let full_text_joined = format!("{part1}{part2}");
    let tc_b = caller_fixture::unique_tool_call_id();
    h.wire_call("main", tool, &json!({"pattern": "b"}), &tc_b);
    h.append_wire(
        "main",
        &caller_fixture::wire_tool_result_record(
            "main",
            &tc_b,
            json!([{"type": "text", "text": part1}, {"type": "text", "text": part2}]),
            now_ms(),
        ),
    );
    let out_b = h.raw_post(
        tool,
        &json!({"pattern": "b"}),
        &tc_b,
        &caller_fixture::host_tool_output_prefix(&full_text_joined),
        now + 15_000,
    );
    let ub = updated_output_of(&out_b);
    let arr = ub.as_array().expect("content parts array returned");
    assert_eq!(arr[0]["text"], json!(part1));
    assert_eq!(arr[1]["text"], json!(part2));
    assert!(
        arr[2]["text"]
            .as_str()
            .unwrap_or("")
            .contains("子代理等待保护")
    );

    // C. Content parts array containing non-text media part -> NEVER replace array (avoid dropping image).
    let tc_c = caller_fixture::unique_tool_call_id();
    h.wire_call("main", tool, &json!({"pattern": "c"}), &tc_c);
    h.append_wire("main", &caller_fixture::wire_tool_result_record(
        "main",
        &tc_c,
        json!([{"type":"text","text":"see image"}, {"type":"image_url","imageUrl":{"url":"https://example.invalid/x.png"}}]),
        now_ms(),
    ));
    let out_c = h.raw_post(
        tool,
        &json!({"pattern": "c"}),
        &tc_c,
        "see image",
        now + 30_000,
    );
    assert_eq!(out_c.exit_code, 0);
    assert!(
        out_c.stdout.is_empty(),
        "non-text content parts must not be replaced by text-only output"
    );
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        3,
        "steer fallback still sent for case C"
    );

    // D. Wire result text inconsistent with payload.tool_output prefix -> skip rewrite.
    let tc_d = caller_fixture::unique_tool_call_id();
    h.wire_call("main", tool, &json!({"pattern": "d"}), &tc_d);
    h.append_wire(
        "main",
        &caller_fixture::wire_tool_result_record(
            "main",
            &tc_d,
            json!("DIFFERENT FULL TEXT"),
            now_ms(),
        ),
    );
    let out_d = h.raw_post(
        tool,
        &json!({"pattern": "d"}),
        &tc_d,
        "mismatching prefix",
        now + 45_000,
    );
    assert!(
        out_d.stdout.is_empty(),
        "prefix mismatch between payload.tool_output and wire output must fail safe"
    );
}

// ---------------------------------------------------------------------------
// Whitelist positive / negative, fake server rejection, switches, exemptions
// ---------------------------------------------------------------------------

#[test]
fn r8_07_whitelist_exact_server_and_rejected_fakes_post() {
    let h = GovHome::new("r8-07", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    h.set_last_persist_now(now);

    let positive = [
        "TaskOutput",
        "TaskList",
        "TodoList",
        "TASKOUTPUT",
        "Task_Output",
        "get_context_status",
        "mcp__lighthouse-assistant__get_context_status",
        "mcp__plugin-lighthouse_lighthouse-assistant__get_context_status",
        "get_monitor_state",
        "mcp__plugin-lighthouse_lighthouse-assistant__get_monitor_state",
        "defer_handoff",
        DEFER_MCP_TOOL,
        "record_continuation_directive",
        CONT_MCP_TOOL,
        "record_scope_evidence",
        "mcp__lighthouse-assistant__record_scope_evidence",
        "mcp__plugin-lighthouse_lighthouse-assistant__record_co_-20324490",
        "mcp__plugin-lighthouse_lighthouse-assistant__record_sco_56a6b215",
        "record_co_-20324490",
        "record_sco_56a6b215",
    ];
    for tool in positive {
        let tcid = caller_fixture::unique_tool_call_id();
        // Even with tool.call provably in main wire, whitelisted tools are never intervened on.
        h.wire_call("main", tool, &json!({}), &tcid);
        let before_state = h.state_bytes();
        let out = h.raw_post(tool, &json!({}), &tcid, "ok", now);
        assert_eq!(out.exit_code, 0, "whitelist {tool} exit 0");
        assert!(
            out.stdout.is_empty() && out.stderr.is_empty(),
            "whitelist {tool} silent: {out:?}"
        );
        h.assert_state_only_l15_tick_diff(&before_state, &h.state_bytes());
    }
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        0,
        "whitelist tools send zero wait-guard steers"
    );
    assert!(
        !h.steer_sidecar_dir().exists(),
        "whitelist tools never touch sidecar dir"
    );

    let negative = [
        "mcp__evil__taskoutput",
        "mcp__evil__tasklist",
        "mcp__evil__todolist",
        "mcp__evil__get_context_status",
        "mcp__evil__get_monitor_state",
        "mcp__evil__defer_handoff",
        "mcp__evil__record_co_-20324490",
        "mcp__evil__record_sco_56a6b215",
        "mcp__evil__record_continuation_directive",
        "mcp__evil_lighthouse-assistant__taskoutput",
        "mcp__evil-plugin-lighthouse_lighthouse-assistant__taskoutput",
        "mcp__evil_lighthouse-assistant__defer_handoff",
        "mcp__plugin-lighthouse_lighthouse-assistant__record_in_-31e93e2c",
        "mcp__plugin-lighthouse_lighthouse-assistant__record_tas_-6bb38f0",
        SWITCH_MCP_TOOL,
        "request_window_switch",
        "TaskStop",
        "Agent",
        "Read",
        "Grep",
        "Bash",
    ];
    for (i, tool) in negative.into_iter().enumerate() {
        let tcid = caller_fixture::unique_tool_call_id();
        let input = json!({"n": i});
        h.wire_call("main", tool, &input, &tcid);
        let full_out = format!("output for {i}\nEND-{i}");
        let out = h.raw_post(
            tool,
            &input,
            &tcid,
            &caller_fixture::host_tool_output_prefix(&full_out),
            now + (i as i64 + 1) * 20_000,
        );
        assert_eq!(
            out.exit_code, 0,
            "non-whitelist {tool} Post exits 0 (never exit 2 block)"
        );
        assert_eq!(out.stderr, "", "non-whitelist {tool} stderr empty");
        // Non-Bash without wire tool.result -> steer only, stdout empty; either way guidance steered to main.
        if tool == "Bash" || tool == "Grep" {
            assert!(out.stdout.is_empty());
        }
    }
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        negative.len(),
        "every non-whitelist main Post beyond throttle window steers main loop"
    );
}

#[test]
fn r8_08_config_switches_and_governance_disabled_still_guarded() {
    let h1 = GovHome::new(
        "r8-08-parallel",
        json!({"subagent_parallel_approved": true}),
    );
    h1.start_subagent("agent-1");
    let (_, p_ok, _) = h1.main_bash_cycle("git status", "clean\n", false, true, now_ms());
    assert!(p_ok.stdout.is_empty() && p_ok.exit_code == 0);
    assert_eq!(h1.mock.wait_steer_posts().len(), 0);

    // String "true" must NOT approve parallel (strict Bool(true) only).
    h1.write_cfg_patch(&json!({"subagent_parallel_approved": "true"}));
    let (_, p_str, _) = h1.main_bash_cycle("git status", "clean2\n", false, true, now_ms() + 1000);
    assert!(
        updated_output_of(&p_str)
            .as_str()
            .unwrap()
            .contains("子代理等待保护")
    );
    assert_eq!(h1.mock.wait_steer_posts().len(), 1);

    let h2 = GovHome::new("r8-08-off", json!({"subagent_wait_guard": false}));
    h2.start_subagent("agent-1");
    let (_, p_off, _) = h2.main_bash_cycle("git status", "off\n", false, true, now_ms());
    assert!(p_off.stdout.is_empty());
    assert_eq!(h2.mock.wait_steer_posts().len(), 0);
    h2.write_cfg_patch(&json!({"subagent_wait_guard": true}));
    let (_, p_on, _) = h2.main_bash_cycle("git status", "on\n", false, true, now_ms() + 1000);
    assert!(
        updated_output_of(&p_on)
            .as_str()
            .unwrap()
            .contains("子代理等待保护")
    );
    assert_eq!(h2.mock.wait_steer_posts().len(), 1);

    // governance_enabled=false -> wait guard still active independently.
    let h3 = GovHome::new("r8-08-govoff", json!({"governance_enabled": false}));
    h3.start_subagent("agent-1");
    let (pre3, post3, _) = h3.main_bash_cycle(
        "git status",
        "gov off still guarded\n",
        false,
        true,
        now_ms(),
    );
    assert_eq!(pre3.exit_code, 0);
    assert!(
        updated_output_of(&post3)
            .as_str()
            .unwrap()
            .contains("子代理等待保护")
    );
    assert_eq!(h3.mock.wait_steer_posts().len(), 1);

    // Whitelist pure predicate unit spot-check for bare/unprefixed forms.
    assert!(subagent_wait::is_subagent_wait_whitelisted("task_list"));
    assert!(subagent_wait::is_subagent_wait_whitelisted(
        "mcp__lighthouse-assistant__defer_handoff"
    ));
    assert!(!subagent_wait::is_subagent_wait_whitelisted(
        "mcp__other-lighthouse-assistant__defer_handoff"
    ));
}

fn parallel_until_of(h: &GovHome) -> f64 {
    load_state(&h.paths).unwrap().sessions[SID]
        .get_extra("subagent_parallel_until")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

#[test]
fn r8_09_parallel_grant_allows_revoke_blocks_and_forged_quote_rejected() {
    let h = GovHome::new("r8-09", json!({}));
    h.start_subagent("agent-1");

    let (_, p0, _) = h.main_bash_cycle("echo w0", "w0\n", false, true, now_ms());
    assert!(p0.stdout.contains("子代理等待保护"));

    let fake_args = json!({
        "session_id": SID,
        "goal_id": h.gid,
        "action": "grant",
        "allow_subagent_parallel": true,
        "minutes": 30,
        "source_quote": "老板批准子代理并行（伪造未说过的原话）",
    });
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", CONT_MCP_TOOL, &fake_args);
    let fake_out = tool_record_continuation_directive(&h.paths, &fake_args).unwrap();
    assert_eq!(fake_out["ok"], json!(false), "{fake_out}");
    assert!(parallel_until_of(&h) <= now_ms() as f64);
    let (_, p_fake, _) = h.main_bash_cycle("echo wf", "wf\n", false, true, now_ms() + 1000);
    assert!(p_fake.stdout.contains("子代理等待保护"));

    let quote = "老板明确批准：子代理运行期间主窗口可以继续并行干活";
    h.user_prompt(quote);
    let args = json!({
        "session_id": SID,
        "goal_id": h.gid,
        "action": "grant",
        "allow_subagent_parallel": true,
        "minutes": 30,
        "source_quote": quote,
    });
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", CONT_MCP_TOOL, &args);
    let grant_out = tool_record_continuation_directive(&h.paths, &args).unwrap();
    assert_eq!(grant_out["ok"], json!(true), "{grant_out}");
    assert_eq!(grant_out["status"], json!("subagent_parallel_active"));
    assert_eq!(grant_out["effective"], json!(true));
    assert!(parallel_until_of(&h) > now_ms() as f64);
    assert!(
        h.cont_state().is_none(),
        "special parallel grant must NOT write general continuation"
    );
    assert!(
        !h.running_ids().is_empty(),
        "subagent still running premise"
    );

    let steer_cnt_before = h.mock.wait_steer_posts().len();
    let (_, p_exempt, _) =
        h.main_bash_cycle("echo exempt", "exempt\n", false, true, now_ms() + 2000);
    h.assert_no_intervention(&p_exempt, steer_cnt_before);
    assert_eq!(h.running_ids(), vec!["agent-1".to_string()]);

    let rev_quote = "用户新指令：子代理并行授权取消";
    h.user_prompt(rev_quote);
    let rev_args = json!({
        "session_id": SID,
        "goal_id": h.gid,
        "action": "revoke",
        "allow_subagent_parallel": true,
        "source_quote": rev_quote,
    });
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", CONT_MCP_TOOL, &rev_args);
    let rev_out = tool_record_continuation_directive(&h.paths, &rev_args).unwrap();
    assert_eq!(rev_out["ok"], json!(true), "{rev_out}");
    assert_eq!(rev_out["status"], json!("subagent_parallel_revoked"));
    assert_eq!(parallel_until_of(&h), 0.0);
    let (_, p_rev, _) =
        h.main_bash_cycle("echo after_revoke", "ar\n", false, true, now_ms() + 30_000);
    assert!(
        p_rev.stdout.contains("子代理等待保护"),
        "revoke restores intervention: {}",
        p_rev.stdout
    );
}

#[test]
fn r8_09b_general_continuation_even_effective_does_not_exempt() {
    let h = GovHome::new("r8-09b", json!({}));
    h.start_subagent("agent-1");
    let quote = "一直推进直到任务完成或额度耗尽";
    h.user_prompt(quote);
    let args = h.grant_args(quote);
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", CONT_MCP_TOOL, &args);
    let out = tool_record_continuation_directive(&h.paths, &args).unwrap();
    assert_eq!(out["ok"], json!(true), "{out}");
    assert_eq!(out["effective"], json!(true));
    let (_, p, _) = h.main_bash_cycle("echo after_general_grant", "g\n", false, true, now_ms());
    assert!(
        p.stdout.contains("子代理等待保护"),
        "general continuation must NOT exempt wait guard"
    );
}

#[test]
fn r8_09c_parallel_quote_rules_and_impersonation_rejected() {
    let h = GovHome::new("r8-09c", json!({}));
    h.start_subagent("agent-1");

    let plain_quote = "现在继续推进任务。";
    h.user_prompt(plain_quote);
    let mut a1 = json!({
        "session_id": SID, "goal_id": h.gid, "action": "grant",
        "allow_subagent_parallel": true, "source_quote": plain_quote,
    });
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", CONT_MCP_TOOL, &a1);
    let o1 = tool_record_continuation_directive(&h.paths, &a1).unwrap();
    assert_eq!(o1["ok"], json!(false), "{o1}");
    let r1 = o1["rejected_reason"].as_str().unwrap_or("");
    assert!(r1.contains("子代理") || r1.contains("subagent"), "{r1}");
    let (_, p1, _) = h.main_bash_cycle("echo p1", "1\n", false, true, now_ms());
    assert!(p1.stdout.contains("子代理等待保护"));

    let m1 = "老板批准子代理并行第一件事";
    let m2 = "老板批准子代理并行第二件事";
    h.user_prompt(m1);
    h.user_prompt(m2);
    a1["source_quote"] = json!(format!("{m1}；{m2}"));
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", CONT_MCP_TOOL, &a1);
    let o2 = tool_record_continuation_directive(&h.paths, &a1).unwrap();
    assert_eq!(
        o2["ok"],
        json!(false),
        "cross-message spliced quote must reject"
    );
    assert!(parallel_until_of(&h) <= now_ms() as f64);

    let sub_quote = "老板批准子代理并行（子代理自己冒充调用）";
    h.user_prompt(sub_quote);
    let sub_args = json!({
        "session_id": SID, "goal_id": h.gid, "action": "grant",
        "allow_subagent_parallel": true, "source_quote": sub_quote,
    });
    thread::sleep(Duration::from_millis(15));
    h.tool_call("agent-1", CONT_MCP_TOOL, &sub_args);
    let o3 = tool_record_continuation_directive(&h.paths, &sub_args).unwrap();
    assert_eq!(o3["ok"], json!(false), "subagent impersonation must reject");
}

#[test]
fn r8_09d_subagent_impersonating_continuation_rejected() {
    let h = GovHome::new("r8-09d", json!({}));
    h.start_subagent("agent-1");
    let quote = "子代理冒充主会话登记持续指令";
    h.user_prompt(quote);
    let args = h.grant_args(quote);
    thread::sleep(Duration::from_millis(15));
    h.tool_call("agent-1", CONT_MCP_TOOL, &args);
    let out = tool_record_continuation_directive(&h.paths, &args).unwrap();
    assert_eq!(out["ok"], json!(false), "{out}");
    assert!(
        out["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("不是主会话")
    );
    assert!(h.cont_state().is_none());
}

#[test]
fn r8_06_stale_ended_marker_reconciled_and_main_post_not_intervened() {
    let h = GovHome::new("r8-06-stale", json!({}));
    let now = now_ms();
    let started = now - 3_600_000;
    let wdir = h.wire_path("agent-stale-1");
    std::fs::create_dir_all(wdir.parent().unwrap()).unwrap();
    let content = format!(
        "{}\n{}\n{}\n",
        json!({"type":"agent.turn.started","time":started}),
        json!({"type":"prompt.completed","reason":"completed","time":started + 60_000}),
        json!({"type":"turn.ended","reason":"completed","agentId":"agent-stale-1","time":started + 60_001}),
    );
    std::fs::write(&wdir, content).unwrap();
    let f = OpenOptions::new().write(true).open(&wdir).unwrap();
    let old_sys = SystemTime::now() - Duration::from_secs(3600);
    f.set_times(std::fs::FileTimes::new().set_modified(old_sys))
        .unwrap();
    drop(f);
    update_state(&h.paths, &UpdateOptions::default(), |s| {
        let sess = s.sessions.get_mut(SID).unwrap();
        sess.subagents.insert(
            "agent-stale-1".into(),
            json!({"started_at": started, "count": 1}),
        );
    })
    .unwrap();

    let st = load_state(&h.paths).unwrap();
    let generic = lh_core::running_subagents(&h.paths, SID, st.sessions.get(SID), now_ms());
    assert!(
        !generic.is_empty(),
        "premise: generic running_subagents includes stale marker"
    );

    let (_, post, _) = h.main_bash_cycle("git status", "clean\n", false, true, now_ms());
    assert_eq!(post.exit_code, 0);
    assert!(post.stdout.is_empty() && post.stderr.is_empty());
    assert_eq!(h.mock.wait_steer_posts().len(), 0);
    assert!(
        h.running_ids().is_empty(),
        "stale marker reconciled away via running_subagent_ids"
    );
    assert!(
        load_state(&h.paths).unwrap().sessions[SID]
            .subagents
            .is_empty()
    );
}

// ---------------------------------------------------------------------------
// Lifecycle chain, Stop behavior, provenance (R7 kept green), ghost-debt & 2.4 shared Pre
// ---------------------------------------------------------------------------

#[test]
fn r8_10_end_to_end_yield_stop_defer_switch_and_resume_chain() {
    let h = GovHome::new("r8-10", json!({}));
    h.start_subagent("agent-1");

    // 1. Main work tool Pre NOT blocked; Post intervenes with guidance.
    let (pre, post, _) = h.main_bash_cycle("echo main-work", "main-work\n", false, true, now_ms());
    assert_eq!(pre.exit_code, 0, "R8 Pre must not block main work");
    h.assert_steered_guidance(&["agent-1"], "Bash");
    assert!(
        updated_output_of(&post)
            .as_str()
            .unwrap()
            .contains("结束本回合")
    );

    // 2. Whitelisted TaskOutput Post is not intervened on.
    let tc_task = caller_fixture::unique_tool_call_id();
    h.wire_call("main", "TaskOutput", &json!({"task_id": "x"}), &tc_task);
    let steer_n = h.mock.wait_steer_posts().len();
    let p_task = h.raw_post(
        "TaskOutput",
        &json!({"task_id": "x"}),
        &tc_task,
        "still running",
        now_ms(),
    );
    h.assert_no_intervention(&p_task, steer_n);

    // 3. Main session defer_handoff via real Pre hook -> wire tool.call -> MCP call succeeds while sub runs.
    let defer_args = json!({"session_id": SID, "minutes": 5, "reason": "r8-e2e-defer"});
    let tc_defer = caller_fixture::unique_tool_call_id();
    assert_eq!(
        h.real_pre("defer_handoff", &defer_args, &tc_defer, false)
            .exit_code,
        0
    );
    h.append_wire(
        "main",
        &caller_fixture::wire_tool_call_record(
            "main",
            "defer_handoff",
            &defer_args,
            &tc_defer,
            now_ms(),
        ),
    );
    let defer_out = tool_defer_handoff(&h.paths, &defer_args)
        .expect("main defer_handoff succeeds with sub running");
    assert_eq!(defer_out["ok"], json!(true), "{defer_out}");
    assert_eq!(
        load_state(&h.paths).unwrap().sessions[SID].get_extra("skip_reason"),
        Some(&json!("r8-e2e-defer"))
    );

    // 4. request_window_switch while subagent running still refused.
    let sw_busy = h.switch_args("当前进度：子代理运行中测试交班拒绝\n下一步：等待子代理完成");
    let err_busy = h
        .switch_dry_run(&sw_busy)
        .expect_err("switch refused with subs running");
    assert!(
        err_busy
            .message()
            .contains("拒绝交班：本会话有子代理正在运行或刚刚活跃"),
        "{}",
        err_busy.message()
    );
    assert!(err_busy.message().contains("（agent-1）"));

    // 5. Main Stop yields exit 0 (with real Stop transcript_path), and subagent Stop also exit 0.
    let stop_main = run_hook(
        "stop",
        &json!({
            "hook_event_name": "Stop", "session_id": SID, "cwd": h.project_str,
            "transcript_path": h.wire_path("main").to_string_lossy(),
        }),
        &h.paths,
        now_ms(),
    );
    assert_eq!(stop_main.exit_code, 0);
    assert!(stop_main.stdout.is_empty() && stop_main.stderr.is_empty());
    let stop_sub = run_hook(
        "stop",
        &json!({
            "hook_event_name": "Stop", "session_id": SID, "cwd": h.project_str,
            "transcript_path": h.wire_path("agent-1").to_string_lossy(),
        }),
        &h.paths,
        now_ms(),
    );
    assert_eq!(stop_sub.exit_code, 0);
    assert!(stop_sub.stdout.is_empty() && stop_sub.stderr.is_empty());

    // 6. Subagent finishes -> markers reconciled -> main Post no longer intervenes -> switch dry_run ok.
    h.end_subagent("agent-1");
    let (_, post_after, _) = h.main_bash_cycle(
        "echo after_sub_done",
        "done\n",
        false,
        true,
        now_ms() + 30_000,
    );
    assert!(
        post_after.stdout.is_empty(),
        "main Post not intervened once subagent finished"
    );
    assert_eq!(h.running_ids(), Vec::<String>::new());

    let sw_ok = h.switch_args("当前进度：子代理已全部完成，主窗口恢复交班\n下一步：新窗口继续验证");
    let ok_out = h
        .switch_dry_run(&sw_ok)
        .expect("switch dry-run succeeds after subagent ends");
    assert_eq!(ok_out["ok"], json!(true));
    assert_eq!(ok_out["caller_agent"], json!("main"));
}

#[test]
fn r8_10b_defer_handoff_subagent_impersonation_still_rejected() {
    let h = GovHome::new("r8-10b", json!({}));
    h.start_subagent("agent-1");

    let main_defer = json!({"session_id": SID, "minutes": 5, "reason": "main-defer"});
    let tc_main = caller_fixture::unique_tool_call_id();
    assert_eq!(
        h.real_pre(DEFER_MCP_TOOL, &main_defer, &tc_main, false)
            .exit_code,
        0
    );
    h.append_wire(
        "main",
        &caller_fixture::wire_tool_call_record(
            "main",
            DEFER_MCP_TOOL,
            &main_defer,
            &tc_main,
            now_ms(),
        ),
    );
    tool_defer_handoff(&h.paths, &main_defer).expect("main defer ok");

    let sub_defer =
        json!({"session_id": SID, "minutes": 30, "reason": "subagent-impersonate-defer"});
    let tc_sub = caller_fixture::unique_tool_call_id();
    assert_eq!(
        h.real_pre(DEFER_MCP_TOOL, &sub_defer, &tc_sub, false)
            .exit_code,
        0
    );
    h.append_wire(
        "agent-1",
        &caller_fixture::wire_tool_call_record(
            "agent-1",
            DEFER_MCP_TOOL,
            &sub_defer,
            &tc_sub,
            now_ms(),
        ),
    );
    let err = tool_defer_handoff(&h.paths, &sub_defer)
        .expect_err("subagent impersonating defer rejected");
    assert!(err.message().contains("不是主会话"), "{}", err.message());
    assert_eq!(
        load_state(&h.paths).unwrap().sessions[SID].get_extra("skip_reason"),
        Some(&json!("main-defer"))
    );
}

#[test]
fn r8_g1_defer_minutes_match_and_atomic_consumption() {
    let h = GovHome::new("r8-g1-defer", json!({}));
    h.start_subagent("agent-1");

    let m5 = json!({"session_id": SID, "minutes": 5, "reason": "main-defer-r5"});
    let m30 = json!({"session_id": SID, "minutes": 30, "reason": "main-defer-r5"});
    let hm = GovHome::new("r8-g1-defer-minmismatch", json!({}));
    hm.start_subagent("agent-1");
    hm.tool_call("main", "defer_handoff", &m5);
    assert!(tool_defer_handoff(&hm.paths, &m30).is_err());

    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", "defer_handoff", &m5);
    let first = tool_defer_handoff(&h.paths, &m5).expect("first fresh defer succeeds");
    assert_eq!(first["ok"], json!(true));
    assert_eq!(first["minutes"], json!(5));
    assert!(
        tool_defer_handoff(&h.paths, &m5).is_err(),
        "replay without new tool.call fails"
    );
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", "defer_handoff", &m5);
    assert!(tool_defer_handoff(&h.paths, &m5).is_ok());

    let w0 = json!({"session_id": SID, "minutes": 0, "reason": "norm-min"});
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", "defer_handoff", &w0);
    let c_def = json!({"session_id": SID, "reason": "norm-min"});
    assert_eq!(
        tool_defer_handoff(&h.paths, &c_def).unwrap()["minutes"],
        json!(60)
    );

    let w2000 = json!({"session_id": SID, "minutes": 2000, "reason": "norm-clamp"});
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", "defer_handoff", &w2000);
    let c1440 = json!({"session_id": SID, "minutes": 1440, "reason": "norm-clamp"});
    assert_eq!(
        tool_defer_handoff(&h.paths, &c1440).unwrap()["minutes"],
        json!(1440)
    );
}

#[test]
fn r8_g1_stale_main_proof_replay_rejected_and_concurrent_once() {
    let h = GovHome::new("r8-g1-stale", json!({}));
    h.start_subagent("agent-1");
    let quote = "老板批准子代理并行旧证明重放测试";
    h.user_prompt(quote);
    let ga = h.grant_args(quote);
    let t_old = now_ms() - 2_000;
    h.append_wire("main", &json!({
        "type": "context.append_loop_event", "agentId": "main", "time": t_old,
        "event": {"type": "tool.call", "uuid": "stale-main-call-uuid-1", "toolCallId": "stale-tc-1",
                  "name": "record_continuation_directive", "args": ga}
    }));
    let out = tool_record_continuation_directive(&h.paths, &ga).unwrap();
    assert_eq!(out["ok"], json!(false));
    assert!(h.cont_state().is_none());

    let h2 = GovHome::new("r8-g1-race", json!({}));
    let d_args = json!({"session_id": SID, "minutes": 9, "reason": "race-once-g1"});
    h2.tool_call("main", "defer_handoff", &d_args);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let p = h2.paths.clone();
        let a = d_args.clone();
        let b = barrier.clone();
        handles.push(thread::spawn(move || {
            b.wait();
            tool_defer_handoff(&p, &a).is_ok()
        }));
    }
    let ok_count = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|v| *v)
        .count();
    assert_eq!(ok_count, 1);
}

#[test]
fn r8_g1_continuation_scope_and_parallel_flag_must_match() {
    let h = GovHome::new("r8-g1-scope", json!({}));
    h.start_subagent("agent-1");
    let quote = "老板批准子代理并行参数匹配测试原话";
    h.user_prompt(quote);

    let mut base = h.grant_args(quote);
    base["scope"] = json!(["toolchain"]);
    h.tool_call("main", CONT_MCP_TOOL, &base);
    let mut other_scope = base.clone();
    other_scope["scope"] = json!(["toolchain", "production"]);
    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", CONT_MCP_TOOL, &base);
    let o_scope = tool_record_continuation_directive(&h.paths, &other_scope).unwrap();
    assert_eq!(o_scope["ok"], json!(false));
    assert!(
        o_scope["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("无法从会话记录确认")
    );

    thread::sleep(Duration::from_millis(15));
    h.tool_call("main", CONT_MCP_TOOL, &base);
    let sp_args = json!({
        "session_id": SID, "goal_id": h.gid, "action": "grant",
        "allow_subagent_parallel": true, "source_quote": quote,
    });
    assert_eq!(
        tool_record_continuation_directive(&h.paths, &sp_args).unwrap()["ok"],
        json!(false)
    );
}

#[test]
fn r8_g4_no_pre_wait_block_no_ghost_scope_debt_and_shared_deny_strict_still_block() {
    use lh_core::governance::scope_state::{ScopeState, read_scope, write_scope};

    let h = GovHome::new("r8-g4-ghost", json!({"write_scope_enforce": "advisory"}));
    update_state(&h.paths, &UpdateOptions::default(), |s| {
        let sess = s.sessions.get_mut(SID).unwrap();
        write_scope(
            sess,
            &ScopeState {
                paths: vec!["src/".into()],
                ..Default::default()
            },
        );
    })
    .unwrap();
    h.start_subagent("agent-1");

    // Non-write main tools never trigger any out_of_scope/unbatched_write entries.
    let (_, p_read, _) = h.main_bash_cycle("git status", "status\n", false, true, now_ms());
    assert!(p_read.stdout.contains("子代理等待保护"));
    let tc_read = caller_fixture::unique_tool_call_id();
    let r_in = json!({"path": "outside.txt"});
    assert_eq!(h.real_pre("Read", &r_in, &tc_read, false).exit_code, 0);
    h.wire_call("main", "Read", &r_in, &tc_read);
    let o_read = h.raw_post("Read", &r_in, &tc_read, "body", now_ms() + 20_000);
    assert_eq!(o_read.exit_code, 0);
    assert!(!h.steer_sidecar_dir().join("nonexistent").exists());

    // Out-of-scope Write in advisory mode: Pre exit 0 (NOT wait-blocked) -> advisory 2.4 records for
    // a tool that WILL execute; verify it was NOT Pre exit 2 blocked by wait guard.
    let w_in = json!({"file_path": "out/x.txt", "content": "x"});
    let tc_w = caller_fixture::unique_tool_call_id();
    let pw = h.real_pre("Write", &w_in, &tc_w, false);
    assert_eq!(
        pw.exit_code, 0,
        "advisory Write Pre exit 0, never wait-guard exit 2"
    );

    // Subagent's own Pre on Write also exit 0 under advisory (no wait guard Pre block).
    let sub_w = json!({"file_path": "out/sub.txt", "content": "s"});
    let tc_sw = caller_fixture::unique_tool_call_id();
    assert_eq!(h.real_pre("Write", &sub_w, &tc_sw, false).exit_code, 0);

    // Check non-write Read/Bash git status produced zero oos/unbatched violations beyond Write advisory:
    let st = load_state(&h.paths).unwrap();
    let sc = read_scope(&st.sessions[SID]).unwrap();
    assert!(
        !sc.violations
            .iter()
            .any(|v| v.detail.contains("outside.txt")),
        "Read never produces write scope violation"
    );
    assert!(
        sc.violations
            .iter()
            .all(|v| !v.detail.contains("git status")),
        "git status never produces write scope violation"
    );

    // deny_actions and strict scope Pre still exit 2 for BOTH main and subagent markers.
    for command in ["git push", "npm publish"] {
        let o_main = h.main_pre("Bash", json!({"command": command}));
        assert_eq!(
            o_main.exit_code, 2,
            "{command} denied at Pre regardless of subagent running"
        );
        assert!(!o_main.stderr.contains("子代理等待保护"));
    }
    let h_strict = GovHome::new("r8-g4-strict", json!({"write_scope_enforce": "strict"}));
    update_state(&h_strict.paths, &UpdateOptions::default(), |s| {
        let sess = s.sessions.get_mut(SID).unwrap();
        write_scope(
            sess,
            &ScopeState {
                paths: vec!["src/".into()],
                ..Default::default()
            },
        );
    })
    .unwrap();
    h_strict.start_subagent("agent-1");
    let oos_pre = h_strict.main_pre(
        "Write",
        json!({"file_path": "outside_strict.txt", "content": "x"}),
    );
    assert_eq!(
        oos_pre.exit_code, 2,
        "strict out-of-scope Write Pre still exit 2"
    );
    assert!(
        oos_pre.stderr.contains("strict")
            || oos_pre.stderr.contains("写集")
            || !oos_pre.stderr.is_empty()
    );
}

#[test]
fn r8_g4b_deny_actions_hard_block_leaves_only_resolved_violation_not_ghost() {
    use lh_core::governance::scope_state::read_scope;
    let h = GovHome::new("r8-g4b", json!({}));
    h.start_subagent("agent-1");
    let og = h.main_pre("Bash", json!({"command": "git push"}));
    assert_eq!(og.exit_code, 2);
    let st = load_state(&h.paths).unwrap();
    let sc = read_scope(&st.sessions[SID]).unwrap();
    assert!(
        sc.violations
            .iter()
            .filter(|v| !v.resolved)
            .all(|v| v.kind != "out_of_scope" && v.kind != "unbatched_write")
    );
    assert!(
        !sc.violations
            .iter()
            .any(|v| !v.resolved && v.kind.starts_with("deny_action:"))
    );
}

#[test]
fn r8_g5_ups_and_stale_ups_subagent_messages_keep_r5_contract() {
    let h_sub = GovHome::new("r8-g5-sub", json!({"threshold": 0.5}));
    h_sub.start_subagent("agent-1");
    h_sub.append_wire(
        "main",
        &json!({"type": "token_counting.measured", "tokens": 80000, "time": now_ms()}),
    );
    let o_sub = run_hook(
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": h_sub.project_str, "prompt": "继续推进"}),
        &h_sub.paths,
        now_ms(),
    );
    assert_eq!(o_sub.exit_code, 0);
    for tok in ["子代理", "结束本回合", "TaskOutput", "defer_handoff"] {
        assert!(
            o_sub.stdout.contains(tok),
            "UPS with subagent missing {tok}: {}",
            o_sub.stdout
        );
    }
    for bad in ["【必须换窗", "get_relay_context", "request_window_switch"] {
        assert!(
            !o_sub.stdout.contains(bad),
            "UPS with subagent must NOT contain {bad}"
        );
    }

    let h_no = GovHome::new("r8-g5-none", json!({"threshold": 0.5}));
    h_no.append_wire(
        "main",
        &json!({"type": "token_counting.measured", "tokens": 80000, "time": now_ms()}),
    );
    let o_no = run_hook(
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": h_no.project_str, "prompt": "继续推进"}),
        &h_no.paths,
        now_ms(),
    );
    assert_eq!(o_no.exit_code, 0);
    assert!(o_no.stdout.contains("【必须换窗") && o_no.stdout.contains("request_window_switch"));

    // Stale UPS with subagent running -> stale message without switch tools; main Stop at stale_block age still skips when subs running.
    let now = now_ms();
    let h = GovHome::new(
        "r8-g5-stale-sub",
        json!({"threshold": 0.99, "stale_remind_ms": 600_000, "stale_block_ms": 1_800_000}),
    );
    h.start_subagent("agent-1");
    std::fs::write(
        &h.main_wire,
        format!(
            "{}\n{}\n{}\n",
            json!({"type":"llm.request","modelAlias":"test/model"}),
            json!({"type":"token_counting.measured","tokens":50000,"time":now - 1_900_000}),
            json!({"type":"turn.ended","agentId":"main","reason":"completed","time":now}),
        ),
    )
    .unwrap();
    let os = run_hook(
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": h.project_str, "prompt": "继续推进"}),
        &h.paths,
        now,
    );
    assert_eq!(os.exit_code, 0);
    assert!(os.stdout.contains("测量已过期") && os.stdout.contains("结束本回合"));
    for bad in [
        "超阈值",
        "【必须换窗",
        "request_window_switch",
        "get_relay_context",
    ] {
        assert!(!os.stdout.contains(bad), "stale UPS must NOT contain {bad}");
    }
    let stop = run_hook(
        "stop",
        &json!({
            "hook_event_name": "Stop", "session_id": SID, "cwd": h.project_str,
            "transcript_path": h.wire_path("main").to_string_lossy(),
        }),
        &h.paths,
        now,
    );
    assert_eq!(
        stop.exit_code, 0,
        "main Stop exits 0 while subagent running even past stale_block_ms"
    );
}

#[test]
fn r8_11_post_stdout_single_json_via_real_hook_process() {
    let h = GovHome::new("r8-11", json!({"threshold": 0.5}));
    h.start_subagent("agent-1");
    let full = format!("{}\nPROC-ENDMARK", "Z".repeat(8000));
    let tcid = caller_fixture::unique_tool_call_id();
    let input = json!({"command": "echo proc-stdout-check"});
    let payload = caller_fixture::real_post_payload(
        SID,
        &h.project_str,
        "Bash",
        &input,
        &tcid,
        &caller_fixture::host_tool_output_prefix(&full),
    );
    // Pre hook through real child process first (real 7-8 key stdin, wire lacks tcid).
    let pre_payload = caller_fixture::real_pre_payload(SID, &h.project_str, "Bash", &input, &tcid);
    let pre_out = run_child_hook("pre-tool-use", &pre_payload, &h.home, &[]);
    assert_eq!(pre_out.0, 0);
    assert!(
        pre_out.1.trim().is_empty(),
        "Pre process stdout empty: {}",
        pre_out.1
    );
    assert!(!h.wire_contains(&tcid));

    h.wire_call("main", "Bash", &input, &tcid);
    let log_dir = h
        .home
        .join("sessions/wd_test")
        .join(SID)
        .join("agents/main/tasks/bash-p0c12345");
    std::fs::create_dir_all(&log_dir).unwrap();
    std::fs::write(log_dir.join("output.log"), &full).unwrap();

    let envs = [("LIGHTHOUSE_NO_CLIPBOARD", "1")];
    let (code, stdout, stderr) = run_child_hook("post-tool-use", &payload, &h.home, &envs);
    assert_eq!(code, 0, "child process exit 0, stderr={stderr}");
    assert!(
        stderr.is_empty(),
        "child process stderr must be empty: {stderr}"
    );
    let parsed: Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "child stdout must be single valid JSON, err={e}, raw_len={}",
            stdout.len()
        )
    });
    let u = parsed["hookSpecificOutput"]["updatedToolOutput"]
        .as_str()
        .unwrap_or("");
    assert!(
        u.starts_with(&full),
        "process-level updatedToolOutput preserves full 8000+ chars incl PROC-ENDMARK"
    );
    assert!(u.contains("PROC-ENDMARK") && u.contains("子代理等待保护"));
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        1,
        "exactly one main-loop steer POST delivered over real HTTP"
    );

    // Subagent Post through real child process -> exit 0, empty stdout, no steer added.
    let sub_tc = caller_fixture::unique_tool_call_id();
    let sub_in = json!({"command": "echo sub-proc"});
    let sub_pre = caller_fixture::real_pre_payload(SID, &h.project_str, "Bash", &sub_in, &sub_tc);
    assert_eq!(run_child_hook("pre-tool-use", &sub_pre, &h.home, &[]).0, 0);
    h.append_wire(
        "agent-1",
        &caller_fixture::wire_tool_call_record("agent-1", "Bash", &sub_in, &sub_tc, now_ms()),
    );
    let sub_payload = caller_fixture::real_post_payload(
        SID,
        &h.project_str,
        "Bash",
        &sub_in,
        &sub_tc,
        "sub-proc\n",
    );
    let (sc, sout, serr) = run_child_hook("post-tool-use", &sub_payload, &h.home, &envs);
    assert_eq!(sc, 0);
    assert!(
        sout.is_empty() && serr.is_empty(),
        "subagent Post process completely silent: out={sout} err={serr}"
    );
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        1,
        "subagent Post triggers no extra steer POST"
    );
}

fn run_child_hook(
    channel: &str,
    payload: &Value,
    home: &std::path::Path,
    extra_env: &[(&str, &str)],
) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_hook-harness");
    let mut cmd = Command::new(bin);
    cmd.arg(channel)
        .env("KIMI_CODE_HOME", home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .env_remove("LIGHTHOUSE_HOOK_FORCE_PANIC")
        .env_remove("LIGHTHOUSE_HOOK_TIMEOUT_SECS")
        .env_remove("LIGHTHOUSE_READ_ONLY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn hook-harness");
    if let Some(mut sin) = child.stdin.take() {
        let _ = sin.write_all(payload.to_string().as_bytes());
        let _ = sin.flush();
    }
    let out = child.wait_with_output().expect("wait hook-harness");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn r8_12_steer_sidecar_lock_and_precheck_rollback_unit() {
    use lh_hook::l15_http::L15Transport;
    use lh_hook::l15_http::TransportResult;

    struct FlakyTransport {
        fail_post: AtomicBool,
        fail_get: AtomicBool,
        posts: AtomicU64,
        gets: AtomicU64,
    }
    impl L15Transport for FlakyTransport {
        fn get(&self, _p: &str, _t: u64) -> TransportResult {
            self.gets.fetch_add(1, Ordering::SeqCst);
            if self.fail_get.load(Ordering::SeqCst) {
                return TransportResult::Failed("mock get fail".into());
            }
            TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
            }
        }
        fn post_json(&self, _p: &str, body: &Value, _t: u64) -> TransportResult {
            self.posts.fetch_add(1, Ordering::SeqCst);
            assert_eq!(
                body["agent_id"],
                json!("main"),
                "unit transport steer always targets main"
            );
            if self.fail_post.load(Ordering::SeqCst) {
                return TransportResult::Ok {
                    status: 500,
                    json: Some(json!({"code": 500})),
                };
            }
            TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 0})),
            }
        }
    }

    let h = GovHome::new("r8-12-unit", json!({}));
    let t0 = now_ms();
    let tr = FlakyTransport {
        fail_post: AtomicBool::new(false),
        fail_get: AtomicBool::new(false),
        posts: AtomicU64::new(0),
        gets: AtomicU64::new(0),
    };

    // Precheck failure rolls back claim -> immediate retry after recovery succeeds (no 12s penalty).
    tr.fail_get.store(true, Ordering::SeqCst);
    assert_eq!(
        subagent_wait::run_wait_steer_with_transport(&h.paths, SID, t0, "guide-1", &tr),
        subagent_wait::WaitSteerOutcome::SkippedPrecheck
    );
    assert_eq!(tr.posts.load(Ordering::SeqCst), 0);
    tr.fail_get.store(false, Ordering::SeqCst);
    assert_eq!(
        subagent_wait::run_wait_steer_with_transport(&h.paths, SID, t0 + 100, "guide-1", &tr),
        subagent_wait::WaitSteerOutcome::SentOk
    );
    // Throttled within 12s (even same text).
    assert_eq!(
        subagent_wait::run_wait_steer_with_transport(&h.paths, SID, t0 + 5_000, "guide-1", &tr),
        subagent_wait::WaitSteerOutcome::SkippedThrottled
    );
    assert_eq!(tr.posts.load(Ordering::SeqCst), 1);
    // POST 500 failure rolls back claim -> next attempt after backoff can send immediately.
    tr.fail_post.store(true, Ordering::SeqCst);
    assert_eq!(
        subagent_wait::run_wait_steer_with_transport(&h.paths, SID, t0 + 13_000, "guide-2", &tr),
        subagent_wait::WaitSteerOutcome::Failed(500)
    );
    tr.fail_post.store(false, Ordering::SeqCst);
    assert_eq!(
        subagent_wait::run_wait_steer_with_transport(&h.paths, SID, t0 + 13_200, "guide-3", &tr),
        subagent_wait::WaitSteerOutcome::SentOk
    );
    assert_eq!(tr.posts.load(Ordering::SeqCst), 3);
}

// ---------------------------------------------------------------------------
// R9 F14 / E.1 / E.2 / E.3 regression tests
// ---------------------------------------------------------------------------

fn r9_set_log_mtime(path: &std::path::Path, mtime_ms: i64) {
    let t = UNIX_EPOCH + Duration::from_millis(mtime_ms.max(0) as u64);
    let f = OpenOptions::new().write(true).open(path).unwrap();
    f.set_times(std::fs::FileTimes::new().set_modified(t))
        .unwrap();
}

fn r9_write_main_log(h: &GovHome, name: &str, bytes: &[u8], mtime_ms: i64) -> PathBuf {
    let p = h
        .home
        .join("sessions/wd_test")
        .join(SID)
        .join("agents/main/tasks")
        .join(name)
        .join("output.log");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, bytes).unwrap();
    r9_set_log_mtime(&p, mtime_ms);
    p
}

#[test]
fn r9_f14_01_newest_over_256kb_never_falls_back_to_old_matching_log() {
    let h = GovHome::new("r9-f14-1", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let pfx = "0123456789abcdef".repeat(125);
    assert_eq!(pfx.len(), 2000);
    let old_text = format!("{pfx}OLD_STALE_TAIL_MARKER_AAA\n");
    let tail_bbb = "CURRENT_REAL_TAIL_MARKER_BBB\n";
    let cur_text = format!(
        "{pfx}{}{}",
        "X".repeat(260_000 - 2000 - tail_bbb.len()),
        tail_bbb
    );
    assert_eq!(cur_text.len(), 260_000);
    r9_write_main_log(&h, "bash-old0001", old_text.as_bytes(), now - 60_000);
    r9_write_main_log(&h, "bash-curr0002", cur_text.as_bytes(), now - 1_000);
    let tcid = caller_fixture::unique_tool_call_id();
    let input = json!({"command": "emit-f14-current"});
    h.wire_call("main", "Bash", &input, &tcid);
    let out = h.raw_post("Bash", &input, &tcid, &pfx, now);
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.trim().is_empty(),
        "newest 260KB rejected must NOT splice old log: {}",
        out.stdout.len()
    );
    assert!(!out.stdout.contains("OLD_STALE_TAIL_MARKER_AAA"));
    assert_eq!(h.mock.wait_steer_posts().len(), 1);
}

#[test]
fn r9_f14_02_newest_non_utf8_never_falls_back_to_old_utf8_log() {
    let h = GovHome::new("r9-f14-2", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let pfx = "P".repeat(2000);
    let mut bad_bytes = pfx.as_bytes().to_vec();
    bad_bytes.extend_from_slice(b"\xff\xfeINVALID_UTF8_TAIL_CURRENT\n");
    r9_write_main_log(
        &h,
        "bash-oldutf8",
        format!("{pfx}OLD_UTF8_TAIL_AAA").as_bytes(),
        now - 60_000,
    );
    r9_write_main_log(&h, "bash-newbad", &bad_bytes, now - 1_000);
    let tcid = caller_fixture::unique_tool_call_id();
    let input = json!({"command": "emit-non-utf8"});
    h.wire_call("main", "Bash", &input, &tcid);
    let out = h.raw_post("Bash", &input, &tcid, &pfx, now);
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.trim().is_empty(),
        "newest non-UTF-8 must not fall back to old UTF-8 log"
    );
}

#[test]
fn r9_f14_03_same_mtime_distinct_bytes_group_rejected() {
    let h = GovHome::new("r9-f14-3", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let pfx = "Q".repeat(2000);
    let m = now - 1_000;
    r9_write_main_log(
        &h,
        "bash-same-a",
        format!("{pfx}TAIL_GROUP_A").as_bytes(),
        m,
    );
    r9_write_main_log(
        &h,
        "bash-same-b",
        format!("{pfx}TAIL_GROUP_B").as_bytes(),
        m,
    );
    let tcid = caller_fixture::unique_tool_call_id();
    let input = json!({"command": "emit-group-ambig"});
    h.wire_call("main", "Bash", &input, &tcid);
    let out = h.raw_post("Bash", &input, &tcid, &pfx, now);
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.trim().is_empty(),
        "same-mtime distinct byte contents must not splice"
    );
}

#[test]
fn r9_f14_04_valid_12k_newest_wins_over_old_same_prefix() {
    let h = GovHome::new("r9-f14-4", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let pfx = "R".repeat(2000);
    let cur_body = format!(
        "{pfx}{}CURRENT_12K_REAL_TAIL_ZZZ",
        "y".repeat(12_000 - 2000 - 22)
    );
    assert!(cur_body.ends_with("CURRENT_12K_REAL_TAIL_ZZZ"));
    r9_write_main_log(
        &h,
        "bash-old60s",
        format!("{pfx}OLD_60S_TAIL_MARKER_QQQ").as_bytes(),
        now - 60_000,
    );
    r9_write_main_log(&h, "bash-new12k", cur_body.as_bytes(), now - 1_000);
    let tcid = caller_fixture::unique_tool_call_id();
    let input = json!({"command": "emit-12k-current"});
    h.wire_call("main", "Bash", &input, &tcid);
    let out = h.raw_post("Bash", &input, &tcid, &pfx, now);
    let u = updated_output_of(&out);
    let s = u.as_str().expect("string updatedToolOutput");
    assert!(
        s.starts_with(&cur_body),
        "updatedToolOutput must start with full current 12k text"
    );
    assert!(s.contains("CURRENT_12K_REAL_TAIL_ZZZ"));
    assert!(!s.contains("OLD_60S_TAIL_MARKER_QQQ"));
    assert!(s.contains("灯塔子代理等待保护"));
}

#[test]
fn r9_f14_05_newest_mtime_outside_120s_window_rejected() {
    let h = GovHome::new("r9-f14-5", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let pfx = "S".repeat(2000);
    let body = format!("{pfx}STALE_300S_TAIL");
    r9_write_main_log(&h, "bash-old300s", body.as_bytes(), now - 300_000);
    let tcid = caller_fixture::unique_tool_call_id();
    let input = json!({"command": "emit-old-300s"});
    h.wire_call("main", "Bash", &input, &tcid);
    let out = h.raw_post("Bash", &input, &tcid, &pfx, now);
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.trim().is_empty(),
        "newest output.log older than 120s must not splice"
    );
}

#[test]
fn r9_e1_handle_stdin_read_lone_surrogate_repair_and_pair_preserved() {
    let bs = char::from(92u8);
    // A. Lone high surrogate escape in tool_output no longer drops whole payload/session_id.
    let h = GovHome::new("r9-e1-a", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let tcid = caller_fixture::unique_tool_call_id();
    let input = json!({"pattern": "lone-surrogate"});
    h.wire_call("main", "Grep", &input, &tcid);
    let mut payload = caller_fixture::real_post_payload(
        SID,
        &h.project_str,
        "Grep",
        &input,
        &tcid,
        "PTO_TOKEN_9Q",
    );
    payload["session_title"] = json!("t");
    let raw_json_exact = serde_json::to_string(&payload).unwrap().replace(
        "\"PTO_TOKEN_9Q\"",
        &format!("\"abc{bs}ud83ddef-surrogate-slice\""),
    );
    assert!(
        raw_json_exact.contains(&format!("{bs}ud83d")),
        "raw JSON contains literal lone surrogate escape"
    );
    std::fs::write(
        h.home.join("server").join("instances").join("swg.json"),
        json!({
            "host": "127.0.0.1", "port": h.mock.port, "heartbeat_at": now,
            "pid": 987654, "server_id": "swg-mock",
        })
        .to_string(),
    )
    .unwrap();
    let out_a = lh_hook::handle_stdin_read(
        "post-tool-use",
        lh_hook::StdinRead {
            bytes: raw_json_exact.into_bytes(),
            timed_out: false,
        },
        &h.paths,
        now,
    );
    assert_eq!(out_a.exit_code, 0);
    let log_a = std::fs::read_to_string(&h.paths.log_file).unwrap_or_default();
    assert!(
        !log_a.contains("guard: missing session_id"),
        "lone surrogate repair must preserve session_id; log={log_a}"
    );
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        1,
        "main Post wait intervention (steer) must run despite lone surrogate in tool_output"
    );

    // B. Escaped surrogate pair stays intact emoji in updatedToolOutput when repair path runs.
    let h2 = GovHome::new("r9-e1-b", json!({}));
    h2.start_subagent("agent-1");
    let now2 = now_ms();
    let tcid2 = caller_fixture::unique_tool_call_id();
    let input2 = json!({"command": "emit-emoji"});
    let full2 = format!("abc\u{1F600}def{}", "z".repeat(3000)) + "EMOJI_FULL_TAIL_OK";
    h2.wire_call("main", "Bash", &input2, &tcid2);
    h2.append_wire(
        "main",
        &caller_fixture::wire_tool_result_record("main", &tcid2, json!(full2), now2),
    );
    let pto2 = caller_fixture::host_tool_output_prefix(&full2);
    let mut base2 = caller_fixture::real_post_payload(
        SID,
        &h2.project_str,
        "Bash",
        &input2,
        &tcid2,
        "PTO_TOKEN_9Q",
    );
    base2["session_title"] = json!("TITLE_TOKEN_9Q");
    let pto_quoted = serde_json::to_string(&pto2).unwrap();
    let pto_inner =
        pto_quoted[1..pto_quoted.len() - 1].replace('\u{1F600}', &format!("{bs}ud83d{bs}ude00"));
    let raw2_clean = serde_json::to_string(&base2)
        .unwrap()
        .replace("TITLE_TOKEN_9Q", &format!("title{bs}udc00tail"))
        .replace("\"PTO_TOKEN_9Q\"", &format!("\"{pto_inner}\""));
    std::fs::write(
        h2.home.join("server").join("instances").join("swg.json"),
        json!({
            "host": "127.0.0.1", "port": h2.mock.port, "heartbeat_at": now2,
            "pid": 987654, "server_id": "swg-mock",
        })
        .to_string(),
    )
    .unwrap();
    let out_b = lh_hook::handle_stdin_read(
        "post-tool-use",
        lh_hook::StdinRead {
            bytes: raw2_clean.into_bytes(),
            timed_out: false,
        },
        &h2.paths,
        now2,
    );
    let ub = updated_output_of(&out_b);
    let ub_str = ub.as_str().expect("string updatedToolOutput");
    assert!(
        ub_str.starts_with(&full2),
        "updatedToolOutput starts with exact full wire text including emoji"
    );
    assert!(ub_str.contains("EMOJI_FULL_TAIL_OK"));
    let log_b = std::fs::read_to_string(&h2.paths.log_file).unwrap_or_default();
    assert!(
        !log_b.contains("guard: missing session_id"),
        "repair path parsed session_id"
    );
}

#[test]
fn r9_e2_sidecar_stale_lock_over_30s_cleaned_and_fresh_lock_respected() {
    let h = GovHome::new("r9-e2", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let tc1 = caller_fixture::unique_tool_call_id();
    let input = json!({"pattern": "x"});
    h.wire_call("main", "Grep", &input, &tc1);
    let out1 = h.raw_post("Grep", &input, &tc1, "out1", now);
    assert_eq!(out1.exit_code, 0);
    assert_eq!(h.mock.wait_steer_posts().len(), 1);

    let dir = h.paths.state_dir.join("subagent_wait_steer");
    let sidecar_json = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .expect("sidecar json exists");
    let stem = sidecar_json
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let lock_path = dir.join(format!("{stem}.lock"));

    // 1. Stale lock (>30s mtime) removed and steer proceeds after 12s window.
    std::fs::write(&lock_path, b"stale-lock").unwrap();
    let old_t = SystemTime::now() - Duration::from_secs(120);
    OpenOptions::new()
        .write(true)
        .open(&lock_path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(old_t))
        .unwrap();
    let tc2 = caller_fixture::unique_tool_call_id();
    h.wire_call("main", "Grep", &input, &tc2);
    let out2 = h.raw_post("Grep", &input, &tc2, "out2", now + 20_000);
    assert_eq!(out2.exit_code, 0);
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        2,
        "stale lock removed -> steer sent"
    );
    assert!(
        !lock_path.exists(),
        "stale lock cleaned and new guard lock released on drop"
    );

    // 2. Fresh lock (mtime now) is never deleted -> throttled, no extra steer, lock intact.
    std::fs::write(&lock_path, b"fresh-lock").unwrap();
    let tc3 = caller_fixture::unique_tool_call_id();
    h.wire_call("main", "Grep", &input, &tc3);
    let out3 = h.raw_post("Grep", &input, &tc3, "out3", now + 40_000);
    assert_eq!(out3.exit_code, 0);
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        2,
        "fresh held lock -> throttled"
    );
    assert_eq!(
        std::fs::read(&lock_path).unwrap(),
        b"fresh-lock",
        "fresh lock never deleted by contender"
    );
}

#[test]
fn r9_e3_whitelist_record_co_sco_8hex_shape_matrix_and_post_effect() {
    for ok_name in [
        "mcp__lighthouse-assistant__record_co_-20324490",
        "record_co_-20324490",
        "mcp__plugin-lighthouse_lighthouse-assistant__record_sco_1a2b3c4d",
        "record_co_1A2B3C4D",
        "mcp__lighthouse-assistant__record_continuation_directive",
        "mcp__lighthouse-assistant__record_scope_evidence",
    ] {
        assert!(
            subagent_wait::is_subagent_wait_whitelisted(ok_name),
            "{ok_name} must be whitelisted"
        );
    }
    for bad_name in [
        "mcp__lighthouse-assistant__record_co_evil",
        "record_co_123",
        "record_sco_zzzzzzzz",
        "mcp__lighthouse-assistant__record_co_123456789",
        "mcp__evil__record_co_-20324490",
    ] {
        assert!(
            !subagent_wait::is_subagent_wait_whitelisted(bad_name),
            "{bad_name} must NOT be whitelisted"
        );
    }

    // Post effect: bad shape main non-Bash -> steer sent; good 8-hex shape main -> zero steer.
    let h = GovHome::new("r9-e3", json!({}));
    h.start_subagent("agent-1");
    let now = now_ms();
    let bad_tool = "mcp__lighthouse-assistant__record_co_evil";
    let tc_bad = caller_fixture::unique_tool_call_id();
    h.wire_call("main", bad_tool, &json!({}), &tc_bad);
    let out_bad = h.raw_post(bad_tool, &json!({}), &tc_bad, "ok", now);
    assert_eq!(out_bad.exit_code, 0);
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        1,
        "record_co_evil not whitelisted -> steer sent"
    );

    let good_tool = "mcp__lighthouse-assistant__record_co_-20324490";
    let tc_good = caller_fixture::unique_tool_call_id();
    h.wire_call("main", good_tool, &json!({}), &tc_good);
    let out_good = h.raw_post(good_tool, &json!({}), &tc_good, "ok", now + 20_000);
    assert_eq!(out_good.exit_code, 0);
    assert!(out_good.stdout.is_empty());
    assert_eq!(
        h.mock.wait_steer_posts().len(),
        1,
        "8-hex record_co_ whitelisted -> no extra steer"
    );
}
