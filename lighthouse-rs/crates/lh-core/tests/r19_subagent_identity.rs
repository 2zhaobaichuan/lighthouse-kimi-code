use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::subagents::{
    LifecycleState, inspect_subagent_termination, list_agent_wires, read_agent_call_proofs,
    read_agent_lifecycle, reconcile_subagent_markers, running_subagents,
};
use lh_core::{Paths, UpdateOptions, load_state, register_session, update_state};
use serde_json::{Map, Value, json};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct TempGuard(PathBuf);
impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Fx {
    _tmp: TempGuard,
    paths: Paths,
    sid: String,
    session_dir: PathBuf,
}

impl Fx {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "lh-r19-core-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let home = root.join("home");
        let project = root.join("proj");
        fs::create_dir_all(home.join("lighthouse")).unwrap();
        fs::create_dir_all(&project).unwrap();
        let paths = Paths::new(&home);
        fs::write(&paths.config_file, json!({"launch": "none"}).to_string()).unwrap();
        let sid = format!("session_r19_{tag}");
        let session_dir = home.join("sessions/wd_test").join(&sid);
        fs::create_dir_all(session_dir.join("agents/main")).unwrap();
        fs::write(session_dir.join("state.json"), json!({"id": sid.as_str(), "cwd": project.to_string_lossy(), "createdAt": now_ms(), "updatedAt": now_ms(), "agents": {}}).to_string()).unwrap();
        fs::write(session_dir.join("agents/main/wire.jsonl"), b"").unwrap();
        let prj = project.to_string_lossy().to_string();
        let sid_c = sid.clone();
        let p2 = paths.clone();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            register_session(
                s,
                &p2,
                &sid_c,
                Some(&prj),
                "session-start",
                "disk",
                now_ms(),
            )
            .unwrap();
        })
        .unwrap()
        .unwrap();
        Self {
            _tmp: TempGuard(root),
            paths,
            sid,
            session_dir,
        }
    }

    fn set_host_agents(&self, agents: Value) {
        let sp = self.session_dir.join("state.json");
        let mut v: Value = serde_json::from_str(&fs::read_to_string(&sp).unwrap()).unwrap();
        v["agents"] = agents;
        fs::write(sp, v.to_string()).unwrap();
    }

    fn write_wire(&self, aid: &str, lines: &[Value], raw_suffix: &str) -> PathBuf {
        let p = self.session_dir.join("agents").join(aid).join("wire.jsonl");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
        let mut s = if text.is_empty() {
            String::new()
        } else {
            format!("{}\n", text.join("\n"))
        };
        s.push_str(raw_suffix);
        fs::write(&p, s).unwrap();
        p
    }

    fn running(&self) -> Vec<String> {
        let st = load_state(&self.paths).unwrap();
        running_subagents(&self.paths, &self.sid, st.sessions.get(&self.sid), now_ms())
            .into_iter()
            .map(|m| m.agent_id)
            .collect()
    }
}

fn profile_bind(name: &str, t: i64) -> Value {
    json!({"type": "profile.bind", "agentId": "a", "profileName": name, "modelAlias": "test/m", "time": t})
}
fn prompt(t: i64, origin: Value) -> Value {
    json!({"type": "turn.prompt", "agentId": "a", "input": [{"type": "text", "text": "hi"}], "origin": origin, "time": t, "trigger": "normal", "turnId": 0})
}
fn sub_origin() -> Value {
    json!({"kind": "system_trigger", "name": "subagent"})
}
fn user_origin() -> Value {
    json!({"kind": "user", "clientMetadata": [{"display_text": "老板侧边追问"}]})
}
fn end_pair(t: i64) -> Vec<Value> {
    vec![
        json!({"type": "turn.ended", "agentId": "a", "turnId": 0, "reason": "completed", "time": t}),
        json!({"type": "prompt.completed", "agentId": "a", "promptId": "p1", "reason": "completed", "time": t + 1}),
    ]
}
fn btw_injection(t: i64) -> Value {
    json!({"type": "context.append_message", "agentId": "a", "message": {"role": "user", "content": [{"type": "text", "text": "side-channel rules"}], "origin": {"kind": "injection", "variant": "btw"}}, "time": t})
}
fn main_tool_call(tc: &str, name: &str, args: Value, t: i64) -> Value {
    json!({"type": "context.append_loop_event", "agentId": "main", "time": t, "event": {"type": "tool.call", "toolCallId": tc, "name": name, "args": args}})
}
fn main_tool_result(tc: &str, output: Value, t: i64) -> Value {
    json!({"type": "context.append_loop_event", "agentId": "main", "time": t, "event": {"type": "tool.result", "toolCallId": tc, "result": {"output": output, "isError": false}}})
}
fn sub_meta(profile: &str) -> Value {
    json!({"type": "sub", "parentAgentId": "main", "labels": {"parentAgentId": "main", "profileName": profile}})
}

#[test]
fn r19_01_btw_sidechannel_never_reported_running_even_on_followup() {
    let fx = Fx::new("btw-running");
    let now = now_ms();
    fx.set_host_agents(json!({"main": {"type": "main"}}));

    // Phase A: btw directory created, profileName="agent", copied history only, no live turn.prompt yet.
    fx.write_wire(
        "agent-55",
        &[
            profile_bind("agent", now - 50_000),
            btw_injection(now - 10_000),
            prompt(now - 9_000, user_origin()),
        ],
        "",
    );
    assert!(
        !fx.running().contains(&"agent-55".to_string()),
        "btw must not be running"
    );

    // Btw unregistered from state.json after close: wire still on disk, fresh follow-up prompt (resurrection case).
    let mut lines = vec![
        profile_bind("agent", now - 50_000),
        btw_injection(now - 9_000),
    ];
    lines.extend(end_pair(now - 20_000));
    lines.push(prompt(now - 5_000, user_origin()));
    fx.write_wire("agent-55", &lines, "");
    assert_eq!(
        fx.running(),
        Vec::<String>::new(),
        "btw follow-up turn.prompt must never resurrect subagents_running"
    );

    // Pre-first-turn btw (only copied history, profile.bind=agent, no turn.prompt yet) must also be excluded.
    fx.write_wire("agent-55", &[profile_bind("agent", now), json!({"type": "context.append_message", "agentId": "agent-55", "message": {"role": "user", "content": []}, "time": now})], "");
    assert!(
        fx.running().is_empty(),
        "fresh btw wire before first prompt must not be running"
    );

    // Registered btw in host state.json even carrying type:"sub" and parentAgentId:"main" (labels.btw="true") -> excluded.
    let mut reg = Map::new();
    reg.insert("main".to_string(), json!({"type": "main"}));
    reg.insert("agent-56".to_string(), json!({"type": "sub", "parentAgentId": "main", "forkedFrom": "main", "labels": {"btw": "true", "profileName": "agent", "parentAgentId": "main"}}));
    fx.set_host_agents(Value::Object(reg));
    fx.write_wire(
        "agent-56",
        &[profile_bind("agent", now), prompt(now, user_origin())],
        "",
    );
    assert!(
        fx.running().is_empty(),
        "registered labels.btw=true agent must not be running"
    );

    // Positive control: real fork-subagent (forkedFrom set, no btw label, subagent origin prompt) IS detected.
    let mut reg2 = Map::new();
    reg2.insert("agent-7".to_string(), json!({"type": "sub", "parentAgentId": "main", "forkedFrom": "main", "labels": {"parentAgentId": "main"}}));
    fx.set_host_agents(Value::Object(reg2));
    fx.write_wire(
        "agent-7",
        &[
            profile_bind("agent", now),
            prompt(now - 2_000, sub_origin()),
        ],
        "",
    );
    assert_eq!(
        fx.running(),
        vec!["agent-7".to_string()],
        "real fork-subagent must still be guarded"
    );
}

#[test]
fn r19_02_lifecycle_turn_prompt_and_btw_noise_not_blocking_marker_reconcile() {
    let fx = Fx::new("lc-reconcile");
    let now = now_ms();
    let t0 = now - 30_000;
    fx.set_host_agents(json!({"main": {"type": "main"}, "agent-53": sub_meta("coder")}));
    fx.write_wire(
        "agent-53",
        &[profile_bind("coder", t0), prompt(t0 + 10, sub_origin())],
        "",
    );
    let p53 = list_agent_wires(&fx.paths, &fx.sid)
        .into_iter()
        .find(|w| w.agent_id == "agent-53")
        .unwrap();
    let lc = read_agent_lifecycle(&p53);
    assert_eq!(
        lc.state,
        LifecycleState::Running,
        "open turn.prompt without terminal is Running, got {lc:?}"
    );
    assert_eq!(lc.last_start, (t0 + 10) as f64);
    assert!(
        fx.running().contains(&"agent-53".to_string()),
        "running real subagent must stay in running_subagents"
    );

    let sid = fx.sid.clone();
    update_state(&fx.paths, &UpdateOptions::default(), move |s| {
        if let Some(sess) = s.sessions.get_mut(&sid) {
            sess.subagents
                .insert("coder".to_string(), json!({"started_at": t0, "count": 1}));
        }
    })
    .unwrap()
    .unwrap();
    fx.write_wire(
        "agent-55",
        &[
            profile_bind("agent", now),
            btw_injection(now),
            prompt(now - 1_000, user_origin()),
        ],
        "",
    );
    let mut endlines = vec![profile_bind("coder", t0), prompt(t0 + 10, sub_origin())];
    endlines.extend(end_pair(now - 5_000));
    fx.write_wire("agent-53", &endlines, "");

    let proof = inspect_subagent_termination(&fx.paths, &fx.sid);
    assert_eq!(
        proof.agents.len(),
        1,
        "termination proof must only inspect real subagents, got {:?}",
        proof
            .agents
            .iter()
            .map(|a| a.agent_id.clone())
            .collect::<Vec<_>>()
    );
    assert!(proof.running.is_empty() && proof.unknown.is_empty() && !proof.pending);

    let mut state = load_state(&fx.paths).unwrap();
    let recovered = reconcile_subagent_markers(&fx.paths, &mut state, &fx.sid, now);
    assert_eq!(
        recovered,
        vec!["coder".to_string()],
        "stale coder marker reclaimed once real subagents ended despite btw noise"
    );
    assert!(state.sessions[&fx.sid].subagents.is_empty());
    assert!(
        running_subagents(&fx.paths, &fx.sid, state.sessions.get(&fx.sid), now).is_empty(),
        "in-memory reconciled session has empty running_subagents"
    );
    let p2 = fx.paths.clone();
    let sid2 = fx.sid.clone();
    update_state(&fx.paths, &UpdateOptions::default(), move |s| {
        let _ = reconcile_subagent_markers(&p2, s, &sid2, now);
    })
    .unwrap()
    .unwrap();
    assert!(
        fx.running().is_empty(),
        "persisted reconcile leaves disk-backed subagents_running empty despite btw noise"
    );
}

#[test]
fn r19_03_malformed_tail_stays_fail_closed_and_clean_turn_prompt_runs() {
    let fx = Fx::new("partial-line");
    fx.set_host_agents(json!({"agent-1": sub_meta("coder")}));
    fx.write_wire(
        "agent-1",
        &[profile_bind("coder", 1000), prompt(1100, sub_origin())],
        "",
    );
    let w0 = list_agent_wires(&fx.paths, &fx.sid)
        .into_iter()
        .find(|a| a.agent_id == "agent-1")
        .unwrap();
    let lc0 = read_agent_lifecycle(&w0);
    assert!(
        !lc0.parse_error && lc0.state == LifecycleState::Running,
        "clean v1.5 turn.prompt wire is Running: {lc0:?}"
    );

    // Contract pinned by recovery_2_4b t_116: unterminated malformed fragment fails closed (never reclaimed).
    fx.write_wire(
        "agent-1",
        &[profile_bind("coder", 1000), prompt(1100, sub_origin())],
        "{\"type\":",
    );
    let w = list_agent_wires(&fx.paths, &fx.sid)
        .into_iter()
        .find(|a| a.agent_id == "agent-1")
        .unwrap();
    let lc = read_agent_lifecycle(&w);
    assert!(
        lc.parse_error && lc.state == LifecycleState::Unknown,
        "malformed unterminated tail must fail closed parse_error=true: {lc:?}"
    );
    let sid = fx.sid.clone();
    update_state(&fx.paths, &UpdateOptions::default(), move |s| {
        if let Some(sess) = s.sessions.get_mut(&sid) {
            sess.subagents
                .insert("coder".to_string(), json!({"started_at": 1000, "count": 1}));
        }
    })
    .unwrap()
    .unwrap();
    let mut st = load_state(&fx.paths).unwrap();
    assert!(reconcile_subagent_markers(&fx.paths, &mut st, &fx.sid, now_ms()).is_empty());
    assert!(st.sessions[&fx.sid].subagents.contains_key("coder"));

    fs::write(&w.wire, format!("{}\nnot-json\n", json!({"type":"turn.prompt","time":1100,"origin":{"kind":"system_trigger","name":"subagent"}}))).unwrap();
    let w2 = list_agent_wires(&fx.paths, &fx.sid)
        .into_iter()
        .find(|a| a.agent_id == "agent-1")
        .unwrap();
    let lc2 = read_agent_lifecycle(&w2);
    assert!(
        lc2.parse_error && lc2.state == LifecycleState::Unknown,
        "newline-terminated bad line still fails closed: {lc2:?}"
    );
}

#[test]
fn r19_04_declared_agent_ids_not_polluted_by_summary_prose() {
    let fx = Fx::new("agent-ids");
    let now = now_ms();
    let t0 = now - 20_000;
    fx.set_host_agents(json!({"agent-1": sub_meta("coder")}));
    let out_str = "task_id: agent-a3ngji2j\nstatus: running\nagent_id: agent-1\nactual_subagent_type: coder\n\n[summary]\n报告里提到 agent-47 与 agent-88 的编号但都不是本次子代理\nagent_id: agent-47\nagent_id=agent-88";
    fs::write(
        fx.session_dir.join("agents/main/wire.jsonl"),
        format!(
            "{}\n{}\n",
            main_tool_call(
                "call_bg1",
                "Agent",
                json!({"subagent_type": "coder", "run_in_background": true}),
                t0
            ),
            main_tool_result("call_bg1", json!(out_str), t0 + 100)
        ),
    )
    .unwrap();
    let proofs = read_agent_call_proofs(&fx.paths, &fx.sid);
    assert_eq!(proofs.calls.len(), 1);
    assert_eq!(
        proofs.calls[0].result.as_ref().unwrap().agent_ids,
        vec!["agent-1".to_string()],
        "only declared agent_id header, not summary prose mentions"
    );

    // Array content parts output + JSON string with agent_id field inside object also handled cleanly.
    let parts = json!([{"type": "text", "text": "agent_id: agent-2\nstatus: running\n"}]);
    assert!(parts.is_array());
    fs::write(
        fx.session_dir.join("agents/main/wire.jsonl"),
        format!(
            "{}\n{}\n",
            main_tool_call("call_bg2", "Agent", json!({"run_in_background": true}), t0),
            main_tool_result("call_bg2", parts, t0 + 100)
        ),
    )
    .unwrap();
    let proofs2 = read_agent_call_proofs(&fx.paths, &fx.sid);
    assert_eq!(
        proofs2.calls[0].result.as_ref().unwrap().agent_ids,
        vec!["agent-2".to_string()]
    );

    // Background call completes via its own agent-1 terminal evidence even though prose mentioned an open btw agent-47.
    fs::write(
        fx.session_dir.join("agents/main/wire.jsonl"),
        format!(
            "{}\n{}\n",
            main_tool_call("call_bg1", "Agent", json!({"run_in_background": true}), t0),
            main_tool_result("call_bg1", json!(out_str), t0 + 100)
        ),
    )
    .unwrap();
    let mut a1lines = vec![profile_bind("coder", t0), prompt(t0, sub_origin())];
    a1lines.extend(end_pair(t0 + 200));
    fx.write_wire("agent-1", &a1lines, "");
    fx.write_wire(
        "agent-47",
        &[
            profile_bind("agent", t0),
            btw_injection(t0),
            prompt(t0 + 50, user_origin()),
        ],
        "",
    );
    let proof = inspect_subagent_termination(&fx.paths, &fx.sid);
    assert!(
        !proof.pending,
        "background call must not stay pending because summary mentioned other agent ids"
    );
}
