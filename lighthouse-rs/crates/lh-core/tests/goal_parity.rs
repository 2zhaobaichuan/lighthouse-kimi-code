mod l03_support;

use l03_support::*;
use lh_core::{
    ARCHIVE_FILENAME, Goal, SessionStatus, UpsertGoalOptions, can_migrate_goal_to_nested_root,
    default_goal_archive, default_goal_id, goal_for_session, goal_slug, resolve_from,
    resolve_goal_archive, resolve_path, upsert_goal,
};
use serde_json::{Value, json};

fn opts<'a>(id: &'a str, project_root: &'a str, now_ms: i64) -> UpsertGoalOptions<'a> {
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

// ---------------------------------------------------------------- 4.2 hash vectors / T7

const HASH_VECTORS: [(&str, &str, &str); 10] = [
    ("goal_vec_alpha_1", "goal_vec_alpha_1", "dc7fd2a4791b"),
    ("goal_vec_beta_2", "goal_vec_beta_2", "af48c37a1ba9"),
    ("goal_vec_gamma_3", "goal_vec_gamma_3", "709adb94fd89"),
    ("goal/a", "goal-a", "cbfe95bbf7cf"),
    ("goal_a", "goal_a", "bcbec7064563"),
    ("goal:a", "goal-a", "fd2061850e44"),
    ("goal_session_x", "goal_session_x", "683738450272"),
    ("goal_!!!", "goal_", "b08b8deee40d"),
    ("生成/目标 1", "1", "a5beec7a0647"),
    ("goal.Café", "goal.Cafe", "419a9d0543f7"),
];

#[test]
fn hash_consistency_vectors_4_2() {
    let tmp = TempDir::new("hash-vectors");
    let root = tmp.str();
    let goals_dir = resolve_path(&root).join(".lighthouse").join("goals");
    for (id, slug, sha12) in HASH_VECTORS {
        let got_slug = goal_slug(id);
        let path = default_goal_archive(&root, id).expect("archive");
        let file_name = format!("{slug}-{sha12}.md");
        let expected = goals_dir.join(&file_name);
        assert_eq!(got_slug, slug, "slug for {id}");
        assert_eq!(path, expected, "path for {id}");
        assert_eq!(path.file_name().unwrap().to_str().unwrap(), file_name);
        println!("HASH-VECTOR PASS id={id} slug={slug} sha12={sha12} file={file_name}");
    }
    let long_id = format!("goal_{}", "a".repeat(80));
    let long_slug = format!("goal_{}", "a".repeat(59));
    let long_path = default_goal_archive(&root, &long_id).expect("archive");
    assert_eq!(goal_slug(&long_id), long_slug);
    assert_eq!(
        long_path.file_name().unwrap().to_str().unwrap(),
        format!("{long_slug}-dd38794b956a.md")
    );
    println!(
        "HASH-VECTOR PASS id=goal_+80a slug={long_slug} sha12=dd38794b956a file={long_slug}-dd38794b956a.md"
    );

    // defaultGoalArchive trims the id before hashing.
    let padded = default_goal_archive(&root, "  goal_session_x  ").expect("archive");
    let trimmed = default_goal_archive(&root, "goal_session_x").expect("archive");
    assert_eq!(padded, trimmed);
}

#[test]
fn t7_goal_slash_a_vs_goal_underscore_a_and_goal_colon_a() {
    let tmp = TempDir::new("t7");
    let root = tmp.str();
    let a = default_goal_archive(&root, "goal/a").unwrap();
    let b = default_goal_archive(&root, "goal_a").unwrap();
    let c = default_goal_archive(&root, "goal:a").unwrap();
    assert_ne!(a, b);
    assert_ne!(a, c);
    assert_eq!(a.parent(), b.parent());
    assert_eq!(
        a.file_name().unwrap().to_str().unwrap(),
        "goal-a-cbfe95bbf7cf.md"
    );
    assert_eq!(
        b.file_name().unwrap().to_str().unwrap(),
        "goal_a-bcbec7064563.md"
    );
    assert_eq!(
        c.file_name().unwrap().to_str().unwrap(),
        "goal-a-fd2061850e44.md"
    );
    assert_eq!(goal_slug("goal/a"), goal_slug("goal:a"));
    assert_ne!(goal_slug("goal/a"), goal_slug("goal_a"));
    println!(
        "T7 PASS goal/a={} goal_a={} goal:a={}",
        a.file_name().unwrap().to_str().unwrap(),
        b.file_name().unwrap().to_str().unwrap(),
        c.file_name().unwrap().to_str().unwrap()
    );
}

#[test]
fn host_existing_178_default_goal_archive_not_shared_root() {
    let tmp = TempDir::new("178");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project_str = project.to_string_lossy().to_string();
    let id_a = default_goal_id("session_goal_a");
    let id_b = default_goal_id("session_goal_b");
    let default_a = default_goal_archive(&project_str, &id_a).unwrap();
    let default_b = default_goal_archive(&project_str, &id_b).unwrap();
    let shared_root = resolve_path(&project_str).join(ARCHIVE_FILENAME);
    assert_ne!(default_a, shared_root);
    assert_ne!(default_b, shared_root);
    assert_ne!(default_a, default_b);
    assert!(default_a.starts_with(resolve_path(&project_str).join(".lighthouse").join("goals")));
    assert!(default_b.starts_with(resolve_path(&project_str).join(".lighthouse").join("goals")));
    println!(
        "PASS HOST-EXISTING-178 default_a={} default_b={} root_archive={}",
        default_a.display(),
        default_b.display(),
        shared_root.display()
    );
}

// ---------------------------------------------------------------- resolve_goal_archive / T8

#[test]
fn resolve_goal_archive_default_rules() {
    let tmp = TempDir::new("resolve-default");
    let project = tmp.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let root = project.to_string_lossy().to_string();
    let root_path = resolve_path(&root);

    // value absent/empty + goal_id -> default goal archive
    let expected_gx = default_goal_archive(&root, "goal_X")
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert_eq!(
        resolve_goal_archive(&root, None, Some("goal_X")).unwrap(),
        expected_gx
    );
    assert_eq!(
        resolve_goal_archive(&root, Some(""), Some("goal_X")).unwrap(),
        expected_gx
    );
    // value absent/empty + no goal_id -> root shared archive
    let expected_root_archive = root_path
        .join(ARCHIVE_FILENAME)
        .to_string_lossy()
        .to_string();
    assert_eq!(
        resolve_goal_archive(&root, None, None).unwrap(),
        expected_root_archive
    );
    assert_eq!(
        resolve_goal_archive(&root, Some(""), None).unwrap(),
        expected_root_archive
    );
    // whitespace goal_id is truthy in JS and rejected by defaultGoalArchive
    let err = resolve_goal_archive(&root, None, Some("  ")).unwrap_err();
    assert!(err.message().contains("分配目标档案前必须有 goal_id。"));

    // relative path resolves under root
    let rel = resolve_goal_archive(&root, Some("x.md"), None).unwrap();
    assert_eq!(rel, root_path.join("x.md").to_string_lossy().to_string());
    // nested relative with uppercase extension passes
    let sub = resolve_goal_archive(&root, Some("sub/ok.MD"), None).unwrap();
    assert_eq!(
        sub,
        root_path
            .join("sub")
            .join("ok.MD")
            .to_string_lossy()
            .to_string()
    );
    assert!(sub.ends_with("sub\\ok.MD") || sub.ends_with("sub/ok.MD"));
    // relative with internal ".." that stays inside
    let inside_dotdot = resolve_goal_archive(&root, Some("sub/../ok.md"), None).unwrap();
    assert_eq!(
        inside_dotdot,
        root_path.join("ok.md").to_string_lossy().to_string()
    );
    // double-dot inside a file name segment passes only when not first in relative result
    let inner_dotdot = resolve_goal_archive(&root, Some("sub/..foo.md"), None).unwrap();
    assert_eq!(
        inner_dotdot,
        root_path
            .join("sub")
            .join("..foo.md")
            .to_string_lossy()
            .to_string()
    );
    // absolute path inside root is kept
    let abs_inside = root_path.join("sub").join("abs.md");
    let abs_inside_str = abs_inside.to_string_lossy().to_string();
    assert_eq!(
        resolve_goal_archive(&root, Some(&abs_inside_str), None).unwrap(),
        abs_inside_str
    );
    let abs_upper = root_path.join("sub").join("ABS.MD");
    let abs_upper_str = abs_upper.to_string_lossy().to_string();
    assert_eq!(
        resolve_goal_archive(&root, Some(&abs_upper_str), None).unwrap(),
        abs_upper_str
    );
    // extname with double dot before md: Node returns ".md"
    let double_dot = resolve_goal_archive(&root, Some("foo..md"), None).unwrap();
    assert_eq!(
        double_dot,
        root_path.join("foo..md").to_string_lossy().to_string()
    );
    // sub/../../outside.md escapes -> rejected
    let err = resolve_goal_archive(&root, Some("sub/../../outside.md"), None).unwrap_err();
    assert!(err.message().contains("必须位于项目目录内"));
}

#[test]
fn host_existing_194_resolve_goal_archive_escape_rejected() {
    let tmp = TempDir::new("194");
    let project = tmp.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let root = project.to_string_lossy().to_string();
    let root_path = resolve_path(&root);

    let escaped = resolve_goal_archive(&root, Some("../outside.md"), None);
    assert!(escaped.is_err());
    let escaped_expected = resolve_from("../outside.md", &root_path)
        .to_string_lossy()
        .to_string();
    assert_eq!(
        escaped.unwrap_err().message(),
        format!("目标档案必须位于项目目录内且不能等于项目根：{escaped_expected}")
    );

    let outside_abs = tmp.path().join("outside.md");
    let outside_abs_str = outside_abs.to_string_lossy().to_string();
    let err = resolve_goal_archive(&root, Some(&outside_abs_str), None).unwrap_err();
    assert!(err.message().contains("必须位于项目目录内"));
    assert!(err.message().contains("不能等于项目根"));

    let equal_root = resolve_goal_archive(&root, Some(&root), None).unwrap_err();
    assert!(equal_root.message().contains("必须位于项目目录内"));
    let with_sep = format!("{root}{}", std::path::MAIN_SEPARATOR);
    let equal_sep = resolve_goal_archive(&root, Some(&with_sep), None).unwrap_err();
    assert!(equal_sep.message().contains("必须位于项目目录内"));

    let dotdot_name = resolve_goal_archive(&root, Some("..foo.md"), None).unwrap_err();
    assert!(dotdot_name.message().contains("必须位于项目目录内"));
    // any relative result starting with ".." is rejected before the extension check
    let dotdot_md = resolve_goal_archive(&root, Some("..md"), None).unwrap_err();
    assert!(dotdot_md.message().contains("必须位于项目目录内"));

    for non_md in ["a.txt", "a.md.", ".md", "sub/"] {
        let err = resolve_goal_archive(&root, Some(non_md), None).unwrap_err();
        assert!(
            err.message().contains("必须是 Markdown 文件"),
            "expected markdown error for {non_md}, got {}",
            err.message()
        );
    }
    let txt_expected = root_path.join("a.txt").to_string_lossy().to_string();
    let err = resolve_goal_archive(&root, Some("a.txt"), None).unwrap_err();
    assert_eq!(
        err.message(),
        format!("目标档案必须是 Markdown 文件：{txt_expected}")
    );

    // positive control: relative and absolute inside root pass
    assert!(resolve_goal_archive(&root, Some("sub/ok.MD"), None).is_ok());
    let abs_ok = root_path.join("ok.md").to_string_lossy().to_string();
    assert_eq!(
        resolve_goal_archive(&root, Some(&abs_ok), None).unwrap(),
        abs_ok
    );
    println!("PASS HOST-EXISTING-194 escaped archive rejected; inside-md accepted");
}

// ---------------------------------------------------------------- goal_for_session

#[test]
fn goal_for_session_branches() {
    // (a) no session, no stored goal: only the default id, archive_path null.
    let empty = lh_core::State::empty();
    let g = goal_for_session(&empty, "session_x");
    assert_eq!(g.get("id"), Some(&json!("goal_session_x")));
    assert_eq!(g.get("title"), Some(&Value::Null));
    assert_eq!(g.get("objective"), Some(&Value::Null));
    assert_eq!(g.get("archive_path"), Some(&Value::Null));
    assert_eq!(g.fields.len(), 4);

    // (b) stored goal without a session record: root from stored.project_root, archive derived.
    let tmp = TempDir::new("gfs");
    let project = tmp.str();
    let mut state = lh_core::State::empty();
    let mut stored = lh_core::Goal::default();
    stored.fields.insert("project_root".into(), json!(project));
    stored.fields.insert("title".into(), json!("Stored T"));
    stored.fields.insert("objective".into(), json!("Stored O"));
    state.goals.insert("goal_session_y".into(), stored);
    let g = goal_for_session(&state, "session_y");
    assert_eq!(g.get("id"), Some(&json!("goal_session_y")));
    assert_eq!(g.get("title"), Some(&json!("Stored T")));
    assert_eq!(g.get("objective"), Some(&json!("Stored O")));
    let expected_archive = default_goal_archive(&project, "goal_session_y").unwrap();
    assert_eq!(
        g.get("archive_path"),
        Some(&json!(expected_archive.to_string_lossy().to_string()))
    );

    // (c) stored explicit archive_path is kept.
    let mut archived = lh_core::Goal::default();
    archived
        .fields
        .insert("archive_path".into(), json!("C:/stored/custom.md"));
    archived
        .fields
        .insert("project_root".into(), json!(project));
    let mut state = lh_core::State::empty();
    state.goals.insert("goal_c".into(), archived);
    let g = goal_for_session(&state, "c");
    assert_eq!(g.get("archive_path"), Some(&json!("C:/stored/custom.md")));

    // (d) session fields override stored fields; unknown stored fields preserved.
    let mut state = lh_core::State::empty();
    state.sessions.insert(
        "s1".into(),
        session_with(
            Some("C:/sess/cwd"),
            &[
                ("goal_id", json!("goal_X")),
                ("goal_title", json!("SessTitle")),
                ("goal_objective", json!("SessObj")),
                ("goal_archive", json!("C:/sess/archive.md")),
            ],
        ),
    );
    let stored: Goal = serde_json::from_value(json!({
        "id": "old",
        "project_root": "C:/proj",
        "title": "StoredTitle",
        "objective": "StoredObj",
        "archive_path": "C:/stored/a.md",
        "custom_flag": true,
        "continuation": {"basis": "directive"},
        "nested": {"k": 1}
    }))
    .unwrap();
    state.goals.insert("goal_X".into(), stored);
    let g = goal_for_session(&state, "s1");
    assert_eq!(g.get("id"), Some(&json!("goal_X")));
    assert_eq!(g.get("project_root"), Some(&json!("C:/proj")));
    assert_eq!(g.get("title"), Some(&json!("SessTitle")));
    assert_eq!(g.get("objective"), Some(&json!("SessObj")));
    assert_eq!(g.get("archive_path"), Some(&json!("C:/sess/archive.md")));
    assert_eq!(g.get("custom_flag"), Some(&json!(true)));
    assert_eq!(g.get("continuation"), Some(&json!({"basis": "directive"})));
    assert_eq!(g.get("nested"), Some(&json!({"k": 1})));

    // (e) empty session fields fall back to stored; root falls back to sess.cwd.
    let mut state = lh_core::State::empty();
    state.sessions.insert(
        "s_empty".into(),
        session_with(
            Some(&project),
            &[("goal_title", json!("")), ("goal_archive", json!(""))],
        ),
    );
    let mut stored = lh_core::Goal::default();
    stored.fields.insert("title".into(), json!("Stored"));
    state.goals.insert("goal_s_empty".into(), stored);
    let g = goal_for_session(&state, "s_empty");
    assert_eq!(g.get("id"), Some(&json!("goal_s_empty")));
    assert_eq!(g.get("title"), Some(&json!("Stored")));
    assert_eq!(g.get("objective"), Some(&Value::Null));
    let expected = default_goal_archive(&project, "goal_s_empty").unwrap();
    assert_eq!(
        g.get("archive_path"),
        Some(&json!(expected.to_string_lossy().to_string()))
    );

    // (f) JS truthiness: 0 falls back, non-string truthy value is preserved as-is.
    let mut state = lh_core::State::empty();
    state.sessions.insert(
        "s_truthy".into(),
        session_with(
            None,
            &[("goal_title", json!(0)), ("goal_objective", json!(123))],
        ),
    );
    let mut stored = lh_core::Goal::default();
    stored.fields.insert("title".into(), json!("StoredTitle"));
    state.goals.insert("goal_s_truthy".into(), stored);
    let g = goal_for_session(&state, "s_truthy");
    assert_eq!(g.get("title"), Some(&json!("StoredTitle")));
    assert_eq!(g.get("objective"), Some(&json!(123)));
    assert_eq!(g.get("archive_path"), Some(&Value::Null));

    // (g) session goal_id is used as the lookup key (and coerced via String() if non-string).
    let mut state = lh_core::State::empty();
    state
        .sessions
        .insert("s_num".into(), session_with(None, &[("goal_id", json!(5))]));
    let mut stored = lh_core::Goal::default();
    stored.fields.insert("title".into(), json!("Five"));
    state.goals.insert("5".into(), stored);
    let g = goal_for_session(&state, "s_num");
    assert_eq!(g.get("id"), Some(&json!("5")));
    assert_eq!(g.get("title"), Some(&json!("Five")));
}

#[test]
fn host_existing_018_old_session_keeps_root_archive() {
    let tmp = TempDir::new("018");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project_str = project.to_string_lossy().to_string();
    let root_archive = archive_path_in(&project_str);
    write_text(std::path::Path::new(&root_archive), "# 旧档案\n");

    // As after registerSession for an old project: no goal identity on the session,
    // stored goal keeps the existing root archive.
    let mut state = state_with_session("session_old", session_with(Some(&project_str), &[]));
    let id = default_goal_id("session_old");
    let mut stored = lh_core::Goal::default();
    stored
        .fields
        .insert("project_root".into(), json!(project_str));
    stored
        .fields
        .insert("archive_path".into(), json!(root_archive));
    state.goals.insert(id.clone(), stored);
    let before = goal_for_session(&state, "session_old");
    assert_eq!(before.get("archive_path"), Some(&json!(root_archive)));
    assert_eq!(before.get("id"), Some(&json!(id)));

    // Explicit upsert with the root archive path also keeps it for goal_for_session.
    let mut state = state_with_session("session_old2", session_with(Some(&project_str), &[]));
    let id2 = default_goal_id("session_old2");
    let created = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id2,
            project_root: &project_str,
            session_id: Some("session_old2"),
            title: None,
            objective: None,
            archive_path: Some(&root_archive),
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("upsert with root archive");
    assert_eq!(created.get("archive_path"), Some(&json!(root_archive)));
    let g = goal_for_session(&state, "session_old2");
    assert_eq!(g.get("archive_path"), Some(&json!(root_archive)));
    assert_eq!(g.id(), Some(id2.as_str()));
    println!("PASS HOST-EXISTING-018 old session keeps root archive {root_archive}");
}

// ---------------------------------------------------------------- upsert_goal

#[test]
fn upsert_goal_create_and_update() {
    let tmp = TempDir::new("upsert");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let root = project.to_string_lossy().to_string();
    let root_resolved = resolve_path(&root).to_string_lossy().to_string();
    let mut state = state_with_session("s1", session_with(Some(&root), &[]));

    let created = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_new",
            project_root: &root,
            session_id: Some("s1"),
            title: Some("  标题 "),
            objective: Some(" 目标 "),
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("create");
    assert_eq!(created.id(), Some("goal_new"));
    assert_eq!(created.get("project_root"), Some(&json!(root_resolved)));
    assert_eq!(created.get("title"), Some(&json!("标题")));
    assert_eq!(created.get("objective"), Some(&json!("目标")));
    let default_arch = default_goal_archive(&root_resolved, "goal_new")
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert_eq!(created.get("archive_path"), Some(&json!(default_arch)));
    assert_eq!(created.get("created_at"), Some(&json!(T0)));
    assert_eq!(created.get("updated_at"), Some(&json!(T0)));
    assert_eq!(created.get("last_session_id"), Some(&json!("s1")));
    assert_eq!(created.get("status"), Some(&json!("active")));
    assert_eq!(state.goals.get("goal_new"), Some(&created));
    let sess = state.sessions.get("s1").unwrap();
    assert_eq!(sess.get_extra("goal_id"), Some(&json!("goal_new")));
    assert_eq!(sess.get_extra("goal_title"), Some(&json!("标题")));
    assert_eq!(sess.get_extra("goal_objective"), Some(&json!("目标")));
    assert_eq!(sess.get_extra("goal_archive"), Some(&json!(default_arch)));

    // Unknown fields on prev are preserved; an update with no new values falls back to prev.
    state
        .goals
        .get_mut("goal_new")
        .unwrap()
        .fields
        .insert("unknown_keep".into(), json!({"x": 1}));
    let t1 = T0 + 5000;
    let updated = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_new",
            project_root: &root,
            session_id: None,
            title: None,
            objective: Some(""),
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: t1,
        },
    )
    .expect("update");
    assert_eq!(updated.get("title"), Some(&json!("标题")));
    assert_eq!(updated.get("objective"), Some(&json!("目标")));
    assert_eq!(updated.get("archive_path"), Some(&json!(default_arch)));
    assert_eq!(updated.get("created_at"), Some(&json!(T0)));
    assert_eq!(updated.get("updated_at"), Some(&json!(t1)));
    assert_eq!(updated.get("last_session_id"), Some(&json!("s1")));
    assert_eq!(updated.get("status"), Some(&json!("active")));
    assert_eq!(updated.get("unknown_keep"), Some(&json!({"x": 1})));

    // Closed stays closed; whitespace-only title becomes explicit null; session fields updated.
    state
        .goals
        .get_mut("goal_new")
        .unwrap()
        .fields
        .insert("status".into(), json!("closed"));
    let t2 = T0 + 9000;
    let closed = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_new",
            project_root: &root,
            session_id: Some("s1"),
            title: Some("   "),
            objective: Some(" x "),
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: t2,
        },
    )
    .expect("closed update");
    assert_eq!(closed.get("status"), Some(&json!("closed")));
    assert_eq!(closed.get("title"), Some(&Value::Null));
    assert_eq!(closed.get("objective"), Some(&json!("x")));
    assert_eq!(closed.get("created_at"), Some(&json!(T0)));
    assert_eq!(closed.get("updated_at"), Some(&json!(t2)));
    let sess = state.sessions.get("s1").unwrap();
    assert_eq!(sess.get_extra("goal_title"), Some(&Value::Null));
    assert_eq!(sess.get_extra("goal_objective"), Some(&json!("x")));
    assert_eq!(sess.get_extra("goal_archive"), Some(&json!(default_arch)));

    // A session id not present in state still writes the goal; last_session_id is recorded.
    let ghost = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_ghost",
            project_root: &root,
            session_id: Some("ghost_session"),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0 + 1,
        },
    )
    .expect("ghost session");
    assert_eq!(ghost.get("title"), Some(&Value::Null));
    assert_eq!(ghost.get("objective"), Some(&Value::Null));
    assert_eq!(ghost.get("last_session_id"), Some(&json!("ghost_session")));
    assert!(!state.sessions.contains_key("ghost_session"));

    // Explicit archive_path (relative) is resolved under root.
    let rel_archive = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_rel",
            project_root: &root,
            session_id: None,
            title: None,
            objective: None,
            archive_path: Some("sub/rel.md"),
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("relative archive");
    let expected_rel = resolve_path(&root)
        .join("sub")
        .join("rel.md")
        .to_string_lossy()
        .to_string();
    assert_eq!(rel_archive.get("archive_path"), Some(&json!(expected_rel)));
}

#[test]
fn upsert_goal_invalid_ids() {
    let tmp = TempDir::new("invalid-id");
    let root = tmp.str();
    let mut state = lh_core::State::empty();
    let before = state.clone();
    let hundred_emojis = "😀".repeat(90); // 180 UTF-16 code units
    let over_emojis = "😀".repeat(91); // 182 UTF-16 code units
    let over_ascii = "a".repeat(181);
    for bad in [
        "",
        "   ",
        "\n",
        "a\nb",
        "a\rb",
        "\r\n",
        over_ascii.as_str(),
        over_emojis.as_str(),
    ] {
        let err = upsert_goal(&mut state, opts(bad, &root, T0)).unwrap_err();
        assert_eq!(err.message(), "goal_id 不能为空、换行或超过 180 字符。");
        assert_eq!(state, before, "state must be untouched for id {bad:?}");
    }
    let ok_180 = "a".repeat(180);
    let g = upsert_goal(&mut state, opts(&ok_180, &root, T0)).expect("180 ascii chars ok");
    assert_eq!(g.id(), Some(ok_180.as_str()));
    let g = upsert_goal(&mut state, opts(&hundred_emojis, &root, T0)).expect("180 utf16 units ok");
    assert_eq!(g.id(), Some(hundred_emojis.as_str()));
    let trimmed = upsert_goal(&mut state, opts(" goal_trim ", &root, T0)).expect("trimmed ok");
    assert_eq!(trimmed.id(), Some("goal_trim"));
    assert!(state.goals.contains_key("goal_trim"));
    assert!(!state.goals.contains_key(" goal_trim "));
}

#[test]
fn host_existing_193_cross_project_rejected() {
    let tmp = TempDir::new("193");
    let project = tmp.path().join("project");
    let empty_project = tmp.path().join("empty");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&empty_project).unwrap();
    let project_str = project.to_string_lossy().to_string();
    let empty_str = empty_project.to_string_lossy().to_string();
    let mut state = state_with_session("sess_a", session_with(Some(&project_str), &[]));
    upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_A",
            project_root: &project_str,
            session_id: Some("sess_a"),
            title: Some("目标甲"),
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("create goal_A");
    let before = state.clone();
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: "goal_A",
            project_root: &empty_str,
            session_id: Some("sess_a"),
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
    assert_eq!(
        err.message(),
        format!(
            "目标 goal_A 已属于另一个项目目录（{}），拒绝跨项目串接。",
            resolve_path(&project_str).to_string_lossy()
        )
    );
    assert_eq!(state, before, "state unchanged on cross-project rejection");

    // normalize_root treats `C:\Proj\` and `c:/proj` as the same root on Windows.
    #[cfg(windows)]
    {
        let mut state = lh_core::State::empty();
        upsert_goal(&mut state, opts("goal_case", "C:\\Proj\\", T0)).expect("first root");
        let g = upsert_goal(&mut state, opts("goal_case", "c:/proj", T0 + 1))
            .expect("same root differing case/slashes must not be rejected");
        assert_eq!(g.get("project_root"), Some(&json!("c:\\proj")));
        let g2 = upsert_goal(&mut state, opts("goal_case", "C:\\Proj\\sub\\..", T0 + 2))
            .expect("same root after lexical collapse");
        assert_eq!(g2.get("project_root"), Some(&json!("C:\\Proj")));
    }
    println!("PASS HOST-EXISTING-193 cross-project reject + normalize_root case equivalence");
}

#[test]
fn upsert_goal_nested_root_migration() {
    let tmp = TempDir::new("upsert-nested");
    let parent = tmp.path().join("parent");
    let child = parent.join("child");
    let child2 = parent.join("child-plain");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir_all(&child2).unwrap();
    let parent_str = parent.to_string_lossy().to_string();
    let child_str = child.to_string_lossy().to_string();
    let child2_str = child2.to_string_lossy().to_string();
    write_text(&parent.join(ARCHIVE_FILENAME), "# 父档案\n");
    write_text(&child.join(ARCHIVE_FILENAME), "# 子档案\n");

    let id = default_goal_id("s_nested");
    let mut state = state_with_session("s_nested", session_with(Some(&child_str), &[]));
    upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &parent_str,
            session_id: Some("s_nested"),
            title: Some("嵌套目标"),
            objective: Some("迁移测试"),
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("initial parent goal");
    assert_eq!(
        state.goals.get(&id).unwrap().get("project_root"),
        Some(&json!(
            resolve_path(&parent_str).to_string_lossy().to_string()
        ))
    );

    // Without allow_nested_root_migration the move is rejected.
    let before = state.clone();
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &child_str,
            session_id: Some("s_nested"),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0 + 1,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("另一个项目"));
    assert_eq!(state, before);

    // allow=true but the child has no marker -> can_migrate is false -> still rejected.
    let before = state.clone();
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &child2_str,
            session_id: Some("s_nested"),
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

    // allow=true but the session is not bound to this goal -> still rejected.
    let unbound_id = "goal_other";
    let mut state_unbound = state.clone();
    upsert_goal(
        &mut state_unbound,
        UpsertGoalOptions {
            id: unbound_id,
            project_root: &parent_str,
            session_id: None,
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("unbound goal");
    let before_unbound = state_unbound.clone();
    let err = upsert_goal(
        &mut state_unbound,
        UpsertGoalOptions {
            id: unbound_id,
            project_root: &child_str,
            session_id: Some("s_nested"),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: true,
            now_ms: T0 + 3,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("另一个项目"));
    assert_eq!(state_unbound, before_unbound);

    // allow=true and can_migrate true, but without a new archive path under the new root:
    // prev.archive_path lies outside the child root, so resolveGoalArchive rejects it
    // (lib.mjs:1297 resolves `archivePath || prev.archive_path || null` against the new root).
    let before_no_archive = state.clone();
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &child_str,
            session_id: Some("s_nested"),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: true,
            now_ms: T0 + 9,
        },
    )
    .unwrap_err();
    assert!(
        err.message().contains("必须位于项目目录内"),
        "{}",
        err.message()
    );
    assert_eq!(state, before_no_archive);

    // allow=true + can_migrate true + archive inside the child root -> the goal migrates
    // (registerSession passes archivePath = goalArchive inside the new projectRoot).
    let t1 = T0 + 10_000;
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
            session_id: Some("s_nested"),
            title: None,
            objective: None,
            archive_path: Some(&child_archive),
            allow_nested_root_migration: true,
            now_ms: t1,
        },
    )
    .expect("nested migration allowed");
    assert_eq!(migrated.get("project_root"), Some(&json!(child_resolved)));
    assert_eq!(migrated.get("archive_path"), Some(&json!(child_archive)));
    assert_eq!(migrated.get("title"), Some(&json!("嵌套目标")));
    assert_eq!(migrated.get("objective"), Some(&json!("迁移测试")));
    assert_eq!(migrated.get("created_at"), Some(&json!(T0)));
    assert_eq!(migrated.get("updated_at"), Some(&json!(t1)));
    assert_eq!(state.goals.get(&id), Some(&migrated));
    let sess = state.sessions.get("s_nested").unwrap();
    assert_eq!(sess.get_extra("goal_id"), Some(&json!(id)));
    assert_eq!(sess.get_extra("goal_title"), Some(&json!("嵌套目标")));
    assert_eq!(sess.get_extra("goal_objective"), Some(&json!("迁移测试")));
    assert_eq!(sess.get_extra("goal_archive"), Some(&json!(child_archive)));
}

// ---------------------------------------------------------------- can_migrate_goal_to_nested_root

#[test]
fn can_migrate_goal_to_nested_root_branches() {
    let tmp = TempDir::new("can-migrate");
    let parent = tmp.path().join("parent");
    let child = parent.join("child");
    let plain = parent.join("plain");
    let disabled_only = parent.join("disabled-only");
    let sibling = tmp.path().join("sibling");
    for dir in [&parent, &child, &plain, &disabled_only, &sibling] {
        std::fs::create_dir_all(dir).unwrap();
    }
    write_text(&child.join(ARCHIVE_FILENAME), "# child\n");
    write_text(&disabled_only.join(".lighthouse").join("disabled"), "");
    let parent_str = parent.to_string_lossy().to_string();
    let child_str = child.to_string_lossy().to_string();
    let plain_str = plain.to_string_lossy().to_string();
    let disabled_str = disabled_only.to_string_lossy().to_string();
    let sibling_str = sibling.to_string_lossy().to_string();

    let id = default_goal_id("s1");
    let mut goal = lh_core::Goal::default();
    goal.fields.insert("project_root".into(), json!(parent_str));
    let mut state = lh_core::State::empty();
    state.goals.insert(id.clone(), goal.clone());
    state
        .sessions
        .insert("s1".into(), session_with(Some(&child_str), &[]));

    // non-descendants (sibling, equal, ancestor) -> false
    assert!(!can_migrate_goal_to_nested_root(
        &state,
        &id,
        &sibling_str,
        "s1",
        false
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &state,
        &id,
        &parent_str,
        "s1",
        false
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &state,
        &id,
        &tmp.str(),
        "s1",
        false
    ));
    // descendant without a marker (plain dir, disabled-only dir) -> false
    assert!(!can_migrate_goal_to_nested_root(
        &state, &id, &plain_str, "s1", false
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &state,
        &id,
        &disabled_str,
        "s1",
        false
    ));
    // descendant with marker + default-goal binding -> true
    assert!(can_migrate_goal_to_nested_root(
        &state, &id, &child_str, "s1", false
    ));
    assert!(can_migrate_goal_to_nested_root(
        &state, &id, &child_str, "s1", true
    ));

    // enabled marker alone also counts
    let enabled_child = parent.join("enabled-child");
    std::fs::create_dir_all(enabled_child.join(".lighthouse")).unwrap();
    write_text(&enabled_child.join(".lighthouse").join("enabled"), "");
    assert!(can_migrate_goal_to_nested_root(
        &state,
        &id,
        &enabled_child.to_string_lossy(),
        "s1",
        false
    ));

    // missing session / missing goal / empty root -> false
    assert!(!can_migrate_goal_to_nested_root(
        &state, &id, &child_str, "missing", false
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &state,
        "goal_missing",
        &child_str,
        "s1",
        false
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &state, &id, "", "s1", false
    ));

    // binding failures: session bound to another goal, or default id differs without session goal_id
    let mut unbound = state.clone();
    unbound.sessions.insert(
        "s_other".into(),
        session_with(Some(&child_str), &[("goal_id", json!("goal_other"))]),
    );
    assert!(!can_migrate_goal_to_nested_root(
        &unbound, &id, &child_str, "s_other", false
    ));
    let mut unbound2 = state.clone();
    unbound2
        .sessions
        .insert("s_unbound".into(), session_with(Some(&child_str), &[]));
    assert!(!can_migrate_goal_to_nested_root(
        &unbound2,
        &id,
        &child_str,
        "s_unbound",
        false
    ));

    // non-default goal: explicit binding works for migration, but automatic=false only
    let custom_id = "goal_custom";
    let mut custom = lh_core::State::empty();
    let mut cgoal = lh_core::Goal::default();
    cgoal
        .fields
        .insert("project_root".into(), json!(parent_str));
    custom.goals.insert(custom_id.into(), cgoal);
    custom.sessions.insert(
        "s_custom".into(),
        session_with(Some(&child_str), &[("goal_id", json!(custom_id))]),
    );
    assert!(can_migrate_goal_to_nested_root(
        &custom, custom_id, &child_str, "s_custom", false
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &custom, custom_id, &child_str, "s_custom", true
    ));

    // default goal: another ACTIVE session sharing the goal blocks automatic migration
    let mut shared = state.clone();
    shared.sessions.insert(
        "s_other_active".into(),
        session_with(Some(&child_str), &[("goal_id", json!(id))]),
    );
    assert!(can_migrate_goal_to_nested_root(
        &shared, &id, &child_str, "s1", false
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &shared, &id, &child_str, "s1", true
    ));
    // non-active sharers do not block
    let mut handed = shared.clone();
    handed.sessions.get_mut("s_other_active").unwrap().status = SessionStatus::HandedOff;
    assert!(can_migrate_goal_to_nested_root(
        &handed, &id, &child_str, "s1", true
    ));
    let mut ended = shared.clone();
    ended.sessions.get_mut("s_other_active").unwrap().status = SessionStatus::Ended;
    assert!(can_migrate_goal_to_nested_root(
        &ended, &id, &child_str, "s1", true
    ));
    // an active session on a different goal does not block
    let mut other_goal = shared.clone();
    other_goal.sessions.insert(
        "s_third".into(),
        session_with(Some(&child_str), &[("goal_id", json!("goal_elsewhere"))]),
    );
    other_goal
        .sessions
        .get_mut("s_other_active")
        .unwrap()
        .status = SessionStatus::Ended;
    assert!(can_migrate_goal_to_nested_root(
        &other_goal,
        &id,
        &child_str,
        "s1",
        true
    ));

    // explicit session goal_id equal to the default id also satisfies binding
    let mut explicit = state.clone();
    explicit.sessions.insert(
        "s1".into(),
        session_with(Some(&child_str), &[("goal_id", json!(id))]),
    );
    assert!(can_migrate_goal_to_nested_root(
        &explicit, &id, &child_str, "s1", true
    ));
    println!("PASS can_migrate_goal_to_nested_root branches");
}

#[test]
fn host_existing_233_shared_active_session_blocks_auto_migration() {
    let tmp = TempDir::new("233");
    let parent = tmp.path().join("nested-parent");
    let shared_child = parent.join("shared-child");
    std::fs::create_dir_all(&shared_child).unwrap();
    write_text(&parent.join(ARCHIVE_FILENAME), "# 父项目\n");
    write_text(&shared_child.join(ARCHIVE_FILENAME), "# 共享目标子项目\n");
    let parent_str = parent.to_string_lossy().to_string();
    let child_str = shared_child.to_string_lossy().to_string();

    let shared_a = "session_shared_root_a";
    let shared_b = "session_shared_root_b";
    let mut state = lh_core::State::empty();
    state
        .sessions
        .insert(shared_a.into(), session_with(Some(&child_str), &[]));
    state
        .sessions
        .insert(shared_b.into(), session_with(Some(&child_str), &[]));
    let id = default_goal_id(shared_a);
    upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &parent_str,
            session_id: Some(shared_a),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("register shared_a goal at parent");
    upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &parent_str,
            session_id: Some(shared_b),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0 + 1,
        },
    )
    .expect("share goal with shared_b");
    assert_eq!(
        state.sessions.get(shared_b).unwrap().get_extra("goal_id"),
        Some(&json!(id))
    );
    assert!(!can_migrate_goal_to_nested_root(
        &state, &id, &child_str, shared_a, true
    ));
    // explicit (automatic=false) still allowed
    assert!(can_migrate_goal_to_nested_root(
        &state, &id, &child_str, shared_a, false
    ));
    // non-active sharer no longer blocks
    state.sessions.get_mut(shared_b).unwrap().status = SessionStatus::HandedOff;
    assert!(can_migrate_goal_to_nested_root(
        &state, &id, &child_str, shared_a, true
    ));
    println!("PASS HOST-EXISTING-233 shared active session blocks automatic migration");
}

#[test]
fn host_existing_234_no_marker_no_auto_migration() {
    let tmp = TempDir::new("234");
    let plain_parent = tmp.path().join("plain-parent");
    let plain_child = plain_parent.join("ordinary-subdir");
    std::fs::create_dir_all(&plain_child).unwrap();
    write_text(&plain_parent.join(ARCHIVE_FILENAME), "# 父项目\n");
    let parent_str = plain_parent.to_string_lossy().to_string();
    let child_str = plain_child.to_string_lossy().to_string();
    let session = "session_plain_descendant";
    let mut state = state_with_session(session, session_with(Some(&child_str), &[]));
    let id = default_goal_id(session);
    upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &parent_str,
            session_id: Some(session),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: T0,
        },
    )
    .expect("goal at plain parent");
    assert!(!can_migrate_goal_to_nested_root(
        &state, &id, &child_str, session, true
    ));
    assert!(!can_migrate_goal_to_nested_root(
        &state, &id, &child_str, session, false
    ));
    // still false after allow_nested_root_migration=true through upsert
    let before = state.clone();
    let err = upsert_goal(
        &mut state,
        UpsertGoalOptions {
            id: &id,
            project_root: &child_str,
            session_id: Some(session),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: true,
            now_ms: T0 + 1,
        },
    )
    .unwrap_err();
    assert!(err.message().contains("另一个项目"));
    assert_eq!(state, before);
    println!("PASS HOST-EXISTING-234 ordinary descendant without marker cannot auto-migrate");
}
