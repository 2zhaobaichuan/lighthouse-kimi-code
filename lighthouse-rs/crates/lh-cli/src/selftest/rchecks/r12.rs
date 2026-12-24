//! R12 capsule 状态位.

use std::path::Path;

use serde_json::{Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::*;
use crate::selftest::support::now_ms;

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

fn write_manifest(project: &str, name: &str, bytes: &[u8]) -> (String, String) {
    let path = Path::new(project).join(name);
    let _ = std::fs::write(&path, bytes);
    let sha = crate::sha256::sha256_hex(bytes);
    (path.to_string_lossy().to_string(), sha)
}

fn envelope(goal_id: &str, manifest_path: &str, manifest_sha: &str, status: Value) -> Value {
    let now = now_ms();
    json!({
        "schema_version": 1,
        "capsule_id": format!("cap_{goal_id}"),
        "goal_id": goal_id,
        "generation": 1,
        "parent_handoff_id": Value::Null,
        "source_store_id": "store_r12",
        "source_revision_set_id": "revset_r12_1",
        "source_digest": format!("sha256:{}", crate::sha256::sha256_hex(b"r12-source")),
        "manifest_path": manifest_path,
        "manifest_sha256": manifest_sha,
        "created_at": now,
        "runtime_observation_ref": {"observed_at": now, "source": "selftest"},
        "payload": {"graph_digest": format!("sha256:{}", crate::sha256::sha256_hex(b"r12-graph"))},
        "status": status
    })
}

fn session_goal_id(ctx: &Ctx, sid: &str) -> String {
    state(ctx)
        .sessions
        .get(sid)
        .and_then(|s| s.goal_id().map(str::to_string))
        .unwrap_or_else(|| lh_core::default_goal_id(sid))
}

pub fn run(ctx: &mut Ctx) {
    r12_p1(ctx);
    r12_n1(ctx);
}

/// R12-P1: revoked/disputed/immutable status bits are structured and readable.
pub fn r12_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r12-proj");
    let sid = "r_l09_r12p1";
    register_session(ctx, sid, &project);
    let (mpath, fsha) = write_manifest(
        &project,
        "r12_manifest.json",
        b"{\"source\":\"r12\",\"n\":1}\n",
    );
    let goal_id = session_goal_id(ctx, sid);
    let input_status =
        json!({"revoked": true, "disputed": true, "immutable": true, "accepted": false});
    let env = envelope(&goal_id, &mpath, &fsha, input_status.clone());
    let args = with_extra(
        switch_args(sid, "R12 capsule 状态位"),
        json!({"state_manifest": env}),
    );
    let r = call_switch_recorded(ctx, 3551, sid, &args);
    let j = r.json.clone().unwrap_or(Value::Null);
    let cs = &j["capsule_status"];
    let capsule_ok = cs.is_object()
        && cs["revoked"] == json!(true)
        && cs["disputed"] == json!(true)
        && cs["immutable"] == json!(true)
        && cs["accepted"] == json!(false)
        && cs["effective_accepted"] == json!(false);
    let st = state(ctx);
    let h = st
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(sid))
        .cloned();
    let status_kept = h
        .as_ref()
        .and_then(|h| h.pointer_status())
        .map(|s| *s == input_status)
        .unwrap_or(false);
    let ok = !r.is_error && capsule_ok && status_kept;
    ctx.check(
        "R12-P1",
        ok,
        format!(
            "capsule_ok={capsule_ok} status_kept={status_kept} cs={cs} text={}",
            truncate(&r.text)
        ),
    );
    remove_consume_file(&project);
}

/// R12-N1: disputed is never auto-promoted to accepted; status is carried verbatim on disk.
pub fn r12_n1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r12n1-proj");
    let sid = "r_l09_r12n1";
    register_session(ctx, sid, &project);
    let (mpath, fsha) = write_manifest(
        &project,
        "r12n1_manifest.json",
        b"{\"source\":\"r12\",\"n\":1}\n",
    );
    let goal_id = session_goal_id(ctx, sid);
    let input_status =
        json!({"revoked": false, "disputed": true, "immutable": false, "accepted": true});
    let env = envelope(&goal_id, &mpath, &fsha, input_status.clone());
    let args = with_extra(
        switch_args(sid, "R12 disputed 不自动转 accepted"),
        json!({"state_manifest": env}),
    );
    let r = call_switch_recorded(ctx, 3552, sid, &args);
    let j = r.json.clone().unwrap_or(Value::Null);
    let cs = &j["capsule_status"];
    let capsule_ok = cs.is_object()
        && cs["disputed"] == json!(true)
        && cs["accepted"] == json!(true)
        && cs["effective_accepted"] == json!(false);
    let st = state(ctx);
    let h = st
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(sid))
        .cloned();
    let state_status = h
        .as_ref()
        .and_then(|h| h.get("state_manifest"))
        .and_then(|m| m.get("status"))
        .cloned()
        .unwrap_or(Value::Null);
    let state_ok = state_status == input_status;
    // re-read from disk (fresh load_state + raw JSON) — status must still be identical
    let st2 = state(ctx);
    let h2 = st2
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(sid))
        .cloned();
    let reread_ok = h2
        .as_ref()
        .and_then(|h| h.get("state_manifest"))
        .and_then(|m| m.get("status"))
        .map(|s| *s == input_status)
        .unwrap_or(false);
    let raw = raw_state(ctx);
    let raw_ok = raw["handoffs"]
        .as_array()
        .and_then(|a| a.iter().rev().find(|h| h["from"] == json!(sid)).cloned())
        .map(|h| h["state_manifest"]["status"] == input_status)
        .unwrap_or(false);
    let ok = !r.is_error && capsule_ok && state_ok && reread_ok && raw_ok;
    ctx.check(
        "R12-N1",
        ok,
        format!(
            "capsule_ok={capsule_ok} state_ok={state_ok} reread_ok={reread_ok} raw_ok={raw_ok} cs={cs} text={}",
            truncate(&r.text)
        ),
    );
    remove_consume_file(&project);
}

trait HandoffStatusView {
    fn pointer_status(&self) -> Option<&Value>;
}

impl HandoffStatusView for lh_core::Handoff {
    fn pointer_status(&self) -> Option<&Value> {
        self.get("state_manifest").and_then(|m| m.get("status"))
    }
}
