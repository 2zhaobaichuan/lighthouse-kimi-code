mod support;

use serde_json::json;
use support::*;

/// Switch through a runtime with the clipboard disabled: these tests exercise handoff
/// recovery, never the real clipboard, so no `clip.exe` or PowerShell fallback runs.
fn switch_no_clipboard(
    paths: &lh_core::Paths,
    args: &serde_json::Value,
) -> lh_core::Result<serde_json::Value> {
    use lh_core::process::{Platform, SYSTEM_RUNNER};
    use lh_core::tools::switch::{SwitchRuntime, tool_request_window_switch_with};
    let runtime = SwitchRuntime {
        platform: Platform::current(),
        runner: &SYSTEM_RUNNER,
        clip_command: "clip.exe",
        clipboard_disabled: true,
    };
    tool_request_window_switch_with(paths, args, &runtime)
}

#[test]
fn t_099_100_101_completed_evidence_clears_and_switch_recovers() {
    let fx = selftest_fixture("rec1");
    let home = &fx.home;
    let sid = "session_recovery_completed";
    mk_session(home, sid, &fx.project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    write_agent_lifecycle(home, sid, "agent-0", terminal_at, Some("completed"));
    record_agent_call(
        home,
        sid,
        Some("agent-0"),
        terminal_at,
        false,
        "completed",
        true,
    );
    let recovery = context_status_json(home, sid);
    assert_eq!(subagents_running_len(&recovery), 0, "099 status={recovery}");
    let st = home.state();
    let has_coder = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("coder"))
        .unwrap_or(true);
    assert!(!has_coder, "100 subagents still present");
    let recovered_args = json!({
        "session_id": sid,
        "handoff_prompt": "回收后允许主会话交班",
        "dry_run": true,
        "required_capabilities": "- 测试能力",
        "user_directives": "- 测试指令",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    record_switch_call(home, sid, &recovered_args);
    match switch_no_clipboard(&home.paths(), &recovered_args) {
        Ok(value) => assert_eq!(value.get("ok"), Some(&json!(true)), "101 value={value}"),
        Err(err) => panic!("101 error={}", err.message()),
    }
}

#[test]
fn t_102_103_cancelled_evidence_clears() {
    let fx = selftest_fixture("rec2");
    let home = &fx.home;
    let sid = "session_recovery_cancelled";
    mk_session(home, sid, &fx.project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    write_agent_lifecycle(home, sid, "agent-0", terminal_at, Some("cancelled"));
    record_agent_call(
        home,
        sid,
        Some("agent-0"),
        terminal_at,
        false,
        "cancelled",
        true,
    );
    let recovery = context_status_json(home, sid);
    assert_eq!(subagents_running_len(&recovery), 0, "102 status={recovery}");
    let st = home.state();
    let has_coder = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("coder"))
        .unwrap_or(true);
    assert!(!has_coder, "103 subagents still present");
}

#[test]
fn t_104_105_error_evidence_clears() {
    let fx = selftest_fixture("rec3");
    let home = &fx.home;
    let sid = "session_recovery_error";
    mk_session(home, sid, &fx.project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    write_agent_lifecycle(home, sid, "agent-0", terminal_at, Some("error"));
    record_agent_call(
        home,
        sid,
        Some("agent-0"),
        terminal_at,
        false,
        "error",
        true,
    );
    let recovery = context_status_json(home, sid);
    assert_eq!(subagents_running_len(&recovery), 0, "104 status={recovery}");
    let st = home.state();
    let has_coder = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("coder"))
        .unwrap_or(true);
    assert!(!has_coder, "105 subagents still present");
}

#[test]
fn t_106_107_residual_missing_stop_recovered() {
    let fx = selftest_fixture("rec4");
    let home = &fx.home;
    let sid = "session_recovery_residual";
    mk_session(home, sid, &fx.project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    write_agent_lifecycle(home, sid, "agent-0", terminal_at, Some("cancelled"));
    write_agent_lifecycle(home, sid, "agent-1", terminal_at + 10, Some("completed"));
    record_agent_call(
        home,
        sid,
        Some("agent-0"),
        terminal_at,
        false,
        "cancelled",
        true,
    );
    record_agent_call(
        home,
        sid,
        Some("agent-1"),
        terminal_at + 10,
        false,
        "completed",
        true,
    );
    let _ = home.run_hook(
        "subagent-stop",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    let st = home.state();
    let has_coder = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("coder"))
        .unwrap_or(true);
    assert!(!has_coder, "106 residual marker still present");
    let recovery = context_status_json(home, sid);
    assert_eq!(subagents_running_len(&recovery), 0, "107 status={recovery}");
}

#[test]
fn t_108_109_110_real_running_stays_blocked() {
    let fx = selftest_fixture("rec5");
    let home = &fx.home;
    let sid = "session_recovery_running";
    mk_session(home, sid, &fx.project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    write_agent_lifecycle(home, sid, "agent-0", terminal_at, None);
    record_agent_call(
        home,
        sid,
        Some("agent-0"),
        terminal_at,
        true,
        "running",
        true,
    );
    let recovery = context_status_json(home, sid);
    assert!(
        subagents_running_len(&recovery) > 0,
        "108 status={recovery}"
    );
    let st = home.state();
    let has_coder = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("coder"))
        .unwrap_or(false);
    assert!(has_coder, "109 marker missing");
    let running_args = json!({
        "session_id": sid,
        "handoff_prompt": "真实运行必须拒绝",
        "dry_run": true,
    });
    record_switch_call(home, sid, &running_args);
    match switch_no_clipboard(&home.paths(), &running_args) {
        Ok(value) => panic!("110 unexpectedly succeeded: {value}"),
        Err(err) => assert!(
            err.message().contains("子代理正在运行"),
            "110 message={}",
            err.message()
        ),
    }
}

#[test]
fn t_111_112_background_completed_recovered_by_wire() {
    let fx = selftest_fixture("rec6");
    let home = &fx.home;
    let sid = "session_recovery_background_done";
    mk_session(home, sid, &fx.project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    write_agent_lifecycle(home, sid, "agent-0", terminal_at, Some("completed"));
    record_agent_call(
        home,
        sid,
        Some("agent-0"),
        terminal_at,
        true,
        "completed",
        true,
    );
    let recovery = context_status_json(home, sid);
    assert_eq!(subagents_running_len(&recovery), 0, "111 status={recovery}");
    let st = home.state();
    let has_coder = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("coder"))
        .unwrap_or(true);
    assert!(!has_coder, "112 stale count retained");
}

#[test]
fn t_113_pending_without_wire_or_receipt_stays_blocked() {
    let fx = selftest_fixture("rec7");
    let home = &fx.home;
    let sid = "session_recovery_pending";
    mk_session(home, sid, &fx.project, Some(60000));
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    record_agent_call(
        home,
        sid,
        Some("agent-missing"),
        now_ms(),
        false,
        "completed",
        false,
    );
    let recovery = context_status_json(home, sid);
    let st = home.state();
    let has_coder = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("coder"))
        .unwrap_or(false);
    assert!(
        subagents_running_len(&recovery) > 0 && has_coder,
        "113 status={recovery} has_coder={has_coder}"
    );
}

#[test]
fn t_114_115_mixed_concurrent_keeps_blocking_and_markers() {
    let fx = selftest_fixture("rec8");
    let home = &fx.home;
    let sid = "session_recovery_mixed";
    mk_session(home, sid, &fx.project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    write_agent_lifecycle(home, sid, "agent-0", terminal_at, Some("completed"));
    write_agent_lifecycle(home, sid, "agent-1", terminal_at + 10, None);
    record_agent_call(
        home,
        sid,
        Some("agent-0"),
        terminal_at,
        false,
        "completed",
        true,
    );
    record_agent_call(
        home,
        sid,
        Some("agent-1"),
        terminal_at + 10,
        false,
        "completed",
        false,
    );
    let recovery = context_status_json(home, sid);
    assert!(
        subagents_running_len(&recovery) > 0,
        "114 status={recovery}"
    );
    let st = home.state();
    let count = st
        .sessions
        .get(sid)
        .and_then(|s| s.subagents.get("coder"))
        .and_then(|m| m.get("count"))
        .cloned();
    assert_eq!(count, Some(json!(2)), "115 count={count:?}");
}

#[test]
fn t_116_malformed_wire_evidence_fails_closed() {
    let fx = selftest_fixture("rec9");
    let home = &fx.home;
    let sid = "session_recovery_malformed";
    mk_session(home, sid, &fx.project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    write_agent_lifecycle(home, sid, "agent-0", terminal_at, Some("completed"));
    record_agent_call(
        home,
        sid,
        Some("agent-0"),
        terminal_at,
        false,
        "completed",
        true,
    );
    append_text(&agent_wire_path(home, sid, "agent-0"), "{\"type\":");
    let recovery = context_status_json(home, sid);
    let st = home.state();
    let has_coder = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("coder"))
        .unwrap_or(false);
    assert!(
        subagents_running_len(&recovery) > 0 && has_coder,
        "116 status={recovery} has_coder={has_coder}"
    );
}

#[test]
fn t_117_118_agent_id_preferred_and_paired() {
    let fx = selftest_fixture("rec10");
    let home = &fx.home;
    let sid = "session_recovery_identity";
    mk_session(home, sid, &fx.project, Some(60000));
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder", "agentId": "agent-42"}),
    );
    let st = home.state();
    let subagents = st
        .sessions
        .get(sid)
        .map(|s| s.subagents.clone())
        .unwrap_or_default();
    assert!(
        subagents.contains_key("agent-42") && !subagents.contains_key("coder"),
        "117 markers={subagents:?}"
    );
    let _ = home.run_hook(
        "subagent-stop",
        &json!({"session_id": sid, "agentName": "coder", "agentId": "agent-42"}),
    );
    let st2 = home.state();
    let remains = st2
        .sessions
        .get(sid)
        .map(|s| s.subagents.contains_key("agent-42"))
        .unwrap_or(false);
    assert!(!remains, "118 agent-42 still present");
}

#[test]
fn t_119_recent_completed_wire_not_active() {
    let fx = selftest_fixture("rec11");
    let home = &fx.home;
    let sid = "session_recovery_recent_ended";
    mk_session(home, sid, &fx.project, Some(60000));
    write_agent_lifecycle(home, sid, "agent-0", now_ms(), Some("completed"));
    let running = lh_core::running_subagents(&home.paths(), sid, None, now_ms());
    assert!(running.is_empty(), "119 running={running:?}");
}
