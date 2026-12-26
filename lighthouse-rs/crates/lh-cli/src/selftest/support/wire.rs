//! Wire fixture helpers (mirrors selftest.mjs:244-337).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use super::{ToolResult, mcp_run, now_ms, tool_call, tool_result};

pub const SWITCH_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";
pub const DEFER_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff";
pub const ADOPT_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__adopt_handoff";

static UNIQUE: AtomicU64 = AtomicU64::new(0);

fn unique_token(prefix: &str) -> String {
    let n = UNIQUE.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}_{}_{}_{n}", std::process::id(), nanos)
}

pub fn agent_wire_path(home: &Path, session_id: &str, agent: &str) -> PathBuf {
    home.join("sessions")
        .join("wd_test")
        .join(session_id)
        .join("agents")
        .join(agent)
        .join("wire.jsonl")
}

pub fn append_wire_record(home: &Path, session_id: &str, agent: &str, record: &Value) {
    let path = agent_wire_path(home, session_id, agent);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut handle) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write as _;
        let _ = handle.write_all(record.to_string().as_bytes());
        let _ = handle.write_all(b"\n");
    }
}

fn record_pre_only_for_tool(
    home: &Path,
    session_id: &str,
    name: &str,
    args: &Value,
    time: i64,
) -> String {
    let tcid = unique_token("tool");
    let paths = lh_core::Paths::new(home);
    let cwd = lh_core::sessions::resolve_session_cwd(&paths, session_id)
        .unwrap_or_else(|| home.to_string_lossy().to_string());
    let pre = json!({
        "hook_event_name": "PreToolUse",
        "session_id": session_id,
        "cwd": cwd,
        "client_type": "kimi_code_cli",
        "session_title": "test session",
        "tool_name": name,
        "tool_input": args,
        "tool_call_id": tcid,
    });
    let _ = lh_core::caller::record_pending_caller_tool_call(&paths, session_id, &pre, time);
    tcid
}

pub fn append_wire_tool_call_for_tcid(
    home: &Path,
    session_id: &str,
    agent: &str,
    name: &str,
    args: &Value,
    tcid: &str,
    time: i64,
) {
    let record = json!({
        "type": "context.append_loop_event",
        "agentId": agent,
        "event": {
            "type": "tool.call",
            "uuid": unique_token("uuid"),
            "turnId": "0",
            "step": 1,
            "callIndex": 0,
            "toolCallId": tcid,
            "name": name,
            "args": args,
            "argsRaw": args.to_string(),
        },
        "time": time,
    });
    append_wire_record(home, session_id, agent, &record);
}

pub fn append_tool_call(
    home: &Path,
    session_id: &str,
    agent: &str,
    name: &str,
    args: &Value,
    time: i64,
) {
    let tcid = record_pre_only_for_tool(home, session_id, name, args, time);
    append_wire_tool_call_for_tcid(home, session_id, agent, name, args, &tcid, time);
}

pub fn record_switch_pre_only(home: &Path, session_id: &str, args: &Value, time: i64) -> String {
    record_pre_only_for_tool(home, session_id, SWITCH_TOOL, args, time)
}

pub fn append_switch_wire_for_tcid(
    home: &Path,
    session_id: &str,
    args: &Value,
    tcid: &str,
    time: i64,
) {
    append_wire_tool_call_for_tcid(home, session_id, "main", SWITCH_TOOL, args, tcid, time);
}

pub fn record_switch_call(home: &Path, session_id: &str, args: &Value) {
    append_tool_call(home, session_id, "main", SWITCH_TOOL, args, now_ms());
}

pub fn record_switch_call_at(home: &Path, session_id: &str, args: &Value, time: i64) {
    append_tool_call(home, session_id, "main", SWITCH_TOOL, args, time);
}

pub fn record_switch_call_by(home: &Path, session_id: &str, agent: &str, args: &Value, time: i64) {
    append_tool_call(home, session_id, agent, SWITCH_TOOL, args, time);
}

pub fn record_defer_call(home: &Path, session_id: &str, args: &Value) {
    append_tool_call(home, session_id, "main", DEFER_TOOL, args, now_ms());
}

pub fn record_defer_call_by(home: &Path, session_id: &str, agent: &str, args: &Value, time: i64) {
    append_tool_call(home, session_id, agent, DEFER_TOOL, args, time);
}

pub fn record_adopt_call(home: &Path, session_id: &str, args: &Value) {
    append_tool_call(home, session_id, "main", ADOPT_TOOL, args, now_ms());
}

pub fn record_adopt_call_by(home: &Path, session_id: &str, agent: &str, args: &Value, time: i64) {
    append_tool_call(home, session_id, agent, ADOPT_TOOL, args, time);
}

/// `writeAgentLifecycle(sessionId, agentId, start, terminal)` (selftest.mjs:288-304).
pub fn write_agent_lifecycle(
    home: &Path,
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
            records.push(
                json!({"type": "turn.ended", "reason": "completed", "agentId": agent_id, "time": start + 1001}),
            );
        }
        Some("cancelled") => {
            records.push(
                json!({"type": "turn.cancel", "reason": "user_cancelled", "agentId": agent_id, "time": start + 1000}),
            );
            records.push(
                json!({"type": "agent.turn.ended", "outcome": "aborted", "time": start + 1001}),
            );
            records.push(
                json!({"type": "turn.ended", "reason": "cancelled", "agentId": agent_id, "time": start + 1002}),
            );
        }
        Some("error") => {
            records.push(
                json!({"type": "agent.turn.ended", "outcome": "error", "time": start + 1000}),
            );
            records.push(
                json!({"type": "turn.ended", "reason": "error", "agentId": agent_id, "time": start + 1001}),
            );
        }
        _ => {}
    }
    let content: Vec<String> = records
        .iter()
        .map(|r| serde_json::to_string(r).unwrap_or_default())
        .collect();
    let path = agent_wire_path(home, session_id, agent_id);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, format!("{}\n", content.join("\n")));
}

/// `recordAgentCall(...)` (selftest.mjs:306-330). Returns the toolCallId.
pub fn record_agent_call(
    home: &Path,
    session_id: &str,
    agent_id: Option<&str>,
    time: i64,
    background: bool,
    status: &str,
    with_result: bool,
) -> String {
    let tool_call_id = unique_token("tool");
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
    tool_call_id
}

/// `contextStatus(sessionId)` (selftest.mjs:332-337): MCP `get_context_status`.
pub fn context_status(home: &Path, mcp_exe: &Path, session_id: &str) -> ToolResult {
    let run = mcp_run(
        home,
        mcp_exe,
        &[tool_call(
            220,
            "get_context_status",
            json!({"session_id": session_id}),
        )],
        &[],
    );
    tool_result(run.resp(220))
}
