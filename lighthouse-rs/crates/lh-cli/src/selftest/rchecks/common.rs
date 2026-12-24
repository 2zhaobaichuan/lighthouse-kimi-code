//! Shared helpers for the L09 R-ledger checks (isolated sessions/projects under ctx.home).

#![allow(dead_code)]

use std::path::Path;
use std::time::{Duration, SystemTime};

use lh_core::{HANDOFF_FILENAME, Paths, State, UpdateOptions, load_state};
use serde_json::{Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{mk_session_direct, write_text_direct};
use crate::selftest::support::fake_server::{
    FakeRequest, FakeResponse, FakeServer, add_instance_file, decode_uri_component,
    remove_instance_file,
};
use crate::selftest::support::wire::{
    agent_wire_path, append_wire_record, record_adopt_call, record_switch_call,
};
use crate::selftest::support::{ToolResult, mcp_call_keepalive, now_ms, tool_call, tool_result};

pub const ARCHIVE_TEXT: &str = "# 测试项目档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill\\n\n\n## 八 用户长期指令与阶段目标\n- 第一阶段：完成 A 后暂停，等用户确认\n\n## 四 进度快照\n### 下一步\n- 完成 B\n";

pub fn three_hours_ago() -> i64 {
    now_ms() - 3 * 3600 * 1000
}

pub fn new_project(ctx: &Ctx, name: &str) -> String {
    let dir = ctx.home.join(name);
    let _ = std::fs::create_dir_all(dir.join(".lighthouse"));
    let _ = write_text_direct(&dir.join(".lighthouse").join("enabled"), "");
    let _ = write_text_direct(&dir.join(lh_core::ARCHIVE_FILENAME), ARCHIVE_TEXT);
    dir.to_string_lossy().to_string()
}

pub fn register_session(ctx: &Ctx, sid: &str, project: &str) {
    let _ = mk_session_direct(&ctx.home, sid, project, Some(60000));
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": sid}));
}

pub fn mk_session_only(ctx: &Ctx, sid: &str, project: &str) {
    let _ = mk_session_direct(&ctx.home, sid, project, Some(60000));
}

pub fn mutate_state<F: FnOnce(&mut State)>(ctx: &Ctx, f: F) {
    let _ = lh_core::update_state(
        &ctx.paths,
        &UpdateOptions {
            timeout_ms: Some(5000),
            required: true,
        },
        f,
    );
}

pub fn state(ctx: &Ctx) -> State {
    load_state(&ctx.paths).unwrap_or_else(|_| State::empty())
}

pub fn raw_state(ctx: &Ctx) -> Value {
    std::fs::read_to_string(ctx.state_path())
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null)
}

pub fn switch_args(sid: &str, prompt: &str) -> Value {
    json!({
        "session_id": sid,
        "handoff_prompt": prompt,
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- R 检查指令",
    })
}

pub fn with_extra(mut base: Value, extra: Value) -> Value {
    if let (Value::Object(b), Value::Object(e)) = (&mut base, extra) {
        for (k, v) in e {
            b.insert(k, v);
        }
    }
    base
}

pub fn call_switch_recorded(ctx: &Ctx, id: i64, sid: &str, args: &Value) -> ToolResult {
    record_switch_call(&ctx.home, sid, args);
    let run = ctx.mcp(&[tool_call(id, "request_window_switch", args.clone())]);
    tool_result(run.resp(id))
}

pub fn call_switch_recorded_keepalive(
    ctx: &Ctx,
    id: i64,
    sid: &str,
    args: &Value,
    timeout_ms: u64,
) -> ToolResult {
    record_switch_call(&ctx.home, sid, args);
    let run = mcp_call_keepalive(
        &ctx.home,
        &ctx.mcp_exe,
        id,
        &tool_call(id, "request_window_switch", args.clone()),
        timeout_ms,
    );
    tool_result(run.resp(id))
}

pub fn call_adopt_recorded(ctx: &Ctx, id: i64, sid: &str, args: &Value) -> ToolResult {
    record_adopt_call(&ctx.home, sid, args);
    let run = ctx.mcp(&[tool_call(id, "adopt_handoff", args.clone())]);
    tool_result(run.resp(id))
}

pub fn user_prompt_at(ctx: &Ctx, sid: &str, now: i64) {
    let _ = lh_core::update_state(
        &ctx.paths,
        &UpdateOptions {
            timeout_ms: Some(5000),
            required: true,
        },
        |s| {
            let _ = lh_core::register_session(
                s,
                &ctx.paths,
                sid,
                None,
                "user-prompt-submit",
                "payload",
                now,
            );
        },
    );
}

pub fn set_mtime_secs_ago(path: &Path, secs: u64) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let when = SystemTime::now()
            .checked_sub(Duration::from_secs(secs))
            .unwrap_or(SystemTime::now());
        let _ = file.set_modified(when);
    }
}

pub fn remove_consume_file(project: &str) {
    let _ = std::fs::remove_file(Path::new(project).join(HANDOFF_FILENAME));
}

pub fn append_agent_call(
    ctx: &Ctx,
    sid: &str,
    tool_call_id: &str,
    time: i64,
    result: Option<&str>,
    agent_id: Option<&str>,
    background: bool,
) {
    append_wire_record(
        &ctx.home,
        sid,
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
    if let Some(status) = result {
        append_wire_record(
            &ctx.home,
            sid,
            "main",
            &json!({
                "type": "context.append_loop_event",
                "agentId": "main",
                "time": time + 1002,
                "event": {
                    "type": "tool.result",
                    "toolCallId": tool_call_id,
                    "result": {
                        "output": format!(
                            "agent_id={}\nstatus={}",
                            agent_id.unwrap_or("agent-unknown"),
                            status
                        ),
                        "isError": matches!(status, "cancelled" | "error" | "failed"),
                    },
                },
            }),
        );
    }
}

pub fn write_agent_lifecycle(
    ctx: &Ctx,
    sid: &str,
    agent: &str,
    start: i64,
    terminal: Option<&str>,
) {
    let mut records = vec![json!({"type": "agent.turn.started", "time": start})];
    match terminal {
        Some("completed") => {
            records
                .push(json!({"type": "agent.turn.ended", "outcome": "done", "time": start + 1000}));
            records.push(json!({
                "type": "turn.ended", "reason": "completed", "agentId": agent, "time": start + 1001
            }));
        }
        Some("cancelled") => {
            records.push(json!({
                "type": "turn.cancel", "reason": "user_cancelled", "agentId": agent, "time": start + 1000
            }));
            records.push(
                json!({"type": "agent.turn.ended", "outcome": "aborted", "time": start + 1001}),
            );
            records.push(json!({
                "type": "turn.ended", "reason": "cancelled", "agentId": agent, "time": start + 1002
            }));
        }
        Some("error") => {
            records.push(
                json!({"type": "agent.turn.ended", "outcome": "error", "time": start + 1000}),
            );
            records.push(json!({
                "type": "turn.ended", "reason": "error", "agentId": agent, "time": start + 1001
            }));
        }
        _ => {}
    }
    let path = agent_wire_path(&ctx.home, sid, agent);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text: Vec<String> = records
        .iter()
        .map(|v| serde_json::to_string(v).unwrap_or_default())
        .collect();
    let _ = std::fs::write(&path, format!("{}\n", text.join("\n")));
}

pub fn poll_state<F: Fn(&State) -> bool>(ctx: &Ctx, max_ms: u64, pred: F) -> bool {
    let started = std::time::Instant::now();
    loop {
        let st = state(ctx);
        if pred(&st) {
            return true;
        }
        if started.elapsed().as_millis() > max_ms as u128 {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn has_child_reference(subagents: &[String], needle: &str) -> bool {
    subagents
        .iter()
        .any(|s| s.contains(needle) || s.starts_with("call:"))
}

pub fn context_status_subagents(ctx: &Ctx, sid: &str) -> Vec<String> {
    let run = ctx.mcp(&[tool_call(
        220,
        "get_context_status",
        json!({"session_id": sid}),
    )]);
    let result = tool_result(run.resp(220));
    result
        .json
        .as_ref()
        .and_then(|j| j.get("subagents_running"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------- API fake server setup (R08/R14)

pub struct ApiSetup {
    pub server: FakeServer,
    cfg_path: std::path::PathBuf,
    cfg_before: String,
    home: std::path::PathBuf,
    instance_name: String,
}

impl Drop for ApiSetup {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.cfg_path, &self.cfg_before);
        remove_instance_file(&self.home, &self.instance_name);
    }
}

pub fn start_api<F>(ctx: &Ctx, instance_name: &str, handler: F) -> ApiSetup
where
    F: Fn(FakeRequest) -> FakeResponse + Send + Sync + 'static,
{
    let cfg_path = ctx.config_path();
    let cfg_before = std::fs::read_to_string(&cfg_path).unwrap_or_else(|_| "{}".to_string());
    let _ = std::fs::create_dir_all(ctx.home.join("server").join("instances"));
    let _ = std::fs::write(ctx.home.join("server.token"), "test-token");
    let _ = std::fs::write(
        &cfg_path,
        json!({"launch": "api", "api_attempts": 1}).to_string(),
    );
    let server = FakeServer::start(handler);
    add_instance_file(&ctx.home, instance_name, server.port, instance_name);
    ApiSetup {
        server,
        cfg_path,
        cfg_before,
        home: ctx.home.clone(),
        instance_name: instance_name.to_string(),
    }
}

pub fn api_base_response(
    req: &FakeRequest,
    project: &str,
    target_id: &str,
) -> Option<FakeResponse> {
    if req.method == "GET" && req.path == "/api/v1/workspaces" {
        return Some(FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]})));
    }
    if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
        let id = decode_uri_component(req.path.rsplit('/').next().unwrap_or(""));
        return Some(FakeResponse::ok_data(json!({
            "id": id,
            "title": "L09 测试标题",
            "agent_config": {"model": "test/model", "permission_mode": "auto"},
            "workspace_id": "ws_good",
            "cwd": project,
            "status": "idle",
            "last_prompt": "",
        })));
    }
    if req.method == "POST" && req.path == "/api/v1/sessions" {
        return Some(FakeResponse::ok_data(json!({
            "id": target_id,
            "workspace_id": "ws_good",
        })));
    }
    if req.method == "POST" && req.path.ends_with("/profile") {
        return Some(FakeResponse::ok_data(json!({})));
    }
    if req.method == "POST" && req.path.ends_with("/prompts") {
        return Some(FakeResponse::ok_data(json!({"status": "queued"})));
    }
    None
}

pub fn prompt_cid(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() >= 4 && parts.last() == Some(&"prompts") {
        decode_uri_component(parts[3])
    } else {
        String::new()
    }
}

pub fn handoff_after<'a>(
    st: &'a State,
    from: &str,
    goal_id: &str,
    except_id: Option<&str>,
) -> Option<&'a lh_core::Handoff> {
    st.handoffs.iter().rev().find(|h| {
        h.get_str("from") == Some(from)
            && h.get_str("goal_id") == Some(goal_id)
            && h.get_str("id") != except_id
    })
}

pub fn paths_home(ctx: &Ctx, rel: &str) -> Paths {
    Paths::new(ctx.home.join(rel))
}
