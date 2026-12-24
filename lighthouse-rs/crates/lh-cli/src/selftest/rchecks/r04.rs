//! R04 终止证据路径.

use serde_json::json;

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::*;
use crate::selftest::support::wire::agent_wire_path;

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

pub fn run(ctx: &mut Ctx) {
    r04_p1(ctx);
    r04_n1(ctx);
}

/// R04-P1: no markers at all + complete terminal evidence → status reports none running and
/// the dry-run switch passes.
pub fn r04_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r04p1-proj");
    let sid = "r_l09_r04p1";
    register_session(ctx, sid, &project);
    let old = three_hours_ago();
    append_agent_call(
        ctx,
        sid,
        "call_r04p1",
        old,
        Some("completed"),
        Some("agent-0"),
        false,
    );
    write_agent_lifecycle(ctx, sid, "agent-0", old, Some("completed"));

    let subs = context_status_subagents(ctx, sid);
    let args = with_extra(
        switch_args(sid, "R04-P1 无 marker 完整证据"),
        json!({"dry_run": true}),
    );
    let result = call_switch_recorded(ctx, 3101, sid, &args);
    let ok = subs.is_empty() && !result.is_error;
    ctx.check(
        "R04-P1",
        ok,
        format!("subs={subs:?} switch={}", truncate(&result.text)),
    );
}

/// R04-N1: half evidence → no reclaim, no downgrade: expired marker stays on disk and blocks.
pub fn r04_n1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r04n1-proj");
    let sid = "r_l09_r04n1";
    mk_session_only(ctx, sid, &project);
    let old = three_hours_ago();
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "coder"}),
    );
    mutate_state(ctx, |s| {
        if let Some(sess) = s.sessions.get_mut(sid)
            && let Some(serde_json::Value::Object(m)) = sess.subagents.get_mut("coder")
        {
            m.insert("started_at".into(), json!(old));
        }
    });
    write_agent_lifecycle(ctx, sid, "agent-0", old, None);
    let wire = agent_wire_path(&ctx.home, sid, "agent-0");
    set_mtime_secs_ago(&wire, 3 * 3600);
    let main_wire = agent_wire_path(&ctx.home, sid, "main");
    let _ = std::fs::write(&main_wire, "");

    let subs = context_status_subagents(ctx, sid);
    let raw = raw_state(ctx);
    let marker_kept = raw["sessions"][sid]["subagents"]["coder"].is_object();
    let args = with_extra(
        switch_args(sid, "R04-N1 半截证据阻断"),
        json!({"dry_run": true}),
    );
    let result = call_switch_recorded(ctx, 3102, sid, &args);
    let ok = !subs.is_empty() && marker_kept && result.is_error && result.text.contains("子代理");
    ctx.check(
        "R04-N1",
        ok,
        format!(
            "subs={subs:?} kept={marker_kept} switch={}",
            truncate(&result.text)
        ),
    );
}
