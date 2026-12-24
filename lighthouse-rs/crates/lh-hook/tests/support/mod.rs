#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use lh_core::state::empty_alerts_map;
use lh_core::{Paths, UpdateOptions, load_state, register_session, update_state};
use serde_json::{Value, json};

pub const HOOK_BIN: &str = env!("CARGO_BIN_EXE_hook-harness");
pub const SWITCH_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";
pub const DEFER_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff";

pub const SELFTEST_ARCHIVE: &str = "# 测试项目档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill（测试用）\n- MCP: test-mcp（测试用）\n\n## 八 用户长期指令与阶段目标\n- 第一阶段：完成 A 后暂停，等用户确认\n- 交付节奏：每卷写完暂停\n- 禁止事项：不要擅自改设定\n\n## 四 进度快照\n### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C\n";

pub const CONFIG_TOML: &str = "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n";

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
            std::env::temp_dir().join(format!("lh-l05-{tag}-{}-{stamp}-{n}", std::process::id()));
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

    pub fn log_path(&self) -> PathBuf {
        self.path.join("lighthouse").join("monitor.log")
    }

    pub fn monitor_log(&self) -> String {
        std::fs::read_to_string(self.log_path()).unwrap_or_default()
    }

    pub fn lock_path(&self) -> PathBuf {
        self.path.join("lighthouse").join("state.lock")
    }

    pub fn read_state_json(&self) -> Value {
        let text = std::fs::read_to_string(self.state_path()).expect("read state.json");
        serde_json::from_str(&text).expect("parse state.json")
    }

    pub fn write_state_json(&self, value: &Value) {
        write_json(&self.state_path(), value);
    }

    pub fn update_state_value<F: FnOnce(&mut Value)>(&self, f: F) {
        let mut value = if self.state_path().exists() {
            self.read_state_json()
        } else {
            json!({"version": 3, "current": null, "sessions": {}, "goals": {}, "handoffs": []})
        };
        f(&mut value);
        self.write_state_json(&value);
    }

    pub fn update_state<F: FnOnce(&mut lh_core::State)>(&self, f: F) {
        let paths = self.paths();
        update_state(&paths, &UpdateOptions::default(), |s| {
            f(s);
        })
        .expect("update state")
        .expect("lock acquired");
    }

    pub fn run_hook(&self, channel: &str, payload: &Value) -> HookRun {
        let input = serde_json::to_string(payload).expect("serialize payload");
        self.run_hook_raw(channel, input.as_bytes(), &[])
    }

    pub fn run_hook_env(&self, channel: &str, payload: &Value, env: &[(&str, &str)]) -> HookRun {
        let input = serde_json::to_string(payload).expect("serialize payload");
        self.run_hook_raw(channel, input.as_bytes(), env)
    }

    pub fn run_hook_raw(&self, channel: &str, input: &[u8], env: &[(&str, &str)]) -> HookRun {
        let started = Instant::now();
        let mut child = self.spawn_hook(channel, env);
        {
            let mut stdin = child.stdin.take().expect("stdin");
            let _ = stdin.write_all(input);
            let _ = stdin.flush();
        }
        let output = child.wait_with_output().expect("wait hook-harness");
        HookRun {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            elapsed_ms: started.elapsed().as_millis(),
        }
    }

    pub fn spawn_hook(&self, channel: &str, env: &[(&str, &str)]) -> Child {
        let mut command = Command::new(HOOK_BIN);
        command
            .arg(channel)
            .env("KIMI_CODE_HOME", &self.path)
            .env_remove("LIGHTHOUSE_HOOK_FORCE_PANIC")
            .env_remove("LIGHTHOUSE_HOOK_TIMEOUT_SECS")
            .env_remove("LIGHTHOUSE_READ_ONLY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in env {
            command.env(key, value);
        }
        command.spawn().expect("spawn hook-harness")
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub struct HookRun {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    pub elapsed_ms: u128,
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

pub fn append_text(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    let mut handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open append");
    handle.write_all(content.as_bytes()).expect("append");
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

/// `mkSession(id, cwd, tokens = 60000)` (selftest.mjs:118-128): `llm.request` + measured now.
pub fn mk_session(home: &TempHome, id: &str, cwd: &str, tokens: Option<i64>) -> PathBuf {
    mk_session_alias(home, id, cwd, "test/model", tokens)
}

pub fn mk_session_alias(
    home: &TempHome,
    id: &str,
    cwd: &str,
    alias: &str,
    tokens: Option<i64>,
) -> PathBuf {
    let now = now_ms();
    let root = home.path().join("sessions").join("wd_test").join(id);
    let main = root.join("agents").join("main");
    std::fs::create_dir_all(&main).expect("create session dir");
    let mut wire = String::new();
    wire.push_str(&json!({"type": "llm.request", "modelAlias": alias}).to_string());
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

/// Session whose only measurement event is `measured_time` old (mirrors selftest §16).
pub fn mk_stale_session(
    home: &TempHome,
    id: &str,
    cwd: &str,
    measured_tokens: i64,
    measured_time: i64,
    alias: &str,
) -> PathBuf {
    let root = home.path().join("sessions").join("wd_test").join(id);
    let main = root.join("agents").join("main");
    std::fs::create_dir_all(&main).expect("create session dir");
    let wire = format!(
        "{}\n{}\n",
        json!({"type": "llm.request", "modelAlias": alias}),
        json!({"type": "token_counting.measured", "tokens": measured_tokens, "time": measured_time})
    );
    std::fs::write(main.join("wire.jsonl"), wire).expect("write wire");
    std::fs::write(
        root.join("state.json"),
        json!({"id": id, "cwd": cwd, "createdAt": measured_time, "updatedAt": measured_time})
            .to_string(),
    )
    .expect("write session state");
    main.join("wire.jsonl")
}

pub fn append_pct(wire: &Path, pct: i64) {
    append_text(
        wire,
        &(json!({"type": "token_counting.measured", "tokens": pct * 1000, "time": now_ms()})
            .to_string()
            + "\n"),
    );
}

pub fn append_wire_record(home: &TempHome, session_id: &str, agent: &str, record: &Value) {
    let path = agent_wire_path(home, session_id, agent);
    append_text(
        &path,
        &(serde_json::to_string(record).expect("serialize record") + "\n"),
    );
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

pub fn context_status_json(home: &TempHome, session_id: &str) -> Value {
    lh_core::tool_get_context_status(&home.paths(), &json!({"session_id": session_id}))
        .expect("get_context_status")
}

pub fn subagents_running_len(status: &Value) -> usize {
    status
        .get("subagents_running")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
}

pub struct SelftestFixture {
    pub home: TempHome,
    pub project: String,
    pub empty_project: String,
    pub unique_project: String,
}

/// Minimal enabled project: config.toml (test/model = 100k), config.json launch none,
/// `.lighthouse/enabled` + root archive under `<home>/project`.
pub fn basic_home(tag: &str) -> TempHome {
    let home = TempHome::new(tag);
    write_text(&home.path().join("config.toml"), CONFIG_TOML);
    home.write_config(
        &json!({"launch": "none", "governance_enabled": false, "trace_enabled": false}),
    );
    let project = home.path().join("project");
    std::fs::create_dir_all(project.join(".lighthouse")).expect("create project meta");
    write_text(&project.join(".lighthouse").join("enabled"), "");
    write_text(&project.join(lh_core::ARCHIVE_FILENAME), SELFTEST_ARCHIVE);
    home
}

pub fn project_dir(home: &TempHome) -> String {
    home.path().join("project").to_string_lossy().to_string()
}

/// `67`-like helper: log lines in `monitor.log` with the `[ISO] ` prefix stripped.
pub fn log_messages(home: &TempHome) -> Vec<String> {
    home.monitor_log()
        .lines()
        .map(|line| match line.find("] ") {
            Some(idx) => line[idx + 2..].to_string(),
            None => line.to_string(),
        })
        .collect()
}

/// Mirrors selftest.mjs `buildFixture()` (lines 131-203) plus the initial
/// `registerSession(session_selftest, project, 'session-start', 'disk')`.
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
    home.write_config(
        &json!({"launch": "none", "governance_enabled": false, "trace_enabled": false}),
    );
    std::fs::create_dir_all(Path::new(&project).join(".lighthouse")).expect("project meta");
    write_text(&Path::new(&project).join(".lighthouse").join("enabled"), "");
    write_text(
        &Path::new(&project).join(lh_core::ARCHIVE_FILENAME),
        SELFTEST_ARCHIVE,
    );
    std::fs::create_dir_all(&empty_project).expect("empty project");
    std::fs::create_dir_all(&unique_project).expect("unique project");
    mk_session(&home, "session_selftest", &project, Some(60000));
    mk_session(&home, "session_measure", &project, Some(60000));
    mk_session(&home, "session_hook", &project, Some(60000));
    mk_session(&home, "session_nogate", &empty_project, Some(60000));
    mk_session(&home, "session_two", &empty_project, Some(60000));
    mk_session(&home, "session_unique", &unique_project, Some(60000));

    let now = now_ms();
    let state = json!({
        "version": 1,
        "current": "session_selftest",
        "sessions": {
            "session_selftest": sess_entry(now),
            "session_measure": sess_entry(now),
            "session_hook": sess_entry(now),
            "session_nogate": sess_entry(now),
            "session_two": sess_entry(now),
            "session_unique": sess_entry(now),
        },
        "handoffs": []
    });
    home.write_state_json(&state);
    let paths = home.paths();
    home.update_state(|s| {
        register_session(
            s,
            &paths,
            "session_selftest",
            Some(&project),
            "session-start",
            "disk",
            now,
        )
        .expect("register selftest session");
    });
    SelftestFixture {
        home,
        project,
        empty_project,
        unique_project,
    }
}
