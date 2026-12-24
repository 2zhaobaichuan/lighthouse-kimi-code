//! R13 legacy_unverified 与唯一 head.

use serde_json::{Map, Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::default_goal_archive;
use crate::selftest::rchecks::common::*;
use crate::selftest::support::now_ms;

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

fn obj_map(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

pub fn run(ctx: &mut Ctx) {
    r13_p1(ctx);
    r13_n1(ctx);
}

/// R13-P1: legacy single-chain end can be adopted and is marked legacy_unverified.
pub fn r13_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r13-proj");
    let s03 = "r_l09_r13_s03";
    let s04 = "r_l09_r13_s04";
    let s05 = "r_l09_r13_s05";
    for sid in [s03, s04, s05] {
        register_session(ctx, sid, &project);
    }
    let archive = default_goal_archive(&project, "goal_r13_chain");
    let t1 = now_ms() - 1000;
    let t2 = now_ms();
    mutate_state(ctx, |s| {
        s.handoffs.push(lh_core::Handoff::new(obj_map(json!({
            "id": "h_r13_chain_1",
            "from": s03,
            "to": s04,
            "cwd": project,
            "project_root": project,
            "goal_id": "goal_r13_chain",
            "goal_title": "R13 链目标",
            "goal_archive": archive,
            "at": t1,
            "method": "none",
            "status": "delivered"
        }))));
        s.handoffs.push(lh_core::Handoff::new(obj_map(json!({
            "id": "h_r13_chain_2",
            "from": s04,
            "to": s05,
            "cwd": project,
            "project_root": project,
            "goal_id": "goal_r13_chain",
            "goal_title": "R13 链目标",
            "goal_archive": archive,
            "at": t2,
            "method": "none",
            "status": "delivered"
        }))));
        s.goals.insert(
            "goal_r13_chain".into(),
            lh_core::Goal::new(obj_map(json!({
                "id": "goal_r13_chain",
                "project_root": project,
                "title": "R13 链目标",
                "objective": Value::Null,
                "archive_path": archive,
                "created_at": t1,
                "updated_at": t2,
                "last_session_id": s03,
                "status": "active"
            }))),
        );
        if let Some(sess) = s.sessions.get_mut(s05) {
            sess.set_extra("goal_id", json!("goal_r13_chain"));
            sess.set_extra("goal_title", json!("R13 链目标"));
            sess.set_extra("goal_objective", Value::Null);
            sess.set_extra("goal_archive", json!(archive));
        }
    });

    let args = json!({"session_id": s05, "handoff_id": "h_r13_chain_2"});
    let r = call_adopt_recorded(ctx, 3701, s05, &args);
    let j = r.json.clone().unwrap_or(Value::Null);
    let st = state(ctx);
    let h1 = st
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some("h_r13_chain_1"))
        .cloned();
    let h2 = st
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some("h_r13_chain_2"))
        .cloned();
    let ok = !r.is_error
        && j["ok"] == json!(true)
        && j["handoff_id"] == json!("h_r13_chain_2")
        && j["legacy_unverified"] == json!(true)
        && st.version == 4
        && h1.as_ref().and_then(|h| h.get("generation")) == Some(&json!(1))
        && h1.as_ref().and_then(|h| h.get("legacy_unverified")) == Some(&json!(true))
        && h2.as_ref().and_then(|h| h.get("generation")) == Some(&json!(1))
        && h2.as_ref().and_then(|h| h.get("legacy_unverified")) == Some(&json!(true))
        && h2.as_ref().and_then(|h| h.get_str("to")) == Some(s05)
        && st
            .sessions
            .get(s05)
            .and_then(|s| s.get_extra("handoff_id"))
            .and_then(Value::as_str)
            == Some("h_r13_chain_2")
        && h1
            .as_ref()
            .map(|h| matches!(h.get("superseded_by"), None | Some(Value::Null)))
            .unwrap_or(false);
    ctx.check(
        "R13-P1",
        ok,
        format!(
            "text={} version={} h1_sup={:?} h2_to={:?}",
            truncate(&r.text),
            st.version,
            h1.as_ref().and_then(|h| h.get("superseded_by")),
            h2.as_ref().and_then(|h| h.get_str("to"))
        ),
    );
}

/// R13-N1: multi-branch legacy goal has no unique head, adopt is rejected.
pub fn r13_n1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r13n-proj");
    let s03 = "r_l09_r13n_s03";
    let s04 = "r_l09_r13n_s04";
    let s05 = "r_l09_r13n_s05";
    let s06 = "r_l09_r13n_s06";
    for sid in [s03, s04, s05, s06] {
        register_session(ctx, sid, &project);
    }
    let archive = default_goal_archive(&project, "goal_r13_multi");
    let at = now_ms();
    mutate_state(ctx, |s| {
        for (id, to) in [
            ("h_r13_multi_1", s04),
            ("h_r13_multi_2", s05),
            ("h_r13_multi_3", s06),
        ] {
            // `to` starts null (no target adopted yet) so the later "no handoff to s04"
            // assertion can hold; equal `at` avoids the legacy newer-handoff branch.
            let _ = to;
            s.handoffs.push(lh_core::Handoff::new(obj_map(json!({
                "id": id,
                "from": s03,
                "to": Value::Null,
                "cwd": project,
                "project_root": project,
                "goal_id": "goal_r13_multi",
                "goal_title": "R13 多分支目标",
                "goal_archive": archive,
                "at": at,
                "method": "none",
                "status": "delivered"
            }))));
        }
        s.goals.insert(
            "goal_r13_multi".into(),
            lh_core::Goal::new(obj_map(json!({
                "id": "goal_r13_multi",
                "project_root": project,
                "title": "R13 多分支目标",
                "objective": Value::Null,
                "archive_path": archive,
                "created_at": at,
                "updated_at": at,
                "last_session_id": s03,
                "status": "active"
            }))),
        );
    });

    let args = json!({"session_id": s04, "handoff_id": "h_r13_multi_1"});
    let r = call_adopt_recorded(ctx, 3702, s04, &args);
    let st = state(ctx);
    let no_handoff_to_s04 = !st.handoffs.iter().any(|h| h.get_str("to") == Some(s04));
    let s04_unbound = st
        .sessions
        .get(s04)
        .and_then(|s| s.get_extra("handoff_id"))
        .map(|v| v.is_null() || !lh_core::js::js_truthy(v))
        .unwrap_or(true);
    let no_manual = !st
        .handoffs
        .iter()
        .filter(|h| h.get_str("goal_id") == Some("goal_r13_multi"))
        .any(|h| h.get("manual_adoption").is_some());
    let multi_count = st
        .handoffs
        .iter()
        .filter(|h| h.get_str("goal_id") == Some("goal_r13_multi"))
        .count();
    let ok = r.is_error
        && r.text.contains("多分支")
        && r.text.contains("head")
        && no_handoff_to_s04
        && s04_unbound
        && no_manual
        && multi_count == 3;
    ctx.check(
        "R13-N1",
        ok,
        format!(
            "text={} no_to={no_handoff_to_s04} unbound={s04_unbound} no_manual={no_manual} count={multi_count}",
            truncate(&r.text)
        ),
    );
}
