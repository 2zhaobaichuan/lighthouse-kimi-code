//! R06 复活后再交班.

use std::path::Path;

use serde_json::{Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::*;
use crate::selftest::support::now_ms;

const SID: &str = "r_l09_r06";

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

fn r06_args(prompt: &str, extra: Value) -> Value {
    let mut args = switch_args(SID, prompt);
    if let Value::Object(map) = &mut args {
        map.insert("user_directives".into(), json!("- R06 指令"));
    }
    with_extra(args, extra)
}

pub fn run(ctx: &mut Ctx) {
    r06_p1(ctx);
    r06_n2(ctx);
    r06_n1(ctx);
}

/// R06-P1 (also builds the two-generation chain fixture): H1 generation=1/head fields, revive,
/// then formal switch without expected_current_handoff_id is rejected.
pub fn r06_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r06-proj");
    register_session(ctx, SID, &project);

    let h1_args = r06_args("R06 第一代", json!({}));
    let h1_result = call_switch_recorded(ctx, 3201, SID, &h1_args);
    let st = state(ctx);
    let h1 = st
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(SID))
        .cloned();
    let h1_id = h1
        .as_ref()
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();
    let h1_goal = h1
        .as_ref()
        .and_then(|h| h.get_str("goal_id"))
        .unwrap_or("")
        .to_string();
    let goal = st.goals.get(&h1_goal);
    let h1_ok = !h1_result.is_error
        && h1.as_ref().and_then(|h| h.get("generation")) == Some(&json!(1))
        && h1
            .as_ref()
            .map(|h| matches!(h.get("parent_handoff_id"), None | Some(Value::Null)))
            .unwrap_or(false)
        && h1
            .as_ref()
            .map(|h| matches!(h.get("supersedes"), None | Some(Value::Null)))
            .unwrap_or(false)
        && goal.and_then(|g| g.get("current_handoff_id")) == Some(&json!(h1_id))
        && goal.and_then(|g| g.get("current_generation")) == Some(&json!(1))
        && goal
            .and_then(|g| g.get("head_revision"))
            .and_then(Value::as_f64)
            .map(|n| n >= 1.0)
            .unwrap_or(false);

    // rename consume file so the next switch is not blocked by an unconsumed handoff
    let consume = Path::new(&project).join(lh_core::HANDOFF_FILENAME);
    let _ = std::fs::rename(&consume, Path::new(&project).join(".consumed-1"));
    let _ = ctx.hook("user-prompt-submit", &json!({"session_id": SID}));
    let revived = state(ctx)
        .sessions
        .get(SID)
        .map(|s| s.status.as_str().to_string())
        == Some("active".to_string());

    let missing = r06_args("R06 第二代", json!({}));
    let rejected = call_switch_recorded(ctx, 3202, SID, &missing);
    let after = state(ctx);
    let count = after
        .handoffs
        .iter()
        .filter(|h| h.get_str("from") == Some(SID))
        .count();
    let goal_after = after.goals.get(&h1_goal);
    let reject_ok = rejected.is_error
        && rejected.text.contains("expected_current_handoff_id")
        && count == 1
        && goal_after.and_then(|g| g.get("current_handoff_id")) == Some(&json!(h1_id))
        && after
            .sessions
            .get(SID)
            .map(|s| s.status.as_str().to_string())
            == Some("active".to_string());

    ctx.check(
        "R06-P1",
        h1_ok && revived && reject_ok,
        format!(
            "h1_ok={h1_ok} revived={revived} reject={} count={count}",
            truncate(&rejected.text)
        ),
    );
}

/// R06-N2: formal switch with a wrong expected_current_handoff_id is rejected (不符).
pub fn r06_n2(ctx: &mut Ctx) {
    let before = state(ctx);
    let h1_id = before
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(SID))
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();
    let count_before = before.handoffs.len();
    let wrong = r06_args(
        "R06 第二代",
        json!({"expected_current_handoff_id": "h_r06_wrong"}),
    );
    let rejected = call_switch_recorded(ctx, 3203, SID, &wrong);
    let after = state(ctx);
    let ok = !h1_id.is_empty()
        && rejected.is_error
        && rejected.text.contains("expected_current_handoff_id")
        && rejected.text.contains("不符")
        && after.handoffs.len() == count_before;
    ctx.check(
        "R06-N2",
        ok,
        format!(
            "reject={} count={}",
            truncate(&rejected.text),
            after.handoffs.len()
        ),
    );
}

/// R06-N1: formal switch with the correct expected_current_handoff_id succeeds and writes
/// generation 2 with parent/supersedes links and moved head.
pub fn r06_n1(ctx: &mut Ctx) {
    let before = state(ctx);
    let h1 = before
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(SID))
        .cloned()
        .expect("H1 record");
    let h1_id = h1.get_str("id").unwrap_or("").to_string();
    let goal_id = h1.get_str("goal_id").unwrap_or("").to_string();
    let rev1 = before
        .goals
        .get(&goal_id)
        .and_then(|g| g.get("head_revision"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as i64;

    let good = r06_args(
        "R06 第二代",
        json!({"expected_current_handoff_id": h1_id.clone()}),
    );
    let result = call_switch_recorded(ctx, 3204, SID, &good);
    let after = state(ctx);
    let h2 = after
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(SID) && h.get_str("id") != Some(h1_id.as_str()))
        .cloned();
    let h2_id = h2
        .as_ref()
        .and_then(|h| h.get_str("id"))
        .unwrap_or("")
        .to_string();
    let h1_after = after
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(h1_id.as_str()))
        .cloned();
    let goal = after.goals.get(&goal_id);
    let ok = !result.is_error
        && h2.as_ref().and_then(|h| h.get("generation")) == Some(&json!(2))
        && h2.as_ref().and_then(|h| h.get_str("parent_handoff_id")) == Some(h1_id.as_str())
        && h2.as_ref().and_then(|h| h.get_str("supersedes")) == Some(h1_id.as_str())
        && h1_after.as_ref().and_then(|h| h.get_str("superseded_by")) == Some(h2_id.as_str())
        && h1_after
            .as_ref()
            .and_then(|h| h.get("superseded_at"))
            .and_then(Value::as_f64)
            .map(|n| n > 0.0)
            .unwrap_or(false)
        && goal.and_then(|g| g.get("current_handoff_id")) == Some(&json!(h2_id))
        && goal.and_then(|g| g.get("current_generation")) == Some(&json!(2))
        && goal
            .and_then(|g| g.get("generation"))
            .and_then(Value::as_f64)
            .map(|n| n >= 2.0)
            .unwrap_or(false)
        && goal
            .and_then(|g| g.get("head_revision"))
            .and_then(Value::as_f64)
            .map(|n| n as i64 == rev1 + 1)
            .unwrap_or(false)
        && after
            .sessions
            .get(SID)
            .map(|s| s.status.as_str().to_string())
            == Some("handed_off".to_string())
        && after
            .sessions
            .get(SID)
            .and_then(|s| s.get_extra("handoff_owner"))
            .and_then(Value::as_str)
            == Some(h2_id.as_str());
    let _ = now_ms();
    ctx.check(
        "R06-N1",
        ok,
        format!(
            "result={} h2={} goal={:?}",
            truncate(&result.text),
            h2_id,
            goal.map(|g| g.fields.get("current_handoff_id").cloned())
        ),
    );
}
