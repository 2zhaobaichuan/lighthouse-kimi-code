mod support;

use serde_json::{Value, json};
use support::{
    TempHome, add_registered_session, agent_wire_path, archive_path_in, archive_text,
    caller_fixture, default_archive, default_goal_id, mk_session, now_ms, record_adopt_call,
    record_switch_call, sess_entry, tool_call, write_text,
};

const RELAY_SESSION: &str = "session_nested_relay_read";
const REQUEST_SESSION: &str = "session_nested_request";

fn registered_session_state(cwd: &str, now: i64) -> Value {
    let mut entry = sess_entry(now);
    let obj = entry.as_object_mut().unwrap();
    obj.insert("cwd".into(), json!(cwd));
    obj.insert("cwd_source".into(), json!("disk"));
    obj.insert("subagents".into(), json!({}));
    entry
}

#[test]
fn t10_nested_root_relay_and_explicit_migration() {
    let home = TempHome::new("t10nested");
    home.write_config(&json!({"launch": "none"}));
    write_text(&home.path().join("config.toml"), support::CONFIG_TOML);
    let parent = home.path().join("nested-parent");
    let parent_s = parent.to_string_lossy().to_string();
    write_text(
        &parent.join(lh_core::ARCHIVE_FILENAME),
        &archive_text("父项目"),
    );
    let relay_child = parent.join("项目目录").join("relay-child");
    let request_child = parent.join("项目目录").join("request-child");
    std::fs::create_dir_all(&relay_child).unwrap();
    std::fs::create_dir_all(&request_child).unwrap();
    let relay_child_s = relay_child.to_string_lossy().to_string();
    let request_child_s = request_child.to_string_lossy().to_string();
    mk_session(&home, RELAY_SESSION, &relay_child_s, Some(1000));
    mk_session(&home, REQUEST_SESSION, &request_child_s, Some(1000));

    let gid_relay = default_goal_id(RELAY_SESSION);
    let gid_request = default_goal_id(REQUEST_SESSION);
    let now = now_ms();
    home.update_state(|s| {
        s["sessions"] = json!({});
        s["goals"] = json!({});
        s["handoffs"] = json!([]);
        s["sessions"][RELAY_SESSION] = registered_session_state(&relay_child_s, now);
        s["sessions"][RELAY_SESSION]["goal_id"] = json!(gid_relay);
        s["sessions"][RELAY_SESSION]["goal_archive"] = json!(default_archive(&parent_s, &gid_relay));
        s["goals"][&gid_relay] = json!({
            "id": gid_relay,
            "project_root": parent_s,
            "title": null,
            "objective": null,
            "archive_path": default_archive(&parent_s, &gid_relay),
            "created_at": now, "updated_at": now, "last_session_id": RELAY_SESSION, "status": "active",
        });
        s["sessions"][REQUEST_SESSION] = registered_session_state(&request_child_s, now);
        s["sessions"][REQUEST_SESSION]["goal_id"] = json!(gid_request);
        s["sessions"][REQUEST_SESSION]["goal_archive"] = json!(default_archive(&parent_s, &gid_request));
        s["goals"][&gid_request] = json!({
            "id": gid_request,
            "project_root": parent_s,
            "title": null,
            "objective": null,
            "archive_path": default_archive(&parent_s, &gid_request),
            "created_at": now, "updated_at": now, "last_session_id": REQUEST_SESSION, "status": "active",
        });
        s["current"] = json!(RELAY_SESSION);
    });
    let relay_archive = archive_path_in(&relay_child_s);
    write_text(
        std::path::Path::new(&relay_archive),
        &archive_text("直接读档迁移"),
    );
    write_text(
        &request_child.join(lh_core::ARCHIVE_FILENAME),
        &archive_text("显式子项目根"),
    );
    let explicit_archive = request_child.join("explicit-goal.md");
    write_text(&explicit_archive, &archive_text("显式子项目档案"));
    let explicit_archive_s = explicit_archive.to_string_lossy().to_string();

    // 235: get_relay_context auto-collapses the old parent root
    let relay_run = home.run_mcp(&[tool_call(
        1701,
        "get_relay_context",
        json!({"session_id": RELAY_SESSION}),
    )]);
    let relay_result = relay_run.tool(1701);
    assert!(!relay_result.is_error, "{}", relay_result.text);
    let rj = relay_result.json.unwrap();
    assert_eq!(rj["project_root"], json!(relay_child_s));
    assert_eq!(rj["archive_path"], json!(relay_archive));
    assert_eq!(rj["archive_exists"], json!(true));
    assert_eq!(rj["goal"]["project_root"], json!(relay_child_s));
    assert_eq!(rj["goal"]["archive_path"], json!(relay_archive));
    assert!(
        rj["sections"]["user_directives"]
            .as_str()
            .unwrap()
            .contains("直接读档迁移")
    );
    let after_relay = home.state();
    assert_eq!(
        after_relay.goals[&gid_relay].get("project_root"),
        Some(&json!(relay_child_s))
    );
    assert_eq!(
        after_relay.goals[&gid_relay].get("archive_path"),
        Some(&json!(relay_archive))
    );
    assert_eq!(
        after_relay.sessions[RELAY_SESSION].get_extra("goal_archive"),
        Some(&json!(relay_archive))
    );

    // 236: explicit in-project archive allows migration from parent root to child root
    let nested_args = json!({
        "session_id": REQUEST_SESSION,
        "handoff_prompt": "显式迁移到子项目",
        "goal_archive": explicit_archive_s,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    record_switch_call(&home, REQUEST_SESSION, &nested_args);
    let nested_run = home.run_mcp(&[tool_call(1702, "request_window_switch", nested_args)]);
    let nested_result = nested_run.tool(1702);
    assert!(!nested_result.is_error, "{}", nested_result.text);
    let nj = nested_result.json.unwrap();
    assert_eq!(nj["goal"]["project_root"], json!(request_child_s));
    assert_eq!(nj["goal"]["archive_path"], json!(explicit_archive_s));
    assert_eq!(nj["dry_run"], json!(true));
    // 237: dry-run leaves the formal goal state untouched
    let state_after_dry = home.state();
    assert_eq!(
        state_after_dry.goals[&gid_request].get("project_root"),
        Some(&json!(parent_s))
    );
    assert_eq!(
        state_after_dry.goals[&gid_request].get("archive_path"),
        Some(&json!(default_archive(&parent_s, &gid_request)))
    );
    assert_eq!(
        state_after_dry.sessions[REQUEST_SESSION].get_extra("goal_archive"),
        Some(&json!(default_archive(&parent_s, &gid_request)))
    );

    // 238: relative goal_archive resolves inside the child project
    let relative_args = json!({
        "session_id": REQUEST_SESSION,
        "handoff_prompt": "相对路径显式迁移",
        "goal_archive": "explicit-goal.md",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    record_switch_call(&home, REQUEST_SESSION, &relative_args);
    let relative_run = home.run_mcp(&[tool_call(1707, "request_window_switch", relative_args)]);
    let relative_result = relative_run.tool(1707);
    assert!(!relative_result.is_error, "{}", relative_result.text);
    let rj2 = relative_result.json.unwrap();
    assert_eq!(rj2["goal"]["archive_path"], json!(explicit_archive_s));
    assert_eq!(rj2["goal"]["project_root"], json!(request_child_s));
}

struct AdoptHome {
    home: TempHome,
    child: String,
    source: String,
}

const ADOPT_SOURCE: &str = "session_adopt_source";

fn adopt_home(tag: &str) -> AdoptHome {
    let home = TempHome::new(tag);
    home.write_config(&json!({"launch": "none"}));
    write_text(&home.path().join("config.toml"), support::CONFIG_TOML);
    let child = home.path().join("adopt-parent").join("child");
    std::fs::create_dir_all(&child).unwrap();
    let child_s = child.to_string_lossy().to_string();
    write_text(
        &child.join(lh_core::ARCHIVE_FILENAME),
        &archive_text("子项目"),
    );
    mk_session(&home, ADOPT_SOURCE, &child_s, Some(1000));
    add_registered_session(&home, ADOPT_SOURCE, &child_s);
    AdoptHome {
        home,
        child: child_s,
        source: ADOPT_SOURCE.to_string(),
    }
}

fn add_target(env: &AdoptHome, target: &str) -> String {
    mk_session(&env.home, target, &env.child, Some(1000));
    add_registered_session(&env.home, target, &env.child);
    default_archive(&env.child, &default_goal_id(target))
}

fn push_handoff(home: &TempHome, record: Value) {
    home.update_state(|s| {
        s["handoffs"].as_array_mut().expect("handoffs").push(record);
    });
}

#[test]
fn host_existing_248_249_adopt_inherits_goal_and_collapses_source() {
    let env = adopt_home("adopt248");
    let home = &env.home;
    let target = "session_manual_target";
    let _target_archive = add_target(&env, target);
    let manual_archive = std::path::Path::new(&env.child)
        .join(".lighthouse")
        .join("goals")
        .join("manual-goal.md");
    write_text(&manual_archive, &archive_text("人工接力目标"));
    let manual_archive_s = manual_archive.to_string_lossy().to_string();
    push_handoff(
        home,
        json!({
            "id": "h_manual_verified",
            "from": env.source,
            "to": null,
            "cwd": env.child,
            "project_root": env.child,
            "goal_id": "goal_manual_verified",
            "goal_title": "人工接力目标",
            "goal_objective": "验证人工接力绑定",
            "goal_archive": manual_archive_s,
            "at": now_ms(),
            "method": "api",
            "status": "failed",
            "error": "旧会话未配置模型（agent_config.model 为空），拒绝裸跑新会话；创建前失败",
        }),
    );
    home.update_state(|s| {
        s["current"] = json!(env.source);
    });
    let adopt_args = json!({
        "session_id": target,
        "handoff_id": "h_manual_verified",
        "goal_id": "goal_manual_verified",
    });
    record_adopt_call(home, target, &adopt_args);
    let run = home.run_mcp(&[tool_call(1704, "adopt_handoff", adopt_args)]);
    let out = run.tool(1704);
    assert!(!out.is_error, "{}", out.text);
    let j = out.json.clone().unwrap();
    assert_eq!(j["ok"], json!(true),);
    assert_eq!(j["session_id"], json!(target));
    assert_eq!(j["handoff_id"], json!("h_manual_verified"));
    assert_eq!(j["source_session"], json!(env.source));
    assert_eq!(j["source_status"], json!("handed_off"));
    assert_eq!(j["project_root"], json!(env.child));
    assert_eq!(j["goal"]["id"], json!("goal_manual_verified"));
    assert_eq!(j["goal"]["title"], json!("人工接力目标"));
    assert_eq!(j["goal"]["objective"], json!("验证人工接力绑定"));
    assert_eq!(j["goal"]["archive_path"], json!(manual_archive_s));
    assert_eq!(j["archive_path"], json!(manual_archive_s));
    assert_eq!(j["record_updated"], json!(false));
    assert_eq!(
        j["warnings"],
        json!(["审计记录未更新：无审计记录路径；目标绑定已写入 state，请以 state 为准。"])
    );
    assert_eq!(
        j["next_steps"],
        json!([
            "目标身份已与真实交接记录对齐；现在读取返回的 archive_path 并按现实验签。",
            "若自动交班曾失败，本工具只绑定人工新窗口，不会重放创建请求或执行审计记录。",
            "审计记录未更新：无审计记录路径；目标绑定已写入 state，请以 state 为准。"
        ])
    );

    let state = home.state();
    assert_eq!(
        state.sessions[target].get_extra("goal_id"),
        Some(&json!("goal_manual_verified"))
    );
    assert_eq!(
        state.sessions[target].get_extra("goal_archive"),
        Some(&json!(manual_archive_s))
    );
    assert_eq!(
        state.sessions[target].get_extra("handoff_id"),
        Some(&json!("h_manual_verified"))
    );
    assert_eq!(
        state.sessions[target].get_extra("activation_status"),
        Some(&json!("prompt_seen"))
    );
    let rec = state
        .handoffs
        .iter()
        .find(|h| h.get("id") == Some(&json!("h_manual_verified")))
        .expect("handoff");
    assert_eq!(rec.get("to"), Some(&json!(target)));
    let manual = rec.get("manual_adoption").expect("manual_adoption");
    assert_eq!(manual.get("from_status"), Some(&json!("failed")));
    assert_eq!(manual.get("previous_to"), Some(&Value::Null));
    assert!(manual.get("at").and_then(Value::as_f64).unwrap() > 0.0);
    let goal = &state.goals["goal_manual_verified"];
    assert_eq!(goal.get("project_root"), Some(&json!(env.child)));
    assert_eq!(goal.get("archive_path"), Some(&json!(manual_archive_s)));
    assert_eq!(goal.get("title"), Some(&json!("人工接力目标")));
    assert_eq!(goal.get("objective"), Some(&json!("验证人工接力绑定")));
    assert_eq!(goal.get("last_session_id"), Some(&json!(target)));
    assert_eq!(state.sessions[&env.source].status.as_str(), "handed_off");
    assert_eq!(
        state.sessions[&env.source].get_extra("handoff_owner"),
        Some(&json!("h_manual_verified"))
    );
    assert_eq!(state.current.as_deref(), Some(target));
}

#[test]
fn host_existing_250_forged_handoff_id_rejected() {
    let env = adopt_home("adopt250");
    let home = &env.home;
    let target = "session_manual_forged";
    let _archive = add_target(&env, target);
    let args = json!({
        "session_id": target,
        "handoff_id": "h_not_in_state",
        "goal_id": "goal_manual_verified",
    });
    record_adopt_call(home, target, &args);
    let run = home.run_mcp(&[tool_call(1705, "adopt_handoff", args)]);
    let out = run.tool(1705);
    assert!(out.is_error, "{}", out.text);
    assert_eq!(
        out.text,
        "交接 h_not_in_state 不在助手状态里；静态签名或手写文件不能代替真实交接记录。"
    );
    let state = home.state();
    assert_eq!(
        state.sessions[target].get_extra("goal_id"),
        Some(&json!(default_goal_id(target)))
    );
    assert!(state.handoffs.is_empty());
}

#[test]
fn host_existing_251_concurrent_adopt_single_winner() {
    let env = adopt_home("adopt251");
    let home = &env.home;
    let target = "session_adopt_race_target";
    let _archive = add_target(&env, target);
    let ids = ["h_adopt_race_1", "h_adopt_race_2"];
    for (index, id) in ids.iter().enumerate() {
        let goal_id = format!("goal_adopt_race_{}", index + 1);
        push_handoff(
            home,
            json!({
                "id": id,
                "from": if index == 0 { env.source.as_str() } else { RELAY_SESSION },
                "to": null,
                "cwd": env.child,
                "project_root": env.child,
                "goal_id": goal_id,
                "goal_title": format!("并发人工目标{}", index + 1),
                "goal_objective": "验证并发绑定",
                "goal_archive": default_archive(&env.child, &goal_id),
                "at": now_ms(),
                "method": "api",
                "status": "failed",
                "launch_outcome": "not_created",
            }),
        );
    }
    let args: Vec<Value> = ids
        .iter()
        .map(|id| json!({"session_id": target, "handoff_id": id}))
        .collect();
    for a in &args {
        record_adopt_call(home, target, a);
    }
    let results = std::thread::scope(|scope| {
        let h1 = scope.spawn(|| home.run_mcp(&[tool_call(1708, "adopt_handoff", args[0].clone())]));
        let h2 = scope.spawn(|| home.run_mcp(&[tool_call(1709, "adopt_handoff", args[1].clone())]));
        let r1 = h1.join().expect("thread 1");
        let r2 = h2.join().expect("thread 2");
        vec![r1.tool(1708), r2.tool(1709)]
    });
    let successes = results.iter().filter(|r| !r.is_error).count();
    let failures = results.iter().filter(|r| r.is_error).count();
    assert_eq!(
        successes,
        1,
        "{:?}",
        results.iter().map(|r| &r.text).collect::<Vec<_>>()
    );
    assert_eq!(failures, 1);
    let failed = results.iter().find(|r| r.is_error).unwrap();
    assert!(
        failed.text.contains("当前会话已接收另一交接")
            || failed.text.contains("当前会话已绑定另一交接"),
        "{}",
        failed.text
    );
    let state = home.state();
    let adopted_count = state
        .handoffs
        .iter()
        .filter(|h| h.get("to") == Some(&json!(target)))
        .count();
    assert_eq!(adopted_count, 1);
    let session_goal = state.sessions[target]
        .get_extra("goal_id")
        .cloned()
        .unwrap();
    assert!(
        session_goal == json!("goal_adopt_race_1") || session_goal == json!("goal_adopt_race_2")
    );
}

#[test]
fn host_existing_252_253_substantive_and_unreadable_default_archive() {
    let env = adopt_home("adopt252");
    let home = &env.home;
    let substantive_target = "session_adopt_substantive";
    let substantive_archive = add_target(&env, substantive_target);
    write_text(
        std::path::Path::new(&substantive_archive),
        "# 当前窗口已有独立工作\n",
    );
    push_handoff(
        home,
        json!({
            "id": "h_adopt_substantive",
            "from": env.source,
            "to": null,
            "cwd": env.child,
            "project_root": env.child,
            "goal_id": "goal_adopt_substantive",
            "goal_title": "不得覆盖现有工作",
            "goal_objective": "验证实质档案保护",
            "goal_archive": default_archive(&env.child, "goal_adopt_substantive"),
            "at": now_ms(),
            "method": "api",
            "status": "failed",
            "launch_outcome": "not_created",
        }),
    );
    let args = json!({"session_id": substantive_target, "handoff_id": "h_adopt_substantive"});
    record_adopt_call(home, substantive_target, &args);
    let run = home.run_mcp(&[tool_call(1710, "adopt_handoff", args)]);
    let out = run.tool(1710);
    assert!(out.is_error, "{}", out.text);
    assert!(out.text.contains("实质档案"), "{}", out.text);
    assert_eq!(
        out.text,
        format!(
            "当前默认目标已有实质档案 {substantive_archive}，拒绝自动覆盖；请先由用户裁决保留或合并。"
        )
    );
    let state = home.state();
    assert_eq!(
        state.sessions[substantive_target].get_extra("goal_id"),
        Some(&json!(default_goal_id(substantive_target)))
    );
    let rec = state
        .handoffs
        .iter()
        .find(|h| h.get("id") == Some(&json!("h_adopt_substantive")))
        .unwrap();
    assert_eq!(rec.get("to"), Some(&Value::Null));

    let unreadable_target = "session_adopt_unreadable_archive";
    let unreadable_archive = add_target(&env, unreadable_target);
    std::fs::create_dir_all(&unreadable_archive).expect("directory at archive path");
    push_handoff(
        home,
        json!({
            "id": "h_adopt_unreadable",
            "from": env.source,
            "to": null,
            "cwd": env.child,
            "project_root": env.child,
            "goal_id": "goal_adopt_unreadable",
            "goal_title": "读取异常不得当作不存在",
            "goal_objective": "验证 fail-closed",
            "goal_archive": default_archive(&env.child, "goal_adopt_unreadable"),
            "at": now_ms(),
            "method": "api",
            "status": "failed",
            "launch_outcome": "not_created",
        }),
    );
    let args2 = json!({"session_id": unreadable_target, "handoff_id": "h_adopt_unreadable"});
    record_adopt_call(home, unreadable_target, &args2);
    let run2 = home.run_mcp(&[tool_call(1711, "adopt_handoff", args2)]);
    let out2 = run2.tool(1711);
    assert!(out2.is_error, "{}", out2.text);
    assert!(out2.text.contains("无法读取"), "{}", out2.text);
    assert!(out2.text.contains(&unreadable_archive), "{}", out2.text);
    assert!(out2.text.contains("拒绝将其当作不存在"), "{}", out2.text);
    let state2 = home.state();
    assert_eq!(
        state2.sessions[unreadable_target].get_extra("goal_id"),
        Some(&json!(default_goal_id(unreadable_target)))
    );
}

#[test]
fn host_existing_254_delayed_proof_bounded_wait() {
    let env = adopt_home("adopt254");
    let home = &env.home;
    let race_session = "session_caller_race";
    let _archive = add_target(&env, race_session);
    let race_args = json!({
        "session_id": race_session,
        "handoff_prompt": "主会话凭据延迟落盘",
        "dry_run": true,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    // Real host order: Pre provenance (with tool_call_id) lands before MCP tools/call starts;
    // main wire tool.call flushes asynchronously 150ms later and is found by bounded retry.
    let race_tcid = caller_fixture::record_pre_only(
        &home.paths(),
        race_session,
        &caller_fixture::default_cwd_for_home(home.path()),
        "request_window_switch",
        &race_args,
        now_ms(),
    );
    let result = std::thread::scope(|scope| {
        let home_ref = home;
        let args_ref = race_args.clone();
        let runner = scope
            .spawn(move || home_ref.run_mcp(&[tool_call(1706, "request_window_switch", args_ref)]));
        std::thread::sleep(std::time::Duration::from_millis(150));
        caller_fixture::append_wire_tool_call_for_tcid(
            &agent_wire_path(home, race_session, "main"),
            "main",
            "request_window_switch",
            &race_args,
            &race_tcid,
            now_ms(),
        );
        runner.join().expect("runner thread")
    });
    let out = result.tool(1706);
    assert!(!out.is_error, "{}", out.text);
    let j = out.json.unwrap();
    assert_eq!(j["caller_agent"], json!("main"));
    assert_eq!(j["dry_run"], json!(true));
}

#[test]
fn adopt_handoff_failure_branches() {
    let env = adopt_home("adoptfail");
    let home = &env.home;
    let target = "session_branch_target";
    add_target(&env, target);
    let other_root = home.path().join("other-project");
    std::fs::create_dir_all(&other_root).unwrap();
    let other_root_s = other_root.to_string_lossy().to_string();
    let now = now_ms();
    let base = |id: &str, goal_id: Value, status: &str| {
        json!({
            "id": id,
            "from": env.source,
            "to": null,
            "cwd": env.child,
            "project_root": env.child,
            "goal_id": goal_id,
            "at": now,
            "method": "api",
            "status": status,
        })
    };
    let mut h_goal_x = base("h_goal_x", json!("goal_x"), "launched");
    h_goal_x["goal_title"] = json!("X");
    let mut h_no_goal = base("h_no_goal", Value::Null, "failed");
    h_no_goal["launch_outcome"] = json!("not_created");
    let mut h_taken = base("h_taken", json!("goal_taken"), "launched");
    h_taken["to"] = json!("session_other");
    let mut h_unknown = base("h_unknown_outcome", json!("goal_unknown"), "failed");
    h_unknown["error"] = json!("boom");
    h_unknown["launch_outcome"] = json!("needs_recovery");
    let mut h_legacy = base("h_legacy_error", json!("goal_legacy"), "failed");
    h_legacy["error"] =
        json!("旧会话未配置模型（agent_config.model 为空），拒绝裸跑新会话；创建前失败");
    let mut h_legacy_re = base("h_legacy_regex", json!("goal_legacy2"), "failed");
    h_legacy_re["error"] = json!("agent_config.model 值为空");
    let mut h_not_created = base("h_not_created", json!("goal_nc"), "failed");
    h_not_created["launch_outcome"] = json!("not_created");
    let h_preparing = base("h_preparing", json!("goal_prep"), "preparing");
    let mut h_cross = base("h_cross", json!("goal_cross"), "failed");
    h_cross["launch_outcome"] = json!("not_created");
    h_cross["project_root"] = json!(other_root_s);
    h_cross["cwd"] = json!(other_root_s);
    for record in [
        h_goal_x,
        h_no_goal,
        h_taken,
        h_unknown,
        h_legacy,
        h_legacy_re,
        h_not_created,
        h_preparing,
        h_cross,
    ] {
        push_handoff(home, record);
    }

    let run = home.run_mcp(&[
        tool_call(1, "adopt_handoff", json!({"session_id": target})),
        tool_call(
            2,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_ghost"}),
        ),
        tool_call(
            3,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_goal_x", "goal_id": "goal_y"}),
        ),
        tool_call(
            4,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_no_goal"}),
        ),
        tool_call(
            5,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_taken"}),
        ),
        tool_call(
            6,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_unknown_outcome"}),
        ),
        tool_call(
            7,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_preparing"}),
        ),
        tool_call(
            8,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_cross"}),
        ),
        tool_call(
            9,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_legacy_error"}),
        ),
        tool_call(
            10,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_legacy_regex"}),
        ),
        tool_call(
            11,
            "adopt_handoff",
            json!({"session_id": target, "handoff_id": "h_not_created"}),
        ),
        tool_call(12, "adopt_handoff", json!({})),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);

    let expect_error = |id: i64, needle: &str| {
        let out = run.tool(id);
        assert!(out.is_error, "id={id} expected error, got {}", out.text);
        assert!(
            out.text.contains(needle),
            "id={id} missing `{needle}`: {}",
            out.text
        );
        out.text
    };
    assert_eq!(
        expect_error(1, "人工接力绑定必须传 handoff_id"),
        "人工接力绑定必须传 handoff_id；不要凭目标名或时间猜交接身份。"
    );
    assert_eq!(
        expect_error(2, "不在助手状态里"),
        "交接 h_ghost 不在助手状态里；静态签名或手写文件不能代替真实交接记录。"
    );
    assert_eq!(
        expect_error(3, "与传入 goal_id=goal_y 不符"),
        "交接 h_goal_x 属于目标 goal_x，与传入 goal_id=goal_y 不符。"
    );
    assert_eq!(
        expect_error(4, "没有目标身份"),
        "交接 h_no_goal 没有目标身份，不能用于人工接力绑定。"
    );
    assert_eq!(
        expect_error(
            5,
            "已由会话 session_other 接收，不能再绑定到 session_branch_target"
        ),
        "交接 h_taken 已由会话 session_other 接收，不能再绑定到 session_branch_target。"
    );
    let t6 = expect_error(6, "结果不明");
    assert_eq!(
        t6,
        "交接 h_unknown_outcome 的自动创建结果不明或已有部分会话，禁止人工绑定覆盖；请先核实原目标会话。"
    );
    assert_eq!(
        expect_error(7, "尚未达到可人工接手的安全点"),
        "交接 h_preparing 当前状态为 preparing，尚未达到可人工接手的安全点。"
    );
    let t8 = expect_error(8, "拒绝跨项目绑定");
    assert_eq!(
        t8,
        format!(
            "交接 h_cross 属于 {other_root_s}，当前会话项目是 {}；拒绝跨项目绑定。",
            env.child
        )
    );
    for id in [9, 10, 11] {
        let text = expect_error(id, "无法从会话记录确认");
        assert!(
            !text.contains("结果不明"),
            "id={id} legacy/not_created must pass failure safety: {text}"
        );
    }
    assert_eq!(
        expect_error(12, "必须传 session_id"),
        "必须传 session_id（本窗口会话ID）。助手不会再用 current 兜底，以免交班到别的窗口。不知道 id 时，先用 get_context_status(cwd=项目目录) 反查，或从首条用户消息/提醒里取。"
    );
    let state = home.state();
    assert_eq!(
        state.sessions[target].get_extra("goal_id"),
        Some(&json!(default_goal_id(target)))
    );
    assert!(
        state
            .handoffs
            .iter()
            .all(|h| h.get("to").and_then(Value::as_str) != Some(target))
    );
}
