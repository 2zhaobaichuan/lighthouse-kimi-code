//! R03 子代理对账加固.

use serde_json::json;

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::*;
use crate::selftest::support::wire::agent_wire_path;

fn truncate(text: &str) -> String {
    text.chars().take(180).collect()
}

pub fn run(ctx: &mut Ctx) {
    r03_p1(ctx);
    r03_n1(ctx);
    r03_n2(ctx);
    r03_n3(ctx);
    r03_n4(ctx);
}

/// R03-P1: 3h-old marker + quiet wire (agent-0 mtime 3h old, no terminal) still blocks.
pub fn r03_p1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r03p1-proj");
    let sid = "r_l09_r03p1";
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
    let args = with_extra(
        switch_args(sid, "R03-P1 旧标记阻断"),
        json!({"dry_run": true}),
    );
    let result = call_switch_recorded(ctx, 3001, sid, &args);
    let ok = result.is_error && result.text.contains("子代理");
    ctx.check("R03-P1", ok, truncate(&result.text));
}

/// R03-N1 (first negative): 3h-old marker + quiet wire + pending main-wire Agent call blocks
/// both with the marker and after the marker is cleared.
pub fn r03_n1(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r03n1-proj");
    let sid = "r_l09_r03n1";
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
    append_agent_call(ctx, sid, "call_r03n1", old, None, None, false);

    let args = with_extra(switch_args(sid, "R03-N1 第一段"), json!({"dry_run": true}));
    let first = call_switch_recorded(ctx, 3002, sid, &args);
    let seg1 = first.is_error && first.text.contains("子代理");

    mutate_state(ctx, |s| {
        if let Some(sess) = s.sessions.get_mut(sid) {
            sess.subagents.clear();
        }
    });
    let subs = context_status_subagents(ctx, sid);
    let subs_ok = !subs.is_empty() && has_child_reference(&subs, "call_r03n1");
    let args2 = with_extra(switch_args(sid, "R03-N1 第二段"), json!({"dry_run": true}));
    let second = call_switch_recorded(ctx, 3003, sid, &args2);
    let seg2 = second.is_error && second.text.contains("子代理");
    ctx.check(
        "R03-N1",
        seg1 && subs_ok && seg2,
        format!(
            "seg1={seg1} subs={subs:?} seg2={seg2} first={} second={}",
            truncate(&first.text),
            truncate(&second.text)
        ),
    );
}

/// R03-N2: 3h-old marker + complete terminal evidence reclaims the marker, records
/// subagent_last_seen and lets the dry-run switch pass.
pub fn r03_n2(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r03n2-proj");
    let sid = "r_l09_r03n2";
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
    write_agent_lifecycle(ctx, sid, "agent-0", old, Some("completed"));
    append_agent_call(
        ctx,
        sid,
        "call_r03n2",
        old,
        Some("completed"),
        Some("agent-0"),
        false,
    );

    let subs = context_status_subagents(ctx, sid);
    let raw = raw_state(ctx);
    let raw_subagents_empty = raw["sessions"][sid]["subagents"]
        .as_object()
        .map(|m| m.is_empty())
        .unwrap_or(false);
    let last_seen_ok = raw["sessions"][sid]["subagent_last_seen"]
        .as_f64()
        .map(|n| n > 0.0)
        .unwrap_or(false);
    let args = with_extra(
        switch_args(sid, "R03-N2 回收后放行"),
        json!({"dry_run": true}),
    );
    let result = call_switch_recorded(ctx, 3004, sid, &args);
    let ok = subs.is_empty() && raw_subagents_empty && last_seen_ok && !result.is_error;
    ctx.check(
        "R03-N2",
        ok,
        format!(
            "subs={subs:?} raw_empty={raw_subagents_empty} last_seen={last_seen_ok} switch={}",
            truncate(&result.text)
        ),
    );
}

/// R03-N3: half evidence blocks in both sub-scenarios (unknown parse error; terminal older
/// than latest_start), and markers are never deleted.
pub fn r03_n3(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r03n3-proj");
    let sid = "r_l09_r03n3";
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
    let main_wire = agent_wire_path(&ctx.home, sid, "main");
    let _ = std::fs::write(&main_wire, "");

    // (a) unknown: corrupt half line at the end of agent-0 wire
    write_agent_lifecycle(ctx, sid, "agent-0", old, None);
    let agent_wire = agent_wire_path(&ctx.home, sid, "agent-0");
    {
        use std::io::Write as _;
        if let Ok(mut handle) = std::fs::OpenOptions::new().append(true).open(&agent_wire) {
            let _ = handle.write_all(b"{\"type\":");
        }
    }
    let args_a = with_extra(
        switch_args(sid, "R03-N3 a unknown"),
        json!({"dry_run": true}),
    );
    let result_a = call_switch_recorded(ctx, 3005, sid, &args_a);
    let marker_a = raw_state(ctx)["sessions"][sid]["subagents"]["coder"].is_object();
    let seg_a = result_a.is_error && result_a.text.contains("子代理") && marker_a;

    // (b) terminal younger than latest_start, complete main wire (empty)
    write_agent_lifecycle(ctx, sid, "agent-0", old - 60_000, Some("completed"));
    let _ = std::fs::write(&main_wire, "");
    let args_b = with_extra(
        switch_args(sid, "R03-N3 b terminal too old"),
        json!({"dry_run": true}),
    );
    let result_b = call_switch_recorded(ctx, 3006, sid, &args_b);
    let marker_b = raw_state(ctx)["sessions"][sid]["subagents"]["coder"].is_object();
    let seg_b = result_b.is_error && result_b.text.contains("子代理") && marker_b;

    ctx.check(
        "R03-N3",
        seg_a && seg_b,
        format!(
            "a={seg_a} b={seg_b} ta={} tb={}",
            truncate(&result_a.text),
            truncate(&result_b.text)
        ),
    );
}

/// R03-N4: legacy unparseable marker (no started_at) stays blocking and survives load.
pub fn r03_n4(ctx: &mut Ctx) {
    let project = new_project(ctx, "r-l09-r03n4-proj");
    let sid = "r_l09_r03n4";
    register_session(ctx, sid, &project);
    mutate_state(ctx, |s| {
        if let Some(sess) = s.sessions.get_mut(sid) {
            let mut subs = serde_json::Map::new();
            subs.insert("legacy".into(), json!({}));
            sess.subagents = subs;
        }
    });
    let subs = context_status_subagents(ctx, sid);
    let subs_ok = !subs.is_empty();
    let args = with_extra(
        switch_args(sid, "R03-N4 legacy 标记阻断"),
        json!({"dry_run": true}),
    );
    let result = call_switch_recorded(ctx, 3007, sid, &args);
    let blocked = result.is_error && result.text.contains("子代理");
    let _loaded = state(ctx);
    let raw = raw_state(ctx);
    let legacy_kept = raw["sessions"][sid]["subagents"]["legacy"].is_object();
    ctx.check(
        "R03-N4",
        subs_ok && blocked && legacy_kept,
        format!(
            "subs={subs:?} blocked={blocked} kept={legacy_kept} text={}",
            truncate(&result.text)
        ),
    );
}
