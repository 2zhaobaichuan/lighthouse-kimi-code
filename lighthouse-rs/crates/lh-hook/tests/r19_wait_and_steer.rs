use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::steer_common::{SteerTransport, TransportResult};
use lh_core::{
    Paths, UpdateOptions, load_config, load_state, register_session, running_subagent_ids,
    update_state,
};
use lh_hook::boss_req_steer::{BossReqSteerOutcome, run_boss_req_steer_with_transport};
use lh_hook::l15_guard::{l15_subagent_counts, subagents_active_for_l15};
use lh_hook::subagent_wait::{
    WaitSteerOutcome, is_subagent_wait_whitelisted, post_tool_wait_intervention_with_transport,
    run_wait_steer_with_transport,
};
use serde_json::{Value, json};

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

#[derive(Default)]
struct MockTransport {
    posts: RefCell<Vec<Value>>,
}
impl SteerTransport for MockTransport {
    fn get(&self, _p: &str, _t: u64) -> TransportResult {
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
        }
    }
    fn post_json(&self, _p: &str, body: &Value, _t: u64) -> TransportResult {
        self.posts.borrow_mut().push(body.clone());
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0})),
        }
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
            "lh-r19-hook-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let home = root.join("home");
        let project = root.join("proj");
        fs::create_dir_all(home.join("lighthouse")).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(home.join("config.toml"), "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n").unwrap();
        let paths = Paths::new(&home);
        fs::write(&paths.config_file, json!({"launch": "none", "model_limit": 100_000, "threshold": 0.5, "governance_enabled": true}).to_string()).unwrap();
        let sid = format!("session_r19h_{tag}");
        let gid = format!("goal_r19h_{tag}");
        let session_dir = home.join("sessions/wd_test").join(&sid);
        fs::create_dir_all(session_dir.join("agents/main")).unwrap();
        fs::write(session_dir.join("state.json"), json!({"id": sid.as_str(), "cwd": project.to_string_lossy(), "createdAt": now_ms(), "updatedAt": now_ms(), "agents": {}}).to_string()).unwrap();
        fs::write(session_dir.join("agents/main/wire.jsonl"), b"").unwrap();
        let prj = project.to_string_lossy().to_string();
        let ap = project.join("archive.md").to_string_lossy().to_string();
        fs::write(&ap, "# 档案\n").unwrap();
        let (p2, sid_s, gid_s, prj_s, ap_s) = (
            paths.clone(),
            sid.clone(),
            gid.clone(),
            prj.clone(),
            ap.clone(),
        );
        update_state(&paths, &UpdateOptions::default(), move |s| {
            register_session(
                s,
                &p2,
                &sid_s,
                Some(&prj_s),
                "session-start",
                "disk",
                now_ms(),
            )
            .unwrap();
            if let Some(sess) = s.sessions.get_mut(&sid_s) {
                sess.set_extra("goal_id", Value::String(gid_s.clone()));
                sess.set_extra("goal_archive", Value::String(ap_s.clone()));
                sess.set_extra("id_announced", Value::Bool(true));
            }
            let g = s.goals.entry(gid_s.clone()).or_default();
            g.fields.insert("id".into(), Value::String(gid_s.clone()));
            g.fields
                .insert("status".into(), Value::String("active".into()));
            g.fields.insert("project_root".into(), Value::String(prj_s));
            g.fields.insert("archive_path".into(), Value::String(ap_s));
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

    fn write_agent(&self, aid: &str, lines: &[Value]) {
        let p = self.session_dir.join("agents").join(aid).join("wire.jsonl");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let text = lines
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(
            p,
            if text.is_empty() {
                String::new()
            } else {
                format!("{text}\n")
            },
        )
        .unwrap();
    }

    fn append_main(&self, v: &Value) {
        let p = self.session_dir.join("agents/main/wire.jsonl");
        let mut cur = fs::read_to_string(&p).unwrap_or_default();
        cur.push_str(&format!("{}\n", v));
        fs::write(p, cur).unwrap();
    }

    fn main_tool_call(&self, tcid: &str, name: &str, args: Value) {
        self.append_main(&json!({"type": "context.append_loop_event", "agentId": "main", "time": now_ms(), "event": {"type": "tool.call", "toolCallId": tcid, "name": name, "args": args}}));
    }

    fn post(&self, tool: &str, tcid: &str, mock: &MockTransport) -> Option<lh_hook::HookOutcome> {
        let cfg = load_config(&self.paths).unwrap();
        let payload = json!({"session_id": self.sid, "tool_name": tool, "tool_call_id": tcid, "tool_output": "ok-result"});
        post_tool_wait_intervention_with_transport(
            &self.paths,
            &self.sid,
            &cfg,
            &payload,
            now_ms(),
            Some(mock),
        )
        .unwrap()
    }

    fn set_l15_last_steer(&self, at_ms: i64) {
        let sid = self.sid.clone();
        update_state(&self.paths, &UpdateOptions::default(), move |s| {
            if let Some(sess) = s.sessions.get_mut(&sid) {
                sess.set_extra("l15_last_steer_at", Value::from(at_ms));
            }
        })
        .unwrap()
        .unwrap();
    }

    fn write_real_boss_prompt(&self, text: &str) {
        self.append_main(&json!({"type": "turn.prompt", "agentId": "main", "input": [{"type": "text", "text": text}], "origin": {"kind": "user", "clientMetadata": [{"display_text": text}]}, "time": now_ms(), "promptId": format!("p_{}", now_ms()), "trigger": "normal", "turnId": 1}));
    }
}

fn sub_meta() -> Value {
    json!({"type": "sub", "parentAgentId": "main", "labels": {"parentAgentId": "main", "profileName": "coder"}})
}
fn sub_prompt(t: i64) -> Value {
    json!({"type": "turn.prompt", "agentId": "x", "input": [{"type": "text", "text": "sub task"}], "origin": {"kind": "system_trigger", "name": "subagent"}, "time": t})
}

#[test]
fn r19_h01_post_tool_wait_zero_intervention_for_btw_phantom() {
    let fx = Fx::new("wait-btw");
    let now = now_ms();
    fx.write_agent("agent-55", &[
        json!({"type": "profile.bind", "profileName": "agent", "time": now - 1000}),
        json!({"type": "turn.prompt", "input": [{"type": "text", "text": "这不是灯塔协议bug对吧？"}], "origin": {"kind": "user"}, "time": now - 100}),
    ]);
    fx.main_tool_call("tc_bash_btw", "Bash", json!({"command": "ls"}));
    let mock = MockTransport::default();
    let out = fx.post("Bash", "tc_bash_btw", &mock);
    assert!(
        out.is_none(),
        "btw agent-55 must not trigger subagent wait intervention, got {out:?}"
    );
    assert!(
        mock.posts.borrow().is_empty(),
        "no steer POST for btw phantom"
    );
    let mut st = load_state(&fx.paths).unwrap();
    assert!(
        running_subagent_ids(&fx.paths, &mut st, &fx.sid)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn r19_h02_foreground_agent_own_post_no_self_trigger() {
    let fx = Fx::new("fg-self");
    fx.set_host_agents(json!({"agent-53": sub_meta()}));
    let now = now_ms();
    fx.write_agent(
        "agent-53",
        &[
            sub_prompt(now - 5_000),
            json!({"type": "turn.ended", "reason": "completed", "time": now - 200}),
            json!({"type": "prompt.completed", "reason": "completed", "time": now - 199}),
        ],
    );
    // Foreground Agent tool.call in main wire, tool.result NOT yet appended (PostToolUse order).
    fx.main_tool_call("tool_fg_self", "Agent", json!({"subagent_type": "coder", "run_in_background": false, "prompt": "review", "description": "d"}));
    let mock = MockTransport::default();
    let out = fx.post("Agent", "tool_fg_self", &mock);
    assert!(
        out.is_none(),
        "Agent's own PostToolUse must not treat its unlanded tool.result as a running subagent: {out:?}"
    );
    assert!(
        mock.posts.borrow().is_empty(),
        "zero steer from Agent self-trigger"
    );
}

#[test]
fn r19_h03_real_running_subagent_still_intervenes_non_whitelist_post() {
    let fx = Fx::new("real-guard");
    fx.set_host_agents(json!({"agent-60": sub_meta()}));
    fx.write_agent("agent-60", &[sub_prompt(now_ms() - 1_000)]);
    fx.main_tool_call(
        "tc_main_bash_real",
        "Bash",
        json!({"command": "cargo test"}),
    );
    let mock = MockTransport::default();
    let out = fx
        .post("Bash", "tc_main_bash_real", &mock)
        .expect("real running subagent must still intervene");
    assert_eq!(out.exit_code, 0);
    assert_eq!(mock.posts.borrow().len(), 1, "one steer POST sent to main");
    assert_eq!(mock.posts.borrow()[0]["agent_id"], json!("main"));
    let body_text = mock.posts.borrow()[0]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(
        body_text.contains("agent-60") && body_text.contains("子代理等待保护"),
        "steer guidance names real subagent: {body_text}"
    );
}

#[test]
fn r19_h04_select_tools_whitelisted_and_never_intervened() {
    assert!(
        is_subagent_wait_whitelisted("select_tools"),
        "select_tools must be whitelisted"
    );
    assert!(is_subagent_wait_whitelisted("Select_Tools"));
    assert!(
        !is_subagent_wait_whitelisted("mcp__evil__select_tools"),
        "external MCP server named select_tools not whitelisted"
    );

    let fx = Fx::new("select-tools");
    fx.set_host_agents(json!({"agent-60": sub_meta()}));
    fx.write_agent("agent-60", &[sub_prompt(now_ms() - 1_000)]);
    fx.main_tool_call(
        "tc_select_tools",
        "select_tools",
        json!({"names": ["TaskOutput"]}),
    );
    let mock = MockTransport::default();
    let out = fx.post("select_tools", "tc_select_tools", &mock);
    assert!(
        out.is_none() && mock.posts.borrow().is_empty(),
        "loading tool schemas while waiting must not be shamed"
    );
}

#[test]
fn r19_h05_l15_subagent_counts_ignores_btw_but_counts_real_subagents() {
    let fx = Fx::new("l15-cnt");
    let now = now_ms();
    fx.write_agent("agent-55", &[
        json!({"type": "profile.bind", "profileName": "agent", "time": now - 500}),
        json!({"type": "context.append_message", "message": {"role": "user", "content": [], "origin": {"kind": "injection", "variant": "btw"}}, "time": now - 400}),
        json!({"type": "turn.prompt", "input": [{"type": "text", "text": "bug修复还顺利吗"}], "origin": {"kind": "user"}, "time": now - 100}),
    ]);
    let st = load_state(&fx.paths).unwrap();
    let counts = l15_subagent_counts(&fx.paths, &fx.sid, st.sessions.get(&fx.sid), now);
    assert_eq!(
        counts,
        (0, 0, 0),
        "btw wire must not count in l15_subagent_counts, got {counts:?}"
    );
    assert!(!subagents_active_for_l15(counts.0, counts.1, counts.2));

    fx.set_host_agents(json!({"agent-53": sub_meta()}));
    fx.write_agent("agent-53", &[sub_prompt(now - 100)]);
    let st2 = load_state(&fx.paths).unwrap();
    let c2 = l15_subagent_counts(&fx.paths, &fx.sid, st2.sessions.get(&fx.sid), now);
    assert!(
        subagents_active_for_l15(c2.0, c2.1, c2.2),
        "real subagent still suppresses L15 switch steer: {c2:?}"
    );
}

#[test]
fn r19_h06_wait_steer_yields_to_recent_l15_then_recovers() {
    let t0 = now_ms();
    let fx = Fx::new("yield-wait");
    fx.set_l15_last_steer(t0 - 1_000);
    let mock = MockTransport::default();
    let o1 = run_wait_steer_with_transport(&fx.paths, &fx.sid, t0, "guide-a", &mock);
    assert_eq!(
        o1,
        WaitSteerOutcome::SkippedThrottled,
        "wait steer must yield when L15 steered 1s ago"
    );
    assert!(mock.posts.borrow().is_empty());
    let o2 = run_wait_steer_with_transport(&fx.paths, &fx.sid, t0 + 12_000, "guide-b", &mock);
    assert_eq!(
        o2,
        WaitSteerOutcome::SentOk,
        "after L15 gap window wait steer sends"
    );
    assert_eq!(mock.posts.borrow().len(), 1);
    let o3 = run_wait_steer_with_transport(&fx.paths, &fx.sid, t0 + 13_000, "guide-c", &mock);
    assert_eq!(
        o3,
        WaitSteerOutcome::SkippedThrottled,
        "own 12s sidecar throttle preserved"
    );
    assert_eq!(mock.posts.borrow().len(), 1);
}

#[test]
fn r19_h07_boss_req_steer_yields_to_recent_l15_steer_then_retries() {
    let t0 = now_ms();
    let fx2 = Fx::new("yield-boss");
    fx2.write_real_boss_prompt("老板的新开发要求：审查并修复反复出现的提醒");
    fx2.set_l15_last_steer(t0);
    let mock2 = MockTransport::default();
    let b1 = run_boss_req_steer_with_transport(&fx2.paths, &fx2.sid, t0 + 1_000, Some(&mock2));
    assert_ne!(
        b1,
        BossReqSteerOutcome::SentOk,
        "boss_req steer must yield when L15 just steered, got {b1:?}"
    );
    assert!(
        mock2.posts.borrow().is_empty(),
        "no colliding boss_req POST 133ms after L15"
    );
    let b2 = run_boss_req_steer_with_transport(&fx2.paths, &fx2.sid, t0 + 40_000, Some(&mock2));
    assert_eq!(
        b2,
        BossReqSteerOutcome::SentOk,
        "boss_req reminder retries and delivers after backoff, not lost"
    );
    assert_eq!(mock2.posts.borrow().len(), 1);
}
