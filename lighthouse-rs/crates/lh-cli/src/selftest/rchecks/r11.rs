//! R11 state_manifest 复算.

use std::path::Path;

use serde_json::{Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::*;
use crate::selftest::support::now_ms;

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

fn status(revoked: bool, disputed: bool, immutable: bool, accepted: bool) -> Value {
    json!({
        "revoked": revoked,
        "disputed": disputed,
        "immutable": immutable,
        "accepted": accepted
    })
}

fn write_manifest(project: &str, name: &str, bytes: &[u8]) -> (String, String) {
    let path = Path::new(project).join(name);
    let _ = std::fs::write(&path, bytes);
    let sha = crate::sha256::sha256_hex(bytes);
    (path.to_string_lossy().to_string(), sha)
}

fn envelope(
    goal_id: &str,
    generation: i64,
    parent: Value,
    manifest_path: &str,
    manifest_sha: &str,
    status_value: Value,
) -> Value {
    let now = now_ms();
    json!({
        "schema_version": 1,
        "capsule_id": format!("cap_{goal_id}"),
        "goal_id": goal_id,
        "generation": generation,
        "parent_handoff_id": parent,
        "source_store_id": "store_r11",
        "source_revision_set_id": "revset_r11_1",
        "source_digest": format!("sha256:{}", crate::sha256::sha256_hex(b"r11-source")),
        "manifest_path": manifest_path,
        "manifest_sha256": manifest_sha,
        "created_at": now,
        "runtime_observation_ref": {"observed_at": now, "source": "selftest"},
        "payload": {"graph_digest": format!("sha256:{}", crate::sha256::sha256_hex(b"r11-graph"))},
        "status": status_value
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
    r11_p1(ctx);
    r11_n1(ctx);
    r11_n2(ctx);
}

/// R11-P1: capsule manifest recomputes consistently and state_manifest is carried verbatim.
pub fn r11_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r11-proj");
    let sid = "r_l09_r11p1";
    register_session(ctx, sid, &project);
    let (mpath, fsha) = write_manifest(
        &project,
        "r11_manifest.json",
        b"{\"source\":\"r11\",\"n\":1}\n",
    );
    let goal_id = session_goal_id(ctx, sid);
    let env = envelope(
        &goal_id,
        1,
        Value::Null,
        &mpath,
        &fsha,
        status(false, false, false, false),
    );
    let args = with_extra(
        switch_args(sid, "R11 capsule 正式交班"),
        json!({"state_manifest": env.clone()}),
    );
    let r = call_switch_recorded(ctx, 3501, sid, &args);
    let st = state(ctx);
    let h = st
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(sid))
        .cloned();
    let manifest_eq = h
        .as_ref()
        .and_then(|h| h.get("state_manifest"))
        .map(|m| *m == env)
        .unwrap_or(false);
    let canon = lh_core::canonical_json_sha256(&env);
    let sha_field_ok =
        h.as_ref().and_then(|h| h.get_str("state_manifest_sha256")) == Some(canon.as_str());
    let sha_recompute_ok = h
        .as_ref()
        .and_then(|h| h.get("state_manifest"))
        .map(|m| lh_core::canonical_json_sha256(m) == canon)
        .unwrap_or(false);
    let legacy_false = h.as_ref().and_then(|h| h.get("legacy_unverified")) == Some(&json!(false));
    let gen_ok = h.as_ref().and_then(|h| h.get("generation")) == Some(&json!(1));
    let parent_ok = h
        .as_ref()
        .map(|h| matches!(h.get("parent_handoff_id"), None | Some(Value::Null)))
        .unwrap_or(false);
    let file_sha = std::fs::read(&mpath)
        .map(|bytes| crate::sha256::sha256_hex(&bytes))
        .unwrap_or_default();
    let recompute_ok = Some(file_sha.as_str()) == env["manifest_sha256"].as_str();
    let ok = !r.is_error
        && manifest_eq
        && sha_field_ok
        && sha_recompute_ok
        && legacy_false
        && gen_ok
        && parent_ok
        && recompute_ok;
    ctx.check(
        "R11-P1",
        ok,
        format!(
            "manifest_eq={manifest_eq} sha_field={sha_field_ok} sha_recompute={sha_recompute_ok} legacy_false={legacy_false} gen={gen_ok} parent={parent_ok} recompute={recompute_ok} text={}",
            truncate(&r.text)
        ),
    );
    remove_consume_file(&project);
}

/// R11-N1: changing one byte of the manifest file triggers the stale rejection.
pub fn r11_n1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r11n1-proj");
    let sid = "r_l09_r11n1";
    register_session(ctx, sid, &project);
    let (mpath, fsha) = write_manifest(
        &project,
        "r11n1_manifest.json",
        b"{\"source\":\"r11\",\"n\":1}\n",
    );
    let goal_id = session_goal_id(ctx, sid);
    let env = envelope(
        &goal_id,
        1,
        Value::Null,
        &mpath,
        &fsha,
        status(false, false, false, false),
    );
    // mutate one byte of the manifest file after the envelope was built
    let _ = std::fs::write(&mpath, b"{\"source\":\"r11\",\"n\":2}\n");
    let args = with_extra(
        switch_args(sid, "R11 manifest 字节变化"),
        json!({"state_manifest": env}),
    );
    let r = call_switch_recorded(ctx, 3502, sid, &args);
    let st = state(ctx);
    let no_handoff = !st.handoffs.iter().any(|h| h.get_str("from") == Some(sid));
    let ok = r.is_error && r.text.contains("stale") && r.text.contains("manifest") && no_handoff;
    ctx.check(
        "R11-N1",
        ok,
        format!("text={} no_handoff={no_handoff}", truncate(&r.text)),
    );
}

/// R11-N2: schema negatives — missing required field, generation mismatch, goal_id mismatch.
pub fn r11_n2(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r11n2-proj");
    let sid = "r_l09_r11n2";
    register_session(ctx, sid, &project);
    let (mpath, fsha) = write_manifest(
        &project,
        "r11n2_manifest.json",
        b"{\"source\":\"r11\",\"n\":1}\n",
    );
    let goal_id = session_goal_id(ctx, sid);
    let base = envelope(
        &goal_id,
        1,
        Value::Null,
        &mpath,
        &fsha,
        status(false, false, false, false),
    );

    let mut missing_field = base.clone();
    missing_field
        .as_object_mut()
        .unwrap()
        .remove("source_digest");
    let mut wrong_gen = base.clone();
    wrong_gen
        .as_object_mut()
        .unwrap()
        .insert("generation".into(), json!(99));
    let mut wrong_goal = base.clone();
    wrong_goal
        .as_object_mut()
        .unwrap()
        .insert("goal_id".into(), json!("goal_r11_other"));

    let mut results: Vec<(i64, bool, String)> = Vec::new();
    for (idx, (tag, env)) in [("a", missing_field), ("b", wrong_gen), ("c", wrong_goal)]
        .into_iter()
        .enumerate()
    {
        let args = with_extra(
            switch_args(sid, &format!("R11-N2 {tag}")),
            json!({"state_manifest": env}),
        );
        let r = call_switch_recorded(ctx, 3510 + idx as i64, sid, &args);
        let mut ok = r.is_error && r.text.contains("state_manifest");
        if tag == "b" {
            ok = ok && (r.text.contains("generation") || r.text.contains("不符"));
        }
        results.push((idx as i64, ok, truncate(&r.text)));
    }
    let st = state(ctx);
    let no_handoff = !st.handoffs.iter().any(|h| h.get_str("from") == Some(sid));
    let ok = results.iter().all(|(_, ok, _)| *ok) && no_handoff;
    ctx.check(
        "R11-N2",
        ok,
        format!(
            "a={} b={} c={} no_handoff={no_handoff}",
            results[0].1, results[1].1, results[2].1
        ),
    );
}
