mod l03_support;

use l03_support::*;
use lh_core::{
    ARCHIVE_FILENAME, BOARD_FILENAME, SessionStatus, SizeGrade, UpsertGoalOptions,
    build_relay_package, can_migrate_goal_to_nested_root, default_goal_archive, default_goal_id,
    measure_archive, read_relay_context, resolve_path, rotate_history_log, upsert_goal,
};
use serde_json::{Value, json};

fn upsert_opts<'a>(id: &'a str, project_root: &'a str, now_ms: i64) -> UpsertGoalOptions<'a> {
    UpsertGoalOptions {
        id,
        project_root,
        session_id: None,
        title: None,
        objective: None,
        archive_path: None,
        allow_nested_root_migration: false,
        now_ms,
    }
}

// ---------------------------------------------------------------- F1

#[test]
fn f1_goal_archive_escape_rejected() {
    let tmp = TempDir::new("f1");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let root = project.to_string_lossy().to_string();
    let outside = tmp.path().join("outside.md").to_string_lossy().to_string();

    let cases: Vec<(&str, Option<&str>)> = vec![
        ("../outside.md", None),
        (outside.as_str(), None),
        (root.as_str(), None),
        ("a.txt", None),
        ("..foo.md", None),
    ];
    for (value, _) in &cases {
        let err = lh_core::resolve_goal_archive(&root, Some(value), None).unwrap_err();
        let ok_msg = err.message().contains("必须位于项目目录内")
            || err.message().contains("必须是 Markdown 文件");
        assert!(ok_msg, "unexpected message for {value}: {}", err.message());
        println!(
            "F1 PASS resolveGoalArchive rejected value={value} err={}",
            err.message()
        );
    }

    // upsert_goal with an escaping archive path must fail and leave state untouched.
    let mut state = state_with_session("s_f1", session_with(Some(&root), &[]));
    upsert_goal(&mut state, upsert_opts("goal_existing", &root, T0)).expect("seed goal");
    let before = state.clone();
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_existing",
            project_root: &root,
            session_id: Some("s_f1"),
            title: Some("changed"),
            objective: Some("changed"),
            archive_path: Some("../outside.md"),
            allow_nested_root_migration: false,
            now_ms: T0 + 1,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("必须位于项目目录内"));
    assert_eq!(
        state, before,
        "state must be unchanged after archive escape error"
    );
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_new_escape",
            project_root: &root,
            session_id: Some("s_f1"),
            title: None,
            objective: None,
            archive_path: Some(&outside),
            allow_nested_root_migration: false,
            now_ms: T0 + 2,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("必须位于项目目录内"));
    assert_eq!(
        state, before,
        "state must be unchanged for a rejected new goal"
    );
    assert!(!state.goals.contains_key("goal_new_escape"));
    println!("F1 PASS upsert_goal escape rejected with state unchanged");
}

// ---------------------------------------------------------------- F2

#[test]
fn f2_cross_project_rejection_and_nested_migration_boundaries() {
    let tmp = TempDir::new("f2");
    let project1 = tmp.path().join("project1");
    let project2 = tmp.path().join("project2");
    let child = project1.join("child");
    let plain_child = project1.join("plain-child");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir_all(&plain_child).unwrap();
    write_text(&project1.join(ARCHIVE_FILENAME), "# 甲\n");
    write_text(&child.join(ARCHIVE_FILENAME), "# 子\n");
    let p1 = project1.to_string_lossy().to_string();
    let p2 = project2.to_string_lossy().to_string();
    let child_str = child.to_string_lossy().to_string();
    let plain_str = plain_child.to_string_lossy().to_string();

    let mut state = state_with_session("s_f2", session_with(Some(&p1), &[]));
    upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_f2",
            project_root: &p1,
            session_id: Some("s_f2"),
            title: Some("跨项目目标"),
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("seed goal");
    let before = state.clone();

    // plain cross-project: rejected, state unchanged
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_f2",
            project_root: &p2,
            session_id: Some("s_f2"),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0 + 1,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("另一个项目"));
    assert!(err.message().contains("跨项目"));
    assert_eq!(state, before);
    println!("F2 PASS cross-project reject err={}", err.message());

    // allow=true but can_migrate is false: non-descendant
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_f2",
            project_root: &p2,
            session_id: Some("s_f2"),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: true,
            now_ms: T0 + 2,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("另一个项目"));
    assert_eq!(state, before);

    // allow=true but can_migrate is false: descendant without marker
    assert!(!can_migrate_goal_to_nested_root(
        &state, "goal_f2", &plain_str, "s_f2", false
    ));
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_f2",
            project_root: &plain_str,
            session_id: Some("s_f2"),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: true,
            now_ms: T0 + 3,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("另一个项目"));
    assert_eq!(state, before);

    // allow=true but the session is not bound to this goal
    let mut unbound_state = state.clone();
    upsert_goal(
        &mut unbound_state,
        UpsertGoalOptions {
            id: "goal_custom",
            project_root: &p1,
            session_id: None,
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("custom goal");
    let before_unbound = unbound_state.clone();
    assert!(!can_migrate_goal_to_nested_root(
        &unbound_state,
        "goal_custom",
        &child_str,
        "s_f2",
        false
    ));
    let err = upsert_goal(
        &mut unbound_state,
        UpsertGoalOptions {
            id: "goal_custom",
            project_root: &child_str,
            session_id: Some("s_f2"),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: true,
            now_ms: T0 + 4,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("另一个项目"));
    assert_eq!(unbound_state, before_unbound);

    // allow=true with automatic=false path (lib.mjs:1284-1285) -> bound + marker succeeds
    // (archive_path must point inside the new root, as registerSession supplies at lib.mjs:1379)
    let child_resolved = resolve_path(&child_str).to_string_lossy().to_string();
    let child_archive = default_goal_archive(&child_resolved, "goal_f2")
        .unwrap()
        .to_string_lossy()
        .to_string();
    let migrated = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_f2",
            project_root: &child_str,
            session_id: Some("s_f2"),
            title: None,
            objective: None,
            archive_path: Some(&child_archive),
            allow_nested_root_migration: true,
            now_ms: T0 + 5,
        },
    )
    .expect("bound descendant with marker migrates");
    assert_eq!(migrated.get("project_root"), Some(&json!(child_resolved)));
    assert_eq!(migrated.get("archive_path"), Some(&json!(child_archive)));
    println!("F2 PASS nested override boundaries + bound migration allowed");
}

// ---------------------------------------------------------------- F3

#[test]
fn f3_template_placeholders() {
    assert!(TEMPLATE.starts_with("# 【灯塔协议】接手必读.md —— 目标档案模板（九段骨架）"));
    assert!(
        TEMPLATE.contains("- **本轮工作线**：⚠ 待确认")
            && TEMPLATE.contains("## 七 本项目所需能力")
            && TEMPLATE.contains("## 八 用户长期指令与阶段目标")
    );
    assert!(
        TEMPLATE.contains("12,000")
            && TEMPLATE.contains("16,000")
            && !TEMPLATE.contains("工作线不是 `production`")
    );
    let tmp = TempDir::new("f3");
    let template_project = tmp.path().join("template-project");
    std::fs::create_dir_all(&template_project).unwrap();
    write_text(&template_project.join(ARCHIVE_FILENAME), TEMPLATE);
    let project_str = template_project.to_string_lossy().to_string();
    let rc = read_relay_context(&project_str, None);
    assert_eq!(rc.work_line, None);
    assert_eq!(rc.handoff_intent, None);
    assert!(rc.capabilities_missing);
    assert!(rc.user_directives_missing);
    let pkg = build_relay_package(&lh_core::RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "session_template",
        archive: Some(&rc),
        now_ms: T0,
        ..Default::default()
    });
    assert!(pkg.must_await_user);
    assert!(pkg.missing);
    assert_eq!(pkg.warnings.len(), 4);
    println!(
        "F3 PASS template work_line=None handoff_intent=None capabilities_missing={} user_directives_missing={} must_await_user={} missing={}",
        rc.capabilities_missing, rc.user_directives_missing, pkg.must_await_user, pkg.missing
    );
}

// ---------------------------------------------------------------- F4

#[test]
fn f4_over_budget_three_tiers() {
    let tmp = TempDir::new("f4");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project_str = project.to_string_lossy().to_string();
    let board_path = project.join("00_项目状态").join(BOARD_FILENAME);

    // archive 14,010 -> err + advice mentions 历史日志
    write_text(&project.join(ARCHIVE_FILENAME), &"x".repeat(14_010));
    write_text(&board_path, "# 看板\n");
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.archive.grade, SizeGrade::Err);
    assert_eq!(m.verdict, SizeGrade::Err);
    assert!(m.advice.iter().any(|a| a.contains("历史日志")));
    assert_eq!(m.advice.len(), 1);
    println!("F4 PASS archive 14010 -> err advice_has_history_log=true");

    // board 10,001 -> board err -> verdict err (archive small)
    write_text(&project.join(ARCHIVE_FILENAME), "# 档案\n");
    write_text(&board_path, &"b".repeat(10_001));
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.board.grade, SizeGrade::Err);
    assert_eq!(m.verdict, SizeGrade::Err);
    assert_eq!(m.advice.len(), 1);
    assert!(m.advice[0].starts_with("进度看板 10001 字符（预算 ≤6000）"));
    println!("F4 PASS board 10001 -> err verdict=err");

    // relay 16,001 -> relay err (archive/board small)
    write_text(&board_path, "# 看板\n");
    let prompt = "r".repeat(16_001);
    let m = measure_archive(&project_str, &prompt, None);
    assert_eq!(m.relay.grade, SizeGrade::Err);
    assert_eq!(m.verdict, SizeGrade::Err);
    assert_eq!(m.advice.len(), 1);
    assert!(m.advice[0].starts_with("接力包 16001 字符（预算 ≤8000）"));
    println!("F4 PASS relay 16001 -> err");

    // all three err -> 3 advice lines in fixed order 接手必读 -> 进度看板 -> 接力包
    write_text(&project.join(ARCHIVE_FILENAME), &"x".repeat(14_010));
    write_text(&board_path, &"b".repeat(10_001));
    let prompt = "r".repeat(16_001);
    let m = measure_archive(&project_str, &prompt, None);
    assert_eq!(m.verdict, SizeGrade::Err);
    assert_eq!(m.advice.len(), 3);
    assert!(m.advice[0].starts_with("接手必读 14010 字符（预算 ≤8000）"));
    assert!(m.advice[1].starts_with("进度看板 10001 字符（预算 ≤6000）"));
    assert!(m.advice[2].starts_with("接力包 16001 字符（预算 ≤8000）"));
    println!("F4 PASS all-three-err advice order = 接手必读 -> 进度看板 -> 接力包");
}

// ---------------------------------------------------------------- F5

#[test]
fn f5_workline_placeholder_non_enum_missing_heading_null() {
    let tmp = TempDir::new("f5");
    let file = tmp.path().join("archive.md");
    let path = file.to_string_lossy().to_string();
    let cases: [(&str, &str); 6] = [
        ("N1 placeholder", "## 当前工作线\n- 工作线：待确认"),
        ("N3 non-enum", "- 工作线：reproduction"),
        ("N2 missing", "# 目标档案\n## 进度快照\n无工作线声明"),
        ("no workline heading, bare value", "## 其他\n- production"),
        (
            "level-5 heading is not a heading, bare value",
            "##### 当前工作线\nproduction",
        ),
        ("label production_x", "- 工作线：production_x"),
    ];
    for (label, input) in cases {
        write_text(&file, input);
        let rc = read_relay_context("ignored", Some(&path));
        assert_eq!(rc.work_line, None, "F5 {label}");
        println!("F5 PASS {label} work_line=None");
    }
    // boundary note from L01 X7: a full-document label line still matches even after #####
    write_text(&file, "##### 当前工作线\n- 工作线：production");
    let rc = read_relay_context("ignored", Some(&path));
    assert_eq!(rc.work_line, Some(lh_core::WorkLine::Production));
    println!("F5 PASS positive control (##### + label line) work_line=production");
}

// ---------------------------------------------------------------- F6

#[test]
fn f6_migration_boundaries_and_state_consistency() {
    let tmp = TempDir::new("f6");
    let parent = tmp.path().join("parent");
    let child = parent.join("child");
    let plain = parent.join("plain");
    let sibling = tmp.path().join("sibling");
    for dir in [&parent, &child, &plain, &sibling] {
        std::fs::create_dir_all(dir).unwrap();
    }
    write_text(&parent.join(ARCHIVE_FILENAME), "# 父\n");
    write_text(&child.join(ARCHIVE_FILENAME), "# 子\n");
    let parent_str = parent.to_string_lossy().to_string();
    let child_str = child.to_string_lossy().to_string();
    let plain_str = plain.to_string_lossy().to_string();
    let sibling_str = sibling.to_string_lossy().to_string();

    // false branches for automatic=true
    let shared_id = default_goal_id("s_shared");
    let mut shared = lh_core::State::empty();
    shared.sessions.insert(
        "s_shared".into(),
        session_with(Some(&child_str), &[("goal_id", json!(shared_id))]),
    );
    shared.sessions.insert(
        "s_sharer".into(),
        session_with(Some(&child_str), &[("goal_id", json!(shared_id))]),
    );
    let mut goal = lh_core::Goal::default();
    goal.fields.insert("project_root".into(), json!(parent_str));
    shared.goals.insert(shared_id.clone(), goal.clone());
    assert!(!can_migrate_goal_to_nested_root(
        &shared, &shared_id, &child_str, "s_shared", true
    ));
    assert!(can_migrate_goal_to_nested_root(
        &shared, &shared_id, &child_str, "s_shared", false
    ));

    // no marker -> false
    assert!(!can_migrate_goal_to_nested_root(
        &shared, &shared_id, &plain_str, "s_shared", true
    ));
    // non-default goal -> automatic=false only
    let custom_id = "goal_custom_f6";
    let mut custom = lh_core::State::empty();
    custom.sessions.insert(
        "s_c".into(),
        session_with(Some(&child_str), &[("goal_id", json!(custom_id))]),
    );
    custom.goals.insert(custom_id.into(), goal.clone());
    assert!(can_migrate_goal_to_nested_root(
        &custom, custom_id, &child_str, "s_c", false
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &custom, custom_id, &child_str, "s_c", true
    ));
    // unbound session -> false
    let mut unbound = lh_core::State::empty();
    unbound
        .sessions
        .insert("s_u".into(), session_with(Some(&child_str), &[]));
    unbound.goals.insert("goal_other".into(), goal.clone());
    assert!(!can_migrate_goal_to_nested_root(
        &unbound,
        "goal_other",
        &child_str,
        "s_u",
        false
    ));
    // sibling -> false
    assert!(!can_migrate_goal_to_nested_root(
        &shared,
        &shared_id,
        &sibling_str,
        "s_shared",
        false
    ));

    // true branch: default goal without sharers, automatic=true
    let mut clean = shared.clone();
    clean.sessions.get_mut("s_sharer").unwrap().status = SessionStatus::HandedOff;
    assert!(can_migrate_goal_to_nested_root(
        &clean, &shared_id, &child_str, "s_shared", true
    ));
    println!("F6 PASS can_migrate false/true branches");

    // successful upsert migration updates goals + all four session fields
    let mut state = state_with_session("s_f6", session_with(Some(&child_str), &[]));
    let id = default_goal_id("s_f6");
    upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &parent_str,
            session_id: Some("s_f6"),
            title: Some("F6 目标"),
            objective: Some("F6 目标说明"),
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("seed");
    let old_session = state.sessions.get("s_f6").unwrap().clone();
    let child_resolved = resolve_path(&child_str).to_string_lossy().to_string();
    let child_archive = default_goal_archive(&child_resolved, &id)
        .unwrap()
        .to_string_lossy()
        .to_string();
    let migrated = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &child_str,
            session_id: Some("s_f6"),
            title: None,
            objective: None,
            archive_path: Some(&child_archive),
            allow_nested_root_migration: true,
            now_ms: T0 + 50,
        },
    )
    .expect("migrate");
    assert_eq!(state.goals.get(&id), Some(&migrated));
    assert_eq!(migrated.get("project_root"), Some(&json!(child_resolved)));
    assert_eq!(migrated.get("archive_path"), Some(&json!(child_archive)));
    assert_eq!(migrated.get("title"), Some(&json!("F6 目标")));
    assert_eq!(migrated.get("objective"), Some(&json!("F6 目标说明")));
    let sess = state.sessions.get("s_f6").unwrap();
    assert_eq!(sess.get_extra("goal_id"), Some(&json!(id)));
    assert_eq!(sess.get_extra("goal_title"), Some(&json!("F6 目标")));
    assert_eq!(
        sess.get_extra("goal_objective"),
        Some(&json!("F6 目标说明"))
    );
    assert_eq!(sess.get_extra("goal_archive"), Some(&json!(child_archive)));
    assert_ne!(
        old_session.get_extra("goal_archive"),
        sess.get_extra("goal_archive")
    );
    println!("F6 PASS successful migration updates goals + session four fields");

    // failed upsert leaves state key-for-key unchanged (deep clone equality)
    let mut fail_state = state.clone();
    let fail_before = fail_state.clone();
    let err = upsert_goal(
        &mut fail_state,
        UpsertGoalOptions {
            id: &id,
            project_root: &sibling_str,
            session_id: Some("s_f6"),
            title: Some("should not stick"),
            objective: Some("should not stick"),
            archive_path: None,
            allow_nested_root_migration: true,
            now_ms: T0 + 99,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("另一个项目"));
    assert_eq!(fail_state, fail_before);
    println!("F6 PASS failed migration leaves state unchanged");
}

#[test]
fn f6_rotation_empty_and_noop_are_identity() {
    // rotateHistoryLog never modifies state/files itself; identity paths return input verbatim.
    let text = "# 档案\r\n\r\n## 进度日志\r\n- 只有一条\r\n";
    let rot = rotate_history_log(text);
    assert_eq!(rot.text, text);
    assert!(rot.archived.is_empty());
    let empty = rotate_history_log("");
    assert_eq!(empty.text, "");
    assert!(empty.archived.is_empty());
    let _ = Value::Null;
    println!("F6 PASS rotation identity paths return input verbatim");
}
