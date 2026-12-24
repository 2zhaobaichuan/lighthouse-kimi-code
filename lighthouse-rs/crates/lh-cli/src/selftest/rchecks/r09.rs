//! R09 prompt_revision 与 dry-run stale.

use std::time::Duration;

use serde_json::{Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::default_goal_id;
use crate::selftest::rchecks::common::*;

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

fn last_user_prompt_at(ctx: &Ctx, sid: &str) -> i64 {
    state(ctx)
        .sessions
        .get(sid)
        .and_then(|s| s.get_extra("last_user_prompt_at"))
        .and_then(Value::as_f64)
        .map(|n| n as i64)
        .unwrap_or(0)
}

/// Sends a real `user-prompt-submit` hook for `sid` and returns the new `last_user_prompt_at`
/// (bounded retry in case two hooks land in the same millisecond).
fn new_user_message(ctx: &Ctx, sid: &str, after: i64) -> i64 {
    let mut at = after;
    for _ in 0..8 {
        let _ = ctx.hook("user-prompt-submit", &json!({"session_id": sid}));
        at = last_user_prompt_at(ctx, sid);
        if at > after {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    at
}

pub fn run(ctx: &mut Ctx) {
    r09_p1(ctx);
    r09_n1(ctx);
}

/// R09-P1: dry-run records prompt_revision in state and same-text formal handoff passes and
/// stores the same prompt_revision on the handoff.
pub fn r09_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r09-proj");
    let sid = "r_l09_r09p1";
    register_session(ctx, sid, &project);
    let t0 = last_user_prompt_at(ctx, sid);
    let prompt = "R09 演练同一文本";
    let dry = with_extra(switch_args(sid, prompt), json!({"dry_run": true}));
    let dry_r = call_switch_recorded(ctx, 3401, sid, &dry);
    let j = dry_r.json.clone().unwrap_or(Value::Null);
    let rev = j["prompt_revision"].as_str().unwrap_or("").to_string();
    let rev_ok = rev.starts_with("sha256:")
        && rev.len() == 7 + 64
        && rev == lh_core::prompt_revision_for(prompt, t0, sid);
    let st = state(ctx);
    let dry_rec = st
        .sessions
        .get(sid)
        .and_then(|s| s.get_extra("dry_run"))
        .cloned()
        .unwrap_or(Value::Null);
    let st_dry_ok = dry_rec.get("prompt_revision").and_then(Value::as_str) == Some(rev.as_str());
    let snap_ok = dry_rec.get("last_user_prompt_at").and_then(Value::as_i64) == Some(t0);
    let goal_id = default_goal_id(sid);
    let goal_head_absent = st
        .goals
        .get(&goal_id)
        .and_then(|g| g.get("current_handoff_id"))
        .map(|v| v.is_null())
        .unwrap_or(true);
    let no_handoff = !st.handoffs.iter().any(|h| h.get_str("from") == Some(sid));
    let dry_ok = !dry_r.is_error
        && j["dry_run"] == json!(true)
        && rev_ok
        && st_dry_ok
        && snap_ok
        && goal_head_absent
        && no_handoff;

    let formal = switch_args(sid, prompt);
    let f_r = call_switch_recorded(ctx, 3402, sid, &formal);
    let st2 = state(ctx);
    let h = st2
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(sid))
        .cloned();
    let formal_ok = !f_r.is_error
        && h.as_ref().and_then(|h| h.get_str("prompt_revision")) == Some(rev.as_str());
    ctx.check(
        "R09-P1",
        dry_ok && formal_ok,
        format!(
            "dry_ok={dry_ok} rev={rev} rev_ok={rev_ok} state_dry={st_dry_ok} snap_ok={snap_ok} formal_ok={formal_ok} text={}",
            truncate(&f_r.text)
        ),
    );
    remove_consume_file(&project);
}

/// R09-N1: a new user message after dry-run makes the formal handoff stale — both for the
/// same prompt text (state-helper path) and for a different prompt text after a real
/// `user-prompt-submit` hook (the `last_user_prompt_at` snapshot is text-independent).
pub fn r09_n1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r09n1-proj");
    let sid = "r_l09_r09n1";
    register_session(ctx, sid, &project);
    let t0 = last_user_prompt_at(ctx, sid);
    let prompt = "R09 stale 文本";
    let dry = with_extra(switch_args(sid, prompt), json!({"dry_run": true}));
    let dry_r = call_switch_recorded(ctx, 3403, sid, &dry);
    let dry_ok = !dry_r.is_error;
    user_prompt_at(ctx, sid, t0 + 20);
    let formal = switch_args(sid, prompt);
    let r = call_switch_recorded(ctx, 3404, sid, &formal);
    let st = state(ctx);
    let same_ok = dry_ok
        && r.is_error
        && r.text.contains("prompt revision stale")
        && !st.handoffs.iter().any(|h| h.get_str("from") == Some(sid))
        && st
            .sessions
            .get(sid)
            .map(|s| s.status == lh_core::SessionStatus::Active)
            .unwrap_or(false);

    let project_b = new_project(ctx, "r-l09-r09n1b-proj");
    let sid_b = "r_l09_r09n1b";
    register_session(ctx, sid_b, &project_b);
    let tb = last_user_prompt_at(ctx, sid_b);
    let dry_b = with_extra(
        switch_args(sid_b, "R09 快照文本 A"),
        json!({"dry_run": true}),
    );
    let dry_b_r = call_switch_recorded(ctx, 3405, sid_b, &dry_b);
    let dry_b_ok = !dry_b_r.is_error;
    let tb_after = new_user_message(ctx, sid_b, tb);
    let hook_ok = tb_after > tb;
    let formal_b = switch_args(sid_b, "R09 快照文本 B");
    let r_b = call_switch_recorded(ctx, 3406, sid_b, &formal_b);
    let st_b = state(ctx);
    let diff_ok = dry_b_ok
        && hook_ok
        && r_b.is_error
        && r_b.text.contains("prompt revision stale")
        && !st_b
            .handoffs
            .iter()
            .any(|h| h.get_str("from") == Some(sid_b))
        && st_b
            .sessions
            .get(sid_b)
            .map(|s| s.status == lh_core::SessionStatus::Active)
            .unwrap_or(false);
    ctx.check(
        "R09-N1",
        same_ok && diff_ok,
        format!(
            "same_ok={same_ok} dry_ok={dry_ok} text={} | diff_ok={diff_ok} dry_b_ok={dry_b_ok} hook_delta={} text_b={}",
            truncate(&r.text),
            tb_after - tb,
            truncate(&r_b.text)
        ),
    );
    remove_consume_file(&project);
    remove_consume_file(&project_b);
}
