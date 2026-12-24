//! §2.4b 子代理终止证据与残留回收 (selftest.mjs:814-1007, HOST-EXISTING-099..132).

use std::path::Path;

use lh_core::subagents::running_subagents;
use serde_json::{Value, json};

use crate::selftest::checks::common::{mk_session, truncate_chars, update_locked};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::append_json_line;
use crate::selftest::support::now_ms;
use crate::selftest::support::wire::{
    agent_wire_path, context_status, record_agent_call, record_switch_call, write_agent_lifecycle,
};
use crate::selftest::support::{tool_call, tool_result};

fn running_len(tr: &crate::selftest::support::ToolResult) -> usize {
    tr.json
        .as_ref()
        .and_then(|j| j.get("subagents_running"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
}

fn has_coder(ctx: &Ctx, session: &str) -> bool {
    ctx.load_state()
        .sessions
        .get(session)
        .and_then(|s| s.subagents.get("coder"))
        .is_some()
}

fn subagents_json(ctx: &Ctx, session: &str) -> String {
    ctx.load_state()
        .sessions
        .get(session)
        .map(|s| Value::Object(s.subagents.clone()).to_string())
        .unwrap_or_else(|| "null".to_string())
}

fn append_pct(wire: &Path, pct: i64) {
    let _ = append_json_line(
        wire,
        &json!({"type": "token_counting.measured", "tokens": pct * 1000, "time": now_ms()}),
    );
}

pub fn run(ctx: &mut Ctx) {
    let project = ctx.project.clone();
    let home = ctx.home.clone();
    let mcp_exe = ctx.mcp_exe.clone();

    // ---- completed ----
    let completed_session = "session_recovery_completed";
    mk_session(&home, completed_session, &project, 60000);
    let mut terminal_at = now_ms();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": completed_session, "agentName": "coder"}),
    );
    write_agent_lifecycle(
        &home,
        completed_session,
        "agent-0",
        terminal_at,
        Some("completed"),
    );
    record_agent_call(
        &home,
        completed_session,
        Some("agent-0"),
        terminal_at,
        false,
        "completed",
        true,
    );
    let recovery = context_status(&home, &mcp_exe, completed_session);
    ctx.check_n(
        99,
        recovery.json.is_some() && running_len(&recovery) == 0,
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(100, !has_coder(ctx, completed_session), "");
    let recovered_args = json!({
        "session_id": completed_session,
        "handoff_prompt": "回收后允许主会话交班",
        "dry_run": true,
        "required_capabilities": "- 测试能力",
        "user_directives": "- 测试指令",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    record_switch_call(&home, completed_session, &recovered_args);
    let recovered_switch = ctx.mcp(&[tool_call(222, "request_window_switch", recovered_args)]);
    let recovered_result = recovered_switch.tool(222);
    ctx.check_n(
        101,
        !recovered_result.is_error
            && recovered_result
                .json
                .as_ref()
                .and_then(|j| j.get("ok"))
                .and_then(Value::as_bool)
                == Some(true),
        truncate_chars(&recovered_result.text, 180),
    );

    // ---- cancelled ----
    let cancelled_session = "session_recovery_cancelled";
    mk_session(&home, cancelled_session, &project, 60000);
    terminal_at = now_ms();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": cancelled_session, "agentName": "coder"}),
    );
    write_agent_lifecycle(
        &home,
        cancelled_session,
        "agent-0",
        terminal_at,
        Some("cancelled"),
    );
    record_agent_call(
        &home,
        cancelled_session,
        Some("agent-0"),
        terminal_at,
        false,
        "cancelled",
        true,
    );
    let recovery = context_status(&home, &mcp_exe, cancelled_session);
    ctx.check_n(
        102,
        recovery.json.is_some() && running_len(&recovery) == 0,
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(103, !has_coder(ctx, cancelled_session), "");

    // ---- error ----
    let error_session = "session_recovery_error";
    mk_session(&home, error_session, &project, 60000);
    terminal_at = now_ms();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": error_session, "agentName": "coder"}),
    );
    write_agent_lifecycle(&home, error_session, "agent-0", terminal_at, Some("error"));
    record_agent_call(
        &home,
        error_session,
        Some("agent-0"),
        terminal_at,
        false,
        "error",
        true,
    );
    let recovery = context_status(&home, &mcp_exe, error_session);
    ctx.check_n(
        104,
        recovery.json.is_some() && running_len(&recovery) == 0,
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(105, !has_coder(ctx, error_session), "");

    // ---- residual missing Stop ----
    let residual_session = "session_recovery_residual";
    mk_session(&home, residual_session, &project, 60000);
    terminal_at = now_ms();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": residual_session, "agentName": "coder"}),
    );
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": residual_session, "agentName": "coder"}),
    );
    write_agent_lifecycle(
        &home,
        residual_session,
        "agent-0",
        terminal_at,
        Some("cancelled"),
    );
    write_agent_lifecycle(
        &home,
        residual_session,
        "agent-1",
        terminal_at + 10,
        Some("completed"),
    );
    record_agent_call(
        &home,
        residual_session,
        Some("agent-0"),
        terminal_at,
        false,
        "cancelled",
        true,
    );
    record_agent_call(
        &home,
        residual_session,
        Some("agent-1"),
        terminal_at + 10,
        false,
        "completed",
        true,
    );
    let _ = ctx.hook(
        "subagent-stop",
        &json!({"session_id": residual_session, "agentName": "coder"}),
    );
    ctx.check_n(
        106,
        !has_coder(ctx, residual_session),
        subagents_json(ctx, residual_session),
    );
    let recovery = context_status(&home, &mcp_exe, residual_session);
    ctx.check_n(
        107,
        recovery.json.is_some() && running_len(&recovery) == 0,
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // ---- real running ----
    let running_session = "session_recovery_running";
    mk_session(&home, running_session, &project, 60000);
    terminal_at = now_ms();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": running_session, "agentName": "coder"}),
    );
    write_agent_lifecycle(&home, running_session, "agent-0", terminal_at, None);
    record_agent_call(
        &home,
        running_session,
        Some("agent-0"),
        terminal_at,
        true,
        "running",
        true,
    );
    let recovery = context_status(&home, &mcp_exe, running_session);
    ctx.check_n(
        108,
        recovery.json.is_some() && running_len(&recovery) > 0,
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(
        109,
        has_coder(ctx, running_session),
        subagents_json(ctx, running_session),
    );
    let running_args = json!({
        "session_id": running_session,
        "handoff_prompt": "真实运行必须拒绝",
        "dry_run": true,
    });
    record_switch_call(&home, running_session, &running_args);
    let running_switch = ctx.mcp(&[tool_call(221, "request_window_switch", running_args)]);
    let running_result = running_switch.tool(221);
    ctx.check_n(
        110,
        running_result.is_error && running_result.text.contains("子代理正在运行"),
        truncate_chars(&running_result.text, 180),
    );

    // ---- background completed ----
    let background_done = "session_recovery_background_done";
    mk_session(&home, background_done, &project, 60000);
    terminal_at = now_ms();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": background_done, "agentName": "coder"}),
    );
    write_agent_lifecycle(
        &home,
        background_done,
        "agent-0",
        terminal_at,
        Some("completed"),
    );
    record_agent_call(
        &home,
        background_done,
        Some("agent-0"),
        terminal_at,
        true,
        "completed",
        true,
    );
    let recovery = context_status(&home, &mcp_exe, background_done);
    ctx.check_n(
        111,
        recovery.json.is_some() && running_len(&recovery) == 0,
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(112, !has_coder(ctx, background_done), "");

    // ---- pending without wire or receipt ----
    let pending_session = "session_recovery_pending";
    mk_session(&home, pending_session, &project, 60000);
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": pending_session, "agentName": "coder"}),
    );
    record_agent_call(
        &home,
        pending_session,
        Some("agent-missing"),
        now_ms(),
        false,
        "completed",
        false,
    );
    let recovery = context_status(&home, &mcp_exe, pending_session);
    ctx.check_n(
        113,
        recovery.json.is_some() && running_len(&recovery) > 0 && has_coder(ctx, pending_session),
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // ---- mixed concurrent ----
    let mixed_session = "session_recovery_mixed";
    mk_session(&home, mixed_session, &project, 60000);
    terminal_at = now_ms();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": mixed_session, "agentName": "coder"}),
    );
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": mixed_session, "agentName": "coder"}),
    );
    write_agent_lifecycle(
        &home,
        mixed_session,
        "agent-0",
        terminal_at,
        Some("completed"),
    );
    write_agent_lifecycle(&home, mixed_session, "agent-1", terminal_at + 10, None);
    record_agent_call(
        &home,
        mixed_session,
        Some("agent-0"),
        terminal_at,
        false,
        "completed",
        true,
    );
    record_agent_call(
        &home,
        mixed_session,
        Some("agent-1"),
        terminal_at + 10,
        false,
        "completed",
        false,
    );
    let recovery = context_status(&home, &mcp_exe, mixed_session);
    ctx.check_n(
        114,
        recovery.json.is_some() && running_len(&recovery) > 0,
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    let mixed_count = ctx
        .load_state()
        .sessions
        .get(mixed_session)
        .and_then(|s| s.subagents.get("coder"))
        .and_then(|v| v.get("count"))
        .and_then(Value::as_f64);
    ctx.check_n(
        115,
        mixed_count == Some(2.0),
        subagents_json(ctx, mixed_session),
    );

    // ---- malformed wire evidence: fail-closed ----
    let malformed_session = "session_recovery_malformed";
    mk_session(&home, malformed_session, &project, 60000);
    terminal_at = now_ms();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": malformed_session, "agentName": "coder"}),
    );
    write_agent_lifecycle(
        &home,
        malformed_session,
        "agent-0",
        terminal_at,
        Some("completed"),
    );
    record_agent_call(
        &home,
        malformed_session,
        Some("agent-0"),
        terminal_at,
        false,
        "completed",
        true,
    );
    let malformed_wire = agent_wire_path(&home, malformed_session, "agent-0");
    if let Ok(mut handle) = std::fs::OpenOptions::new()
        .append(true)
        .open(&malformed_wire)
    {
        use std::io::Write as _;
        let _ = handle.write_all(b"{\"type\":");
    }
    let recovery = context_status(&home, &mcp_exe, malformed_session);
    ctx.check_n(
        116,
        recovery.json.is_some() && running_len(&recovery) > 0 && has_coder(ctx, malformed_session),
        recovery
            .json
            .as_ref()
            .and_then(|j| j.get("subagents_running"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // ---- identity: agentId preferred ----
    let identity_session = "session_recovery_identity";
    mk_session(&home, identity_session, &project, 60000);
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": identity_session, "agentName": "coder", "agentId": "agent-42"}),
    );
    let markers = ctx
        .load_state()
        .sessions
        .get(identity_session)
        .map(|s| s.subagents.clone())
        .unwrap_or_default();
    ctx.check_n(
        117,
        markers.contains_key("agent-42") && !markers.contains_key("coder"),
        Value::Object(markers).to_string(),
    );
    let _ = ctx.hook(
        "subagent-stop",
        &json!({"session_id": identity_session, "agentName": "coder", "agentId": "agent-42"}),
    );
    let after_stop = ctx
        .load_state()
        .sessions
        .get(identity_session)
        .map(|s| s.subagents.clone())
        .unwrap_or_default();
    ctx.check_n(
        118,
        !after_stop.contains_key("agent-42"),
        Value::Object(after_stop).to_string(),
    );

    // ---- recent ended wire no longer active ----
    let recent_ended = "session_recovery_recent_ended";
    mk_session(&home, recent_ended, &project, 60000);
    write_agent_lifecycle(&home, recent_ended, "agent-0", now_ms(), Some("completed"));
    let running = running_subagents(&ctx.paths, recent_ended, None, now_ms());
    ctx.check_n(119, running.is_empty(), format!("{}", running.len()));

    // ---- 2.7 tiered soft reminders ----
    let step_session = "session_step";
    let step_wire = mk_session(&home, step_session, &project, 50000);
    let step1 = ctx.hook("user-prompt-submit", &json!({"session_id": step_session}));
    ctx.check_n(
        120,
        step1.stdout.contains("【必须换窗，不要继续当前任务】")
            && step1.stdout.contains("1. 保存正在修改的文件")
            && step1.stdout.contains("5. 看到 ok:true"),
        truncate_chars(&step1.stdout, 240),
    );
    ctx.check_n(
        121,
        step1.stdout.contains("get_relay_context")
            && step1.stdout.contains("request_window_switch")
            && step1.stdout.contains("defer_handoff"),
        "",
    );
    ctx.check_n(
        122,
        !step1.stdout.contains("暴怒") && !step1.stdout.contains("指责"),
        "",
    );
    let step2 = ctx.hook("user-prompt-submit", &json!({"session_id": step_session}));
    ctx.check_n(123, !step2.stdout.contains("【必须换窗"), "");
    append_pct(&step_wire, 54);
    let step3 = ctx.hook("user-prompt-submit", &json!({"session_id": step_session}));
    ctx.check_n(124, !step3.stdout.contains("【必须换窗"), "");
    append_pct(&step_wire, 55);
    let step4 = ctx.hook("user-prompt-submit", &json!({"session_id": step_session}));
    ctx.check_n(
        125,
        step4.stdout.contains("【必须换窗，不要继续当前任务】"),
        "",
    );
    let step5 = ctx.hook("user-prompt-submit", &json!({"session_id": step_session}));
    ctx.check_n(126, !step5.stdout.contains("【必须换窗"), "");
    append_pct(&step_wire, 60);
    let step6 = ctx.hook("user-prompt-submit", &json!({"session_id": step_session}));
    let step_state = ctx
        .load_state()
        .sessions
        .get(step_session)
        .cloned()
        .unwrap_or_default();
    ctx.check_n(
        127,
        step6.stdout.contains("【必须换窗")
            && step_state.alerts.get_f64("soft_band") == Some(2.0)
            && step_state.alerts.get_f64("soft_count") == Some(3.0)
            && step_state.alerts.get_f64("last_soft_pct") == Some(60.0),
        format!("{:?}", step_state.alerts.fields),
    );
    update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(step_session) {
            x.set_extra("skip_until", Value::from(now_ms() + 600000));
        }
    });
    let step_deferred = ctx.hook("user-prompt-submit", &json!({"session_id": step_session}));
    ctx.check_n(128, !step_deferred.stdout.contains("【必须换窗"), "");
    update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(step_session) {
            x.set_extra("skip_until", Value::from(0));
        }
    });

    // ---- once first tier then escalation and throttle ----
    let stop_step_session = "session_stop_step";
    let stop_step_wire = mk_session(&home, stop_step_session, &project, 50000);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": stop_step_session}),
    );
    let stop_initial = ctx.hook("stop", &json!({"session_id": stop_step_session}));
    let stop_same = ctx.hook("stop", &json!({"session_id": stop_step_session}));
    ctx.check_n(
        129,
        stop_initial.status == Some(2) && stop_same.status == Some(0),
        format!(
            "first={:?} second={:?}",
            stop_initial.status, stop_same.status
        ),
    );
    append_pct(&stop_step_wire, 55);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": stop_step_session}),
    );
    let stop_escalated = ctx.hook("stop", &json!({"session_id": stop_step_session}));
    let stop_throttled = ctx.hook("stop", &json!({"session_id": stop_step_session}));
    ctx.check_n(
        130,
        stop_escalated.status == Some(2),
        format!("exit={:?}", stop_escalated.status),
    );
    ctx.check_n(
        131,
        stop_throttled.status == Some(0),
        format!("exit={:?}", stop_throttled.status),
    );
    update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(stop_step_session) {
            x.alerts.set("last_stop_block_at", now_ms() - 30000);
        }
    });
    let stop_again = ctx.hook("stop", &json!({"session_id": stop_step_session}));
    ctx.check_n(
        132,
        stop_again.status == Some(2) && stop_again.stderr.contains("【必须换窗，不能直接结束】"),
        format!("exit={:?}", stop_again.status),
    );
    let _ = tool_result;
}
