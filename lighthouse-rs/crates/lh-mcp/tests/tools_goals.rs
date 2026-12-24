mod support;

use serde_json::{Value, json};
use support::{
    TempHome, add_registered_session, archive_path_in, archive_text, consume_path_in,
    default_archive, default_goal_id, mk_session, record_switch_call, tool_call, write_text,
};

const GOAL_SESSION_A: &str = "session_goal_a";
const GOAL_SESSION_B: &str = "session_goal_b";
const GOAL_SESSION_C: &str = "session_goal_c";
const UNIQUE_SESSION: &str = "session_unique_r15";

fn project_root(home: &TempHome) -> String {
    let project = home.path().join("project");
    std::fs::create_dir_all(project.join(".lighthouse")).expect("project meta");
    write_text(&project.join(".lighthouse").join("enabled"), "");
    project.to_string_lossy().to_string()
}

fn write_goal_archive(project: &str, name: &str, marker: &str) -> String {
    let file = std::path::Path::new(project)
        .join(".lighthouse")
        .join("goals")
        .join(format!("{name}.md"));
    write_text(
        &file,
        &format!(
            "# {marker}\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- {marker} 完成后暂停\n"
        ),
    );
    file.to_string_lossy().to_string()
}

#[test]
fn t9_multi_goal_isolation() {
    let home = TempHome::new("t9");
    home.write_config(&json!({"launch": "none"}));
    write_text(&home.path().join("config.toml"), support::CONFIG_TOML);
    let project = project_root(&home);
    mk_session(&home, GOAL_SESSION_A, &project, Some(1000));
    mk_session(&home, GOAL_SESSION_B, &project, Some(1000));
    add_registered_session(&home, GOAL_SESSION_A, &project);
    add_registered_session(&home, GOAL_SESSION_B, &project);
    let default_archive_a = default_archive(&project, &default_goal_id(GOAL_SESSION_A));
    let default_archive_b = default_archive(&project, &default_goal_id(GOAL_SESSION_B));
    {
        let state = home.state();
        assert_eq!(
            state.sessions[GOAL_SESSION_A].get_extra("goal_archive"),
            Some(&json!(default_archive_a))
        );
        assert_eq!(
            state.sessions[GOAL_SESSION_B].get_extra("goal_archive"),
            Some(&json!(default_archive_b))
        );
        assert_ne!(default_archive_a, default_archive_b);
        assert_ne!(default_archive_a, archive_path_in(&project));
        assert_ne!(default_archive_b, archive_path_in(&project));
    }

    let run = home.run_mcp(&[
        tool_call(
            1301,
            "get_context_status",
            json!({"goal_id": default_goal_id(GOAL_SESSION_B)}),
        ),
        tool_call(1302, "get_context_status", json!({"cwd": project})),
        tool_call(
            1303,
            "get_relay_context",
            json!({"session_id": GOAL_SESSION_A}),
        ),
        tool_call(
            1304,
            "get_relay_context",
            json!({"session_id": GOAL_SESSION_B}),
        ),
        tool_call(1305, "get_relay_context", json!({"cwd": project})),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let goal_b = run.tool(1301);
    assert!(!goal_b.is_error, "{}", goal_b.text);
    let gj = goal_b.json.unwrap();
    assert_eq!(gj["session_id"], json!(GOAL_SESSION_B));
    assert_eq!(gj["goal"]["id"], json!(default_goal_id(GOAL_SESSION_B)));
    assert_eq!(gj["ambiguous"], json!(false));

    let same_cwd = run.tool(1302);
    assert!(!same_cwd.is_error, "{}", same_cwd.text);
    let sj = same_cwd.json.unwrap();
    assert_eq!(sj["session_id"], json!(null));
    assert_eq!(sj["ambiguous"], json!(true));
    let cands = sj["candidates"].as_array().unwrap();
    assert!(
        cands
            .iter()
            .any(|c| c["goal_id"] == json!(default_goal_id(GOAL_SESSION_A)))
    );
    assert!(
        cands
            .iter()
            .any(|c| c["goal_id"] == json!(default_goal_id(GOAL_SESSION_B)))
    );

    let read_a = run.tool(1303);
    let read_b = run.tool(1304);
    assert!(!read_a.is_error && !read_b.is_error);
    assert_eq!(
        read_a.json.as_ref().unwrap()["archive_path"],
        json!(default_archive_a)
    );
    assert_eq!(
        read_b.json.as_ref().unwrap()["archive_path"],
        json!(default_archive_b)
    );

    let guessed = run.tool(1305);
    assert!(guessed.is_error);
    assert!(
        guessed.text.contains("不会仅凭 cwd") || guessed.text.contains("无法安全判断"),
        "{}",
        guessed.text
    );
    assert_eq!(
        guessed.text,
        "当前有 2 个候选窗口，无法安全判断读哪个目标的档案。请传本窗口 session_id 或 goal_id；不会仅凭 cwd 猜读项目根或其他目标档案。"
    );

    let archive_a = write_goal_archive(&project, "goal-a", "目标甲");
    let archive_b = write_goal_archive(&project, "goal-b", "目标乙");
    let make_goal_args = |session: &str, id: &str, title: &str, archive: &str, marker: &str| {
        json!({
            "session_id": session,
            "handoff_prompt": format!("{marker} 交接"),
            "goal_id": id,
            "goal_title": title,
            "goal_objective": format!("只完成{marker}"),
            "goal_archive": archive,
            "required_capabilities": "- Skill: test-skill",
            "user_directives": format!("- {marker} 完成后暂停"),
            "work_line": "toolchain",
            "handoff_intent": "await_user",
        })
    };
    let args_a = make_goal_args(GOAL_SESSION_A, "goal_A", "目标甲", &archive_a, "目标甲");
    record_switch_call(&home, GOAL_SESSION_A, &args_a);
    let run_a = home.run_mcp(&[tool_call(1310, "request_window_switch", args_a)]);
    let result_a = run_a.tool(1310);
    assert!(!result_a.is_error, "{}", result_a.text);
    let ja = result_a.json.clone().unwrap();
    assert_eq!(ja["goal"]["id"], json!("goal_A"));
    assert_eq!(ja["goal"]["archive_path"], json!(archive_a));
    assert_eq!(ja["goal"]["project_root"], json!(project));
    assert_eq!(ja["goal"]["title"], json!("目标甲"));
    assert_eq!(ja["goal"]["objective"], json!("只完成目标甲"));
    assert_eq!(ja["mode"], json!("none"));
    let handoff_id_a = ja["handoff_id"].as_str().unwrap().to_string();
    assert!(!handoff_id_a.is_empty());
    let consume_a = consume_path_in(&project);
    let consume_text = std::fs::read_to_string(&consume_a).expect("consume file");
    assert!(consume_text.contains(&format!("交接ID：{handoff_id_a} ｜ 目标ID：goal_A；")));
    assert!(consume_text.contains("目标ID：goal_A"));
    assert!(consume_text.contains(&format!("来源会话：{GOAL_SESSION_A}")));
    std::fs::remove_file(&consume_a).expect("remove consume A");

    let state_a = home.state();
    assert_eq!(
        state_a.sessions[GOAL_SESSION_A].status.as_str(),
        "handed_off"
    );
    assert_eq!(
        state_a.sessions[GOAL_SESSION_A].get_extra("goal_id"),
        Some(&json!("goal_A"))
    );
    assert_eq!(
        state_a.sessions[GOAL_SESSION_A].get_extra("goal_title"),
        Some(&json!("目标甲"))
    );
    assert_eq!(
        state_a.sessions[GOAL_SESSION_A].get_extra("goal_archive"),
        Some(&json!(archive_a))
    );
    let goal_record = &state_a.goals["goal_A"];
    assert_eq!(goal_record.get("project_root"), Some(&json!(project)));
    assert_eq!(goal_record.get("archive_path"), Some(&json!(archive_a)));
    assert_eq!(goal_record.get("title"), Some(&json!("目标甲")));
    assert_eq!(goal_record.get("objective"), Some(&json!("只完成目标甲")));
    assert_eq!(
        goal_record.get("last_session_id"),
        Some(&json!(GOAL_SESSION_A))
    );
    assert_eq!(
        state_a.handoffs.last().unwrap().get("goal_id"),
        Some(&json!("goal_A"))
    );
    assert_eq!(
        state_a.handoffs.last().unwrap().get("goal_archive"),
        Some(&json!(archive_a))
    );

    let args_b = make_goal_args(GOAL_SESSION_B, "goal_B", "目标乙", &archive_b, "目标乙");
    record_switch_call(&home, GOAL_SESSION_B, &args_b);
    let run_b = home.run_mcp(&[tool_call(1311, "request_window_switch", args_b)]);
    let result_b = run_b.tool(1311);
    assert!(!result_b.is_error, "{}", result_b.text);
    let jb = result_b.json.clone().unwrap();
    assert_eq!(jb["goal"]["id"], json!("goal_B"));
    assert_eq!(jb["goal"]["archive_path"], json!(archive_b));
    assert_ne!(jb["handoff_id"], json!(handoff_id_a));
    let consume_b = consume_path_in(&project);
    let consume_text_b = std::fs::read_to_string(&consume_b).expect("consume B");
    assert!(consume_text_b.contains("目标ID：goal_B"));
    assert!(consume_text_b.contains("来源会话：session_goal_b"));
    std::fs::remove_file(&consume_b).expect("remove consume B");

    let relay_read = home.run_mcp(&[
        tool_call(1312, "get_relay_context", json!({"goal_id": "goal_A"})),
        tool_call(1313, "get_relay_context", json!({"goal_id": "goal_B"})),
        tool_call(1314, "get_monitor_state", json!({})),
    ]);
    let read_goal_a = relay_read.tool(1312);
    let read_goal_b = relay_read.tool(1313);
    let monitor = relay_read.tool(1314);
    assert!(!read_goal_a.is_error, "{}", read_goal_a.text);
    let rja = read_goal_a.json.unwrap();
    assert_eq!(rja["archive_path"], json!(archive_a));
    assert!(
        rja["sections"]["user_directives"]
            .as_str()
            .unwrap()
            .contains("目标甲")
    );
    assert_eq!(rja["project_root"], json!(project));
    assert_eq!(rja["goal"]["title"], json!("目标甲"));
    assert!(!read_goal_b.is_error, "{}", read_goal_b.text);
    let rjb = read_goal_b.json.unwrap();
    assert_eq!(rjb["archive_path"], json!(archive_b));
    assert!(
        rjb["sections"]["user_directives"]
            .as_str()
            .unwrap()
            .contains("目标乙")
    );
    let monitor_json = monitor.json.unwrap();
    let goal_ids: Vec<&str> = monitor_json["goals"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|g| g["id"].as_str())
        .collect();
    assert!(goal_ids.contains(&"goal_A"), "{goal_ids:?}");
    assert!(goal_ids.contains(&"goal_B"), "{goal_ids:?}");

    let goal_state = home.state();
    assert_eq!(
        goal_state.sessions[GOAL_SESSION_A].get_extra("goal_id"),
        Some(&json!("goal_A"))
    );
    assert_eq!(
        goal_state.sessions[GOAL_SESSION_B].get_extra("goal_id"),
        Some(&json!("goal_B"))
    );
    assert!(
        goal_state
            .handoffs
            .iter()
            .any(|h| h.get("goal_id") == Some(&json!("goal_A")))
    );
    assert!(
        goal_state
            .handoffs
            .iter()
            .any(|h| h.get("goal_id") == Some(&json!("goal_B")))
    );

    // Explicit merge into an existing goal and explicit new goal (dry-run)
    mk_session(&home, GOAL_SESSION_C, &project, Some(1000));
    add_registered_session(&home, GOAL_SESSION_C, &project);
    let default_archive_c = default_archive(&project, &default_goal_id(GOAL_SESSION_C));
    let switch_existing_args = json!({
        "session_id": GOAL_SESSION_C,
        "handoff_prompt": "汇合到既有目标甲",
        "goal_id": "goal_A",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 目标甲完成后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    record_switch_call(&home, GOAL_SESSION_C, &switch_existing_args);
    let switch_existing_run = home.run_mcp(&[tool_call(
        1320,
        "request_window_switch",
        switch_existing_args,
    )]);
    let switch_existing = switch_existing_run.tool(1320);
    assert!(!switch_existing.is_error, "{}", switch_existing.text);
    let se = switch_existing.json.unwrap();
    assert_eq!(se["goal"]["id"], json!("goal_A"));
    assert_eq!(se["goal"]["archive_path"], json!(archive_a));
    assert_eq!(se["goal"]["title"], json!("目标甲"));
    assert_eq!(se["goal"]["objective"], json!("只完成目标甲"));
    assert_eq!(se["goal"]["project_root"], json!(project));
    let after_existing = home.state();
    assert_eq!(
        after_existing.sessions[GOAL_SESSION_C].get_extra("goal_id"),
        Some(&json!(default_goal_id(GOAL_SESSION_C)))
    );
    assert_eq!(
        after_existing.sessions[GOAL_SESSION_C].status.as_str(),
        "active"
    );
    assert_eq!(
        after_existing.goals["goal_A"].get("last_session_id"),
        Some(&json!(GOAL_SESSION_A))
    );

    let switch_new_args = json!({
        "session_id": GOAL_SESSION_C,
        "handoff_prompt": "切换到全新目标丙",
        "goal_id": "goal_C_new",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 目标丙完成后暂停",
        "work_line": "production",
        "handoff_intent": "continue",
        "dry_run": true,
    });
    record_switch_call(&home, GOAL_SESSION_C, &switch_new_args);
    let switch_new_run = home.run_mcp(&[tool_call(1321, "request_window_switch", switch_new_args)]);
    let switch_new = switch_new_run.tool(1321);
    assert!(!switch_new.is_error, "{}", switch_new.text);
    let sn = switch_new.json.unwrap();
    assert_eq!(
        sn["goal"]["archive_path"],
        json!(default_archive(&project, "goal_C_new"))
    );
    assert_ne!(sn["goal"]["archive_path"], json!(default_archive_a));
    assert_ne!(sn["goal"]["archive_path"], json!(default_archive_c));
    assert_eq!(sn["goal"]["id"], json!("goal_C_new"));
    assert_eq!(sn["goal"]["title"], json!(null));
    assert_eq!(sn["goal"]["objective"], json!(null));
    assert_eq!(sn["goal"]["project_root"], json!(project));
}

#[test]
fn r15_same_cwd_different_goal_and_unique_hit() {
    let home = TempHome::new("r15");
    home.write_config(&json!({"launch": "none"}));
    write_text(&home.path().join("config.toml"), support::CONFIG_TOML);
    let project = project_root(&home);
    let unique_project = home.path().join("unique-project");
    std::fs::create_dir_all(&unique_project).unwrap();
    let unique_project = unique_project.to_string_lossy().to_string();
    mk_session(&home, GOAL_SESSION_A, &project, Some(1000));
    mk_session(&home, GOAL_SESSION_B, &project, Some(1000));
    mk_session(&home, UNIQUE_SESSION, &unique_project, Some(1000));
    add_registered_session(&home, GOAL_SESSION_A, &project);
    add_registered_session(&home, GOAL_SESSION_B, &project);
    add_registered_session(&home, UNIQUE_SESSION, &unique_project);
    let default_archive_a = default_archive(&project, &default_goal_id(GOAL_SESSION_A));
    let default_archive_b = default_archive(&project, &default_goal_id(GOAL_SESSION_B));
    write_text(
        std::path::Path::new(&default_archive_a),
        &archive_text("目标甲"),
    );
    write_text(
        std::path::Path::new(&default_archive_b),
        &archive_text("目标乙"),
    );

    let run = home.run_mcp(&[
        tool_call(1, "get_context_status", json!({"cwd": project})),
        tool_call(
            2,
            "get_relay_context",
            json!({"session_id": GOAL_SESSION_A}),
        ),
        tool_call(
            3,
            "get_relay_context",
            json!({"session_id": GOAL_SESSION_B}),
        ),
        tool_call(4, "get_relay_context", json!({"cwd": project})),
        tool_call(5, "get_context_status", json!({"cwd": unique_project})),
        tool_call(
            6,
            "get_context_status",
            json!({"goal_id": default_goal_id(GOAL_SESSION_B)}),
        ),
        tool_call(
            7,
            "get_relay_context",
            json!({"goal_id": default_goal_id(GOAL_SESSION_A)}),
        ),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);

    // negative sample: same cwd with different goals -> ambiguous, no top-level target
    let amb = run.tool(1);
    assert!(!amb.is_error, "{}", amb.text);
    let aj = amb.json.unwrap();
    assert_eq!(aj["ambiguous"], json!(true));
    assert_eq!(aj["session_id"], json!(null));
    assert_eq!(aj["status"], json!("ambiguous"));
    assert_eq!(aj["measured"], json!(null));
    let cands = aj["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 2);
    assert!(
        cands
            .iter()
            .any(|c| c["goal_id"] == json!(default_goal_id(GOAL_SESSION_A)))
    );
    assert!(
        cands
            .iter()
            .any(|c| c["goal_id"] == json!(default_goal_id(GOAL_SESSION_B)))
    );

    // each session/goal reads its own archive
    let read_a = run.tool(2);
    let read_b = run.tool(3);
    assert!(!read_a.is_error && !read_b.is_error);
    let ra = read_a.json.unwrap();
    let rb = read_b.json.unwrap();
    assert_eq!(ra["archive_path"], json!(default_archive_a));
    assert_eq!(rb["archive_path"], json!(default_archive_b));
    assert!(
        ra["sections"]["user_directives"]
            .as_str()
            .unwrap()
            .contains("目标甲")
    );
    assert!(
        rb["sections"]["user_directives"]
            .as_str()
            .unwrap()
            .contains("目标乙")
    );

    let guessed = run.tool(4);
    assert!(guessed.is_error);
    assert!(guessed.text.contains("不会仅凭 cwd"), "{}", guessed.text);
    assert!(guessed.text.contains("无法安全判断"), "{}", guessed.text);

    // positive sample: unique cwd hit and goal_id hit
    let unique_out = run.tool(5);
    assert!(!unique_out.is_error, "{}", unique_out.text);
    let uj = unique_out.json.unwrap();
    assert_eq!(uj["session_id"], json!(UNIQUE_SESSION));
    assert_eq!(uj["ambiguous"], json!(false));
    assert_eq!(uj["cwd"], json!(unique_project));
    assert_eq!(uj["cwd_source"], json!("disk"));

    let goal_hit = run.tool(6);
    assert!(!goal_hit.is_error, "{}", goal_hit.text);
    let gh = goal_hit.json.unwrap();
    assert_eq!(gh["session_id"], json!(GOAL_SESSION_B));
    assert_eq!(gh["goal"]["id"], json!(default_goal_id(GOAL_SESSION_B)));
    assert_eq!(gh["ambiguous"], json!(false));

    let goal_read = run.tool(7);
    assert!(!goal_read.is_error, "{}", goal_read.text);
    let gr = goal_read.json.unwrap();
    assert_eq!(gr["archive_path"], json!(default_archive_a));
    assert_eq!(gr["project_root"], json!(project));
    assert_eq!(gr["goal"]["id"], json!(default_goal_id(GOAL_SESSION_A)));
    assert!(
        gr["sections"]["user_directives"]
            .as_str()
            .unwrap()
            .contains("目标甲")
    );
    let _: Value = json!(null);
}
