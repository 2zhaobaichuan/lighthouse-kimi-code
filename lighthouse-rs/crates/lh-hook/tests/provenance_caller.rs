use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::caller::{
    CallerMatcher, ProvenanceView, build_provenance_view, provenance_view_for,
    select_main_provenance,
};
use lh_core::continuation::tool_record_continuation_directive;
use lh_core::process::{CommandOutput, CommandSpec, Platform, Runner};
use lh_core::{
    Paths, SwitchRuntime, UpdateOptions, load_state, register_session, tool_defer_handoff,
    tool_record_intent_review, tool_request_window_switch_with, update_state,
};
use lh_hook::{HookOutcome, run_hook};
use serde_json::{Value, json};

#[path = "../../lh-core/tests/caller_fixture/mod.rs"]
mod caller_fixture;

const SID: &str = "session_prov_caller_test";
static SEQ: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::SeqCst)
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = next_seq();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-prov-r7-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Home {
    _tmp: TempDir,
    home: PathBuf,
    paths: Paths,
    project_str: String,
    gid: String,
    main_wire: PathBuf,
}

impl Home {
    fn new(tag: &str, cfg_extra: Value) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.0.clone();
        std::fs::create_dir_all(home.join("lighthouse")).unwrap();
        std::fs::create_dir_all(home.join("sessions").join("wd_test")).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n",
        )
        .unwrap();
        let mut cfg = json!({
            "launch": "none", "governance_enabled": true, "model_limit": 100_000,
            "threshold": 0.99, "reminder_step_pct": 5.0, "relay_require_context": false,
            "intent_gate": "ask",
        });
        if let Some(obj) = cfg_extra.as_object() {
            for (k, v) in obj {
                cfg[k] = v.clone();
            }
        }
        let paths = Paths::new(&home);
        std::fs::write(
            &paths.config_file,
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();

        let project = home.join("project");
        std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
        std::fs::write(project.join(".lighthouse").join("enabled"), "").unwrap();
        std::fs::write(project.join(lh_core::ARCHIVE_FILENAME), "# 测试档案\n").unwrap();
        let project_str = project.to_string_lossy().to_string();
        let gid = lh_core::default_goal_id(SID);
        let ap = lh_core::default_goal_archive(&project_str, &gid).unwrap();
        std::fs::create_dir_all(ap.parent().unwrap()).unwrap();
        std::fs::write(
            &ap,
            "# 目标档案\n\n- 工作线：toolchain\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- 完成后暂停\n\n## 四 进度快照\n### 下一步\n- 继续\n\n### 等待用户拍板\n- 无\n",
        )
        .unwrap();
        let ap_str = ap.to_string_lossy().to_string();

        let now = now_ms();
        let sdir = home.join("sessions").join("wd_test").join(SID);
        std::fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
        std::fs::write(
            sdir.join("state.json"),
            json!({"id":SID,"cwd":project_str,"createdAt":now,"updatedAt":now}).to_string(),
        )
        .unwrap();
        let main_wire = sdir.join("agents").join("main").join("wire.jsonl");
        std::fs::write(
            &main_wire,
            format!(
                "{}\n{}\n",
                json!({"type":"llm.request","modelAlias":"test/model","time":now - 100}),
                json!({"type":"token_counting.measured","tokens":1000,"time":now})
            ),
        )
        .unwrap();

        let p2 = paths.clone();
        let prj = project_str.clone();
        let gid_c = gid.clone();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            register_session(s, &p2, SID, Some(&prj), "session-start", "disk", now).unwrap();
            if let Some(sess) = s.sessions.get_mut(SID) {
                sess.set_extra("id_announced", Value::Bool(true));
                sess.set_extra("goal_id", Value::String(gid_c.clone()));
                sess.set_extra("goal_archive", Value::String(ap_str.clone()));
            }
            if let Some(g) = s.goals.get_mut(&gid_c) {
                g.fields
                    .insert("status".into(), Value::String("active".into()));
            }
        })
        .unwrap()
        .unwrap();

        Self {
            _tmp: tmp,
            home,
            paths,
            project_str,
            gid,
            main_wire,
        }
    }

    fn agent_wire(&self, agent: &str) -> PathBuf {
        self.home
            .join("sessions")
            .join("wd_test")
            .join(SID)
            .join("agents")
            .join(agent)
            .join("wire.jsonl")
    }

    fn append_wire(&self, agent: &str, rec: &Value) {
        caller_fixture::append_wire_line(&self.agent_wire(agent), rec);
    }

    /// Wire-only `tool.call` with NO Pre provenance (negative fixture).
    fn wire_tool_call_at(&self, agent: &str, name: &str, args: &Value, t: i64) -> String {
        caller_fixture::write_wire_tool_call_only(&self.agent_wire(agent), agent, name, args, t)
    }

    fn write_wire_for_tcid(&self, agent: &str, name: &str, args: &Value, tcid: &str) {
        caller_fixture::append_wire_tool_call_for_tcid(
            &self.agent_wire(agent),
            agent,
            name,
            args,
            tcid,
            now_ms(),
        );
    }

    fn user_prompt(&self, text: &str) {
        let msg = caller_fixture::append_real_user_message(&self.main_wire, text);
        assert_eq!(msg["message"]["role"], json!("user"));
        assert_eq!(msg["message"]["origin"]["kind"], json!("user"));
        assert!(msg["message"]["origin"].get("inTurn").is_none());
        assert_ne!(msg["type"], json!("turn.steer"));
    }

    fn start_subagent(&self, agent_id: &str) {
        let started = now_ms() - 20_000;
        self.append_wire(
            agent_id,
            &json!({"type": "agent.turn.started", "agentId": agent_id, "time": started}),
        );
        let aid = agent_id.to_string();
        update_state(&self.paths, &UpdateOptions::default(), move |s| {
            s.sessions
                .get_mut(SID)
                .unwrap()
                .subagents
                .insert(aid, json!({"started_at": started, "count": 1}));
        })
        .unwrap();
    }

    /// Runs the real production Pre hook with an exact 8-key host payload (never includes
    /// `transcript_path` or `agent_id` even when simulating a subagent — the host sends identical
    /// 8-key shape for every agent, sharing session_id).
    fn run_real_pre(&self, tool_name: &str, args: &Value) -> (HookOutcome, String, Value) {
        let tcid = caller_fixture::unique_tool_call_id();
        let payload =
            caller_fixture::real_pre_payload(SID, &self.project_str, tool_name, args, &tcid);
        let out = run_hook("pre-tool-use", &payload, &self.paths, now_ms());
        (out, tcid, payload)
    }

    /// Full host sequence: real Pre hook first -> if not blocked, host writes wire `tool.call`
    /// carrying `event.toolCallId == tcid` into the calling agent's wire directory.
    fn pre_hook_as(&self, agent: &str, tool_name: &str, args: &Value) -> HookOutcome {
        let (out, tcid, _) = self.run_real_pre(tool_name, args);
        if out.exit_code == 0 {
            self.write_wire_for_tcid(agent, tool_name, args, &tcid);
        }
        out
    }

    fn grant_args(&self, quote: &str) -> Value {
        json!({
            "session_id": SID, "goal_id": self.gid, "action": "grant",
            "mode": "until_done", "scope": ["toolchain"],
            "stop_conditions": ["goal_complete", "quota_exhausted"], "source_quote": quote,
        })
    }

    fn switch_args(&self, prompt: &str, dry: bool) -> Value {
        json!({
            "session_id": SID, "handoff_prompt": prompt, "required_capabilities": "- Skill: test-skill",
            "user_directives": "- 完成后暂停", "work_line": "toolchain", "handoff_intent": "await_user",
            "dry_run": dry,
        })
    }

    fn switch_call(&self, args: &Value) -> lh_core::Result<Value> {
        let mut rt = SwitchRuntime::production();
        rt.clipboard_disabled = true;
        tool_request_window_switch_with(&self.paths, args, &rt)
    }

    fn cont_ok(&self, args: &Value) -> bool {
        tool_record_continuation_directive(&self.paths, args)
            .map(|v| v["ok"] == json!(true))
            .unwrap_or(false)
    }

    fn defer_ok(&self, args: &Value) -> bool {
        tool_defer_handoff(&self.paths, args)
            .map(|v| v["ok"] == json!(true))
            .unwrap_or(false)
    }

    fn mode_args(&self, quote: &str) -> Value {
        json!({
            "session_id": SID, "classification": "complete", "decision": "continue",
            "mode_action": "self_fill", "scope": "session", "source_quote": quote,
            "tasks": [{"id": "t1", "text": "做事", "acceptance": ["完成"], "constraints": []}],
        })
    }

    fn pending_dir(&self) -> PathBuf {
        lh_core::caller::caller_proofs_session_dir(&self.paths, SID)
    }

    fn lh_pending(&self) -> Vec<Value> {
        caller_fixture::read_pending_caller_proofs(&self.paths, SID)
    }

    fn pending_snapshot(&self) -> std::collections::BTreeMap<String, Vec<u8>> {
        caller_fixture::pending_caller_files_snapshot(&self.paths, SID)
    }

    fn state_bytes(&self) -> Vec<u8> {
        std::fs::read(&self.paths.state_file).unwrap()
    }

    fn state_has_no_lh_pending_key(&self) -> bool {
        load_state(&self.paths)
            .unwrap()
            .sessions
            .get(SID)
            .map(|s| s.get_extra("lh_pending_calls").is_none())
            .unwrap_or(false)
    }

    fn consumed_ids(&self) -> Vec<String> {
        load_state(&self.paths)
            .unwrap()
            .sessions
            .get(SID)
            .and_then(|s| s.get_extra("consumed_caller_proofs"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.get("id").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn cont_state(&self) -> Option<Value> {
        load_state(&self.paths)
            .unwrap()
            .goals
            .get(&self.gid)
            .and_then(|g| g.get("continuation").cloned())
    }
}

fn defer_matcher(reason: &str, minutes: i64) -> CallerMatcher {
    CallerMatcher::Defer {
        session_id: SID.to_string(),
        reason_raw: Some(reason.to_string()),
        minutes_raw: Some(json!(minutes)),
    }
}

#[test]
fn r6_p0_t1_t2_inflight_main_wire_defer_subagent_without_pre_rejected() {
    for lag in [300i64, 600] {
        let h = Home::new(&format!("t-lag-{lag}"), json!({}));
        h.start_subagent("agent-1");
        let dargs = json!({"session_id": SID, "minutes": 5, "reason": format!("inflight-{lag}")});
        // Wire-only tool.call without Pre provenance: must NOT authorize anyone.
        h.wire_tool_call_at("main", "defer_handoff", &dargs, now_ms() - lag);
        assert!(
            !h.defer_ok(&dargs),
            "in-flight {lag}ms main wire tool.call without Pre provenance must NOT be consumed"
        );
        let st = load_state(&h.paths).unwrap();
        assert!(
            st.sessions[SID]
                .get_extra("skip_reason")
                .map(Value::is_null)
                .unwrap_or(true),
            "rejected defer must not write skip_reason"
        );
        assert!(h.consumed_ids().is_empty());
    }
}

#[test]
fn r6_p0_t5_t8_t9_t10_inflight_variants_all_rejected() {
    {
        let h = Home::new("t5", json!({}));
        h.start_subagent("agent-1");
        let d5 = json!({"session_id": SID, "minutes": 5, "reason": "inflight-defer"});
        let d60 = json!({"session_id": SID, "minutes": 60, "reason": "inflight-defer"});
        h.wire_tool_call_at("main", "defer_handoff", &d5, now_ms() - 300);
        h.wire_tool_call_at("agent-1", "defer_handoff", &d60, now_ms() - 100);
        assert!(!h.defer_ok(&d5));
    }
    {
        let h = Home::new("t8", json!({}));
        h.start_subagent("agent-1");
        let q = "老板批准子代理运行期主窗口继续并行干活原话";
        h.user_prompt(q);
        let ga = h.grant_args(q);
        h.wire_tool_call_at("main", "record_continuation_directive", &ga, now_ms() - 300);
        assert!(!h.cont_ok(&ga));
        assert!(h.cont_state().is_none());
    }
    {
        let h = Home::new("t9", json!({}));
        h.start_subagent("agent-1");
        let q = "我批准子代理运行期间主窗口继续并行干活";
        h.user_prompt(q);
        let ga = json!({
            "session_id": SID, "goal_id": h.gid, "action": "grant",
            "allow_subagent_parallel": true, "source_quote": q, "minutes": 5,
        });
        h.wire_tool_call_at("main", "record_continuation_directive", &ga, now_ms() - 300);
        assert!(!h.cont_ok(&ga));
        assert!(
            load_state(&h.paths).unwrap().sessions[SID]
                .get_extra("subagent_parallel_until")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                <= now_ms() as f64
        );
    }
    {
        let h = Home::new("t10", json!({}));
        let mq = "请把意图闸切到自动补全模式";
        h.user_prompt(mq);
        let ma = h.mode_args(mq);
        h.wire_tool_call_at("main", "record_intent_review", &ma, now_ms() - 300);
        let out = tool_record_intent_review(&h.paths, &ma);
        let ok = out
            .as_ref()
            .map(|v| v["ok"] == json!(true))
            .unwrap_or(false);
        assert!(!ok);
        assert_eq!(
            load_state(&h.paths).unwrap().sessions[SID]
                .get_extra("intent")
                .and_then(|i| i.get("mode")),
            None
        );
    }
}

#[test]
fn r6_p0_real_pre_hook_main_success_consumed_and_subagent_not_main() {
    let h = Home::new("real-chain", json!({}));
    h.start_subagent("agent-1");

    let d_main = json!({"session_id": SID, "minutes": 7, "reason": "main-real-pre-defer"});
    let pre_main = h.pre_hook_as("main", "defer_handoff", &d_main);
    assert_eq!(pre_main.exit_code, 0);
    assert!(h.defer_ok(&d_main));
    assert!(h.state_has_no_lh_pending_key());
    let pend = h.lh_pending();
    assert!(!pend.is_empty());
    let entry = pend
        .iter()
        .find(|e| {
            e.get("caller_agent").is_none()
                && e.get("tool_call_id")
                    .and_then(Value::as_str)
                    .map(|s| s.starts_with("tool_"))
                    .unwrap_or(false)
                && e.get("input")
                    .and_then(|i| i.get("reason"))
                    .and_then(Value::as_str)
                    == Some("main-real-pre-defer")
        })
        .expect("main provenance entry with tool_call_id and no caller_agent");
    let pid = entry.get("id").and_then(Value::as_str).unwrap().to_string();
    assert_ne!(
        Some(pid.as_str()),
        entry.get("tool_call_id").and_then(Value::as_str)
    );
    assert!(h.consumed_ids().contains(&pid));

    // Subagent real PreToolUse hook (identical 8-key host shape, tool.call lands in agent-1 wire) -> 不是主会话.
    let d_sub = json!({"session_id": SID, "minutes": 11, "reason": "sub-real-pre-defer"});
    let pre_sub = h.pre_hook_as("agent-1", "defer_handoff", &d_sub);
    assert_eq!(pre_sub.exit_code, 0);
    let err = tool_defer_handoff(&h.paths, &d_sub).expect_err("subagent provenance must not defer");
    assert!(
        err.message().contains("不是主会话") && err.message().contains("agent-1"),
        "subagent provenance yields 不是主会话 rejection: {err:?}"
    );
    assert_eq!(
        load_state(&h.paths).unwrap().sessions[SID].get_extra("skip_reason"),
        Some(&json!("main-real-pre-defer"))
    );

    let qg = "老板让任务持续推进直到完成的原话";
    h.user_prompt(qg);
    let ga = h.grant_args(qg);
    h.pre_hook_as("main", "record_continuation_directive", &ga);
    assert!(h.cont_ok(&ga));

    let qs = "老板明确批准子代理运行期间并行干活";
    h.user_prompt(qs);
    let sp = json!({"session_id": SID, "goal_id": h.gid, "action": "grant", "allow_subagent_parallel": true, "source_quote": qs, "minutes": 20});
    h.pre_hook_as(
        "main",
        "mcp__plugin-lighthouse_lighthouse-assistant__record_co_-20324490",
        &sp,
    );
    assert!(h.cont_ok(&sp));

    let h2 = Home::new("real-mode", json!({}));
    let mq = "用户原话批准切到自动补全模式";
    h2.user_prompt(mq);
    let ma = h2.mode_args(mq);
    h2.pre_hook_as(
        "main",
        "mcp__plugin-lighthouse_lighthouse-assistant__record_in_-31e93e2c",
        &ma,
    );
    let mout = tool_record_intent_review(&h2.paths, &ma).expect("mode_action Ok envelope");
    assert_eq!(mout["ok"], json!(true), "mode_action succeeds: {mout}");
    let consumed2 = h2.consumed_ids();
    let mode_pid_consumed = h2.lh_pending().iter().any(|e| {
        e.get("caller_agent").is_none()
            && e.get("input")
                .and_then(|i| i.get("mode_action"))
                .and_then(Value::as_str)
                == Some("self_fill")
            && e.get("id")
                .and_then(Value::as_str)
                .map(|id| consumed2.iter().any(|c| c == id))
                .unwrap_or(false)
    });
    assert!(mode_pid_consumed);
}

#[test]
fn r6_p0_mixed_provenance_fail_closed_and_single_provenance_concurrency_once() {
    let h = Home::new("mixed", json!({}));
    h.start_subagent("agent-1");
    let d = json!({"session_id": SID, "minutes": 8, "reason": "mixed-same-args"});
    h.pre_hook_as("main", "defer_handoff", &d);
    h.pre_hook_as("agent-1", "defer_handoff", &d);
    let err = tool_defer_handoff(&h.paths, &d)
        .expect_err("mixed provenance must reject current MCP call");
    assert!(
        err.message()
            .contains("检测到同名参数调用来源混杂，为安全起见本次不授权，请稍后重试"),
        "mixed rejection reason: {}",
        err.message()
    );
    let d_sub2 = json!({"session_id": SID, "minutes": 8, "reason": "mixed-same-args"});
    for _ in 0..3 {
        assert!(!h.defer_ok(&d_sub2));
    }
    let barrier_m = std::sync::Arc::new(std::sync::Barrier::new(6));
    let mut mh = Vec::new();
    for _ in 0..6 {
        let p = h.paths.clone();
        let a = d_sub2.clone();
        let b = barrier_m.clone();
        mh.push(std::thread::spawn(move || {
            b.wait();
            tool_defer_handoff(&p, &a)
                .map(|v| v["ok"] == json!(true))
                .unwrap_or(false)
        }));
    }
    for handle in mh {
        assert!(!handle.join().unwrap());
    }
    assert!(
        load_state(&h.paths).unwrap().sessions[SID]
            .get_extra("skip_reason")
            .map(Value::is_null)
            .unwrap_or(true)
    );

    let h2 = Home::new("conc-once", json!({}));
    let dc = json!({"session_id": SID, "minutes": 13, "reason": "single-prov-conc"});
    h2.pre_hook_as("main", "defer_handoff", &dc);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let p = h2.paths.clone();
        let a = dc.clone();
        let b = barrier.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            tool_defer_handoff(&p, &a)
                .map(|v| v["ok"] == json!(true))
                .unwrap_or(false)
        }));
    }
    let oks: Vec<bool> = handles.into_iter().map(|x| x.join().unwrap()).collect();
    assert_eq!(oks.iter().filter(|b| **b).count(), 1);
    assert_eq!(oks.iter().filter(|b| !**b).count(), 7);
    assert_eq!(h2.consumed_ids().len(), 1);
    assert_eq!(
        load_state(&h2.paths).unwrap().sessions[SID].get_extra("skip_reason"),
        Some(&json!("single-prov-conc"))
    );
}

#[test]
fn r6_p0_business_reject_leaves_provenance_unconsumed_and_dry_run_repeatable() {
    let h = Home::new("biz-keep", json!({}));
    h.start_subagent("agent-1");
    let fake_args = h.grant_args("伪造子代理并行之外的普通授权原话未说过");
    h.pre_hook_as("main", "record_continuation_directive", &fake_args);
    let bytes_before = h.state_bytes();
    let pend_before = h.pending_snapshot();
    let out = tool_record_continuation_directive(&h.paths, &fake_args).unwrap();
    assert_eq!(out["ok"], json!(false));
    assert_eq!(h.lh_pending().len(), 1);
    assert!(h.consumed_ids().is_empty());
    assert!(h.state_has_no_lh_pending_key());
    assert_eq!(h.state_bytes(), bytes_before);
    assert_eq!(h.pending_snapshot(), pend_before);

    let q = "老板真实批准普通持续指令的原话";
    h.user_prompt(q);
    let good = h.grant_args(q);
    h.pre_hook_as("main", "record_continuation_directive", &good);
    assert!(h.cont_ok(&good));

    let h3 = Home::new("dry-formal", json!({"relay_require_context": false}));
    let sw_dry = h3.switch_args("进度：dry-run 预览链\n下一步：继续验证", true);
    h3.pre_hook_as(
        "main",
        "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c",
        &sw_dry,
    );
    let d1 = h3.switch_call(&sw_dry).expect("first dry_run ok");
    let d2 = h3.switch_call(&sw_dry).expect("second dry_run ok");
    assert_eq!(d1["dry_run"], json!(true));
    assert_eq!(d2["dry_run"], json!(true));
    assert!(h3.consumed_ids().is_empty());
    assert!(h3.state_has_no_lh_pending_key());

    let sw_formal = h3.switch_args("进度：正式交班链\n下一步：新窗口继续", false);
    h3.pre_hook_as(
        "main",
        "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c",
        &sw_formal,
    );
    let formal = h3
        .switch_call(&sw_formal)
        .expect("formal switch with real Pre provenance succeeds");
    assert_eq!(formal["ok"], json!(true));
    assert_eq!(formal["dry_run"], json!(false));
    let pend3 = h3.lh_pending();
    let consumed3 = h3.consumed_ids();
    let dry_id = pend3
        .iter()
        .find(|e| {
            e.get("input")
                .and_then(|i| i.get("dry_run"))
                .and_then(Value::as_bool)
                == Some(true)
        })
        .and_then(|e| e.get("id").and_then(Value::as_str))
        .expect("dry provenance entry");
    assert!(!consumed3.iter().any(|c| c == dry_id));
    let formal_id = pend3
        .iter()
        .find(|e| {
            e.get("input")
                .and_then(|i| i.get("dry_run"))
                .and_then(Value::as_bool)
                == Some(false)
        })
        .and_then(|e| e.get("id").and_then(Value::as_str))
        .expect("formal provenance entry");
    assert!(consumed3.iter().any(|c| c == formal_id));
}

#[test]
fn r6_p0_broken_state_json_provenance_record_never_touches_state_or_lock() {
    let h = Home::new("broken-state", json!({}));
    let bak = PathBuf::from(format!("{}.bak", h.paths.state_file.display()));
    let garbage = b"{not-json\x00\xffbroken-state".to_vec();
    std::fs::write(&h.paths.state_file, &garbage).unwrap();
    std::fs::write(&bak, &garbage).unwrap();

    let ordinary = json!({"session_id": SID, "file_path": "a.txt"});
    let before_ls = std::fs::read_dir(&h.paths.state_dir).unwrap().count();
    lh_core::record_pending_caller_tool_call(
        &h.paths,
        SID,
        &caller_fixture::real_pre_payload(
            SID,
            &h.project_str,
            "Read",
            &ordinary,
            &caller_fixture::unique_tool_call_id(),
        ),
        now_ms(),
    )
    .unwrap();
    assert!(!h.pending_dir().exists());
    assert_eq!(
        std::fs::read_dir(&h.paths.state_dir).unwrap().count(),
        before_ls
    );

    // Protected tool without tool_call_id must also write nothing.
    let d = json!({"session_id": SID, "minutes": 4, "reason": "broken-state-record"});
    lh_core::record_pending_caller_tool_call(
        &h.paths,
        SID,
        &json!({"hook_event_name":"PreToolUse","session_id":SID,"cwd":h.project_str,"client_type":"cli","session_title":"t","tool_name":"defer_handoff","tool_input":d}),
        now_ms(),
    )
    .unwrap();
    assert!(!h.pending_dir().exists());
    assert_eq!(std::fs::read(&h.paths.state_file).unwrap(), garbage);

    let lock_mtime_before = std::fs::metadata(&h.paths.lock_file)
        .and_then(|m| m.modified())
        .ok();
    let tcid = caller_fixture::unique_tool_call_id();
    lh_core::record_pending_caller_tool_call(
        &h.paths,
        SID,
        &caller_fixture::real_pre_payload(SID, &h.project_str, "defer_handoff", &d, &tcid),
        now_ms(),
    )
    .expect("provenance record never panics or errors on broken state.json");

    assert_eq!(std::fs::read(&h.paths.state_file).unwrap(), garbage);
    assert_eq!(std::fs::read(&bak).unwrap(), garbage);
    let lock_mtime_after = std::fs::metadata(&h.paths.lock_file)
        .and_then(|m| m.modified())
        .ok();
    assert_eq!(lock_mtime_after, lock_mtime_before);
    let pend = h.lh_pending();
    assert_eq!(pend.len(), 1);
    assert_eq!(
        pend[0].get("tool_call_id").and_then(Value::as_str),
        Some(tcid.as_str())
    );
    assert!(pend[0].get("caller_agent").is_none());
    let cp_root = h.paths.state_dir.join("caller_proofs");
    assert!(
        !cp_root.join(format!("{SID}.lock")).exists(),
        "no legacy .lock file written"
    );

    // Path traversal session_id is sanitized into a safe subdirectory inside caller_proofs.
    let escape_tcid = caller_fixture::unique_tool_call_id();
    lh_core::record_pending_caller_tool_call(
        &h.paths,
        "../../escape",
        &caller_fixture::real_pre_payload(
            "../../escape",
            &h.project_str,
            "defer_handoff",
            &d,
            &escape_tcid,
        ),
        now_ms(),
    )
    .unwrap();
    assert!(!h.paths.state_dir.join("escape.json").exists());
    assert!(
        !h.paths
            .state_dir
            .parent()
            .unwrap()
            .join("escape.json")
            .exists()
    );
    assert!(!h.home.join("escape.json").exists());
    let escape_dir = cp_root.join("______escape");
    assert!(
        escape_dir.is_dir(),
        "safe_sid subdir exists inside caller_proofs"
    );
    let escape_file = escape_dir.join(format!("{escape_tcid}.json"));
    assert!(escape_file.is_file());
    let esc_obj: Value =
        serde_json::from_str(&std::fs::read_to_string(&escape_file).unwrap()).unwrap();
    assert_eq!(esc_obj["tool_call_id"], json!(escape_tcid));
    assert!(esc_obj.get("caller_agent").is_none());
    // All entries directly inside caller_proofs root are session subdirectories, never stray files.
    for e in std::fs::read_dir(&cp_root).unwrap().flatten() {
        assert!(
            e.path().is_dir(),
            "no direct files or .lock files at caller_proofs root: {}",
            e.path().display()
        );
    }
    assert_eq!(std::fs::read(&h.paths.state_file).unwrap(), garbage);
}

// ---------------------------------------------------------------- R7 contract tests (a-i + edges)

#[test]
fn r7_a_and_b_fixture_exact_8_keys_standalone_file_schema_no_caller_agent() {
    let h = Home::new("r7-ab", json!({}));
    let d = json!({"session_id": SID, "minutes": 6, "reason": "r7-ab-keys"});
    let before_state = h.state_bytes();
    let (out, tcid, payload) = h.run_real_pre(
        "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff",
        &d,
    );
    assert_eq!(out.exit_code, 0);
    caller_fixture::assert_real_pre_keys(&payload);
    let keys: BTreeSet<&str> = payload
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let expected: BTreeSet<&str> = [
        "hook_event_name",
        "session_id",
        "cwd",
        "client_type",
        "session_title",
        "tool_name",
        "tool_input",
        "tool_call_id",
    ]
    .into_iter()
    .collect();
    assert_eq!(keys, expected);
    assert!(payload.get("transcript_path").is_none());
    assert!(payload.get("agent_id").is_none());
    assert!(payload.get("agent_name").is_none());

    assert_eq!(
        h.state_bytes(),
        before_state,
        "Pre never modifies state.json bytes"
    );
    assert!(
        !std::fs::read_to_string(&h.paths.state_file)
            .unwrap()
            .contains("lh_pending_calls")
    );
    let proof_file = lh_core::caller::caller_proof_file_path(&h.paths, SID, &tcid);
    assert!(proof_file.is_file(), "per-tool_call_id proof file exists");
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(&proof_file).unwrap()).unwrap();
    assert_eq!(h.lh_pending().len(), 1);
    let e = raw.as_object().unwrap();
    let ekeys: BTreeSet<&str> = e.keys().map(String::as_str).collect();
    let eexpected: BTreeSet<&str> = ["id", "tool_call_id", "tool", "input", "at"]
        .into_iter()
        .collect();
    assert_eq!(
        ekeys, eexpected,
        "pending entry exact schema {{id,tool_call_id,tool,input,at}}"
    );
    assert!(e.get("caller_agent").is_none());
    assert_eq!(
        e.get("tool_call_id").and_then(Value::as_str),
        Some(tcid.as_str())
    );
    assert!(e.get("id").and_then(Value::as_str).unwrap().len() > 16);
    assert_ne!(e.get("id"), e.get("tool_call_id"));

    // Empty / whitespace tool_call_id -> zero pending write.
    for bad_tc in [json!(""), json!("   "), Value::Null] {
        let mut p =
            caller_fixture::real_pre_payload(SID, &h.project_str, "defer_handoff", &d, &tcid);
        p["tool_call_id"] = bad_tc;
        lh_core::record_pending_caller_tool_call(&h.paths, SID, &p, now_ms()).unwrap();
    }
    assert_eq!(
        h.lh_pending().len(),
        1,
        "empty tool_call_id must not append pending"
    );
    assert_eq!(h.state_bytes(), before_state);
}

#[test]
fn r7_c_pre_before_wire_delayed_land_and_never_land_fail_closed() {
    let h = Home::new("r7-c", json!({}));
    let d1 = json!({"session_id": SID, "minutes": 9, "reason": "pre-first-then-wire"});
    let (out1, tc1, _) = h.run_real_pre("defer_handoff", &d1);
    assert_eq!(out1.exit_code, 0);
    let m1 = defer_matcher("pre-first-then-wire", 9);
    let view_before = provenance_view_for(&h.paths, SID, &m1, now_ms());
    assert!(
        !view_before.all_resolved,
        "before wire write tcid must be unresolved"
    );
    assert!(view_before.owners.is_empty());

    h.write_wire_for_tcid("main", "defer_handoff", &d1, &tc1);
    let view_after = provenance_view_for(&h.paths, SID, &m1, now_ms());
    assert!(view_after.all_resolved);
    assert_eq!(
        view_after.owners.get(&tc1).map(String::as_str),
        Some("main")
    );
    let st = load_state(&h.paths).unwrap();
    let picked = select_main_provenance(
        &h.lh_pending(),
        &st.sessions[SID],
        &m1,
        now_ms(),
        &view_after,
    )
    .expect("main wire landed selects main");
    assert_eq!(
        picked.0,
        h.lh_pending()[0]["id"].as_str().unwrap().to_string()
    );
    assert!(h.defer_ok(&d1));

    // Never lands in wire: Pre alone is NOT sufficient, must reject and leave state.json bytes identical.
    let d2 = json!({"session_id": SID, "minutes": 12, "reason": "pre-only-never-wire"});
    let (out2, _tc2, _) = h.run_real_pre("defer_handoff", &d2);
    assert_eq!(out2.exit_code, 0);
    let state_before = h.state_bytes();
    let err =
        tool_defer_handoff(&h.paths, &d2).expect_err("Pre-only without wire must be rejected");
    assert!(err.message().contains("来源不明"), "{err}");
    assert_eq!(h.state_bytes(), state_before);
    assert_eq!(h.consumed_ids().len(), 1, "only d1 proof consumed");
    assert_eq!(
        load_state(&h.paths).unwrap().sessions[SID].get_extra("skip_reason"),
        Some(&json!("pre-first-then-wire"))
    );

    // View built before a NEW pending entry exists -> in-lock fresh pending entry falls into unknown -> fail-closed.
    let d3 = json!({"session_id": SID, "minutes": 21, "reason": "old-view-main"});
    let (_o3, _tc3, _) = h.run_real_pre("defer_handoff", &d3);
    h.write_wire_for_tcid("main", "defer_handoff", &d3, &_tc3);
    let m3 = defer_matcher("old-view-main", 21);
    let old_view = provenance_view_for(&h.paths, SID, &m3, now_ms());
    assert!(old_view.all_resolved);
    let mut pending_after = h.lh_pending();
    pending_after.push(json!({
        "id": "brand-new-pending-added-after-view",
        "tool_call_id": caller_fixture::unique_tool_call_id(),
        "tool": "defer_handoff",
        "input": d3,
        "at": now_ms(),
    }));
    let st3 = load_state(&h.paths).unwrap();
    let sel = select_main_provenance(&pending_after, &st3.sessions[SID], &m3, now_ms(), &old_view);
    assert!(
        sel.is_err(),
        "new pending entry not in view.owners must fail closed, got {sel:?}"
    );
}

#[test]
fn r7_d_tcid_only_in_agent9_wire_rejected_and_uuid_not_used_as_key() {
    let h = Home::new("r7-d", json!({}));
    let d = json!({"session_id": SID, "minutes": 14, "reason": "tcid-in-agent9"});
    let (out, tcid, payload) = h.run_real_pre("defer_handoff", &d);
    assert_eq!(out.exit_code, 0);
    assert!(payload.get("agent_id").is_none() && payload.get("transcript_path").is_none());
    h.write_wire_for_tcid("agent-9", "defer_handoff", &d, &tcid);
    let state_before = h.state_bytes();
    let err =
        tool_defer_handoff(&h.paths, &d).expect_err("agent-9 wire tcid must not authorize main");
    assert!(err.message().contains("不是主会话"), "{err}");
    assert!(err.message().contains("agent-9"), "{err}");
    assert_eq!(h.state_bytes(), state_before);

    // Spoof wire event.uuid == real main Pre tool_call_id in main wire, while real toolCallId sits in agent-9:
    // must NOT match uuid as toolCallId.
    let d2 = json!({"session_id": SID, "minutes": 15, "reason": "uuid-spoof"});
    let (_o2, tc2, _) = h.run_real_pre("defer_handoff", &d2);
    let uuid_wire = tc2.clone();
    h.append_wire(
        "main",
        &json!({
            "type": "context.append_loop_event", "agentId": "main", "time": now_ms(),
            "event": {"type": "tool.call", "uuid": uuid_wire, "toolCallId": "tool_different_real_id_999", "name": "defer_handoff", "args": d2}
        }),
    );
    h.write_wire_for_tcid("agent-9", "defer_handoff", &d2, &tc2);
    let err2 = tool_defer_handoff(&h.paths, &d2)
        .expect_err("event.uuid must never be matched as toolCallId");
    assert!(err2.message().contains("不是主会话"), "{err2}");
    assert!(err2.message().contains("agent-9"), "{err2}");
}

#[test]
fn r7_cross_wire_same_tcid_conflict_maps_unknown_and_rejects() {
    let h = Home::new("r7-tc-conflict", json!({}));
    let d = json!({"session_id": SID, "minutes": 16, "reason": "tc-cross-wire-dup"});
    let (out, tcid, _) = h.run_real_pre("defer_handoff", &d);
    assert_eq!(out.exit_code, 0);
    h.write_wire_for_tcid("main", "defer_handoff", &d, &tcid);
    h.write_wire_for_tcid("agent-3", "defer_handoff", &d, &tcid);
    let m = defer_matcher("tc-cross-wire-dup", 16);
    let view = provenance_view_for(&h.paths, SID, &m, now_ms());
    assert_eq!(
        view.owners.get(&tcid).map(String::as_str),
        Some("unknown"),
        "cross-agent same tcid conflict must map to unknown"
    );
    assert!(view.all_resolved);
    let before = h.state_bytes();
    let err = tool_defer_handoff(&h.paths, &d).expect_err("conflicted tcid must reject");
    assert!(err.message().contains("来源不明"), "{err}");
    assert_eq!(h.state_bytes(), before);
}

#[test]
fn r7_f_business_failure_keeps_proof_retry_same_pre_succeeds_then_replay_rejected() {
    let h = Home::new("r7-f-retry", json!({}));
    let quote = "老板稍后才会亲口说出的专属授权原话ALPHA2026";
    let args = h.grant_args(quote);
    h.pre_hook_as("main", "record_continuation_directive", &args);
    let pending_id = h.lh_pending()[0]["id"].as_str().unwrap().to_string();

    let state_before = h.state_bytes();
    let pend_before = h.pending_snapshot();
    let r1 = tool_record_continuation_directive(&h.paths, &args).unwrap();
    assert_eq!(
        r1["ok"],
        json!(false),
        "absent quote must be rejected: {r1}"
    );
    assert!(
        r1["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("原话未在用户真实消息中找到"),
        "{r1}"
    );
    assert_eq!(
        h.state_bytes(),
        state_before,
        "state.json bytes 100% unchanged on failure"
    );
    assert_eq!(h.pending_snapshot(), pend_before);
    assert!(h.consumed_ids().is_empty());

    // Append genuine host user message pair (turn.prompt + context.append_message role=user, non-steer).
    h.user_prompt(&format!("现在正式授权：{quote}"));
    // Retry WITHOUT new Pre and WITHOUT changing args -> must succeed using same call_id.
    let r2 = tool_record_continuation_directive(&h.paths, &args).unwrap();
    assert_eq!(
        r2["ok"],
        json!(true),
        "same-proof retry after user message must succeed: {r2}"
    );
    assert_eq!(h.consumed_ids(), vec![pending_id.clone()]);
    assert!(h.cont_state().is_some());

    // Third call same args without new Pre -> replay rejected, state.json bytes unchanged.
    let state_after_ok = h.state_bytes();
    let r3 = tool_record_continuation_directive(&h.paths, &args).unwrap();
    assert_eq!(
        r3["ok"],
        json!(false),
        "consumed proof replay must be rejected: {r3}"
    );
    assert_eq!(h.state_bytes(), state_after_ok);
    assert_eq!(h.consumed_ids(), vec![pending_id]);
}

struct TwoShotFailRunner {
    calls: std::sync::atomic::AtomicUsize,
}

impl Runner for TwoShotFailRunner {
    fn run(&self, spec: &CommandSpec) -> CommandOutput {
        let _ = spec;
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        if idx.is_multiple_of(2) {
            // findKimiExe PowerShell probe -> empty stdout ("kimi")
            CommandOutput {
                status: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
                error: None,
                timed_out: false,
            }
        } else {
            let tag = if idx == 1 {
                "boom_first"
            } else {
                "boom_second"
            };
            CommandOutput {
                status: Some(1),
                stdout: Vec::new(),
                stderr: format!("{tag}\r\n").into_bytes(),
                error: None,
                timed_out: false,
            }
        }
    }
}

#[test]
fn r7_g_switch_rollback_releases_proof_and_same_pre_retries_without_new_pre() {
    let h = Home::new(
        "r7-g-rollback",
        json!({"launch": "cli", "relay_require_context": false}),
    );
    let sw = h.switch_args("进度：回滚重试链\n下一步：重试交班", false);
    h.pre_hook_as(
        "main",
        "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c",
        &sw,
    );
    let pid = h.lh_pending()[0]["id"].as_str().unwrap().to_string();
    let runner = TwoShotFailRunner {
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let rt = SwitchRuntime {
        platform: Platform::Windows,
        runner: &runner,
        clip_command: "clip.exe",
        clipboard_disabled: true,
    };
    let e1 = tool_request_window_switch_with(&h.paths, &sw, &rt).expect_err("first launch fails");
    assert!(
        e1.message().contains("boom_first") && e1.message().contains("来源会话身份与状态已恢复"),
        "first error must be launch rollback: {e1}"
    );
    assert!(
        !h.consumed_ids().contains(&pid),
        "rollback must symmetrically release consumed_caller_proofs entry"
    );

    // Retry WITHOUT new Pre and same args -> must reach business launch again (boom_second), not provenance rejection.
    let e2 =
        tool_request_window_switch_with(&h.paths, &sw, &rt).expect_err("second launch also fails");
    assert!(
        e2.message().contains("boom_second"),
        "same proof after rollback must pass provenance check again and reach launch: {e2}"
    );
    assert!(!e2.message().contains("来源不明") && !e2.message().contains("无法从会话记录确认"));
    assert!(
        !h.consumed_ids().contains(&pid),
        "second rollback also releases proof"
    );
}

#[test]
fn r7_i_unproven_non_main_inflight_blocks_then_tool_result_unblocks() {
    let h = Home::new("r7-i-unproven", json!({}));
    let reason = "unproven-sub-check";
    let d = json!({"session_id": SID, "minutes": 19, "reason": reason});
    let (_o, main_tc, _) = h.run_real_pre("defer_handoff", &d);
    h.write_wire_for_tcid("main", "defer_handoff", &d, &main_tc);
    let m = defer_matcher(reason, 19);

    // Subagent in-flight same-args tool.call in agent-9 wire with NO Pre pending and NO tool.result.
    let sub_tc = caller_fixture::unique_tool_call_id();
    h.write_wire_for_tcid("agent-9", "defer_handoff", &d, &sub_tc);

    let view = build_provenance_view(&h.paths, SID, &m, &h.lh_pending(), now_ms());
    assert!(
        view.unproven_non_main_calls,
        "unproven in-flight sub call must set flag"
    );
    assert_eq!(view.owners.get(&main_tc).map(String::as_str), Some("main"));
    assert!(view.all_resolved, "main candidate itself is resolved");
    let st = load_state(&h.paths).unwrap();
    let sel = select_main_provenance(&h.lh_pending(), &st.sessions[SID], &m, now_ms(), &view);
    assert!(
        sel.is_err(),
        "sub unproven in-flight must block main selection: {sel:?}"
    );

    let before = h.state_bytes();
    let err = tool_defer_handoff(&h.paths, &d).expect_err("business must fail closed");
    assert!(!err.message().is_empty());
    assert_eq!(h.state_bytes(), before);

    // Non-matching tool.result does NOT clear in-flight state.
    h.append_wire(
        "agent-9",
        &json!({"type":"context.append_loop_event","agentId":"agent-9","time":now_ms(),
            "event":{"type":"tool.result","toolCallId":"tool_other_unrelated","parentUuid":"u-other","result":{"output":"ok"}}}),
    );
    let v_other = provenance_view_for(&h.paths, SID, &m, now_ms());
    assert!(v_other.unproven_non_main_calls);

    // Matching tool.result for sub_tc marks sub call completed -> flag clears and main succeeds.
    h.append_wire(
        "agent-9",
        &json!({"type":"context.append_loop_event","agentId":"agent-9","time":now_ms(),
            "event":{"type":"tool.result","toolCallId":sub_tc,"parentUuid":"u-sub","result":{"output":"done","isError":false}}}),
    );
    let v_done = provenance_view_for(&h.paths, SID, &m, now_ms());
    assert!(
        !v_done.unproven_non_main_calls,
        "completed sub call no longer unproven in-flight"
    );
    assert!(
        h.defer_ok(&d),
        "main proof now succeeds once sub call completed"
    );

    // Also verify stale / timeless non-main wire rows are NOT counted as recent in-flight unproven calls.
    let h2 = Home::new("r7-i-stale", json!({}));
    let d2 = json!({"session_id": SID, "minutes": 22, "reason": "stale-sub-row"});
    let (_o2, mtc2, _) = h2.run_real_pre("defer_handoff", &d2);
    h2.write_wire_for_tcid("main", "defer_handoff", &d2, &mtc2);
    h2.append_wire(
        "agent-8",
        &json!({"type":"context.append_loop_event","agentId":"agent-8","time":now_ms() - 120_000,
            "event":{"type":"tool.call","uuid":"u-stale-sub","toolCallId":"tool_stale_sub_no_pre","name":"defer_handoff","args":d2}}),
    );
    h2.append_wire(
        "agent-8",
        &json!({"type":"context.append_loop_event","agentId":"agent-8",
            "event":{"type":"tool.call","uuid":"u-notime-sub","toolCallId":"tool_notime_sub_no_pre","name":"defer_handoff","args":d2}}),
    );
    let m2 = defer_matcher("stale-sub-row", 22);
    let v_stale: ProvenanceView = provenance_view_for(&h2.paths, SID, &m2, now_ms());
    assert!(
        !v_stale.unproven_non_main_calls,
        "stale or timeless rows are not recent in-flight"
    );
    assert!(h2.defer_ok(&d2));
}

// ---------------------------------------------------------------------------
// R9 R3-F1 provenance per-tcid lock-free files + Pre-tail exit 2 regression tests
// ---------------------------------------------------------------------------

fn r9_dispatch_tool(paths: &Paths, tool: &str, args: &Value) -> (bool, String) {
    match lh_core::tools::dispatch_tool(paths, Some(&Value::String(tool.to_string())), args) {
        Ok(v) => {
            let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(true);
            (ok, v.to_string())
        }
        Err(e) => (false, e.message().to_string()),
    }
}

fn r9_count_json_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
                .count()
        })
        .unwrap_or(0)
}

#[test]
fn r9_d_stale_lock_ignored_sub200ms_no_new_lock_and_per_tcid_layout() {
    use std::time::Instant;
    let h = Home::new("r9-stale-lock", json!({}));
    let cp_root = h.paths.state_dir.join("caller_proofs");
    std::fs::create_dir_all(&cp_root).unwrap();
    let old_lock = cp_root.join(format!("{SID}.lock"));
    std::fs::write(&old_lock, b"stale-legacy-lock-bytes").unwrap();

    let d = json!({"session_id": SID, "minutes": 5, "reason": "r9-stale-lock-test"});
    let t0 = Instant::now();
    let (out, tcid, _p) = h.run_real_pre("defer_handoff", &d);
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(
        out.exit_code, 0,
        "stale lock must not block Pre: {}",
        out.stderr
    );
    assert!(
        elapsed_ms < 200,
        "lock-free per-tcid write must complete <200ms, got {elapsed_ms}ms"
    );
    assert_eq!(
        std::fs::read(&old_lock).unwrap(),
        b"stale-legacy-lock-bytes".to_vec(),
        "legacy .lock file never opened/removed/touched"
    );
    assert!(
        h.lh_pending().is_empty() || h.lh_pending().len() == 1,
        "read_pending helper sane"
    );
    assert_eq!(h.lh_pending().len(), 1);
    let expected_file = lh_core::caller::caller_proof_file_path(&h.paths, SID, &tcid);
    assert!(
        expected_file.is_file(),
        "expected per-tcid file {expected_file:?}"
    );
    // No .lock files created inside session subdir.
    let sess_dir = lh_core::caller::caller_proofs_session_dir(&h.paths, SID);
    for e in std::fs::read_dir(&sess_dir).unwrap().flatten() {
        assert_ne!(
            e.path().extension().and_then(|s| s.to_str()),
            Some("lock"),
            "no lock file created inside session dir"
        );
        assert!(
            !e.file_name().to_string_lossy().ends_with(".tmp"),
            "no leftover tmp file after successful write"
        );
    }
}

#[test]
fn r9_d_write_fail_two_modes_pre_exit2_state_bytes_mtime_unchanged_and_recovery() {
    // Mode 1: <caller_proofs>/<safe_sid> pre-created as a regular file.
    {
        let h = Home::new("r9-wfail-file", json!({}));
        let cp_root = h.paths.state_dir.join("caller_proofs");
        std::fs::create_dir_all(&cp_root).unwrap();
        let blocker = lh_core::caller::caller_proofs_session_dir(&h.paths, SID);
        std::fs::write(&blocker, b"regular-file-blocking-dir").unwrap();

        let d = json!({"session_id": SID, "minutes": 13, "reason": "wfail-recover-1"});
        let tcid = caller_fixture::unique_tool_call_id();
        let payload =
            caller_fixture::real_pre_payload(SID, &h.project_str, "defer_handoff", &d, &tcid);
        let sb = std::fs::read(&h.paths.state_file).unwrap();
        let mtb = std::fs::metadata(&h.paths.state_file)
            .unwrap()
            .modified()
            .unwrap();
        let out = run_hook("pre-tool-use", &payload, &h.paths, now_ms());
        let sa = std::fs::read(&h.paths.state_file).unwrap();
        let mta = std::fs::metadata(&h.paths.state_file)
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(
            out.exit_code, 2,
            "write failure must exit 2: {}",
            out.stderr
        );
        assert!(out.stdout.is_empty());
        assert!(
            out.stderr.contains("来源凭据登记写盘失败"),
            "{}",
            out.stderr
        );
        assert_eq!(
            sb, sa,
            "state.json bytes unchanged on failed provenance write"
        );
        assert_eq!(
            mtb, mta,
            "state.json mtime unchanged on failed provenance write"
        );
        assert!(h.lh_pending().is_empty());

        // Remove blocker in Rust -> same tcid re-Pre succeeds and MCP defer ok:true once.
        std::fs::remove_file(&blocker).unwrap();
        let out2 = run_hook("pre-tool-use", &payload, &h.paths, now_ms());
        assert_eq!(
            out2.exit_code, 0,
            "recovery Pre must succeed: {}",
            out2.stderr
        );
        h.write_wire_for_tcid("main", "defer_handoff", &d, &tcid);
        assert!(h.defer_ok(&d), "main defer succeeds after recovery");
        assert_eq!(h.consumed_ids().len(), 1);
        // Pending proof file retained (not deleted on consume).
        assert!(
            lh_core::caller::caller_proof_file_path(&h.paths, SID, &tcid).is_file(),
            "consumed pending file retained for TTL/rollback semantics"
        );
    }

    // Mode 2: target <tcid>.json pre-created as NON-EMPTY directory -> rename fails.
    {
        let h = Home::new("r9-wfail-dir", json!({}));
        let d = json!({"session_id": SID, "minutes": 14, "reason": "wfail-recover-2"});
        let tcid = caller_fixture::unique_tool_call_id();
        let target_file = lh_core::caller::caller_proof_file_path(&h.paths, SID, &tcid);
        std::fs::create_dir_all(&target_file).unwrap();
        std::fs::write(target_file.join("inner.txt"), b"blocking").unwrap();

        let payload =
            caller_fixture::real_pre_payload(SID, &h.project_str, "defer_handoff", &d, &tcid);
        let sb = std::fs::read(&h.paths.state_file).unwrap();
        let mtb = std::fs::metadata(&h.paths.state_file)
            .unwrap()
            .modified()
            .unwrap();
        let out = run_hook("pre-tool-use", &payload, &h.paths, now_ms());
        let sa = std::fs::read(&h.paths.state_file).unwrap();
        let mta = std::fs::metadata(&h.paths.state_file)
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(
            out.exit_code, 2,
            "non-empty dir target must be write fail exit 2: {}",
            out.stderr
        );
        assert!(out.stdout.is_empty());
        assert_eq!(sb, sa);
        assert_eq!(mtb, mta);
        assert!(!target_file.is_file(), "must not report fake success");

        // Remove inner file + dir -> retry with SAME tcid succeeds and main defer works.
        std::fs::remove_file(target_file.join("inner.txt")).unwrap();
        std::fs::remove_dir(&target_file).unwrap();
        let out2 = run_hook("pre-tool-use", &payload, &h.paths, now_ms());
        assert_eq!(out2.exit_code, 0);
        h.write_wire_for_tcid("main", "defer_handoff", &d, &tcid);
        assert!(h.defer_ok(&d));
    }
}

#[test]
fn r9_d_pre_exit2_reject_paths_leave_zero_pending_proofs() {
    // 1. deny_actions exit 2 Pre -> caller_proofs dir not even created.
    let h = Home::new("r9-no-pending-on-deny", json!({}));
    let (o1, _, _) = h.run_real_pre("Bash", &json!({"command": "git push"}));
    assert_eq!(o1.exit_code, 2);
    assert!(!h.paths.state_dir.join("caller_proofs").exists());

    // 2. Non-protected Write Pre exit 0 -> zero protected proofs created.
    h.pre_hook_as(
        "main",
        "Write",
        &json!({"file_path": "x.txt", "content": "a"}),
    );
    assert_eq!(h.lh_pending().len(), 0);

    // 3. Protected tool Pre exit 2 from strict scope out-of-scope Write/Bash never leaves proofs;
    //    protected Pre exit 0 always records via unified tail wrapper.
    let (o_prot_deny, tcid_deny, _) = h.run_real_pre(
        "defer_handoff",
        &json!({"session_id": SID, "minutes": 3, "reason": "prot-allowed-no-deny"}),
    );
    assert_eq!(o_prot_deny.exit_code, 0);
    assert!(lh_core::caller::caller_proof_file_path(&h.paths, SID, &tcid_deny).is_file());

    // Strict governance deny on protected-named Pre is not a protected tool anyway, so test
    // strict Write exit 2 directly leaves zero protected pending proofs.
    r9_write_cfg_patch(&h.paths, &json!({"write_scope_enforce": "strict"}));
    h.pre_hook_as(
        "main",
        "Write",
        &json!({"file_path": "outside.txt", "content": "a"}),
    );
    assert_eq!(
        h.lh_pending().len(),
        1,
        "only the earlier allowed protected proof exists"
    );
}

fn r9_write_cfg_patch(paths: &Paths, patch: &Value) {
    let mut cfg: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.config_file).unwrap()).unwrap();
    if let Some(m) = patch.as_object() {
        for (k, v) in m {
            cfg[k] = v.clone();
        }
    }
    std::fs::write(
        &paths.config_file,
        serde_json::to_string_pretty(&cfg).unwrap(),
    )
    .unwrap();
}

#[test]
fn r9_d_sub_pending_unlanded_then_landed_wire_retry_and_no_main_consumption() {
    use std::time::Instant;
    let h = Home::new("r9-sub-pending-early", json!({}));
    let reason = "shared-inflight-reason-r9";
    let d = json!({"session_id": SID, "minutes": 23, "reason": reason});
    // Main Pre + main wire landed (in-flight unconsumed).
    let (mo, main_tc, _) = h.run_real_pre("defer_handoff", &d);
    assert_eq!(mo.exit_code, 0);
    h.write_wire_for_tcid("main", "defer_handoff", &d, &main_tc);

    // Sub Pre landed via real Pre hook -> sub proof file present; sub wire NOT landed yet.
    let (so, sub_tc, _) = h.run_real_pre("defer_handoff", &d);
    assert_eq!(so.exit_code, 0);
    assert!(
        lh_core::caller::caller_proof_file_path(&h.paths, SID, &sub_tc).is_file(),
        "sub Pre exit 0 must have its proof file on disk"
    );

    let m = defer_matcher(reason, 23);
    let v_before = provenance_view_for(&h.paths, SID, &m, now_ms());
    assert!(
        !v_before.all_resolved,
        "sub tcid not in wire yet -> all_resolved=false so retry loop runs"
    );

    let sb = h.state_bytes();
    let t0 = Instant::now();
    let sub_err = tool_defer_handoff(&h.paths, &d)
        .expect_err("sub MCP with unlanded wire must reject after retry");
    let wall = t0.elapsed().as_millis();
    assert!(
        wall >= 900,
        "unlanded sub proof triggers bounded [50,150,350,500]ms retries (>=~1s), got {wall}ms; err={}",
        sub_err.message()
    );
    assert_eq!(
        h.state_bytes(),
        sb,
        "sub rejected MCP leaves state.json bytes unchanged"
    );
    let main_pending_id = h
        .lh_pending()
        .iter()
        .find(|e| e["tool_call_id"] == json!(main_tc))
        .and_then(|e| e["id"].as_str())
        .unwrap_or("")
        .to_string();
    assert!(!main_pending_id.is_empty(), "main pending proof id present");
    assert!(
        !h.consumed_ids().contains(&main_pending_id),
        "main proof id NOT consumed by sub"
    );

    // Now sub wire tool.call lands in agent-1 wire -> sub still rejected (non-main/mixed), main id still unconsumed.
    h.write_wire_for_tcid("agent-1", "defer_handoff", &d, &sub_tc);
    let v_landed = provenance_view_for(&h.paths, SID, &m, now_ms());
    assert!(v_landed.all_resolved);
    assert_eq!(
        v_landed.owners.get(&sub_tc).map(String::as_str),
        Some("agent-1")
    );
    assert!(
        tool_defer_handoff(&h.paths, &d).is_err(),
        "sub still rejected after wire lands"
    );
    assert_eq!(
        h.consumed_ids().len(),
        0,
        "neither proof consumed by sub attempts"
    );

    // A main defer with DIFFERENT args (no sub candidate matches its matcher) succeeds once immediately.
    let d_main_only =
        json!({"session_id": SID, "minutes": 31, "reason": "main-distinct-clean-reason"});
    h.pre_hook_as("main", "defer_handoff", &d_main_only);
    assert!(
        h.defer_ok(&d_main_only),
        "main clean non-shared call succeeds once"
    );
    assert_eq!(h.consumed_ids().len(), 1);
}

#[test]
fn r9_d_original_six_attacks_blocked_at_pre_exit2_and_direct_mcp_no_proof() {
    // 6 R3-F1 attack shapes: (MCP tools/call bare name, host Pre full name, args builder).
    let quote_cont = "老板批准工具链持续指令测试原话";
    let quote_par = "老板批准子代理并行测试原话";
    let quote_mode = "请把意图闸切到自动补全模式";
    type R9Case = (&'static str, &'static str, Box<dyn Fn(&Home) -> Value>);
    let cases: Vec<R9Case> = vec![
        (
            "defer_handoff",
            "mcp__lighthouse-assistant__defer_handoff",
            Box::new(|_h| json!({"session_id": SID, "minutes": 17, "reason": "t1b"})),
        ),
        (
            "record_continuation_directive",
            "mcp__lighthouse-assistant__record_co_-20324490",
            Box::new(move |h| h.grant_args(quote_cont)),
        ),
        (
            "record_continuation_directive",
            "mcp__lighthouse-assistant__record_co_-20324490",
            Box::new(
                move |h| json!({"session_id": SID, "goal_id": h.gid, "action": "grant", "allow_subagent_parallel": true, "source_quote": quote_par}),
            ),
        ),
        (
            "record_intent_review",
            "mcp__lighthouse-assistant__record_in_-31e93e2c",
            Box::new(move |h| h.mode_args(quote_mode)),
        ),
        (
            "adopt_handoff",
            "mcp__lighthouse-assistant__adopt_handoff",
            Box::new(|_h| json!({"session_id": SID, "handoff_id": "h_r9_direct_mcp_adopt"})),
        ),
        (
            "request_window_switch",
            "mcp__lighthouse-assistant__request_wi_7e90185c",
            Box::new(|h| h.switch_args("进度\n下一步", true)),
        ),
    ];
    let names = [
        "T1b-defer",
        "T2-continuation-grant",
        "T3-parallel-grant",
        "T4-intent-mode",
        "AD3-adopt",
        "T8-switch-dry",
    ];
    for (idx, (mcp_name, pre_name, mk)) in cases.iter().enumerate() {
        let h = Home::new(
            &format!("r9-six-{}", idx),
            json!({"relay_require_context": false, "launch": "none"}),
        );
        for q in [quote_cont, quote_par, quote_mode] {
            h.user_prompt(q);
        }
        let args = mk(&h);
        if *mcp_name == "adopt_handoff" {
            let prj_root = lh_core::paths::find_project_root(&h.project_str)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| h.project_str.clone());
            let gid_c = h.gid.clone();
            update_state(&h.paths, &UpdateOptions::default(), move |s| {
                s.handoffs.push(lh_core::Handoff::new(
                    json!({
                        "id": "h_r9_direct_mcp_adopt",
                        "status": "failed",
                        "launch_outcome": "not_created",
                        "to": SID,
                        "goal_id": gid_c,
                        "project_root": prj_root,
                        "cwd": prj_root,
                        "at": now_ms(),
                    })
                    .as_object()
                    .unwrap()
                    .clone(),
                ));
            })
            .unwrap()
            .unwrap();
        }

        let cp_root = h.paths.state_dir.join("caller_proofs");
        std::fs::create_dir_all(&cp_root).unwrap();
        let blocker = lh_core::caller::caller_proofs_session_dir(&h.paths, SID);
        std::fs::write(&blocker, b"blocker").unwrap();

        let tcid = caller_fixture::unique_tool_call_id();
        let pre_payload =
            caller_fixture::real_pre_payload(SID, &h.project_str, pre_name, &args, &tcid);
        let pre = run_hook("pre-tool-use", &pre_payload, &h.paths, now_ms());
        assert_eq!(
            pre.exit_code, 2,
            "{}: Pre write fail must exit 2",
            names[idx]
        );
        assert!(pre.stdout.is_empty());

        // Bypass Pre entirely and hit real production MCP dispatch with NO proof on disk.
        std::fs::remove_file(&blocker).unwrap();
        let (ok, detail) = r9_dispatch_tool(&h.paths, mcp_name, &args);
        assert!(
            !ok,
            "{}: direct MCP without Pre proof must NEVER succeed: {detail}",
            names[idx]
        );
        assert!(
            detail.contains("主会话") || detail.contains("来源") || detail.contains("凭据"),
            "{}: rejection must come from provenance gate, got: {detail}",
            names[idx]
        );
        assert!(
            h.consumed_ids().is_empty(),
            "{}: no proof consumed on rejected call",
            names[idx]
        );
        assert!(
            h.lh_pending().is_empty(),
            "{}: zero pending proof files in caller_proofs dir",
            names[idx]
        );
        if *mcp_name == "record_continuation_directive" {
            assert!(
                h.cont_state().is_none(),
                "{}: continuation goal state untouched",
                names[idx]
            );
        }
        assert!(
            load_state(&h.paths).unwrap().sessions[SID]
                .get_extra("subagent_parallel_until")
                .is_none(),
            "{}: subagent_parallel_until must stay unset",
            names[idx]
        );
    }
}

#[test]
fn r9_d_hook_tool_matches_base_exact_server_matrix_and_zero_foreign_writes() {
    use lh_core::caller::hook_tool_matches_base;
    for good in [
        "defer_handoff",
        "mcp__lighthouse-assistant__defer_handoff",
        "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff",
    ] {
        assert!(
            hook_tool_matches_base(good, "defer_handoff"),
            "{good} must match defer_handoff"
        );
    }
    for bad in [
        "mcp__evil__defer_handoff",
        "mcp__evil_lighthouse-assistant__defer_handoff",
        "mcp__plugin-lighthouse__defer_handoff",
        "mcp__evil__request_wi_7e90185c",
        "mcp__evil__record_co_-20324490",
        "mcp__plugin-lighthouse__record_co_-20324490",
    ] {
        assert!(
            !hook_tool_matches_base(bad, "defer_handoff"),
            "{bad} must NOT match defer_handoff"
        );
        assert!(
            !hook_tool_matches_base(bad, "record_continuation_directive"),
            "{bad} must NOT match record_co"
        );
        assert!(
            !hook_tool_matches_base(bad, "request_window_switch"),
            "{bad} must NOT match request_wi"
        );
    }
    assert!(hook_tool_matches_base(
        "mcp__lighthouse-assistant__request_wi_7e90185c",
        "request_window_switch"
    ));
    assert!(hook_tool_matches_base(
        "mcp__plugin-lighthouse_lighthouse-assistant__record_co_-20324490",
        "record_continuation_directive"
    ));

    let h = Home::new("r9-foreign-zero-write", json!({}));
    for bad_tool in [
        "mcp__evil__defer_handoff",
        "mcp__evil__request_wi_7e90185c",
        "mcp__plugin-lighthouse__record_co_-20324490",
    ] {
        let (out, _, _) = h.run_real_pre(bad_tool, &json!({"session_id": SID, "minutes": 5}));
        assert_eq!(out.exit_code, 0);
        assert_eq!(
            h.lh_pending().len(),
            0,
            "{bad_tool} must write ZERO pending proofs"
        );
    }
    assert!(
        !h.paths.state_dir.join("caller_proofs").exists(),
        "foreign-only tools never create caller_proofs directory"
    );

    for good_tool in [
        "mcp__lighthouse-assistant__defer_handoff",
        "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff",
    ] {
        let (out, _, _) = h.run_real_pre(good_tool, &json!({"session_id": SID, "minutes": 5}));
        assert_eq!(out.exit_code, 0);
    }
    assert_eq!(h.lh_pending().len(), 2);
}

#[test]
fn r9_d_ttl_64_cap_and_consumed512_contract_preserved() {
    let h = Home::new("r9-ttl-64", json!({}));
    let m = defer_matcher("ttl-pure", 5);
    let d = json!({"session_id": SID, "minutes": 5, "reason": "ttl-pure"});
    let st = load_state(&h.paths).unwrap();
    let sess = &st.sessions[SID];
    let now = now_ms();
    let view_ok = ProvenanceView {
        owners: [("t1".to_string(), "main".to_string())]
            .into_iter()
            .collect(),
        all_resolved: true,
        unproven_non_main_calls: false,
    };
    for (at, should_pass) in [
        (now - 61_000, false),
        (now + 6_000, false),
        (now + 1_500, true),
    ] {
        let entries = vec![
            json!({"id":"e-ttl","tool_call_id":"t1","tool":"defer_handoff","input":d,"at":at}),
        ];
        let r = select_main_provenance(&entries, sess, &m, now, &view_ok);
        assert_eq!(
            r.is_ok(),
            should_pass,
            "at offset {} expected pass={}",
            at - now,
            should_pass
        );
    }
    let _ = m;

    // TTL filter lives in selection (`is_provenance_candidate`), GC physically removes on next write.
    let p_old = caller_fixture::real_pre_payload(
        SID,
        &h.project_str,
        "defer_handoff",
        &d,
        "tool_expired_old_1",
    );
    lh_core::record_pending_caller_tool_call(&h.paths, SID, &p_old, now_ms() - 61_000).unwrap();
    let m_ttl = defer_matcher("ttl-pure", 5);
    assert!(
        select_main_provenance(&h.lh_pending(), sess, &m_ttl, now_ms(), &view_ok).is_err(),
        "expired proof (>60s) not selectable"
    );
    assert_eq!(
        select_main_provenance(&h.lh_pending(), sess, &m_ttl, now_ms(), &view_ok).unwrap_err(),
        r#"已短暂等待 wire.jsonl 落盘，仍无法从会话记录确认本次调用来自主会话。请核对本窗口 session_id 并重试；若这是子代理调用，请停止——子代理不得交班/暂停/绑定灯塔目标。"#
    );
    let (out_fresh, fresh_tc, _) = h.run_real_pre(
        "defer_handoff",
        &json!({"session_id": SID, "minutes": 5, "reason": "fresh-after-gc"}),
    );
    assert_eq!(out_fresh.exit_code, 0);
    assert_eq!(h.lh_pending().len(), 1);
    assert_eq!(
        r9_count_json_files(&lh_core::caller::caller_proofs_session_dir(&h.paths, SID)),
        1
    );
    assert!(
        !lh_core::caller::caller_proof_file_path(&h.paths, SID, "tool_expired_old_1").exists(),
        "GC physically removed expired proof file on subsequent Pre write"
    );
    assert_eq!(h.lh_pending()[0]["tool_call_id"], json!(fresh_tc));

    // 65 distinct Pre calls with strictly increasing `at` -> newest 64 retained, oldest evicted.
    let h65 = Home::new("r9-65-pre", json!({}));
    let base_now = now_ms();
    let mut first_tc = String::new();
    let mut last_tc = String::new();
    for i in 0..65usize {
        let tcid = format!("tool_cap65_tcid_{i:03}");
        let args = json!({"session_id": SID, "minutes": 8, "reason": format!("cap65-{i}")});
        let p =
            caller_fixture::real_pre_payload(SID, &h65.project_str, "defer_handoff", &args, &tcid);
        lh_core::record_pending_caller_tool_call(&h65.paths, SID, &p, base_now + i as i64).unwrap();
        if i == 0 {
            first_tc = tcid.clone();
        }
        last_tc = tcid;
    }
    let pend65 = h65.lh_pending();
    assert_eq!(pend65.len(), 64, "read view keeps newest 64");
    assert_eq!(
        r9_count_json_files(&lh_core::caller::caller_proofs_session_dir(&h65.paths, SID)),
        64
    );
    assert!(
        !lh_core::caller::caller_proof_file_path(&h65.paths, SID, &first_tc).exists(),
        "oldest (1st) proof evicted at 65th write"
    );
    assert!(
        !pend65.iter().any(|e| e["tool_call_id"] == json!(first_tc)),
        "oldest proof not selectable in view"
    );
    assert!(
        pend65.iter().any(|e| e["tool_call_id"] == json!(last_tc)),
        "newest (65th) proof retained"
    );
}

#[test]
fn r9_d_corrupt_sibling_file_cannot_clear_mixed_or_break_valid_main() {
    // Case 1: valid main + valid sub (mixed) + corrupt sibling -> still mixed reject.
    let h = Home::new("r9-corrupt-mixed", json!({}));
    let d = json!({"session_id": SID, "minutes": 26, "reason": "corrupt-mixed"});
    h.pre_hook_as("main", "defer_handoff", &d);
    h.pre_hook_as("agent-9", "defer_handoff", &d);
    let sess_dir = lh_core::caller::caller_proofs_session_dir(&h.paths, SID);
    std::fs::write(sess_dir.join("corrupt-injected.json"), b"{not valid json").unwrap();
    let sb = h.state_bytes();
    assert!(
        tool_defer_handoff(&h.paths, &d).is_err(),
        "mixed reject preserved despite corrupt sibling"
    );
    assert_eq!(h.state_bytes(), sb);

    // Case 2: valid main + corrupt sibling (and mismatched filename file) -> main still succeeds once.
    let h2 = Home::new("r9-corrupt-main", json!({}));
    let d2 = json!({"session_id": SID, "minutes": 27, "reason": "corrupt-main-clean"});
    h2.pre_hook_as("main", "defer_handoff", &d2);
    let sess_dir2 = lh_core::caller::caller_proofs_session_dir(&h2.paths, SID);
    std::fs::write(sess_dir2.join("broken-one.json"), b"[1,2,").unwrap();
    std::fs::write(
        sess_dir2.join("wrongname.json"),
        json!({"id":"x","tool_call_id":"other-tc","tool":"defer_handoff","input":d2,"at":now_ms()})
            .to_string(),
    )
    .unwrap();
    assert!(
        h2.defer_ok(&d2),
        "valid main proof still works with unrelated corrupt sibling files"
    );
    assert_eq!(h2.consumed_ids().len(), 1);
}

#[test]
fn r9_c_wire_scan_prefilter_structural_parse_count_reverse_and_conflict() {
    let h = Home::new("r9-scan-prefilter", json!({}));
    let tc = caller_fixture::unique_tool_call_id();
    // Huge irrelevant wire content: 4000 malformed lines containing "tool.call" WITHOUT our tc,
    // plus large lines containing our tc inside tool.result/text but NOT tool.call marker.
    let big_junk = "j".repeat(900);
    let mut lines = String::new();
    for _ in 0..4000 {
        lines.push_str(&format!(
            "{{\"type\":\"tool.call\",\"broken\":\"{big_junk}\""
        )); // missing close -> invalid JSON, lacks target tc
        lines.push('\n');
    }
    for _ in 0..2000 {
        lines.push_str(&format!("{{\"type\":\"tool.result\",\"note\":\"{tc} {big_junk}\",\"event\":{{\"type\":\"tool.result\",\"toolCallId\":\"{tc}\"}}}}"));
        lines.push('\n');
    }
    // Target tool.call appended near END -> reverse scan hits it quickly.
    lines.push_str(
        &caller_fixture::wire_tool_call_record(
            "main",
            "Bash",
            &json!({"command": "echo hi"}),
            &tc,
            now_ms(),
        )
        .to_string(),
    );
    lines.push('\n');
    std::fs::write(&h.main_wire, lines).unwrap();

    let (owner, parsed_cnt) = lh_core::caller::resolve_tool_call_owner_parsed_line_count(
        &h.paths,
        SID,
        &tc,
        Some("Bash"),
    );
    assert_eq!(
        owner.as_deref(),
        Some("main"),
        "owner resolved from tail despite huge unrelated history"
    );
    assert!(
        parsed_cnt <= 2,
        "line prefilter must skip all non-tcid/non-tool.call lines before serde_json: parsed={parsed_cnt} (want <=2 out of ~12000 lines)"
    );

    // Cross-wire conflict still detected (all wires checked, reverse early only on >=2 owners).
    h.append_wire(
        "agent-7",
        &caller_fixture::wire_tool_call_record(
            "agent-7",
            "Bash",
            &json!({"command": "echo other"}),
            &tc,
            now_ms(),
        ),
    );
    assert_eq!(
        lh_core::caller::resolve_tool_call_owner(&h.paths, SID, &tc, Some("Bash")),
        None,
        "same tcid in main and agent-7 wires -> conflict -> None"
    );

    // Non-matching tool_name in resolve owner does not spoof main when payload name differs.
    assert_eq!(
        lh_core::caller::resolve_tool_call_owner(&h.paths, SID, &tc, Some("Read")),
        None
    );
}
