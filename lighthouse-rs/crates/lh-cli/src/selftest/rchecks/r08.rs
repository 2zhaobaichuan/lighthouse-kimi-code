//! R08 回滚不覆盖新代次.

use serde_json::{Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::*;
use crate::selftest::support::fake_server::{FakeRequest, FakeResponse};
use crate::selftest::support::wire::record_switch_call;
use crate::selftest::support::{KeepaliveMcp, tool_call, tool_result};

fn wait_until<F: Fn(&lh_core::State) -> bool>(
    paths: &lh_core::Paths,
    max_ms: u64,
    pred: F,
) -> bool {
    let started = std::time::Instant::now();
    loop {
        let st = lh_core::load_state(paths).unwrap_or_else(|_| lh_core::State::empty());
        if pred(&st) {
            return true;
        }
        if started.elapsed().as_millis() > max_ms as u128 {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn r08_handler(req: FakeRequest, paths: lh_core::Paths, project: String) -> FakeResponse {
    let parsed = req.json();
    if req.method == "POST" && req.path == "/api/v1/sessions" {
        let title = parsed
            .as_ref()
            .and_then(|v| v.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if title.contains("R08H1慢失败") {
            let ok = wait_until(&paths, 15000, |s| {
                s.handoffs.iter().any(|h| {
                    h.get_str("goal_id") == Some("goal_r08_race")
                        && h.get_str("status") == Some("launched")
                        && h.get("to")
                            .and_then(Value::as_str)
                            .is_some_and(|t| !t.is_empty())
                })
            });
            return if ok {
                FakeResponse::Destroy
            } else {
                FakeResponse::status_json(500, json!({"error": "H2 never launched"}))
            };
        }
        if title.contains("R08H2先成功") {
            return FakeResponse::ok_data(
                json!({"id": "session_r08_target_p1", "workspace_id": "ws_good"}),
            );
        }
        if title.contains("R08双失败H1") {
            let ok = wait_until(&paths, 15000, |s| {
                s.handoffs.iter().any(|h| {
                    h.get_str("goal_id") == Some("goal_r08_double")
                        && h.get_str("status") == Some("launching")
                        && h.get_str("goal_title")
                            .map(|t| t.contains("R08双失败H2"))
                            .unwrap_or(false)
                })
            });
            return if ok {
                FakeResponse::status_json(400, json!({"code": 400, "msg": "H1 delayed rejection"}))
            } else {
                FakeResponse::status_json(500, json!({"error": "H2 never launching"}))
            };
        }
        if title.contains("R08双失败H2") {
            let ok = wait_until(&paths, 15000, |s| {
                s.handoffs.iter().any(|h| {
                    h.get_str("goal_id") == Some("goal_r08_double")
                        && h.get_str("status") == Some("failed")
                })
            });
            return if ok {
                FakeResponse::status_json(400, json!({"code": 400, "msg": "H2 delayed rejection"}))
            } else {
                FakeResponse::status_json(500, json!({"error": "H1 never failed"}))
            };
        }
        return FakeResponse::ok_data(
            json!({"id": "session_r08_target_other", "workspace_id": "ws_good"}),
        );
    }
    if let Some(resp) = api_base_response(&req, &project, "session_r08_target_other") {
        return resp;
    }
    FakeResponse::status_json(404, json!({"error": "not found"}))
}

fn truncate(text: &str) -> String {
    text.chars().take(160).collect()
}

pub fn run(ctx: &mut Ctx) {
    r08_p1(ctx);
    r08_n1(ctx);
}

/// R08-P1: H1's late failure rollback must not overwrite H2's new head/generation.
pub fn r08_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r08-proj");
    let paths = ctx.paths.clone();
    let project_h = project.clone();
    let _api = start_api(ctx, "l09-r08.json", move |req| {
        r08_handler(req, paths.clone(), project_h.clone())
    });
    let src = "r_l09_r08_src";
    register_session(ctx, src, &project);

    let h1_args = with_extra(
        switch_args(src, "R08 H1 慢失败"),
        json!({"goal_id": "goal_r08_race", "goal_title": "R08H1慢失败"}),
    );
    record_switch_call(&ctx.home, src, &h1_args);
    let mut child1 = KeepaliveMcp::spawn(&ctx.home, &ctx.mcp_exe, &[]);
    child1.send(&tool_call(2001, "request_window_switch", h1_args.clone()));
    let launching = poll_state(ctx, 10000, |s| {
        s.handoffs.iter().any(|h| {
            h.get_str("goal_id") == Some("goal_r08_race")
                && h.get_str("status") == Some("launching")
        })
    });
    let h1_id = state(ctx)
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("goal_id") == Some("goal_r08_race"))
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();

    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": src}));
    let h2_args = with_extra(
        switch_args(src, "R08 H2 先成功"),
        json!({
            "goal_id": "goal_r08_race",
            "goal_title": "R08H2先成功",
            "expected_current_handoff_id": h1_id.clone()
        }),
    );
    record_switch_call(&ctx.home, src, &h2_args);
    let mut child2 = KeepaliveMcp::spawn(&ctx.home, &ctx.mcp_exe, &[]);
    child2.send(&tool_call(2002, "request_window_switch", h2_args.clone()));

    let h2_resp = child2.wait_for(2002, 30_000);
    let h1_resp = child1.wait_for(2001, 30_000);
    let _ = child2.close_and_finish(5000);
    let _ = child1.close_and_finish(5000);
    let h2 = tool_result(h2_resp.as_ref());
    let h1 = tool_result(h1_resp.as_ref());

    let st = state(ctx);
    let h1_rec = st
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(h1_id.as_str()))
        .cloned();
    let h2_rec = st
        .handoffs
        .iter()
        .rev()
        .find(|h| {
            h.get_str("goal_id") == Some("goal_r08_race") && h.get_str("id") != Some(h1_id.as_str())
        })
        .cloned();
    let h2_id = h2_rec
        .as_ref()
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();
    let goal = st.goals.get("goal_r08_race");
    let src_sess = st.sessions.get(src);
    let ok = launching
        && h1.is_error
        && !h2.is_error
        && h2_rec.as_ref().and_then(|h| h.get_str("status")) == Some("launched")
        && h2_rec.as_ref().and_then(|h| h.get("generation")) == Some(&json!(2))
        && h2_rec.as_ref().and_then(|h| h.get_str("parent_handoff_id")) == Some(h1_id.as_str())
        && h2_rec.as_ref().and_then(|h| h.get_str("supersedes")) == Some(h1_id.as_str())
        && h2_rec
            .as_ref()
            .map(|h| matches!(h.get("superseded_by"), None | Some(Value::Null)))
            .unwrap_or(false)
        && goal
            .and_then(|g| g.get("current_handoff_id"))
            .and_then(Value::as_str)
            == Some(h2_id.as_str())
        && goal.and_then(|g| g.get("current_generation")) == Some(&json!(2))
        && goal
            .and_then(|g| g.get("head_revision"))
            .and_then(Value::as_f64)
            .map(|n| n as i64 == 2)
            .unwrap_or(false)
        && h1_rec.as_ref().and_then(|h| h.get_str("status")) == Some("failed")
        && h1_rec.as_ref().and_then(|h| h.get_str("launch_outcome")) == Some("unknown")
        && h1_rec.as_ref().and_then(|h| h.get_str("superseded_by")) == Some(h2_id.as_str())
        && h1_rec
            .as_ref()
            .and_then(|h| h.get("superseded_at"))
            .and_then(Value::as_f64)
            .map(|n| n > 0.0)
            .unwrap_or(false)
        && src_sess.map(|s| s.status.as_str().to_string()) == Some("handed_off".to_string())
        && src_sess
            .and_then(|s| s.get_extra("handoff_owner"))
            .and_then(Value::as_str)
            == Some(h2_id.as_str());
    ctx.check(
        "R08-P1",
        ok,
        format!(
            "launching={launching} h1={} h2={} h1_outcome={:?} h2_gen={:?} head={:?}",
            truncate(&h1.text),
            truncate(&h2.text),
            h1_rec.as_ref().and_then(|h| h.get_str("launch_outcome")),
            h2_rec.as_ref().and_then(|h| h.get("generation")),
            goal.and_then(|g| g.get("head_revision"))
        ),
    );
}

/// R08-N1: double failure reverse rollback restores the original (no head) state and never
/// leaves a failed generation as head.
pub fn r08_n1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r08-n1-proj");
    let paths = ctx.paths.clone();
    let project_h = project.clone();
    let _api = start_api(ctx, "l09-r08-n1.json", move |req| {
        r08_handler(req, paths.clone(), project_h.clone())
    });
    let src = "r_l09_r08_n1_src";
    register_session(ctx, src, &project);

    let h1_args = with_extra(
        switch_args(src, "R08 双失败 H1"),
        json!({"goal_id": "goal_r08_double", "goal_title": "R08双失败H1"}),
    );
    record_switch_call(&ctx.home, src, &h1_args);
    let mut child1 = KeepaliveMcp::spawn(&ctx.home, &ctx.mcp_exe, &[]);
    child1.send(&tool_call(2003, "request_window_switch", h1_args.clone()));
    let launching = poll_state(ctx, 10000, |s| {
        s.handoffs.iter().any(|h| {
            h.get_str("goal_id") == Some("goal_r08_double")
                && h.get_str("status") == Some("launching")
        })
    });
    let h1_id = state(ctx)
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("goal_id") == Some("goal_r08_double"))
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();

    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": src}));
    let h2_args = with_extra(
        switch_args(src, "R08 双失败 H2"),
        json!({
            "goal_id": "goal_r08_double",
            "goal_title": "R08双失败H2",
            "expected_current_handoff_id": h1_id.clone()
        }),
    );
    record_switch_call(&ctx.home, src, &h2_args);
    let mut child2 = KeepaliveMcp::spawn(&ctx.home, &ctx.mcp_exe, &[]);
    child2.send(&tool_call(2004, "request_window_switch", h2_args.clone()));

    let h2_resp = child2.wait_for(2004, 30_000);
    let h1_resp = child1.wait_for(2003, 30_000);
    let _ = child2.close_and_finish(5000);
    let _ = child1.close_and_finish(5000);
    let h2 = tool_result(h2_resp.as_ref());
    let h1 = tool_result(h1_resp.as_ref());

    let st = state(ctx);
    let hs: Vec<&lh_core::Handoff> = st
        .handoffs
        .iter()
        .filter(|h| h.get_str("goal_id") == Some("goal_r08_double"))
        .collect();
    let h1_after = hs
        .iter()
        .find(|h| h.get_str("id") == Some(h1_id.as_str()))
        .copied();
    let h2_after = hs
        .iter()
        .find(|h| h.get_str("id") != Some(h1_id.as_str()))
        .copied();
    let goal = st.goals.get("goal_r08_double");
    let goal_head_ok = match goal.and_then(|g| g.get("current_handoff_id")) {
        None => true,
        Some(Value::Null) => true,
        Some(Value::String(id)) => !hs
            .iter()
            .any(|h| h.get_str("id") == Some(id.as_str()) && h.get_str("status") == Some("failed")),
        Some(_) => false,
    };
    let all_failed = hs.len() == 2 && hs.iter().all(|h| h.get_str("status") == Some("failed"));
    let superseded_ok = hs.iter().all(|h| match h.get_str("superseded_by") {
        None => true,
        Some(sup) => {
            sup.is_empty()
                || !hs
                    .iter()
                    .any(|x| x.get_str("id") == Some(sup) && x.get_str("status") == Some("failed"))
        }
    }) && h1_after
        .map(|h| matches!(h.get("superseded_by"), None | Some(Value::Null)))
        .unwrap_or(false)
        && h2_after
            .map(|h| matches!(h.get("superseded_by"), None | Some(Value::Null)))
            .unwrap_or(false);
    let src_sess = st.sessions.get(src);
    let owner_absent = src_sess
        .and_then(|s| s.get_extra("handoff_owner"))
        .map(|v| v.is_null() || !lh_core::js::js_truthy(v))
        .unwrap_or(true);
    let ok = launching
        && h1.is_error
        && h2.is_error
        && goal_head_ok
        && all_failed
        && superseded_ok
        && src_sess.map(|s| s.status.as_str().to_string()) == Some("active".to_string())
        && owner_absent;
    ctx.check(
        "R08-N1",
        ok,
        format!(
            "launching={launching} h1={} h2={} goal_head={:?} all_failed={all_failed} superseded_ok={superseded_ok} owner_absent={owner_absent}",
            truncate(&h1.text),
            truncate(&h2.text),
            goal.and_then(|g| g.get("current_handoff_id"))
        ),
    );
}
