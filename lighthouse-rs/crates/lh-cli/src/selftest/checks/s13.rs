//! §13 同项目多目标、目标识别与档案隔离 (selftest.mjs:1311-1443, HOST-EXISTING-177..194).

use std::path::Path;

use lh_core::goal::{UpsertGoalOptions, resolve_goal_archive, upsert_goal};
use serde_json::{Value, json};

use crate::selftest::checks::common::{
    archive_in, exists, mk_session, read_text, same_path, truncate_chars, write_json, write_text,
};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::append_json_line;
use crate::selftest::support::now_ms;
use crate::selftest::support::wire::{record_switch_call, record_switch_call_by};
use crate::selftest::support::{tool_call, tool_result};

fn write_goal_archive(project: &str, name: &str, marker: &str) -> String {
    let file = Path::new(project)
        .join(".lighthouse")
        .join("goals")
        .join(format!("{name}.md"));
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = [
        format!("# {marker}"),
        String::new(),
        "## 七 本项目所需能力".to_string(),
        "- Skill: test-skill".to_string(),
        String::new(),
        "## 八 用户长期指令与阶段目标".to_string(),
        format!("- {marker} 完成后暂停"),
        String::new(),
    ]
    .join("\n");
    write_text(&file, &text);
    file.to_string_lossy().to_string()
}

fn make_goal_args(session: &str, id: &str, title: &str, archive: &str, marker: &str) -> Value {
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
}

fn goal_path<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a str> {
    v.and_then(|x| x.get("goal"))
        .and_then(|g| g.get(key))
        .and_then(Value::as_str)
}

pub fn run(ctx: &mut Ctx) {
    let project = ctx.project.clone();
    let home = ctx.home.clone();
    let goal_session_a = "session_goal_a";
    let goal_session_b = "session_goal_b";
    mk_session(&home, goal_session_a, &project, 1000);
    mk_session(&home, goal_session_b, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": goal_session_a}));
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": goal_session_b}));
    let goal_a_id = crate::selftest::fixture::default_goal_id(goal_session_a);
    let goal_b_id = crate::selftest::fixture::default_goal_id(goal_session_b);
    let default_archive_a = crate::selftest::fixture::default_goal_archive(&project, &goal_a_id);
    let default_archive_b = crate::selftest::fixture::default_goal_archive(&project, &goal_b_id);
    let default_state = ctx.load_state();
    let sess_a_archive = default_state
        .sessions
        .get(goal_session_a)
        .and_then(|s| s.get_extra("goal_archive"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let sess_b_archive = default_state
        .sessions
        .get(goal_session_b)
        .and_then(|s| s.get_extra("goal_archive"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        177,
        sess_a_archive.as_deref() == Some(default_archive_a.as_str())
            && sess_b_archive.as_deref() == Some(default_archive_b.as_str())
            && default_archive_a != default_archive_b,
        format!("{} / {}", default_archive_a, default_archive_b),
    );
    let root_archive = archive_in(&project);
    ctx.check_n(
        178,
        !same_path(&default_archive_a, &root_archive)
            && !same_path(&default_archive_b, &root_archive),
        "",
    );

    let goal_run = ctx.mcp(&[
        tool_call(1301, "get_context_status", json!({"goal_id": goal_b_id})),
        tool_call(1302, "get_context_status", json!({"cwd": project})),
        tool_call(
            1303,
            "get_relay_context",
            json!({"session_id": goal_session_a}),
        ),
        tool_call(
            1304,
            "get_relay_context",
            json!({"session_id": goal_session_b}),
        ),
        tool_call(1305, "get_relay_context", json!({"cwd": project})),
    ]);
    let goal_b_status = goal_run.tool(1301);
    let same_cwd = goal_run.tool(1302);
    let default_read_a = goal_run.tool(1303);
    let default_read_b = goal_run.tool(1304);
    let guessed_read = goal_run.tool(1305);

    let gb_ok = !goal_b_status.is_error
        && goal_b_status
            .json
            .as_ref()
            .and_then(|j| j.get("session_id"))
            .and_then(Value::as_str)
            == Some(goal_session_b)
        && goal_b_status
            .json
            .as_ref()
            .and_then(|j| j.pointer("/goal/id"))
            .and_then(Value::as_str)
            == Some(goal_b_id.as_str());
    ctx.check_n(179, gb_ok, truncate_chars(&goal_b_status.text, 180));

    let candidates = same_cwd
        .json
        .as_ref()
        .and_then(|j| j.get("candidates"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_goal = |id: &str| {
        candidates
            .iter()
            .any(|c| c.get("goal_id").and_then(Value::as_str) == Some(id))
    };
    ctx.check_n(
        180,
        same_cwd
            .json
            .as_ref()
            .and_then(|j| j.get("session_id"))
            .map(|v| v.is_null())
            .unwrap_or(false)
            && has_goal(&goal_a_id)
            && has_goal(&goal_b_id),
        "",
    );
    let ra_ok = !default_read_a.is_error
        && default_read_a
            .json
            .as_ref()
            .and_then(|j| j.get("archive_path"))
            .and_then(Value::as_str)
            .map(|p| same_path(p, &default_archive_a))
            .unwrap_or(false);
    let rb_ok = !default_read_b.is_error
        && default_read_b
            .json
            .as_ref()
            .and_then(|j| j.get("archive_path"))
            .and_then(Value::as_str)
            .map(|p| same_path(p, &default_archive_b))
            .unwrap_or(false);
    ctx.check_n(181, ra_ok && rb_ok, "");
    ctx.check_n(
        182,
        guessed_read.is_error
            && (guessed_read.text.contains("不会仅凭 cwd")
                || guessed_read.text.contains("无法安全判断")),
        truncate_chars(&guessed_read.text, 180),
    );

    let archive_a = write_goal_archive(&project, "goal-a", "目标甲");
    let archive_b = write_goal_archive(&project, "goal-b", "目标乙");

    let args_a = make_goal_args(goal_session_a, "goal_A", "目标甲", &archive_a, "目标甲");
    record_switch_call(&home, goal_session_a, &args_a);
    let run_a = ctx.mcp(&[tool_call(1310, "request_window_switch", args_a)]);
    let result_a = run_a.tool(1310);
    let result_a_handoff = result_a
        .json
        .as_ref()
        .and_then(|j| j.get("handoff_id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        183,
        !result_a.is_error
            && goal_path(result_a.json.as_ref(), "id") == Some("goal_A")
            && goal_path(result_a.json.as_ref(), "archive_path")
                .map(|p| same_path(p, &archive_a))
                .unwrap_or(false)
            && result_a_handoff
                .as_deref()
                .map(|h| !h.is_empty())
                .unwrap_or(false),
        truncate_chars(&result_a.text, 220),
    );
    let consume_a = crate::selftest::checks::common::handoff_in(&project);
    ctx.check_n(
        184,
        exists(Path::new(&consume_a))
            && read_text(Path::new(&consume_a)).contains("目标ID：goal_A"),
        "",
    );
    let _ = std::fs::remove_file(&consume_a);

    let args_b = make_goal_args(goal_session_b, "goal_B", "目标乙", &archive_b, "目标乙");
    record_switch_call(&home, goal_session_b, &args_b);
    let run_b = ctx.mcp(&[tool_call(1311, "request_window_switch", args_b)]);
    let result_b = run_b.tool(1311);
    let result_b_handoff = result_b
        .json
        .as_ref()
        .and_then(|j| j.get("handoff_id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        185,
        !result_b.is_error
            && goal_path(result_b.json.as_ref(), "id") == Some("goal_B")
            && goal_path(result_b.json.as_ref(), "archive_path")
                .map(|p| same_path(p, &archive_b))
                .unwrap_or(false)
            && result_b_handoff != result_a_handoff,
        truncate_chars(&result_b.text, 220),
    );
    let _ = std::fs::remove_file(&consume_a);

    let relay_read = ctx.mcp(&[
        tool_call(1312, "get_relay_context", json!({"goal_id": "goal_A"})),
        tool_call(1313, "get_relay_context", json!({"goal_id": "goal_B"})),
        tool_call(1314, "get_monitor_state", json!({})),
    ]);
    let read_a = relay_read.tool(1312);
    let read_b = relay_read.tool(1313);
    let monitor = relay_read.tool(1314);
    let read_a_ok = !read_a.is_error
        && read_a
            .json
            .as_ref()
            .and_then(|j| j.get("archive_path"))
            .and_then(Value::as_str)
            .map(|p| same_path(p, &archive_a))
            .unwrap_or(false)
        && read_a
            .json
            .as_ref()
            .and_then(|j| j.pointer("/sections/user_directives"))
            .and_then(Value::as_str)
            .map(|s| s.contains("目标甲"))
            .unwrap_or(false);
    ctx.check_n(186, read_a_ok, truncate_chars(&read_a.text, 180));
    let read_b_ok = !read_b.is_error
        && read_b
            .json
            .as_ref()
            .and_then(|j| j.get("archive_path"))
            .and_then(Value::as_str)
            .map(|p| same_path(p, &archive_b))
            .unwrap_or(false)
        && read_b
            .json
            .as_ref()
            .and_then(|j| j.pointer("/sections/user_directives"))
            .and_then(Value::as_str)
            .map(|s| s.contains("目标乙"))
            .unwrap_or(false);
    ctx.check_n(187, read_b_ok, truncate_chars(&read_b.text, 180));
    let monitor_ok = monitor.json.as_ref().map(|j| {
        let goals = j
            .get("goals")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        ["goal_A", "goal_B"].iter().all(|id| {
            goals
                .iter()
                .any(|g| g.get("id").and_then(Value::as_str) == Some(*id))
        })
    });
    ctx.check_n(188, monitor_ok == Some(true), "");
    let goal_state = ctx.load_state();
    let sess_a_goal = goal_state
        .sessions
        .get(goal_session_a)
        .and_then(|s| s.goal_id())
        .map(str::to_string);
    let sess_b_goal = goal_state
        .sessions
        .get(goal_session_b)
        .and_then(|s| s.goal_id())
        .map(str::to_string);
    let handoff_a = goal_state
        .handoffs
        .iter()
        .any(|h| h.get_str("goal_id") == Some("goal_A"));
    let handoff_b = goal_state
        .handoffs
        .iter()
        .any(|h| h.get_str("goal_id") == Some("goal_B"));
    ctx.check_n(
        189,
        sess_a_goal.as_deref() == Some("goal_A")
            && sess_b_goal.as_deref() == Some("goal_B")
            && handoff_a
            && handoff_b,
        "",
    );

    let goal_session_c = "session_goal_c";
    mk_session(&home, goal_session_c, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": goal_session_c}));
    let switch_existing_args = json!({
        "session_id": goal_session_c,
        "handoff_prompt": "汇合到既有目标甲",
        "goal_id": "goal_A",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 目标甲完成后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    record_switch_call(&home, goal_session_c, &switch_existing_args);
    let switch_existing_run = ctx.mcp(&[tool_call(
        1320,
        "request_window_switch",
        switch_existing_args,
    )]);
    let switch_existing = switch_existing_run.tool(1320);
    ctx.check_n(
        190,
        !switch_existing.is_error
            && goal_path(switch_existing.json.as_ref(), "archive_path")
                .map(|p| same_path(p, &archive_a))
                .unwrap_or(false)
            && goal_path(switch_existing.json.as_ref(), "title") == Some("目标甲"),
        truncate_chars(&switch_existing.text, 200),
    );

    let switch_new_args = json!({
        "session_id": goal_session_c,
        "handoff_prompt": "切换到全新目标丙",
        "goal_id": "goal_C_new",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 目标丙完成后暂停",
        "work_line": "production",
        "handoff_intent": "continue",
        "dry_run": true,
    });
    record_switch_call(&home, goal_session_c, &switch_new_args);
    let switch_new_run = ctx.mcp(&[tool_call(1321, "request_window_switch", switch_new_args)]);
    let switch_new = switch_new_run.tool(1321);
    let expected_c = crate::selftest::fixture::default_goal_archive(&project, "goal_C_new");
    ctx.check_n(
        191,
        !switch_new.is_error
            && goal_path(switch_new.json.as_ref(), "archive_path")
                .map(|p| same_path(p, &expected_c))
                .unwrap_or(false)
            && goal_path(switch_new.json.as_ref(), "archive_path")
                .map(|p| !same_path(p, &default_archive_a))
                .unwrap_or(false),
        truncate_chars(&switch_new.text, 200),
    );
    let slug1 = crate::selftest::fixture::default_goal_archive(&project, "goal/a");
    let slug2 = crate::selftest::fixture::default_goal_archive(&project, "goal:a");
    ctx.check_n(192, slug1 != slug2, format!("{slug1} / {slug2}"));

    let mut cross_state = ctx.load_state();
    let cross = upsert_goal(
        &mut cross_state,
        UpsertGoalOptions {
            id: "goal_A",
            project_root: &ctx.empty_project,
            session_id: Some(goal_session_a),
            title: None,
            objective: None,
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: now_ms(),
        },
    );
    let cross_project = match cross {
        Ok(_) => false,
        Err(err) => err.message().contains("另一个项目") || err.message().contains("跨项目"),
    };
    ctx.check_n(193, cross_project, "");
    let escaped = resolve_goal_archive(&project, Some("../outside.md"), None).is_err();
    ctx.check_n(194, escaped, "");
    let _ = (
        write_json,
        record_switch_call_by,
        append_json_line,
        tool_result,
    );
}
