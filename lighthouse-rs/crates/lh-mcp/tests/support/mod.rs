#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use lh_core::state::empty_alerts_map;
use lh_core::{Paths, load_state};
use serde_json::{Value, json};

pub const MCP_BIN: &str = env!("CARGO_BIN_EXE_lighthouse-mcp");
pub const SWITCH_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";
pub const DEFER_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff";
pub const ADOPT_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__adopt_handoff";

pub const SELFTEST_ARCHIVE: &str = "# 测试项目档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill（测试用）\n- MCP: test-mcp（测试用）\n\n## 八 用户长期指令与阶段目标\n- 第一阶段：完成 A 后暂停，等用户确认\n- 交付节奏：每卷写完暂停\n- 禁止事项：不要擅自改设定\n\n## 四 进度快照\n### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C\n";

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn next_id(prefix: &str) -> String {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("{prefix}_{}_{}", std::process::id(), n)
}

pub struct TempHome {
    path: PathBuf,
}

impl TempHome {
    pub fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("lh-l04-{tag}-{}-{stamp}-{n}", std::process::id()));
        std::fs::create_dir_all(path.join("lighthouse")).expect("create home");
        std::fs::create_dir_all(path.join("sessions").join("wd_test")).expect("create sessions");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn s(&self) -> String {
        self.path.to_string_lossy().to_string()
    }

    pub fn str_path(&self, rel: &str) -> String {
        self.path.join(rel).to_string_lossy().to_string()
    }

    pub fn paths(&self) -> Paths {
        Paths::new(&self.path)
    }

    pub fn state(&self) -> lh_core::State {
        load_state(&self.paths()).expect("load state")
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

    pub fn read_state_json(&self) -> Value {
        let text = std::fs::read_to_string(self.state_path()).expect("read state.json");
        serde_json::from_str(&text).expect("parse state.json")
    }

    pub fn write_state_json(&self, value: &Value) {
        write_json(&self.state_path(), value);
    }

    pub fn update_state<F: FnOnce(&mut Value)>(&self, f: F) {
        let mut value = if self.state_path().exists() {
            self.read_state_json()
        } else {
            json!({"version": 3, "current": null, "sessions": {}, "goals": {}, "handoffs": []})
        };
        f(&mut value);
        self.write_state_json(&value);
    }

    pub fn run_mcp(&self, requests: &[Value]) -> RunResult {
        self.run_mcp_env(requests, &[])
    }

    pub fn run_mcp_env(&self, requests: &[Value], extra_env: &[(&str, &str)]) -> RunResult {
        let mut input = String::new();
        for request in requests {
            input.push_str(&serde_json::to_string(request).expect("serialize request"));
            input.push('\n');
        }
        self.run_raw(input.as_bytes(), extra_env)
    }

    pub fn run_raw(&self, input: &[u8], extra_env: &[(&str, &str)]) -> RunResult {
        let started = Instant::now();
        let mut command = Command::new(MCP_BIN);
        command
            .env("KIMI_CODE_HOME", &self.path)
            .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra_env {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("spawn lighthouse-mcp");
        {
            let mut stdin = child.stdin.take().expect("stdin");
            let _ = stdin.write_all(input);
            let _ = stdin.flush();
        }
        let output = child.wait_with_output().expect("wait lighthouse-mcp");
        let elapsed_ms = started.elapsed().as_millis();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let lines: Vec<String> = stdout
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        let mut responses = Vec::new();
        for line in &lines {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                responses.push(v);
            }
        }
        RunResult {
            status: output.status.code().unwrap_or(-1),
            stdout,
            stderr,
            lines,
            responses,
            elapsed_ms,
        }
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub struct RunResult {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    pub lines: Vec<String>,
    pub responses: Vec<Value>,
    pub elapsed_ms: u128,
}

impl RunResult {
    pub fn resp(&self, id: i64) -> Option<&Value> {
        self.responses
            .iter()
            .find(|r| r.get("id").and_then(Value::as_i64) == Some(id))
    }

    pub fn tool(&self, id: i64) -> ToolOut {
        match self.resp(id) {
            Some(resp) => tool_result(resp),
            None => ToolOut {
                is_error: true,
                text: "no response".to_string(),
                json: None,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolOut {
    pub is_error: bool,
    pub text: String,
    pub json: Option<Value>,
}

pub fn tool_result(resp: &Value) -> ToolOut {
    let text = resp
        .get("result")
        .and_then(|r| r.get("content"))
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let is_error = resp
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let json = serde_json::from_str::<Value>(&text).ok();
    ToolOut {
        is_error,
        text,
        json,
    }
}

pub fn tool_call(id: i64, name: &str, args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}})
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

pub fn empty_alerts() -> Value {
    Value::Object(empty_alerts_map())
}

/// Raw state session entry shaped like selftest's `sess(cwd)`.
pub fn sess_entry(now: i64) -> Value {
    json!({
        "cwd": null,
        "cwd_source": null,
        "cwd_hint": "C:\\Program Files\\Kimi Code",
        "first_seen": now,
        "last_seen": now,
        "status": "active",
        "alerts": empty_alerts(),
        "measure": null,
        "id_announced": false,
        "skip_until": 0,
        "skip_reason": null
    })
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

pub fn consume_path_in(root: &str) -> String {
    lh_core::join_node_path(Path::new(root), &[lh_core::HANDOFF_FILENAME])
        .to_string_lossy()
        .to_string()
}

/// Creates `<home>/sessions/wd_test/<id>/state.json` and `agents/main/wire.jsonl`.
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

pub fn main_wire_path(home: &TempHome, session_id: &str) -> PathBuf {
    home.path()
        .join("sessions")
        .join("wd_test")
        .join(session_id)
        .join("agents")
        .join("main")
        .join("wire.jsonl")
}

pub fn agent_wire_path(home: &TempHome, session_id: &str, agent: &str) -> PathBuf {
    home.path()
        .join("sessions")
        .join("wd_test")
        .join(session_id)
        .join("agents")
        .join(agent)
        .join("wire.jsonl")
}

pub fn append_wire_record(home: &TempHome, session_id: &str, agent: &str, record: &Value) {
    let path = agent_wire_path(home, session_id, agent);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create agent dir");
    }
    let mut handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("open wire");
    let line = serde_json::to_string(record).expect("serialize record");
    handle.write_all(line.as_bytes()).expect("append record");
    handle.write_all(b"\n").expect("append newline");
}

pub fn append_tool_call(
    home: &TempHome,
    session_id: &str,
    agent: &str,
    name: &str,
    args: &Value,
    time: i64,
) {
    let record = json!({
        "type": "context.append_loop_event",
        "agentId": agent,
        "event": {
            "type": "tool.call",
            "uuid": next_id("uuid"),
            "turnId": "0",
            "step": 1,
            "toolCallId": next_id("tool"),
            "name": name,
            "args": args,
        },
        "time": time,
    });
    append_wire_record(home, session_id, agent, &record);
}

pub fn record_switch_call(home: &TempHome, session_id: &str, args: &Value) {
    append_tool_call(home, session_id, "main", SWITCH_TOOL, args, now_ms());
}

pub fn record_switch_call_at(home: &TempHome, session_id: &str, args: &Value, time: i64) {
    append_tool_call(home, session_id, "main", SWITCH_TOOL, args, time);
}

pub fn record_switch_call_by(
    home: &TempHome,
    session_id: &str,
    agent: &str,
    args: &Value,
    time: i64,
) {
    append_tool_call(home, session_id, agent, SWITCH_TOOL, args, time);
}

pub fn record_defer_call(home: &TempHome, session_id: &str, args: &Value) {
    append_tool_call(home, session_id, "main", DEFER_TOOL, args, now_ms());
}

pub fn record_defer_call_by(
    home: &TempHome,
    session_id: &str,
    agent: &str,
    args: &Value,
    time: i64,
) {
    append_tool_call(home, session_id, agent, DEFER_TOOL, args, time);
}

pub fn record_adopt_call(home: &TempHome, session_id: &str, args: &Value) {
    append_tool_call(home, session_id, "main", ADOPT_TOOL, args, now_ms());
}

pub fn record_adopt_call_by(
    home: &TempHome,
    session_id: &str,
    agent: &str,
    args: &Value,
    time: i64,
) {
    append_tool_call(home, session_id, agent, ADOPT_TOOL, args, time);
}

pub fn write_agent_lifecycle(
    home: &TempHome,
    session_id: &str,
    agent_id: &str,
    start: i64,
    terminal: Option<&str>,
) {
    let mut records = vec![json!({"type": "agent.turn.started", "time": start})];
    match terminal {
        Some("completed") => {
            records
                .push(json!({"type": "agent.turn.ended", "outcome": "done", "time": start + 1000}));
            records.push(json!({"type": "turn.ended", "reason": "completed", "agentId": agent_id, "time": start + 1001}));
        }
        Some("cancelled") => {
            records.push(json!({"type": "turn.cancel", "reason": "user_cancelled", "agentId": agent_id, "time": start + 1000}));
            records.push(
                json!({"type": "agent.turn.ended", "outcome": "aborted", "time": start + 1001}),
            );
            records.push(json!({"type": "turn.ended", "reason": "cancelled", "agentId": agent_id, "time": start + 1002}));
        }
        Some("error") => {
            records.push(
                json!({"type": "agent.turn.ended", "outcome": "error", "time": start + 1000}),
            );
            records.push(json!({"type": "turn.ended", "reason": "error", "agentId": agent_id, "time": start + 1001}));
        }
        _ => {}
    }
    let content: Vec<String> = records
        .iter()
        .map(|r| serde_json::to_string(r).expect("record"))
        .collect();
    write_text(
        &agent_wire_path(home, session_id, agent_id),
        &(content.join("\n") + "\n"),
    );
}

pub fn record_agent_call(
    home: &TempHome,
    session_id: &str,
    agent_id: Option<&str>,
    time: i64,
    background: bool,
    status: &str,
    with_result: bool,
) -> String {
    let tool_call_id = next_id("tool");
    append_wire_record(
        home,
        session_id,
        "main",
        &json!({
            "type": "context.append_loop_event",
            "agentId": "main",
            "time": time,
            "event": {
                "type": "tool.call",
                "toolCallId": tool_call_id,
                "name": "Agent",
                "args": {"subagent_type": "coder", "run_in_background": background},
            },
        }),
    );
    if with_result {
        append_wire_record(
            home,
            session_id,
            "main",
            &json!({
                "type": "context.append_loop_event",
                "agentId": "main",
                "time": time + 1002,
                "event": {
                    "type": "tool.result",
                    "toolCallId": tool_call_id,
                    "result": {
                        "output": format!("agent_id={}\nstatus={}", agent_id.unwrap_or("agent-unknown"), status),
                        "isError": matches!(status, "cancelled" | "error" | "failed"),
                    },
                },
            }),
        );
    }
    tool_call_id
}

pub fn set_mtime_secs_ago(path: &Path, secs: u64) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for mtime");
    let when = SystemTime::now() - std::time::Duration::from_secs(secs);
    file.set_modified(when).expect("set mtime");
}

pub fn response_message(resp: &Value) -> Option<&str> {
    resp.get("error")
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
}

pub fn response_code(resp: &Value) -> Option<i64> {
    resp.get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_i64)
}

pub fn response_map(run: &RunResult) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    for resp in &run.responses {
        if let Some(id) = resp.get("id") {
            map.insert(id.to_string(), resp.clone());
        }
    }
    map
}

pub const SESSION_SELFTEST: &str = "session_selftest";
pub const SESSION_MEASURE: &str = "session_measure";
pub const SESSION_HOOK: &str = "session_hook";
pub const SESSION_NOGATE: &str = "session_nogate";
pub const SESSION_TWO: &str = "session_two";
pub const SESSION_UNIQUE: &str = "session_unique";

pub struct SelftestFixture {
    pub home: TempHome,
    pub project: String,
    pub empty_project: String,
    pub unique_project: String,
}

pub const CONFIG_TOML: &str = "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n";

/// Mirrors selftest.mjs `buildFixture()` plus the post-`registerSession` state of
/// `session_selftest` (legacy root archive binding).
pub fn selftest_fixture(tag: &str) -> SelftestFixture {
    let home = TempHome::new(tag);
    let root = home.path().to_path_buf();
    let project = root.join("project").to_string_lossy().to_string();
    let empty_project = root.join("empty-project").to_string_lossy().to_string();
    let unique_project = root.join("unique-project").to_string_lossy().to_string();
    write_text(
        &root.join("skills").join("test-skill").join("SKILL.md"),
        "# test skill\n",
    );
    write_text(
        &root
            .join("plugins")
            .join("managed")
            .join("test-plugin")
            .join("skills")
            .join("test-skill2")
            .join("SKILL.md"),
        "# test skill 2\n",
    );
    write_json(
        &root.join("mcp.json"),
        &json!({"mcpServers": {"test-mcp": {"command": "x"}, "lighthouse-assistant": {"command": "node"}}}),
    );
    write_text(&root.join("config.toml"), CONFIG_TOML);
    home.write_config(&json!({"launch": "none"}));

    std::fs::create_dir_all(Path::new(&project).join(".lighthouse")).expect("project meta");
    write_text(&Path::new(&project).join(".lighthouse").join("enabled"), "");
    write_text(
        &Path::new(&project).join(lh_core::ARCHIVE_FILENAME),
        SELFTEST_ARCHIVE,
    );
    std::fs::create_dir_all(&empty_project).expect("empty project");
    std::fs::create_dir_all(&unique_project).expect("unique project");

    mk_session(&home, SESSION_SELFTEST, &project, Some(60000));
    mk_session(&home, SESSION_MEASURE, &project, Some(60000));
    mk_session(&home, SESSION_HOOK, &project, Some(60000));
    mk_session(&home, SESSION_NOGATE, &empty_project, Some(60000));
    mk_session(&home, SESSION_TWO, &empty_project, Some(60000));
    mk_session(&home, SESSION_UNIQUE, &unique_project, Some(60000));

    let now = now_ms();
    let root_archive = archive_path_in(&project);
    let mut state = json!({
        "version": 1,
        "current": SESSION_SELFTEST,
        "sessions": {
            SESSION_SELFTEST: sess_entry(now),
            SESSION_MEASURE: sess_entry(now),
            SESSION_HOOK: sess_entry(now),
            SESSION_NOGATE: sess_entry(now),
            SESSION_TWO: sess_entry(now),
            SESSION_UNIQUE: sess_entry(now),
        },
        "handoffs": []
    });
    // registerSession(session_selftest, project, 'session-start', 'disk')
    let gid = default_goal_id(SESSION_SELFTEST);
    {
        let sess = state["sessions"][SESSION_SELFTEST]
            .as_object_mut()
            .expect("sess");
        sess.insert("cwd".into(), json!(project));
        sess.insert("cwd_source".into(), json!("disk"));
        sess.insert("goal_id".into(), json!(gid));
        sess.insert("goal_title".into(), Value::Null);
        sess.insert("goal_objective".into(), Value::Null);
        sess.insert("goal_archive".into(), json!(root_archive));
    }
    state["goals"] = json!({
        gid.clone(): {
            "id": gid,
            "project_root": project,
            "title": null,
            "objective": null,
            "archive_path": root_archive,
            "created_at": now,
            "updated_at": now,
            "last_session_id": SESSION_SELFTEST,
            "status": "active",
        }
    });
    home.write_state_json(&state);
    SelftestFixture {
        home,
        project,
        empty_project,
        unique_project,
    }
}

/// Inserts a new active session entry (as a `user-prompt-submit` hook would) with its
/// default goal record, without running any hook code.
pub fn add_registered_session(home: &TempHome, session_id: &str, cwd: &str) {
    let now = now_ms();
    let root = lh_core::find_project_root(cwd)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| cwd.to_string());
    let gid = default_goal_id(session_id);
    let archive = default_archive(&root, &gid);
    home.update_state(|state| {
        let mut entry = sess_entry(now);
        {
            let obj = entry.as_object_mut().expect("entry");
            obj.insert("cwd".into(), json!(cwd));
            obj.insert("cwd_source".into(), json!("disk"));
            obj.insert("goal_id".into(), json!(gid));
            obj.insert("goal_title".into(), Value::Null);
            obj.insert("goal_objective".into(), Value::Null);
            obj.insert("goal_archive".into(), json!(archive));
            obj.insert("subagents".into(), json!({}));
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

pub fn archive_text(marker: &str) -> String {
    format!(
        "# {marker}\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- {marker} 完成后暂停\n\n## 四 进度快照\n### 下一步\n- 继续{marker}\n"
    )
}
