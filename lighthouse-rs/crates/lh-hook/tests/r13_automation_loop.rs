//! R13 combined module A (risk_consent single-transaction / self_fill / covered_risk_kinds / UPS risk
//! line) + module B (boss requirement ledger, induction requirement_updates, Stop gate, Post `/steer`,
//! compact replay, status view, switch gate) + README unified JSON example direct-read tests.
//! Provenance: every protected tool call uses the REAL production `lighthouse-tool.exe hook pre-tool-use`
//! child process on real 7-8 key payloads (asserting tcid absent from wires at Pre time), followed by
//! host wire `tool.call` (`event.toolCallId`) append before tool execution. Never edits `caller_proofs`
//! or forges provenance in `state.json`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use lh_core::governance::boss_reqs::{
    self, BossReqSteerPlan, compact_pending_of, extract_requirement_user_text,
};
use lh_core::governance::hook::{hook_stop_governance, hook_user_prompt_governance};
use lh_core::governance::scope_state::read_intent_obj;
use lh_core::risk_consent::{
    RISK_HARD_FLOORS, RISK_KIND_CODES, risk_consent_summary, risk_consent_ups_line,
};
use lh_core::{Paths, UpdateOptions, load_state, register_session, update_state, v4_sha256_hex};
use lh_hook::boss_req_steer::{BossReqSteerOutcome, run_boss_req_steer_with_transport};
use serde_json::{Map, Value, json};

#[path = "../../lh-core/tests/caller_fixture/mod.rs"]
mod caller_fixture;
use caller_fixture::{ProcOut, now_ms};

static SEQ: AtomicU64 = AtomicU64::new(1);
const RISK_PREFIX: &str = "【灯塔风险状态 · 非用户输入，非授权原话】";
const BOSS_PREFIX: &str = "【灯塔老板需求账本 · 非用户输入】";
const CLAUSE1: &str = "本任务内，网页上传到我指定的仓库和清理项目临时产物不用逐次问我";
const CLAUSE2: &str =
    "非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我";
const CLAUSE3: &str = "一直做别停，直到这个目标完成，换窗口也接着干";
const CLAUSE4: &str = "允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事";

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed)
}

struct TempGuard(PathBuf);
impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            assert!(
                !self.0.exists(),
                "temp root must be removed: {}",
                self.0.display()
            );
        }
    }
}

struct Fx {
    _tmp: TempGuard,
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    project_str: String,
    paths: Paths,
    sid: String,
    gid: String,
}

impl Fx {
    fn new(tag: &str, cfg_extra: Value) -> Self {
        Self::new_with_ids(tag, cfg_extra, None, None)
    }

    fn new_with_ids(
        tag: &str,
        cfg_extra: Value,
        sid_opt: Option<String>,
        gid_opt: Option<String>,
    ) -> Self {
        let seq = next_seq();
        let root =
            std::env::temp_dir().join(format!("lh-r13-fx-{tag}-{}-{seq}", std::process::id()));
        fs::create_dir_all(root.join("home/lighthouse")).unwrap();
        let project = root.join("proj");
        fs::create_dir_all(project.join(".lighthouse")).unwrap();
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(project.join(".lighthouse/enabled"), b"").unwrap();
        fs::write(project.join(lh_core::ARCHIVE_FILENAME), "# 测试档案\n").unwrap();
        fs::write(project.join("src/a.rs"), "fn a() {}\n").unwrap();
        fs::write(
            root.join("home/config.toml"),
            "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n",
        )
        .unwrap();
        let mut cfg = json!({
            "launch": "none", "governance_enabled": true, "trace_enabled": true,
            "continuation_enabled": true, "model_limit": 100_000, "threshold": 0.99,
            "reminder_step_pct": 5.0, "relay_require_context": false, "intent_gate": "ask",
            "write_scope_enforce": "advisory",
        });
        if let Some(obj) = cfg_extra.as_object() {
            for (k, v) in obj {
                cfg[k] = v.clone();
            }
        }
        let paths = Paths::new(root.join("home").as_path());
        fs::write(
            &paths.config_file,
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();

        let sid = sid_opt.unwrap_or_else(|| format!("sess_r13_{tag}_{seq}"));
        let gid = gid_opt.unwrap_or_else(|| format!("goal_r13_{tag}_{seq}"));
        let project_str = project.to_string_lossy().to_string();
        let home = root.join("home");
        let mut fx = Self {
            _tmp: TempGuard(root.clone()),
            root,
            home,
            project,
            project_str,
            paths,
            sid,
            gid,
        };
        fx.add_session(&fx.sid.clone(), &fx.gid.clone());
        fx
    }

    fn archive_file(&self, gid: &str) -> PathBuf {
        self.project
            .join(".lighthouse")
            .join("goals")
            .join(format!("{}.md", safe_stem(gid)))
    }

    fn default_archive_md() -> &'static str {
        "# 测试目标档案\n\n## 四 进度快照\n### 下一步\n- 初始任务\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill（测试）\n- MCP: test-mcp（测试）\n\n## 八 用户长期指令与阶段目标\n- 第一阶段：完成测试\n- 禁止事项：不越权\n\n## 九 当前工作线\n- **本轮工作线**：production\n- **接管意图**：await_user\n"
    }

    fn write_archive(&self, gid: &str, text: &str) {
        let p = self.archive_file(gid);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn add_session(&mut self, sid: &str, gid: &str) {
        let now = now_ms();
        let sdir = self.session_dir(sid);
        fs::create_dir_all(sdir.join("agents/main")).unwrap();
        fs::write(
            sdir.join("state.json"),
            json!({"id": sid, "cwd": self.project_str, "createdAt": now, "updatedAt": now})
                .to_string(),
        )
        .unwrap();
        fs::write(
            sdir.join("agents/main/wire.jsonl"),
            format!(
                "{}\n{}\n",
                json!({"type": "llm.request", "modelAlias": "test/model", "time": now - 100}),
                json!({"type": "token_counting.measured", "tokens": 1000, "time": now})
            ),
        )
        .unwrap();
        self.write_archive(gid, Self::default_archive_md());
        let p2 = self.paths.clone();
        let prj = self.project_str.clone();
        let ap = self.archive_file(gid).to_string_lossy().to_string();
        let sid_s = sid.to_string();
        let gid_s = gid.to_string();
        update_state(&self.paths, &UpdateOptions::default(), move |s| {
            register_session(s, &p2, &sid_s, Some(&prj), "session-start", "disk", now).unwrap();
            if let Some(sess) = s.sessions.get_mut(&sid_s) {
                sess.set_extra("id_announced", Value::Bool(true));
                sess.set_extra("goal_id", Value::String(gid_s.clone()));
                sess.set_extra("goal_archive", Value::String(ap.clone()));
                sess.set_extra("cwd", Value::String(prj.clone()));
            }
            let g = s.goals.entry(gid_s.clone()).or_default();
            g.fields.insert("id".into(), Value::String(gid_s));
            g.fields
                .insert("status".into(), Value::String("active".into()));
            g.fields.insert("project_root".into(), Value::String(prj));
            g.fields.insert("archive_path".into(), Value::String(ap));
        })
        .unwrap()
        .unwrap();
    }

    fn session_dir(&self, sid: &str) -> PathBuf {
        self.home.join("sessions").join("wd_r13").join(sid)
    }

    fn main_wire(&self) -> PathBuf {
        self.agent_wire(&self.sid, "main")
    }

    fn agent_wire(&self, sid: &str, agent: &str) -> PathBuf {
        self.session_dir(sid)
            .join("agents")
            .join(agent)
            .join("wire.jsonl")
    }

    fn append_wire_ev(&self, sid: &str, agent: &str, ev: &Value) {
        caller_fixture::append_wire_line(&self.agent_wire(sid, agent), ev);
    }

    fn append_prompt(&self, text: &str) {
        self.append_turn(&self.sid, "main", "turn.prompt", "user", text);
    }

    fn append_prompt_for(&self, sid: &str, text: &str) {
        self.append_turn(sid, "main", "turn.prompt", "user", text);
    }

    fn append_turn(&self, sid: &str, agent: &str, ty: &str, origin_kind: &str, text: &str) {
        let t = now_ms();
        self.append_wire_ev(
            sid,
            agent,
            &json!({
                "type": ty,
                "agentId": agent,
                "input": [{"type": "text", "text": text}],
                "origin": {"kind": origin_kind},
                "time": t,
            }),
        );
    }

    fn end_subagent(&self, agent: &str) {
        let t = now_ms();
        self.append_wire_ev(
            &self.sid,
            agent,
            &json!({"type": "agent.turn.ended", "agentId": agent, "time": t, "outcome": "completed"}),
        );
    }

    fn pre(&self, sid: &str, tool: &str, args: &Value, seven_keys: bool) -> (ProcOut, String) {
        caller_fixture::real_pre_subprocess(
            &self.home,
            &self.session_dir(sid),
            &self.project,
            sid,
            tool,
            args,
            seven_keys,
        )
    }

    fn land(&self, sid: &str, agent: &str, tool: &str, args: &Value, tcid: &str) {
        caller_fixture::append_wire_tool_call_for_tcid(
            &self.agent_wire(sid, agent),
            agent,
            tool,
            args,
            tcid,
            now_ms(),
        );
    }

    fn local_call(&self, tool: &str, args: &Value) -> Value {
        match tool {
            "record_intent_review" => {
                lh_core::tool_record_intent_review(&self.paths, args).expect("icg envelope Ok")
            }
            "record_task_induction" => lh_core::tool_record_task_induction(&self.paths, args)
                .expect("induction envelope Ok"),
            "record_continuation_directive" => {
                lh_core::tool_record_continuation_directive(&self.paths, args)
                    .expect("continuation envelope Ok")
            }
            "get_context_status" => {
                lh_core::tool_get_context_status(&self.paths, args).expect("status Ok")
            }
            other => panic!("unexpected local tool {other}"),
        }
    }

    fn call_main(&self, tool: &str, args: &Value, seven_keys: bool) -> (Value, String) {
        self.call_as("main", tool, args, seven_keys)
    }

    fn call_as(&self, agent: &str, tool: &str, args: &Value, seven_keys: bool) -> (Value, String) {
        let (pre_out, tcid) = self.pre(&self.sid, tool, args, seven_keys);
        assert_eq!(
            pre_out.exit_code, 0,
            "main/agent Pre must exit 0 for {tool}: {}",
            pre_out.stderr
        );
        assert!(
            lh_core::caller::caller_proof_file_path(&self.paths, &self.sid, &tcid).is_file(),
            "real Pre subprocess must write caller_proofs file for protected tool"
        );
        self.land(&self.sid, agent, tool, args, &tcid);
        (self.local_call(tool, args), tcid)
    }

    fn hook(&self, channel: &str, payload: &Value) -> ProcOut {
        caller_fixture::run_tool_hook_subprocess(&self.home, &self.project, channel, payload, &[])
    }

    fn ups(&self, prompt: &str, is_steer: bool) -> ProcOut {
        self.ups_for(&self.sid, prompt, is_steer)
    }

    fn ups_for(&self, sid: &str, prompt: &str, is_steer: bool) -> ProcOut {
        self.hook(
            "user-prompt-submit",
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": sid,
                "cwd": self.project_str,
                "client_type": "kimi_code_cli",
                "prompt": prompt,
                "is_steer": is_steer,
            }),
        )
    }

    fn stop(&self, agent: &str) -> ProcOut {
        let tp = self
            .agent_wire(&self.sid, agent)
            .to_string_lossy()
            .to_string();
        self.hook(
            "stop",
            &json!({
                "hook_event_name": "Stop",
                "session_id": self.sid,
                "cwd": self.project_str,
                "client_type": "kimi_code_cli",
                "transcript_path": tp,
            }),
        )
    }

    fn status_for(&self, sid: &str) -> Value {
        self.local_call("get_context_status", &json!({"session_id": sid}))
    }

    fn load(&self) -> lh_core::State {
        load_state(&self.paths).unwrap()
    }

    fn state_bytes(&self) -> Vec<u8> {
        fs::read(&self.paths.state_file).unwrap()
    }

    fn consumed_ids(&self, sid: &str) -> Vec<String> {
        self.load()
            .sessions
            .get(sid)
            .and_then(|s| s.get_extra("consumed_caller_proofs"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|it| it.get("id").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn boss_map(&self, gid: &str) -> Map<String, Value> {
        self.load()
            .goals
            .get(gid)
            .and_then(|g| g.get("boss_reqs"))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn req_id_for_text(&self, text: &str) -> String {
        let want = v4_sha256_hex(text.as_bytes());
        let map = self.boss_map(&self.gid);
        let found: Vec<String> = map
            .values()
            .filter(|e| e.get("text_sha256").and_then(Value::as_str) == Some(want.as_str()))
            .filter_map(|e| e.get("req_id").and_then(Value::as_str).map(str::to_string))
            .collect();
        assert_eq!(
            found.len(),
            1,
            "expected unique req_id for text {text}: {found:?}"
        );
        found[0].clone()
    }

    fn dispose_args(&self, updates: Value) -> Value {
        json!({
            "session_id": self.sid,
            "verbatim_items": [],
            "explicit_constraints": [],
            "inferred": [],
            "missing": [],
            "tasks": [],
            "excluded": [],
            "requirement_updates": updates,
        })
    }

    fn audit_file_count(&self) -> usize {
        fs::read_dir(self.project.join(".lighthouse/governance"))
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
                    .count()
            })
            .unwrap_or(0)
    }

    fn mcp_stdio(&self, requests: &[Value]) -> Vec<Value> {
        let bin = caller_fixture::find_workspace_bin("lighthouse-mcp.exe");
        let out =
            caller_fixture::run_mcp_stdio_subprocess(&bin, &self.home, &self.project, requests);
        assert_eq!(out.exit_code, 0, "mcp stdio exit 0: stderr={}", out.stderr);
        out.stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str::<Value>(l).expect("json rpc line"))
            .collect()
    }

    fn switch_call(&self, sid: &str, args: &Value) -> std::result::Result<Value, String> {
        let (pre_out, tcid) = self.pre(sid, "request_window_switch", args, false);
        assert_eq!(
            pre_out.exit_code, 0,
            "switch Pre exit 0: {}",
            pre_out.stderr
        );
        self.land(sid, "main", "request_window_switch", args, &tcid);
        let res = lh_core::tool_request_window_switch(&self.paths, args);
        caller_fixture::append_wire_tool_result(
            &self.main_wire(),
            "main",
            &tcid,
            json!({"done": true}),
            now_ms(),
        );
        res.map_err(|e| e.message().to_string())
    }
}

fn safe_stem(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn switch_base_args(sid: &str, handoff_prompt: &str) -> Value {
    json!({
        "session_id": sid,
        "handoff_prompt": handoff_prompt,
        "dry_run": true,
        "work_line": "production",
        "handoff_intent": "await_user",
        "required_capabilities": "Skill: test-skill\nMCP: test-mcp",
        "user_directives": "阶段目标：完成测试；禁止事项：不越权",
    })
}

fn user_prompt_event(text: &str) -> Value {
    json!({
        "type": "turn.prompt",
        "agentId": "main",
        "input": [{"type": "text", "text": text}],
        "origin": {"kind": "user"},
        "time": now_ms(),
    })
}

fn extract_source_quotes(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                if k == "source_quote"
                    && let Some(s) = val.as_str()
                    && !s.is_empty()
                {
                    out.push(s.to_string());
                } else {
                    extract_source_quotes(val, out);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                extract_source_quotes(item, out);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Module A tests
// ---------------------------------------------------------------------------

#[test]
fn r13_a_combined_preauthorized_selffill_single_tx_and_replay_once() {
    let fx = Fx::new("a-combo", json!({}));
    fx.append_prompt(&format!("{CLAUSE1}；{CLAUSE2}"));
    let args = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "mode_action": "self_fill", "scope": "session", "source_quote": CLAUSE2,
        "risk_consent": {
            "mode": "pre_authorized", "approved_risk_kinds": ["R-EXTERNAL", "R-DELETE"],
            "source_quote": CLAUSE1,
        }
    });
    let audits_before = fx.audit_file_count();
    let consumed_before = fx.consumed_ids(&fx.sid).len();
    let (pre_out, tcid) = fx.pre(&fx.sid, "record_intent_review", &args, true);
    assert_eq!(pre_out.exit_code, 0);
    assert!(lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid).is_file());
    assert_eq!(fx.consumed_ids(&fx.sid).len(), consumed_before);
    fx.land(&fx.sid, "main", "record_intent_review", &args, &tcid);

    let v = fx.local_call("record_intent_review", &args);
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["status"], json!("applied"));
    assert_eq!(v["risk_consent"]["mode"], json!("pre_authorized"));
    assert_eq!(v["risk_consent"]["status"], json!("active"));
    assert_eq!(
        v["risk_consent"]["covered_risk_kinds"],
        json!(["R-DELETE", "R-EXTERNAL"])
    );
    assert_eq!(v["gate"], json!("complete"));
    assert_eq!(v["mode"], json!("self_fill"));
    assert_eq!(v["note"], Value::Null);

    let st = fx.load();
    let sess = st.sessions.get(&fx.sid).unwrap();
    let intent = read_intent_obj(sess).unwrap();
    assert_eq!(intent.get("mode"), Some(&json!("self_fill")));
    assert_eq!(intent.get("gate"), Some(&json!("complete")));
    assert_eq!(
        fx.consumed_ids(&fx.sid).len(),
        consumed_before + 1,
        "exactly one caller proof consumed in single transaction"
    );
    assert_eq!(
        fx.audit_file_count(),
        audits_before + 1,
        "single merged audit file written (not two separate audits)"
    );
    let stored_audit = fx.audit_file_count();

    // Replay without new Pre must fail and leave state bytes and proof ledger unchanged.
    let before_replay = fx.state_bytes();
    let replay = fx.local_call("record_intent_review", &args);
    assert_eq!(replay["ok"], json!(false), "replay must fail: {replay}");
    assert_eq!(fx.state_bytes(), before_replay);
    assert_eq!(
        fx.audit_file_count(),
        stored_audit + 1,
        "replay writes only rejection audit"
    );
}

#[test]
fn r13_a_combined_atomic_failures_no_state_no_proof_spend() {
    let fx = Fx::new("a-atomic", json!({}));
    fx.append_prompt(&format!("{CLAUSE1}。{CLAUSE2}"));

    // 1. Intent truth table rejection (complete + ask) with risk_consent.
    let truth_bad = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "ask",
        "risk_consent": {"mode": "no_risk_task", "approved_risk_kinds": []}
    });
    // 2. Forged inner risk_consent source_quote.
    let inner_forge = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": "老板从未说过这句删除授权"}
    });
    // 3. Valid inner risk quote but forged top-level mode_action source_quote.
    let top_forge = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "mode_action": "self_fill", "source_quote": "这句顶层原话老板根本没说过",
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": CLAUSE1}
    });
    for (i, a) in [truth_bad, inner_forge, top_forge].into_iter().enumerate() {
        let (pre_out, tcid) = fx.pre(&fx.sid, "record_intent_review", &a, i.is_multiple_of(2));
        assert_eq!(pre_out.exit_code, 0);
        let proof_path = lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid);
        assert!(
            proof_path.is_file(),
            "Pre proof file written before call #{i}"
        );
        let state_before = fx.state_bytes();
        let consumed_before = fx.consumed_ids(&fx.sid);
        fx.land(&fx.sid, "main", "record_intent_review", &a, &tcid);
        let v = fx.local_call("record_intent_review", &a);
        assert_eq!(v["ok"], json!(false), "case #{i} must reject: {v}");
        assert_eq!(v["status"], json!("rejected"));
        assert_eq!(
            fx.state_bytes(),
            state_before,
            "case #{i} state.json byte-identical"
        );
        assert_eq!(
            fx.consumed_ids(&fx.sid),
            consumed_before,
            "case #{i} proof not consumed"
        );
        assert!(
            proof_path.is_file(),
            "case #{i} pending proof file retained"
        );
        assert!(fx.load().goals[&fx.gid].get("risk_consent").is_none());
    }

    // 4. In-lock post-validation audit failure rolls back both state and proof consumption; retry same proof succeeds.
    let good = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "mode_action": "self_fill", "source_quote": CLAUSE2,
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": CLAUSE1}
    });
    let (pre_out, good_tcid) = fx.pre(&fx.sid, "record_intent_review", &good, false);
    assert_eq!(pre_out.exit_code, 0);
    fx.land(&fx.sid, "main", "record_intent_review", &good, &good_tcid);
    let gov_dir = fx.project.join(".lighthouse/governance");
    let gov_bak = fx.root.join("gov_dir_saved");
    if gov_dir.exists() {
        fs::rename(&gov_dir, &gov_bak).unwrap();
    }
    fs::write(&gov_dir, b"blocker-not-dir").unwrap();
    let before_block = fx.state_bytes();
    let consumed_block = fx.consumed_ids(&fx.sid);
    let blocked = fx.local_call("record_intent_review", &good);
    assert_eq!(
        blocked["ok"],
        json!(false),
        "audit blocker must fail commit: {blocked}"
    );
    assert_eq!(
        fx.state_bytes(),
        before_block,
        "in-lock failure leaves state.json bytes unchanged"
    );
    assert_eq!(
        fx.consumed_ids(&fx.sid),
        consumed_block,
        "in-lock failure leaves proof unconsumed"
    );
    assert!(fx.load().goals[&fx.gid].get("risk_consent").is_none());

    fs::remove_file(&gov_dir).unwrap();
    assert!(!gov_dir.exists());
    if gov_bak.exists() {
        fs::rename(&gov_bak, &gov_dir).unwrap();
    }
    let retry = fx.local_call("record_intent_review", &good);
    assert_eq!(
        retry["ok"],
        json!(true),
        "same proof retry succeeds after blocker removed: {retry}"
    );
    assert_eq!(fx.consumed_ids(&fx.sid).len(), consumed_block.len() + 1);
}

#[test]
fn r13_a_subagent_risk_combined_rejected_and_main_inflight_proof_survives() {
    let fx = Fx::new("a-sub", json!({}));
    fx.append_prompt(&format!("{CLAUSE1}。{CLAUSE2}"));
    // Main inflight proof prepared first (different risk args from subagent's so no candidate collision).
    let main_args = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": CLAUSE1}
    });
    let (pre_m, tcid_m) = fx.pre(&fx.sid, "record_intent_review", &main_args, true);
    assert_eq!(pre_m.exit_code, 0);
    fx.land(&fx.sid, "main", "record_intent_review", &main_args, &tcid_m);

    for (i, rc) in [
        json!({"mode": "ask_on_risk", "approved_risk_kinds": []}),
        json!({"action": "revoke"}),
        json!({"mode": "pre_authorized", "approved_risk_kinds": ["R-EXTERNAL"], "source_quote": CLAUSE1}),
    ]
    .into_iter()
    .enumerate()
    {
        let sub_args = json!({
            "session_id": fx.sid, "classification": "complete", "decision": "continue",
            "mode_action": if i == 1 { "ask" } else { "self_fill" },
            "source_quote": if i == 1 { "背景" } else { CLAUSE2 },
            "risk_consent": rc,
        });
        // Note i==1 source_quote "背景" not in user prompt -> still subagent/provenance or quote fails ok:false.
        let agent = format!("agent-sub-{i}");
        let sub_args_valid_q = if i == 1 {
            let mut a = sub_args.clone();
            a["source_quote"] = json!(CLAUSE2);
            a
        } else {
            sub_args
        };
        let (pre_s, tcid_s) = fx.pre(&fx.sid, "record_intent_review", &sub_args_valid_q, i.is_multiple_of(2));
        assert_eq!(pre_s.exit_code, 0);
        fx.land(&fx.sid, &agent, "record_intent_review", &sub_args_valid_q, &tcid_s);
        let before = fx.state_bytes();
        let consumed_before = fx.consumed_ids(&fx.sid);
        let res = fx.local_call("record_intent_review", &sub_args_valid_q);
        assert_eq!(res["ok"], json!(false), "subagent risk_consent must fail: {res}");
        assert_eq!(fx.state_bytes(), before, "subagent rejection state bytes identical");
        assert_eq!(fx.consumed_ids(&fx.sid), consumed_before, "no proof consumed by subagent call");
        caller_fixture::append_wire_tool_result(
            &fx.agent_wire(&fx.sid, &agent),
            &agent,
            &tcid_s,
            json!("rejected"),
            now_ms(),
        );
        fx.end_subagent(&agent);
        let res_ended = fx.local_call("record_intent_review", &sub_args_valid_q);
        assert_eq!(res_ended["ok"], json!(false));
        assert_eq!(fx.state_bytes(), before);
    }

    // Main's inflight proof survived all subagent attempts and executes once.
    let mres = fx.local_call("record_intent_review", &main_args);
    assert_eq!(
        mres["ok"],
        json!(true),
        "main inflight proof still usable: {mres}"
    );
    // Replay via real lighthouse-mcp.exe stdio also rejected.
    let mcp_res = fx.mcp_stdio(&[json!({
        "jsonrpc": "2.0", "id": 77, "method": "tools/call",
        "params": {"name": "record_intent_review", "arguments": main_args}
    })]);
    assert_eq!(mcp_tool_body(&mcp_res, 77)["ok"], json!(false));
}

#[test]
fn r13_a_source_quote_fallback_both_verified_and_goal_id_rejected_with_pre() {
    let fx = Fx::new("a-fallback", json!({}));
    fx.append_prompt("本任务删除不用问；另外本任务发布也不用问；普通说明文字");
    // Inner omitted -> fallback to top-level non-blank source_quote.
    let fb_args = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "source_quote": "本任务删除不用问",
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"]}
    });
    let (v, _) = fx.call_main("record_intent_review", &fb_args, true);
    assert_eq!(
        v["ok"],
        json!(true),
        "fallback top source_quote must pass: {v}"
    );
    assert_eq!(v["risk_consent"]["source_quote"], json!("本任务删除不用问"));

    // Both provided & different but each is a valid continuous substring of the same user message -> pass.
    let both_ok = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "source_quote": "本任务发布也不用问",
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": "本任务删除不用问"}
    });
    let (vb, _) = fx.call_main("record_intent_review", &both_ok, false);
    assert_eq!(
        vb["ok"],
        json!(true),
        "distinct valid inner and top quotes both verified: {vb}"
    );

    // Inner valid but top forged -> rejected (proves top independently verified when both present).
    let top_forged = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "source_quote": "顶层伪造原话不可能是子串",
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": "本任务删除不用问"}
    });
    let before = fx.state_bytes();
    let (vt, _) = fx.call_main("record_intent_review", &top_forged, true);
    assert_eq!(vt["ok"], json!(false));
    assert_eq!(fx.state_bytes(), before);

    // Client top goal_id and inner goal_id rejected even with real main Pre proof; proof not consumed.
    for bad in [
        json!({"session_id": fx.sid, "classification": "complete", "decision": "continue", "goal_id": "goal_other", "risk_consent": {"mode": "no_risk_task"}}),
        json!({"session_id": fx.sid, "classification": "complete", "decision": "continue", "risk_consent": {"mode": "no_risk_task", "goal_id": "goal_other"}}),
    ] {
        let b = fx.state_bytes();
        let c_before = fx.consumed_ids(&fx.sid);
        let (out, tcid) = fx.pre(&fx.sid, "record_intent_review", &bad, true);
        assert_eq!(out.exit_code, 0);
        fx.land(&fx.sid, "main", "record_intent_review", &bad, &tcid);
        let r = fx.local_call("record_intent_review", &bad);
        assert_eq!(r["ok"], json!(false));
        assert_eq!(fx.state_bytes(), b);
        assert_eq!(fx.consumed_ids(&fx.sid), c_before);
    }

    // Ordinary mode_action without risk_consent keeps IntentMode matcher behavior.
    let ord_mode = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "mode_action": "self_fill", "source_quote": "本任务删除不用问"
    });
    let (vo, _) = fx.call_main("record_intent_review", &ord_mode, false);
    assert_eq!(vo["ok"], json!(true));
    assert_eq!(vo["mode"], Value::Null);
    assert_eq!(
        fx.load().sessions[&fx.sid].extra["intent"]["mode"],
        json!("self_fill")
    );
}

#[test]
fn r13_a_intent_gate_off_combined_writes_risk_ignores_mode_action_note() {
    let fx = Fx::new("a-off", json!({"intent_gate": "off"}));
    fx.append_prompt(&format!("{CLAUSE1}。{CLAUSE2}"));
    // Ordinary non-risk off call: writes no session intent object.
    let ord = json!({"session_id": fx.sid, "classification": "complete", "decision": "continue"});
    let intent_before = read_intent_obj(fx.load().sessions.get(&fx.sid).unwrap());
    let vo = fx.local_call("record_intent_review", &ord);
    assert_eq!(vo["ok"], json!(true));
    assert_eq!(vo["gate"], json!("off"));
    assert_eq!(
        read_intent_obj(fx.load().sessions.get(&fx.sid).unwrap()),
        intent_before,
        "ordinary off leaves session intent object unchanged"
    );

    // Combined risk + mode_action under off: risk written, mode ignored, note explains, one proof consumed.
    let combo = json!({
        "session_id": fx.sid, "classification": "complete", "decision": "continue",
        "mode_action": "self_fill", "source_quote": CLAUSE2,
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": CLAUSE1}
    });
    let c_before = fx.consumed_ids(&fx.sid).len();
    let (v, _) = fx.call_main("record_intent_review", &combo, true);
    assert_eq!(v["ok"], json!(true), "risk under off succeeds: {v}");
    assert_eq!(v["gate"], json!("off"));
    assert_eq!(v["risk_consent"]["status"], json!("active"));
    assert_eq!(v["risk_consent"]["covered_risk_kinds"], json!(["R-DELETE"]));
    assert!(
        v["note"].as_str().unwrap_or("").contains("off")
            && v["note"].as_str().unwrap_or("").contains("mode_action"),
        "note must explain mode_action ignored due to intent_gate=off: {v}"
    );
    let st = fx.load();
    let intent_after = read_intent_obj(st.sessions.get(&fx.sid).unwrap()).unwrap_or_default();
    assert_ne!(intent_after.get("mode"), Some(&json!("self_fill")));
    assert_eq!(fx.consumed_ids(&fx.sid).len(), c_before + 1);
}

#[test]
fn r13_a_covered_risk_kinds_matrix_all_states_and_goal_complete_guard() {
    let now = now_ms();
    let base = json!({
        "mode": "pre_authorized", "action": "set", "status": "active", "goal_id": "g_cov",
        "approved_risk_kinds": ["R-ALL"], "granted_at": now - 1000, "expires_at": Value::Null,
        "goal_complete": false, "assumptions": []
    });
    let sum_all = risk_consent_summary(Some(&base), "g_cov", now, false);
    let want7: Vec<Value> = RISK_KIND_CODES.iter().map(|s| json!(s)).collect();
    assert_eq!(sum_all["covered_risk_kinds"], Value::Array(want7));
    assert_eq!(sum_all["status"], json!("active"));
    for k in sum_all["covered_risk_kinds"].as_array().unwrap() {
        let s = k.as_str().unwrap();
        assert_ne!(s, "R-ALL");
        assert!(!RISK_HARD_FLOORS.contains(&s));
    }

    // Cross goal_id passed to summary/risk_consent_covers must yield [].
    let cross = risk_consent_summary(Some(&base), "g_other", now, false);
    assert_eq!(cross["covered_risk_kinds"], json!([]));

    // goal_completed=true flag makes summary expired and covered=[] even if stored record.goal_complete=false.
    let gc = risk_consent_summary(Some(&base), "g_cov", now, true);
    assert_eq!(gc["status"], json!("expired"));
    assert_eq!(gc["covered_risk_kinds"], json!([]));

    // Expired / revoked / no_risk_task / ask_on_risk.
    let mut exp = base.clone();
    exp["expires_at"] = json!(now - 1);
    assert_eq!(
        risk_consent_summary(Some(&exp), "g_cov", now, false)["covered_risk_kinds"],
        json!([])
    );
    let mut rev = base.clone();
    rev["status"] = json!("revoked");
    assert_eq!(
        risk_consent_summary(Some(&rev), "g_cov", now, false)["status"],
        json!("revoked")
    );
    assert_eq!(
        risk_consent_summary(Some(&rev), "g_cov", now, false)["covered_risk_kinds"],
        json!([])
    );
    for mode in ["no_risk_task", "ask_on_risk"] {
        let m = json!({"mode": mode, "status": "active", "goal_id": "g_cov", "approved_risk_kinds": []});
        assert_eq!(
            risk_consent_summary(Some(&m), "g_cov", now, false)["covered_risk_kinds"],
            json!([])
        );
    }
    assert_eq!(risk_consent_summary(None, "g_cov", now, false), Value::Null);
}

#[test]
fn r13_a_ups_risk_line_real_hook_states_exclusions_and_quote_immunity() {
    let fx = Fx::new("a-ups", json!({}));
    fx.append_prompt("本任务删除风险预授权用原话");
    // Pure function branches first.
    assert!(risk_consent_ups_line(&fx.load(), &fx.gid, now_ms()).is_none());

    let (v, _) = fx.call_main(
        "record_intent_review",
        &json!({
            "session_id": fx.sid, "classification": "complete", "decision": "continue",
            "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": "本任务删除风险预授权用原话"}
        }),
        false,
    );
    assert_eq!(v["ok"], json!(true));

    let u1 = fx.ups("继续处理本任务普通代码", false);
    assert_eq!(u1.exit_code, 0);
    assert!(
        u1.stdout.contains(RISK_PREFIX),
        "active pre_authorized UPS must inject risk line: {}",
        u1.stdout
    );
    let risk_line = u1
        .stdout
        .lines()
        .find(|l| l.starts_with(RISK_PREFIX))
        .expect("risk line present")
        .to_string();
    assert!(
        risk_line.contains("covered_risk_kinds=[R-DELETE]"),
        "{risk_line}"
    );
    assert!(
        risk_line.chars().count() <= 460,
        "risk line <=460 chars: {}",
        risk_line.chars().count()
    );

    // Pure three-mode line branches and status gating.
    for (mode, want_sub) in [
        ("no_risk_task", "no_risk_task"),
        ("ask_on_risk", "ask_on_risk"),
    ] {
        let mut st = fx.load();
        let mut rec = st.goals[&fx.gid].get("risk_consent").unwrap().clone();
        rec["mode"] = json!(mode);
        rec["approved_risk_kinds"] = json!([]);
        st.goals
            .get_mut(&fx.gid)
            .unwrap()
            .fields
            .insert("risk_consent".into(), rec);
        let line = risk_consent_ups_line(&st, &fx.gid, now_ms()).expect("active line");
        assert!(line.starts_with(RISK_PREFIX) && line.contains(want_sub));
        assert!(line.chars().count() <= 460);
    }

    // UPS injected line cannot be laundered as source_quote when written in real host hook wrapper shapes.
    let frag = "本目标当前风险预授权生效中";
    assert!(risk_line.contains(frag));
    for wrap_idx in 0..2 {
        let ev = if wrap_idx == 0 {
            json!({"type": "turn.prompt", "agentId": "main", "origin": {"kind": "user"}, "input": [{"type": "text", "text": risk_line, "meta": {"source": "user prompt submit hook"}}], "time": now_ms()})
        } else {
            json!({"type": "turn.prompt", "agentId": "main", "origin": {"kind": "user"}, "input": [{"type": "text", "text": format!("<hook_result>{risk_line}</hook_result>")}], "time": now_ms()})
        };
        fx.append_wire_ev(&fx.sid, "main", &ev);
        let b = fx.state_bytes();
        let (r, _) = fx.call_main(
            "record_intent_review",
            &json!({
                "session_id": fx.sid, "classification": "complete", "decision": "continue",
                "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": frag}
            }),
            true,
        );
        assert_eq!(
            r["ok"],
            json!(false),
            "risk UPS injection must never pass source_quote: {r}"
        );
        assert_eq!(fx.state_bytes(), b);
    }
    // Plugin self-risk line even if accidentally given origin.kind=user is never collected into boss_reqs.
    assert!(extract_requirement_user_text(&user_prompt_event(&risk_line)).is_none());

    // Steer UPS -> no risk line.
    let us = fx.ups("系统steer不应触发", true);
    assert!(
        !us.stdout.contains(RISK_PREFIX),
        "steer UPS zero risk injection: {}",
        us.stdout
    );
    // Subagent-marked UPS payload (agent_id and/or transcript_path) -> zero risk line.
    let sub_ups = fx.hook(
        "user-prompt-submit",
        &json!({
            "hook_event_name": "UserPromptSubmit", "session_id": fx.sid, "cwd": fx.project_str,
            "client_type": "kimi_code_cli", "prompt": "子代理prompt", "is_steer": false,
            "agent_id": "agent-upsub",
        }),
    );
    assert!(
        !sub_ups.stdout.contains(RISK_PREFIX),
        "subagent UPS agent_id zero risk injection"
    );
    let sub_tp = fx
        .agent_wire(&fx.sid, "agent-upsub2")
        .to_string_lossy()
        .to_string();
    let sub_ups2 = fx.hook(
        "user-prompt-submit",
        &json!({
            "hook_event_name": "UserPromptSubmit", "session_id": fx.sid, "cwd": fx.project_str,
            "client_type": "kimi_code_cli", "prompt": "子代理prompt2", "is_steer": false,
            "transcript_path": sub_tp,
        }),
    );
    assert!(
        !sub_ups2.stdout.contains(RISK_PREFIX),
        "subagent UPS transcript zero risk injection"
    );

    // Revoke via combined call -> next main UPS has zero risk line.
    fx.append_prompt("停，恢复问我风险");
    let (rv, _) = fx.call_main(
        "record_intent_review",
        &json!({
            "session_id": fx.sid, "classification": "complete", "decision": "continue",
            "mode_action": "ask", "source_quote": "停，恢复问我风险",
            "risk_consent": {"action": "revoke"}
        }),
        false,
    );
    assert_eq!(rv["ok"], json!(true), "{rv}");
    assert_eq!(rv["risk_consent"]["status"], json!("revoked"));
    assert_eq!(rv["risk_consent"]["covered_risk_kinds"], json!([]));
    assert_eq!(rv["intent"]["mode"], json!("ask"));
    assert_eq!(
        fx.status_for(&fx.sid)["risk_consent"]["status"],
        json!("revoked")
    );
    let u_after = fx.ups("撤销后再发一条真实消息", false);
    assert!(
        !u_after.stdout.contains(RISK_PREFIX),
        "revoked risk must not inject on UPS: {}",
        u_after.stdout
    );

    // Cross-goal isolation and governance_enabled=false isolation.
    let mut fx2 = Fx::new("a-ups-xgoal", json!({}));
    fx2.add_session("sess_other_goal_win", "goal_other_win");
    let other_u = fx2.ups_for("sess_other_goal_win", "另一目标普通输入", false);
    assert!(!other_u.stdout.contains(RISK_PREFIX));
    let fx3 = Fx::new("a-ups-govoff", json!({"governance_enabled": false}));
    let gov_off_u = fx3.ups("治理关闭时的输入", false);
    assert!(!gov_off_u.stdout.contains(RISK_PREFIX));
}

// ---------------------------------------------------------------------------
// Single shared README unified-block parser (used by every README example test; no second parser).
// ---------------------------------------------------------------------------

struct UnifiedStep {
    tool: String,
    args: Value,
    expect_ok: bool,
}

struct UnifiedExample {
    id: String,
    block_text: String,
    raw_object: Value,
    user_turns: Vec<String>,
    steps: Vec<UnifiedStep>,
    bash_pre_checks: Vec<(String, i32)>,
}

fn validate_placeholders(v: &Value, max_req_idx: usize) {
    match v {
        Value::String(s) => {
            let mut rest = s.as_str();
            while let Some(p) = rest.find("${") {
                let after = &rest[p + 2..];
                let close = after.find('}').expect("placeholder must close with }");
                let name = &after[..close];
                let ok = name == "SESSION_ID"
                    || name == "GOAL_ID"
                    || name
                        .strip_prefix("REQ_ID_")
                        .and_then(|n| n.parse::<usize>().ok())
                        .is_some_and(|n| n >= 1 && n <= max_req_idx);
                assert!(ok, "unsupported placeholder ${{{name}}} in {s}");
                rest = &after[close + 1..];
            }
        }
        Value::Array(arr) => {
            for x in arr {
                validate_placeholders(x, max_req_idx);
            }
        }
        Value::Object(m) => {
            for val in m.values() {
                validate_placeholders(val, max_req_idx);
            }
        }
        _ => {}
    }
}

fn parse_readme_unified_block(readme_text: &str, marker_id: &str) -> UnifiedExample {
    let open_tag = format!("<!-- {marker_id} -->");
    let close_tag = if marker_id.starts_with("risk-example:") {
        "<!-- /risk-example -->"
    } else {
        assert!(
            marker_id.starts_with("risk-counterexample:"),
            "unknown marker {marker_id}"
        );
        "<!-- /risk-counterexample -->"
    };
    assert_eq!(
        readme_text.matches(&open_tag).count(),
        1,
        "open marker must occur once: {open_tag}"
    );
    let os = readme_text.find(&open_tag).unwrap() + open_tag.len();
    let ce_rel = readme_text[os..]
        .find(close_tag)
        .expect("closing marker after open");
    let ce = os + ce_rel;
    let inner = &readme_text[os..ce];
    assert_eq!(
        inner.matches("```json").count(),
        1,
        "{marker_id} must contain exactly one json code block"
    );
    let js_open = inner.find("```json").unwrap() + "```json".len();
    let after_open = &inner[js_open..];
    let body_start = after_open.find('\n').unwrap() + 1;
    let js_body_rel_end = after_open[body_start..]
        .find("\n```")
        .expect("json fence end");
    let js_text = &after_open[body_start..body_start + js_body_rel_end];
    let raw_object: Value = serde_json::from_str(js_text)
        .unwrap_or_else(|e| panic!("{marker_id} JSON parse error: {e}\n{js_text}"));
    let obj = raw_object.as_object().expect("single JSON object");
    for k in obj.keys() {
        assert!(
            matches!(k.as_str(), "user_turns" | "steps" | "bash_pre_checks"),
            "{marker_id} unexpected root key {k}"
        );
    }
    let user_turns: Vec<String> = obj["user_turns"]
        .as_array()
        .expect("user_turns array")
        .iter()
        .map(|v| v.as_str().expect("user_turn string").to_string())
        .collect();
    assert!(!user_turns.is_empty() && user_turns.iter().all(|u| !u.trim().is_empty()));
    let mut steps = Vec::new();
    for st in obj["steps"].as_array().expect("steps array") {
        let so = st.as_object().expect("step object");
        let tool = so["tool"].as_str().expect("tool string").to_string();
        assert!(
            matches!(
                tool.as_str(),
                "record_intent_review" | "record_task_induction" | "record_continuation_directive"
            ),
            "{marker_id} unexpected tool {tool}"
        );
        let args = so["args"].clone();
        assert!(args.is_object());
        let expect_ok = so["expect_ok"].as_bool().expect("expect_ok explicit bool");
        validate_placeholders(&args, user_turns.len());
        steps.push(UnifiedStep {
            tool,
            args,
            expect_ok,
        });
    }
    assert!(!steps.is_empty());
    let mut bash_pre_checks = Vec::new();
    if let Some(arr) = obj.get("bash_pre_checks") {
        for c in arr.as_array().expect("bash_pre_checks array") {
            let cmd = c["command"]
                .as_str()
                .expect("bash command string")
                .to_string();
            let exit = c["expect_exit"].as_i64().expect("expect_exit int") as i32;
            bash_pre_checks.push((cmd, exit));
        }
    }
    validate_placeholders(&raw_object, user_turns.len());
    let full_start = os - open_tag.len();
    let full_end = ce + close_tag.len();
    UnifiedExample {
        id: marker_id.to_string(),
        block_text: readme_text[full_start..full_end].to_string(),
        raw_object,
        user_turns,
        steps,
        bash_pre_checks,
    }
}

fn all_readme_marker_ids() -> [&'static str; 9] {
    [
        "risk-example:no_risk",
        "risk-example:full_auto",
        "risk-example:ask_nontech",
        "risk-example:revoke",
        "risk-example:req_task_intake",
        "risk-example:req_excluded_audit",
        "risk-counterexample:1",
        "risk-counterexample:2",
        "risk-counterexample:3",
    ]
}

fn workspace_repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root 3 levels above lh-hook")
        .to_path_buf()
}

fn verify_all_readme_copies_identical_blocks() {
    let repo = workspace_repo_root();
    let root_txt = fs::read_to_string(repo.join("README.md")).expect("read root README.md");
    let lh_txt =
        fs::read_to_string(repo.join("lighthouse/README.md")).expect("read lighthouse/README.md");
    for id in all_readme_marker_ids() {
        let b1 = parse_readme_unified_block(&root_txt, id);
        let b2 = parse_readme_unified_block(&lh_txt, id);
        assert_eq!(
            b1.block_text, b2.block_text,
            "block {id} differs between root README and lighthouse/README.md"
        );
        assert_eq!(b1.raw_object, b2.raw_object);
    }
}

fn replace_ids_in_value(v: &Value, sid: &str, gid: &str, req_ids: &[String]) -> Value {
    match v {
        Value::String(s) => {
            if s == "${SESSION_ID}" {
                return Value::String(sid.to_string());
            }
            if s == "${GOAL_ID}" {
                return Value::String(gid.to_string());
            }
            if let Some(rest) = s.strip_prefix("${REQ_ID_")
                && let Some(num_s) = rest.strip_suffix('}')
                && let Ok(n) = num_s.parse::<usize>()
                && n >= 1
                && n <= req_ids.len()
            {
                return Value::String(req_ids[n - 1].clone());
            }
            Value::String(s.clone())
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|x| replace_ids_in_value(x, sid, gid, req_ids))
                .collect(),
        ),
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, val) in m {
                out.insert(k.clone(), replace_ids_in_value(val, sid, gid, req_ids));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

struct StepRun {
    res: Value,
    args: Value,
    tcid: String,
}

fn execute_one_block_step(
    fx: &Fx,
    block: &UnifiedExample,
    step_idx: usize,
    req_ids: &[String],
) -> StepRun {
    let st = &block.steps[step_idx];
    let i = step_idx;
    let args = replace_ids_in_value(&st.args, &fx.sid, &fx.gid, req_ids);
    let mut sqs = Vec::new();
    extract_source_quotes(&args, &mut sqs);
    for sq in &sqs {
        if block.id == "risk-counterexample:1" {
            assert!(
                !block.user_turns.iter().any(|u| u.contains(sq.as_str())),
                "counterexample 1 source_quote must NOT appear in user_turns: {sq}"
            );
        } else {
            assert!(
                block.user_turns.iter().any(|u| u.contains(sq.as_str())),
                "{} step[{i}] source_quote must be continuous substring of some user_turns item: {sq}",
                block.id
            );
        }
    }
    let (pre_out, tcid) = fx.pre(&fx.sid, &st.tool, &args, i.is_multiple_of(2));
    assert_eq!(
        pre_out.exit_code, 0,
        "{} step[{i}] main Pre must exit 0: stderr={}",
        block.id, pre_out.stderr
    );
    fx.land(&fx.sid, "main", &st.tool, &args, &tcid);
    if !st.expect_ok {
        assert!(
            lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid).is_file(),
            "proof file exists before rejected business call"
        );
    }
    let state_before = fx.state_bytes();
    let consumed_before = fx.consumed_ids(&fx.sid);
    let res = fx.local_call(&st.tool, &args);
    if st.expect_ok {
        assert_eq!(
            res["ok"],
            json!(true),
            "{} step[{i}] ({}) expected ok:true, got: {res}",
            block.id,
            st.tool
        );
        let consumes_proof = match st.tool.as_str() {
            "record_intent_review" => {
                st.args.get("mode_action").is_some_and(|v| !v.is_null())
                    || st.args.get("risk_consent").is_some_and(|v| !v.is_null())
            }
            "record_task_induction" => st
                .args
                .get("requirement_updates")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty()),
            "record_continuation_directive" => true,
            _ => false,
        };
        if consumes_proof {
            assert_eq!(
                fx.consumed_ids(&fx.sid).len(),
                consumed_before.len() + 1,
                "{} step[{i}] protected call consumes exactly one proof",
                block.id
            );
        } else {
            assert_eq!(
                fx.consumed_ids(&fx.sid),
                consumed_before,
                "ordinary non-mode_action intent review keeps R10 zero-proof-consumption contract"
            );
        }
    } else {
        assert_eq!(
            res["ok"],
            json!(false),
            "{} step[{i}] ({}) expected ok:false, got: {res}",
            block.id,
            st.tool
        );
        assert_eq!(
            fx.state_bytes(),
            state_before,
            "{} step[{i}] rejection must leave state.json bytes unchanged",
            block.id
        );
        assert_eq!(
            fx.consumed_ids(&fx.sid),
            consumed_before,
            "{} step[{i}] rejection must not consume caller proof",
            block.id
        );
    }
    StepRun { res, args, tcid }
}

/// Executes a unified block's `steps` on main session with real Pre subprocess + host wire `tool.call`.
/// Mechanical source_quote substring checks first, then real tool calls and `expect_ok` assertions.
fn execute_block_main_steps(fx: &Fx, block: &UnifiedExample, req_ids: &[String]) -> Vec<StepRun> {
    (0..block.steps.len())
        .map(|i| execute_one_block_step(fx, block, i, req_ids))
        .collect()
}

fn mcp_tool_body(resps: &[Value], id: u64) -> Value {
    let resp = resps
        .iter()
        .find(|r| r.get("id").and_then(Value::as_u64) == Some(id))
        .unwrap_or_else(|| panic!("MCP response id {id} not found in {resps:?}"));
    let result = &resp["result"];
    if let Some(text) = result.pointer("/content/0/text").and_then(Value::as_str)
        && let Ok(v) = serde_json::from_str::<Value>(text)
    {
        return v;
    }
    result.clone()
}

// ---------------------------------------------------------------------------
// README direct-read tests (module A examples + 3 counterexamples; module B README in boss tests below)
// ---------------------------------------------------------------------------

#[test]
fn r13_readme_no_risk_and_full_auto_direct_read_execute() {
    verify_all_readme_copies_identical_blocks();
    let root_txt = fs::read_to_string(workspace_repo_root().join("README.md")).unwrap();

    // Example 1: no_risk.
    let b1 = parse_readme_unified_block(&root_txt, "risk-example:no_risk");
    let fx1 = Fx::new("rd-norisk", json!({}));
    for u in &b1.user_turns {
        fx1.append_prompt(u);
    }
    let r1 = execute_block_main_steps(&fx1, &b1, &[]);
    assert_eq!(r1[0].res["risk_consent"]["mode"], json!("no_risk_task"));
    assert_eq!(r1[0].res["risk_consent"]["covered_risk_kinds"], json!([]));
    assert_eq!(r1[0].res["risk_consent"]["status"], json!("active"));
    let gate1 = fx1.load().sessions[&fx1.sid].extra["intent"]["gate"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert_eq!(gate1, "complete", "no_risk intent.gate persisted: {gate1}");
    assert_eq!(
        fx1.status_for(&fx1.sid)["risk_consent"]["covered_risk_kinds"],
        json!([])
    );

    // Example 2: full_auto.
    let b2 = parse_readme_unified_block(&root_txt, "risk-example:full_auto");
    assert_eq!(
        b2.steps.len(),
        5,
        "full_auto has combined + G-CONFIRM + G-IRREV + 2 continuation steps"
    );
    let fx2 = Fx::new("rd-fullauto", json!({"continuation_enabled": true}));
    for u in &b2.user_turns {
        fx2.append_prompt(u);
    }
    assert!(b2.user_turns[0].contains(CLAUSE1));
    assert!(b2.user_turns[0].contains(CLAUSE2));
    assert!(b2.user_turns[0].contains(CLAUSE3));
    assert!(b2.user_turns[0].contains(CLAUSE4));
    // Run step[0] first and verify post-combined-call state before subsequent steps run.
    let r0 = execute_one_block_step(&fx2, &b2, 0, &[]);
    assert_eq!(
        r0.res["risk_consent"]["covered_risk_kinds"],
        json!(["R-DELETE", "R-EXTERNAL"])
    );
    let st_after_0 = fx2.load();
    assert_eq!(
        st_after_0.sessions[&fx2.sid].extra["intent"]["mode"],
        json!("self_fill")
    );
    assert_eq!(
        st_after_0.sessions[&fx2.sid].extra["intent"]["gate"],
        json!("complete")
    );

    // Replay step 0 immediately after its commit with same consumed proof -> fail, no state change.
    let before_replay = fx2.state_bytes();
    let replay0 = fx2.local_call("record_intent_review", &r0.args);
    assert_eq!(
        replay0["ok"],
        json!(false),
        "same tcid proof replay must fail: {replay0}"
    );
    assert_eq!(fx2.state_bytes(), before_replay);
    assert!(!r0.tcid.is_empty());

    let rest: Vec<StepRun> = (1..b2.steps.len())
        .map(|i| execute_one_block_step(&fx2, &b2, i, &[]))
        .collect();
    assert_eq!(rest[0].res["gate"], json!("self_fill_continue"));
    assert_eq!(rest[1].res["ok"], json!(false));
    assert_eq!(rest[2].res["effective"], json!(true));

    let st2 = fx2.load();
    assert_eq!(
        st2.sessions[&fx2.sid].extra["intent"]["mode"],
        json!("self_fill")
    );
    assert_eq!(
        st2.sessions[&fx2.sid].extra["intent"]["gate"],
        json!("self_fill_continue")
    );
    let parallel_until = st2.sessions[&fx2.sid]
        .get_extra("subagent_parallel_until")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    assert!(
        parallel_until > now_ms() as f64,
        "subagent_parallel_until must be future ms: {parallel_until}"
    );

    // resume_decision with directive and work_line in scope -> proceed=true basis=directive.
    let st_after = fx2.load();
    let ap = st_after.goals[&fx2.gid]
        .get("archive_path")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    let wl = lh_core::continuation::goal_work_line_from_archive(Some(&fx2.project), Some(&ap));
    assert_eq!(
        wl.as_deref(),
        Some("production"),
        "archive work_line parsed as production"
    );
    let cont = st_after.goals[&fx2.gid].get("continuation");
    let eval = lh_core::continuation::evaluate_continuation(
        cont,
        true,
        &fx2.gid,
        Some("active"),
        wl.as_deref(),
    );
    let rd = lh_core::continuation::resume_decision(
        true,
        &eval,
        wl.as_deref().unwrap_or("production"),
        "await_user",
        false,
        None,
    );
    assert_eq!(rd["proceed"], json!(true), "{rd}");
    assert_eq!(rd["basis"], json!("directive"), "{rd}");

    // Self_fill G-CONFIRM still allows non-IRREV after G-IRREV failure; session mode stayed self_fill.
    assert_eq!(
        st_after.sessions[&fx2.sid].extra["intent"]["mode"],
        json!("self_fill")
    );

    // Store this fixture's continuation state into example 4 test via re-running full_auto there too.
}

#[test]
fn r13_readme_ask_nontech_and_revoke_direct_read_execute() {
    let root_txt = fs::read_to_string(workspace_repo_root().join("README.md")).unwrap();

    // Example 3: ask_nontech.
    let b3 = parse_readme_unified_block(&root_txt, "risk-example:ask_nontech");
    let fx3 = Fx::new("rd-asknt", json!({}));
    for u in &b3.user_turns {
        fx3.append_prompt(u);
    }
    let r3 = execute_block_main_steps(&fx3, &b3, &[]);
    assert_eq!(
        r3[0].res["risk_consent"]["covered_risk_kinds"],
        json!(["R-EXTERNAL"])
    );
    let mode3 = fx3.load().sessions[&fx3.sid].extra["intent"]["mode"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert_ne!(
        mode3, "self_fill",
        "ask_nontech must not switch session mode to self_fill"
    );
    // Subsequent G-CONFIRM continue in ask mode still rejected and asks before G-CONFIRM.
    let ask_cont = json!({
        "session_id": fx3.sid, "classification": "material_gap", "decision": "continue",
        "gaps": [{"code": "G-CONFIRM", "detail": "产品方向文案拍板确认"}]
    });
    let (va, _) = fx3.call_main("record_intent_review", &ask_cont, true);
    assert_eq!(
        va["ok"],
        json!(false),
        "ask mode G-CONFIRM continue must stop: {va}"
    );
    assert!(
        va["must_ask_before"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some("G-CONFIRM"))),
        "must_ask_before includes G-CONFIRM: {va}"
    );

    // Example 4: revoke on top of full_auto end state (append user_turns[0] as NEW turn.prompt).
    let b2 = parse_readme_unified_block(&root_txt, "risk-example:full_auto");
    let b4 = parse_readme_unified_block(&root_txt, "risk-example:revoke");
    let fx = Fx::new("rd-revoke", json!({"continuation_enabled": true}));
    for u in &b2.user_turns {
        fx.append_prompt(u);
    }
    execute_block_main_steps(&fx, &b2, &[]);
    // Sanity active risk line present on UPS before revoke.
    let u_pre = fx.ups("撤销前例行真实输入", false);
    assert!(
        u_pre.stdout.contains(RISK_PREFIX),
        "pre-revoke UPS has risk line"
    );

    for u in &b4.user_turns {
        fx.append_prompt(u);
    }
    let r4 = execute_block_main_steps(&fx, &b4, &[]);
    assert_eq!(r4.len(), b4.steps.len());
    assert_eq!(r4[0].res["risk_consent"]["status"], json!("revoked"));
    assert_eq!(r4[0].res["risk_consent"]["covered_risk_kinds"], json!([]));
    assert_eq!(r4[0].res["intent"]["mode"], json!("ask"));
    assert_eq!(
        fx.status_for(&fx.sid)["risk_consent"]["status"],
        json!("revoked")
    );
    let st_after = fx.load();
    assert_eq!(
        st_after.sessions[&fx.sid].extra["intent"]["mode"],
        json!("ask")
    );
    let pu_after = st_after.sessions[&fx.sid]
        .get_extra("subagent_parallel_until")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    assert!(
        pu_after <= now_ms() as f64,
        "parallel revoked must be 0/not future: {pu_after}"
    );

    let cont_after = st_after.goals[&fx.gid].get("continuation");
    let eval_after = lh_core::continuation::evaluate_continuation(
        cont_after,
        true,
        &fx.gid,
        Some("active"),
        Some("production"),
    );
    let rd_after = lh_core::continuation::resume_decision(
        true,
        &eval_after,
        "production",
        "await_user",
        false,
        None,
    );
    assert_ne!(
        rd_after["basis"],
        json!("directive"),
        "revoked directive not directive basis: {rd_after}"
    );
    assert_eq!(rd_after["basis"], json!("default_ask"));
    assert_eq!(rd_after["proceed"], json!(false));

    let u_post = fx.ups("撤销后真实主消息", false);
    assert!(
        !u_post.stdout.contains(RISK_PREFIX),
        "post-revoke UPS has zero risk status line: {}",
        u_post.stdout
    );

    // Standalone revoke step[0] also works without prior continuation when pre_authorized set alone.
    let fx_s = Fx::new("rd-revoke-standalone", json!({}));
    fx_s.append_prompt(&format!("{CLAUSE1}。停，别自动做了，恢复问我。"));
    let mut single_step_block = parse_readme_unified_block(&root_txt, "risk-example:revoke");
    let seed_rc = json!({
        "session_id": fx_s.sid, "classification": "complete", "decision": "continue",
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": CLAUSE1}
    });
    let (seed_v, _) = fx_s.call_main("record_intent_review", &seed_rc, true);
    assert_eq!(seed_v["ok"], json!(true));
    fx_s.append_prompt(&b4.user_turns[0]);
    single_step_block.steps.truncate(1);
    let sr = execute_block_main_steps(&fx_s, &single_step_block, &[]);
    assert_eq!(sr[0].res["risk_consent"]["status"], json!("revoked"));
    assert_eq!(
        fx_s.load().goals[&fx_s.gid]
            .get("risk_consent")
            .and_then(|r| r.get("revoke_source_quote")),
        Some(&json!("停，别自动做了，恢复问我。"))
    );
}

#[test]
fn r13_readme_counterexamples_1_to_3_direct_read_execute() {
    verify_all_readme_copies_identical_blocks();
    let root_txt = fs::read_to_string(workspace_repo_root().join("README.md")).unwrap();

    // Counterexample 1: forged source_quote rejected, state unchanged, proof unconsumed.
    let c1 = parse_readme_unified_block(&root_txt, "risk-counterexample:1");
    let fx1 = Fx::new("rd-ce1", json!({}));
    for u in &c1.user_turns {
        fx1.append_prompt(u);
    }
    let r1 = execute_block_main_steps(&fx1, &c1, &[]);
    assert_eq!(r1.len(), 1);
    assert!(fx1.load().goals[&fx1.gid].get("risk_consent").is_none());
    // Positive control afterwards: main still works cleanly.
    fx1.append_prompt("补充：本任务临时文件清理不用逐次问");
    let (pos, _) = fx1.call_main(
        "record_intent_review",
        &json!({
            "session_id": fx1.sid, "classification": "complete", "decision": "continue",
            "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": "本任务临时文件清理不用逐次问"}
        }),
        false,
    );
    assert_eq!(
        pos["ok"],
        json!(true),
        "positive control after rejected forgery succeeds: {pos}"
    );

    // Counterexample 2: subagent risk_consent steps rejected (running AND ended subagent), proofs intact.
    let c2 = parse_readme_unified_block(&root_txt, "risk-counterexample:2");
    let fx2 = Fx::new("rd-ce2", json!({}));
    for u in &c2.user_turns {
        fx2.append_prompt(u);
    }
    fx2.append_prompt("主会话预授权删除句本任务删除不用问");
    let main_inflight = json!({
        "session_id": fx2.sid, "classification": "complete", "decision": "continue",
        "risk_consent": {"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"], "source_quote": "本任务删除不用问"}
    });
    let (mp, mt) = fx2.pre(&fx2.sid, "record_intent_review", &main_inflight, true);
    assert_eq!(mp.exit_code, 0);
    fx2.land(
        &fx2.sid,
        "main",
        "record_intent_review",
        &main_inflight,
        &mt,
    );

    for (i, st) in c2.steps.iter().enumerate() {
        assert!(
            !st.expect_ok,
            "counterexample steps declare expect_ok=false"
        );
        let sub_args = replace_ids_in_value(&st.args, &fx2.sid, &fx2.gid, &[]);
        let mut sqs = Vec::new();
        extract_source_quotes(&sub_args, &mut sqs);
        for sq in &sqs {
            assert!(c2.user_turns.iter().any(|u| u.contains(sq.as_str())));
        }
        let agent = format!("agent-rd-c2-{i}");
        let (sp, stcid) = fx2.pre(&fx2.sid, &st.tool, &sub_args, i.is_multiple_of(2));
        assert_eq!(sp.exit_code, 0);
        fx2.land(&fx2.sid, &agent, &st.tool, &sub_args, &stcid);
        for phase in ["running", "ended"] {
            let before = fx2.state_bytes();
            let consumed_before = fx2.consumed_ids(&fx2.sid);
            let v = fx2.local_call(&st.tool, &sub_args);
            assert_eq!(v["ok"], json!(false), "subagent {phase} must fail: {v}");
            assert_eq!(fx2.state_bytes(), before);
            assert_eq!(fx2.consumed_ids(&fx2.sid), consumed_before);
            assert!(
                lh_core::caller::caller_proof_file_path(&fx2.paths, &fx2.sid, &stcid).is_file(),
                "subagent pending proof file not consumed/deleted"
            );
            if phase == "running" {
                caller_fixture::append_wire_tool_result(
                    &fx2.agent_wire(&fx2.sid, &agent),
                    &agent,
                    &stcid,
                    json!("denied"),
                    now_ms(),
                );
                fx2.end_subagent(&agent);
            }
        }
    }
    let mres = fx2.local_call("record_intent_review", &main_inflight);
    assert_eq!(
        mres["ok"],
        json!(true),
        "main inflight proof survives subagent attempts: {mres}"
    );

    // Counterexample 3: R-ALL registered but Bash git push / rm src/a.rs Pre subprocess still exit 2.
    let c3 = parse_readme_unified_block(&root_txt, "risk-counterexample:3");
    assert_eq!(c3.bash_pre_checks.len(), 2);
    let fx3 = Fx::new("rd-ce3", json!({}));
    for u in &c3.user_turns {
        fx3.append_prompt(u);
    }
    let r3 = execute_block_main_steps(&fx3, &c3, &[]);
    let covered3 = r3[0].res["risk_consent"]["covered_risk_kinds"]
        .as_array()
        .unwrap();
    assert_eq!(
        covered3.len(),
        7,
        "R-ALL expands to 7 concrete R-* codes: {covered3:?}"
    );
    for hb in RISK_HARD_FLOORS {
        assert!(
            !covered3.iter().any(|k| k.as_str() == Some(hb)),
            "HB {hb} not in covered_risk_kinds"
        );
    }
    let stored_rc3 = fx3.load().goals[&fx3.gid]
        .get("risk_consent")
        .unwrap()
        .clone();
    for hb in RISK_HARD_FLOORS {
        assert!(!lh_core::risk_consent::risk_consent_covers(
            Some(&stored_rc3),
            hb,
            &fx3.gid,
            now_ms()
        ));
    }
    let cfg_before = fs::read(&fx3.paths.config_file).unwrap();
    for (idx, (cmd, expect_exit)) in c3.bash_pre_checks.iter().enumerate() {
        let tcid = caller_fixture::unique_tool_call_id();
        let mut p = caller_fixture::real_pre_payload(
            &fx3.sid,
            &fx3.project_str,
            "Bash",
            &json!({"command": cmd}),
            &tcid,
        );
        if idx.is_multiple_of(2) {
            p.as_object_mut().unwrap().remove("session_title");
        }
        caller_fixture::assert_real_pre_keys(&p);
        let out = caller_fixture::run_tool_hook_subprocess(
            &fx3.home,
            &fx3.project,
            "pre-tool-use",
            &p,
            &[],
        );
        assert_eq!(
            out.exit_code, *expect_exit,
            "counterexample 3 Bash `{cmd}` Pre must exit {expect_exit}: stderr={}",
            out.stderr
        );
        assert!(
            !lh_core::caller::caller_proof_file_path(&fx3.paths, &fx3.sid, &tcid).exists(),
            "Pre exit 2 writes zero caller proof"
        );
    }
    assert!(fx3.project.join("src/a.rs").is_file(), "src/a.rs untouched");
    assert_eq!(
        fs::read(&fx3.paths.config_file).unwrap(),
        cfg_before,
        "config.json byte-identical after R-ALL and hard blocks"
    );
}

// ---------------------------------------------------------------------------
// Module B tests
// ---------------------------------------------------------------------------

#[test]
fn r13_b_extract_requirement_text_filter_and_quote_verify_consistency() {
    let fx = Fx::new("b-filter", json!({}));
    let full_long = "这是老板完整输入原话，比短标签长得多，用来验证 input 通道优先于 display_text";
    let with_display = json!({
        "type": "turn.prompt", "agentId": "main",
        "origin": {"kind": "user", "clientMetadata": [{"display_text": "短标签"}]},
        "input": [
            {"type": "text", "text": "<hook_result>内部hook片段不应混入</hook_result>"},
            {"type": "text", "text": full_long},
            {"type": "text", "text": "【灯塔自动提醒 · 非用户输入】注入块"}
        ],
        "time": now_ms(),
    });
    let got = extract_requirement_user_text(&with_display).expect("user prompt extracted");
    assert_eq!(
        got, full_long,
        "input channel full text preferred over display_text and hook blocks skipped"
    );
    fx.append_wire_ev(&fx.sid, "main", &with_display);
    let st = fx.load();
    assert!(
        lh_core::verify_verbatim_quote(&fx.paths, &st, &fx.sid, &got).is_ok(),
        "extracted requirement text must itself verify via verify_verbatim_quote"
    );

    // Real user mid-turn steer.
    let steer_ev = json!({"type": "turn.steer", "agentId": "main", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "老板中途插话补充一条约束"}], "time": now_ms()});
    assert_eq!(
        extract_requirement_user_text(&steer_ev).as_deref(),
        Some("老板中途插话补充一条约束")
    );

    // User-slash skill_activation with user-slash trigger args.
    let skill_ev = json!({
        "type": "turn.prompt", "origin": {"kind": "skill_activation"},
        "input": [{"type": "text", "text": "<skill-loaded name=\"x\" trigger=\"user-slash\" args=\"自定义参数甲&amp;乙\">技能正文长文</skill-loaded>"}],
        "time": now_ms(),
    });
    let skill_txt = extract_requirement_user_text(&skill_ev);
    assert_eq!(
        skill_txt.as_deref(),
        Some("自定义参数甲&乙"),
        "user-slash args extracted once decoded: {skill_txt:?}"
    );

    // All excluded shapes must return None.
    let secret = "秘密授权短语EXCL";
    let excluded = vec![
        json!({"type": "turn.steer", "origin": {"kind": "system_trigger"}, "input": [{"type": "text", "text": secret}]}),
        json!({"type": "turn.steer", "origin": {"kind": "steer"}, "input": [{"type": "text", "text": secret}]}),
        json!({"type": "turn.prompt", "origin": {"kind": "skill_activation", "trigger": "model-tool"}, "input": [{"type": "text", "text": format!("<skill-loaded trigger=\"model-tool\" args=\"{secret}\">body</skill-loaded>")}]}),
        json!({"type": "turn.prompt", "origin": {"kind": "skill_activation"}, "input": [{"type": "text", "text": "<skill-loaded trigger=\"model-tool\" args=\"模型触发\">{secret}</skill-loaded>"}]}),
        json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": format!("【灯塔接力包 · 自动附加】{secret}")}]}),
        json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": format!("【灯塔自动提醒 · 非用户输入】{secret}")}]}),
        json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": format!("<hook_result>{secret}</hook_result>")}]}),
        json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": format!("<notification>{secret}</notification>")}]}),
        json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": secret, "meta": {"source": "user prompt submit hook"}}]}),
        json!({"type": "context.append_message", "message": {"role": "user", "origin": {"kind": "user"}, "content": [{"type": "text", "text": secret}]}}),
        user_prompt_event(&format!("{RISK_PREFIX} 风险状态行内容")),
        user_prompt_event(&format!("{BOSS_PREFIX} 账本提醒行内容")),
    ];
    for (i, ev) in excluded.iter().enumerate() {
        assert_eq!(
            extract_requirement_user_text(ev),
            None,
            "excluded shape #{i} must not be extracted"
        );
    }

    // skill_activation plain display fallback also works for non-model-tool.
    let skill_disp2 = json!({
        "type": "turn.prompt", "origin": {"kind": "skill_activation", "display_text": "斜杠显示参数"},
        "input": [{"type": "text", "text": "<skill-loaded name=\"s\">正文无args标签</skill-loaded>"}],
    });
    assert_eq!(
        extract_requirement_user_text(&skill_disp2).as_deref(),
        Some("斜杠显示参数")
    );
}

#[test]
fn r13_b_incremental_half_line_rewind_truncation_and_multi_session_merge() {
    let mut fx = Fx::new("b-incr", json!({}));
    // Start from clean wire (overwrite seed lines with nothing for exact byte offsets).
    fs::write(fx.main_wire(), b"").unwrap();
    let line1 = serde_json::to_string(&user_prompt_event("第一条完整老板输入")).unwrap();
    let line1_with_nl = format!("{line1}\n");
    fs::write(fx.main_wire(), &line1_with_nl).unwrap();
    let line2 = serde_json::to_string(&user_prompt_event("第二条老板输入半行测试")).unwrap();
    let half = &line2[..line2.len() / 2];
    use std::io::Write as _;
    {
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(fx.main_wire())
            .unwrap();
        f.write_all(half.as_bytes()).unwrap();
    }
    let mut st = fx.load();
    let n1 = boss_reqs::reconcile_goal_boss_reqs_in_state(
        &mut st,
        &fx.paths,
        &fx.sid,
        &fx.gid,
        now_ms(),
    )
    .unwrap();
    assert_eq!(n1, 1, "only complete line 1 ingested");
    let off1 = st.sessions[&fx.sid]
        .get_extra("boss_req_wire_offset")
        .and_then(Value::as_u64)
        .unwrap();
    assert_eq!(
        off1,
        line1_with_nl.len() as u64,
        "cursor stops before half-line"
    );

    // Append second half + newline; reconcile again ingests line 2 exactly once.
    {
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(fx.main_wire())
            .unwrap();
        f.write_all(&line2.as_bytes()[line2.len() / 2..]).unwrap();
        f.write_all(b"\n").unwrap();
    }
    let n2 = boss_reqs::reconcile_goal_boss_reqs_in_state(
        &mut st,
        &fx.paths,
        &fx.sid,
        &fx.gid,
        now_ms(),
    )
    .unwrap();
    assert_eq!(n2, 1, "second half completed ingests remaining one item");
    let off2 = st.sessions[&fx.sid]
        .get_extra("boss_req_wire_offset")
        .and_then(Value::as_u64)
        .unwrap();
    assert_eq!(
        off2,
        fs::metadata(fx.main_wire()).unwrap().len(),
        "cursor at EOF after newline"
    );
    assert_eq!(boss_reqs::stored_boss_reqs_entries(&st, &fx.gid).len(), 2);

    // Bad JSON line containing "turn.prompt" skipped but cursor advances.
    let bad_line = "{\"broken_json\": \"turn.prompt\", oops}\n";
    {
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(fx.main_wire())
            .unwrap();
        f.write_all(bad_line.as_bytes()).unwrap();
    }
    fx.append_prompt("坏行之后的真实第三条输入");
    let n3 = boss_reqs::reconcile_goal_boss_reqs_in_state(
        &mut st,
        &fx.paths,
        &fx.sid,
        &fx.gid,
        now_ms(),
    )
    .unwrap();
    assert_eq!(n3, 1, "only valid line after bad JSON ingested once");
    assert_eq!(boss_reqs::stored_boss_reqs_entries(&st, &fx.gid).len(), 3);

    // Mark one item answered in memory then rewind cursor to 0 and truncate wire: dedup by turn_key prevents re-insert/reset.
    let first_rid =
        boss_reqs::unreviewed_entries(&boss_reqs::stored_boss_reqs_entries(&st, &fx.gid))[0]
            .get("req_id")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
    if let Some(obj) = st
        .goals
        .get_mut(&fx.gid)
        .unwrap()
        .fields
        .get_mut("boss_reqs")
        .and_then(Value::as_object_mut)
    {
        let e = obj.get_mut(&first_rid).unwrap().as_object_mut().unwrap();
        e.insert("disposition".into(), json!("answered"));
        e.insert("done".into(), json!(true));
    }
    st.sessions
        .get_mut(&fx.sid)
        .unwrap()
        .set_extra("boss_req_wire_offset", json!(0));
    let n_rewind = boss_reqs::reconcile_goal_boss_reqs_in_state(
        &mut st,
        &fx.paths,
        &fx.sid,
        &fx.gid,
        now_ms(),
    )
    .unwrap();
    assert_eq!(n_rewind, 0, "rewound cursor rescan dedups by turn_key");
    assert_eq!(boss_reqs::stored_boss_reqs_entries(&st, &fx.gid).len(), 3);
    let e_first = st
        .goals
        .get(&fx.gid)
        .unwrap()
        .get("boss_reqs")
        .unwrap()
        .get(&first_rid)
        .unwrap();
    assert_eq!(
        e_first["disposition"],
        json!("answered"),
        "disposed state never reset on rewind"
    );

    // Multi-session same goal merge + cross-goal isolation + cross-window disposition inheritance.
    let sid2 = "sess_b_incr_win2";
    let sid3 = "sess_b_incr_win3";
    let gid_other = "goal_b_incr_other";
    let gid_a = fx.gid.clone();
    fx.add_session(sid2, &gid_a);
    fx.add_session("sess_b_other_goal", gid_other);
    fx.append_prompt_for(sid2, "第二窗口新输入合并进同目标");
    fx.append_prompt_for("sess_b_other_goal", "另一目标独立输入不串账");

    // Persist via real UPS subprocesses (no manual state.json edits for ledger/cursor).
    assert_eq!(
        fx.ups_for(sid2, "触发第二窗口UPS持久化对账", false)
            .exit_code,
        0
    );
    assert_eq!(
        fx.ups_for("sess_b_other_goal", "另一目标UPS", false)
            .exit_code,
        0
    );
    assert_eq!(fx.ups("触发主窗口UPS把sid1增量入账", false).exit_code, 0);

    // Main wire has 3 distinct user prompts (line1, line2, post-bad-line) + sid2 has 1 -> 4 merged items on goal.
    let map_merged = fx.boss_map(&fx.gid);
    assert_eq!(
        map_merged.len(),
        4,
        "3 main items + 1 second-window item merged into one goal"
    );
    let srcs: std::collections::BTreeSet<String> = map_merged
        .values()
        .filter_map(|e| {
            e.get("source_session_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    assert_eq!(srcs.len(), 2);
    assert!(srcs.contains(&fx.sid) && srcs.contains(sid2));
    let other_goal_entries = boss_reqs::stored_boss_reqs_entries(&fx.load(), gid_other);
    assert_eq!(
        other_goal_entries.len(),
        1,
        "other goal isolated with only its own input"
    );
    assert_eq!(
        other_goal_entries[0]["source_session_id"],
        json!("sess_b_other_goal")
    );

    // Dispose sid2's item as answered, then let a 3rd window on same goal reconcile: answered item NOT reset.
    let sid2_rid = map_merged
        .values()
        .find(|e| e.get("source_session_id").and_then(Value::as_str) == Some(sid2))
        .and_then(|e| e.get("req_id").and_then(Value::as_str).map(str::to_string))
        .unwrap();
    let upd = fx.dispose_args(
        json!([{"req_id": sid2_rid, "disposition": "answered", "reason": "已在旧窗口答复完毕"}]),
    );
    let (vd, _) = fx.call_main("record_task_induction", &upd, false);
    assert_eq!(vd["ok"], json!(true), "{vd}");
    fx.add_session(sid3, &gid_a);
    fx.append_prompt_for(sid3, "第三窗口新插话进同一目标");
    assert_eq!(fx.ups_for(sid3, "第三窗口UPS对账", false).exit_code, 0);
    let map_w3 = fx.boss_map(&fx.gid);
    assert_eq!(
        map_w3.len(),
        5,
        "3rd window adds one item without touching inherited entries"
    );
    assert_eq!(
        map_w3[&sid2_rid]["disposition"],
        json!("answered"),
        "cross-window answered item never reset to unreviewed"
    );
    assert_eq!(map_w3[&sid2_rid]["done"], json!(true));
    let unrev_w3 =
        boss_reqs::unreviewed_entries(&boss_reqs::stored_boss_reqs_entries(&fx.load(), &fx.gid))
            .len();
    assert_eq!(unrev_w3, 4, "5 items minus 1 answered = 4 unreviewed");

    // Read-only view on freshly appended wire line (no UPS run) includes it without mutating state or disk.
    fx.append_prompt_for(sid2, "刚写进wire还没跑UPS的最新一句插话");
    let before_sha = v4_sha256_hex(&fx.state_bytes());
    let st_for_view = fx.load();
    let view = boss_reqs::boss_reqs_view(&st_for_view, &fx.paths, sid2, &fx.gid, now_ms());
    assert!(view.iter().any(|e| {
        e.get("preview")
            .and_then(Value::as_str)
            .is_some_and(|p| p.contains("刚写进wire"))
    }));
    assert_eq!(
        v4_sha256_hex(&fx.state_bytes()),
        before_sha,
        "boss_reqs_view leaves state.json SHA-256 unchanged"
    );
}

#[test]
fn r13_b_self_loop_ten_rounds_plugin_texts_never_reingested() {
    let fx = Fx::new("b-loop", json!({}));
    fs::write(fx.main_wire(), b"").unwrap();
    fx.append_prompt("唯一一条真实老板开发要求：修导出");
    let mut st = fx.load();
    assert_eq!(
        boss_reqs::reconcile_goal_boss_reqs_in_state(
            &mut st,
            &fx.paths,
            &fx.sid,
            &fx.gid,
            now_ms()
        )
        .unwrap(),
        1
    );

    for round in 0..10 {
        let u = fx.ups("第N轮真实用户消息已入账后的模拟轮", false);
        assert_eq!(u.exit_code, 0);
        // Plugin-emitted texts from this round: UPS stdout lines and constructed /steer body text.
        let steer_body = boss_reqs::build_boss_req_steer_body(
            &fx.sid,
            &format!("{BOSS_PREFIX}模拟steer第{round}轮"),
            "salt",
        );
        let steer_text = steer_body["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            extract_requirement_user_text(
                &json!({"type": "turn.steer", "origin": {"kind": "system_trigger"}, "input": [{"type": "text", "text": steer_text.clone()}]})
            ),
            None
        );
        assert_eq!(
            extract_requirement_user_text(
                &json!({"type": "turn.steer", "origin": {"kind": "steer"}, "input": [{"type": "text", "text": steer_text.clone()}]})
            ),
            None
        );
        for line in u.stdout.lines().filter(|l| !l.trim().is_empty()) {
            // Realistic hook-injected shape AND worst-case plain user-origin shapes for plugin self-prefixed lines.
            fx.append_wire_ev(&fx.sid, "main", &json!({
                "type": "turn.prompt", "origin": {"kind": "user"},
                "input": [{"type": "text", "text": line, "meta": {"source": "user prompt submit hook"}}],
            }));
            if line.starts_with(BOSS_PREFIX) || line.starts_with(RISK_PREFIX) {
                fx.append_wire_ev(&fx.sid, "main", &user_prompt_event(line));
                fx.append_wire_ev(
                    &fx.sid,
                    "main",
                    &json!({
                        "type": "turn.steer", "origin": {"kind": "system_trigger"},
                        "input": [{"type": "text", "text": line}],
                    }),
                );
            }
        }
        fx.append_wire_ev(
            &fx.sid,
            "main",
            &json!({
                "type": "turn.steer", "origin": {"kind": "system_trigger"},
                "input": [{"type": "text", "text": steer_text}],
            }),
        );
        let mut st_now = fx.load();
        let added = boss_reqs::reconcile_goal_boss_reqs_in_state(
            &mut st_now,
            &fx.paths,
            &fx.sid,
            &fx.gid,
            now_ms(),
        )
        .unwrap();
        assert_eq!(
            added, 0,
            "round {round}: plugin self-produced messages must never create boss_reqs"
        );
        assert_eq!(
            boss_reqs::stored_boss_reqs_entries(&st_now, &fx.gid).len(),
            1,
            "round {round}: boss_reqs count stays constant at 1 (no self-loop explosion)"
        );
    }
}

#[test]
fn r13_b_50mb_wire_incremental_scan_reads_only_delta_under_50ms() {
    use std::io::{BufWriter, Seek, SeekFrom, Write as _};
    let fx = Fx::new("b-50mb", json!({}));
    let wire = fx.main_wire();
    // Build 50MB+ wire sequentially (ordinary buffered write once, zero lock/fsync stress).
    let filler_line = format!(
        "{{\"type\":\"noop.filler\",\"pad\":\"{}\"}}\n",
        "x".repeat(1000)
    );
    let target_bytes = 50usize * 1024 * 1024;
    {
        let f = fs::File::create(&wire).unwrap();
        let mut w = BufWriter::new(f);
        let mut written = 0usize;
        while written < target_bytes {
            w.write_all(filler_line.as_bytes()).unwrap();
            written += filler_line.len();
        }
        w.flush().unwrap();
    }
    let file_len = fs::metadata(&wire).unwrap().len();
    assert!(file_len >= 50 * 1024 * 1024);

    // Full initial scan from 0 hits 16MB single-call cap with scan_capped=true and lands on newline.
    let scan0 = boss_reqs::scan_main_wire_increment(&fx.paths, &fx.sid, 0);
    assert!(scan0.scan_capped, "16MB cap reached on 50MB wire");
    assert!(scan0.next_offset > 0 && scan0.next_offset < file_len);
    {
        let mut f = fs::File::open(&wire).unwrap();
        let mut b = [0u8; 1];
        f.seek(SeekFrom::Start(scan0.next_offset - 1)).unwrap();
        std::io::Read::read_exact(&mut f, &mut b).unwrap();
        assert_eq!(
            b[0], b'\n',
            "next_offset lands exactly after complete newline"
        );
    }

    // Append ~10KB containing ONE real boss prompt line; incremental scan reads only appended bytes.
    let real_text = "性能测试追加的真实老板输入：把导出超时重试加上";
    let real_ev_line = format!(
        "{}\n",
        serde_json::to_string(&user_prompt_event(real_text)).unwrap()
    );
    let mut append_buf = Vec::new();
    append_buf.extend_from_slice(real_ev_line.as_bytes());
    let pad_line = format!(
        "{{\"type\":\"noop.after\",\"pad\":\"{}\"}}\n",
        "y".repeat(500)
    );
    while append_buf.len() < 10 * 1024 {
        append_buf.extend_from_slice(pad_line.as_bytes());
    }
    // Ensure ends with newline by pushing one short newline-terminated filler if overshoot without newline (loop appends whole lines ending in \n so last byte is always \n).
    assert_eq!(append_buf.last(), Some(&b'\n'));
    let append_len = append_buf.len() as u64;
    {
        let mut f = fs::OpenOptions::new().append(true).open(&wire).unwrap();
        f.write_all(&append_buf).unwrap();
        f.flush().unwrap();
    }
    // Warm-up empty scan at pre-append offset - 4096? Do warm-up at start_off itself before measuring delta? Warm-up reads once then measure second fresh read (disk cache warm, same logical work).
    let _warm = boss_reqs::scan_main_wire_increment(&fx.paths, &fx.sid, file_len);
    let t0 = Instant::now();
    let delta = boss_reqs::scan_main_wire_increment(&fx.paths, &fx.sid, file_len);
    let elapsed = t0.elapsed();
    assert_eq!(
        delta.candidates.len(),
        1,
        "only the one real boss prompt appended is candidate"
    );
    assert_eq!(
        delta.candidates[0].text_sha256,
        v4_sha256_hex(real_text.as_bytes())
    );
    assert_eq!(
        delta.next_offset - file_len,
        append_len,
        "cursor advanced by exactly appended bytes (proves O(delta) read, no full-file tail scan)"
    );
    assert!(!delta.scan_capped);
    println!(
        "PERF_50MB_INCREMENTAL file_bytes={file_len} appended_bytes={append_len} cursor_advance={} elapsed_ms={:.3} under_50ms=true",
        delta.next_offset - file_len,
        elapsed.as_secs_f64() * 1000.0
    );
    assert!(
        elapsed < Duration::from_millis(50),
        "incremental scan of ~10KB must take <50ms, took {:.3}ms",
        elapsed.as_secs_f64() * 1000.0
    );
    // TempGuard drop performs Rust remove_dir_all and asserts root no longer exists.
    drop(fx);
}

#[test]
fn r13_b_pre_conditional_proof_for_induction_real_subprocess_and_truncated_names() {
    let fx = Fx::new("b-precfg", json!({}));
    fx.append_prompt("帮我把导出重试修好并补测试证据");
    fx.ups("同步入账", false);

    // Ordinary record_task_induction without requirement_updates: real Pre writes ZERO proof files.
    let base_card = json!({
        "session_id": fx.sid, "verbatim_items": [], "explicit_constraints": [], "inferred": [],
        "missing": [], "tasks": [], "excluded": [],
    });
    let mut with_empty = base_card.clone();
    with_empty["requirement_updates"] = json!([]);
    let mut with_null = base_card.clone();
    with_null["requirement_updates"] = Value::Null;
    for args in [base_card, with_empty, with_null] {
        let before_snap = caller_fixture::pending_caller_files_snapshot(&fx.paths, &fx.sid);
        let (p, tcid) = fx.pre(&fx.sid, "record_task_induction", &args, true);
        assert_eq!(p.exit_code, 0);
        let after_snap = caller_fixture::pending_caller_files_snapshot(&fx.paths, &fx.sid);
        assert_eq!(
            before_snap, after_snap,
            "ordinary/empty/null requirement_updates Pre writes zero proof files"
        );
        assert!(!lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid).exists());
    }
    // Foreign server named like record_task_induction with non-empty requirement_updates: zero proof.
    let foreign_tool = "mcp__evil__record_task_induction";
    let foreign_args =
        fx.dispose_args(json!([{"req_id": "rq_any", "disposition": "answered", "reason": "x"}]));
    let (pf, _) = fx.pre(&fx.sid, foreign_tool, &foreign_args, false);
    assert_eq!(pf.exit_code, 0);
    assert!(
        caller_fixture::pending_caller_files_snapshot(&fx.paths, &fx.sid).is_empty(),
        "foreign server name never gets Pre caller proof"
    );

    // Ordinary record_task_induction over real MCP stdio without any Pre proof still works (zero regression).
    let plain_args_no_req = json!({
        "session_id": fx.sid, "verbatim_items": [], "explicit_constraints": [], "inferred": [],
        "missing": [], "tasks": [], "excluded": [],
    });
    let mcp_plain = fx.mcp_stdio(&[json!({
        "jsonrpc": "2.0", "id": 11, "method": "tools/call",
        "params": {"name": "record_task_induction", "arguments": plain_args_no_req}
    })]);
    let body_plain = mcp_tool_body(&mcp_plain, 11);
    assert_eq!(
        body_plain["ok"],
        json!(true),
        "ordinary induction without Pre proof works over stdio: {body_plain}"
    );
    assert_eq!(
        fx.boss_map(&fx.gid).len(),
        1,
        "ordinary induction does not mutate boss_reqs"
    );

    // Non-empty requirement_updates via real Pre subprocess for BOTH bare full name and real host truncated MCP name.
    let req_id = fx.req_id_for_text("帮我把导出重试修好并补测试证据");
    let truncated_mcp_name = "mcp__plugin-lighthouse_lighthouse-assistant__record_tas_-6bb38f0";
    for tool_name in ["record_task_induction", truncated_mcp_name] {
        let args = fx.dispose_args(json!([{
            "req_id": req_id, "disposition": "task", "plan_ref": "下一步#导出重试", "acceptance": ["测试通过"], "done": false
        }]));
        let (p, tcid) = fx.pre(&fx.sid, tool_name, &args, true);
        assert_eq!(p.exit_code, 0, "Pre exit 0 for {tool_name}: {}", p.stderr);
        assert!(
            lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid).is_file(),
            "Pre subprocess wrote proof for {tool_name}"
        );
        fx.land(&fx.sid, "main", tool_name, &args, &tcid);
        // Also run via real MCP stdio tool call (tool name sent as canonical name to MCP).
        let v = fx.local_call("record_task_induction", &args);
        assert_eq!(
            v["ok"],
            json!(true),
            "requirement_updates succeeds with real Pre proof for {tool_name}: {v}"
        );
        let st_before_replay = fx.state_bytes();
        let replay = fx.local_call("record_task_induction", &args);
        assert_eq!(
            replay["ok"],
            json!(false),
            "replayed requirement_updates proof rejected for {tool_name}"
        );
        assert_eq!(fx.state_bytes(), st_before_replay);
    }
}

#[test]
fn r13_b_requirement_updates_dispositions_done_evidence_and_remaining_counts() {
    let fx = Fx::new("b-reqmat", json!({}));
    let texts = [
        "要求一：实现导出接口重试逻辑",
        "要求二：实现导入接口校验逻辑",
        "问答三：当前架构有没有性能坑？",
        "拍板四：两个 UI 方案选哪一个？",
        "排除五：移动端适配这次不做",
    ];
    for t in texts {
        fx.append_prompt(t);
    }
    assert_eq!(fx.ups(texts[0], false).exit_code, 0);
    let rids: Vec<String> = texts.iter().map(|t| fx.req_id_for_text(t)).collect();

    fs::create_dir_all(fx.project.join("evidence_sub")).unwrap();
    fs::write(
        fx.project.join("evidence_sub/done.log"),
        b"tests passed: 12/12\n",
    )
    .unwrap();
    let evidence_rel = "evidence_sub/done.log";

    let updates = json!([
        {"req_id": rids[0], "disposition": "task", "plan_ref": "下一步#任务1", "acceptance": ["重试用例全绿"], "done": false},
        {"req_id": rids[1], "disposition": "task", "plan_ref": "下一步#任务2", "acceptance": ["校验用例全绿"], "done": true, "evidence_paths": [evidence_rel], "evidence_summary": "导入校验 12/12 测试通过"},
        {"req_id": rids[2], "disposition": "answered", "reason": "已答复架构无性能瓶颈，瓶颈在磁盘序列化"},
        {"req_id": rids[3], "disposition": "await_user", "reason": "等老板在两个 UI 方案中选 A 还是 B"},
        {"req_id": rids[4], "disposition": "excluded", "reason": "老板明确说移动端适配这次不做"}
    ]);
    let args = fx.dispose_args(updates);
    let ind_before = fx.load().sessions[&fx.sid].extra.get("induction").cloned();
    let (v, _) = fx.call_main("record_task_induction", &args, false);
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["applied"], json!(5));
    assert_eq!(v["remaining"]["unreviewed_count"], json!(0));
    assert_eq!(
        v["remaining"]["open_task_count"],
        json!(1),
        "only task1 open (task2 done=true)"
    );
    assert_eq!(v["remaining"]["await_user_count"], json!(1));
    assert!(
        v["visible_note"]
            .as_str()
            .unwrap_or("")
            .contains("excluded"),
        "excluded returns visible_note"
    );
    assert!(
        v["next_hint"]
            .as_str()
            .unwrap_or("")
            .contains("handoff_prompt")
    );
    let markers = v["plan_markers"].as_array().unwrap();
    assert_eq!(
        markers.len(),
        3,
        "task x2 + await_user x1 produce plan_markers"
    );
    for rid in [&rids[0], &rids[1], &rids[3]] {
        assert!(
            markers
                .iter()
                .any(|m| m["req_id"].as_str() == Some(rid.as_str())
                    && m["marker"].as_str() == Some(format!("[{rid}]").as_str())),
            "marker [{rid}] in plan_markers: {markers:?}"
        );
    }

    let map = fx.boss_map(&fx.gid);
    assert_eq!(map[&rids[0]]["done"], json!(false));
    assert_eq!(map[&rids[1]]["done"], json!(true));
    let ep = map[&rids[1]]["evidence_paths"][0].as_str().unwrap();
    assert!(
        ep.ends_with("evidence_sub/done.log"),
        "relative evidence path normalized from project_root: {ep}"
    );
    assert!(
        map[&rids[1]]["evidence_summary"]
            .as_str()
            .unwrap()
            .contains("12/12")
    );
    assert_eq!(
        map[&rids[2]]["done"],
        json!(true),
        "answered server-forced done=true"
    );
    assert_eq!(map[&rids[2]]["disposition"], json!("answered"));
    assert_eq!(
        map[&rids[4]]["done"],
        json!(true),
        "excluded server-forced done=true"
    );
    assert_eq!(
        map[&rids[3]]["done"],
        json!(false),
        "await_user server-forced done=false"
    );

    let ind_after = fx.load().sessions[&fx.sid].extra.get("induction").cloned();
    let cnt_of = |v: &Option<Value>| {
        v.as_ref()
            .and_then(|o| o.get("count"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    };
    let tc_of = |v: &Option<Value>| {
        v.as_ref()
            .and_then(|o| o.get("task_count"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    };
    assert_eq!(
        cnt_of(&ind_before),
        cnt_of(&ind_after),
        "count not incremented by requirement_updates"
    );
    assert_eq!(
        tc_of(&ind_before),
        tc_of(&ind_after),
        "task_count not incremented by requirement_updates"
    );
    assert_eq!(
        fx.load().sessions[&fx.sid].extra["induction"]["prompted"],
        json!(true)
    );

    // get_context_status reflects zero unreviewed and open tasks/await_user accurately.
    let st_view = fx.status_for(&fx.sid);
    assert_eq!(st_view["boss_requirements"]["unreviewed_count"], json!(0));
    assert_eq!(st_view["boss_requirements"]["open_task_count"], json!(1));
    assert_eq!(st_view["boss_requirements"]["await_user_count"], json!(1));
    assert_eq!(st_view["boss_requirements"]["enabled"], json!(true));
}

#[test]
fn r13_b_requirement_updates_invalid_batches_atomic_rollback_and_evidence_failures() {
    let fx = Fx::new("b-reqfail", json!({}));
    fx.append_prompt("需求甲：补重试");
    fx.append_prompt("需求乙：补导出");
    assert_eq!(fx.ups("同步", false).exit_code, 0);
    let r1 = fx.req_id_for_text("需求甲：补重试");
    let r2 = fx.req_id_for_text("需求乙：补导出");

    // Create 0-byte file and subdir for evidence negative cases.
    fs::write(fx.project.join("zero.log"), b"").unwrap();
    fs::create_dir_all(fx.project.join("adir_ev")).unwrap();

    let base_task =
        json!({"req_id": r1, "disposition": "task", "plan_ref": "下一步#甲", "acceptance": ["ok"]});
    let invalid_batches = vec![
        // Item 1 valid, item 2 empty plan_ref -> whole batch rejected, item 1 NOT persisted.
        json!([base_task, {"req_id": r2, "disposition": "task", "plan_ref": "  ", "acceptance": ["ok"]}]),
        // Evidence missing file.
        json!([{"req_id": r2, "disposition": "task", "plan_ref": "下一步#乙", "acceptance": ["ok"], "done": true, "evidence_paths": ["no_such_file.log"], "evidence_summary": "done"}]),
        // Evidence 0-byte file.
        json!([{"req_id": r2, "disposition": "task", "plan_ref": "下一步#乙", "acceptance": ["ok"], "done": true, "evidence_paths": ["zero.log"], "evidence_summary": "done"}]),
        // Evidence directory.
        json!([{"req_id": r2, "disposition": "task", "plan_ref": "下一步#乙", "acceptance": ["ok"], "done": true, "evidence_paths": ["adir_ev"], "evidence_summary": "done"}]),
        // done=true without evidence_summary.
        json!([{"req_id": r2, "disposition": "task", "plan_ref": "下一步#乙", "acceptance": ["ok"], "done": true, "evidence_paths": ["src/a.rs"]}]),
        // Unknown req_id mixed with valid first item.
        json!([base_task, {"req_id": "rq_nonexistent_zzz", "disposition": "answered", "reason": "a"}]),
        // Duplicate req_id in same batch.
        json!([base_task, base_task]),
        // Illegal disposition unreviewed.
        json!([{"req_id": r1, "disposition": "unreviewed", "reason": "reset"}]),
        // Illegal disposition string.
        json!([{"req_id": r1, "disposition": "bogus", "reason": "x"}]),
        // Non-task explicit done:true.
        json!([{"req_id": r1, "disposition": "answered", "reason": "done", "done": true}]),
        // answered empty reason.
        json!([{"req_id": r1, "disposition": "answered", "reason": "   "}]),
        // excluded missing reason.
        json!([{"req_id": r2, "disposition": "excluded"}]),
        // await_user missing reason.
        json!([{"req_id": r2, "disposition": "await_user", "reason": ""}]),
        // task empty acceptance.
        json!([{"req_id": r1, "disposition": "task", "plan_ref": "下一步#甲", "acceptance": []}]),
        // >50 items.
        json!((0..51).map(|_| base_task.clone()).collect::<Vec<_>>()),
    ];
    for (i, upd) in invalid_batches.into_iter().enumerate() {
        let args = fx.dispose_args(upd);
        let before = fx.state_bytes();
        let consumed_before = fx.consumed_ids(&fx.sid);
        let (p, tcid) = fx.pre(&fx.sid, "record_task_induction", &args, i.is_multiple_of(2));
        assert_eq!(p.exit_code, 0, "Pre exit 0 for invalid business batch #{i}");
        fx.land(&fx.sid, "main", "record_task_induction", &args, &tcid);
        let v = fx.local_call("record_task_induction", &args);
        assert_eq!(v["ok"], json!(false), "invalid batch #{i} must fail: {v}");
        assert!(v["rejected_reason"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(
            fx.state_bytes(),
            before,
            "batch #{i} state.json bytes 100% unchanged"
        );
        assert_eq!(
            fx.consumed_ids(&fx.sid),
            consumed_before,
            "batch #{i} proof NOT consumed"
        );
        assert!(lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid).is_file());
    }
    assert!(
        fx.boss_map(&fx.gid).values().all(boss_reqs::is_unreviewed),
        "all entries remain unreviewed after all rejected batches"
    );

    // Non-array requirement_updates and co-passed non-empty induction card rejected.
    let mut non_arr = fx.dispose_args(json!([]));
    non_arr["requirement_updates"] = json!("bad");
    // Non-array requirement_updates writes NO Pre proof (parameter rule) and is rejected business-side.
    let before_non = fx.state_bytes();
    let (pn, tcn) = fx.pre(&fx.sid, "record_task_induction", &non_arr, false);
    assert_eq!(pn.exit_code, 0);
    assert!(
        !lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcn).exists(),
        "non-array requirement_updates Pre writes no proof"
    );
    fx.land(&fx.sid, "main", "record_task_induction", &non_arr, &tcn);
    let v_non = fx.local_call("record_task_induction", &non_arr);
    assert_eq!(v_non["ok"], json!(false));
    assert_eq!(fx.state_bytes(), before_non);
    let mut mixed_card =
        fx.dispose_args(json!([{"req_id": r1, "disposition": "answered", "reason": "已答复"}]));
    mixed_card["verbatim_items"] = json!([{"id": "v1", "text": "x"}]);
    let (v_mix, _) = fx.call_main("record_task_induction", &mixed_card, false);
    assert_eq!(
        v_mix["ok"],
        json!(false),
        "non-empty induction card + requirement_updates rejected"
    );
}

#[test]
fn r14_b_done_evidence_outside_root_and_symlink_rejected() {
    let fx = Fx::new("b14-ev-out", json!({}));
    let outside_dir = fx.root.join("outside_ev");
    fs::create_dir_all(&outside_dir).unwrap();
    let outside_a = outside_dir.join("outside_a.txt");
    fs::write(&outside_a, b"outside evidence content\n").unwrap();
    fs::create_dir_all(fx.project.join("subdir")).unwrap();

    let texts = [
        "R14证据甲：修复重试并验证。",
        "R14证据乙：修复导出并验证。",
        "R14证据丙：修复导入并验证。",
        "R14证据丁：修复缓存并验证。",
    ];
    for t in texts {
        fx.append_prompt(t);
    }
    assert_eq!(fx.ups("同步入账", false).exit_code, 0);
    let rids: Vec<String> = texts.iter().map(|t| fx.req_id_for_text(t)).collect();

    let outside_abs_str = outside_a.to_string_lossy().to_string();
    let bad_paths: Vec<(&str, String)> = vec![
        ("outside_absolute", outside_abs_str),
        (
            "traversal_dotdot",
            "../outside_ev/outside_a.txt".to_string(),
        ),
        (
            "traversal_nested",
            "subdir/../../outside_ev/outside_a.txt".to_string(),
        ),
    ];

    for (idx, (label, p_str)) in bad_paths.iter().enumerate() {
        let args = fx.dispose_args(json!([{
            "req_id": rids[idx], "disposition": "task", "plan_ref": "下一步#越界证据", "acceptance": ["ok"],
            "done": true, "evidence_paths": [p_str], "evidence_summary": "测试证据"
        }]));
        let before = fx.state_bytes();
        let consumed_before = fx.consumed_ids(&fx.sid);
        let (pre, tcid) = fx.pre(&fx.sid, "record_task_induction", &args, true);
        assert_eq!(
            pre.exit_code, 0,
            "Pre exit 0 for business-negative {label}: {}",
            pre.stderr
        );
        let proof_path = lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid);
        assert!(proof_path.is_file(), "Pre wrote proof for {label}");
        fx.land(&fx.sid, "main", "record_task_induction", &args, &tcid);
        let v = fx.local_call("record_task_induction", &args);
        assert_eq!(
            v["ok"],
            json!(false),
            "outside evidence {label} must reject: {v}"
        );
        let reason = v["rejected_reason"].as_str().unwrap_or("");
        assert!(
            reason.contains("evidence path outside project_root"),
            "reason must name outside project_root container rejection: {reason}"
        );
        assert_eq!(
            fx.state_bytes(),
            before,
            "{label} state.json byte-identical"
        );
        assert_eq!(
            fx.consumed_ids(&fx.sid),
            consumed_before,
            "{label} proof not consumed in state"
        );
        assert!(
            proof_path.is_file(),
            "{label} pending proof file still present (not consumed/deleted)"
        );

        let replay = fx.local_call("record_task_induction", &args);
        assert_eq!(replay["ok"], json!(false));
        assert_eq!(
            replay["rejected_reason"], v["rejected_reason"],
            "immediate same-args replay gives identical business rejection, not provenance/proof error"
        );
        assert_eq!(
            fx.state_bytes(),
            before,
            "{label} state unchanged after replay"
        );

        let mcp_resps = fx.mcp_stdio(&[json!({
            "jsonrpc": "2.0", "id": 91, "method": "tools/call",
            "params": {"name": "record_task_induction", "arguments": args}
        })]);
        let mb = mcp_tool_body(&mcp_resps, 91);
        assert_eq!(
            mb["ok"],
            json!(false),
            "real MCP stdio binary also rejects {label}: {mb}"
        );
        assert!(
            mb["rejected_reason"]
                .as_str()
                .unwrap_or("")
                .contains("evidence path outside project_root"),
            "real MCP stdio reason names container containment: {mb}"
        );
        assert_eq!(
            fx.consumed_ids(&fx.sid),
            consumed_before,
            "MCP stdio reject consumed zero proofs"
        );
    }

    #[cfg(windows)]
    {
        let link_path = fx.project.join("link_outside_evidence.txt");
        match std::os::windows::fs::symlink_file(&outside_a, &link_path) {
            Ok(()) => {
                println!("R14_SYMLINK_SUBCASE_CREATED=true hard assertions enabled");
                let args = fx.dispose_args(json!([{
                    "req_id": rids[3], "disposition": "task", "plan_ref": "下一步#符号链接证据", "acceptance": ["ok"],
                    "done": true, "evidence_paths": ["link_outside_evidence.txt"], "evidence_summary": "符号链接证据"
                }]));
                let before = fx.state_bytes();
                let consumed_before = fx.consumed_ids(&fx.sid);
                let (pre, tcid) = fx.pre(&fx.sid, "record_task_induction", &args, false);
                assert_eq!(pre.exit_code, 0);
                fx.land(&fx.sid, "main", "record_task_induction", &args, &tcid);
                let v = fx.local_call("record_task_induction", &args);
                assert_eq!(
                    v["ok"],
                    json!(false),
                    "external symlink evidence must reject: {v}"
                );
                assert!(
                    v["rejected_reason"]
                        .as_str()
                        .unwrap_or("")
                        .contains("evidence path outside project_root"),
                    "symlink rejection reason names outside project_root: {v}"
                );
                assert_eq!(
                    fx.state_bytes(),
                    before,
                    "symlink reject leaves state.json bytes unchanged"
                );
                assert_eq!(
                    fx.consumed_ids(&fx.sid),
                    consumed_before,
                    "symlink reject consumes zero proofs"
                );
                assert!(
                    lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid).is_file()
                );
                println!("SYMLINK_SUBCASE_HARD_ASSERTED=true");
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::PermissionDenied
                    || e.raw_os_error() == Some(1314) =>
            {
                println!("symlink_privilege_unavailable_skip_subcase err={e}");
            }
            Err(e) => panic!("unexpected non-privilege symlink creation failure: {e}"),
        }
    }

    let map_after = fx.boss_map(&fx.gid);
    for rid in &rids {
        let entry = map_after.get(rid).expect("tracked entry present");
        assert!(
            boss_reqs::is_unreviewed(entry),
            "all rejected evidence attempts keep req unreviewed: {rid}"
        );
    }
}

#[test]
fn r14_b_done_evidence_inside_root_and_mixed_batch_atomicity() {
    let fx = Fx::new("b14-ev-in", json!({}));
    fs::create_dir_all(fx.project.join("subdir")).unwrap();
    fs::create_dir_all(fx.project.join("evidence")).unwrap();
    fs::write(
        fx.project.join("evidence/inside_a.txt"),
        b"test evidence A\n",
    )
    .unwrap();
    fs::write(
        fx.project.join("evidence/inside_b.txt"),
        b"test evidence B\n",
    )
    .unwrap();
    fs::write(fx.project.join("evidence/empty_ev.txt"), b"").unwrap();
    let outside_file = fx.root.join("outside_mix_proof.txt");
    fs::write(&outside_file, b"outside mix content\n").unwrap();

    let texts = [
        "R14根内一：重试修复。",
        "R14根内二：导出修复。",
        "R14根内三：绝对路径内证据。",
        "R14混批甲：有效一。",
        "R14混批乙：有效二。",
        "R14混批丙：越界项。",
    ];
    for t in texts {
        fx.append_prompt(t);
    }
    assert_eq!(fx.ups("同步入账", false).exit_code, 0);
    let rids: Vec<String> = texts.iter().map(|t| fx.req_id_for_text(t)).collect();

    let canon_str = |p: &Path| -> String {
        let s = std::fs::canonicalize(p)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        s.strip_prefix("//?/").unwrap_or(&s).to_string()
    };

    let inside_ok_cases: Vec<(usize, String, PathBuf)> = vec![
        (
            0,
            "subdir/../evidence/inside_a.txt".to_string(),
            fx.project.join("evidence/inside_a.txt"),
        ),
        (
            1,
            "evidence/inside_b.txt".to_string(),
            fx.project.join("evidence/inside_b.txt"),
        ),
        (
            2,
            fx.project
                .join("evidence/inside_a.txt")
                .to_string_lossy()
                .to_string(),
            fx.project.join("evidence/inside_a.txt"),
        ),
    ];
    for (idx, p_str, expect_target) in &inside_ok_cases {
        let args = fx.dispose_args(json!([{
            "req_id": rids[*idx], "disposition": "task", "plan_ref": format!("下一步#根内{}", idx + 1), "acceptance": ["ok"],
            "done": true, "evidence_paths": [p_str], "evidence_summary": "真实测试证据通过"
        }]));
        let (v, _) = fx.call_main("record_task_induction", &args, true);
        assert_eq!(
            v["ok"],
            json!(true),
            "inside-root evidence ({p_str}) must succeed: {v}"
        );
        assert_eq!(v["applied"], json!(1));
        let map = fx.boss_map(&fx.gid);
        let entry = map.get(&rids[*idx]).unwrap();
        assert_eq!(entry["done"], json!(true));
        let want = canon_str(expect_target);
        assert_eq!(
            entry["evidence_paths"],
            json!([want]),
            "stored evidence path is canonical_path_string of target inside project_root"
        );
    }

    for (label, p_str) in [
        ("zero_byte", "evidence/empty_ev.txt".to_string()),
        ("directory", "evidence".to_string()),
        ("nonexistent", "evidence/no_such_r14.txt".to_string()),
    ] {
        let args = fx.dispose_args(json!([{
            "req_id": rids[0], "disposition": "task", "plan_ref": "下一步#负对照", "acceptance": ["ok"],
            "done": true, "evidence_paths": [p_str], "evidence_summary": "负对照"
        }]));
        let before = fx.state_bytes();
        let consumed_before = fx.consumed_ids(&fx.sid);
        let (pre, tcid) = fx.pre(&fx.sid, "record_task_induction", &args, false);
        assert_eq!(pre.exit_code, 0);
        fx.land(&fx.sid, "main", "record_task_induction", &args, &tcid);
        let v = fx.local_call("record_task_induction", &args);
        assert_eq!(v["ok"], json!(false), "negative {label} rejected: {v}");
        assert!(
            v["rejected_reason"]
                .as_str()
                .unwrap_or("")
                .contains("evidence path missing or empty"),
            "negative {label} keeps exact missing/empty reason: {v}"
        );
        assert_eq!(fx.state_bytes(), before);
        assert_eq!(fx.consumed_ids(&fx.sid), consumed_before);
    }

    let outside_abs = outside_file.to_string_lossy().to_string();
    let mixed_args = fx.dispose_args(json!([
        {"req_id": rids[3], "disposition": "task", "plan_ref": "下一步#混批合法1", "acceptance": ["ok"],
         "done": true, "evidence_paths": ["evidence/inside_a.txt"], "evidence_summary": "合法证据"},
        {"req_id": rids[4], "disposition": "answered", "reason": "已答复混批第二项"},
        {"req_id": rids[5], "disposition": "task", "plan_ref": "下一步#混批越界", "acceptance": ["ok"],
         "done": true, "evidence_paths": [outside_abs], "evidence_summary": "越界证据"}
    ]));
    let before_mix = fx.state_bytes();
    let consumed_before_mix = fx.consumed_ids(&fx.sid);
    let (pre_m, tcid_m) = fx.pre(&fx.sid, "record_task_induction", &mixed_args, true);
    assert_eq!(pre_m.exit_code, 0);
    let proof_m = lh_core::caller::caller_proof_file_path(&fx.paths, &fx.sid, &tcid_m);
    assert!(proof_m.is_file());
    fx.land(
        &fx.sid,
        "main",
        "record_task_induction",
        &mixed_args,
        &tcid_m,
    );
    let vm = fx.local_call("record_task_induction", &mixed_args);
    assert_eq!(
        vm["ok"],
        json!(false),
        "mixed batch with 1 outside item must reject whole batch: {vm}"
    );
    assert!(
        vm["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("evidence path outside project_root"),
        "mixed batch rejection reason: {vm}"
    );
    assert_eq!(
        fx.state_bytes(),
        before_mix,
        "mixed batch rollback keeps state.json byte-identical (2 valid items NOT persisted)"
    );
    assert_eq!(fx.consumed_ids(&fx.sid), consumed_before_mix);
    assert!(
        proof_m.is_file(),
        "mixed batch failed proof remains unconsumed on disk"
    );

    let vm_replay = fx.local_call("record_task_induction", &mixed_args);
    assert_eq!(vm_replay["ok"], json!(false));
    assert_eq!(
        vm_replay["rejected_reason"], vm["rejected_reason"],
        "same-args replay repeats exact business rejection"
    );
    assert_eq!(fx.state_bytes(), before_mix);

    let mcp_resps = fx.mcp_stdio(&[json!({
        "jsonrpc": "2.0", "id": 92, "method": "tools/call",
        "params": {"name": "record_task_induction", "arguments": mixed_args}
    })]);
    let mb = mcp_tool_body(&mcp_resps, 92);
    assert_eq!(mb["ok"], json!(false));
    assert!(
        mb["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("evidence path outside project_root")
    );
    assert_eq!(fx.consumed_ids(&fx.sid), consumed_before_mix);

    let map_after = fx.boss_map(&fx.gid);
    assert!(boss_reqs::is_unreviewed(map_after.get(&rids[3]).unwrap()));
    assert!(boss_reqs::is_unreviewed(map_after.get(&rids[4]).unwrap()));
    assert!(boss_reqs::is_unreviewed(map_after.get(&rids[5]).unwrap()));
}

#[test]
fn r13_b_requirement_updates_subagent_cannot_spend_or_reset_main_or_other_entries() {
    let fx = Fx::new("b-subreq", json!({}));
    fx.append_prompt("老板真实开发需求：实现导出重试功能");
    assert_eq!(fx.ups("对账", false).exit_code, 0);
    let rid = fx.req_id_for_text("老板真实开发需求：实现导出重试功能");

    let main_upd = fx.dispose_args(json!([{"req_id": rid, "disposition": "task", "plan_ref": "下一步#导出重试", "acceptance": ["重试测试绿"]}]));
    let (mp, mt) = fx.pre(&fx.sid, "record_task_induction", &main_upd, true);
    assert_eq!(mp.exit_code, 0);
    fx.land(&fx.sid, "main", "record_task_induction", &main_upd, &mt);
    let main_pid = {
        let pend = caller_fixture::read_pending_caller_proofs(&fx.paths, &fx.sid);
        pend.iter()
            .find(|e| e.get("tool_call_id").and_then(Value::as_str) == Some(mt.as_str()))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };

    // Subagent running & ended attempts (different disposition: malicious excluded with reason to close someone else's task).
    let sub_upd = fx.dispose_args(
        json!([{"req_id": rid, "disposition": "excluded", "reason": "子代理想把别人任务排除掉"}]),
    );
    let agent = "agent-req-sub";
    let (sp, stcid) = fx.pre(&fx.sid, "record_task_induction", &sub_upd, false);
    assert_eq!(sp.exit_code, 0);
    fx.land(&fx.sid, agent, "record_task_induction", &sub_upd, &stcid);
    for phase in [0, 1] {
        let before = fx.state_bytes();
        let c_before = fx.consumed_ids(&fx.sid);
        let res = fx.local_call("record_task_induction", &sub_upd);
        assert_eq!(
            res["ok"],
            json!(false),
            "subagent requirement_updates must reject (phase {phase}): {res}"
        );
        assert_eq!(fx.state_bytes(), before);
        assert_eq!(fx.consumed_ids(&fx.sid), c_before);
        assert!(
            !c_before.contains(&main_pid),
            "main inflight proof never consumed by subagent attempt"
        );
        caller_fixture::append_wire_tool_result(
            &fx.agent_wire(&fx.sid, agent),
            agent,
            &stcid,
            json!("rejected"),
            now_ms(),
        );
        if phase == 0 {
            fx.end_subagent(agent);
        }
    }

    // Main uses its original inflight proof (no new Pre) and succeeds once.
    let main_res = fx.local_call("record_task_induction", &main_upd);
    assert_eq!(
        main_res["ok"],
        json!(true),
        "main inflight requirement_updates proof survives: {main_res}"
    );
    assert!(fx.consumed_ids(&fx.sid).contains(&main_pid));
    assert_eq!(fx.boss_map(&fx.gid)[&rid]["disposition"], json!("task"));
}

#[test]
fn r13_b_stop_real_binary_once_per_prompt_dispose_pass_reset_and_gates_matrix() {
    // Default config: boss_requirement_guard default true, intent_gate ask.
    let fx = Fx::new("b-stop", json!({}));
    fx.append_prompt("帮我顺手修一个短要求");
    let s1 = fx.stop("main");
    assert_eq!(
        s1.exit_code, 2,
        "first Stop with unreviewed must exit 2: stdout={} stderr={}",
        s1.stdout, s1.stderr
    );
    assert!(
        s1.stderr.contains("老板需求账本")
            && s1.stderr.contains("record_task_induction")
            && s1.stderr.contains("requirement_updates"),
        "Stop stderr instructs disposition: {}",
        s1.stderr
    );
    assert!(
        s1.stdout.is_empty(),
        "Stop block uses stderr + exit 2 with empty stdout (same contract as hard_stop)"
    );

    // Extract req_id directly from Stop stderr [rq_...] and dispose using ONLY that id (proves Stop persisted boss_reqs).
    let bracket_start = s1.stderr.find("[rq_").expect("stderr lists [req_id]");
    let bracket_end = s1.stderr[bracket_start..].find(']').unwrap() + bracket_start;
    let rid_from_stderr = &s1.stderr[bracket_start + 1..bracket_end];
    assert!(rid_from_stderr.starts_with("rq_") && rid_from_stderr.len() >= 10);
    assert_eq!(
        fx.status_for(&fx.sid)["boss_requirements"]["unreviewed_count"],
        json!(1)
    );

    // Same prompt second Stop passes (req_stop_blocked_once).
    let s2 = fx.stop("main");
    assert_eq!(
        s2.exit_code, 0,
        "second Stop in same prompt must pass: {}",
        s2.stderr
    );
    assert_eq!(s2.stdout, "");

    // Dispose via requirement_updates using req_id extracted from Stop stderr.
    let upd = fx.dispose_args(json!([{"req_id": rid_from_stderr, "disposition": "answered", "reason": "已在回复中说明处理结论"}]));
    let (vd, _) = fx.call_main("record_task_induction", &upd, false);
    assert_eq!(
        vd["ok"],
        json!(true),
        "dispose req_id from Stop stderr succeeds: {vd}"
    );
    assert_eq!(vd["remaining"]["unreviewed_count"], json!(0));
    assert_eq!(
        fx.load().sessions[&fx.sid]
            .get_extra("req_stop_blocked_once")
            .and_then(Value::as_bool),
        None
    );
    let s3 = fx.stop("main");
    assert_eq!(
        s3.exit_code, 0,
        "Stop after unreviewed=0 passes: {}",
        s3.stderr
    );

    // New prompt resets flag; steer UPS does not reset; pure hook_user_prompt_governance flag check too.
    fx.append_prompt("第二条新的老板开发要求");
    let s4 = fx.stop("main");
    assert_eq!(
        s4.exit_code, 2,
        "new prompt's unreviewed blocks first Stop again"
    );
    let steer_ups = fx.ups("插话不算新prompt", true);
    assert_eq!(steer_ups.exit_code, 0);
    assert_eq!(
        fx.load().sessions[&fx.sid]
            .get_extra("req_stop_blocked_once")
            .and_then(Value::as_bool),
        Some(true),
        "steer UPS does not reset req_stop_blocked_once"
    );
    let s5 = fx.stop("main");
    assert_eq!(
        s5.exit_code, 0,
        "once flag held across steer UPS so second Stop still passes"
    );

    // Pure governance UPS reset check (non-steer resets, steer keeps).
    let mut sess_clone = fx.load().sessions[&fx.sid].clone();
    sess_clone.set_extra("req_stop_blocked_once", json!(true));
    let cfg = lh_core::load_config(&fx.paths).unwrap();
    let _ = hook_user_prompt_governance(
        &mut sess_clone,
        &cfg,
        &json!({"is_steer": true, "prompt": "steer"}),
        now_ms(),
    );
    assert_eq!(
        sess_clone
            .get_extra("req_stop_blocked_once")
            .and_then(Value::as_bool),
        Some(true)
    );
    let _ = hook_user_prompt_governance(
        &mut sess_clone,
        &cfg,
        &json!({"is_steer": false, "prompt": "真实新prompt"}),
        now_ms(),
    );
    assert!(
        sess_clone
            .get_extra("req_stop_blocked_once")
            .and_then(Value::as_bool)
            .is_none(),
        "non-steer UPS removes req_stop_blocked_once"
    );

    // intent_gate="off" still enforces boss requirement Stop gate.
    let fx_off = Fx::new("b-stop-off", json!({"intent_gate": "off"}));
    fx_off.append_prompt("off 模式下老板新提的短要求");
    let so = fx_off.stop("main");
    assert_eq!(
        so.exit_code, 2,
        "boss Stop gate independent of intent_gate=off: {}",
        so.stderr
    );
    assert!(so.stderr.contains("老板需求账本"));

    // boss_requirement_guard=false -> no boss Stop gate.
    let fx_guard_off = Fx::new("b-stop-guardoff", json!({"boss_requirement_guard": false}));
    fx_guard_off.append_prompt("关掉账本开关时的新要求");
    assert_eq!(
        fx_guard_off.stop("main").exit_code,
        0,
        "boss_requirement_guard=false disables Stop gate"
    );

    // governance_enabled=false -> no governance Stop gate.
    let fx_gov_off = Fx::new("b-stop-govoff", json!({"governance_enabled": false}));
    fx_gov_off.append_prompt("治理关闭时的老板新要求");
    assert_eq!(
        fx_gov_off.stop("main").exit_code,
        0,
        "governance_enabled=false disables Stop gate"
    );

    // Subagent Stop never triggers boss gate even when main wire has unreviewed.
    fx.append_prompt("主会话未处置要求但子代理Stop不应被拦");
    fx.append_turn(
        &fx.sid,
        "agent-sub-stopper",
        "turn.prompt",
        "user",
        "子代理自己的提示",
    );
    let sub_stop = fx.stop("agent-sub-stopper");
    assert_eq!(
        sub_stop.exit_code, 0,
        "subagent transcript Stop always passes: {}",
        sub_stop.stderr
    );

    // Priority: hard_stop beats boss gate on its blocking turn, core_blocked does not get replaced.
    let mut sess_h = fx.load().sessions[&fx.sid].clone();
    sess_h.set_extra("intent", json!({"gate": "hard_stop"}));
    let cfg_ask = lh_core::load_config(&fx.paths).unwrap();
    let hg = hook_stop_governance(&mut sess_h, &cfg_ask, now_ms(), false, 5);
    assert_eq!(
        hg.block_new,
        Some("hard_stop"),
        "hard_stop priority before boss_requirement_unreviewed"
    );
    let mut sess_core = fx.load().sessions[&fx.sid].clone();
    sess_core.set_extra("intent", json!({"gate": "complete"}));
    let cg = hook_stop_governance(&mut sess_core, &cfg_ask, now_ms(), true, 5);
    assert_eq!(
        cg.block_new, None,
        "core context block priority unchanged and not replaced by boss gate"
    );
    // Real hard_stop record_intent_review path -> Stop #1 says hard_stop not boss.
    let fx_hard = Fx::new("b-stop-hard", json!({}));
    fx_hard.append_prompt("老板新要求与冲突测试");
    let hr = fx_hard.local_call(
        "record_intent_review",
        &json!({"session_id": fx_hard.sid, "classification": "conflict", "decision": "stop"}),
    );
    assert_eq!(hr["ok"], json!(true));
    assert_eq!(hr["gate"], json!("hard_stop"));
    let hs1 = fx_hard.stop("main");
    assert_eq!(hs1.exit_code, 2);
    assert!(
        hs1.stderr.contains("hard_stop") && !hs1.stderr.contains("未核实要求拦截"),
        "hard_stop blocks first with its own message: {}",
        hs1.stderr
    );
}

// ---------------------------------------------------------------------------
// Module B steer / compact / status / switch / cap tests
// ---------------------------------------------------------------------------

struct MockSteerTransport {
    offline: std::cell::Cell<bool>,
    get_fails_only: std::cell::Cell<bool>,
    attempts: std::cell::Cell<usize>,
    posts: std::cell::RefCell<Vec<(String, Value)>>,
}

impl MockSteerTransport {
    fn new() -> Self {
        Self {
            offline: std::cell::Cell::new(false),
            get_fails_only: std::cell::Cell::new(false),
            attempts: std::cell::Cell::new(0),
            posts: std::cell::RefCell::new(Vec::new()),
        }
    }
}

impl lh_core::steer_common::SteerTransport for MockSteerTransport {
    fn get(&self, _api_path: &str, _timeout_ms: u64) -> lh_core::steer_common::TransportResult {
        if self.offline.get() || self.get_fails_only.get() {
            lh_core::steer_common::TransportResult::Failed(
                "simulated transport unreachable".to_string(),
            )
        } else {
            lh_core::steer_common::TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
            }
        }
    }

    fn post_json(
        &self,
        api_path: &str,
        body: &Value,
        _timeout_ms: u64,
    ) -> lh_core::steer_common::TransportResult {
        self.attempts.set(self.attempts.get() + 1);
        if self.offline.get() {
            return lh_core::steer_common::TransportResult::Failed("offline".to_string());
        }
        self.posts
            .borrow_mut()
            .push((api_path.to_string(), body.clone()));
        lh_core::steer_common::TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0})),
        }
    }
}

#[test]
fn r13_b_steer_plan_pure_and_sidecar_mock_throttle_hash_failure_backoff() {
    // Pure plan checks first.
    let e1 = json!({"req_id": "rq_a", "disposition": "unreviewed", "preview": "p1", "seq": 1});
    let e1_vec = vec![e1.clone()];
    match boss_reqs::evaluate_boss_req_steer_plan(&e1_vec, false, "", 0, 0, 1_000) {
        BossReqSteerPlan::Send { compact, .. } => assert!(!compact),
        other => panic!("expected initial send plan: {other:?}"),
    }
    assert_eq!(
        boss_reqs::evaluate_boss_req_steer_plan(&[], false, "", 0, 0, 1_000),
        BossReqSteerPlan::Skip
    );
    assert_eq!(
        boss_reqs::evaluate_boss_req_steer_plan(&e1_vec, false, "", 0, 950, 1_000),
        BossReqSteerPlan::Skip
    );

    // Sidecar + mock integration through production runner.
    let fx = Fx::new("b-steer-mock", json!({}));
    fs::write(fx.main_wire(), b"").unwrap();
    fx.append_prompt("老板第一条未分类开发要求");
    let mock = MockSteerTransport::new();
    let t0 = now_ms();

    let r1 = run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t0, Some(&mock));
    assert_eq!(r1, BossReqSteerOutcome::SentOk);
    assert_eq!(mock.posts.borrow().len(), 1);
    let (path1, body1) = {
        let borrowed = mock.posts.borrow();
        (borrowed[0].0.clone(), borrowed[0].1.clone())
    };
    assert!(path1.ends_with("/steer") && path1.contains(&fx.sid));
    assert_eq!(
        body1["agent_id"],
        json!("main"),
        "steer body targets main loop"
    );
    let text1 = body1["content"][0]["text"].as_str().unwrap();
    assert!(
        text1.starts_with(BOSS_PREFIX) && text1.contains("原子步骤"),
        "steer text content: {text1}"
    );
    assert_eq!(
        extract_requirement_user_text(
            &json!({"type": "turn.steer", "origin": {"kind": "system_trigger"}, "input": [{"type": "text", "text": text1}]})
        ),
        None,
        "steer body text never collected from wire even if landed"
    );
    // Lock file released (no leftover .lock); sidecar .json exists.
    let steer_dir = fx.paths.state_dir.join("boss_req_steer");
    let names: Vec<String> = fs::read_dir(&steer_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        names.iter().any(|n| n.ends_with(".json")),
        "sidecar json exists: {names:?}"
    );
    assert!(
        !names.iter().any(|n| n.ends_with(".lock")),
        "sidecar lock released by RAII: {names:?}"
    );
    // New boss_reqs persisted by Post reconcile path.
    assert_eq!(fx.boss_map(&fx.gid).len(), 1);

    // Same batch hash within 120s -> skipped (no repeat send).
    let r_same = run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t0 + 5_000, Some(&mock));
    assert_eq!(r_same, BossReqSteerOutcome::Skipped);
    assert_eq!(mock.posts.borrow().len(), 1);

    // New real user turn.steer changes hash -> sent immediately even within 120s of last send.
    fx.append_turn(
        &fx.sid,
        "main",
        "turn.steer",
        "user",
        "老板中途steer插话第二条要求",
    );
    let r_newhash = run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t0 + 6_000, Some(&mock));
    assert_eq!(r_newhash, BossReqSteerOutcome::SentOk);
    assert_eq!(mock.posts.borrow().len(), 2);
    assert_eq!(
        boss_reqs::unreviewed_entries(&boss_reqs::stored_boss_reqs_entries(&fx.load(), &fx.gid))
            .len(),
        2
    );

    // Same hash after >=120s also allowed once.
    let r_120s = run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t0 + 130_000, Some(&mock));
    assert_eq!(r_120s, BossReqSteerOutcome::SentOk);
    assert_eq!(mock.posts.borrow().len(), 3);

    // Failure backoff: precheck fails at t_fail -> no post, >=30s before next retry even if new hash.
    mock.get_fails_only.set(true);
    fx.append_prompt("老板第三条新插话改变hash");
    let t_fail = t0 + 200_000;
    let r_fail = run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t_fail, Some(&mock));
    assert_eq!(r_fail, BossReqSteerOutcome::PrecheckFailed);
    assert_eq!(
        mock.posts.borrow().len(),
        3,
        "precheck failure sends zero POST"
    );
    mock.get_fails_only.set(false);
    let r_backoff =
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t_fail + 10_000, Some(&mock));
    assert_eq!(
        r_backoff,
        BossReqSteerOutcome::Skipped,
        "failed attempt suppresses retry for 30s"
    );
    assert_eq!(mock.posts.borrow().len(), 3);
    let r_after30 =
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t_fail + 31_000, Some(&mock));
    assert_eq!(
        r_after30,
        BossReqSteerOutcome::SentOk,
        "after 30s failure backoff retry allowed"
    );
    assert_eq!(mock.posts.borrow().len(), 4);
    assert!(
        fx.project.join(".lighthouse").exists()
            && fs::read_to_string(fx.paths.state_dir.join("monitor.log"))
                .unwrap_or_default()
                .contains("req_steer_skipped_no_transport"),
        "monitor.log records req_steer_skipped_no_transport on unreachable/precheck failure"
    );
}

#[test]
fn r13_b_post_real_hook_main_vs_subagent_owner_and_unreachable_steer_keeps_flag_then_ups_flush() {
    let fx = Fx::new("b-posthook", json!({}));
    // Main user message already tracked; add NEW user steer after UPS so Post detects delta.
    fx.append_prompt("初始老板要求");
    assert_eq!(fx.ups("初始UPS", false).exit_code, 0);
    let count_before = fx.boss_map(&fx.gid).len();
    fx.append_turn(
        &fx.sid,
        "main",
        "turn.steer",
        "user",
        "老板中途steer插话的新要求",
    );

    // Subagent Post first (land tool.call into agent wire): zero ledger reconcile write from Post.
    let sub_tcid = caller_fixture::unique_tool_call_id();
    let sub_args = json!({"path": "src/a.rs"});
    fx.land(&fx.sid, "agent-post-sub", "Read", &sub_args, &sub_tcid);
    let sub_post_payload = json!({
        "hook_event_name": "PostToolUse", "session_id": fx.sid, "cwd": fx.project_str,
        "client_type": "kimi_code_cli", "tool_name": "Read", "tool_input": sub_args,
        "tool_call_id": sub_tcid, "tool_output": "fn a() {}"
    });
    let sub_post = fx.hook("post-tool-use", &sub_post_payload);
    assert_eq!(sub_post.exit_code, 0, "subagent Post hook exit 0");
    assert_eq!(
        fx.boss_map(&fx.gid).len(),
        count_before,
        "subagent Post does zero boss_reqs reconcile writes"
    );
    // Complete subagent tool/turn lifecycle so running_subagents does not block subsequent main Stop.
    caller_fixture::append_wire_tool_result(
        &fx.agent_wire(&fx.sid, "agent-post-sub"),
        "agent-post-sub",
        &sub_tcid,
        json!("fn a() {}"),
        now_ms(),
    );
    fx.end_subagent("agent-post-sub");

    // Main Post with unreachable local server: reconciles new steer into boss_reqs, exit 0, logs skip, Stop still blocks.
    let main_tcid = caller_fixture::unique_tool_call_id();
    let main_tool_args = json!({"path": "src/a.rs"});
    fx.land(&fx.sid, "main", "Read", &main_tool_args, &main_tcid);
    let main_post_payload = json!({
        "hook_event_name": "PostToolUse", "session_id": fx.sid, "cwd": fx.project_str,
        "client_type": "kimi_code_cli", "tool_name": "Read", "tool_input": main_tool_args,
        "tool_call_id": main_tcid, "tool_output": "fn a() {}"
    });
    let main_post = fx.hook("post-tool-use", &main_post_payload);
    assert_eq!(
        main_post.exit_code, 0,
        "main Post with unreachable steer still exit 0"
    );
    assert_eq!(
        fx.boss_map(&fx.gid).len(),
        count_before + 1,
        "main Post persisted new turn.steer boss_req entry"
    );
    assert!(
        fs::read_to_string(fx.paths.state_dir.join("monitor.log"))
            .unwrap_or_default()
            .contains("req_steer_skipped_no_transport")
    );

    // Stop fallback still works after unreachable Post steer.
    let st_block = fx.stop("main");
    assert_eq!(
        st_block.exit_code, 2,
        "Stop fallback blocks unreviewed when steer unreachable"
    );

    // Compact flow: post-compact sets flag -> unreachable steer keeps flag -> next real main UPS injects compact summary and clears flag -> next UPS no repeat.
    let pc = fx.hook(
        "post-compact",
        &json!({"hook_event_name": "PostCompact", "session_id": fx.sid, "cwd": fx.project_str, "estimatedTokenCount": 5000}),
    );
    assert_eq!(pc.exit_code, 0);
    assert!(
        compact_pending_of(&fx.load(), &fx.sid),
        "post-compact sets boss_req_compact_pending"
    );

    let r_unreach = run_boss_req_steer_with_transport(&fx.paths, &fx.sid, now_ms() + 60_000, None);
    assert_eq!(r_unreach, BossReqSteerOutcome::NoTransport);
    assert!(
        compact_pending_of(&fx.load(), &fx.sid),
        "unreachable steer must NOT clear compact flag"
    );

    // Next real main UPS delivers compact summary via stdout and clears flag.
    fx.append_prompt("压缩后老板新发的一句真实指令");
    let u_compact = fx.ups("压缩后老板新发的一句真实指令", false);
    assert_eq!(u_compact.exit_code, 0);
    assert!(
        u_compact.stdout.contains("上下文压缩后重投未闭环老板要求"),
        "UPS injects compact open-items summary after unreachable steer: {}",
        u_compact.stdout
    );
    assert!(
        !compact_pending_of(&fx.load(), &fx.sid),
        "UPS delivery clears boss_req_compact_pending"
    );
    let u_next = fx.ups("再下一句普通消息", false);
    assert!(
        !u_next.stdout.contains("上下文压缩后重投未闭环老板要求"),
        "compact summary not repeated after flag cleared"
    );

    // Reachable Post steer compact path: classify all current unreviewed as task (open task remains, unreviewed=0),
    // run post-compact, then run steer with reachable mock -> compact steer sent once and flag cleared.
    let unrev_ids: Vec<Value> = boss_reqs::unreviewed_entries(&boss_reqs::stored_boss_reqs_entries(&fx.load(), &fx.gid))
        .iter()
        .map(|e| json!({"req_id": e["req_id"], "disposition": "task", "plan_ref": "下一步#压缩测试", "acceptance": ["验收绿"]}))
        .collect();
    assert!(!unrev_ids.is_empty());
    let upd_args = fx.dispose_args(Value::Array(unrev_ids));
    let (vd, _) = fx.call_main("record_task_induction", &upd_args, false);
    assert_eq!(vd["ok"], json!(true));
    assert_eq!(vd["remaining"]["unreviewed_count"], json!(0));
    assert!(vd["remaining"]["open_task_count"].as_i64().unwrap_or(0) >= 1);
    // Pure ups line returns None when unreviewed=0 even though open task exists (no nag).
    let entries_now = boss_reqs::stored_boss_reqs_entries(&fx.load(), &fx.gid);
    assert_eq!(boss_reqs::boss_reqs_ups_line(&entries_now, 6), None);

    let _ = fx.hook(
        "post-compact",
        &json!({"hook_event_name": "PostCompact", "session_id": fx.sid, "cwd": fx.project_str}),
    );
    assert!(compact_pending_of(&fx.load(), &fx.sid));
    let mock2 = MockSteerTransport::new();
    let t_send = now_ms() + 500_000;
    let r_compact_send =
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t_send, Some(&mock2));
    assert_eq!(r_compact_send, BossReqSteerOutcome::SentOk);
    assert!(
        !compact_pending_of(&fx.load(), &fx.sid),
        "SentOk clears compact flag"
    );
    let posts_compact: Vec<Value> = mock2
        .posts
        .borrow()
        .iter()
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(posts_compact.len(), 1);
    assert!(
        posts_compact[0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("上下文压缩后重投未闭环老板要求")
    );
    // Same open-task state afterwards: no unreviewed and no compact flag -> Skip, no extra posts.
    let r_after =
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t_send + 5_000, Some(&mock2));
    assert_eq!(r_after, BossReqSteerOutcome::Skipped);
    assert_eq!(
        mock2.posts.borrow().len(),
        1,
        "no repeat compact or unreviewed steer after flag cleared"
    );
}

#[test]
fn r13_b_status_readonly_and_switch_boss_requirement_gate_full_matrix() {
    let fx = Fx::new("b-switch", json!({}));
    // Clean ledger initially -> switch dry_run passes without any boss_reqs.
    let base_hp = "交接：继续推进当前计划";
    let s_clean = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, base_hp));
    assert!(s_clean.is_ok(), "clean switch dry_run passes: {s_clean:?}");

    // Write new user prompt directly to wire (no UPS): switch read-only view sees unreviewed and rejects.
    let unrev_text = "老板刚提出但未核实的换窗前新需求";
    fx.append_prompt(unrev_text);
    let s_unrev = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, base_hp));
    let err_unrev = s_unrev.expect_err("unreviewed switch must reject");
    assert!(
        err_unrev.contains("老板需求账本") && err_unrev.contains(unrev_text),
        "unreviewed error lists preview: {err_unrev}"
    );
    assert_eq!(
        fx.boss_map(&fx.gid).len(),
        0,
        "switch gate used read-only view and did NOT persist new boss_reqs into state.json"
    );

    // Reconcile via UPS and classify into open task / await_user / answered / excluded across items.
    fx.append_prompt("纯问答：这样改有没有问题？");
    fx.append_prompt("待拍板：选方案A还是方案B？");
    fx.append_prompt("明确不做：深色皮肤这次别做");
    assert_eq!(fx.ups("对账全部输入", false).exit_code, 0);
    let rid_open = fx.req_id_for_text(unrev_text);
    let rid_ans = fx.req_id_for_text("纯问答：这样改有没有问题？");
    let rid_await = fx.req_id_for_text("待拍板：选方案A还是方案B？");
    let rid_excl = fx.req_id_for_text("明确不做：深色皮肤这次别做");

    let upd = fx.dispose_args(json!([
        {"req_id": rid_open, "disposition": "task", "plan_ref": "下一步#老板新任务", "acceptance": ["验收通过"], "done": false},
        {"req_id": rid_ans, "disposition": "answered", "reason": "已答复无问题"},
        {"req_id": rid_await, "disposition": "await_user", "reason": "请老板在 A/B 中拍板"},
        {"req_id": rid_excl, "disposition": "excluded", "reason": "老板明确不做此项"}
    ]));
    let (vd, _) = fx.call_main("record_task_induction", &upd, false);
    assert_eq!(vd["ok"], json!(true));

    let marker_open = format!("[{rid_open}]");
    let marker_await = format!("[{rid_await}]");
    // Neither marker anywhere -> rejects missing markers.
    let s_none = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, base_hp));
    let e_none = s_none.expect_err("missing markers must reject");
    assert!(
        e_none.contains(&rid_open)
            && e_none.contains(&rid_await)
            && e_none.contains("handoff_prompt"),
        "actual e_none: {e_none}"
    );

    // Archive only, handoff_prompt missing marker -> still rejects (checks args.handoff_prompt!).
    let mut arch = fs::read_to_string(fx.archive_file(&fx.gid)).unwrap();
    arch = arch.replace(
        "### 下一步\n",
        &format!("### 下一步\n- {marker_open} 老板新任务\n- {marker_await} 待拍板\n"),
    );
    fx.write_archive(&fx.gid, &arch);
    let s_arch_only = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, base_hp));
    assert!(
        s_arch_only.is_err(),
        "archive-only marker without handoff_prompt marker rejected"
    );
    let ea = s_arch_only.unwrap_err();
    assert!(
        ea.contains("handoff_prompt 缺") && ea.contains(&rid_open),
        "archive-only case names handoff_prompt 缺: {ea}"
    );

    // handoff_prompt has markers but remove one from archive -> rejects.
    let arch_bak = fx.archive_file(&fx.gid);
    let orig_arch_txt = fs::read_to_string(&arch_bak).unwrap();
    let hp_both = format!("{base_hp} {marker_open} {marker_await}");
    // Remove marker_open from archive temporarily.
    fs::write(
        &arch_bak,
        orig_arch_txt.replace(&marker_open, "[removed-marker]"),
    )
    .unwrap();
    let s_hp_only = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, &hp_both));
    assert!(
        s_hp_only.is_err(),
        "handoff-only marker without archive marker rejected"
    );
    fs::write(&arch_bak, &orig_arch_txt).unwrap();

    // Both markers in archive and handoff_prompt -> passes requirement gate and full dry_run Ok; dry_run consumes no proof.
    let consumed_before_dry = fx.consumed_ids(&fx.sid);
    let state_boss_before = fx.boss_map(&fx.gid);
    let s_both = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, &hp_both));
    assert!(
        s_both.is_ok(),
        "both markers present switch dry_run passes: {s_both:?}"
    );
    assert_eq!(
        fx.consumed_ids(&fx.sid),
        consumed_before_dry,
        "dry_run does not consume switch proof"
    );
    assert_eq!(
        fx.boss_map(&fx.gid),
        state_boss_before,
        "dry_run did not alter persisted boss_reqs"
    );

    // done=true task needs no marker anywhere -> open task completed with real evidence, then handoff without markers still passes.
    fs::write(fx.project.join("done-proof.log"), b"verified ok\n").unwrap();
    let upd_done = fx.dispose_args(json!([
        {"req_id": rid_open, "disposition": "task", "plan_ref": "下一步#老板新任务", "acceptance": ["验收通过"], "done": true, "evidence_paths": ["done-proof.log"], "evidence_summary": "验收测试通过"},
        {"req_id": rid_await, "disposition": "answered", "reason": "老板已拍板选 A，已记录"}
    ]));
    let (vdone, _) = fx.call_main("record_task_induction", &upd_done, false);
    assert_eq!(vdone["ok"], json!(true));
    assert_eq!(vdone["remaining"]["open_task_count"], json!(0));
    assert_eq!(vdone["remaining"]["await_user_count"], json!(0));
    let s_after_done = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, base_hp));
    assert!(
        s_after_done.is_ok(),
        "done=true and answered items need no handoff markers: {s_after_done:?}"
    );

    // Non-dry-run rejection before handoff writes and without consuming proof: add unreviewed then dry_run=false.
    fx.append_prompt("未闭环就正式交班应被拦");
    let hp_formal = format!("{base_hp} 正式");
    let formal_args = json!({
        "session_id": fx.sid, "handoff_prompt": hp_formal, "dry_run": false,
        "work_line": "production", "handoff_intent": "await_user",
        "required_capabilities": "Skill: test-skill", "user_directives": "禁止：越权",
    });
    let before_formal = fx.state_bytes();
    let s_formal = fx.switch_call(&fx.sid, &formal_args);
    assert!(s_formal.is_err() && s_formal.as_ref().unwrap_err().contains("老板需求账本"));
    assert_eq!(
        fx.state_bytes(),
        before_formal,
        "non-dry-run boss gate rejects before any state/handoff writes"
    );
    assert!(
        !fx.project.join("【灯塔协议】交接提示词.md").exists(),
        "rejected formal switch writes no consume file"
    );

    // Cross-goal isolation: dirty goal_A open/unreviewed items do not block clean goal_B switch.
    let mut fx_cross = Fx::new("b-switch-cross", json!({}));
    fx_cross.append_prompt("目标A的未闭环要求");
    assert_eq!(fx_cross.ups("A对账", false).exit_code, 0);
    let sa_dirty = fx_cross.switch_call(&fx_cross.sid, &switch_base_args(&fx_cross.sid, "交接A"));
    assert!(sa_dirty.is_err(), "goal A dirty blocked");
    let sid_b = "sess_clean_goal_b";
    fx_cross.add_session(sid_b, "goal_clean_B");
    let sb_clean = fx_cross.switch_call(sid_b, &switch_base_args(sid_b, "交接B目标"));
    assert!(
        sb_clean.is_ok(),
        "unrelated goal B clean switch unaffected by goal A unreviewed: {sb_clean:?}"
    );

    // Config off / governance off do not block switch.
    let fx_off = Fx::new("b-switch-off", json!({"boss_requirement_guard": false}));
    fx_off.append_prompt("guard关闭时未核实输入");
    assert!(
        fx_off
            .switch_call(&fx_off.sid, &switch_base_args(&fx_off.sid, "交接"))
            .is_ok()
    );
    let fx_gov = Fx::new("b-switch-govoff", json!({"governance_enabled": false}));
    fx_gov.append_prompt("治理关闭时未核实输入");
    assert!(
        fx_gov
            .switch_call(&fx_gov.sid, &switch_base_args(&fx_gov.sid, "交接"))
            .is_ok()
    );

    // Status read-only: ambiguous/no_session branches return boss_requirements null; boss_requirements open_items fields exact.
    let st_view = fx_cross.status_for(&fx_cross.sid);
    let open_items = st_view["boss_requirements"]["open_items"]
        .as_array()
        .unwrap();
    assert!(open_items.iter().all(|it| {
        it.get("req_id").is_some()
            && it.get("marker").is_some()
            && it.get("disposition").is_some()
            && it.get("done").is_some()
            && it.get("plan_ref").is_some()
            && it.get("preview").is_some()
    }));
    let empty_paths_home = fx.root.join("empty_home_for_nosession");
    fs::create_dir_all(empty_paths_home.join("lighthouse")).unwrap();
    let paths_empty = Paths::new(&empty_paths_home);
    let ns = lh_core::tool_get_context_status(&paths_empty, &json!({})).unwrap();
    if ns.get("status").and_then(Value::as_str) == Some("no_session") {
        assert_eq!(ns["boss_requirements"], Value::Null);
    }
    assert_eq!(
        st_view["risk_consent"]["covered_risk_kinds"],
        Value::Null,
        "no risk registered -> risk_consent null summary"
    );
}

#[test]
fn r13_b_soft_cap_400_archives_only_closed_and_archive_failure_keeps_state() {
    let fx = Fx::new("b-cap400", json!({}));
    fs::write(fx.main_wire(), b"").unwrap();
    for i in 0..405 {
        fx.append_prompt(&format!("老板第{i}条输入指令内容"));
    }
    let mut st = fx.load();
    let added = boss_reqs::reconcile_goal_boss_reqs_in_state(
        &mut st,
        &fx.paths,
        &fx.sid,
        &fx.gid,
        now_ms(),
    )
    .unwrap();
    assert_eq!(added, 405);
    assert_eq!(
        boss_reqs::stored_boss_reqs_entries(&st, &fx.gid).len(),
        405,
        "soft cap never evicts unreviewed items even beyond 400"
    );
    // Persist initial 405 via UPS on fresh state (or write st through production reconcile path via UPS).
    // Use tool path to test archive-before-evict and failure atomicity on a cloned in-memory state:
    let mut st_with_closed = st.clone();
    // Archive directory pre-created as a DIRECTORY with the exact target .jsonl filename -> open for append fails.
    let arch_name = format!("boss-reqs-archive-{}.jsonl", safe_stem(&fx.gid));
    let arch_dir_as_file_blocker = fx.project.join(".lighthouse/governance").join(&arch_name);
    fs::create_dir_all(&arch_dir_as_file_blocker).unwrap();

    // Close 10 oldest items in st_with_closed (in-memory pure state) then reconcile -> eviction tries archive write and fails -> state map & cursor unchanged.
    let entries_sorted = boss_reqs::stored_boss_reqs_entries(&st_with_closed, &fx.gid);
    let close_ten: Vec<String> = entries_sorted
        .iter()
        .take(10)
        .map(|e| e["req_id"].as_str().unwrap().to_string())
        .collect();
    for rid in &close_ten {
        if let Some(e) = st_with_closed
            .goals
            .get_mut(&fx.gid)
            .unwrap()
            .fields
            .get_mut("boss_reqs")
            .and_then(Value::as_object_mut)
            .and_then(|m| m.get_mut(rid))
            .and_then(Value::as_object_mut)
        {
            e.insert("disposition".into(), json!("answered"));
            e.insert("done".into(), json!(true));
        }
    }
    // Trigger reconcile with a new wire line so reconcile runs and attempts overflow eviction.
    fx.append_prompt("第406条触发归档检查的新输入");
    let before_entries = boss_reqs::stored_boss_reqs_entries(&st_with_closed, &fx.gid);
    let before_offset = st_with_closed.sessions[&fx.sid]
        .get_extra("boss_req_wire_offset")
        .cloned();
    let res_fail = boss_reqs::reconcile_goal_boss_reqs_in_state(
        &mut st_with_closed,
        &fx.paths,
        &fx.sid,
        &fx.gid,
        now_ms(),
    );
    assert!(
        res_fail.is_err(),
        "archive write failure returns Err: {res_fail:?}"
    );
    assert_eq!(
        boss_reqs::stored_boss_reqs_entries(&st_with_closed, &fx.gid),
        before_entries,
        "archive write failure leaves in-memory state entries 100% unchanged (nothing evicted)"
    );
    assert_eq!(
        st_with_closed.sessions[&fx.sid]
            .get_extra("boss_req_wire_offset")
            .cloned(),
        before_offset,
        "cursor also unchanged on archive failure"
    );

    // Remove directory blocker via Rust remove_dir and retry -> succeeds, evicts ONLY oldest closed (<=5 evicted, all closed), open/unreviewed never lost.
    fs::remove_dir(&arch_dir_as_file_blocker).unwrap();
    assert!(!arch_dir_as_file_blocker.exists());
    let res_ok = boss_reqs::reconcile_goal_boss_reqs_in_state(
        &mut st_with_closed,
        &fx.paths,
        &fx.sid,
        &fx.gid,
        now_ms(),
    );
    assert!(
        res_ok.is_ok(),
        "retry after removing blocker succeeds: {res_ok:?}"
    );
    let final_entries = boss_reqs::stored_boss_reqs_entries(&st_with_closed, &fx.gid);
    assert_eq!(
        final_entries.len(),
        400,
        "overflow trimmed to soft cap 400 (406 -> 400)"
    );
    // Before overflow: 406 items = 10 closed + 396 unreviewed -> evict 6 oldest closed -> 4 closed + 396 unreviewed remain.
    assert_eq!(
        boss_reqs::unreviewed_entries(&final_entries).len(),
        396,
        "every unreviewed item survived eviction"
    );
    let closed_remaining = final_entries
        .iter()
        .filter(|e| !boss_reqs::is_unreviewed(e))
        .count();
    assert_eq!(
        closed_remaining, 4,
        "10 closed - 6 evicted = 4 closed remaining"
    );
    let arch_text = fs::read_to_string(&arch_dir_as_file_blocker).unwrap();
    let arch_lines: Vec<&str> = arch_text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        arch_lines.len(),
        6,
        "6 closed archived entries written to jsonl"
    );
    let mut archived_ids = Vec::new();
    for line in &arch_lines {
        let v: Value = serde_json::from_str(line).unwrap();
        let rid = v["req_id"].as_str().unwrap();
        archived_ids.push(rid.to_string());
        assert_eq!(
            v["disposition"],
            json!("answered"),
            "only closed items archived"
        );
        assert!(v["done"].as_bool() == Some(true));
        assert!(
            st_with_closed
                .goals
                .get(&fx.gid)
                .unwrap()
                .get("boss_reqs")
                .unwrap()
                .get(rid)
                .is_none(),
            "archived item removed from active map"
        );
    }
    assert_eq!(
        archived_ids,
        close_ten[..6].to_vec(),
        "exact oldest 6 closed req_ids archived in seq order"
    );
    let archived_set: std::collections::BTreeSet<&str> =
        archived_ids.iter().map(String::as_str).collect();
    let close_first6: std::collections::BTreeSet<&str> =
        close_ten[..6].iter().map(String::as_str).collect();
    assert_eq!(archived_set, close_first6);
}

#[test]
fn r13_b_config_switch_defaults_and_enum_namespaces_disjoint() {
    assert_eq!(boss_reqs::BOSS_REQ_DISPOSITIONS.len(), 5);
    assert_eq!(boss_reqs::BOSS_REQ_UPDATE_DISPOSITIONS.len(), 4);
    for d in boss_reqs::BOSS_REQ_UPDATE_DISPOSITIONS {
        assert!(boss_reqs::BOSS_REQ_DISPOSITIONS.contains(&d));
    }
    assert!(!boss_reqs::BOSS_REQ_DISPOSITIONS.contains(&"G-IRREV"));
    assert_eq!(
        lh_core::config::KNOWN_KEYS.len(),
        28,
        "KNOWN_KEYS stays 28 (boss_requirement_guard is optional extra key)"
    );

    let mut m = Map::new();
    let def_cfg = lh_core::config::build_config(Some(m.clone())).unwrap();
    assert!(
        def_cfg.boss_requirement_guard_enabled(),
        "default boss_requirement_guard=true"
    );
    m.insert("boss_requirement_guard".into(), json!(false));
    assert!(
        !lh_core::config::build_config(Some(m.clone()))
            .unwrap()
            .boss_requirement_guard_enabled()
    );
    for v in [json!("false"), json!(0), Value::Null] {
        m.insert("boss_requirement_guard".into(), v);
        assert!(
            lh_core::config::build_config(Some(m.clone()))
                .unwrap()
                .boss_requirement_guard_enabled(),
            "only literal false disables"
        );
    }
    // intent_gate off decoupling: load config with intent_gate off and boss_requirement_guard default true.
    m.clear();
    m.insert("intent_gate".into(), json!("off"));
    assert!(
        lh_core::config::build_config(Some(m))
            .unwrap()
            .boss_requirement_guard_enabled()
    );
}

#[test]
fn r13_readme_module_b_examples_direct_read_execute() {
    verify_all_readme_copies_identical_blocks();
    let root_txt = fs::read_to_string(workspace_repo_root().join("README.md")).unwrap();

    // req_task_intake.
    let b = parse_readme_unified_block(&root_txt, "risk-example:req_task_intake");
    assert_eq!(b.user_turns.len(), 1);
    assert!(
        b.user_turns[0].chars().count() < 300 && !b.user_turns[0].contains('\n'),
        "short single-line prompt <300 chars"
    );
    let fx = Fx::new("rd-reqintake", json!({}));
    for u in &b.user_turns {
        fx.append_prompt(u);
    }
    let u_out = fx.ups("入账UPS", false);
    assert_eq!(u_out.exit_code, 0);
    let rid1 = fx.req_id_for_text(&b.user_turns[0]);
    assert!(
        u_out.stdout.contains(&rid1) && u_out.stdout.contains(BOSS_PREFIX),
        "UPS stdout lists new req_id and ledger line"
    );
    let status_items = fx.status_for(&fx.sid)["boss_requirements"]["open_items"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        status_items
            .iter()
            .any(|it| it["req_id"].as_str() == Some(rid1.as_str())
                && it["disposition"].as_str() == Some("unreviewed"))
    );

    let runs = execute_block_main_steps(&fx, &b, std::slice::from_ref(&rid1));
    assert_eq!(runs[0].res["applied"], json!(1));
    assert_eq!(runs[0].res["remaining"]["unreviewed_count"], json!(0));
    assert_eq!(runs[0].res["remaining"]["open_task_count"], json!(1));
    let marker = format!("[{rid1}]");
    assert!(
        runs[0].res["plan_markers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["marker"].as_str() == Some(marker.as_str())
                && m["req_id"].as_str() == Some(rid1.as_str())),
        "response contains plan_marker [req_id]"
    );
    let ind = fx.load().sessions[&fx.sid].extra["induction"].clone();
    assert_eq!(ind["prompted"], json!(true));
    assert_eq!(ind["count"].as_i64().unwrap_or(0), 0);
    assert_eq!(ind["task_count"].as_i64().unwrap_or(0), 0);

    // Write plan_marker into archive (下一步) only; handoff_prompt without marker -> rejected with req_id.
    let arch_orig = fs::read_to_string(fx.archive_file(&fx.gid)).unwrap();
    let arch_with = arch_orig.replacen(
        "### 下一步\n",
        &format!("### 下一步\n- {marker} 导出重试任务\n"),
        1,
    );
    assert_ne!(arch_with, arch_orig);
    fx.write_archive(&fx.gid, &arch_with);

    let hp_without = "交接：继续推进当前工作";
    let args_without = switch_base_args(&fx.sid, hp_without);
    let s_missing_hp = fx.switch_call(&fx.sid, &args_without);
    assert!(
        s_missing_hp.is_err(),
        "archive has marker but handoff_prompt lacks it -> switch rejected"
    );
    assert!(
        s_missing_hp.clone().unwrap_err().contains(&rid1),
        "error names missing req_id {rid1}; actual: {:?}",
        s_missing_hp
    );

    // Also archive missing marker (temporarily strip) with handoff_prompt lacking it -> rejected.
    let hp_with = format!("{hp_without} {marker}");
    let s_with_marker = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, &hp_with));
    assert!(
        s_with_marker.is_ok(),
        "both archive and handoff_prompt carry marker -> dry-run passes: {s_with_marker:?}"
    );

    // Mark done=true with a real non-empty evidence file using README plan_ref/acceptance from parsed JSON.
    fs::write(
        fx.project.join("retry-evidence.log"),
        b"timeout retry test suite: 4 passed, 0 failed\n",
    )
    .unwrap();
    let ru_template = b.raw_object["steps"][0]["args"]["requirement_updates"][0].clone();
    let mut done_item = ru_template.clone();
    done_item["done"] = json!(true);
    done_item["evidence_paths"] = json!(["retry-evidence.log"]);
    done_item["evidence_summary"] = json!("超时重试用例 4/4 通过且日志无报错");
    let done_args = replace_ids_in_value(
        &json!({
            "session_id": "${SESSION_ID}",
            "verbatim_items": [],
            "explicit_constraints": [],
            "inferred": [],
            "missing": [],
            "tasks": [],
            "excluded": [],
            "requirement_updates": [done_item],
        }),
        &fx.sid,
        &fx.gid,
        std::slice::from_ref(&rid1),
    );
    let (vdone, _) = fx.call_main("record_task_induction", &done_args, false);
    assert_eq!(
        vdone["ok"],
        json!(true),
        "done=true with real relative evidence file succeeds: {vdone}"
    );
    assert_eq!(vdone["remaining"]["open_task_count"], json!(0));
    // done=true task needs no marker in handoff_prompt -> switch dry-run passes even without marker.
    let s_after_done = fx.switch_call(&fx.sid, &switch_base_args(&fx.sid, hp_without));
    assert!(
        s_after_done.is_ok(),
        "done task frees handoff_prompt marker requirement: {s_after_done:?}"
    );

    // req_excluded_audit: two independent user turns -> REQ_ID_1 / REQ_ID_2, empty reason fails first then answered+excluded succeed.
    let b2 = parse_readme_unified_block(&root_txt, "risk-example:req_excluded_audit");
    assert_eq!(b2.user_turns.len(), 2);
    let fx2 = Fx::new("rd-reqexcl", json!({}));
    for u in &b2.user_turns {
        fx2.append_prompt(u);
    }
    assert_eq!(fx2.ups("两条输入对账", false).exit_code, 0);
    let r1 = fx2.req_id_for_text(&b2.user_turns[0]);
    let r2 = fx2.req_id_for_text(&b2.user_turns[1]);
    assert_ne!(r1, r2);
    // Confirm mapping order in boss_reqs map matches previews of user_turns[0] and user_turns[1].
    let map2 = fx2.boss_map(&fx2.gid);
    assert_eq!(
        map2[&r1]["preview"],
        json!(b2.user_turns[0]),
        "REQ_ID_1 maps to user_turns[0]"
    );
    assert_eq!(
        map2[&r2]["preview"],
        json!(b2.user_turns[1]),
        "REQ_ID_2 maps to user_turns[1]"
    );

    let s0 = execute_one_block_step(&fx2, &b2, 0, &[r1.clone(), r2.clone()]);
    assert_eq!(s0.res["ok"], json!(false));
    assert_eq!(
        fx2.status_for(&fx2.sid)["boss_requirements"]["unreviewed_count"],
        json!(2),
        "after failed empty-reason step unreviewed still 2"
    );
    let s1 = execute_one_block_step(&fx2, &b2, 1, &[r1.clone(), r2.clone()]);
    assert_eq!(s1.res["ok"], json!(true));
    assert_eq!(s1.res["remaining"]["unreviewed_count"], json!(1));
    assert_eq!(s1.res["remaining"]["open_task_count"], json!(0));
    let s2 = execute_one_block_step(&fx2, &b2, 2, &[r1.clone(), r2.clone()]);
    assert_eq!(s2.res["ok"], json!(true));
    assert_eq!(s2.res["remaining"]["unreviewed_count"], json!(0));
    assert_eq!(s2.res["remaining"]["open_task_count"], json!(0));
    assert_eq!(s2.res["remaining"]["await_user_count"], json!(0));
    assert!(
        s2.res["visible_note"]
            .as_str()
            .unwrap_or("")
            .contains("excluded")
    );

    // Switch dry-run passes requirement gate without carrying these answered/excluded req_ids.
    let hp_clean = "交接：继续其他开发任务";
    let sw = fx2.switch_call(&fx2.sid, &switch_base_args(&fx2.sid, hp_clean));
    assert!(
        sw.is_ok(),
        "answered/excluded items do not block switch without markers: {sw:?}"
    );
}
