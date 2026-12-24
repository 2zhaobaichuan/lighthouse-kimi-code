//! §9 api 启动路径（假服务） (selftest.mjs:1041-1116, HOST-EXISTING-135..141).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lh_core::api::{LaunchOptions, launch_kimi_session};
use serde_json::json;

use crate::selftest::checks::common::{truncate_chars, write_text};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::SESSION_SELFTEST;
use crate::selftest::support::fake_server::{
    FakeRequest, FakeResponse, FakeServer, add_instance_file, remove_instance_file,
};

pub fn run(ctx: &mut Ctx) {
    let project = ctx.project.clone();
    let _ = std::fs::create_dir_all(ctx.home_rel("server").join("instances"));
    write_text(&ctx.home_rel("server.token"), "test-token");

    let fail_workspace_once = Arc::new(AtomicBool::new(true));
    let fw = Arc::clone(&fail_workspace_once);
    let project_h = project.clone();
    let server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            return FakeResponse::ok_data(json!({
                "id": SESSION_SELFTEST,
                "title": "测试会话",
                "agent_config": {"model": "test/model", "permission_mode": "auto"},
                "workspace_id": "ws_good",
                "metadata": {"cwd": project_h},
                "last_prompt": "接力测试",
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            let parsed = req.json();
            let has_ws = parsed
                .as_ref()
                .and_then(|p| p.get("workspace_id"))
                .is_some_and(|v| !v.is_null());
            if has_ws && fw.swap(false, Ordering::SeqCst) {
                return FakeResponse::business_fail(
                    40409,
                    "workspace root sample-workspace does not exist",
                );
            }
            return FakeResponse::ok_data(
                json!({"id": "session_relay_test", "workspace_id": "ws_good"}),
            );
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    add_instance_file(&ctx.home, "fake.json", server.port, "fake");

    let info = json!({
        "id": SESSION_SELFTEST,
        "title": "测试会话",
        "agent_config": {"model": "test/model", "permission_mode": "auto"},
        "workspace_id": "ws_good",
        "metadata": {"cwd": project},
    });
    let options = LaunchOptions {
        session_id: SESSION_SELFTEST,
        cwd: &project,
        handoff_prompt: "接力测试",
        session_info: Some(&info),
        instance: None,
        goal_title: None,
        handoff_id: None,
        preflight: None,
        retry_delay_ms: 10,
    };
    let r = launch_kimi_session(&ctx.paths, &options, None);
    let ok = r.as_ref().map(|x| x.ok).unwrap_or(false);
    let session_id = r
        .as_ref()
        .ok()
        .and_then(|x| x.session_id.clone())
        .unwrap_or_default();
    let title = r
        .as_ref()
        .ok()
        .and_then(|x| x.title.clone())
        .unwrap_or_default();
    ctx.check_n(
        135,
        ok && session_id == "session_relay_test",
        r.as_ref()
            .map(|x| x.to_value().to_string())
            .unwrap_or_else(|e| e.message().to_string()),
    );
    ctx.check_n(136, ok && title == "测试会话（接力 1）", title.clone());

    let calls = server.calls();
    let creates: Vec<_> = calls
        .iter()
        .filter(|c| c.method == "POST" && c.path == "/api/v1/sessions")
        .collect();
    let create_ok = creates.len() == 2
        && creates[0]
            .body
            .as_ref()
            .and_then(|b| b.get("workspace_id"))
            .is_some_and(lh_core::js::js_truthy)
        && creates[1]
            .body
            .as_ref()
            .and_then(|b| b.get("workspace_id"))
            .map(|v| !lh_core::js::js_truthy(v))
            .unwrap_or(true);
    ctx.check_n(
        137,
        create_ok,
        serde_json::to_string(
            &creates
                .iter()
                .map(|c| c.body.clone().unwrap_or(serde_json::Value::Null))
                .collect::<Vec<_>>(),
        )
        .unwrap_or_default(),
    );

    let profile = calls.iter().find(|c| c.path.ends_with("/profile"));
    let profile_ok = profile
        .and_then(|c| c.body.as_ref())
        .and_then(|b| b.get("agent_config"))
        .map(|cfg| {
            cfg.get("permission_mode").and_then(|v| v.as_str()) == Some("auto")
                && cfg.get("model").and_then(|v| v.as_str()) == Some("test/model")
        })
        .unwrap_or(false);
    ctx.check_n(
        138,
        profile_ok,
        profile
            .and_then(|c| c.body.clone())
            .map(|b| b.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    let prompt = calls.iter().find(|c| c.path.ends_with("/prompts"));
    let prompt_text = prompt
        .and_then(|c| c.body.as_ref())
        .and_then(|b| b.pointer("/content/0/text"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    ctx.check_n(
        139,
        prompt.is_some()
            && prompt_text.starts_with("接力测试")
            && prompt_text.contains("目标会话ID（即本窗口 session_id）：session_relay_test"),
        "",
    );
    let create_cwd = creates
        .get(1)
        .and_then(|c| c.body.as_ref())
        .and_then(|b| b.pointer("/metadata/cwd"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_default();
    ctx.check_n(
        140,
        !create_cwd.is_empty() && create_cwd == project,
        create_cwd.clone(),
    );
    let auth_ok = calls
        .iter()
        .all(|c| c.auth.as_deref() == Some("Bearer test-token"));
    ctx.check_n(
        141,
        auth_ok,
        calls
            .first()
            .and_then(|c| c.auth.clone())
            .unwrap_or_else(|| "null".to_string()),
    );
    let _ = truncate_chars;

    drop(server);
    remove_instance_file(&ctx.home, "fake.json");
}
