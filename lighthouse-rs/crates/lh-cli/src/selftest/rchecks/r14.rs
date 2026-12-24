//! R14 prompt_seen 不降级.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::*;
use crate::selftest::support::fake_server::{FakeRequest, FakeResponse};
use crate::selftest::support::run_hook;

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

fn r14_handler(
    req: FakeRequest,
    home: PathBuf,
    tool_exe: PathBuf,
    project: String,
    target: String,
    hook_on_prompt: bool,
) -> FakeResponse {
    if req.method == "POST" && req.path.ends_with("/prompts") {
        if hook_on_prompt {
            let cid = prompt_cid(&req.path);
            if !cid.is_empty() {
                let _ = run_hook(
                    &home,
                    &tool_exe,
                    "user-prompt-submit",
                    &json!({"session_id": cid}),
                );
            }
        }
        return FakeResponse::ok_data(json!({"status": "queued"}));
    }
    if req.method == "POST" && req.path == "/api/v1/sessions" {
        return FakeResponse::ok_data(json!({"id": target, "workspace_id": "ws_good"}));
    }
    if let Some(resp) = api_base_response(&req, &project, &target) {
        return resp;
    }
    FakeResponse::status_json(404, json!({"error": "not found"}))
}

fn activation_of(ctx: &Ctx, sid: &str) -> (Option<String>, Option<f64>) {
    let st = state(ctx);
    let sess = st.sessions.get(sid);
    let status = sess
        .and_then(|s| s.get_extra("activation_status"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let first_seen = sess
        .and_then(|s| s.get_extra("first_prompt_seen_at"))
        .and_then(Value::as_f64);
    (status, first_seen)
}

pub fn run(ctx: &mut Ctx) {
    r14_p1(ctx);
    r14_n1(ctx);
}

/// R14-P1: a real user-prompt-submit hook marks the freshly created target session
/// prompt_seen while the API create is still in flight; finalization must not downgrade it.
pub fn r14_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r14-proj");
    let sid = "r_l09_r14p1";
    register_session(ctx, sid, &project);
    let target = "session_r14_p1_target".to_string();
    let home = ctx.home.clone();
    let tool_exe = ctx.tool_exe.clone();
    let project_h = project.clone();
    let target_h = target.clone();
    let _api = start_api(ctx, "l09-r14-p1.json", move |req| {
        r14_handler(
            req,
            home.clone(),
            tool_exe.clone(),
            project_h.clone(),
            target_h.clone(),
            true,
        )
    });
    let args = with_extra(
        switch_args(sid, "R14 prompt_seen 不降级"),
        json!({"goal_id": "goal_l09_r14_p1"}),
    );
    let r = call_switch_recorded_keepalive(ctx, 3601, sid, &args, 30_000);
    let (status, first_seen) = activation_of(ctx, &target);
    let ok = !r.is_error && status.as_deref() == Some("prompt_seen") && first_seen.is_some();
    ctx.check(
        "R14-P1",
        ok,
        format!(
            "status={status:?} first_seen={first_seen:?} text={}",
            truncate(&r.text)
        ),
    );
}

/// R14-N1: plain path pending -> delivered -> prompt_seen.
pub fn r14_n1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r14n1-proj");
    let sid = "r_l09_r14n1";
    register_session(ctx, sid, &project);
    let target = "session_r14_n1_target".to_string();
    let home = ctx.home.clone();
    let tool_exe = ctx.tool_exe.clone();
    let project_h = project.clone();
    let target_h = target.clone();
    let _api = start_api(ctx, "l09-r14-n1.json", move |req| {
        r14_handler(
            req,
            home.clone(),
            tool_exe.clone(),
            project_h.clone(),
            target_h.clone(),
            false,
        )
    });
    let args = with_extra(
        switch_args(sid, "R14 普通路径"),
        json!({"goal_id": "goal_l09_r14_n1"}),
    );
    let r = call_switch_recorded_keepalive(ctx, 3602, sid, &args, 30_000);
    let (status_after_switch, _) = activation_of(ctx, &target);
    let delivered_ok = !r.is_error && status_after_switch.as_deref() == Some("delivered");
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": target}));
    let (status_after_hook, first_seen) = activation_of(ctx, &target);
    let ok =
        delivered_ok && status_after_hook.as_deref() == Some("prompt_seen") && first_seen.is_some();
    ctx.check(
        "R14-N1",
        ok,
        format!(
            "delivered={status_after_switch:?} after_hook={status_after_hook:?} first_seen={first_seen:?} text={}",
            truncate(&r.text)
        ),
    );
}
