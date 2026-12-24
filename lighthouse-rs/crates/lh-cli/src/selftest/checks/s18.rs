//! §18 API 有效模型、dry-run 预检与失败身份回滚 (selftest.mjs:2129-2545,
//! HOST-EXISTING-255..274; 264 merges two executions).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use lh_core::{Paths, State, UpdateOptions, load_state, update_state_try};
use serde_json::{Value, json};

use crate::selftest::checks::common::{
    mk_session, read_text, truncate_chars, write_json, write_text,
};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{default_goal_id, write_text_direct};
use crate::selftest::support::fake_server::{
    FakeRequest, FakeResponse, FakeServer, add_instance_file, decode_uri_component,
    remove_instance_file,
};
use crate::selftest::support::wire::record_switch_call;
use crate::selftest::support::{
    KeepaliveMcp, ToolResult, mcp_call_keepalive, run_hook, tool_call, tool_result,
};

#[derive(Default)]
pub struct Section18State {
    mode: String,
    mode_source: String,
    created_count: usize,
    profile_bodies: Vec<Option<Value>>,
}

fn reload_state(paths: &Paths) -> State {
    load_state(paths).unwrap_or_else(|_| State::empty())
}

fn poll_until<F: Fn(&State) -> bool>(paths: &Paths, max_wait_ms: u64, predicate: F) -> bool {
    let started = Instant::now();
    loop {
        let state = reload_state(paths);
        if predicate(&state) {
            return true;
        }
        if started.elapsed().as_millis() > max_wait_ms as u128 {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn section18_handler(
    req: FakeRequest,
    paths: &Paths,
    project: &str,
    home: &Path,
    tool_exe: &Path,
    shared: &Arc<Mutex<Section18State>>,
) -> FakeResponse {
    let (mode, mode_source) = {
        let st = shared.lock().unwrap();
        (st.mode.clone(), st.mode_source.clone())
    };
    let parsed = req.json();
    if req.method == "GET" && req.path == "/api/v1/workspaces" {
        return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
    }
    if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
        let id = decode_uri_component(req.path.rsplit('/').next().unwrap_or(""));
        let has_config = id == "session_api_create_reject";
        let agent_config = if has_config {
            json!({"model": "test/model", "permission_mode": "auto"})
        } else {
            Value::Null
        };
        return FakeResponse::ok_data(json!({
            "id": id,
            "title": "嵌套项目事故回归",
            "agent_config": agent_config,
            "workspace_id": "ws_good",
            "cwd": project,
            "status": "idle",
            "last_prompt": "",
        }));
    }
    if req.method == "POST" && req.path == "/api/v1/sessions" {
        let created_count = {
            let mut guard = shared.lock().unwrap();
            guard.created_count += 1;
            guard.created_count
        };
        let title = parsed
            .as_ref()
            .and_then(|v| v.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if mode == "drop-create" {
            return FakeResponse::Destroy;
        }
        if mode == "double-fail" && title.contains("H1双失败") {
            let ok = poll_until(paths, 8000, |s| {
                s.handoffs.iter().any(|h| {
                    h.get_str("goal_id") == Some("goal_H2_double_failure")
                        && h.get_str("status") == Some("launching")
                })
            });
            return if ok {
                FakeResponse::status_json(400, json!({"code": 400, "msg": "H1 fails first"}))
            } else {
                FakeResponse::status_json(500, json!({"error": "H2 never reached launching"}))
            };
        }
        if mode == "double-fail" && title.contains("H2双失败") {
            let ok = poll_until(paths, 8000, |s| {
                s.handoffs.iter().any(|h| {
                    h.get_str("goal_id") == Some("goal_H1_double_failure")
                        && h.get_str("status") == Some("failed")
                })
            });
            return if ok {
                FakeResponse::status_json(400, json!({"code": 400, "msg": "H2 fails second"}))
            } else {
                FakeResponse::status_json(500, json!({"error": "H1 never failed"}))
            };
        }
        if mode == "cross-handoff" && title.contains("H1慢失败") {
            let started = Instant::now();
            loop {
                let state = reload_state(paths);
                let h2_launched = state.handoffs.iter().any(|h| {
                    h.get_str("goal_id") == Some("goal_H2_success")
                        && h.get_str("status") == Some("launched")
                        && h.get("to")
                            .is_some_and(|v| !v.is_null() && v != &Value::String(String::new()))
                });
                if h2_launched {
                    return FakeResponse::status_json(
                        400,
                        json!({"code": 400, "msg": "H1 delayed rejection after H2 success"}),
                    );
                }
                if started.elapsed().as_millis() > 8000 {
                    return FakeResponse::status_json(500, json!({"error": "H2 did not complete"}));
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        if mode == "create-reject-delete-audit" {
            let relay_dir = Path::new(project).join(".lighthouse").join("relay");
            if let Ok(entries) = std::fs::read_dir(&relay_dir) {
                for entry in entries.flatten() {
                    let file = entry.path();
                    let text = std::fs::read(&file)
                        .map(|b| String::from_utf8_lossy(&b).into_owned())
                        .unwrap_or_default();
                    if text.contains("审计删除仍回滚") {
                        let _ = std::fs::remove_file(&file);
                    }
                }
            }
        }
        if mode == "create-reject-revive" {
            let _ = run_hook(
                home,
                tool_exe,
                "user-prompt-submit",
                &json!({"session_id": mode_source}),
            );
        }
        if mode == "create-reject-concurrent" {
            let ms = mode_source.clone();
            let _ = update_state_try(
                paths,
                &UpdateOptions {
                    timeout_ms: Some(15000),
                    required: true,
                },
                |s| -> lh_core::Result<()> {
                    if let Some(goal_id) = s
                        .sessions
                        .get(&ms)
                        .and_then(|sess| sess.get_extra("goal_id"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        && let Some(goal) = s.goals.get_mut(&goal_id)
                    {
                        goal.fields
                            .insert("title".into(), Value::String("并发更新标题".into()));
                    }
                    if let Some(sess) = s.sessions.get_mut(&ms) {
                        sess.set_extra("goal_title", Value::String("并发更新标题".into()));
                    }
                    Ok(())
                },
            );
        }
        if mode == "create-remove-handoff" {
            let ms = mode_source.clone();
            let _ = update_state_try(
                paths,
                &UpdateOptions {
                    timeout_ms: Some(15000),
                    required: true,
                },
                |s| -> lh_core::Result<()> {
                    s.handoffs.retain(|h| {
                        !(h.get_str("from") == Some(ms.as_str())
                            && h.get_str("status") == Some("launching"))
                    });
                    Ok(())
                },
            );
        }
        if [
            "create-reject",
            "create-reject-delete-audit",
            "create-reject-revive",
            "create-reject-concurrent",
        ]
        .contains(&mode.as_str())
        {
            return FakeResponse::status_json(
                400,
                json!({"code": 400, "msg": "explicit create rejection"}),
            );
        }
        if mode == "create-500-business" {
            return FakeResponse::status_json(
                500,
                json!({"code": 500, "msg": "server outcome unknown"}),
            );
        }
        if mode == "create-200-business" {
            return FakeResponse::status_json(
                200,
                json!({"code": 49999, "msg": "business outcome unknown"}),
            );
        }
        return FakeResponse::ok_data(json!({
            "id": format!("session_api_regression_target_{created_count}"),
            "workspace_id": "ws_good",
        }));
    }
    if req.method == "POST" && req.path.ends_with("/profile") {
        shared
            .lock()
            .unwrap()
            .profile_bodies
            .push(parsed.as_ref().and_then(|v| v.get("agent_config")).cloned());
        if mode == "profile-reject" {
            return FakeResponse::status_json(
                500,
                json!({"error": "profile rejected after create"}),
            );
        }
        return FakeResponse::ok_data(json!({}));
    }
    if req.method == "POST" && req.path.ends_with("/prompts") {
        if mode == "drop-prompt" {
            return FakeResponse::Destroy;
        }
        return FakeResponse::ok_data(json!({"status": "queued"}));
    }
    FakeResponse::status_json(404, json!({"error": "not found"}))
}

fn set_mode(shared: &Arc<Mutex<Section18State>>, mode: &str, source: &str) {
    let mut st = shared.lock().unwrap();
    st.mode = mode.to_string();
    if !source.is_empty() {
        st.mode_source = source.to_string();
    }
}

fn run_async(home: &Path, mcp_exe: &Path, id: i64, args: Value) -> ToolResult {
    let run = mcp_call_keepalive(
        home,
        mcp_exe,
        id,
        &tool_call(id, "request_window_switch", args),
        30_000,
    );
    run.tool(id)
}

fn api_args(session: &str, marker: &str, extra: Value) -> Value {
    let mut base = json!({
        "session_id": session,
        "handoff_prompt": marker,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    if let (Value::Object(b), Value::Object(e)) = (&mut base, extra) {
        for (k, v) in e {
            b.insert(k, v);
        }
    }
    base
}

fn session_str(state: &State, session: &str, key: &str) -> Option<String> {
    state.sessions.get(session).and_then(|s| match key {
        "status" => Some(s.status.as_str().to_string()),
        "goal_id" => s.goal_id().map(str::to_string),
        other => s
            .get_extra(other)
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn session_composite(state: &State, session: &str) -> Option<String> {
    state
        .sessions
        .get(session)
        .map(|s| s.status.as_str().to_string())
}

fn t2(v: Option<String>) -> String {
    v.unwrap_or_else(|| "null".to_string())
}

pub fn run(ctx: &mut Ctx) {
    let project = ctx.project.clone();
    let home = ctx.home.clone();
    let _ = std::fs::create_dir_all(home.join("server").join("instances"));
    write_text(&home.join("server.token"), "test-token");
    let cfg_path = ctx.config_path();
    let cfg_before = read_text(&cfg_path);
    write_json(
        &cfg_path,
        &json!({"launch": "api", "api_attempts": 1}),
        false,
    );

    let shared = Arc::new(Mutex::new(Section18State::default()));
    let sh = Arc::clone(&shared);
    let paths_h = ctx.paths.clone();
    let project_h = project.clone();
    let home_h = home.clone();
    let tool_h = ctx.tool_exe.clone();
    let server = FakeServer::start(move |req| {
        section18_handler(req, &paths_h, &project_h, &home_h, &tool_h, &sh)
    });
    add_instance_file(
        &home,
        "dogwang-regression.json",
        server.port,
        "dogwang-regression",
    );
    let mcp_exe = ctx.mcp_exe.clone();

    // ---- 255..257: effective model from wire; dry-run vs no-model rejection ----
    let wire_source = "session_api_wire_model";
    mk_session(&home, wire_source, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": wire_source}));
    let wire_dry_args = api_args(
        wire_source,
        "wire 有效模型 dry-run",
        json!({"dry_run": true}),
    );
    record_switch_call(&home, wire_source, &wire_dry_args);
    let before_create = shared.lock().unwrap().created_count;
    let wire_dry = run_async(&home, &mcp_exe, 1801, wire_dry_args);
    let after_create = shared.lock().unwrap().created_count;
    ctx.check_n(
        255,
        !wire_dry.is_error
            && wire_dry
                .json
                .as_ref()
                .and_then(|j| j.pointer("/preflight/model_source"))
                .and_then(Value::as_str)
                == Some("wire")
            && after_create == before_create,
        truncate_chars(&wire_dry.text, 240),
    );

    let wire_launch_args = api_args(wire_source, "wire 有效模型正式交班", json!({}));
    record_switch_call(&home, wire_source, &wire_launch_args);
    let wire_launch = run_async(&home, &mcp_exe, 1802, wire_launch_args);
    let profile_has_model = shared.lock().unwrap().profile_bodies.iter().any(|c| {
        c.as_ref()
            .and_then(|v| v.get("model"))
            .and_then(Value::as_str)
            == Some("test/model")
    });
    ctx.check_n(
        256,
        !wire_launch.is_error
            && wire_launch
                .json
                .as_ref()
                .and_then(|j| j.pointer("/new_session/id"))
                .and_then(Value::as_str)
                .map(|id| !id.is_empty())
                .unwrap_or(false)
            && profile_has_model,
        truncate_chars(&wire_launch.text, 240),
    );

    let no_model_source = "session_api_no_model";
    mk_session(&home, no_model_source, &project, 1000);
    let no_model_wire =
        crate::selftest::support::wire::agent_wire_path(&home, no_model_source, "main");
    let _ = write_text_direct(
        &no_model_wire,
        &format!(
            "{}\n",
            json!({"type": "token_counting.measured", "tokens": 1000, "time": crate::selftest::support::now_ms()})
        ),
    );
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": no_model_source}),
    );
    let no_model_args = api_args(
        no_model_source,
        "完全无模型时预检拒绝",
        json!({"dry_run": true}),
    );
    record_switch_call(&home, no_model_source, &no_model_args);
    let handoffs_before = ctx.load_state().handoffs.len();
    let no_model = run_async(&home, &mcp_exe, 1803, no_model_args);
    ctx.check_n(
        257,
        no_model.is_error
            && no_model.text.contains("有效模型")
            && ctx.load_state().handoffs.len() == handoffs_before,
        truncate_chars(&no_model.text, 220),
    );

    // ---- 258: formal preflight failure leaves not_created audit ----
    let no_model_formal_args = api_args(no_model_source, "无有效模型正式失败需人工记录", json!({}));
    record_switch_call(&home, no_model_source, &no_model_formal_args);
    let no_model_formal = run_async(&home, &mcp_exe, 1806, no_model_formal_args);
    let no_model_state = ctx.load_state();
    let no_model_record = no_model_state
        .handoffs
        .iter()
        .find(|h| {
            h.get_str("from") == Some(no_model_source) && h.get_str("status") == Some("failed")
        })
        .cloned();
    let nmr_id = no_model_record
        .as_ref()
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();
    let nmr_goal = no_model_record
        .as_ref()
        .and_then(|h| h.get_str("goal_id"))
        .unwrap_or("")
        .to_string();
    let nmr_outcome = no_model_record
        .as_ref()
        .and_then(|h| h.get_str("launch_outcome"))
        .unwrap_or("")
        .to_string();
    let nmr_record_file = no_model_record
        .as_ref()
        .and_then(|h| h.get_str("record_file"))
        .unwrap_or("")
        .to_string();
    ctx.check_n(
        258,
        no_model_formal.is_error
            && no_model_record.is_some()
            && nmr_outcome == "not_created"
            && Path::new(&nmr_record_file).exists()
            && session_str(&no_model_state, no_model_source, "goal_id")
                == Some(default_goal_id(no_model_source))
            && no_model_formal.text.contains(&format!("交接ID：{nmr_id}")),
        truncate_chars(&no_model_formal.text, 240),
    );

    // ---- 259: preflight-failure record adoptable by manual target ----
    let preflight_target = "session_preflight_manual_target";
    mk_session(&home, preflight_target, &project, 1000);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": preflight_target}),
    );
    let preflight_adopt_args = json!({
        "session_id": preflight_target,
        "handoff_id": nmr_id,
        "goal_id": nmr_goal,
    });
    crate::selftest::support::wire::record_adopt_call(
        &home,
        preflight_target,
        &preflight_adopt_args,
    );
    let preflight_adopt_run = ctx.mcp(&[tool_call(1807, "adopt_handoff", preflight_adopt_args)]);
    let preflight_adopt = preflight_adopt_run.tool(1807);
    ctx.check_n(
        259,
        !preflight_adopt.is_error
            && preflight_adopt
                .json
                .as_ref()
                .and_then(|j| j.pointer("/goal/id"))
                .and_then(Value::as_str)
                == Some(nmr_goal.as_str())
            && preflight_adopt
                .json
                .as_ref()
                .and_then(|j| j.get("record_updated"))
                .and_then(Value::as_bool)
                == Some(true),
        truncate_chars(&preflight_adopt.text, 220),
    );

    // ---- 260/261: create rejection rolls back source goal ----
    let reject_source = "session_api_create_reject";
    mk_session(&home, reject_source, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": reject_source}));
    let before_reject = ctx
        .load_state()
        .sessions
        .get(reject_source)
        .cloned()
        .unwrap_or_default();
    let original_goal_id = before_reject.goal_id().map(str::to_string);
    let original_title = before_reject
        .get_extra("goal_title")
        .cloned()
        .unwrap_or(Value::Null);
    let original_objective = before_reject
        .get_extra("goal_objective")
        .cloned()
        .unwrap_or(Value::Null);
    let original_archive = before_reject
        .get_extra("goal_archive")
        .cloned()
        .unwrap_or(Value::Null);
    let reject_args = api_args(
        reject_source,
        "创建前明确失败完整回滚",
        json!({
            "goal_id": "goal_create_reject",
            "goal_title": "失败不得改绑来源目标",
            "goal_objective": "验证回滚",
        }),
    );
    record_switch_call(&home, reject_source, &reject_args);
    set_mode(&shared, "create-reject", reject_source);
    let rejected = run_async(&home, &mcp_exe, 1804, reject_args);
    let after_reject = ctx.load_state();
    let rejected_source = after_reject
        .sessions
        .get(reject_source)
        .cloned()
        .unwrap_or_default();
    ctx.check_n(
        260,
        rejected.is_error
            && rejected_source.status.as_str() == "active"
            && rejected_source.goal_id().map(str::to_string) == original_goal_id
            && rejected_source
                .get_extra("goal_title")
                .cloned()
                .unwrap_or(Value::Null)
                == original_title
            && rejected_source
                .get_extra("goal_objective")
                .cloned()
                .unwrap_or(Value::Null)
                == original_objective
            && rejected_source
                .get_extra("goal_archive")
                .cloned()
                .unwrap_or(Value::Null)
                == original_archive
            && !after_reject.goals.contains_key("goal_create_reject"),
        truncate_chars(&rejected.text, 240),
    );
    let rejected_record = after_reject
        .handoffs
        .iter()
        .find(|h| {
            h.get_str("from") == Some(reject_source)
                && h.get_str("goal_id") == Some("goal_create_reject")
        })
        .cloned();
    ctx.check_n(
        261,
        rejected_record.as_ref().and_then(|h| h.get_str("status")) == Some("failed")
            && rejected_record
                .as_ref()
                .and_then(|h| h.get_str("launch_outcome"))
                == Some("not_created"),
        rejected_record
            .as_ref()
            .map(|h| Value::Object(h.fields.clone()).to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // ---- 262/263: failure after create keeps target registration ----
    let partial_source = "session_api_create_reject";
    let partial_args = api_args(
        partial_source,
        "创建后失败保留目标注册",
        json!({
            "goal_id": "goal_partial_created",
            "goal_title": "部分创建目标",
            "goal_objective": "验证恢复边界",
        }),
    );
    record_switch_call(&home, partial_source, &partial_args);
    set_mode(&shared, "profile-reject", partial_source);
    let partial_result = run_async(&home, &mcp_exe, 1805, partial_args);
    let partial_state = ctx.load_state();
    let partial_record = partial_state
        .handoffs
        .iter()
        .find(|h| {
            h.get_str("from") == Some(partial_source)
                && h.get_str("goal_id") == Some("goal_partial_created")
        })
        .cloned();
    let partial_target = partial_record
        .as_ref()
        .and_then(|h| h.get_str("to"))
        .unwrap_or("")
        .to_string();
    let partial_goal_last = partial_state
        .goals
        .get("goal_partial_created")
        .and_then(|g| g.get("last_session_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    ctx.check_n(
        262,
        partial_result.is_error
            && session_str(&partial_state, partial_source, "goal_id") == original_goal_id
            && session_str(&partial_state, partial_source, "status") == Some("active".to_string())
            && !partial_target.is_empty()
            && session_str(&partial_state, &partial_target, "goal_id")
                == Some("goal_partial_created".to_string())
            && partial_goal_last == partial_target,
        truncate_chars(&partial_result.text, 240),
    );
    ctx.check_n(
        263,
        partial_record.as_ref().and_then(|h| h.get_str("status")) == Some("failed")
            && partial_record
                .as_ref()
                .and_then(|h| h.get_str("launch_outcome"))
                == Some("needs_recovery"),
        partial_record
            .as_ref()
            .map(|h| Value::Object(h.fields.clone()).to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // ---- 264: HTTP 500 / HTTP 200 business errors must not be not_created (2 rounds) ----
    let (ok, detail) = host_existing_264(ctx, &shared, &home, &mcp_exe, &project);
    ctx.check_n(264, ok, detail);

    // ---- 265: audit deletion cannot block source identity rollback ----
    let audit_source = "session_audit_delete_rollback";
    mk_session(&home, audit_source, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": audit_source}));
    let audit_original_goal = session_str(&ctx.load_state(), audit_source, "goal_id");
    let audit_args = api_args(
        audit_source,
        "审计删除仍回滚",
        json!({"goal_id": "goal_audit_delete_rollback"}),
    );
    record_switch_call(&home, audit_source, &audit_args);
    set_mode(&shared, "create-reject-delete-audit", audit_source);
    let audit_failure = run_async(&home, &mcp_exe, 1811, audit_args);
    let audit_state = ctx.load_state();
    ctx.check_n(
        265,
        audit_failure.is_error
            && session_str(&audit_state, audit_source, "status") == Some("active".to_string())
            && session_str(&audit_state, audit_source, "goal_id") == audit_original_goal
            && !audit_state.goals.contains_key("goal_audit_delete_rollback"),
        truncate_chars(&audit_failure.text, 220),
    );

    // ---- 266: old window revived during create still restores goal fields ----
    let revive_source = "session_revive_during_create";
    mk_session(&home, revive_source, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": revive_source}));
    let revive_original_goal = session_str(&ctx.load_state(), revive_source, "goal_id");
    let revive_args = api_args(
        revive_source,
        "创建期间旧窗复活后失败",
        json!({"goal_id": "goal_revive_during_create"}),
    );
    record_switch_call(&home, revive_source, &revive_args);
    set_mode(&shared, "create-reject-revive", revive_source);
    let revive_failure = run_async(&home, &mcp_exe, 1812, revive_args);
    let revive_state = ctx.load_state();
    ctx.check_n(
        266,
        revive_failure.is_error
            && session_str(&revive_state, revive_source, "status") == Some("active".to_string())
            && session_str(&revive_state, revive_source, "goal_id") == revive_original_goal
            && !revive_state.goals.contains_key("goal_revive_during_create"),
        truncate_chars(&revive_failure.text, 220),
    );

    // ---- 267: late failure rollback must not overwrite concurrent goal update ----
    let concurrent_source = "session_concurrent_goal_update";
    mk_session(&home, concurrent_source, &project, 1000);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": concurrent_source}),
    );
    let concurrent_goal_id =
        session_str(&ctx.load_state(), concurrent_source, "goal_id").unwrap_or_default();
    let concurrent_args = api_args(
        concurrent_source,
        "并发目标更新不得被晚到失败覆盖",
        json!({}),
    );
    record_switch_call(&home, concurrent_source, &concurrent_args);
    set_mode(&shared, "create-reject-concurrent", concurrent_source);
    let concurrent_failure = run_async(&home, &mcp_exe, 1813, concurrent_args);
    let concurrent_state = ctx.load_state();
    let goal_title = concurrent_state
        .goals
        .get(&concurrent_goal_id)
        .and_then(|g| g.get("title"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let sess_title = session_str(&concurrent_state, concurrent_source, "goal_title");
    ctx.check_n(
        267,
        concurrent_failure.is_error
            && goal_title.as_deref() == Some("并发更新标题")
            && sess_title.as_deref() == Some("并发更新标题"),
        truncate_chars(&concurrent_failure.text, 220),
    );

    // ---- 268: missing onCreated registration evidence reported honestly ----
    let removed_source = "session_oncreated_record_missing";
    mk_session(&home, removed_source, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": removed_source}));
    let removed_original_goal = session_str(&ctx.load_state(), removed_source, "goal_id");
    let removed_args = api_args(
        removed_source,
        "创建后交接记录缺失",
        json!({"goal_id": "goal_oncreated_missing"}),
    );
    record_switch_call(&home, removed_source, &removed_args);
    set_mode(&shared, "create-remove-handoff", removed_source);
    let removed_result = run_async(&home, &mcp_exe, 1814, removed_args);
    let removed_state = ctx.load_state();
    ctx.check_n(
        268,
        removed_result.is_error
            && removed_result.text.contains("registration_preserved=false")
            && session_str(&removed_state, removed_source, "goal_id") == removed_original_goal
            && !removed_state
                .sessions
                .values()
                .any(|s| s.goal_id() == Some("goal_oncreated_missing")),
        truncate_chars(&removed_result.text, 240),
    );

    // ---- 269/270: full MCP disconnect modes ----
    for disconnect_mode in ["drop-create", "drop-prompt"] {
        let source = format!("session_mcp_{disconnect_mode}");
        let goal_id = format!("goal_mcp_{disconnect_mode}");
        mk_session(&home, &source, &project, 1000);
        let _ = ctx.hook("user-prompt-submit", &json!({"session_id": source}));
        let original = session_str(&ctx.load_state(), &source, "goal_id");
        let args = api_args(
            &source,
            &format!("完整MCP {disconnect_mode}"),
            json!({"goal_id": goal_id}),
        );
        record_switch_call(&home, &source, &args);
        set_mode(&shared, disconnect_mode, &source);
        let result = run_async(&home, &mcp_exe, 1820, args);
        let state_after = ctx.load_state();
        let record = state_after
            .handoffs
            .iter()
            .find(|h| {
                h.get_str("from") == Some(source.as_str())
                    && h.get_str("goal_id") == Some(goal_id.as_str())
            })
            .cloned();
        if disconnect_mode == "drop-create" {
            let to_absent = record
                .as_ref()
                .map(|h| !h.get_str("to").map(|s| !s.is_empty()).unwrap_or(false))
                .unwrap_or(false);
            ctx.check_n(
                269,
                result.is_error
                    && record.as_ref().and_then(|h| h.get_str("launch_outcome")) == Some("unknown")
                    && to_absent
                    && session_str(&state_after, &source, "status") == Some("active".to_string())
                    && session_str(&state_after, &source, "goal_id") == original
                    && !state_after.goals.contains_key(&goal_id),
                record
                    .as_ref()
                    .map(|h| Value::Object(h.fields.clone()).to_string())
                    .unwrap_or_else(|| "null".to_string()),
            );
        } else {
            let record_to = record
                .as_ref()
                .and_then(|h| h.get_str("to"))
                .map(str::to_string)
                .unwrap_or_default();
            let goal_last = state_after
                .goals
                .get(&goal_id)
                .and_then(|g| g.get("last_session_id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.check_n(
                270,
                result.is_error
                    && record.as_ref().and_then(|h| h.get_str("launch_outcome"))
                        == Some("needs_recovery")
                    && !record_to.is_empty()
                    && session_str(&state_after, &source, "status") == Some("active".to_string())
                    && session_str(&state_after, &source, "goal_id") == original
                    && session_str(&state_after, &record_to, "goal_id") == Some(goal_id.clone())
                    && goal_last.as_deref() == Some(record_to.as_str()),
                record
                    .as_ref()
                    .map(|h| Value::Object(h.fields.clone()).to_string())
                    .unwrap_or_else(|| "null".to_string()),
            );
        }
    }

    // ---- 271/272: cross handoff race ----
    let cross_source = "session_cross_handoff_race";
    mk_session(&home, cross_source, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": cross_source}));
    let h1_args = api_args(
        cross_source,
        "H1 较旧交接迟到失败",
        json!({"goal_id": "goal_H1_slow_failure", "goal_title": "H1慢失败"}),
    );
    record_switch_call(&home, cross_source, &h1_args);
    set_mode(&shared, "cross-handoff", cross_source);
    let mut h1_child = KeepaliveMcp::spawn(&home, &mcp_exe, &[]);
    h1_child.send(&tool_call(1901, "request_window_switch", h1_args));
    let h1_launching = poll_until(&ctx.paths, 5000, |s| {
        s.handoffs.iter().any(|h| {
            h.get_str("goal_id") == Some("goal_H1_slow_failure")
                && h.get_str("status") == Some("launching")
        })
    });
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": cross_source}));
    let h2_args = api_args(
        cross_source,
        "H2 较新交接先成功",
        json!({"goal_id": "goal_H2_success", "goal_title": "H2快成功"}),
    );
    record_switch_call(&home, cross_source, &h2_args);
    let mut h2_child = KeepaliveMcp::spawn(&home, &mcp_exe, &[]);
    h2_child.send(&tool_call(1902, "request_window_switch", h2_args));
    let h1_resp = h1_child.wait_for(1901, 30_000);
    let h2_resp = h2_child.wait_for(1902, 30_000);
    let _h2_run = h2_child.close_and_finish(5000);
    let _h1_run = h1_child.close_and_finish(5000);
    let h2_result = tool_result(h2_resp.as_ref());
    let h1_result = tool_result(h1_resp.as_ref());
    let cross_state = ctx.load_state();
    let h1_record = cross_state
        .handoffs
        .iter()
        .find(|h| h.get_str("goal_id") == Some("goal_H1_slow_failure"))
        .cloned();
    let h2_record = cross_state
        .handoffs
        .iter()
        .find(|h| h.get_str("goal_id") == Some("goal_H2_success"))
        .cloned();
    let h2_id = h2_record
        .as_ref()
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();
    let h2_to = h2_record
        .as_ref()
        .and_then(|h| h.get_str("to"))
        .unwrap_or("")
        .to_string();
    let owner = cross_state
        .sessions
        .get(cross_source)
        .and_then(|s| s.get_extra("handoff_owner"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        271,
        h1_launching
            && h1_result.is_error
            && !h2_result.is_error
            && h1_record.as_ref().and_then(|h| h.get_str("status")) == Some("failed")
            && h2_record.as_ref().and_then(|h| h.get_str("status")) == Some("launched")
            && !h2_to.is_empty()
            && session_str(&cross_state, cross_source, "status") == Some("handed_off".to_string())
            && owner.as_deref() == Some(h2_id.as_str()),
        format!(
            "H1={} H2={} launching={}",
            truncate_chars(&h1_result.text, 120),
            truncate_chars(&h2_result.text, 120),
            h1_launching
        ),
    );
    let h2_goal_last = cross_state
        .goals
        .get("goal_H2_success")
        .and_then(|g| g.get("last_session_id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        272,
        !h2_to.is_empty()
            && session_str(&cross_state, &h2_to, "goal_id") == Some("goal_H2_success".to_string())
            && h2_goal_last.as_deref() == Some(h2_to.as_str())
            && session_str(&cross_state, cross_source, "goal_id")
                == Some("goal_H2_success".to_string()),
        h2_record
            .as_ref()
            .map(|h| Value::Object(h.fields.clone()).to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // ---- 273/274: double failure reverse rollback ----
    let double_source = "session_double_failure_order";
    mk_session(&home, double_source, &project, 1000);
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": double_source}));
    let double_original = session_str(&ctx.load_state(), double_source, "goal_id");
    let double_h1_args = api_args(
        double_source,
        "双失败 H1 先回滚",
        json!({"goal_id": "goal_H1_double_failure", "goal_title": "H1双失败"}),
    );
    record_switch_call(&home, double_source, &double_h1_args);
    set_mode(&shared, "double-fail", double_source);
    let mut d1_child = KeepaliveMcp::spawn(&home, &mcp_exe, &[]);
    d1_child.send(&tool_call(1903, "request_window_switch", double_h1_args));
    let d1_launching = poll_until(&ctx.paths, 5000, |s| {
        s.handoffs.iter().any(|h| {
            h.get_str("goal_id") == Some("goal_H1_double_failure")
                && h.get_str("status") == Some("launching")
        })
    });
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": double_source}));
    let double_h2_args = api_args(
        double_source,
        "双失败 H2 后回滚",
        json!({"goal_id": "goal_H2_double_failure", "goal_title": "H2双失败"}),
    );
    record_switch_call(&home, double_source, &double_h2_args);
    let mut d2_child = KeepaliveMcp::spawn(&home, &mcp_exe, &[]);
    d2_child.send(&tool_call(1904, "request_window_switch", double_h2_args));
    let d1_resp = d1_child.wait_for(1903, 30_000);
    let d2_resp = d2_child.wait_for(1904, 30_000);
    let _d2_run = d2_child.close_and_finish(5000);
    let _d1_run = d1_child.close_and_finish(5000);
    let double_h2 = tool_result(d2_resp.as_ref());
    let double_h1 = tool_result(d1_resp.as_ref());
    let double_state = ctx.load_state();
    let double_source_after = double_state
        .sessions
        .get(double_source)
        .cloned()
        .unwrap_or_default();
    let double_goal_id = double_source_after.goal_id().map(str::to_string);
    let double_owner_absent = double_source_after
        .get_extra("handoff_owner")
        .map(|v| v.is_null() || !lh_core::js::js_truthy(v))
        .unwrap_or(true);
    ctx.check_n(
        273,
        d1_launching
            && double_h1.is_error
            && double_h2.is_error
            && double_source_after.status.as_str() == "active"
            && double_goal_id == double_original
            && double_owner_absent
            && double_goal_id.as_deref() != Some("goal_H1_double_failure")
            && double_goal_id.as_deref() != Some("goal_H2_double_failure"),
        Value::Object(double_source_after.extra.clone()).to_string(),
    );
    let dh1_failed = double_state
        .handoffs
        .iter()
        .find(|h| h.get_str("goal_id") == Some("goal_H1_double_failure"))
        .and_then(|h| h.get_str("status"))
        == Some("failed");
    let dh2_failed = double_state
        .handoffs
        .iter()
        .find(|h| h.get_str("goal_id") == Some("goal_H2_double_failure"))
        .and_then(|h| h.get_str("status"))
        == Some("failed");
    ctx.check_n(
        274,
        !double_state.goals.contains_key("goal_H1_double_failure")
            && !double_state.goals.contains_key("goal_H2_double_failure")
            && dh1_failed
            && dh2_failed,
        Value::Array(
            double_state
                .handoffs
                .iter()
                .filter(|h| h.get_str("from") == Some(double_source))
                .map(|h| Value::Object(h.fields.clone()))
                .collect(),
        )
        .to_string(),
    );

    write_text(&cfg_path, &cfg_before);
    drop(server);
    remove_instance_file(&home, "dogwang-regression.json");
    let _ = (session_composite, t2);
}

/// HOST-EXISTING-264 (two executions merged into one ledger row): both HTTP 500 and HTTP 200
/// business errors from `create` must leave the handoff record as `launch_outcome=unknown`
/// (never mislabeled `not_created`) and keep the source session alive.
pub fn host_existing_264(
    ctx: &mut Ctx,
    shared: &Arc<Mutex<Section18State>>,
    home: &Path,
    mcp_exe: &Path,
    project: &str,
) -> (bool, String) {
    let mut round_ok: Vec<bool> = Vec::new();
    let mut round_detail: Vec<String> = Vec::new();
    for (test_mode, marker) in [
        ("create-500-business", "HTTP500业务错误"),
        ("create-200-business", "HTTP200业务错误"),
    ] {
        let source = format!("session_{test_mode}");
        mk_session(home, &source, project, 1000);
        let _ = ctx.hook("user-prompt-submit", &json!({"session_id": source}));
        let goal_id = format!("goal_{test_mode}");
        let args = api_args(&source, marker, json!({"goal_id": goal_id}));
        record_switch_call(home, &source, &args);
        set_mode(shared, test_mode, &source);
        let result = run_async(home, mcp_exe, 1810, args);
        let state = ctx.load_state();
        let record = state.handoffs.iter().find(|h| {
            h.get_str("from") == Some(source.as_str())
                && h.get_str("goal_id") == Some(goal_id.as_str())
        });
        let outcome = record
            .and_then(|h| h.get_str("launch_outcome"))
            .map(str::to_string);
        let to_present = record
            .map(|h| !h.get_str("to").map(|s| !s.is_empty()).unwrap_or(false))
            .unwrap_or(false);
        let ok = result.is_error
            && outcome.as_deref() == Some("unknown")
            && to_present
            && state.sessions.contains_key(&source);
        round_ok.push(ok);
        round_detail.push(format!("{marker}: {}", truncate_chars(&result.text, 160)));
    }
    (round_ok.iter().all(|ok| *ok), round_detail.join(" | "))
}
