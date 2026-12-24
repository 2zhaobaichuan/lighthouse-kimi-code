mod support;

use serde_json::{Value, json};
use support::*;

fn count_log_prefix(home: &TempHome, prefix: &str) -> usize {
    log_messages(home)
        .iter()
        .filter(|m| m.starts_with(prefix))
        .count()
}

fn has_log(home: &TempHome, exact: &str) -> bool {
    log_messages(home).iter().any(|m| m == exact)
}

#[test]
fn field_dual_write_nested_and_precedence() {
    let home = basic_home("field");
    let project = project_dir(&home);

    let camel = "session_camel";
    mk_session(&home, camel, &project, Some(60000));
    let out = home.run_hook("user-prompt-submit", &json!({"sessionId": camel}));
    assert!(
        out.stdout.contains(&format!("本窗口 session_id={camel}")),
        "camel stdout={}",
        out.stdout
    );
    assert!(home.state().sessions.contains_key(camel));

    let nested = "session_input_data";
    mk_session(&home, nested, &project, Some(60000));
    let out = home.run_hook(
        "user-prompt-submit",
        &json!({"input_data": {"session_id": nested}}),
    );
    assert!(
        out.stdout.contains(&format!("本窗口 session_id={nested}")),
        "input_data stdout={}",
        out.stdout
    );

    let nested2 = "session_inputData";
    mk_session(&home, nested2, &project, Some(60000));
    let out = home.run_hook(
        "user-prompt-submit",
        &json!({"inputData": {"session_id": nested2}}),
    );
    assert!(
        out.stdout.contains(&format!("本窗口 session_id={nested2}")),
        "inputData stdout={}",
        out.stdout
    );

    let top = "session_top";
    let inner = "session_inner";
    mk_session(&home, top, &project, Some(60000));
    mk_session(&home, inner, &project, Some(60000));
    let out = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": top, "input_data": {"session_id": inner}}),
    );
    assert!(
        out.stdout.contains(&format!("本窗口 session_id={top}")),
        "precedence stdout={}",
        out.stdout
    );
    let state = home.state();
    assert!(state.sessions.contains_key(top));
    assert!(
        !state.sessions.contains_key(inner),
        "nested source must not win"
    );

    let snake = "session_snake";
    let camel_other = "session_camel_other";
    mk_session(&home, snake, &project, Some(60000));
    mk_session(&home, camel_other, &project, Some(60000));
    let out = home.run_hook(
        "user-prompt-submit",
        &json!({"sessionId": camel_other, "session_id": snake}),
    );
    assert!(
        out.stdout.contains(&format!("本窗口 session_id={snake}")),
        "names order stdout={}",
        out.stdout
    );
    let state = home.state();
    assert!(state.sessions.contains_key(snake));
    assert!(!state.sessions.contains_key(camel_other));

    let fallback = "session_null_fallback";
    mk_session(&home, fallback, &project, Some(60000));
    let out = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": null, "input_data": {"session_id": fallback}}),
    );
    assert!(
        out.stdout
            .contains(&format!("本窗口 session_id={fallback}")),
        "null fallback stdout={}",
        out.stdout
    );

    let agent_first = "session_agent_priority";
    mk_session(&home, agent_first, &project, Some(60000));
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": agent_first, "agentName": "coder", "agentId": "agent-9"}),
    );
    let state = home.state();
    let subagents = state.sessions.get(agent_first).unwrap().subagents.clone();
    assert!(
        subagents.contains_key("agent-9") && !subagents.contains_key("coder"),
        "agentId priority {subagents:?}"
    );
}

#[test]
fn whitespace_sid_and_subagent_name_defaults() {
    let home = basic_home("sidel");
    let out = home.run_hook("user-prompt-submit", &json!({"session_id": "  "}));
    assert_eq!(out.status, 0);
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(
        has_log(&home, "guard: missing session_id user-prompt-submit"),
        "log={:?}",
        log_messages(&home)
    );
    assert!(!home.state_path().exists(), "state must not be written");

    let project = project_dir(&home);
    let sid = "session_agentname_default";
    mk_session(&home, sid, &project, Some(60000));
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": null}),
    );
    let state = home.state();
    assert!(
        state
            .sessions
            .get(sid)
            .unwrap()
            .subagents
            .contains_key("subagent")
    );
    assert!(
        has_log(&home, &format!("subagent-start {sid} ")),
        "trailing-space log missing: {:?}",
        log_messages(&home)
    );

    let sid2 = "session_agentname_truncate";
    mk_session(&home, sid2, &project, Some(60000));
    let long_name = "a".repeat(130);
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid2, "agentId": long_name}),
    );
    let state2 = home.state();
    let subagents = state2.sessions.get(sid2).unwrap().subagents.clone();
    assert!(
        subagents.contains_key(&"a".repeat(120)),
        "truncated key missing"
    );
    assert!(!subagents.contains_key(&long_name));
}

#[test]
fn post_tool_use_throttles_within_10s() {
    let home = basic_home("ptu");
    let project = project_dir(&home);
    let sid = "session_ptu";
    mk_session(&home, sid, &project, Some(60000));
    let first = home.run_hook("heartbeat", &json!({"session_id": sid}));
    assert_eq!(first.status, 0);
    let state_before = home.state();
    let seen_before = state_before
        .sessions
        .get(sid)
        .and_then(|s| s.get_extra("last_seen"))
        .cloned();
    assert!(seen_before.is_some());

    let throttled = home.run_hook("post-tool-use", &json!({"session_id": sid}));
    assert_eq!(throttled.status, 0);
    assert!(throttled.stdout.is_empty() && throttled.stderr.is_empty());
    let state_after = home.state();
    let seen_after = state_after
        .sessions
        .get(sid)
        .and_then(|s| s.get_extra("last_seen"))
        .cloned();
    assert_eq!(
        seen_before, seen_after,
        "last_seen must stay unchanged under throttle"
    );

    home.update_state(|s| {
        s.extra
            .insert("last_persist".into(), Value::from(now_ms() - 11000));
    });
    let allowed = home.run_hook("post-tool-use", &json!({"session_id": sid}));
    assert_eq!(allowed.status, 0);
    let state3 = home.state();
    let seen3 = state3
        .sessions
        .get(sid)
        .and_then(|s| s.get_extra("last_seen"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let seen1 = seen_before.and_then(|v| v.as_i64()).unwrap_or(0);
    assert!(
        seen3 > seen1,
        "last_seen should advance: {seen1} -> {seen3}"
    );
}

#[test]
fn heartbeat_log_throttle_and_variants() {
    let home = basic_home("hb");
    let project = project_dir(&home);
    let sid = "session_heartbeat";
    let wire = mk_session(&home, sid, &project, Some(60000));

    let _ = home.run_hook("heartbeat", &json!({"session_id": sid}));
    assert!(
        has_log(&home, &format!("heartbeat {sid} 60%")),
        "log={:?}",
        log_messages(&home)
    );
    let state = home.state();
    let log_last = state
        .sessions
        .get(sid)
        .unwrap()
        .get_extra("log_last")
        .cloned();
    assert_eq!(
        log_last.as_ref().and_then(|v| v.get("pct")),
        Some(&json!(60)),
        "log_last={log_last:?}"
    );
    assert!(
        log_last
            .as_ref()
            .and_then(|v| v.get("at"))
            .and_then(Value::as_i64)
            .is_some()
    );

    let prefix = format!("heartbeat {sid} ");
    let _ = home.run_hook("heartbeat", &json!({"session_id": sid}));
    assert_eq!(
        count_log_prefix(&home, &prefix),
        1,
        "same pct must not log twice"
    );

    append_pct(&wire, 61);
    let _ = home.run_hook("heartbeat", &json!({"session_id": sid}));
    assert_eq!(count_log_prefix(&home, &prefix), 2);
    assert!(has_log(&home, &format!("heartbeat {sid} 61%")));

    home.update_state(|s| {
        let sess = s.sessions.get_mut(sid).unwrap();
        let mut ll = serde_json::Map::new();
        ll.insert("pct".into(), json!(61));
        ll.insert("at".into(), json!(now_ms() - 700000));
        sess.set_extra("log_last", Value::Object(ll));
    });
    let _ = home.run_hook("heartbeat", &json!({"session_id": sid}));
    assert_eq!(
        count_log_prefix(&home, &prefix),
        3,
        "10-minute expiry should log again"
    );

    let sid_unknown = "session_hb_unknown_model";
    mk_session_alias(&home, sid_unknown, &project, "no/such-model", Some(90000));
    let _ = home.run_hook("heartbeat", &json!({"session_id": sid_unknown}));
    assert!(
        has_log(
            &home,
            &format!("heartbeat {sid_unknown} unknown (limit unknown: no/such-model)")
        ),
        "log={:?}",
        log_messages(&home)
    );

    let home_na = basic_home("hb-noalias");
    write_text(
        &home_na.path().join("config.toml"),
        "[models.\"other/model\"]\nmodel = \"other/model\"\nmax_context_size = 100_000\n",
    );
    let project_na = project_dir(&home_na);
    let sid_na = "session_hb_no_alias";
    mk_session_alias(&home_na, sid_na, &project_na, "", Some(90000));
    let _ = home_na.run_hook("heartbeat", &json!({"session_id": sid_na}));
    assert!(
        has_log(
            &home_na,
            &format!("heartbeat {sid_na} unknown (limit unknown: no alias)")
        ),
        "log={:?}",
        log_messages(&home_na)
    );

    let sid_stale = "session_hb_stale";
    mk_stale_session(
        &home,
        sid_stale,
        &project,
        60000,
        now_ms() - 400000,
        "test/model",
    );
    let _ = home.run_hook("heartbeat", &json!({"session_id": sid_stale}));
    assert!(
        has_log(&home, &format!("heartbeat {sid_stale} 60% (stale)")),
        "log={:?}",
        log_messages(&home)
    );
}

#[test]
fn activation_status_transitions() {
    let home = basic_home("act");
    let project = project_dir(&home);
    for (sid, initial, expected) in [
        ("session_act_pending", "pending", Some("prompt_seen")),
        ("session_act_delivered", "delivered", Some("prompt_seen")),
        ("session_act_other", "other", None),
    ] {
        mk_session(&home, sid, &project, Some(60000));
        let _ = home.run_hook("heartbeat", &json!({"session_id": sid}));
        home.update_state(|s| {
            s.sessions
                .get_mut(sid)
                .unwrap()
                .set_extra("activation_status", initial);
        });
        let _ = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
        let state = home.state();
        let sess = state.sessions.get(sid).unwrap();
        let val = sess
            .get_extra("activation_status")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        match expected {
            Some(target) => {
                assert_eq!(val.as_deref(), Some(target), "sid={sid}");
                assert!(
                    matches!(
                        sess.get_extra("first_prompt_seen_at"),
                        Some(Value::Number(_))
                    ),
                    "sid={sid} first_prompt_seen_at missing"
                );
            }
            None => {
                assert_eq!(val.as_deref(), Some(initial), "sid={sid}");
                assert_eq!(sess.get_extra("first_prompt_seen_at"), None, "sid={sid}");
            }
        }
    }
}

#[test]
fn registration_error_reported_deduped_and_repaired() {
    let home = basic_home("regerr");
    let project = project_dir(&home);
    let other = home
        .path()
        .join("other-project")
        .to_string_lossy()
        .to_string();
    std::fs::create_dir_all(&other).expect("other");
    let sid = "session_reg_error";
    mk_session(&home, sid, &project, Some(60000));
    let goal_id = default_goal_id(sid);
    home.write_state_json(&json!({
        "version": 3,
        "current": null,
        "sessions": {},
        "goals": { goal_id.clone(): { "project_root": other } },
        "handoffs": [],
    }));
    let expected_msg = format!("目标 {goal_id} 已属于另一个项目目录（{other}），拒绝跨项目串接。");

    let first = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert_eq!(first.status, 0);
    assert!(
        first.stdout.starts_with(&format!("【灯塔目标注册异常】{expected_msg}\n目标身份需修复，但上下文测量与提醒仍继续；不要因本错误停用 Stop 或改读其他目标档案。")),
        "stdout={}",
        first.stdout
    );
    assert!(
        !first.stdout.contains("【灯塔自动生效】"),
        "activation must be suppressed"
    );
    let state = home.state();
    let sess = state.sessions.get(sid).unwrap();
    assert_eq!(
        sess.get_extra("registration_error")
            .and_then(|v| v.as_str()),
        Some(expected_msg.as_str())
    );
    let logged_at = sess
        .get_extra("registration_error_logged_at")
        .and_then(Value::as_i64)
        .expect("logged_at number");
    let expected_log = format!("guard-registration-error: {sid} {expected_msg}");
    assert!(
        has_log(&home, &expected_log),
        "log={:?}",
        log_messages(&home)
    );
    assert_eq!(count_log_prefix(&home, "guard-registration-error:"), 1);

    // Same error within 600s is not logged again.
    let second = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(second.stdout.starts_with("【灯塔目标注册异常】"));
    assert_eq!(
        count_log_prefix(&home, "guard-registration-error:"),
        1,
        "dedupe failed"
    );
    let state2 = home.state();
    assert_eq!(
        state2
            .sessions
            .get(sid)
            .and_then(|s| s.get_extra("registration_error_logged_at"))
            .and_then(Value::as_i64),
        Some(logged_at)
    );

    // Repair: remove the conflicting goal record.
    home.update_state(|s| {
        s.goals.remove(&goal_id);
    });
    let fixed = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert_eq!(fixed.status, 0);
    assert!(
        !fixed.stdout.contains("【灯塔目标注册异常】"),
        "stdout={}",
        fixed.stdout
    );
    let state3 = home.state();
    let sess3 = state3.sessions.get(sid).unwrap();
    assert_eq!(sess3.get_extra("registration_error"), None);
    assert_eq!(sess3.get_extra("registration_error_logged_at"), None);
    let goal = state3.goals.get(&goal_id).expect("goal recreated");
    assert_eq!(goal.get("project_root"), Some(&json!(project)));

    // Resetting id_announced restores the normal activation output.
    home.update_state(|s| {
        s.sessions
            .get_mut(sid)
            .unwrap()
            .set_extra("id_announced", false);
    });
    let normal = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        normal.stdout.contains("【灯塔自动生效】"),
        "stdout={}",
        normal.stdout
    );
}

#[test]
fn disabled_and_excluded_projects_fail_open() {
    let home = basic_home("disabled");
    let project = project_dir(&home);
    let sid = "session_disabled";
    mk_session(&home, sid, &project, Some(60000));
    write_text(
        &std::path::Path::new(&project)
            .join(".lighthouse")
            .join("disabled"),
        "",
    );
    for channel in [
        "heartbeat",
        "post-tool-use",
        "stop",
        "pre-compact",
        "post-compact",
    ] {
        let out = home.run_hook(channel, &json!({"session_id": sid, "tokenCount": 1}));
        assert_eq!(out.status, 0, "{channel}");
        assert!(
            out.stdout.is_empty() && out.stderr.is_empty(),
            "{channel} output"
        );
    }
    assert!(
        !home.state_path().exists(),
        "disabled early-return must not write state"
    );
    let prompt = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert_eq!(prompt.status, 0);
    assert!(
        prompt.stdout.is_empty(),
        "disabled user-prompt stdout={}",
        prompt.stdout
    );
    let state = home.state();
    let sess = state.sessions.get(sid).expect("still registered");
    assert_eq!(sess.get_extra("id_announced"), Some(&json!(false)));
    assert_eq!(sess.alerts.get_bool("soft"), Some(false));

    let home2 = basic_home("excluded");
    let project2 = project_dir(&home2);
    home2.write_config(&json!({"launch": "none", "excluded_paths": [project2]}));
    let sid2 = "session_excluded";
    mk_session(&home2, sid2, &project2, Some(60000));
    let hb = home2.run_hook("heartbeat", &json!({"session_id": sid2}));
    assert_eq!(hb.status, 0);
    assert!(hb.stdout.is_empty() && hb.stderr.is_empty());
    assert!(
        !home2.state_path().exists(),
        "excluded early-return must not write state"
    );
    let prompt2 = home2.run_hook("user-prompt-submit", &json!({"session_id": sid2}));
    assert_eq!(prompt2.status, 0);
    assert!(prompt2.stdout.is_empty());
    assert!(home2.state().sessions.contains_key(sid2));
}

#[test]
fn unknown_channel_registers_and_is_skipped_under_running_subagent() {
    let home = basic_home("unknown");
    let project = project_dir(&home);
    let sid = "session_weird";
    mk_session(&home, sid, &project, Some(60000));
    let out = home.run_hook("weird-channel", &json!({"session_id": sid}));
    assert_eq!(out.status, 0);
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(
        home.state().sessions.contains_key(sid),
        "unknown channel still registers"
    );

    let sid2 = "session_weird_sub";
    mk_session(&home, sid2, &project, Some(60000));
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid2, "agentName": "agent-7"}),
    );
    let out2 = home.run_hook("weird-channel", &json!({"session_id": sid2}));
    assert_eq!(out2.status, 0);
    assert!(out2.stdout.is_empty() && out2.stderr.is_empty());
    assert!(
        has_log(
            &home,
            &format!("skip weird-channel {sid2} subagent running: agent-7")
        ),
        "log={:?}",
        log_messages(&home)
    );
}

#[test]
fn compact_token_parameter_parsing_and_logs() {
    let home = basic_home("compact");
    let project = project_dir(&home);

    let sid1 = "session_pre_num";
    mk_session(&home, sid1, &project, Some(60000));
    let _ = home.run_hook(
        "pre-compact",
        &json!({"session_id": sid1, "tokenCount": 60000}),
    );
    let st1 = home.state();
    assert_eq!(
        st1.sessions
            .get(sid1)
            .unwrap()
            .get_extra("pre_compact_tokens"),
        Some(&json!(60000))
    );
    assert!(has_log(&home, &format!("pre-compact {sid1} tokens= 60000")));

    let sid2 = "session_pre_missing";
    mk_session(&home, sid2, &project, Some(60000));
    let _ = home.run_hook("pre-compact", &json!({"session_id": sid2}));
    let st2 = home.state();
    assert_eq!(
        st2.sessions
            .get(sid2)
            .unwrap()
            .get_extra("pre_compact_tokens"),
        Some(&Value::Null)
    );
    assert!(has_log(&home, &format!("pre-compact {sid2} tokens= ?")));

    let sid3 = "session_pre_string";
    mk_session(&home, sid3, &project, Some(60000));
    let _ = home.run_hook(
        "pre-compact",
        &json!({"session_id": sid3, "token_count": "5000"}),
    );
    let st3 = home.state();
    assert_eq!(
        st3.sessions
            .get(sid3)
            .unwrap()
            .get_extra("pre_compact_tokens"),
        Some(&json!(5000))
    );
    assert!(has_log(&home, &format!("pre-compact {sid3} tokens= 5000")));

    let sid4 = "session_pre_nested";
    mk_session(&home, sid4, &project, Some(60000));
    let _ = home.run_hook(
        "pre-compact",
        &json!({"session_id": sid4, "input_data": {"tokenCount": 7000}}),
    );
    let st4 = home.state();
    assert_eq!(
        st4.sessions
            .get(sid4)
            .unwrap()
            .get_extra("pre_compact_tokens"),
        Some(&json!(7000))
    );

    let sid5 = "session_post_num";
    mk_session(&home, sid5, &project, Some(60000));
    let _ = home.run_hook(
        "post-compact",
        &json!({"session_id": sid5, "estimatedTokenCount": 5000}),
    );
    let st5 = home.state();
    assert_eq!(
        st5.sessions.get(sid5).unwrap().get_extra("tokens_after"),
        Some(&json!(5000))
    );
    assert!(has_log(
        &home,
        &format!("post-compact {sid5} tokens_after= 5000")
    ));

    let sid6 = "session_post_missing";
    mk_session(&home, sid6, &project, Some(60000));
    let _ = home.run_hook("post-compact", &json!({"session_id": sid6}));
    let st6 = home.state();
    assert_eq!(
        st6.sessions.get(sid6).unwrap().get_extra("tokens_after"),
        Some(&Value::Null)
    );
    assert!(has_log(
        &home,
        &format!("post-compact {sid6} tokens_after= ?")
    ));
}

#[test]
fn post_compact_invalidates_measure_and_remeasures() {
    let home = basic_home("postremeasure");
    let project = project_dir(&home);
    let sid = "session_post_remeasure";
    mk_session(&home, sid, &project, Some(60000));
    let p1 = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        p1.stdout.contains("内容已经太多（60%）"),
        "p1 stdout={}",
        p1.stdout
    );
    let st1 = home.state();
    let sess1 = st1.sessions.get(sid).unwrap();
    assert!(sess1.measure.is_some(), "measure cache should be written");
    assert_eq!(sess1.alerts.get_bool("soft"), Some(true));

    let _ = home.run_hook(
        "post-compact",
        &json!({"session_id": sid, "estimatedTokenCount": 5000}),
    );
    let st2 = home.state();
    let sess2 = st2.sessions.get(sid).unwrap();
    assert_eq!(sess2.measure, None, "post-compact clears measure");
    assert_eq!(sess2.alerts.get_bool("soft"), Some(false));

    let p2 = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        p2.stdout.contains("内容已经太多（60%）"),
        "p2 stdout={}",
        p2.stdout
    );
    let st3 = home.state();
    let sess3 = st3.sessions.get(sid).unwrap();
    assert!(
        sess3.measure.is_some(),
        "re-measure should rewrite the cache"
    );
    assert_eq!(sess3.alerts.get_bool("soft"), Some(true));
}

#[test]
fn fall_reset_on_drop_beyond_15_or_below_80pct_threshold() {
    let home = basic_home("fall");
    let project = project_dir(&home);
    let sid = "session_fall_a";
    let wire = mk_session(&home, sid, &project, Some(60000));
    let _ = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    let st1 = home.state();
    let a1 = st1.sessions.get(sid).unwrap().alerts.clone();
    assert_eq!(a1.get_bool("soft"), Some(true));
    assert_eq!(a1.get("soft_band"), Some(&json!(2)));
    append_pct(&wire, 30);
    let p2 = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        !p2.stdout.contains("内容已经太多"),
        "p2 stdout={}",
        p2.stdout
    );
    let st2 = home.state();
    let a2 = st2.sessions.get(sid).unwrap().alerts.clone();
    assert_eq!(a2.get_bool("soft"), Some(false));
    assert_eq!(a2.get_bool("stop"), Some(false));
    assert_eq!(a2.get("soft_band"), Some(&Value::Null));
    assert_eq!(a2.get("last_pct"), Some(&json!(30)));
    assert_eq!(a2.get("last_measure_source"), Some(&json!("measured")));

    let sid2 = "session_fall_b";
    let wire2 = mk_session(&home, sid2, &project, Some(70000));
    let _ = home.run_hook("user-prompt-submit", &json!({"session_id": sid2}));
    home.update_state(|s| {
        let sess = s.sessions.get_mut(sid2).unwrap();
        sess.set_extra("skip_until", now_ms() + 600000);
        sess.alerts.set("last_pct", 70);
        sess.alerts.set("soft", true);
        sess.alerts.set("stop", true);
        sess.alerts.set("soft_band", 2);
        sess.alerts.set("unknown_limit", true);
    });
    append_pct(&wire2, 50);
    let p3 = home.run_hook("user-prompt-submit", &json!({"session_id": sid2}));
    assert!(
        !p3.stdout.contains("内容已经太多"),
        "p3 stdout={}",
        p3.stdout
    );
    let st3 = home.state();
    let a3 = st3.sessions.get(sid2).unwrap().alerts.clone();
    assert_eq!(a3.get_bool("soft"), Some(false));
    assert_eq!(a3.get_bool("stop"), Some(false));
    assert_eq!(a3.get("soft_band"), Some(&Value::Null));
    assert_eq!(a3.get_bool("unknown_limit"), Some(false));
    assert_eq!(a3.get("last_pct"), Some(&json!(50)));
}

#[test]
fn unknown_limit_reminder_sent_once() {
    let home = basic_home("unknownlimit");
    let project = project_dir(&home);
    let sid = "session_unknown_limit";
    mk_session_alias(&home, sid, &project, "no/such-model", Some(250000));
    let p1 = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        p1.stdout.contains("【灯塔换窗助手】无法确认本窗口模型的上限（modelAlias=no/such-model），已测 tokens=250000。"),
        "stdout={}",
        p1.stdout
    );
    assert!(
        p1.stdout.contains(&format!("本窗口会话ID：{sid}")),
        "stdout={}",
        p1.stdout
    );
    assert!(
        p1.stdout
            .contains("① 在 ~/.kimi-code/lighthouse/config.json 设置 \"model_limit\": <数字>；")
    );
    let st = home.state();
    assert_eq!(
        st.sessions
            .get(sid)
            .unwrap()
            .alerts
            .get_bool("unknown_limit"),
        Some(true)
    );
    let p2 = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        !p2.stdout.contains("灯塔换窗助手"),
        "second stdout={}",
        p2.stdout
    );
}

#[test]
fn verbatim_messages_and_log_lines() {
    let home = basic_home("verbatim");
    let project = project_dir(&home);
    let sid = "session_verbatim";
    mk_session(&home, sid, &project, Some(60000));
    let archive = default_archive(&project, &default_goal_id(sid));
    let instructions = [
        "按顺序执行：".to_string(),
        "1. 保存正在修改的文件。".to_string(),
        format!("2. 把当前进度写入本目标的进度档案：{archive}"),
        format!("3. 调用 get_relay_context(session_id=\"{sid}\")。"),
        format!(
            "4. 按返回内容调用 request_window_switch，带上 handoff_prompt 和 session_id=\"{sid}\"。"
        ),
        "5. 看到 ok:true 后，停止本窗口工作。".to_string(),
        "不要只回复“收到”，不要跳过步骤或开始新的任务。".to_string(),
        format!("只有用户明确说“不换窗”时，才调用 defer_handoff(session_id=\"{sid}\")。"),
    ]
    .join("\n");
    let activation = [
        format!("【灯塔】本窗口 session_id={sid}；项目目录={project}。调用 get_context_status / request_window_switch / adopt_handoff / defer_handoff 时请带上这个 session_id，避免多窗口串扰。"),
        format!("【灯塔自动生效】插件已全局启用，无需 init 或 enabled 标记。当前目标ID={}；目标档案={archive}。立即读取该档案并完成验签；若档案不存在，按当前任务创建此目标档案，不得改读项目根或其他目标档案。本回合第一段必须以“灯塔已亮：当前进度＝…，下一步＝…。验签：…”开头。", default_goal_id(sid)),
        "若首条用户消息含【灯塔接力包】：先读其中的目标ID、目标档案、工作线与接管意图；本窗口 session_id 以接力包末尾的投递凭证或本行为准。不要用同项目其他目标的档案代替。".to_string(),
    ]
    .join("\n");
    let soft = [
        "【必须换窗，不要继续当前任务】".to_string(),
        "这个窗口的内容已经太多（60%），需要换到新窗口继续。".to_string(),
        instructions.clone(),
    ]
    .join("\n");
    let p = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert_eq!(p.status, 0);
    assert_eq!(p.stdout, format!("{activation}\n{soft}\n"));
    assert!(
        has_log(&home, &format!("soft-reminder {sid} 60% band=2 count=1")),
        "log={:?}",
        log_messages(&home)
    );

    let stop_msg = [
        "【必须换窗，不能直接结束】".to_string(),
        "这个窗口的内容已经太多（60%），本次结束已被阻止。".to_string(),
        instructions.clone(),
    ]
    .join("\n");
    let s = home.run_hook("stop", &json!({"session_id": sid}));
    assert_eq!(s.status, 2);
    assert_eq!(s.stdout, "");
    assert_eq!(s.stderr, format!("{stop_msg}\n"));
    assert!(
        has_log(&home, &format!("stop-block {sid} 60% band=2 count=1")),
        "log={:?}",
        log_messages(&home)
    );

    let ss = home.run_hook("session-start", &json!({"session_id": sid}));
    assert_eq!(ss.status, 0);
    assert!(ss.stdout.is_empty() && ss.stderr.is_empty());
    assert!(
        has_log(&home, &format!("session-start {sid} {project}")),
        "log={:?}",
        log_messages(&home)
    );

    let se = home.run_hook("session-end", &json!({"session_id": sid}));
    assert_eq!(se.status, 0);
    assert!(
        has_log(&home, &format!("session-end {sid}")),
        "log={:?}",
        log_messages(&home)
    );
    let st_end = home.state();
    assert_eq!(st_end.sessions.get(sid).unwrap().status.as_str(), "ended");
    assert_eq!(st_end.current, None);

    // subagent-start/stop with no agent name: trailing space in the joined log message.
    let sid2 = "session_verbatim_sub";
    mk_session(&home, sid2, &project, Some(60000));
    let _ = home.run_hook("subagent-start", &json!({"session_id": sid2}));
    assert!(
        has_log(&home, &format!("subagent-start {sid2} ")),
        "log={:?}",
        log_messages(&home)
    );
    let _ = home.run_hook("subagent-stop", &json!({"session_id": sid2}));
    assert!(
        has_log(&home, &format!("subagent-stop {sid2} ")),
        "log={:?}",
        log_messages(&home)
    );

    // subagent-recovered line
    let sid3 = "session_verbatim_recover";
    mk_session(&home, sid3, &project, Some(60000));
    let terminal_at = now_ms();
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid3, "agentName": "coder"}),
    );
    write_agent_lifecycle(&home, sid3, "agent-0", terminal_at, Some("completed"));
    record_agent_call(
        &home,
        sid3,
        Some("agent-0"),
        terminal_at,
        false,
        "completed",
        true,
    );
    let _ = home.run_hook("heartbeat", &json!({"session_id": sid3}));
    assert!(
        has_log(&home, &format!("subagent-recovered {sid3} coder")),
        "log={:?}",
        log_messages(&home)
    );

    // config corruption -> guard error (exit 0, empty stdout/stderr)
    let home_bad = basic_home("badcfg");
    write_text(&home_bad.config_path(), "{bad json");
    let bad = home_bad.run_hook("user-prompt-submit", &json!({"session_id": "any"}));
    assert_eq!(bad.status, 0);
    assert!(bad.stdout.is_empty() && bad.stderr.is_empty());
    let expected_prefix = format!(
        "guard error: 灯塔配置不可读或 JSON 损坏：{}（",
        home_bad.config_path().to_string_lossy()
    );
    assert!(
        log_messages(&home_bad)
            .iter()
            .any(|m| m.starts_with(&expected_prefix)
                && m.ends_with("）。为防误开新窗口，已停止按默认配置继续。")),
        "log={:?}",
        log_messages(&home_bad)
    );
    assert!(
        !home_bad.state_path().exists(),
        "config error must not touch state"
    );
}
