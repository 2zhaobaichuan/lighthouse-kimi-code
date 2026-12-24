mod support;

use serde_json::json;
use support::*;

const HOOK_SESSION: &str = "session_hook";
const NO_GATE_SESSION: &str = "session_nogate";
const EVENT_CWD: &str = "C:\\Program Files\\Kimi Code";

#[test]
fn t_068_069_no_gate_new_project_injects_and_stop_blocks() {
    let fx = selftest_fixture("s7a");
    let home = &fx.home;
    let g1 = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": NO_GATE_SESSION, "cwd": EVENT_CWD}),
    );
    let no_gate_archive = default_archive(&fx.empty_project, &default_goal_id(NO_GATE_SESSION));
    assert!(
        g1.stdout
            .contains(&format!("本窗口 session_id={NO_GATE_SESSION}")),
        "068 stdout={}",
        g1.stdout
    );
    assert!(g1.stdout.contains("无需 init"), "068 stdout={}", g1.stdout);
    assert!(
        g1.stdout.contains(&no_gate_archive),
        "068 archive={no_gate_archive} stdout={}",
        g1.stdout
    );
    let g2 = home.run_hook("stop", &json!({"session_id": NO_GATE_SESSION}));
    assert_eq!(g2.status, 2, "069 exit={}", g2.status);
}

#[test]
fn t_070_session_start_resets_id_announced() {
    let fx = selftest_fixture("s7b");
    let home = &fx.home;
    home.update_state(|s| {
        s.sessions
            .get_mut(HOOK_SESSION)
            .unwrap()
            .set_extra("id_announced", true);
    });
    let _ = home.run_hook("session-start", &json!({"session_id": HOOK_SESSION}));
    let state = home.state();
    let announced = state
        .sessions
        .get(HOOK_SESSION)
        .unwrap()
        .get_extra("id_announced");
    assert_eq!(
        announced,
        Some(&json!(false)),
        "070 id_announced={announced:?}"
    );
}

#[test]
fn t_071_to_077_first_prompt_injection_reminder_and_second_silent() {
    let fx = selftest_fixture("s7c");
    let home = &fx.home;
    let h1 = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": HOOK_SESSION, "cwd": EVENT_CWD}),
    );
    assert!(
        h1.stdout
            .contains(&format!("本窗口 session_id={HOOK_SESSION}")),
        "071 stdout={}",
        h1.stdout
    );
    assert!(
        h1.stdout.contains("【灯塔自动生效】")
            && h1.stdout.contains("灯塔已亮：当前进度")
            && h1.stdout.contains(lh_core::ARCHIVE_FILENAME),
        "072 stdout={}",
        h1.stdout
    );
    assert!(
        h1.stdout.contains("内容已经太多（60%）") && h1.stdout.contains("request_window_switch"),
        "073 stdout={}",
        h1.stdout
    );
    let st1 = home.state();
    let sess = st1.sessions.get(HOOK_SESSION).expect("session");
    assert_eq!(sess.get_extra("cwd"), Some(&json!(fx.project)), "074 cwd");
    assert_eq!(
        sess.get_extra("cwd_source"),
        Some(&json!("disk")),
        "074 source"
    );
    let hint = sess
        .get_extra("cwd_hint")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(hint.contains("Program Files"), "075 hint={hint}");
    assert_eq!(sess.alerts.get_bool("soft"), Some(true), "076 alerts");
    let h2 = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": HOOK_SESSION, "cwd": EVENT_CWD}),
    );
    assert!(
        !h2.stdout.contains("内容已经太多（60%）"),
        "077 stdout={}",
        h2.stdout
    );
}

#[test]
fn t_078_079_defer_expiry_restores_reminder_and_clears_skip_until() {
    let fx = selftest_fixture("s7d");
    let home = &fx.home;
    let _ = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": HOOK_SESSION, "cwd": EVENT_CWD}),
    );
    home.update_state(|s| {
        let sess = s.sessions.get_mut(HOOK_SESSION).unwrap();
        sess.set_extra("skip_until", now_ms() - 1000);
        sess.alerts.set("soft", true);
    });
    let h2b = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": HOOK_SESSION, "cwd": EVENT_CWD}),
    );
    assert!(
        h2b.stdout.contains("内容已经太多（60%）"),
        "078 stdout={}",
        h2b.stdout
    );
    let state = home.state();
    let skip_until = state
        .sessions
        .get(HOOK_SESSION)
        .and_then(|s| s.get_extra("skip_until"))
        .cloned();
    assert_eq!(skip_until, Some(json!(0)), "079 skip_until={skip_until:?}");
}

#[test]
fn t_080_081_082_stop_blocks_once_then_allows() {
    let fx = selftest_fixture("s7e");
    let home = &fx.home;
    let _ = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": HOOK_SESSION, "cwd": EVENT_CWD}),
    );
    let h3 = home.run_hook("stop", &json!({"session_id": HOOK_SESSION}));
    assert_eq!(h3.status, 2, "080 exit={}", h3.status);
    assert!(
        h3.stderr.contains("defer_handoff") && h3.stderr.contains("request_window_switch"),
        "081 stderr={}",
        h3.stderr
    );
    let h4 = home.run_hook("stop", &json!({"session_id": HOOK_SESSION}));
    assert_eq!(h4.status, 0, "082 exit={}", h4.status);
}

#[test]
fn t_083_084_085_every_turn_blocks_then_throttles_then_blocks_again() {
    let fx = selftest_fixture("s7f");
    let home = &fx.home;
    home.write_config(&json!({"launch": "none", "enforce": "every-turn"}));
    let _ = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": HOOK_SESSION, "cwd": EVENT_CWD}),
    );
    home.update_state(|s| {
        let sess = s.sessions.get_mut(HOOK_SESSION).unwrap();
        sess.alerts.set("last_stop_block_at", 0);
        sess.alerts.set("stop", false);
    });
    let e1 = home.run_hook("stop", &json!({"session_id": HOOK_SESSION}));
    let e2 = home.run_hook("stop", &json!({"session_id": HOOK_SESSION}));
    home.update_state(|s| {
        s.sessions
            .get_mut(HOOK_SESSION)
            .unwrap()
            .alerts
            .set("last_stop_block_at", now_ms() - 30000);
    });
    let e3 = home.run_hook("stop", &json!({"session_id": HOOK_SESSION}));
    assert_eq!(e1.status, 2, "083 exit={}", e1.status);
    assert_eq!(e2.status, 0, "084 exit={}", e2.status);
    assert_eq!(e3.status, 2, "085 exit={}", e3.status);
}

#[test]
fn t_086_to_090_compact_resets_and_session_end_revives() {
    let fx = selftest_fixture("s7g");
    let home = &fx.home;
    let h5 = home.run_hook(
        "post-compact",
        &json!({"session_id": HOOK_SESSION, "estimatedTokenCount": 5000}),
    );
    assert_eq!(h5.status, 0);
    let st5 = home.state();
    let s5 = st5.sessions.get(HOOK_SESSION).unwrap();
    assert_eq!(s5.alerts.get_bool("soft"), Some(false), "086 soft");
    assert_eq!(s5.alerts.get_bool("stop"), Some(false), "086 stop");
    assert_eq!(s5.measure, None, "086 measure");
    assert_eq!(
        s5.get_extra("tokens_after"),
        Some(&json!(5000)),
        "086 tokens_after"
    );

    let h6 = home.run_hook(
        "pre-compact",
        &json!({"session_id": HOOK_SESSION, "tokenCount": 60000}),
    );
    assert_eq!(h6.status, 0);
    let st6 = home.state();
    let s6 = st6.sessions.get(HOOK_SESSION).unwrap();
    assert_eq!(
        s6.get_extra("compaction_pending"),
        Some(&json!(true)),
        "087 pending"
    );
    assert_eq!(s6.alerts.get_bool("soft"), Some(false), "087 soft");

    let h7 = home.run_hook(
        "session-end",
        &json!({"session_id": HOOK_SESSION, "reason": "exit"}),
    );
    assert_eq!(h7.status, 0);
    let st7 = home.state();
    assert_eq!(
        st7.sessions.get(HOOK_SESSION).unwrap().status.as_str(),
        "ended",
        "088 status"
    );

    let h8 = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": HOOK_SESSION, "cwd": EVENT_CWD}),
    );
    let st8 = home.state();
    let s8 = st8.sessions.get(HOOK_SESSION).unwrap();
    assert_eq!(s8.status.as_str(), "active", "089 status");
    assert_eq!(s8.alerts.get_bool("soft"), Some(true), "089 soft");
    assert!(
        h8.stdout
            .contains(&format!("本窗口 session_id={HOOK_SESSION}")),
        "090 stdout={}",
        h8.stdout
    );
}

#[test]
fn t_091_to_098_subagent_isolation_lifecycle() {
    let fx = selftest_fixture("s7h");
    let home = &fx.home;
    home.update_state(|s| {
        let sess = s.sessions.get_mut(HOOK_SESSION).unwrap();
        sess.alerts = lh_core::Alerts::default();
        sess.set_extra("id_announced", false);
    });

    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": HOOK_SESSION, "agentName": "agent-99"}),
    );
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": HOOK_SESSION, "agentName": "agent-99"}),
    );
    let st_dup = home.state();
    let marker = st_dup
        .sessions
        .get(HOOK_SESSION)
        .and_then(|s| s.subagents.get("agent-99"))
        .cloned();
    assert_eq!(
        marker.as_ref().and_then(|m| m.get("count")),
        Some(&json!(2)),
        "091 markers={marker:?}"
    );
    let _ = home.run_hook(
        "subagent-stop",
        &json!({"session_id": HOOK_SESSION, "agentName": "agent-99"}),
    );
    let st_dup1 = home.state();
    let marker1 = st_dup1
        .sessions
        .get(HOOK_SESSION)
        .and_then(|s| s.subagents.get("agent-99"))
        .cloned();
    assert_eq!(
        marker1.as_ref().and_then(|m| m.get("count")),
        Some(&json!(1)),
        "092 markers={marker1:?}"
    );
    let _ = home.run_hook(
        "subagent-stop",
        &json!({"session_id": HOOK_SESSION, "agentName": "agent-99"}),
    );
    let st_dup0 = home.state();
    let marker0 = st_dup0
        .sessions
        .get(HOOK_SESSION)
        .and_then(|s| s.subagents.get("agent-99"));
    assert!(marker0.is_none(), "093 marker={marker0:?}");

    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": HOOK_SESSION, "agentName": "agent-99"}),
    );
    let st_sa1 = home.state();
    assert!(
        st_sa1
            .sessions
            .get(HOOK_SESSION)
            .map(|s| s.subagents.contains_key("agent-99"))
            .unwrap_or(false),
        "094 markers missing"
    );
    let sa2 = home.run_hook("stop", &json!({"session_id": HOOK_SESSION}));
    assert_eq!(sa2.status, 0, "095 exit={}", sa2.status);
    assert!(
        home.monitor_log().contains(&format!(
            "skip stop {HOOK_SESSION} subagent running: agent-99"
        )),
        "095 log={}",
        home.monitor_log()
    );
    let sa3 = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": HOOK_SESSION, "cwd": EVENT_CWD}),
    );
    assert!(
        sa3.stdout
            .contains(&format!("本窗口 session_id={HOOK_SESSION}")),
        "096 stdout={}",
        sa3.stdout
    );
    let _ = home.run_hook(
        "subagent-stop",
        &json!({"session_id": HOOK_SESSION, "agentName": "agent-99"}),
    );
    let st_sa4 = home.state();
    let after = st_sa4
        .sessions
        .get(HOOK_SESSION)
        .map(|s| s.subagents.contains_key("agent-99"));
    assert_eq!(after, Some(false), "097 marker still present");
    let sa5 = home.run_hook("stop", &json!({"session_id": HOOK_SESSION}));
    assert_eq!(sa5.status, 2, "098 exit={}", sa5.status);
}
