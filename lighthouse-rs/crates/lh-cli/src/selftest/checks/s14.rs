//! §14 API 异常、断连防重放与目标预注册 (selftest.mjs:1446-1616, HOST-EXISTING-195..207).

use std::sync::{Arc, Mutex};

use lh_core::Paths;
use lh_core::api::{LaunchOptions, LaunchResult, launch_kimi_session};
use serde_json::{Value, json};

use crate::selftest::checks::common::{load_cfg, mk_session, read_text, write_json, write_text};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{SESSION_SELFTEST, default_goal_archive, default_goal_id};
use crate::selftest::support::fake_server::{
    FakeRequest, FakeResponse, FakeServer, add_instance_file, remove_instance_file,
};
use crate::selftest::support::{mcp_call_async, tool_call};

#[derive(Default)]
struct S14State {
    mode: String,
    profile_400_pending: bool,
    created_count: usize,
    prompt_count: usize,
    profile_count: usize,
    profile_bodies: Vec<Option<Value>>,
    last_prompt: String,
}

fn prompt_text(parsed: &Option<Value>) -> String {
    parsed
        .as_ref()
        .and_then(|p| p.pointer("/content/0/text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn handle(req: FakeRequest, project: &str, shared: &Arc<Mutex<S14State>>) -> FakeResponse {
    let parsed = req.json();
    if req.method == "GET" && req.path == "/api/v1/workspaces" {
        return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
    }
    if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
        let last_prompt = shared.lock().unwrap().last_prompt.clone();
        return FakeResponse::ok_data(json!({
            "id": "session_api_source",
            "title": "API源会话",
            "agent_config": {"model": "test/model", "permission_mode": "auto"},
            "workspace_id": "ws_good",
            "metadata": {"cwd": project},
            "status": "idle",
            "last_prompt": last_prompt,
        }));
    }
    if req.method == "POST" && req.path == "/api/v1/sessions" {
        let (mode, created) = {
            let mut st = shared.lock().unwrap();
            st.created_count += 1;
            (st.mode.clone(), st.created_count)
        };
        let _ = (created, SESSION_SELFTEST);
        if mode == "drop-create" {
            return FakeResponse::Destroy;
        }
        return FakeResponse::ok_data(
            json!({"id": "session_api_target", "workspace_id": "ws_good"}),
        );
    }
    if req.method == "POST" && req.path.ends_with("/profile") {
        let mut st = shared.lock().unwrap();
        st.profile_count += 1;
        st.profile_bodies
            .push(parsed.as_ref().and_then(|p| p.get("agent_config")).cloned());
        if st.mode == "profile-500" {
            return FakeResponse::status_json(500, json!({"error": "profile failed"}));
        }
        if st.mode == "profile-400-once" && st.profile_400_pending {
            st.profile_400_pending = false;
            return FakeResponse::status_json(400, json!({"error": "unknown agent_config field"}));
        }
        return FakeResponse::ok_data(json!({}));
    }
    if req.method == "POST" && req.path.ends_with("/prompts") {
        let mode = {
            let mut st = shared.lock().unwrap();
            st.prompt_count += 1;
            st.last_prompt = prompt_text(&parsed);
            st.mode.clone()
        };
        match mode.as_str() {
            "http-500-prompt" => {
                return FakeResponse::status_json(500, json!({"error": "prompt failed"}));
            }
            "empty-prompt" => {
                shared.lock().unwrap().last_prompt = String::new();
                return FakeResponse::Empty { status: 204 };
            }
            "drop-prompt-unknown" => {
                shared.lock().unwrap().last_prompt = "unrelated".to_string();
                return FakeResponse::Destroy;
            }
            "drop-prompt-recover" => {
                return FakeResponse::Destroy;
            }
            _ => return FakeResponse::ok_data(json!({"status": "queued"})),
        }
    }
    FakeResponse::status_json(404, json!({"error": "not found"}))
}

fn launch_with(
    paths: &Paths,
    project: &str,
    info: &Value,
    shared: &Arc<Mutex<S14State>>,
    mode: &str,
    handoff_id: &str,
) -> lh_core::Result<LaunchResult> {
    {
        let mut st = shared.lock().unwrap();
        st.mode = mode.to_string();
        st.profile_400_pending = mode == "profile-400-once";
    }
    let options = LaunchOptions {
        session_id: "session_api_source",
        cwd: project,
        handoff_prompt: "异常测试",
        session_info: Some(info),
        instance: None,
        goal_title: None,
        handoff_id: Some(handoff_id),
        preflight: None,
        retry_delay_ms: 10,
    };
    launch_kimi_session(paths, &options, None)
}

fn detail_of(r: &lh_core::Result<LaunchResult>) -> String {
    match r {
        Ok(v) => v.to_value().to_string(),
        Err(e) => e.message().to_string(),
    }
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
        &json!({"launch": "none", "api_attempts": 1}),
        false,
    );

    let shared = Arc::new(Mutex::new(S14State::default()));
    let sh = Arc::clone(&shared);
    let project_h = project.clone();
    let server = FakeServer::start(move |req| handle(req, &project_h, &sh));
    add_instance_file(&home, "fake-negative.json", server.port, "fake-negative");

    let info = json!({
        "id": "session_api_source",
        "title": "API源会话",
        "agent_config": {"model": "test/model", "permission_mode": "auto"},
        "workspace_id": "ws_good",
        "metadata": {"cwd": project},
    });

    let mut before = shared.lock().unwrap().created_count;
    let r = launch_with(
        &ctx.paths,
        &project,
        &info,
        &shared,
        "drop-create",
        "h_drop_create",
    );
    let after = shared.lock().unwrap().created_count;
    ctx.check_n(
        195,
        r.as_ref()
            .map(|x| !x.ok && x.outcome.as_deref() == Some("unknown"))
            .unwrap_or(false)
            && after - before == 1,
        detail_of(&r),
    );

    let r = launch_with(
        &ctx.paths,
        &project,
        &info,
        &shared,
        "http-500-prompt",
        "h_http_500",
    );
    let ok196 = r
        .as_ref()
        .map(|x| {
            !x.ok
                && x.outcome.as_deref() == Some("needs_recovery")
                && x.error.as_deref().unwrap_or("").contains("HTTP 500")
        })
        .unwrap_or(false);
    ctx.check_n(
        196,
        ok196,
        r.as_ref()
            .ok()
            .and_then(|x| x.error.clone())
            .unwrap_or_else(|| detail_of(&r)),
    );

    let r = launch_with(
        &ctx.paths,
        &project,
        &info,
        &shared,
        "empty-prompt",
        "h_empty_prompt",
    );
    let ok197 = r
        .as_ref()
        .map(|x| !x.ok && x.error.as_deref().unwrap_or("").contains("空 2xx"))
        .unwrap_or(false);
    ctx.check_n(
        197,
        ok197,
        r.as_ref()
            .ok()
            .and_then(|x| x.error.clone())
            .unwrap_or_else(|| detail_of(&r)),
    );

    before = shared.lock().unwrap().profile_bodies.len();
    let r = launch_with(
        &ctx.paths,
        &project,
        &info,
        &shared,
        "profile-500",
        "h_profile_500",
    );
    {
        let st = shared.lock().unwrap();
        let all_auto = st.profile_bodies[before..].iter().all(|c| {
            c.as_ref()
                .and_then(|v| v.get("permission_mode"))
                .and_then(Value::as_str)
                == Some("auto")
        });
        let no_silent = r
            .as_ref()
            .map(|x| !x.warnings.iter().any(|w| w.contains("仅继承")))
            .unwrap_or(true);
        let not_ok = r.as_ref().map(|x| !x.ok).unwrap_or(false);
        ctx.check_n(
            198,
            not_ok && all_auto && no_silent,
            r.as_ref()
                .ok()
                .and_then(|x| x.error.clone())
                .unwrap_or_else(|| detail_of(&r)),
        );
    }

    let r = launch_with(
        &ctx.paths,
        &project,
        &info,
        &shared,
        "profile-400-once",
        "h_profile_400",
    );
    let ok199 = r
        .as_ref()
        .map(|x| x.ok && x.warnings.iter().any(|w| w.contains("仅继承 model")))
        .unwrap_or(false);
    ctx.check_n(
        199,
        ok199,
        r.as_ref()
            .map(|x| {
                Value::Array(x.warnings.iter().cloned().map(Value::String).collect()).to_string()
            })
            .unwrap_or_else(|e| e.message().to_string()),
    );

    before = shared.lock().unwrap().prompt_count;
    let r = launch_with(
        &ctx.paths,
        &project,
        &info,
        &shared,
        "drop-prompt-unknown",
        "h_drop_unknown",
    );
    let after_prompt = shared.lock().unwrap().prompt_count;
    ctx.check_n(
        200,
        r.as_ref()
            .map(|x| !x.ok && x.outcome.as_deref() == Some("needs_recovery"))
            .unwrap_or(false)
            && after_prompt - before == 1,
        detail_of(&r),
    );

    before = shared.lock().unwrap().prompt_count;
    let r = launch_with(
        &ctx.paths,
        &project,
        &info,
        &shared,
        "drop-prompt-recover",
        "h_drop_recover",
    );
    let after_prompt = shared.lock().unwrap().prompt_count;
    ctx.check_n(
        201,
        r.as_ref().map(|x| x.ok).unwrap_or(false) && after_prompt - before == 1,
        detail_of(&r),
    );

    // ---- MCP API handoff with goal pre-registration ----
    mk_session(&home, "session_api_source", &project, 1000);
    let _ = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": "session_api_source"}),
    );
    write_json(
        &cfg_path,
        &json!({"launch": "api", "api_attempts": 1}),
        false,
    );
    let api_goal_args = json!({
        "session_id": "session_api_source",
        "handoff_prompt": "API 目标接力",
        "goal_id": "goal_API",
        "goal_title": "API目标",
        "goal_objective": "验证目标预注册",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "production",
        "handoff_intent": "continue",
    });
    crate::selftest::support::wire::record_switch_call(&home, "session_api_source", &api_goal_args);
    {
        shared.lock().unwrap().mode = "ok".to_string();
    }
    let api_run = mcp_call_async(
        &home,
        &ctx.mcp_exe,
        1401,
        &tool_call(1401, "request_window_switch", api_goal_args),
    );
    let api_result = api_run.tool(1401);
    let new_session_id = api_result
        .json
        .as_ref()
        .and_then(|j| j.pointer("/new_session/id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let api_goal_id = api_result
        .json
        .as_ref()
        .and_then(|j| j.pointer("/goal/id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        202,
        !api_result.is_error
            && new_session_id.as_deref() == Some("session_api_target")
            && api_goal_id.as_deref() == Some("goal_API"),
        api_result.text.chars().take(240).collect::<String>(),
    );
    let api_state = ctx.load_state();
    let target_sess = api_state.sessions.get("session_api_target");
    let target_goal_id = target_sess.and_then(|s| s.goal_id()).map(str::to_string);
    let target_activation = target_sess
        .and_then(|s| s.get_extra("activation_status"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let goal_last = api_state
        .goals
        .get("goal_API")
        .and_then(|g| g.get("last_session_id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        203,
        api_state.sessions.contains_key("session_api_target")
            && target_goal_id.as_deref() == Some("goal_API")
            && target_activation.as_deref() == Some("delivered")
            && goal_last.as_deref() == Some("session_api_target"),
        format!(
            "goal_id={:?} activation={:?} last={:?}",
            target_goal_id, target_activation, goal_last
        ),
    );
    let expected_archive = default_goal_archive(&project, "goal_API");
    let result_archive = api_result
        .json
        .as_ref()
        .and_then(|j| j.pointer("/goal/archive_path"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let target_archive = target_sess
        .and_then(|s| s.get_extra("goal_archive"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let goal_archive = api_state
        .goals
        .get("goal_API")
        .and_then(|g| g.archive_path())
        .map(str::to_string);
    ctx.check_n(
        204,
        result_archive
            .as_deref()
            .map(|a| crate::selftest::checks::common::same_path(a, &expected_archive))
            .unwrap_or(false)
            && target_archive
                .as_deref()
                .map(|a| crate::selftest::checks::common::same_path(a, &expected_archive))
                .unwrap_or(false)
            && goal_archive
                .as_deref()
                .map(|a| crate::selftest::checks::common::same_path(a, &expected_archive))
                .unwrap_or(false),
        format!(
            "{:?} / {:?} / {:?}",
            result_archive, target_archive, goal_archive
        ),
    );
    let record_file = api_result
        .json
        .as_ref()
        .and_then(|j| j.get("record_file"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let record_ok = record_file
        .as_deref()
        .map(|f| {
            let text = read_text(std::path::Path::new(f));
            text.contains("交接状态：delivered") && text.contains("目标会话：session_api_target")
        })
        .unwrap_or(false);
    ctx.check_n(
        205,
        api_result.json.is_some() && record_ok,
        record_file.clone().unwrap_or_else(|| "null".to_string()),
    );
    let handoff_id = api_result
        .json
        .as_ref()
        .and_then(|j| j.get("handoff_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let last_prompt = shared.lock().unwrap().last_prompt.clone();
    ctx.check_n(
        206,
        last_prompt.contains("目标会话ID（即本窗口 session_id）：session_api_target")
            && last_prompt.contains(&format!("交接ID：{handoff_id}")),
        last_prompt.chars().take(160).collect::<String>(),
    );

    let target_query = ctx.mcp(&[tool_call(
        1402,
        "get_context_status",
        json!({"goal_id": "goal_API"}),
    )]);
    let target_status = target_query.tool(1402);
    ctx.check_n(
        207,
        !target_status.is_error
            && target_status
                .json
                .as_ref()
                .and_then(|j| j.get("session_id"))
                .and_then(Value::as_str)
                == Some("session_api_target")
            && target_status
                .json
                .as_ref()
                .and_then(|j| j.get("status"))
                .and_then(Value::as_str)
                == Some("unknown"),
        target_status.text.chars().take(180).collect::<String>(),
    );

    write_text(&cfg_path, &cfg_before);
    drop(server);
    remove_instance_file(&home, "fake-negative.json");
    let _ = (load_cfg, default_goal_id, SESSION_SELFTEST);
}
