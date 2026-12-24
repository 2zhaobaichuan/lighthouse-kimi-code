//! R07 generation 与 adopt 当前 head.

use std::path::Path;

use serde_json::{Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::*;

const SRC: &str = "r_l09_r07_src";
const TGT: &str = "r_l09_r07_tgt";

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

pub fn run(ctx: &mut Ctx) {
    r07_p1(ctx);
    r07_n1(ctx);
}

/// R07-P1: builds H1 -> revive -> H2 (generation 2, supersedes H1), presets the target
/// session goal, then adopt of the superseded H1 is rejected.
pub fn r07_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r07-proj");
    register_session(ctx, SRC, &project);
    register_session(ctx, TGT, &project);

    let h1_args = switch_args(SRC, "R07 第一代");
    let h1_result = call_switch_recorded(ctx, 3301, SRC, &h1_args);
    let h1_id = state(ctx)
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(SRC))
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();
    let consume = Path::new(&project).join(lh_core::HANDOFF_FILENAME);
    let _ = std::fs::rename(&consume, Path::new(&project).join(".consumed-1"));
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": SRC}));
    let h2_args = with_extra(
        switch_args(SRC, "R07 第二代"),
        json!({"expected_current_handoff_id": h1_id.clone()}),
    );
    let h2_result = call_switch_recorded(ctx, 3302, SRC, &h2_args);
    let st = state(ctx);
    let h2 = st
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(SRC) && h.get_str("id") != Some(h1_id.as_str()))
        .cloned();
    let h2_id = h2
        .as_ref()
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();
    let h2_goal = h2
        .as_ref()
        .and_then(|h| h.get_str("goal_id"))
        .unwrap_or("")
        .to_string();
    let h1 = st
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(h1_id.as_str()))
        .cloned();
    let chain_ok = !h1_result.is_error
        && !h2_result.is_error
        && h2.as_ref().and_then(|h| h.get("generation")) == Some(&json!(2))
        && h1.as_ref().and_then(|h| h.get_str("superseded_by")) == Some(h2_id.as_str())
        && h2.as_ref().and_then(|h| h.get_str("status")) == Some("launched");

    // preset target session goal to H2's goal so adopt's default-goal archive check passes
    let tgt_goal = h2_goal.clone();
    mutate_state(ctx, |s| {
        if let Some(sess) = s.sessions.get_mut(TGT) {
            sess.set_extra("goal_id", json!(tgt_goal));
            sess.set_extra("goal_title", Value::Null);
            sess.set_extra("goal_objective", Value::Null);
            let _ = sess;
        }
    });

    let adopt_h1 = json!({"session_id": TGT, "handoff_id": h1_id});
    let result = call_adopt_recorded(ctx, 3303, TGT, &adopt_h1);
    let after = state(ctx);
    let bound_to_tgt = after.handoffs.iter().any(|h| h.get_str("to") == Some(TGT));
    let tgt_bound = after
        .sessions
        .get(TGT)
        .and_then(|s| s.get_extra("handoff_id"))
        .is_some_and(lh_core::js::js_truthy);
    let rejected_ok =
        result.is_error && result.text.contains("不是当前 head") && !bound_to_tgt && !tgt_bound;
    ctx.check(
        "R07-P1",
        chain_ok && rejected_ok,
        format!(
            "chain_ok={chain_ok} h2={h2_id} h2_status={:?} reject={}",
            h2.as_ref().and_then(|h| h.get_str("status")),
            truncate(&result.text)
        ),
    );
}

/// R07-N1: adopt of the current head H2 succeeds, reports legacy_unverified=true and leaves
/// the goal head/generation untouched.
pub fn r07_n1(ctx: &mut Ctx) {
    let before = state(ctx);
    // The latest handoff from SRC is the current head H2 (H1 was superseded by it).
    let h2 = before
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(SRC))
        .cloned()
        .expect("H2 record");
    let h2_id = h2.get_str("id").unwrap_or("").to_string();
    let goal_id = h2.get_str("goal_id").unwrap_or("").to_string();
    let goal_before = before.goals.get(&goal_id).cloned();

    let adopt_h2 = json!({"session_id": TGT, "handoff_id": h2_id});
    let result = call_adopt_recorded(ctx, 3304, TGT, &adopt_h2);
    let j = result.json.clone().unwrap_or(Value::Null);
    let capsule_ok = j["capsule_status"].is_null()
        || (j["capsule_status"].is_object()
            && j["capsule_status"]["effective_accepted"] == json!(false));
    let response_ok = !result.is_error
        && j["ok"] == json!(true)
        && j["handoff_id"] == json!(h2_id)
        && j["legacy_unverified"] == json!(true)
        && capsule_ok;

    let after = state(ctx);
    let h2_after = after
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(h2_id.as_str()))
        .cloned();
    let tgt = after.sessions.get(TGT);
    let goal_after = after.goals.get(&goal_id);
    let state_ok = h2_after.as_ref().and_then(|h| h.get_str("to")) == Some(TGT)
        && tgt
            .and_then(|s| s.get_extra("handoff_id"))
            .and_then(Value::as_str)
            == Some(h2_id.as_str())
        && tgt
            .and_then(|s| s.get_extra("activation_status"))
            .and_then(Value::as_str)
            == Some("prompt_seen")
        && goal_after.and_then(|g| g.get("current_handoff_id"))
            == goal_before
                .as_ref()
                .and_then(|g| g.get("current_handoff_id"))
        && goal_after.and_then(|g| g.get("generation"))
            == goal_before.as_ref().and_then(|g| g.get("generation"))
        && goal_after.and_then(|g| g.get("current_generation"))
            == goal_before
                .as_ref()
                .and_then(|g| g.get("current_generation"));
    ctx.check(
        "R07-N1",
        response_ok && state_ok,
        format!(
            "response_ok={response_ok} state_ok={state_ok} text={}",
            truncate(&result.text)
        ),
    );
}
