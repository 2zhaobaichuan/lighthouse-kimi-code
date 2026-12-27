use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::subagents::{reconcile_subagent_markers, running_subagents};
use lh_core::{Paths, Session, State};
use serde_json::{Value, json};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct Fx {
    root: PathBuf,
    paths: Paths,
    sid: String,
    sdir: PathBuf,
}
impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Fx {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "lh-r20-core-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let home = root.join("home");
        let sdir = home.join("sessions/wd_test").join("session_r20_dedup");
        fs::create_dir_all(sdir.join("agents/main")).unwrap();
        fs::write(sdir.join("state.json"), b"{\"agents\":{}}\n").unwrap();
        Self {
            paths: Paths::new(&home),
            root,
            sid: "session_r20_dedup".to_string(),
            sdir,
        }
    }

    fn append_main(&self, v: &Value) {
        let p = self.sdir.join("agents/main/wire.jsonl");
        let mut s = fs::read_to_string(&p).unwrap_or_default();
        s.push_str(&format!("{}\n", v));
        fs::write(p, s).unwrap();
    }

    fn write_agent(&self, aid: &str, lines: &[Value]) {
        let p = self.sdir.join("agents").join(aid).join("wire.jsonl");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let s = lines
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(p, format!("{s}\n")).unwrap();
    }

    fn spawn_real(&self, call_id: &str, aid: &str, name: &str, bg: bool, t0: i64) {
        self.append_main(&json!({
            "type": "context.append_loop_event", "agentId": "main", "time": t0 - 2,
            "event": {"type": "tool.call", "toolCallId": call_id, "name": "Agent", "args": {"subagent_type": name, "run_in_background": bg, "prompt": "t"}}
        }));
        self.append_main(&json!({
            "type": "subagent.spawned", "subagentId": aid, "subagentName": name,
            "parentToolCallId": call_id, "runInBackground": bg, "time": t0
        }));
        self.write_agent(aid, &[
            json!({"type": "turn.prompt", "origin": {"kind": "system_trigger", "name": "subagent"}, "time": t0 + 2}),
        ]);
    }
}

#[test]
fn r20_real_host_single_subagent_not_tripled_across_three_namespaces() {
    let fx = Fx::new("single");
    let t0 = now_ms() - 1_000;
    fx.spawn_real(
        "tool_SNohxvzzuNjNC2MEW3zuKOTF",
        "agent-0",
        "explore",
        false,
        t0,
    );
    let mut sess = Session::default();
    sess.subagents
        .insert("explore".to_string(), json!({"started_at": t0, "count": 1}));

    let all = running_subagents(&fx.paths, &fx.sid, Some(&sess), now_ms());
    assert_eq!(
        all.len(),
        1,
        "1 real subagent must produce exactly 1 entry, got {all:?}"
    );
    assert_eq!(all[0].agent_id, "agent-0");

    let mut st = State::empty();
    st.sessions.insert(fx.sid.clone(), sess);
    let excl = lh_core::running_subagent_ids_excluding_call(
        &fx.paths,
        &mut st,
        &fx.sid,
        Some("tool_SNohxvzzuNjNC2MEW3zuKOTF"),
    )
    .unwrap();
    assert_eq!(
        excl,
        vec!["agent-0".to_string()],
        "excluding own call id must not resurrect explore/call placeholders: {excl:?}"
    );
}

#[test]
fn r20_two_parallel_same_type_subagents_count_two_and_clear_on_end() {
    let fx = Fx::new("two");
    let t0 = now_ms() - 2_000;
    fx.spawn_real("call_a", "agent-10", "coder", true, t0);
    fx.spawn_real("call_b", "agent-11", "coder", true, t0 + 20);
    let mut sess = Session::default();
    sess.subagents.insert(
        "coder".to_string(),
        json!({"started_at": t0 + 20, "count": 2}),
    );

    let running = running_subagents(&fx.paths, &fx.sid, Some(&sess), now_ms());
    let mut ids: Vec<String> = running.iter().map(|m| m.agent_id.clone()).collect();
    ids.sort();
    assert_eq!(
        ids,
        vec!["agent-10".to_string(), "agent-11".to_string()],
        "2 same-type subagents must not become 3+ entries: {running:?}"
    );

    for (cid, aid, t) in [
        ("call_a", "agent-10", t0 + 500),
        ("call_b", "agent-11", t0 + 600),
    ] {
        let res = json!({"type": "tool.result", "toolCallId": cid, "result": {"output": format!("agent_id: {aid}\nstatus: running\n")}});
        let rec = json!({"type": "context.append_loop_event", "agentId": "main", "time": t + 5, "event": res});
        fx.append_main(&rec);
        fx.write_agent(aid, &[
            json!({"type": "turn.prompt", "origin": {"kind": "system_trigger", "name": "subagent"}, "time": t - 400}),
            json!({"type": "prompt.completed", "reason": "completed", "time": t}),
            json!({"type": "turn.ended", "reason": "completed", "time": t + 1}),
        ]);
    }
    let mut st = State::empty();
    st.sessions.insert(fx.sid.clone(), sess);
    let _ = reconcile_subagent_markers(&fx.paths, &mut st, &fx.sid, now_ms());
    let after_clean = running_subagents(&fx.paths, &fx.sid, st.sessions.get(&fx.sid), now_ms());
    assert!(
        after_clean.is_empty(),
        "ended subagents must not remain running after reconcile: {after_clean:?}"
    );
}

#[test]
fn r20_same_id_marker_keeps_foreground_metadata_and_post_skips() {
    let fx = Fx::new("fgmark");
    let t0 = now_ms() - 1_000;
    fx.spawn_real("call_fg", "agent-fg", "explore", false, t0);
    let mut sess = Session::default();
    sess.subagents.insert(
        "agent-fg".to_string(),
        json!({"started_at": t0, "count": 1}),
    );
    let mut st = State::empty();
    st.sessions.insert(fx.sid.clone(), sess);
    let units = lh_core::subagents::running_subagent_units_excluding_call(
        &fx.paths, &mut st, &fx.sid, None,
    )
    .unwrap();
    assert_eq!(units.len(), 1, "same real ID must merge once: {units:?}");
    assert!(
        units[0].linked_call_foreground,
        "same-ID marker must not erase foreground flag: {units:?}"
    );
}

#[test]
fn r20_incomplete_wire_and_stale_marker_count_preserve_true_running_count() {
    let fx = Fx::new("partial");
    let t = now_ms() - 2_000;
    fx.append_main(&json!({"type": "context.append_loop_event", "agentId": "main", "time": t, "event": {"type": "tool.call", "toolCallId": "call_known", "name": "Agent", "args": {"subagent_type": "coder", "run_in_background": true, "prompt": "t"}}}));
    let mut s = fs::read_to_string(fx.sdir.join("agents/main/wire.jsonl")).unwrap();
    s.push_str("{\"type\":\"context.append_loop_event\",\"event\":{\"type\":\"tool.call\"\n");
    fs::write(fx.sdir.join("agents/main/wire.jsonl"), s).unwrap();
    let mut sess = Session::default();
    sess.subagents
        .insert("coder".to_string(), json!({"started_at": t, "count": 2}));
    let partial = running_subagents(&fx.paths, &fx.sid, Some(&sess), now_ms());
    assert_eq!(
        partial.len(),
        2,
        "unparsed second start must retain uncovered marker slot: {partial:?}"
    );

    let fx2 = Fx::new("stalecnt");
    fx2.spawn_real("call_a", "agent-a", "coder", true, t);
    fx2.spawn_real("call_b", "agent-b", "coder", true, t + 10);
    fx2.write_agent("agent-a", &[
        json!({"type": "turn.prompt", "origin": {"kind": "system_trigger", "name": "subagent"}, "time": t}),
        json!({"type": "prompt.completed", "reason": "completed", "time": t + 100}),
        json!({"type": "turn.ended", "reason": "completed", "time": t + 101}),
    ]);
    let mut sess2 = Session::default();
    sess2.subagents.insert(
        "coder".to_string(),
        json!({"started_at": t + 10, "count": 2}),
    );
    let left = running_subagents(&fx2.paths, &fx2.sid, Some(&sess2), now_ms());
    let ids: Vec<&str> = left.iter().map(|m| m.agent_id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["agent-b"],
        "ended sibling must not be resurrected by stale marker count: {left:?}"
    );
}

#[test]
fn r20_excluded_swarm_and_window_direction_slots() {
    let fx = Fx::new("swarmex");
    let t = now_ms() - 2_000;
    fx.append_main(&json!({"type": "context.append_loop_event", "agentId": "main", "time": t, "event": {"type": "tool.call", "toolCallId": "call_swarm", "name": "AgentSwarm", "args": {"subagent_type": "coder", "run_in_background": true, "prompt": "t"}}}));
    for (aid, off) in [("agent-a", 1), ("agent-b", 2)] {
        fx.append_main(&json!({"type": "subagent.spawned", "subagentId": aid, "subagentName": "coder", "parentToolCallId": "call_swarm", "runInBackground": true, "time": t + off}));
        fx.write_agent(aid, &[
            json!({"type": "turn.prompt", "origin": {"kind": "system_trigger", "name": "subagent"}, "time": t + off + 1}),
            json!({"type": "prompt.completed", "reason": "completed", "time": t + 100}),
            json!({"type": "turn.ended", "reason": "completed", "time": t + 101}),
        ]);
    }
    let mut sess = Session::default();
    sess.subagents.insert(
        "coder".to_string(),
        json!({"started_at": t + 5, "count": 2}),
    );
    let mut st = State::empty();
    st.sessions.insert(fx.sid.clone(), sess);
    let ex = lh_core::running_subagent_ids_excluding_call(
        &fx.paths,
        &mut st,
        &fx.sid,
        Some("call_swarm"),
    )
    .unwrap();
    assert!(
        ex.is_empty(),
        "excluded 2-spawn terminal swarm consumed only one slot: {ex:?}"
    );

    let now = now_ms();
    for (tag, marker_at, call_at, want_len) in [
        ("later", now - 200_000, now - 1_000, 1usize),
        ("older121", now, now - 121_000, 1usize),
        ("inwin", now - 10_000, now - 12_000, 0usize),
    ] {
        let f = Fx::new(tag);
        f.append_main(&json!({"type": "context.append_loop_event", "agentId": "main", "time": call_at, "event": {"type": "tool.call", "toolCallId": "c1", "name": "Agent", "args": {"subagent_type": "coder", "run_in_background": true, "prompt": "t"}}}));
        f.append_main(&json!({"type": "subagent.spawned", "subagentId": "a1", "subagentName": "coder", "parentToolCallId": "c1", "runInBackground": true, "time": call_at + 1}));
        f.write_agent("a1", &[
            json!({"type": "turn.prompt", "origin": {"kind": "system_trigger", "name": "subagent"}, "time": call_at + 2}),
            json!({"type": "prompt.completed", "reason": "completed", "time": call_at + 500}),
            json!({"type": "turn.ended", "reason": "completed", "time": call_at + 501}),
        ]);
        let mut s = Session::default();
        s.subagents.insert(
            "coder".to_string(),
            json!({"started_at": marker_at, "count": 1}),
        );
        let r = running_subagents(&f.paths, &f.sid, Some(&s), now);
        assert_eq!(r.len(), want_len, "window slot mismatch for {tag}: {r:?}");
    }
}

#[test]
fn r20_excluded_background_swarm_keeps_live_linked_without_wires() {
    let fx = Fx::new("excl-live-swarm");
    let t = now_ms() - 1_000;
    fx.append_main(&json!({"type": "context.append_loop_event", "agentId": "main", "time": t, "event": {"type": "tool.call", "toolCallId": "call_sw", "name": "AgentSwarm", "args": {"subagent_type": "coder", "run_in_background": true, "prompt": "t"}}}));
    for (aid, off) in [("agent-la", 1), ("agent-lb", 2)] {
        fx.append_main(&json!({"type": "subagent.spawned", "subagentId": aid, "subagentName": "coder", "parentToolCallId": "call_sw", "runInBackground": true, "time": t + off}));
    }
    let mut sess = Session::default();
    sess.subagents.insert(
        "coder".to_string(),
        json!({"started_at": t + 3, "count": 2}),
    );
    let mut st = State::empty();
    st.sessions.insert(fx.sid.clone(), sess);
    let mut ids =
        lh_core::running_subagent_ids_excluding_call(&fx.paths, &mut st, &fx.sid, Some("call_sw"))
            .unwrap();
    ids.sort();
    assert_eq!(
        ids,
        vec!["agent-la".to_string(), "agent-lb".to_string()],
        "excluding parent swarm call must not hide live linked spawns: {ids:?}"
    );

    let fx2 = Fx::new("excl-half-swarm");
    fx2.append_main(&json!({"type": "context.append_loop_event", "agentId": "main", "time": t, "event": {"type": "tool.call", "toolCallId": "call_sw2", "name": "AgentSwarm", "args": {"subagent_type": "coder", "run_in_background": true, "prompt": "t"}}}));
    fx2.append_main(&json!({"type": "subagent.spawned", "subagentId": "agent-done", "subagentName": "coder", "parentToolCallId": "call_sw2", "runInBackground": true, "time": t + 1}));
    fx2.append_main(&json!({"type": "subagent.spawned", "subagentId": "agent-still", "subagentName": "coder", "parentToolCallId": "call_sw2", "runInBackground": true, "time": t + 2}));
    fx2.write_agent("agent-done", &[
        json!({"type": "turn.prompt", "origin": {"kind": "system_trigger", "name": "subagent"}, "time": t + 2}),
        json!({"type": "prompt.completed", "reason": "completed", "time": t + 50}),
        json!({"type": "turn.ended", "reason": "completed", "time": t + 51}),
    ]);
    let mut sess2 = Session::default();
    sess2.subagents.insert(
        "coder".to_string(),
        json!({"started_at": t + 3, "count": 2}),
    );
    let mut st2 = State::empty();
    st2.sessions.insert(fx2.sid.clone(), sess2);
    let ids2 = lh_core::running_subagent_ids_excluding_call(
        &fx2.paths,
        &mut st2,
        &fx2.sid,
        Some("call_sw2"),
    )
    .unwrap();
    assert_eq!(
        ids2,
        vec!["agent-still".to_string()],
        "only ended linked id is settled; live sibling without wire stays: {ids2:?}"
    );
}

#[test]
fn r20_same_terminal_id_linked_from_two_calls_settles_one_slot() {
    let fx = Fx::new("dup-ended-id");
    let t = now_ms() - 2_000;
    for (cid, off) in [("call-d1", 0), ("call-d2", 2)] {
        fx.append_main(&json!({"type": "context.append_loop_event", "agentId": "main", "time": t + off, "event": {"type": "tool.call", "toolCallId": cid, "name": "Agent", "args": {"subagent_type": "coder", "run_in_background": true, "prompt": "t"}}}));
        fx.append_main(&json!({"type": "subagent.spawned", "subagentId": "agent-shared", "subagentName": "coder", "parentToolCallId": cid, "runInBackground": true, "time": t + off + 1}));
    }
    fx.write_agent("agent-shared", &[
        json!({"type": "turn.prompt", "origin": {"kind": "system_trigger", "name": "subagent"}, "time": t + 4}),
        json!({"type": "prompt.completed", "reason": "completed", "time": t + 100}),
        json!({"type": "turn.ended", "reason": "completed", "time": t + 101}),
    ]);
    let mut sess = Session::default();
    sess.subagents.insert(
        "coder".to_string(),
        json!({"started_at": t + 5, "count": 2}),
    );
    let running = running_subagents(&fx.paths, &fx.sid, Some(&sess), now_ms());
    assert_eq!(
        running.len(),
        1,
        "unique ended ID must settle once: {running:?}"
    );
    assert_eq!(running[0].agent_id, "coder");
}
