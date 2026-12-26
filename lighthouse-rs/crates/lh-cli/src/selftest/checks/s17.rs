//! §17 嵌套根事故：嵌套项目根、真实回执与人工接力 (selftest.mjs:1815-2126,
//! HOST-EXISTING-231..254; 239-246 are L08 new coverage).

use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use lh_core::goal::{UpsertGoalOptions, can_migrate_goal_to_nested_root, upsert_goal};
use lh_core::measure::measure_session;
use lh_core::state::SessionStatus;
use lh_core::{
    Goal, Handoff, UpdateOptions, register_session, resolve_effective_model, update_state_try,
};
use serde_json::{Value, json};

use crate::selftest::checks::common::{
    archive_in, handoff_in, load_cfg, mk_session, obj, read_text, same_path, truncate_chars,
    update_locked, write_text,
};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{archive_text, default_goal_archive, default_goal_id};
use crate::selftest::support::now_ms;
use crate::selftest::support::wire::{
    append_switch_wire_for_tcid, append_wire_record, record_adopt_call, record_switch_call,
    record_switch_pre_only,
};
use crate::selftest::support::{McpChild, tool_call};

fn register_into(ctx: &Ctx, session: &str, cwd: &str, channel: &str) -> lh_core::Result<()> {
    let paths = ctx.paths.clone();
    let result = update_state_try(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(3000),
            required: true,
        },
        |s| register_session(s, &paths, session, Some(cwd), channel, "disk", now_ms()),
    );
    match result {
        Ok(_) => Ok(()),
        Err(err) => Err(err),
    }
}

fn handoff_value(h: &Handoff) -> String {
    Value::Object(h.fields.clone()).to_string()
}

fn goal_field(goal: Option<&Goal>, key: &str) -> Option<String> {
    goal.and_then(|g| g.get(key))
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub fn run(ctx: &mut Ctx) {
    let home = ctx.home.clone();
    let project = ctx.project.clone();
    let _ = project;
    let parent = ctx.home_rel("nested-parent");
    let parent_s = parent.to_string_lossy().to_string();
    let parent_archive = parent
        .join(lh_core::ARCHIVE_FILENAME)
        .to_string_lossy()
        .to_string();
    let _ = std::fs::create_dir_all(&parent);
    write_text(Path::new(&parent_archive), &archive_text("父项目"));

    let child = parent.join("项目目录").join("子项目");
    let child_s = child.to_string_lossy().to_string();
    let nested_session = "session_nested_root";
    let _ = std::fs::create_dir_all(&child);
    mk_session(&home, nested_session, &child_s, 60000);
    let _ = register_into(ctx, nested_session, &child_s, "session-start");
    let nested_goal_id = default_goal_id(nested_session);
    let goal_root = ctx
        .load_state()
        .goals
        .get(&nested_goal_id)
        .and_then(|g| g.project_root())
        .map(str::to_string);
    ctx.check_n(
        231,
        goal_root
            .as_deref()
            .map(|r| same_path(r, &parent_s))
            .unwrap_or(false),
        goal_root.clone().unwrap_or_else(|| "null".to_string()),
    );

    let child_archive = child
        .join(lh_core::ARCHIVE_FILENAME)
        .to_string_lossy()
        .to_string();
    write_text(Path::new(&child_archive), &archive_text("子项目"));
    let migration_result = {
        let paths = ctx.paths.clone();
        let cs = child_s.clone();
        update_state_try(
            &paths,
            &UpdateOptions {
                timeout_ms: Some(3000),
                required: true,
            },
            |s| {
                register_session(
                    s,
                    &paths,
                    nested_session,
                    Some(&cs),
                    "heartbeat",
                    "disk",
                    now_ms(),
                )
            },
        )
    };
    let migration_error = migration_result
        .err()
        .map(|e| e.message().to_string())
        .unwrap_or_default();
    let migrated = ctx.load_state().goals.get(&nested_goal_id).cloned();
    ctx.check_n(
        232,
        migration_error.is_empty()
            && goal_field(migrated.as_ref(), "project_root")
                .map(|r| same_path(&r, &child_s))
                .unwrap_or(false)
            && goal_field(migrated.as_ref(), "archive_path")
                .map(|a| same_path(&a, &child_archive))
                .unwrap_or(false),
        if migration_error.is_empty() {
            migrated
                .as_ref()
                .map(|g| Value::Object(g.fields.clone()).to_string())
                .unwrap_or_else(|| "null".to_string())
        } else {
            migration_error
        },
    );

    // ---- shared goal blocks automatic migration ----
    let shared_child = parent.join("项目目录").join("shared-child");
    let shared_child_s = shared_child.to_string_lossy().to_string();
    let shared_a = "session_shared_root_a";
    let shared_b = "session_shared_root_b";
    let _ = std::fs::create_dir_all(&shared_child);
    mk_session(&home, shared_a, &shared_child_s, 1000);
    mk_session(&home, shared_b, &shared_child_s, 1000);
    let _ = register_into(ctx, shared_a, &shared_child_s, "session-start");
    write_text(
        &shared_child.join(lh_core::ARCHIVE_FILENAME),
        &archive_text("共享目标子项目"),
    );
    let shared_goal_id = default_goal_id(shared_a);
    let shared_goal_archive = default_goal_archive(&parent_s, &shared_goal_id);
    {
        let paths = ctx.paths.clone();
        let scs = shared_child_s.clone();
        let ps = parent_s.clone();
        let gid = shared_goal_id.clone();
        let garch = shared_goal_archive.clone();
        let _ = update_state_try(
            &paths,
            &UpdateOptions {
                timeout_ms: Some(3000),
                required: true,
            },
            |s| -> lh_core::Result<()> {
                register_session(
                    s,
                    &paths,
                    shared_b,
                    Some(&scs),
                    "session-start",
                    "disk",
                    now_ms(),
                )?;
                upsert_goal(
                    s,
                    UpsertGoalOptions {
                        id: &gid,
                        project_root: &ps,
                        session_id: Some(shared_b),
                        title: None,
                        objective: None,
                        archive_path: Some(&garch),
                        allow_nested_root_migration: false,
                        now_ms: now_ms(),
                    },
                )?;
                Ok(())
            },
        );
    }
    let state = ctx.load_state();
    ctx.check_n(
        233,
        !can_migrate_goal_to_nested_root(
            &state,
            &default_goal_id(shared_a),
            &shared_child_s,
            shared_a,
            true,
        ),
        "",
    );

    // ---- plain descendant without markers never migrates ----
    let plain_parent = ctx.home_rel("plain-parent");
    let plain_child = plain_parent.join("ordinary-subdir");
    let plain_parent_s = plain_parent.to_string_lossy().to_string();
    let plain_child_s = plain_child.to_string_lossy().to_string();
    let plain_session = "session_plain_descendant";
    let _ = std::fs::create_dir_all(&plain_child);
    mk_session(&home, plain_session, &plain_child_s, 1000);
    {
        let paths = ctx.paths.clone();
        let pcs = plain_child_s.clone();
        let pps = plain_parent_s.clone();
        let _ = update_state_try(
            &paths,
            &UpdateOptions {
                timeout_ms: Some(3000),
                required: true,
            },
            |s| -> lh_core::Result<()> {
                register_session(
                    s,
                    &paths,
                    plain_session,
                    Some(&pcs),
                    "session-start",
                    "disk",
                    now_ms(),
                )?;
                let id = default_goal_id(plain_session);
                let archive = default_goal_archive(&pps, &id);
                if let Some(goal) = s.goals.get_mut(&id) {
                    goal.fields.insert("project_root".into(), json!(pps));
                    goal.fields.insert("archive_path".into(), json!(archive));
                }
                if let Some(sess) = s.sessions.get_mut(plain_session) {
                    sess.set_extra("goal_archive", json!(archive));
                }
                Ok(())
            },
        );
    }
    let state = ctx.load_state();
    ctx.check_n(
        234,
        !can_migrate_goal_to_nested_root(
            &state,
            &default_goal_id(plain_session),
            &plain_child_s,
            plain_session,
            true,
        ),
        "",
    );

    // ---- get_relay_context auto-converges old parent root ----
    let relay_child = parent.join("项目目录").join("relay-child");
    let relay_child_s = relay_child.to_string_lossy().to_string();
    let relay_session = "session_nested_relay_read";
    let _ = std::fs::create_dir_all(&relay_child);
    mk_session(&home, relay_session, &relay_child_s, 1000);
    let _ = register_into(ctx, relay_session, &relay_child_s, "session-start");
    let relay_archive = relay_child
        .join(lh_core::ARCHIVE_FILENAME)
        .to_string_lossy()
        .to_string();
    write_text(Path::new(&relay_archive), &archive_text("直接读档迁移"));
    let relay_read_run = ctx.mcp(&[tool_call(
        1701,
        "get_relay_context",
        json!({"session_id": relay_session}),
    )]);
    let relay_read_result = relay_read_run.tool(1701);
    ctx.check_n(
        235,
        !relay_read_result.is_error
            && relay_read_result
                .json
                .as_ref()
                .and_then(|j| j.get("project_root"))
                .and_then(Value::as_str)
                .map(|r| same_path(r, &relay_child_s))
                .unwrap_or(false)
            && relay_read_result
                .json
                .as_ref()
                .and_then(|j| j.get("archive_path"))
                .and_then(Value::as_str)
                .map(|a| same_path(a, &relay_archive))
                .unwrap_or(false),
        truncate_chars(&relay_read_result.text, 220),
    );

    // ---- explicit nested migration ----
    let request_child = parent.join("项目目录").join("request-child");
    let request_child_s = request_child.to_string_lossy().to_string();
    let request_session = "session_nested_request";
    let _ = std::fs::create_dir_all(&request_child);
    mk_session(&home, request_session, &request_child_s, 1000);
    let _ = register_into(ctx, request_session, &request_child_s, "session-start");
    write_text(
        &request_child.join(lh_core::ARCHIVE_FILENAME),
        &archive_text("显式子项目根"),
    );
    let explicit_archive = request_child
        .join("explicit-goal.md")
        .to_string_lossy()
        .to_string();
    write_text(
        Path::new(&explicit_archive),
        &archive_text("显式子项目档案"),
    );
    let nested_args = json!({
        "session_id": request_session,
        "handoff_prompt": "显式迁移到子项目",
        "goal_archive": explicit_archive,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    record_switch_call(&home, request_session, &nested_args);
    let nested_run = ctx.mcp(&[tool_call(
        1702,
        "request_window_switch",
        nested_args.clone(),
    )]);
    let nested_result = nested_run.tool(1702);
    let nested_root = nested_result
        .json
        .as_ref()
        .and_then(|j| j.pointer("/goal/project_root"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let nested_path = nested_result
        .json
        .as_ref()
        .and_then(|j| j.pointer("/goal/archive_path"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        236,
        !nested_result.is_error
            && nested_root
                .as_deref()
                .map(|r| same_path(r, &request_child_s))
                .unwrap_or(false)
            && nested_path
                .as_deref()
                .map(|p| same_path(p, &explicit_archive))
                .unwrap_or(false),
        truncate_chars(&nested_result.text, 220),
    );
    let formal_root = ctx
        .load_state()
        .goals
        .get(&default_goal_id(request_session))
        .and_then(|g| g.project_root())
        .map(str::to_string);
    ctx.check_n(
        237,
        formal_root
            .as_deref()
            .map(|r| same_path(r, &parent_s))
            .unwrap_or(false),
        formal_root.unwrap_or_else(|| "null".to_string()),
    );
    let mut relative_args = nested_args.clone();
    if let Value::Object(map) = &mut relative_args {
        map.insert("handoff_prompt".into(), json!("相对路径显式迁移"));
        map.insert("goal_archive".into(), json!("explicit-goal.md"));
    }
    record_switch_call(&home, request_session, &relative_args);
    let relative_run = ctx.mcp(&[tool_call(1707, "request_window_switch", relative_args)]);
    let relative_result = relative_run.tool(1707);
    ctx.check_n(
        238,
        !relative_result.is_error
            && relative_result
                .json
                .as_ref()
                .and_then(|j| j.pointer("/goal/archive_path"))
                .and_then(Value::as_str)
                .map(|p| same_path(p, &explicit_archive))
                .unwrap_or(false),
        truncate_chars(&relative_result.text, 200),
    );

    host_existing_239_to_246(ctx, &parent, &parent_s, &parent_archive);

    // ---- 247: clipboard truth via MCP subprocess ----
    let clipboard_session = "session_clipboard_truth";
    mk_session(&home, clipboard_session, &child_s, 1000);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": clipboard_session}),
    );
    let clipboard_args = json!({
        "session_id": clipboard_session,
        "handoff_prompt": "剪贴板真实回执",
        "dry_run": true,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    record_switch_call(&home, clipboard_session, &clipboard_args);
    let clipboard_run = ctx.mcp(&[tool_call(1703, "request_window_switch", clipboard_args)]);
    let clipboard_result = clipboard_run.tool(1703);
    let next_steps: Vec<String> = clipboard_result
        .json
        .as_ref()
        .and_then(|j| j.get("next_steps"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|v| v.as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    ctx.check_n(
        247,
        !clipboard_result.is_error
            && clipboard_result
                .json
                .as_ref()
                .and_then(|j| j.get("clipboard_set"))
                .and_then(Value::as_bool)
                == Some(false)
            && !next_steps
                .iter()
                .any(|x| x.contains("已放入剪贴板") || x.contains("已复制到剪贴板"))
            && next_steps.iter().any(|x| x.contains("未写入剪贴板")),
        clipboard_result.text.chars().take(240).collect::<String>(),
    );

    // ---- 248/249: manual adopt inherits goal and collapses source ----
    let manual_handoff_id = "h_manual_verified";
    let manual_archive_path = child
        .join(".lighthouse")
        .join("goals")
        .join("manual-goal.md");
    let manual_archive = manual_archive_path.to_string_lossy().to_string();
    if let Some(parent_dir) = manual_archive_path.parent() {
        let _ = std::fs::create_dir_all(parent_dir);
    }
    write_text(&manual_archive_path, &archive_text("人工接力目标"));
    update_locked(&ctx.paths, |s| {
        s.handoffs.push(Handoff::new(obj(json!({
            "id": manual_handoff_id,
            "from": clipboard_session,
            "to": null,
            "cwd": child_s,
            "project_root": child_s,
            "goal_id": "goal_manual_verified",
            "goal_title": "人工接力目标",
            "goal_objective": "验证人工接力绑定",
            "goal_archive": manual_archive,
            "at": now_ms(),
            "method": "api",
            "status": "failed",
            "error": "旧会话未配置模型（agent_config.model 为空），拒绝裸跑新会话；创建前失败",
        }))));
    });
    let manual_target = "session_manual_target";
    mk_session(&home, manual_target, &child_s, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": manual_target}));
    let adopt_args = json!({
        "session_id": manual_target,
        "handoff_id": manual_handoff_id,
        "goal_id": "goal_manual_verified",
    });
    record_adopt_call(&home, manual_target, &adopt_args);
    let adopt_run = ctx.mcp(&[tool_call(1704, "adopt_handoff", adopt_args)]);
    let adopt_result = adopt_run.tool(1704);
    let adopted_state = ctx.load_state();
    let adopted_sess = adopted_state.sessions.get(manual_target);
    let adopted_goal = adopted_sess.and_then(|s| s.goal_id()).map(str::to_string);
    let adopted_archive = adopted_sess
        .and_then(|s| s.get_extra("goal_archive"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let handoff_to = adopted_state
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(manual_handoff_id))
        .and_then(|h| h.get_str("to"))
        .map(str::to_string);
    ctx.check_n(
        248,
        !adopt_result.is_error
            && adopted_goal.as_deref() == Some("goal_manual_verified")
            && adopted_archive
                .as_deref()
                .map(|a| same_path(a, &manual_archive))
                .unwrap_or(false)
            && handoff_to.as_deref() == Some(manual_target),
        adopt_result.text.chars().take(240).collect::<String>(),
    );
    let warnings_len = adopt_result
        .json
        .as_ref()
        .and_then(|j| j.get("warnings"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    ctx.check_n(
        249,
        adopt_result
            .json
            .as_ref()
            .and_then(|j| j.get("source_status"))
            .and_then(Value::as_str)
            == Some("handed_off")
            && adopt_result
                .json
                .as_ref()
                .and_then(|j| j.get("record_updated"))
                .and_then(Value::as_bool)
                == Some(false)
            && warnings_len > 0,
        adopt_result
            .json
            .as_ref()
            .and_then(|j| j.get("warnings"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // ---- 250: forged handoff id rejected ----
    let forged_target = "session_manual_forged";
    mk_session(&home, forged_target, &child_s, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": forged_target}));
    let forged_args = json!({
        "session_id": forged_target,
        "handoff_id": "h_not_in_state",
        "goal_id": "goal_manual_verified",
    });
    record_adopt_call(&home, forged_target, &forged_args);
    let forged_run = ctx.mcp(&[tool_call(1705, "adopt_handoff", forged_args)]);
    let forged_result = forged_run.tool(1705);
    let forged_goal = ctx
        .load_state()
        .sessions
        .get(forged_target)
        .and_then(|s| s.goal_id())
        .map(str::to_string);
    ctx.check_n(
        250,
        forged_result.is_error
            && forged_goal.as_deref() == Some(default_goal_id(forged_target).as_str()),
        forged_result.text.chars().take(180).collect::<String>(),
    );

    // ---- 251: concurrent adopt race, single winner ----
    let adopt_race_target = "session_adopt_race_target";
    mk_session(&home, adopt_race_target, &child_s, 1000);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": adopt_race_target}),
    );
    let adopt_race_ids = ["h_adopt_race_1", "h_adopt_race_2"];
    {
        let ids = adopt_race_ids;
        let cs = child_s.clone();
        update_locked(&ctx.paths, move |s| {
            for (index, id) in ids.iter().enumerate() {
                let n = index + 1;
                let goal_id = format!("goal_adopt_race_{n}");
                s.handoffs.push(Handoff::new(obj(json!({
                    "id": id,
                    "from": if index == 0 { clipboard_session } else { nested_session },
                    "to": null,
                    "cwd": cs,
                    "project_root": cs,
                    "goal_id": goal_id,
                    "goal_title": format!("并发人工目标{n}"),
                    "goal_objective": "验证并发绑定",
                    "goal_archive": default_goal_archive(&cs, &goal_id),
                    "at": now_ms(),
                    "method": "api",
                    "status": "failed",
                    "launch_outcome": "not_created",
                }))));
            }
        });
    }
    let adopt_race_args: Vec<Value> = adopt_race_ids
        .iter()
        .map(|handoff_id| json!({"session_id": adopt_race_target, "handoff_id": handoff_id}))
        .collect();
    for args in &adopt_race_args {
        record_adopt_call(&home, adopt_race_target, args);
    }
    let mut child_a = McpChild::spawn(&home, &ctx.mcp_exe, &[]);
    child_a.send_json(&tool_call(
        1708,
        "adopt_handoff",
        adopt_race_args[0].clone(),
    ));
    child_a.close_stdin();
    let mut child_b = McpChild::spawn(&home, &ctx.mcp_exe, &[]);
    child_b.send_json(&tool_call(
        1709,
        "adopt_handoff",
        adopt_race_args[1].clone(),
    ));
    child_b.close_stdin();
    let run_a = child_a.finish_mcp(30_000);
    let run_b = child_b.finish_mcp(30_000);
    let res_a = run_a.tool(1708);
    let res_b = run_b.tool(1709);
    let adopt_race_state = ctx.load_state();
    let race_ok_count = [!res_a.is_error, !res_b.is_error]
        .iter()
        .filter(|ok| **ok)
        .count();
    let race_err_count = [res_a.is_error, res_b.is_error]
        .iter()
        .filter(|err| **err)
        .count();
    let to_count = adopt_race_state
        .handoffs
        .iter()
        .filter(|h| h.get_str("to") == Some(adopt_race_target))
        .count();
    ctx.check_n(
        251,
        race_ok_count == 1 && race_err_count == 1 && to_count == 1,
        format!(
            "{} | {}",
            res_a.text.chars().take(100).collect::<String>(),
            res_b.text.chars().take(100).collect::<String>()
        ),
    );

    // ---- 252: substantive default archive blocks adopt ----
    let substantive_target = "session_adopt_substantive";
    mk_session(&home, substantive_target, &child_s, 1000);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": substantive_target}),
    );
    let substantive_archive_path = {
        let st = ctx.load_state();
        let goal = lh_core::goal::goal_for_session(&st, substantive_target);
        goal.archive_path().unwrap_or("").to_string()
    };
    if let Some(parent_dir) = Path::new(&substantive_archive_path).parent() {
        let _ = std::fs::create_dir_all(parent_dir);
    }
    write_text(
        Path::new(&substantive_archive_path),
        "# 当前窗口已有独立工作\n",
    );
    {
        let cs = child_s.clone();
        update_locked(&ctx.paths, move |s| {
            s.handoffs.push(Handoff::new(obj(json!({
                "id": "h_adopt_substantive",
                "from": nested_session,
                "to": null,
                "cwd": cs,
                "project_root": cs,
                "goal_id": "goal_adopt_substantive",
                "goal_title": "不得覆盖现有工作",
                "goal_objective": "验证实质档案保护",
                "goal_archive": default_goal_archive(&cs, "goal_adopt_substantive"),
                "at": now_ms(),
                "method": "api",
                "status": "failed",
                "launch_outcome": "not_created",
            }))));
        });
    }
    let substantive_args = json!({
        "session_id": substantive_target,
        "handoff_id": "h_adopt_substantive",
    });
    record_adopt_call(&home, substantive_target, &substantive_args);
    let substantive_run = ctx.mcp(&[tool_call(1710, "adopt_handoff", substantive_args)]);
    let substantive_result = substantive_run.tool(1710);
    let substantive_goal = ctx
        .load_state()
        .sessions
        .get(substantive_target)
        .and_then(|s| s.goal_id())
        .map(str::to_string);
    ctx.check_n(
        252,
        substantive_result.is_error
            && substantive_result.text.contains("实质档案")
            && substantive_goal
                .as_deref()
                .map(|g| g == default_goal_id(substantive_target))
                .unwrap_or(false),
        substantive_result
            .text
            .chars()
            .take(200)
            .collect::<String>(),
    );

    // ---- 253: unreadable default archive (directory) fails closed ----
    let unreadable_target = "session_adopt_unreadable_archive";
    mk_session(&home, unreadable_target, &child_s, 1000);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": unreadable_target}),
    );
    let unreadable_archive_path = {
        let st = ctx.load_state();
        let goal = lh_core::goal::goal_for_session(&st, unreadable_target);
        goal.archive_path().unwrap_or("").to_string()
    };
    let _ = std::fs::create_dir_all(&unreadable_archive_path);
    {
        let cs = child_s.clone();
        update_locked(&ctx.paths, move |s| {
            s.handoffs.push(Handoff::new(obj(json!({
                "id": "h_adopt_unreadable",
                "from": nested_session,
                "to": null,
                "cwd": cs,
                "project_root": cs,
                "goal_id": "goal_adopt_unreadable",
                "goal_title": "读取异常不得当作不存在",
                "goal_objective": "验证 fail-closed",
                "goal_archive": default_goal_archive(&cs, "goal_adopt_unreadable"),
                "at": now_ms(),
                "method": "api",
                "status": "failed",
                "launch_outcome": "not_created",
            }))));
        });
    }
    let unreadable_args = json!({
        "session_id": unreadable_target,
        "handoff_id": "h_adopt_unreadable",
    });
    record_adopt_call(&home, unreadable_target, &unreadable_args);
    let unreadable_run = ctx.mcp(&[tool_call(1711, "adopt_handoff", unreadable_args)]);
    let unreadable_result = unreadable_run.tool(1711);
    let unreadable_goal = ctx
        .load_state()
        .sessions
        .get(unreadable_target)
        .and_then(|s| s.goal_id())
        .map(str::to_string);
    ctx.check_n(
        253,
        unreadable_result.is_error
            && unreadable_result.text.contains("无法读取")
            && unreadable_goal
                .as_deref()
                .map(|g| g == default_goal_id(unreadable_target))
                .unwrap_or(false),
        unreadable_result.text.chars().take(200).collect::<String>(),
    );

    // ---- 254: delayed caller proof is found by bounded wait ----
    // Real host order: Pre hook provenance (with tool_call_id) is recorded synchronously BEFORE MCP
    // tools/call; the agent wire tool.call flushes asynchronously afterwards (150ms delay here).
    let race_session = "session_caller_race";
    let race_args = json!({
        "session_id": race_session,
        "handoff_prompt": "主会话凭据延迟落盘",
        "dry_run": true,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    mk_session(&home, race_session, &child_s, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": race_session}));
    let race_tc = record_switch_pre_only(&home, race_session, &race_args, now_ms());
    let mut race_child = McpChild::spawn(&home, &ctx.mcp_exe, &[]);
    race_child.send_json(&tool_call(1706, "request_window_switch", race_args.clone()));
    race_child.close_stdin();
    thread::sleep(Duration::from_millis(150));
    append_switch_wire_for_tcid(&home, race_session, &race_args, &race_tc, now_ms());
    let raced = race_child.finish_mcp(30_000);
    let race_result = raced.tool(1706);
    ctx.check_n(
        254,
        !race_result.is_error
            && race_result
                .json
                .as_ref()
                .and_then(|j| j.get("caller_agent"))
                .and_then(Value::as_str)
                == Some("main"),
        race_result.text.chars().take(220).collect::<String>(),
    );
    let _ = (
        read_text,
        handoff_in,
        archive_in,
        PathBuf::new(),
        handoff_value,
    );
}

/// HOST-EXISTING-239..246 (L08 new coverage, §17): the registration-conflict fixture must not
/// break Stop / subagent markers / revive, and the effective model must follow the newest wire
/// evidence (`profile.bind` then `usage.record`).
pub fn host_existing_239_to_246(
    ctx: &mut Ctx,
    parent: &Path,
    parent_s: &str,
    parent_archive: &str,
) {
    let home = ctx.home.clone();
    let parent = parent.to_path_buf();
    let parent_s = parent_s.to_string();
    let parent_archive = parent_archive.to_string();
    let child_s = parent
        .join("项目目录")
        .join("子项目")
        .to_string_lossy()
        .to_string();

    let conflict_child = parent.join("项目目录").join("conflict-child");
    let conflict_child_s = conflict_child.to_string_lossy().to_string();
    let conflict_session = "session_hook_goal_conflict";
    let _ = std::fs::create_dir_all(&conflict_child);
    mk_session(&home, conflict_session, &conflict_child_s, 60000);
    {
        let paths = ctx.paths.clone();
        let ccs = conflict_child_s.clone();
        let ps = parent_s.clone();
        let pa = parent_archive.clone();
        let _ = update_state_try(
            &paths,
            &UpdateOptions {
                timeout_ms: Some(3000),
                required: true,
            },
            |s| -> lh_core::Result<()> {
                register_session(
                    s,
                    &paths,
                    conflict_session,
                    Some(&ccs),
                    "session-start",
                    "disk",
                    now_ms(),
                )?;
                if let Some(sess) = s.sessions.get_mut(conflict_session) {
                    sess.set_extra("goal_id", json!("goal_unrelated_conflict"));
                    sess.set_extra("goal_archive", json!(pa));
                }
                s.goals.insert(
                    "goal_unrelated_conflict".to_string(),
                    Goal::new(obj(json!({
                        "id": "goal_unrelated_conflict",
                        "project_root": ps,
                        "archive_path": pa,
                        "created_at": now_ms(),
                        "updated_at": now_ms(),
                        "status": "active",
                    }))),
                );
                Ok(())
            },
        );
    }
    write_text(
        &conflict_child.join(lh_core::ARCHIVE_FILENAME),
        &archive_text("冲突子项目"),
    );
    let conflict_stop = ctx.hook("stop", &json!({"session_id": conflict_session}));
    ctx.check_n(
        239,
        conflict_stop.status == Some(2),
        format!(
            "exit={:?} err={}",
            conflict_stop.status,
            conflict_stop.stderr.chars().take(140).collect::<String>()
        ),
    );
    let registration_error = ctx
        .load_state()
        .sessions
        .get(conflict_session)
        .and_then(|s| s.get_extra("registration_error"))
        .map(lh_core::js::js_truthy)
        .unwrap_or(false);
    ctx.check_n(
        240,
        registration_error && conflict_stop.stderr.contains("目标注册异常"),
        conflict_stop.stderr.chars().take(220).collect::<String>(),
    );
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": conflict_session, "agentId": "agent-conflict"}),
    );
    let has_marker = ctx
        .load_state()
        .sessions
        .get(conflict_session)
        .map(|s| s.subagents.contains_key("agent-conflict"))
        .unwrap_or(false);
    ctx.check_n(241, has_marker, "");
    let _ = ctx.hook(
        "subagent-stop",
        &json!({"session_id": conflict_session, "agentId": "agent-conflict"}),
    );
    let has_marker_after = ctx
        .load_state()
        .sessions
        .get(conflict_session)
        .map(|s| s.subagents.contains_key("agent-conflict"))
        .unwrap_or(false);
    ctx.check_n(242, !has_marker_after, "");

    update_locked(&ctx.paths, |s| {
        if let Some(sess) = s.sessions.get_mut(conflict_session) {
            sess.status = SessionStatus::HandedOff;
        }
    });
    let revive_handed_off = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": conflict_session}),
    );
    let status_after_revive = ctx
        .load_state()
        .sessions
        .get(conflict_session)
        .map(|s| s.status.as_str().to_string())
        .unwrap_or_default();
    ctx.check_n(
        243,
        status_after_revive == "active" && revive_handed_off.stdout.contains("目标注册异常"),
        format!(
            "status={} stdout={}",
            status_after_revive,
            revive_handed_off
                .stdout
                .chars()
                .take(120)
                .collect::<String>()
        ),
    );
    update_locked(&ctx.paths, |s| {
        if let Some(sess) = s.sessions.get_mut(conflict_session) {
            sess.status = SessionStatus::Ended;
        }
    });
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": conflict_session}),
    );
    let status_after_ended_revive = ctx
        .load_state()
        .sessions
        .get(conflict_session)
        .map(|s| s.status.as_str().to_string())
        .unwrap_or_default();
    ctx.check_n(
        244,
        status_after_ended_revive == "active",
        status_after_ended_revive,
    );

    // ---- 245/246: effective model follows newest wire evidence ----
    let model_switch = "session_model_switch";
    mk_session(&home, model_switch, &child_s, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": model_switch}));
    let model_state = ctx.load_state();
    let model_cfg = load_cfg(&ctx.paths);
    let measured_input = model_state
        .sessions
        .get(model_switch)
        .and_then(|s| s.measure.as_ref())
        .map(|m| Value::Object(m.clone()));
    if let Some(m) = measure_session(
        &ctx.paths,
        model_switch,
        &model_cfg,
        measured_input.as_ref(),
        now_ms(),
    ) {
        let cache = match m.cache.to_value() {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        update_locked(&ctx.paths, move |s| {
            if let Some(sess) = s.sessions.get_mut(model_switch) {
                sess.measure = Some(cache.clone());
            }
        });
    }
    append_wire_record(
        &home,
        model_switch,
        "main",
        &json!({"type": "profile.bind", "modelAlias": "test/model-b", "time": now_ms()}),
    );
    let switched = resolve_effective_model(
        &ctx.paths,
        model_switch,
        Some(&json!({"agent_config": null})),
        None,
    );
    ctx.check_n(
        245,
        switched.model.as_deref() == Some("test/model-b"),
        format!("model={:?} source={}", switched.model, switched.source),
    );
    append_wire_record(
        &home,
        model_switch,
        "main",
        &json!({"type": "usage.record", "model": "test/model-c", "usage": {"inputOther": 1}, "time": now_ms() + 1}),
    );
    let newest = resolve_effective_model(
        &ctx.paths,
        model_switch,
        Some(&json!({"agent_config": null})),
        None,
    );
    ctx.check_n(
        246,
        newest.model.as_deref() == Some("test/model-c"),
        format!("model={:?} source={}", newest.model, newest.source),
    );
}
