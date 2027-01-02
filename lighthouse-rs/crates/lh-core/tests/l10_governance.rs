#[path = "caller_fixture/mod.rs"]
mod caller_fixture;
mod common;

use std::path::PathBuf;

use common::TempDir;
use lh_core::governance::scope_state::{INDUCTION_FIELDS, INTENT_FIELDS};
use lh_core::{ARCHIVE_FILENAME, Paths, Session, State, load_state, save_state};
use serde_json::{Map, Value, json};

struct Fx {
    #[allow(dead_code)]
    tmp: TempDir,
    paths: Paths,
    #[allow(dead_code)]
    home: PathBuf,
    project: PathBuf,
    sid: String,
}

impl Fx {
    fn new(tag: &str, mut cfg: Value) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.path().to_path_buf();
        let paths = Paths::new(&home);
        let project = home.join("project");
        std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
        std::fs::write(project.join(".lighthouse").join("enabled"), "").unwrap();
        std::fs::write(
            project.join(ARCHIVE_FILENAME),
            "# 测试项目档案\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- 阶段目标：完成 A 后暂停\n\n## 四 进度快照\n### 下一步\n- 继续 B\n",
        )
        .unwrap();
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        if !cfg.is_object() {
            cfg = json!({});
        }
        let obj = cfg.as_object_mut().unwrap();
        if !obj.contains_key("launch") {
            obj.insert("launch".into(), json!("none"));
        }
        std::fs::write(&paths.config_file, cfg.to_string()).unwrap();
        let sid = "session_l10".to_string();
        let session_dir = home.join("sessions").join("wd_test").join(&sid);
        std::fs::create_dir_all(session_dir.join("agents").join("main")).unwrap();
        std::fs::write(
            session_dir.join("state.json"),
            json!({"id": sid, "cwd": project.to_string_lossy(), "createdAt": 1, "updatedAt": 1})
                .to_string(),
        )
        .unwrap();
        let mut state = State::empty();
        let mut sess = Session::default();
        sess.set_extra("cwd", Value::String(project.to_string_lossy().to_string()));
        sess.set_extra("cwd_source", Value::String("disk".into()));
        sess.set_extra("last_seen", Value::from(lh_core::time_util::now_ms()));
        state.sessions.insert(sid.clone(), sess);
        state.current = Some(sid.clone());
        save_state(&paths, &state).unwrap();
        Fx {
            tmp,
            paths,
            home,
            project,
            sid,
        }
    }

    fn read_config(&self) -> Value {
        let text = std::fs::read_to_string(&self.paths.config_file).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn raw_call(&self, name: &str, args: Value) -> Result<Value, String> {
        let name_val = Value::String(name.to_string());
        lh_core::tools::dispatch_tool(&self.paths, Some(&name_val), &args)
            .map_err(|e| e.message().to_string())
    }

    fn try_call(&self, name: &str, mut args: Value) -> Result<Value, String> {
        if let Some(obj) = args.as_object_mut()
            && !obj.contains_key("session_id")
        {
            obj.insert("session_id".into(), Value::String(self.sid.clone()));
        }
        let name_val = Value::String(name.to_string());
        lh_core::tools::dispatch_tool(&self.paths, Some(&name_val), &args)
            .map_err(|e| e.message().to_string())
    }

    fn call(&self, name: &str, args: Value) -> Value {
        self.try_call(name, args).expect("tool call")
    }

    fn review(&self, mut args: Value) -> Value {
        if let Some(obj) = args.as_object_mut() {
            obj.entry("session_id".to_string())
                .or_insert_with(|| Value::String(self.sid.clone()));
        }
        self.call("record_intent_review", args)
    }

    fn state(&self) -> State {
        load_state(&self.paths).unwrap()
    }

    fn session(&self) -> Session {
        self.state()
            .sessions
            .get(&self.sid)
            .cloned()
            .expect("session")
    }

    fn intent(&self) -> Option<Map<String, Value>> {
        self.session()
            .extra
            .get("intent")
            .and_then(Value::as_object)
            .cloned()
    }

    fn scope(&self) -> Option<Map<String, Value>> {
        self.session()
            .extra
            .get("scope")
            .and_then(Value::as_object)
            .cloned()
    }

    fn induction(&self) -> Option<Map<String, Value>> {
        self.session()
            .extra
            .get("induction")
            .and_then(Value::as_object)
            .cloned()
    }

    fn governance_dir(&self) -> PathBuf {
        self.project.join(".lighthouse").join("governance")
    }

    fn audit_files(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(self.governance_dir()) {
            for entry in entries.flatten() {
                if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    out.push(entry.file_name().to_string_lossy().to_string());
                }
            }
        }
        out.sort();
        out
    }

    fn read_audit(&self, rel: &str) -> Value {
        let text = std::fs::read_to_string(self.project.join(rel)).expect("audit file");
        serde_json::from_str(&text).expect("audit json")
    }

    fn append_agent_wire_line(&self, sid: &str, agent: &str, line: &Value) {
        let path = self
            .home
            .join("sessions")
            .join("wd_test")
            .join(sid)
            .join("agents")
            .join(agent)
            .join("wire.jsonl");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text.push_str(&line.to_string());
        text.push('\n');
        std::fs::write(&path, text).unwrap();
    }

    fn seed_user_prompt(&self, sid: &str, text: &str) {
        self.append_agent_wire_line(
            sid,
            "main",
            &json!({
                "type": "turn.prompt",
                "time": lh_core::time_util::now_ms(),
                "origin": {"kind": "user", "display_text": text},
                "input": [{"type": "text", "text": text}],
            }),
        );
    }

    fn seed_tool_call(&self, sid: &str, agent: &str, name: &str, args: &Value) {
        let wire = self
            .home
            .join("sessions")
            .join("wd_test")
            .join(sid)
            .join("agents")
            .join(agent)
            .join("wire.jsonl");
        caller_fixture::record_caller_call_with_wire(
            &self.paths,
            &wire,
            sid,
            agent,
            &self.project.to_string_lossy(),
            name,
            args,
            lh_core::time_util::now_ms(),
        );
    }

    fn mode_call_args(
        &self,
        sid: &str,
        mode_action: &str,
        scope: Option<&str>,
        quote: &str,
        tool_name: &str,
    ) -> Value {
        let mut v = json!({
            "session_id": sid,
            "classification": "complete",
            "decision": "continue",
            "gaps": [],
            "explicit_constraints": [],
            "preserved_verbatim": [],
            "tasks": tasks_one(),
            "mode_action": mode_action,
            "source_quote": quote,
        });
        if let Some(s) = scope {
            v["scope"] = json!(s);
        }
        self.seed_user_prompt(sid, quote);
        self.seed_tool_call(sid, "main", tool_name, &v);
        v
    }

    fn review_with_mode(&self, mode_action: &str, scope: Option<&str>, quote: &str) -> Value {
        let args = self.mode_call_args(
            &self.sid,
            mode_action,
            scope,
            quote,
            "mcp__plugin-lighthouse_lighthouse-assistant__record_in_-31e93e2c",
        );
        self.review(args)
    }

    fn seed_session_mode(&self, mode: &str) {
        let paths = self.paths.clone();
        let sid = self.sid.clone();
        let mode = mode.to_string();
        lh_core::update_state(
            &paths,
            &lh_core::UpdateOptions {
                timeout_ms: Some(3000),
                required: true,
            },
            move |st| {
                if let Some(sess) = st.sessions.get_mut(&sid) {
                    let mut obj = sess
                        .get_extra("intent")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    obj.insert("mode".into(), Value::String(mode.clone()));
                    sess.set_extra("intent", Value::Object(obj));
                }
            },
        )
        .unwrap();
    }
}

fn tasks_one() -> Value {
    json!([{"id": "T1", "text": "完成任务", "acceptance": ["done"], "constraints": []}])
}

fn complete_continue() -> Value {
    json!({
        "classification": "complete",
        "decision": "continue",
        "explicit_constraints": [],
        "preserved_verbatim": [],
        "tasks": tasks_one(),
    })
}

fn assert_ok_false(resp: &Value) {
    assert_eq!(resp["ok"], json!(false), "resp={resp}");
}

fn assert_intent_whitelist(intent: &Map<String, Value>) {
    for key in intent.keys() {
        assert!(
            INTENT_FIELDS.contains(&key.as_str()),
            "intent contains non-whitelisted key {key}: {intent:?}"
        );
    }
    assert!(
        intent.len() <= INTENT_FIELDS.len(),
        "intent whitelist is {} fields max",
        INTENT_FIELDS.len()
    );
}

fn assert_induction_whitelist(ind: &Map<String, Value>) {
    for key in ind.keys() {
        assert!(
            INDUCTION_FIELDS.contains(&key.as_str()),
            "induction contains non-whitelisted key {key}: {ind:?}"
        );
    }
    assert!(ind.len() <= 6, "induction whitelist is 6 fields max");
}

// ================================================================ ICG

#[test]
fn icg_positive_audit_and_intent_whitelist() {
    let fx = Fx::new("icg-pass", json!({}));
    let resp = fx.review(complete_continue());
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("complete"));
    assert_eq!(resp["rejected_reason"], Value::Null);
    assert_eq!(resp["asks_remaining"], json!({}));
    assert_eq!(resp["must_ask_before"], json!([]));
    let audit_file = resp["audit_file"].as_str().unwrap().to_string();
    assert!(
        audit_file.starts_with(".lighthouse/governance/session_l10-"),
        "{audit_file}"
    );
    assert!(audit_file.ends_with(".json"));
    let audit = fx.read_audit(&audit_file);
    assert_eq!(audit["tool"], json!("record_intent_review"));
    assert_eq!(audit["session_id"], json!("session_l10"));
    assert!(audit["at"].is_i64());
    assert_eq!(audit["input"]["classification"], json!("complete"));
    assert_eq!(audit["result"]["ok"], json!(true));
    assert_eq!(audit["result"]["gate"], json!("complete"));
    assert!(audit["rules_checked"].is_array());

    let intent = fx.intent().expect("intent object");
    assert_intent_whitelist(&intent);
    assert_eq!(intent["gate"], json!("complete"));
    assert_eq!(intent["stop_blocked_once"], json!(false));
    assert!(
        !intent.contains_key("intent_prompted"),
        "intent_prompted must never be persisted in state"
    );
    assert_eq!(intent["intent_missing_notified"], json!(false));
    assert_eq!(intent["asks_remaining"], json!({}));
    assert_eq!(intent["audit_file"], json!(audit_file));
    assert!(intent["updated_at"].is_i64());
    assert!(
        !intent.contains_key("mode"),
        "mode only set by session scope"
    );

    // second call produces a distinct audit file (never overwritten)
    let resp2 = fx.review(complete_continue());
    let audit2 = resp2["audit_file"].as_str().unwrap().to_string();
    assert_ne!(audit_file, audit2);
    assert_eq!(fx.audit_files().len(), 2);

    // unknown keys dropped from intent object on the next successful write
    let paths = fx.paths.clone();
    let sid = fx.sid.clone();
    lh_core::update_state(
        &paths,
        &lh_core::UpdateOptions {
            timeout_ms: Some(3000),
            required: true,
        },
        |state| {
            if let Some(sess) = state.sessions.get_mut(&sid)
                && let Some(Value::Object(intent)) = sess.extra.get_mut("intent")
            {
                intent.insert("bogus_field".into(), json!(1));
            }
        },
    )
    .unwrap();
    let resp3 = fx.review(complete_continue());
    assert_eq!(resp3["ok"], json!(true));
    let intent = fx.intent().unwrap();
    assert_intent_whitelist(&intent);
    assert!(!intent.contains_key("bogus_field"));
}

#[test]
fn icg_rejections_do_not_change_state() {
    let fx = Fx::new("icg-rej", json!({}));
    // ICG-1: error + continue
    let resp =
        fx.review(json!({"classification": "error", "decision": "continue", "tasks": tasks_one()}));
    assert_ok_false(&resp);
    assert_eq!(resp["gate"], json!("hard_stop"));
    assert_eq!(resp["rejected_reason"], json!("error 类不得 continue"));
    assert!(
        resp["audit_file"]
            .as_str()
            .unwrap()
            .starts_with(".lighthouse/governance/")
    );
    assert!(fx.intent().is_none(), "rejected call must not write state");
    // error + ask -> hard_stop reason
    let resp =
        fx.review(json!({"classification": "conflict", "decision": "ask", "tasks": tasks_one()}));
    assert_ok_false(&resp);
    assert_eq!(resp["gate"], json!("hard_stop"));
    assert_eq!(
        resp["rejected_reason"],
        json!("error/conflict/overreach 类只能 stop")
    );
    // invalid classification
    let resp =
        fx.review(json!({"classification": "weird", "decision": "continue", "tasks": tasks_one()}));
    assert_ok_false(&resp);
    assert_eq!(resp["gate"], json!("ask"));
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("classification/decision 非法")
    );
    // ICG-1a: G-IRREV + continue
    let resp = fx.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-IRREV", "detail": "删除"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert_eq!(resp["gate"], json!("ask"));
    assert_eq!(
        resp["rejected_reason"],
        json!("不可逆/冲突/越权缺口不得 continue")
    );
    // ICG-1b: G-PERM + continue (three-code 1a rejects regardless of scope/mode; bare scope removed)
    let resp = fx.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-PERM", "detail": "越权"}],
        "assumptions": [{"id": "A1", "text": "t", "basis": "b", "impact_if_wrong": "i"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert_eq!(
        resp["rejected_reason"],
        json!("不可逆/冲突/越权缺口不得 continue")
    );
    assert!(fx.intent().is_none(), "scope must not persist on rejection");
    // rule 3: material_gap with empty gaps
    let resp = fx.review(json!({"classification": "material_gap", "decision": "ask", "gaps": [], "tasks": tasks_one()}));
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("material_gap") && reason.contains("G-"),
        "{reason}"
    );
    // rule 3: invalid code
    let resp = fx.review(json!({
        "classification": "material_gap",
        "decision": "ask",
        "gaps": [{"code": "G-NOPE"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert!(resp["rejected_reason"].as_str().unwrap().contains("G-"));
    // rule 4: complete with gaps
    let resp = fx.review(json!({
        "classification": "complete",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("complete") && reason.contains("gaps"),
        "{reason}"
    );
    // field type error: gaps must be an array
    let resp = fx.review(json!({
        "classification": "complete",
        "decision": "continue",
        "gaps": "not-an-array",
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("gaps 必须是数组")
    );
    // ICG-2: orphan constraint C2
    let resp = fx.review(json!({
        "classification": "complete",
        "decision": "continue",
        "explicit_constraints": [{"id": "C1", "text": "a"}, {"id": "C2", "text": "b"}],
        "preserved_verbatim": [{"constraint_id": "C1", "verbatim": "a"}, {"constraint_id": "C2", "verbatim": "b"}],
        "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": ["C1"]}],
    }));
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("C2 未被") && reason.contains("引用"),
        "{reason}"
    );
    // rule 6: empty acceptance
    let resp = fx.review(json!({
        "classification": "complete",
        "decision": "continue",
        "tasks": [{"id": "T9", "text": "t", "acceptance": [], "constraints": []}],
    }));
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("T9") && reason.contains("acceptance"),
        "{reason}"
    );
    // ICG-3: assumption missing impact_if_wrong
    let resp = fx.review(json!({
        "classification": "complete",
        "decision": "continue",
        "assumptions": [{"id": "A1", "text": "t", "basis": "b"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("assumptions")
            && reason.contains("basis")
            && reason.contains("impact_if_wrong"),
        "{reason}"
    );
    // ICG-7: complete + continue + constraints without preserved verbatim
    let resp = fx.review(json!({
        "classification": "complete",
        "decision": "continue",
        "explicit_constraints": [{"id": "C1", "text": "a"}],
        "preserved_verbatim": [],
        "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": ["C1"]}],
    }));
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("继续执行必须给出逐字保留片段")
    );
    // ICG-8: preserved pointing at nonexistent constraint
    let resp = fx.review(json!({
        "classification": "complete",
        "decision": "continue",
        "explicit_constraints": [{"id": "C1", "text": "a"}],
        "preserved_verbatim": [{"constraint_id": "C9", "verbatim": "a"}],
        "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": ["C1"]}],
    }));
    assert_ok_false(&resp);
    assert!(resp["rejected_reason"].as_str().unwrap().contains("C9"));
    // ICG-12: complete + ask rejected; same continue allowed
    let resp =
        fx.review(json!({"classification": "complete", "decision": "ask", "tasks": tasks_one()}));
    assert_ok_false(&resp);
    assert_eq!(
        resp["rejected_reason"],
        json!("无缺口时 ask 无意义；complete 只能是 continue 或 stop")
    );
    assert!(fx.intent().is_none());
    // stop is allowed for complete/material_gap and writes hard_stop
    let resp =
        fx.review(json!({"classification": "complete", "decision": "stop", "tasks": tasks_one()}));
    assert_eq!(resp["ok"], json!(true));
    assert_eq!(resp["gate"], json!("hard_stop"));
    let resp = fx.review(complete_continue());
    assert_eq!(resp["ok"], json!(true));
    assert_eq!(resp["gate"], json!("complete"));
}

#[test]
fn icg_budget_flow_icg4_4b_5() {
    let fx = Fx::new("icg-budget", json!({}));
    // ICG-4b: ask mode + material_gap + G-TARGET + continue -> reject, must_ask_before
    let cont = json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET", "detail": "目标不明"}],
        "tasks": tasks_one(),
    });
    let resp = fx.review(cont.clone());
    assert_ok_false(&resp);
    assert_eq!(resp["gate"], json!("ask"));
    assert_eq!(resp["must_ask_before"], json!(["G-TARGET"]));
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("必须先问一次")
    );
    assert_eq!(resp["asks_remaining"], json!({"G-TARGET": 3}));
    assert!(fx.intent().is_none());

    // same input decision=ask -> ok true and remaining -1
    // (caller-provided budget fields are ignored: the initial value only comes from config)
    let ask = json!({
        "classification": "material_gap",
        "decision": "ask",
        "gaps": [{"code": "G-TARGET", "detail": "目标不明"}],
        "tasks": tasks_one(),
        "intent_gate_ask_budget": 1,
        "budget": 99,
    });
    let resp = fx.review(ask.clone());
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("ask"));
    assert_eq!(resp["asks_remaining"], json!({"G-TARGET": 2}));
    assert_eq!(
        fx.intent().unwrap()["asks_remaining"],
        json!({"G-TARGET": 2})
    );

    // second and third ask exhaust the budget
    let resp = fx.review(ask.clone());
    assert_eq!(resp["asks_remaining"], json!({"G-TARGET": 1}));
    let resp = fx.review(ask.clone());
    assert_eq!(resp["asks_remaining"], json!({"G-TARGET": 0}));

    // ICG-4: budget exhausted ask -> rejected, reason says only stop / ask user explicitly
    let resp = fx.review(ask.clone());
    assert_ok_false(&resp);
    assert_eq!(resp["gate"], json!("ask"));
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("该缺口已问满 3 次") && reason.contains("只剩 stop"),
        "{reason}"
    );
    assert_eq!(resp["asks_remaining"], json!({"G-TARGET": 0}));
    assert_eq!(
        fx.intent().unwrap()["asks_remaining"],
        json!({"G-TARGET": 0})
    );

    // ask mode continue at 0 -> rejected budget reason, no must_ask_before
    let resp = fx.review(cont.clone());
    assert_ok_false(&resp);
    assert_eq!(resp["must_ask_before"], json!([]));
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("该缺口已问满 3 次") && reason.contains("只剩 stop"),
        "{reason}"
    );

    // ICG-5: 4th ask with code switched to G-SCOPE -> allowed and counted per code
    let scope_ask = json!({
        "classification": "material_gap",
        "decision": "ask",
        "gaps": [{"code": "G-SCOPE", "detail": "范围不明"}],
        "tasks": tasks_one(),
    });
    let resp = fx.review(scope_ask);
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["asks_remaining"], json!({"G-SCOPE": 2, "G-TARGET": 0}));
    // budget never negative
    let state_asks = fx.intent().unwrap()["asks_remaining"].clone();
    assert_eq!(state_asks["G-TARGET"], json!(0));
}

#[test]
fn icg_self_fill_flow_icg6_6b() {
    let fx = Fx::new("icg-self", json!({}));
    // Legal mode_action + verified quote + main caller proof switches session to self_fill;
    // the switch takes effect for subsequent reviews (not retroactively on the switching review).
    let sw = fx.review_with_mode("self_fill", Some("session"), "本会话不暂停，按补全版直接做");
    assert_eq!(sw["ok"], json!(true), "{sw}");
    assert_eq!(fx.intent().unwrap()["mode"], json!("self_fill"));
    let resp = fx.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET", "detail": "目标不明"}],
        "assumptions": [{"id": "A1", "text": "t", "basis": "默认选 A", "impact_if_wrong": "返工"}],
        "tasks": tasks_one(),
    }));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("self_fill_continue"));
    let intent = fx.intent().unwrap();
    assert_eq!(intent["mode"], json!("self_fill"));
    assert_intent_whitelist(&intent);

    // ICG-6b: self_fill + material_gap + continue + empty assumptions -> 7b rejection
    let resp = fx.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET"}],
        "assumptions": [],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert_eq!(
        resp["rejected_reason"],
        json!("self_fill 继续必须列出假设：assumptions[] 为空或字段不全")
    );

    // ICG-6: exhaust G-TARGET budget under self_fill mode (asks still consume)
    for expected in [2, 1, 0] {
        let resp = fx.review(json!({
            "classification": "material_gap",
            "decision": "ask",
            "gaps": [{"code": "G-TARGET"}],
            "tasks": tasks_one(),
        }));
        assert_eq!(resp["ok"], json!(true), "{resp}");
        assert_eq!(resp["asks_remaining"]["G-TARGET"], json!(expected));
    }
    // budget exhausted + continue + self_fill + complete assumptions -> allowed
    let resp = fx.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET"}],
        "assumptions": [{"id": "A1", "text": "t", "basis": "b", "impact_if_wrong": "i"}],
        "tasks": tasks_one(),
    }));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("self_fill_continue"));
    // same input with missing impact_if_wrong -> rejected (7a field completeness)
    let resp = fx.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET"}],
        "assumptions": [{"id": "A1", "text": "t", "basis": "b"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("assumptions") && reason.contains("impact_if_wrong"),
        "{reason}"
    );
}

#[test]
fn icg_multi_code_icg13_14_15_16() {
    // ICG-14 ask mode: both codes consume
    let fx = Fx::new("icg14", json!({}));
    let two_ask = json!({
        "classification": "material_gap",
        "decision": "ask",
        "gaps": [{"code": "G-TARGET"}, {"code": "G-SCOPE"}],
        "tasks": tasks_one(),
    });
    let resp = fx.review(two_ask.clone());
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["asks_remaining"], json!({"G-SCOPE": 2, "G-TARGET": 2}));
    // self_fill same input also allowed and consumes
    let fx_sf = Fx::new("icg14sf", json!({"intent_gate": "self_fill"}));
    let resp = fx_sf.review(two_ask);
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["asks_remaining"], json!({"G-SCOPE": 2, "G-TARGET": 2}));

    // ICG-13 mixed budget: G-TARGET exhausted to 0, G-SCOPE fresh 3
    let fx13 = Fx::new("icg13", json!({}));
    for _ in 0..3 {
        let resp = fx13.review(json!({
            "classification": "material_gap",
            "decision": "ask",
            "gaps": [{"code": "G-TARGET"}],
            "tasks": tasks_one(),
        }));
        assert_eq!(resp["ok"], json!(true));
    }
    let before = fx13.intent().unwrap()["asks_remaining"].clone();
    assert_eq!(before, json!({"G-TARGET": 0}));
    let resp = fx13.review(json!({
        "classification": "material_gap",
        "decision": "ask",
        "gaps": [{"code": "G-TARGET"}, {"code": "G-SCOPE"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("G-TARGET")
    );
    assert_eq!(resp["asks_remaining"], json!({"G-SCOPE": 3, "G-TARGET": 0}));
    // rejected ask must not persist or consume anything
    assert_eq!(
        fx13.intent().unwrap()["asks_remaining"],
        json!({"G-TARGET": 0})
    );

    // ICG-15 ask mode multi-code continue -> must_ask_before all codes in gap order
    let resp = fx13.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET"}, {"code": "G-SCOPE"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert_eq!(resp["must_ask_before"], json!(["G-TARGET", "G-SCOPE"]));
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("ask 模式") && reason.contains("must_ask_before"),
        "{reason}"
    );
    // same input self_fill: assumptions complete -> allowed; empty -> rejected
    fx13.seed_session_mode("self_fill");
    let resp = fx13.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET"}, {"code": "G-SCOPE"}],
        "assumptions": [{"id": "A1", "text": "t", "basis": "b", "impact_if_wrong": "i"}],
        "tasks": tasks_one(),
    }));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("self_fill_continue"));
    assert_eq!(fx13.intent().unwrap()["mode"], json!("self_fill"));
    let resp = fx13.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET"}, {"code": "G-SCOPE"}],
        "assumptions": [],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("self_fill 继续必须列出假设")
    );

    // ICG-16 three-code + normal code member rule
    let fx16 = Fx::new("icg16", json!({}));
    let resp = fx16.review(json!({
        "classification": "material_gap",
        "decision": "ask",
        "gaps": [{"code": "G-IRREV"}, {"code": "G-TARGET"}],
        "tasks": tasks_one(),
    }));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["asks_remaining"], json!({"G-TARGET": 2}));
    assert!(
        !resp["asks_remaining"]
            .as_object()
            .unwrap()
            .contains_key("G-IRREV")
    );
    // continue -> rule 1a gate ask
    let resp = fx16.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-IRREV"}],
        "assumptions": [{"id": "A1", "text": "t", "basis": "b", "impact_if_wrong": "i"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert_eq!(resp["gate"], json!("ask"));
    assert_eq!(
        resp["rejected_reason"],
        json!("不可逆/冲突/越权缺口不得 continue")
    );
    // normal code at 0 -> whole batch rejected, no consumption
    let fx16b = Fx::new("icg16b", json!({}));
    for _ in 0..3 {
        fx16b.review(json!({
            "classification": "material_gap",
            "decision": "ask",
            "gaps": [{"code": "G-TARGET"}],
            "tasks": tasks_one(),
        }));
    }
    let before = fx16b.intent().unwrap()["asks_remaining"].clone();
    let resp = fx16b.review(json!({
        "classification": "material_gap",
        "decision": "ask",
        "gaps": [{"code": "G-IRREV"}, {"code": "G-TARGET"}],
        "tasks": tasks_one(),
    }));
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("G-TARGET")
    );
    assert_eq!(fx16b.intent().unwrap()["asks_remaining"], before);
}

#[test]
fn icg_off_short_circuit_and_scope_persistence() {
    // off: no rules, no state change, audit still written, scope ignored
    let fx = Fx::new("icg-off", json!({"intent_gate": "off", "threshold": 25}));
    let resp = fx.review(json!({
        "classification": "error",
        "decision": "continue",
        "scope": "session",
        "tasks": tasks_one(),
    }));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("off"));
    assert_eq!(resp["rejected_reason"], Value::Null);
    assert_eq!(resp["asks_remaining"], json!({}));
    assert_eq!(resp["must_ask_before"], json!([]));
    assert!(
        resp["audit_file"]
            .as_str()
            .unwrap()
            .starts_with(".lighthouse/governance/")
    );
    assert!(fx.intent().is_none(), "off must not write intent state");
    assert_ne!(
        fx.intent()
            .and_then(|i| i.get("mode").cloned())
            .unwrap_or(Value::Null),
        json!("self_fill"),
        "off bare scope must not write intent.mode=self_fill"
    );
    // off with existing intent: existing asks_remaining is echoed, existing state untouched
    let paths = fx.paths.clone();
    let sid = fx.sid.clone();
    let seeded = json!({"gate": "hard_stop", "asks_remaining": {"G-TARGET": 1}, "updated_at": 1});
    lh_core::update_state(
        &paths,
        &lh_core::UpdateOptions {
            timeout_ms: Some(3000),
            required: true,
        },
        |state| {
            if let Some(sess) = state.sessions.get_mut(&sid) {
                sess.set_extra("intent", seeded.clone());
            }
        },
    )
    .unwrap();
    let resp = fx.review(json!({
        "classification": "garbage",
        "decision": "garbage",
        "scope": "global",
        "gaps": [{"code": "G-TARGET"}],
    }));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("off"));
    assert_eq!(resp["asks_remaining"], json!({"G-TARGET": 1}));
    assert_eq!(fx.intent(), Some(seeded.as_object().unwrap().clone()));
    let cfg = fx.read_config();
    assert_eq!(cfg["intent_gate"], json!("off"));
    assert_eq!(cfg["threshold"], json!(25));

    // mode_action + scope=global writes config intent_gate=self_fill preserving other keys
    let fx = Fx::new("icg-global", json!({"threshold": 25}));
    let resp = fx.review_with_mode("self_fill", Some("global"), "用户明确说全局都不暂停");
    assert_eq!(resp["ok"], json!(true), "{resp}");
    let cfg = fx.read_config();
    assert_eq!(cfg["intent_gate"], json!("self_fill"));
    assert_eq!(cfg["threshold"], json!(25));
    assert_eq!(cfg["launch"], json!("none"));
    assert_eq!(
        fx.intent().unwrap()["mode"],
        json!("self_fill"),
        "global mode_action also writes session intent.mode to prevent stale session shadowing"
    );
    // now config is self_fill: material_gap continue with assumptions passes without scope
    let resp = fx.review(json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET"}],
        "assumptions": [{"id": "A1", "text": "t", "basis": "b", "impact_if_wrong": "i"}],
        "tasks": tasks_one(),
    }));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("self_fill_continue"));

    // Bidirectional restore: mode_action="ask" + scope="global" restores global ask and session ask.
    let back_g = fx.review_with_mode("ask", Some("global"), "用户明确说全局恢复先问我");
    assert_eq!(back_g["ok"], json!(true), "{back_g}");
    assert_eq!(fx.read_config()["intent_gate"], json!("ask"));
    assert_eq!(fx.intent().unwrap()["mode"], json!("ask"));

    // mode_action + scope=session writes intent.mode=self_fill without touching config
    let fx2 = Fx::new("icg-session", json!({}));
    let resp = fx2.review_with_mode("self_fill", Some("session"), "本会话别问");
    assert_eq!(resp["ok"], json!(true));
    assert_eq!(fx2.intent().unwrap()["mode"], json!("self_fill"));
    let cfg2 = fx2.read_config();
    assert_eq!(
        cfg2.get("intent_gate"),
        None,
        "session scope does not touch config"
    );
    let back_s = fx2.review_with_mode("ask", Some("session"), "本会话恢复询问");
    assert_eq!(back_s["ok"], json!(true));
    assert_eq!(fx2.intent().unwrap()["mode"], json!("ask"));
}

#[test]
fn icg_mode_action_uses_config_scope_default_when_scope_omitted() {
    let fx = Fx::new(
        "icg-scope-default-global",
        json!({"intent_gate": "ask", "intent_gate_scope_default": "global", "keep_me": 7}),
    );
    let args = fx.mode_call_args(
        &fx.sid,
        "self_fill",
        None,
        "省略 scope 按默认写全局",
        "record_intent_review",
    );
    let resp = fx.review(args);
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(fx.read_config()["intent_gate"], json!("self_fill"));
    assert_eq!(fx.read_config()["keep_me"], json!(7));
    assert_eq!(fx.intent().unwrap()["mode"], json!("self_fill"));

    // Switching back to ask without scope also writes global ask (default scope from config).
    let back = fx.review_with_mode("ask", None, "省略 scope 默认恢复全局 ask");
    assert_eq!(back["ok"], json!(true), "{back}");
    assert_eq!(fx.read_config()["intent_gate"], json!("ask"));
    assert_eq!(fx.intent().unwrap()["mode"], json!("ask"));
}

#[test]
fn icg_audit_write_failure_returns_not_ok_and_session_errors() {
    let fx = Fx::new("icg-auditfail", json!({}));
    // make .lighthouse/governance a file so directory creation fails
    std::fs::write(fx.project.join(".lighthouse").join("governance"), "blocker").unwrap();
    let resp = fx.review(complete_continue());
    assert_ok_false(&resp);
    assert_eq!(resp["audit_file"], Value::Null);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("审计写入失败")
    );
    assert!(fx.intent().is_none(), "audit failure must not change state");

    // missing session_id / unknown session -> ordinary tool errors (Err)
    let fx2 = Fx::new("icg-errors", json!({}));
    let err = fx2
        .raw_call(
            "record_intent_review",
            json!({"classification": "complete", "decision": "continue"}),
        )
        .unwrap_err();
    assert!(err.contains("必须传 session_id"), "{err}");
    let err = fx2
        .raw_call(
            "record_intent_review",
            json!({"session_id": "session_missing", "classification": "complete", "decision": "continue"}),
        )
        .unwrap_err();
    assert!(err.contains("不在助手状态里"), "{err}");
}

#[test]
fn icg_global_scope_lock_timeout_keeps_config_and_state() {
    let fx = Fx::new(
        "icg-global-locktimeout",
        json!({"threshold": 25, "state_lock_timeout_ms": 50}),
    );
    let cfg_before = std::fs::read(fx.paths.config_file.clone()).unwrap();
    let state_before = std::fs::read(fx.paths.state_file.clone()).unwrap();
    let args_timeout = fx.mode_call_args(
        &fx.sid,
        "self_fill",
        Some("global"),
        "用户明确批准全局 self_fill",
        "record_intent_review",
    );
    let owner = lh_core::acquire_state_lock(&fx.paths, 1000)
        .expect("acquire lock")
        .expect("lock available");
    let resp = fx.try_call("record_intent_review", args_timeout);
    lh_core::release_state_lock(&fx.paths, &owner);
    let err = resp.expect_err("lock timeout must fail the call");
    assert!(err.contains("状态文件锁超时"), "{err}");
    assert_eq!(
        std::fs::read(fx.paths.config_file.clone()).unwrap(),
        cfg_before,
        "config must stay untouched on lock timeout"
    );
    let cfg = fx.read_config();
    assert!(
        cfg.get("intent_gate").is_none(),
        "intent_gate must not be written before the lock: {cfg}"
    );
    assert_eq!(cfg["threshold"], json!(25));
    assert_eq!(
        std::fs::read(fx.paths.state_file.clone()).unwrap(),
        state_before,
        "state must stay untouched on lock timeout"
    );
    assert!(fx.intent().is_none());

    // Once the lock is free the same global mode_action call succeeds end to end.
    let args_after = fx.mode_call_args(
        &fx.sid,
        "self_fill",
        Some("global"),
        "用户明确批准全局 self_fill",
        "record_intent_review",
    );
    let resp = fx.review(args_after);
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(fx.read_config()["intent_gate"], json!("self_fill"));
    assert_eq!(fx.read_config()["threshold"], json!(25));
}

#[test]
fn icg_global_scope_success_writes_config_state_and_audit() {
    let fx = Fx::new(
        "icg-global-success",
        json!({
            "threshold": 25,
            "intent_gate": "ask",
            "intent_gate_ask_budget": 2,
            "custom_key": "keep"
        }),
    );
    let args = fx.mode_call_args(
        &fx.sid,
        "self_fill",
        Some("global"),
        "用户授权全局切 self_fill",
        "record_intent_review",
    );
    let resp = fx.review(args);
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["gate"], json!("complete"));
    let cfg = fx.read_config();
    assert_eq!(cfg["intent_gate"], json!("self_fill"));
    assert_eq!(cfg["threshold"], json!(25));
    assert_eq!(cfg["intent_gate_ask_budget"], json!(2));
    assert_eq!(cfg["custom_key"], json!("keep"));
    assert_eq!(cfg["launch"], json!("none"));
    let intent = fx.intent().expect("intent state written");
    assert_intent_whitelist(&intent);
    assert_eq!(intent["gate"], json!("complete"));
    assert_eq!(intent["stop_blocked_once"], json!(false));
    assert_eq!(intent["asks_remaining"], json!({}));
    assert_eq!(
        intent["mode"],
        json!("self_fill"),
        "global mode_action also writes session intent.mode to target value"
    );
    let audit_file = intent["audit_file"].as_str().unwrap().to_string();
    assert!(
        audit_file.starts_with(".lighthouse/governance/"),
        "{audit_file}"
    );
    assert_eq!(resp["audit_file"], json!(audit_file));
    let audit = fx.read_audit(&audit_file);
    assert_eq!(audit["tool"], json!("record_intent_review"));
    assert_eq!(audit["input"]["scope"], json!("global"));
    assert_eq!(audit["input"]["mode_action"], json!("self_fill"));
    assert_eq!(audit["result"]["ok"], json!(true));
    assert_eq!(audit["result"]["gate"], json!("complete"));
    assert_eq!(audit["result"]["apply_mode"], json!("self_fill"));
    assert_eq!(audit["result"]["apply_scope"], json!("global"));
    assert_eq!(audit["result"]["mode_action"], json!("self_fill"));
    assert_eq!(fx.audit_files().len(), 1);
}

#[cfg(windows)]
#[test]
#[allow(clippy::permissions_set_readonly_false)]
fn icg_global_scope_config_write_failure_keeps_state_unchanged() {
    let fx = Fx::new("icg-global-cfgfail", json!({"threshold": 25}));
    let state_before = std::fs::read(fx.paths.state_file.clone()).unwrap();
    let cfg_before = std::fs::read(fx.paths.config_file.clone()).unwrap();
    let mut perms = std::fs::metadata(&fx.paths.config_file)
        .unwrap()
        .permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&fx.paths.config_file, perms).unwrap();
    let args = fx.mode_call_args(
        &fx.sid,
        "self_fill",
        Some("global"),
        "用户授权全局切 self_fill",
        "record_intent_review",
    );
    let resp = fx.review(args);
    let mut perms = std::fs::metadata(&fx.paths.config_file)
        .unwrap()
        .permissions();
    perms.set_readonly(false);
    std::fs::set_permissions(&fx.paths.config_file, perms).unwrap();
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("配置写入失败"),
        "{resp}"
    );
    assert!(
        fx.intent().is_none(),
        "config write failure must not change state"
    );
    assert_eq!(
        std::fs::read(fx.paths.state_file.clone()).unwrap(),
        state_before
    );
    assert_eq!(
        std::fs::read(fx.paths.config_file.clone()).unwrap(),
        cfg_before
    );
    assert_eq!(fx.read_config()["intent_gate"], Value::Null);
}

#[cfg(windows)]
#[test]
#[allow(clippy::permissions_set_readonly_false)]
fn icg_global_scope_save_state_failure_rolls_back_config() {
    let fx = Fx::new("icg-global-savefail", json!({"threshold": 25}));
    let cfg_before = std::fs::read(fx.paths.config_file.clone()).unwrap();
    let state_before = std::fs::read(fx.paths.state_file.clone()).unwrap();
    let mut perms = std::fs::metadata(&fx.paths.state_file)
        .unwrap()
        .permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&fx.paths.state_file, perms).unwrap();
    let args = fx.mode_call_args(
        &fx.sid,
        "self_fill",
        Some("global"),
        "用户授权全局切 self_fill",
        "record_intent_review",
    );
    let resp = fx.try_call("record_intent_review", args);
    let mut perms = std::fs::metadata(&fx.paths.state_file)
        .unwrap()
        .permissions();
    perms.set_readonly(false);
    std::fs::set_permissions(&fx.paths.state_file, perms).unwrap();
    let err = resp.expect_err("save_state failure must fail the call");
    assert!(
        !err.is_empty(),
        "save_state failure must surface as an error"
    );
    let cfg = fx.read_config();
    assert!(
        cfg.get("intent_gate").is_none(),
        "config must be rolled back when save_state fails: {cfg}"
    );
    assert_eq!(
        std::fs::read(fx.paths.config_file.clone()).unwrap(),
        cfg_before,
        "config bytes restored from the pre-call snapshot"
    );
    assert_eq!(
        std::fs::read(fx.paths.state_file.clone()).unwrap(),
        state_before,
        "state must stay untouched when save_state fails"
    );
    assert!(fx.intent().is_none());
}

#[test]
fn icg_concurrent_asks_do_not_double_consume() {
    let fx = Fx::new("icg-race", json!({"intent_gate_ask_budget": 1}));
    let paths = fx.paths.clone();
    let sid = fx.sid.clone();
    let results: Vec<bool> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let paths = paths.clone();
                let sid = sid.clone();
                scope.spawn(move || {
                    let args = json!({
                        "session_id": sid,
                        "classification": "material_gap",
                        "decision": "ask",
                        "gaps": [{"code": "G-TARGET"}],
                        "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": []}],
                    });
                    let name = Value::String("record_intent_review".into());
                    match lh_core::tools::dispatch_tool(&paths, Some(&name), &args) {
                        Ok(v) => v["ok"] == json!(true),
                        Err(_) => false,
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    let ok_count = results.iter().filter(|ok| **ok).count();
    assert_eq!(
        ok_count, 1,
        "only one concurrent ask may consume the single budget: {results:?}"
    );
    let intent = fx.intent().unwrap();
    assert_eq!(intent["asks_remaining"]["G-TARGET"], json!(0));
}

// ================================================================ declare_write_scope

fn never_cfg() -> Value {
    json!({"autonomy": {"vcs_requirement": "never_check"}})
}

#[test]
fn declare_validation_limits_and_task_boundary() {
    // WS-1 path rejections and WS-8 limits relaxation
    let fx = Fx::new("decl-1", never_cfg());
    for (paths, token) in [
        (json!(["../etc"]), ".."),
        (json!(["\\\\srv\\share"]), "UNC"),
        (json!(["c:x"]), "绝对路径"),
    ] {
        let resp = fx.call("declare_write_scope", json!({"paths": paths}));
        assert_ok_false(&resp);
        let reason = resp["rejected_reason"].as_str().unwrap();
        assert!(reason.contains("路径不合法"), "{reason}");
        assert!(reason.contains(token), "token={token} reason={reason}");
    }
    // 安全意图未减弱：项目外绝对路径在无 user_quote 或伪造 user_quote 时仍一律拒绝纳入写集
    for paths in [json!(["/abs/x"]), json!(["C:/tmp/x"])] {
        for quote in [Value::Null, json!("编造的非用户授权原话")] {
            let resp = fx.call(
                "declare_write_scope",
                json!({"paths": paths, "user_quote": quote}),
            );
            assert_ok_false(&resp);
            let reason = resp["rejected_reason"].as_str().unwrap();
            assert!(reason.contains("项目外路径须老板明确授权"), "{reason}");
        }
    }
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": [".lighthouse/backup/"]}),
    );
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("备份目录不得出现在 paths")
    );
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "limits": {"task_total_files": 9999}}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(reason.contains("limits 只能收紧，不得放宽"), "{reason}");
    assert!(
        reason.contains("task_total_files") && reason.contains("9999") && reason.contains("40"),
        "{reason}"
    );
    // limits field invalid
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "limits": {"max_files": -1}}),
    );
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("limits 字段非法")
    );

    // first declaration: caller task_id rejected
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "task_id": "task_fake"}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("task_id") && reason.contains("首次"),
        "{reason}"
    );

    // successful first declaration issues task_id (task_<32hex>) and ws_ scope
    let resp = fx.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    let task_id = resp["task_id"].as_str().unwrap().to_string();
    assert!(task_id.starts_with("task_"), "{task_id}");
    assert_eq!(task_id.len(), 5 + 32, "{task_id}");
    assert!(task_id[5..].chars().all(|c| c.is_ascii_hexdigit()));
    let scope_id = resp["scope_id"].as_str().unwrap().to_string();
    assert!(scope_id.starts_with("ws_"));
    assert_eq!(resp["paths"], json!(["src/"]));
    assert_eq!(resp["violations"], json!([]));
    assert_eq!(
        resp["effective_limits"],
        json!({
            "max_files": 12, "max_loc": 400, "task_total_files": 40,
            "task_total_loc": 1200, "max_scope_extensions": 3
        })
    );
    assert_eq!(
        resp["budget_used"],
        json!({
            "files": 0, "loc": 0, "extensions": 0,
            "task_total_files": 0, "task_total_loc": 0, "declared_file_entries": 0
        })
    );
    assert_eq!(resp["vcs_state"], json!("unavailable"));
    assert_eq!(resp["backup_path"], Value::Null);

    // reuse task_id by omitting it; declared_file_entries unions concrete files
    let resp2 = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/a.rs", "src/b.rs"]}),
    );
    assert_eq!(resp2["ok"], json!(true), "{resp2}");
    assert_eq!(resp2["task_id"], json!(task_id));
    assert_ne!(resp2["scope_id"], json!(scope_id));
    assert_eq!(resp2["budget_used"]["declared_file_entries"], json!(2));
    // re-declare overlapping paths: union dedup count stays
    let resp3 = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/a.rs", "src/c.rs"]}),
    );
    assert_eq!(resp3["ok"], json!(true), "{resp3}");
    assert_eq!(resp3["budget_used"]["declared_file_entries"], json!(3));

    // WS-9: different task_id without approval -> rejected
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "task_id": "task_other"}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("task_id") && reason.contains("不符"),
        "{reason}"
    );
    assert!(
        reason.contains("new_task_approved_by_user") && reason.contains("user_quote"),
        "{reason}"
    );
    // approved without quote -> rejected
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "new_task_approved_by_user": true}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("new_task_approved_by_user") && reason.contains("user_quote"),
        "{reason}"
    );
    // approved + verified real user quote -> new task issued, counters reset, quote in ledger
    fx.seed_user_prompt(&fx.sid, "用户批准开新任务");
    let resp = fx.call(
        "declare_write_scope",
        json!({
            "paths": ["src/"],
            "new_task_approved_by_user": true,
            "user_quote": "用户批准开新任务",
        }),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_ne!(resp["task_id"], json!(task_id));
    assert_eq!(resp["budget_used"]["declared_file_entries"], json!(0));
    assert_eq!(resp["budget_used"]["extensions"], json!(0));
    let scope = fx.scope().unwrap();
    let ledger = scope["ledger"].as_array().unwrap();
    let last_entry = ledger.last().unwrap();
    assert_eq!(last_entry["user_quote"], json!("用户批准开新任务"));
    assert_eq!(last_entry["kind"], json!("new_task"));

    // limits tighten combination and subsequent-only-tighten rule
    let fx2 = Fx::new("decl-limits", never_cfg());
    let resp = fx2.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "limits": {"max_files": 5, "task_total_files": 20}}),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["effective_limits"]["max_files"], json!(5));
    assert_eq!(resp["effective_limits"]["max_loc"], json!(400));
    assert_eq!(resp["effective_limits"]["task_total_files"], json!(20));
    let resp = fx2.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "limits": {"max_files": 6}}),
    );
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("limits 只能收紧，不得放宽")
    );
    let resp = fx2.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "limits": {"max_files": 4}}),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["effective_limits"]["max_files"], json!(4));

    // empty paths allowed
    let resp = fx2.call("declare_write_scope", json!({"paths": []}));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["paths"], json!([]));
}

#[test]
fn declare_extend_rules_ws2_ws5_ws6_ws10() {
    let fx = Fx::new("decl-ext", never_cfg());
    let first = fx.call("declare_write_scope", json!({"paths": ["src/bar.rs"]}));
    assert_eq!(first["ok"], json!(true), "{first}");
    let s1 = first["scope_id"].as_str().unwrap().to_string();
    let task_id = first["task_id"].as_str().unwrap().to_string();

    // WS-2: extend without reason rejected
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/baz.rs"], "extend_of": s1}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("reason")
            && reason.contains("declare_write_scope")
            && !reason.contains("extend_write_scope"),
        "{reason}"
    );

    // extend with reason within parent directory of src/bar.rs allowed
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/baz.rs"], "extend_of": s1, "reason": "补充调用点"}),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["task_id"], json!(task_id));
    assert_eq!(resp["paths"], json!(["src/bar.rs", "src/baz.rs"]));
    assert_eq!(resp["budget_used"]["extensions"], json!(1));
    assert_eq!(resp["budget_used"]["declared_file_entries"], json!(2));
    let s2 = resp["scope_id"].as_str().unwrap().to_string();

    // WS-5/WS-10: outside parent directory rejected
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["other/x.rs"], "extend_of": s2, "reason": "越界"}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("追加路径越出已有声明边界") && reason.contains("C 级"),
        "{reason}"
    );
    // rule 8: appending an ancestor directory rejected
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "extend_of": s2, "reason": "扩目录"}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("越出已有声明边界") && reason.contains("宽于已有声明"),
        "{reason}"
    );
    // extend_of nonexistent rejected
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/baz.rs"], "extend_of": "ws_missing", "reason": "x"}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("extend_of") && reason.contains("不存在"),
        "{reason}"
    );

    // directory declaration keeps itself (does not rise to parent)
    let fx2 = Fx::new("decl-ext-dir", never_cfg());
    let first = fx2.call("declare_write_scope", json!({"paths": ["src/foo/"]}));
    assert_eq!(first["ok"], json!(true), "{first}");
    let s1 = first["scope_id"].as_str().unwrap().to_string();
    let resp = fx2.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "extend_of": s1, "reason": "扩到上级"}),
    );
    assert_ok_false(&resp);
    let resp = fx2.call(
        "declare_write_scope",
        json!({"paths": ["src/foo/x.rs"], "extend_of": s1, "reason": "同目录补充"}),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["paths"], json!(["src/foo/", "src/foo/x.rs"]));

    // WS-6: 4th extend rejected (max 3)
    let fx3 = Fx::new("decl-ext-count", never_cfg());
    let first = fx3.call("declare_write_scope", json!({"paths": ["src/bar.rs"]}));
    let mut scope_id = first["scope_id"].as_str().unwrap().to_string();
    for i in 1..=3 {
        let resp = fx3.call(
            "declare_write_scope",
            json!({
                "paths": [format!("src/x{i}.rs")],
                "extend_of": scope_id,
                "reason": format!("补充 {i}"),
            }),
        );
        assert_eq!(resp["ok"], json!(true), "extend {i}: {resp}");
        assert_eq!(resp["budget_used"]["extensions"], json!(i));
        scope_id = resp["scope_id"].as_str().unwrap().to_string();
    }
    let resp = fx3.call(
        "declare_write_scope",
        json!({"paths": ["src/x4.rs"], "extend_of": scope_id, "reason": "第4次"}),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("扩展次数已达上限") && reason.contains("C 级"),
        "{reason}"
    );
    assert_eq!(fx3.scope().unwrap()["budget_used"]["extensions"], json!(3));
}

#[test]
fn declare_declared_entries_ws4b() {
    let fx = Fx::new("decl-ws4b", never_cfg());
    let mut last_ok = Value::Null;
    for batch in 1..=3 {
        let files: Vec<String> = (1..=12).map(|i| format!("b{batch}/f{i}.rs")).collect();
        let resp = fx.call("declare_write_scope", json!({"paths": files}));
        assert_eq!(resp["ok"], json!(true), "batch {batch}: {resp}");
        assert_eq!(
            resp["budget_used"]["declared_file_entries"],
            json!(batch * 12)
        );
        last_ok = resp;
    }
    assert!(last_ok["task_id"].is_string());
    let files4: Vec<String> = (1..=12).map(|i| format!("b4/f{i}.rs")).collect();
    let resp = fx.call("declare_write_scope", json!({"paths": files4}));
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(reason.contains("累计声明"), "{reason}");
    assert!(reason.contains("task_total_files"), "{reason}");
    assert!(reason.contains("48") && reason.contains("40"), "{reason}");
    assert!(reason.contains("拆批不解除总量"), "{reason}");
    assert_eq!(
        fx.scope().unwrap()["budget_used"]["declared_file_entries"],
        json!(36)
    );
}

// ================================================================ begin_write_batch

fn setup_scope(tag: &str, cfg: Value, paths: Value) -> (Fx, String, String) {
    let fx = Fx::new(tag, cfg);
    let resp = fx.call("declare_write_scope", json!({"paths": paths}));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    let task_id = resp["task_id"].as_str().unwrap().to_string();
    let scope_id = resp["scope_id"].as_str().unwrap().to_string();
    (fx, task_id, scope_id)
}

fn files_with_prefix(prefix: &str, n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("{prefix}f{i}.rs")).collect()
}

#[test]
fn begin_write_batch_checks_ws3_ws4_ws9b_ws14() {
    let (fx, task_id, scope_id) = setup_scope("begin-1", never_cfg(), json!(["src/"]));

    // WS-9b: non-issued task_id / missing task_id / unknown scope_id
    let base = json!({
        "task_id": task_id,
        "scope_id": scope_id,
        "batch_index": 1,
        "estimated_files": 1,
        "estimated_loc": 10,
        "paths": ["src/a.rs"],
    });
    let mut wrong = base.clone();
    wrong["task_id"] = json!("task_fake");
    let resp = fx.call("begin_write_batch", wrong);
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("task_id")
    );
    let mut missing = base.clone();
    missing.as_object_mut().unwrap().remove("task_id");
    let resp = fx.call("begin_write_batch", missing);
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("task_id")
    );
    let mut bad_scope = base.clone();
    bad_scope["scope_id"] = json!("ws_nope");
    let resp = fx.call("begin_write_batch", bad_scope);
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("scope_id") && reason.contains("不存在"),
        "{reason}"
    );

    // WS-3: single batch 13 > max_files 12 rejected (not a violation)
    let mut big = base.clone();
    big["estimated_files"] = json!(13);
    big["paths"] = json!(files_with_prefix("src/", 13));
    let resp = fx.call("begin_write_batch", big);
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("estimated_files") && reason.contains("max_files"),
        "{reason}"
    );
    assert_eq!(resp["batch_id"], Value::Null);
    assert_eq!(resp["must_reduce_to"], Value::Null);
    let scope = fx.scope().unwrap();
    assert_eq!(scope["violations"], json!([]));
    assert_eq!(scope["next_batch_index"], json!(1));
    assert_eq!(scope["budget_used"]["task_total_files"], json!(0));

    // paths directory / out of scope / invalid
    let mut dir_item = base.clone();
    dir_item["paths"] = json!(["src/"]);
    let resp = fx.call("begin_write_batch", dir_item);
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("必须给到具体文件") && reason.contains("越界"),
        "{reason}"
    );
    let mut outside = base.clone();
    outside["paths"] = json!(["other/a.rs"]);
    let resp = fx.call("begin_write_batch", outside);
    assert_ok_false(&resp);
    assert!(resp["rejected_reason"].as_str().unwrap().contains("越界"));
    let mut invalid = base.clone();
    invalid["paths"] = json!(["../etc"]);
    let resp = fx.call("begin_write_batch", invalid);
    assert_ok_false(&resp);
    assert!(resp["rejected_reason"].as_str().unwrap().contains("越界"));
    // field invalid
    let mut negative = base.clone();
    negative["estimated_files"] = json!(-1);
    let resp = fx.call("begin_write_batch", negative);
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("estimated_files 字段非法")
    );
    let mut non_num = base.clone();
    non_num["estimated_loc"] = json!("x");
    let resp = fx.call("begin_write_batch", non_num);
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("estimated_loc 字段非法")
    );
    // batch_index skip
    let mut skip = base.clone();
    skip["batch_index"] = json!(2);
    let resp = fx.call("begin_write_batch", skip);
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("期望 1") && reason.contains("实际 2"),
        "{reason}"
    );

    // WS-4: 3 batches of 12 files / 300 loc succeed (36/900), 4th rejected with must_reduce_to
    let mut last_batch_id = String::new();
    for batch in 1..=3u64 {
        let mut args = base.clone();
        args["batch_index"] = json!(batch);
        args["estimated_files"] = json!(12);
        args["estimated_loc"] = json!(300);
        args["paths"] = json!(files_with_prefix(&format!("src/b{batch}_"), 12));
        let resp = fx.call("begin_write_batch", args);
        assert_eq!(resp["ok"], json!(true), "batch {batch}: {resp}");
        assert!(resp["batch_id"].as_str().unwrap().starts_with("batch_"));
        assert_eq!(
            resp["budget_before"]["task_total_files"],
            json!((batch - 1) * 12)
        );
        assert_eq!(
            resp["budget_before"]["task_total_loc"],
            json!((batch - 1) * 300)
        );
        assert_eq!(
            resp["budget_after_estimate"]["task_total_files"],
            json!(batch * 12)
        );
        assert_eq!(
            resp["budget_after_estimate"]["task_total_loc"],
            json!(batch * 300)
        );
        assert_eq!(resp["must_reduce_to"], Value::Null);
        assert_eq!(
            resp["enforcement"],
            json!("advisory"),
            "never_check downgrades"
        );
        last_batch_id = resp["batch_id"].as_str().unwrap().to_string();
    }
    let scope = fx.scope().unwrap();
    assert_eq!(scope["next_batch_index"], json!(4));
    assert_eq!(scope["budget_used"]["task_total_files"], json!(36));
    assert_eq!(scope["budget_used"]["task_total_loc"], json!(900));
    assert_eq!(scope["open_batch_id"], json!(last_batch_id));

    let mut fourth = base.clone();
    fourth["batch_index"] = json!(4);
    fourth["estimated_files"] = json!(12);
    fourth["estimated_loc"] = json!(300);
    fourth["paths"] = json!(files_with_prefix("src/b4_", 12));
    let resp = fx.call("begin_write_batch", fourth.clone());
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("本批预计使任务累计文件数 48 超过上限 40（已用 36 + 本批 12）"),
        "{reason}"
    );
    assert!(reason.contains("拆批"), "{reason}");
    assert_eq!(
        resp["must_reduce_to"],
        json!({"estimated_files": 4, "estimated_loc": 300})
    );
    assert_eq!(resp["batch_id"], Value::Null);
    // state untouched by rejection
    let scope = fx.scope().unwrap();
    assert_eq!(scope["budget_used"]["task_total_files"], json!(36));
    assert_eq!(scope["budget_used"]["task_total_loc"], json!(900));
    assert_eq!(scope["next_batch_index"], json!(4));
    assert_eq!(scope["open_batch_id"], json!(last_batch_id));

    // replay/skip batch_index after valid batch
    let mut replay = fourth.clone();
    replay["estimated_files"] = json!(4);
    replay["estimated_loc"] = json!(50);
    replay["batch_index"] = json!(3);
    let resp = fx.call("begin_write_batch", replay);
    assert_ok_false(&resp);
    assert!(resp["rejected_reason"].as_str().unwrap().contains("期望 4"));

    // WS-14: estimated_files lower bound + must_reduce_to null; raising fixes
    let (fx14, task14, scope14) = setup_scope("begin-ws14", never_cfg(), json!(["src/"]));
    let paths12 = files_with_prefix("src/", 12);
    let mut low = json!({
        "task_id": task14,
        "scope_id": scope14,
        "batch_index": 1,
        "estimated_files": 1,
        "estimated_loc": 50,
        "paths": paths12,
    });
    let resp = fx14.call("begin_write_batch", low.clone());
    assert_ok_false(&resp);
    assert_eq!(resp["must_reduce_to"], Value::Null);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(reason.contains("estimated_files=1"), "{reason}");
    assert!(reason.contains("12"), "{reason}");
    assert!(reason.contains(">= 12"), "{reason}");
    assert_eq!(resp["budget_before"]["task_total_files"], json!(0));
    low["estimated_files"] = json!(12);
    let resp = fx14.call("begin_write_batch", low);
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["budget_after_estimate"]["task_total_files"], json!(12));

    // strict enforcement label when config strict and no downgrade
    let fx_strict = Fx::new("begin-strict", json!({"write_scope_enforce": "strict"}));
    let decl = fx_strict.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(decl["ok"], json!(true), "{decl}");
    assert_eq!(decl["vcs_state"], json!("backup_verified"), "{decl}");
    let resp = fx_strict.call(
        "begin_write_batch",
        json!({
            "task_id": decl["task_id"], "scope_id": decl["scope_id"],
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 10,
            "paths": ["src/a.rs"],
        }),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["enforcement"], json!("strict"));
}

// ================================================================ record_scope_evidence

#[test]
fn evidence_settle_ws11_files_waiver_loc_deviation() {
    let (fx, task_id, scope_id) = setup_scope("evidence-1", never_cfg(), json!(["src/"]));
    let begin = fx.call(
        "begin_write_batch",
        json!({
            "task_id": task_id, "scope_id": scope_id, "batch_index": 1,
            "estimated_files": 2, "estimated_loc": 50,
            "paths": ["src/a.rs", "src/b.rs"],
        }),
    );
    assert_eq!(begin["ok"], json!(true), "{begin}");
    let batch_id = begin["batch_id"].as_str().unwrap().to_string();

    // WS-11: no pass test (untested:true ignored) -> requires C level, batch stays open
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch_id,
            "files_changed": ["src/a.rs"], "loc_changed": 50,
            "tests": [{"path": "tests/a.rs", "result": "fail", "command": "cargo test"}],
            "untested": true,
        }),
    );
    assert_ok_false(&resp);
    assert_eq!(resp["requires_c_level"], json!(true));
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("result=pass")
    );
    let scope = fx.scope().unwrap();
    assert_eq!(scope["batches"][0]["status"], json!("open"));
    assert_eq!(scope["open_batch_id"], json!(batch_id));

    // files_changed outside batch paths rejected
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch_id,
            "files_changed": ["src/a.rs", "src/c.rs"], "loc_changed": 50,
            "tests": [{"path": "tests/a.rs", "result": "pass", "command": "cargo test"}],
        }),
    );
    assert_ok_false(&resp);
    let reason = resp["rejected_reason"].as_str().unwrap();
    assert!(
        reason.contains("files_changed") && reason.contains("src/c.rs"),
        "{reason}"
    );
    assert_eq!(resp["requires_c_level"], json!(false));

    // waived without quote rejected
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch_id,
            "files_changed": ["src/a.rs"], "loc_changed": 50,
            "tests": [], "user_waived_test": true,
        }),
    );
    assert_ok_false(&resp);
    assert_eq!(resp["requires_c_level"], json!(true));
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("user_quote")
    );

    // waived with fake unverified quote is rejected even though quote string is non-blank
    let fake_waiver = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch_id,
            "files_changed": ["src/a.rs"], "loc_changed": 50,
            "tests": [], "user_waived_test": true, "user_quote": "编造的用户豁免原话",
        }),
    );
    assert_ok_false(&fake_waiver);
    assert_eq!(fake_waiver["requires_c_level"], json!(true));

    // waived with real verified user quote settles the batch
    fx.seed_user_prompt(&fx.sid, "用户说这批不用测");
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch_id,
            "files_changed": ["src/a.rs"], "loc_changed": 50,
            "tests": [], "user_waived_test": true, "user_quote": "用户说这批不用测",
        }),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["requires_c_level"], json!(false));
    assert_eq!(resp["violations"], json!([]));
    let scope = fx.scope().unwrap();
    assert_eq!(scope["batches"][0]["status"], json!("settled"));
    assert_eq!(scope["open_batch_id"], Value::Null);
    assert_eq!(
        scope["batches"][0]["evidence"]["user_waived_test"],
        json!(true)
    );
    assert_eq!(
        scope["batches"][0]["evidence"]["user_quote"],
        json!("用户说这批不用测")
    );

    // re-submitting a settled batch rejected
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch_id,
            "files_changed": ["src/a.rs"], "loc_changed": 50,
            "tests": [{"path": "t", "result": "pass", "command": "c"}],
        }),
    );
    assert_ok_false(&resp);
    assert!(resp["rejected_reason"].as_str().unwrap().contains("已结清"));

    // loc deviation > 2x records violation but ok:true
    let begin2 = fx.call(
        "begin_write_batch",
        json!({
            "task_id": task_id, "scope_id": scope_id, "batch_index": 2,
            "estimated_files": 1, "estimated_loc": 50,
            "paths": ["src/c.rs"],
        }),
    );
    assert_eq!(begin2["ok"], json!(true), "{begin2}");
    let batch2 = begin2["batch_id"].as_str().unwrap().to_string();
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch2,
            "files_changed": ["src/c.rs"], "loc_changed": 200,
            "tests": [{"path": "tests/c.rs", "result": "pass", "command": "cargo test"}],
        }),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["requires_c_level"], json!(false));
    let violations = resp["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0]["kind"], json!("loc_deviation"));
    assert_eq!(
        violations[0]["resolved"],
        json!(true),
        "loc_deviation settle info item is resolved:true while still listed in returned violations"
    );
    assert!(
        violations[0]["detail"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    );
    let scope = fx.scope().unwrap();
    // never_cfg() sets vcs_requirement=never_check -> vcs_state=unavailable, which independently
    // keeps downgraded_advisory=true from declare; loc_deviation itself never sets it (covered
    // directly by push_violation matrix test and strict loc_deviation E2E tests).
    assert_eq!(scope["vcs_state"], json!("unavailable"));
    assert_eq!(scope["downgraded_advisory"], json!(true));
    let kinds: Vec<&str> = scope["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"loc_deviation"), "{kinds:?}");
    assert_eq!(scope["batches"][1]["status"], json!("settled"));

    // loc below half also deviation (new batch)
    let begin3 = fx.call(
        "begin_write_batch",
        json!({
            "task_id": task_id, "scope_id": scope_id, "batch_index": 3,
            "estimated_files": 1, "estimated_loc": 50,
            "paths": ["src/d.rs"],
        }),
    );
    let batch3 = begin3["batch_id"].as_str().unwrap().to_string();
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch3,
            "files_changed": ["src/d.rs"], "loc_changed": 20,
            "tests": [{"path": "tests/d.rs", "result": "pass", "command": "cargo test"}],
        }),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["violations"][0]["kind"], json!("loc_deviation"));
    assert_eq!(resp["violations"][0]["resolved"], json!(true));

    // invalid tests result / loc_changed rejected as field errors
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": "batch_x",
            "files_changed": [], "loc_changed": 1,
            "tests": [{"path": "t", "result": "weird", "command": "c"}],
        }),
    );
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("tests[0].result")
    );
    let resp = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": "batch_x",
            "files_changed": [], "loc_changed": -1, "tests": [],
        }),
    );
    assert_ok_false(&resp);
    assert!(
        resp["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("loc_changed")
    );
}

// ================================================================ VCS / backup

#[test]
fn backup_verified_manifest_and_retention_and_ws7() {
    // non-git project with default prefer_vcs -> backup_verified
    let fx = Fx::new(
        "backup",
        json!({"autonomy": {"backup_exclude": ["skipdir"], "backup_keep": 1}}),
    );
    let src = fx.project.join("src");
    std::fs::create_dir_all(src.join("skipdir")).unwrap();
    std::fs::write(src.join("a.rs"), b"alpha").unwrap();
    std::fs::write(src.join("b.rs"), b"beta").unwrap();
    std::fs::write(src.join("skipdir").join("foo.txt"), b"skip").unwrap();
    std::fs::create_dir_all(fx.project.join("node_modules")).unwrap();
    std::fs::write(fx.project.join("node_modules").join("x.js"), b"nm").unwrap();
    std::fs::create_dir_all(fx.project.join(".git")).unwrap();
    std::fs::write(fx.project.join(".git").join("config"), b"git").unwrap();
    // create an existing git repo? no: project is inside the temp tree, not a git work tree
    let resp = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/", "node_modules/", ".git/"]}),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["vcs_state"], json!("backup_verified"), "{resp}");
    let backup_path = resp["backup_path"].as_str().unwrap().to_string();
    assert!(
        backup_path.starts_with(".lighthouse/backup/"),
        "{backup_path}"
    );
    assert!(backup_path.ends_with('/'), "{backup_path}");
    assert_eq!(resp["budget_used"]["declared_file_entries"], json!(0));
    assert_eq!(resp["budget_used"]["task_total_files"], json!(0));
    let backup_dir = fx.project.join(&backup_path);
    let manifest_text = std::fs::read_to_string(backup_dir.join("backup-manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    let files = manifest["files"].as_array().unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(paths, vec!["src/a.rs", "src/b.rs"]);
    for file in files {
        let rel = file["path"].as_str().unwrap();
        let sha = file["sha256"].as_str().unwrap();
        let source = std::fs::read(fx.project.join(rel)).unwrap();
        assert_eq!(sha, lh_core::v4_sha256_hex(&source), "{rel}");
        let copied = std::fs::read(backup_dir.join(rel)).unwrap();
        assert_eq!(copied, source, "backup copy matches source for {rel}");
    }
    let excluded: Vec<&str> = manifest["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(excluded.contains(&"node_modules/x.js"), "{excluded:?}");
    assert!(excluded.contains(&".git/config"), "{excluded:?}");
    assert!(excluded.contains(&"src/skipdir/foo.txt"), "{excluded:?}");
    // recompute source_digest from manifest files
    let mut material = String::new();
    for file in files {
        material.push_str(file["path"].as_str().unwrap());
        material.push('\0');
        material.push_str(file["sha256"].as_str().unwrap());
        material.push('\n');
    }
    assert_eq!(
        manifest["source_digest"].as_str().unwrap(),
        lh_core::v4_sha256_hex(material.as_bytes())
    );
    assert!(!backup_dir.join("node_modules").exists());
    assert!(!backup_dir.join(".git").exists());
    assert!(!backup_dir.join("src").join("skipdir").exists());
    // backup directory holds exactly the two copies plus the manifest (criterion 2)
    let top: Vec<String> = std::fs::read_dir(&backup_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(top.len(), 2, "top-level backup entries: {top:?}");
    assert!(top.contains(&"src".to_string()) && top.contains(&"backup-manifest.json".to_string()));
    let copied_src: Vec<String> = std::fs::read_dir(backup_dir.join("src"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(copied_src.len(), 2, "copy count == source set count");
    // no .tmp leftovers
    let backup_root = fx.project.join(".lighthouse").join("backup");
    let entries: Vec<String> = std::fs::read_dir(&backup_root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(entries.iter().all(|n| !n.ends_with(".tmp")), "{entries:?}");
    assert_eq!(entries.len(), 1, "one backup dir after first declare");

    // second declare creates a second backup, retention keeps only latest (backup_keep=1)
    std::thread::sleep(std::time::Duration::from_millis(5));
    let resp2 = fx.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(resp2["ok"], json!(true), "{resp2}");
    let backup_path2 = resp2["backup_path"].as_str().unwrap().to_string();
    assert_ne!(backup_path, backup_path2);
    let remaining: Vec<String> = std::fs::read_dir(&backup_root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        remaining.len(),
        1,
        "retention keeps backup_keep=1: {remaining:?}"
    );

    // WS-7: unavailable -> degraded to advisory, recorded, no rejection/ask (ok:true)
    let fx7 = Fx::new(
        "backup-ws7",
        json!({"write_scope_enforce": "strict", "autonomy": {"vcs_requirement": "require_vcs"}}),
    );
    let resp = fx7.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["vcs_state"], json!("unavailable"));
    assert_eq!(resp["backup_path"], Value::Null);
    assert!(resp.get("rejected_reason").is_none());
    assert_eq!(fx7.scope().unwrap()["downgraded_advisory"], json!(true));
    let gov = fx7.call("get_governance_state", json!({}));
    assert_eq!(gov["enforcement"], json!("advisory"));
    assert_eq!(gov["strict_unavailable"], json!(false));

    // never_check: unavailable without backup
    let fx_nc = Fx::new("backup-nc", never_cfg());
    let resp = fx_nc.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(resp["ok"], json!(true));
    assert_eq!(resp["vcs_state"], json!("unavailable"));
    assert!(!fx_nc.project.join(".lighthouse").join("backup").exists());

    // backup failure (backup_dir blocked by an existing file) -> unavailable, not blocking
    let fx_fail = Fx::new(
        "backup-fail",
        json!({"autonomy": {"backup_dir": "blockfile"}}),
    );
    std::fs::write(fx_fail.project.join("blockfile"), b"not a dir").unwrap();
    std::fs::create_dir_all(fx_fail.project.join("src")).unwrap();
    std::fs::write(fx_fail.project.join("src").join("a.rs"), b"x").unwrap();
    let resp = fx_fail.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["vcs_state"], json!("unavailable"));
    assert_eq!(resp["backup_path"], Value::Null);
}

#[test]
fn vcs_clean_in_clean_git_worktree_and_dirty_fallback() {
    let git_ok = std::process::Command::new("git")
        .arg("--version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false);
    if !git_ok {
        eprintln!("SKIP vcs_clean test: git binary unavailable on this machine");
        return;
    }
    let fx = Fx::new("vcs-clean", json!({}));
    let run_git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&fx.project)
            .args(args)
            .env("KIMI_CODE_HOME", fx.tmp.path())
            .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    std::fs::create_dir_all(fx.project.join("src")).unwrap();
    std::fs::write(fx.project.join("src").join("a.rs"), b"fn a() {}\n").unwrap();
    run_git(&["init", "-q"]);
    run_git(&["add", "-A"]);
    run_git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-q",
        "-m",
        "init",
    ]);
    let resp = fx.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["vcs_state"], json!("vcs_clean"), "{resp}");
    assert_eq!(resp["backup_path"], Value::Null);
    assert!(!fx.project.join(".lighthouse").join("backup").exists());

    // dirty worktree: prefer_vcs falls back to backup_verified
    std::fs::write(fx.project.join("src").join("a.rs"), b"fn a() { changed }\n").unwrap();
    let resp = fx.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(resp["vcs_state"], json!("backup_verified"), "{resp}");
    assert!(
        resp["backup_path"]
            .as_str()
            .unwrap()
            .starts_with(".lighthouse/backup/")
    );
}

// ================================================================ record_task_induction

fn valid_induction() -> Value {
    json!({
        "verbatim_items": [
            {"id": "V1", "text": "原句一", "duplicate_of": null},
            {"id": "V2", "text": "原句二", "duplicate_of": null}
        ],
        "explicit_constraints": [{"id": "C1", "text": "必须保留"}],
        "inferred": [{"id": "I1", "text": "推断", "basis": "依据", "if_wrong": "会错"}],
        "missing": [{"id": "M1", "text": "缺", "why_blocking": true, "gap_code": "G-TARGET"}],
        "tasks": [{
            "id": "T1", "text": "任务", "acceptance": ["完成判据"],
            "constraints": ["C1"], "from": ["V1", "V2"]
        }],
        "dedupe_map": [],
        "excluded": []
    })
}

#[test]
fn induction_tool_validation_hash_and_state() {
    let fx = Fx::new("ind-1", json!({}));
    // IND-1: two verbatim items neither referenced nor excluded
    let mut bad = valid_induction();
    bad["verbatim_items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "V3", "text": "x", "duplicate_of": null}));
    bad["verbatim_items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "V4", "text": "y", "duplicate_of": null}));
    let resp = fx.call("record_task_induction", bad);
    assert_ok_false(&resp);
    let errors: Vec<&str> = resp["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(errors.iter().any(|e| e.contains("N1: V3")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("N1: V4")), "{errors:?}");
    assert_eq!(
        fx.session()
            .get_extra("induction_failed")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert!(
        fx.induction().is_none(),
        "failure must not write induction six fields"
    );
    assert_eq!(fx.audit_files().len(), 1, "failure audit written");

    // IND-2: dedupe_map cycle
    let mut bad = valid_induction();
    bad["verbatim_items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "V3", "text": "z", "duplicate_of": null}));
    bad["tasks"][0]["from"] = json!(["V1", "V2", "V3"]);
    bad["dedupe_map"] = json!([
        {"from": ["V1"], "to": "V3"},
        {"from": ["V3"], "to": "V1"}
    ]);
    let resp = fx.call("record_task_induction", bad);
    assert_ok_false(&resp);
    assert!(
        resp["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str().unwrap().contains("N2") && e.as_str().unwrap().contains("成环"))
    );

    // IND-3: empty acceptance
    let mut bad = valid_induction();
    bad["tasks"][0]["acceptance"] = json!([]);
    let resp = fx.call("record_task_induction", bad);
    assert_ok_false(&resp);
    assert!(
        resp["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str().unwrap().contains("N4: T1"))
    );

    // N5 blocking missing without gap_code
    let mut bad = valid_induction();
    bad["missing"][0]["gap_code"] = Value::Null;
    let resp = fx.call("record_task_induction", bad);
    assert_ok_false(&resp);
    assert!(
        resp["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str().unwrap().contains("N5: M1"))
    );

    // success with warnings (N6)
    let mut good = valid_induction();
    good["verbatim_items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "V5", "text": "排除项", "duplicate_of": null}));
    good["excluded"] = json!([{"id": "V5", "text": "排除项", "reason": "用户明确不做"}]);
    good["tasks"] = json!([
        {"id": "T1", "text": "任务", "acceptance": ["完成判据"], "constraints": ["C1"], "from": ["V1", "V2"]},
        {"id": "T2", "text": "任务2", "acceptance": ["完成判据"], "constraints": ["C1"], "from": ["V1"]}
    ]);
    let resp = fx.call("record_task_induction", good.clone());
    assert_eq!(resp["ok"], json!(true), "{resp}");
    assert_eq!(
        resp["verified"],
        json!({"verbatim": 3, "constraints": 1, "tasks": 2})
    );
    assert_eq!(resp["errors"], json!([]));
    let warnings: Vec<&str> = resp["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("T1/T2") && w.contains("acceptance 相同")),
        "{warnings:?}"
    );
    let ind = fx.induction().expect("induction six fields");
    assert_induction_whitelist(&ind);
    assert_eq!(ind.len(), 6, "{ind:?}");
    assert_eq!(ind["prompted"], json!(false));
    assert_eq!(ind["count"], json!(1));
    assert_eq!(ind["task_count"], json!(2));
    let hash = ind["induction_hash"].as_str().unwrap().to_string();
    assert_eq!(hash.len(), 16, "{hash}");
    assert!(
        hash.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    let audit_file = ind["last_audit_file"].as_str().unwrap().to_string();
    assert!(audit_file.starts_with(".lighthouse/governance/"));
    let audit = fx.read_audit(&audit_file);
    assert_eq!(audit["tool"], json!("record_task_induction"));
    assert!(audit["errors"].is_array());
    assert!(audit["warnings"].is_array());
    assert!(audit["input"]["verbatim_items"].is_array());
    assert!(audit["result"]["ok"] == json!(true));
    // success clears induction_failed
    assert_ne!(
        fx.session()
            .get_extra("induction_failed")
            .and_then(Value::as_bool),
        Some(true)
    );
    let files_after_first = fx.audit_files().len();

    // same hash -> no new audit file, count increments
    let resp = fx.call("record_task_induction", good.clone());
    assert_eq!(resp["ok"], json!(true), "{resp}");
    let ind2 = fx.induction().unwrap();
    assert_eq!(ind2["count"], json!(2));
    assert_eq!(ind2["last_audit_file"], json!(audit_file));
    assert_eq!(ind2["induction_hash"], json!(hash));
    assert_eq!(
        fx.audit_files().len(),
        files_after_first,
        "same hash must not add audit file"
    );

    // different hash -> new audit file and hash updated
    let mut changed = good.clone();
    changed["verbatim_items"][0]["text"] = json!("原句一（改）");
    let resp = fx.call("record_task_induction", changed);
    assert_eq!(resp["ok"], json!(true), "{resp}");
    let ind3 = fx.induction().unwrap();
    assert_eq!(ind3["count"], json!(3));
    assert_ne!(ind3["induction_hash"], json!(hash));
    assert_ne!(ind3["last_audit_file"], json!(audit_file));
    assert_eq!(fx.audit_files().len(), files_after_first + 1);

    // missing session_id -> tool error
    let err = fx
        .raw_call("record_task_induction", json!({"verbatim_items": []}))
        .err();
    assert!(err.is_some(), "session_id is required");
    let err = err.unwrap();
    assert!(err.contains("必须传 session_id"), "{err}");
    let err2 = fx
        .raw_call(
            "record_task_induction",
            json!({"session_id": "session_missing", "verbatim_items": []}),
        )
        .unwrap_err();
    assert!(err2.contains("不在助手状态里"), "{err2}");
}

#[test]
fn induction_audit_write_failure_does_not_update_state() {
    let fx = Fx::new("ind-auditfail", json!({}));
    std::fs::write(fx.project.join(".lighthouse").join("governance"), "blocker").unwrap();
    let resp = fx.call("record_task_induction", valid_induction());
    assert_ok_false(&resp);
    assert!(
        resp["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str().unwrap().contains("审计写入失败"))
    );
    assert!(fx.induction().is_none());

    // failure path audit write failure still reports 审计写入失败
    let mut bad = valid_induction();
    bad["tasks"][0]["acceptance"] = json!([]);
    let resp = fx.call("record_task_induction", bad);
    assert_ok_false(&resp);
    let errors: Vec<&str> = resp["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        errors.iter().any(|e| e.contains("审计写入失败")),
        "{errors:?}"
    );
    assert!(errors.iter().any(|e| e.contains("N4")), "{errors:?}");
}

// ================================================================ get_governance_state

#[test]
fn get_governance_state_defaults_keys_and_readonly() {
    let fx = Fx::new("gov-state", json!({}));
    let state_before = std::fs::read(fx.paths.state_file.clone()).unwrap();
    let files_before = fx.audit_files();
    let resp = fx.call("get_governance_state", json!({}));
    assert_eq!(resp["session_id"], json!("session_l10"));
    assert_eq!(resp["intent"], Value::Null);
    assert_eq!(resp["scope"]["task_id"], Value::Null);
    assert_eq!(resp["scope"]["scope_id"], Value::Null);
    assert_eq!(resp["scope"]["paths"], json!([]));
    assert_eq!(
        resp["scope"]["budget_used"],
        json!({
            "files": 0, "loc": 0, "extensions": 0,
            "task_total_files": 0, "task_total_loc": 0, "declared_file_entries": 0
        })
    );
    assert_eq!(resp["scope"]["violations"], json!([]));
    assert_eq!(resp["scope"]["vcs_state"], Value::Null);
    assert_eq!(resp["scope"]["effective_limits"]["max_files"], json!(12));
    assert_eq!(resp["induction"]["prompted"], json!(false));
    assert_eq!(resp["induction"]["audit_file"], Value::Null);
    assert_eq!(resp["induction"]["last_audit_file"], Value::Null);
    assert_eq!(resp["induction"]["induction_hash"], Value::Null);
    assert_eq!(resp["induction"]["count"], json!(0));
    assert_eq!(resp["induction"]["task_count"], json!(0));
    assert_eq!(resp["induction"]["updated_at"], json!(0));
    assert_eq!(resp["enforcement"], json!("advisory"));
    assert_eq!(resp["strict_unavailable"], json!(false));
    assert_eq!(resp["audit_file"], Value::Null);
    assert_eq!(resp["governance_files"], json!([]));
    // read-only: state bytes and audit directory unchanged
    assert_eq!(
        std::fs::read(fx.paths.state_file.clone()).unwrap(),
        state_before
    );
    assert_eq!(fx.audit_files(), files_before);

    // seed data via tools then verify view + no audit full text
    let secret = "UNIQUE_VERBATIM_SECRET_1234567890";
    fx.seed_user_prompt(&fx.sid, &format!("用户原话包含约束：{secret} 请保留"));
    let review = fx.review(json!({
        "classification": "complete",
        "decision": "continue",
        "explicit_constraints": [{"id": "C1", "text": "约束"}],
        "preserved_verbatim": [{"constraint_id": "C1", "verbatim": secret}],
        "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": ["C1"]}],
    }));
    assert_eq!(review["ok"], json!(true), "{review}");
    let decl = fx.call("declare_write_scope", json!({"paths": ["src/a.rs"]}));
    assert_eq!(decl["ok"], json!(true), "{decl}");
    let ind = fx.call("record_task_induction", valid_induction());
    assert_eq!(ind["ok"], json!(true), "{ind}");
    let state_before = std::fs::read(fx.paths.state_file.clone()).unwrap();
    let files_before = fx.audit_files();
    assert!(!files_before.is_empty());

    let resp = fx.call("get_governance_state", json!({}));
    let text = resp.to_string();
    assert!(
        !text.contains(secret),
        "governance state must not embed audit full text"
    );
    assert_eq!(resp["intent"]["gate"], json!("complete"));
    assert_eq!(resp["scope"]["task_id"], decl["task_id"]);
    assert_eq!(resp["scope"]["paths"], json!(["src/a.rs"]));
    assert_eq!(resp["scope"]["vcs_state"], json!("backup_verified"));
    assert_eq!(
        resp["scope"]["budget_used"]["declared_file_entries"],
        json!(1)
    );
    assert_eq!(resp["induction"]["count"], json!(1));
    assert_eq!(resp["induction"]["prompted"], json!(false));
    assert_eq!(resp["audit_file"], review["audit_file"]);
    assert_eq!(
        resp["induction"]["audit_file"],
        fx.induction().unwrap()["last_audit_file"]
    );
    let listed: Vec<String> = resp["governance_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        listed, files_before,
        "file index lists audit filenames sorted"
    );
    assert_eq!(
        std::fs::read(fx.paths.state_file.clone()).unwrap(),
        state_before
    );
    assert_eq!(fx.audit_files(), files_before);

    // enforcement strict when configured strict and not downgraded
    let fx_s = Fx::new("gov-state-strict", json!({"write_scope_enforce": "strict"}));
    let decl = fx_s.call("declare_write_scope", json!({"paths": ["src/a.rs"]}));
    assert_eq!(decl["ok"], json!(true), "{decl}");
    assert_eq!(decl["vcs_state"], json!("backup_verified"));
    let gov = fx_s.call("get_governance_state", json!({}));
    assert_eq!(gov["enforcement"], json!("strict"));

    // explicit session_id must exist; current missing -> tool error
    let fx_empty = Fx::new("gov-state-empty", json!({}));
    let paths = fx_empty.paths.clone();
    let sid = fx_empty.sid.clone();
    lh_core::update_state(
        &paths,
        &lh_core::UpdateOptions {
            timeout_ms: Some(3000),
            required: true,
        },
        |state| {
            state.current = None;
            state.sessions.remove(&sid);
        },
    )
    .unwrap();
    let err = fx_empty
        .try_call("get_governance_state", json!({}))
        .unwrap_err();
    assert!(
        err.contains("current") || err.contains("session_id"),
        "{err}"
    );
    let err = fx_empty
        .try_call(
            "get_governance_state",
            json!({"session_id": "session_nope"}),
        )
        .unwrap_err();
    assert!(err.contains("不在助手状态里"), "{err}");
}

#[test]
fn get_governance_state_missing_state_dir_is_not_created_by_dispatch() {
    let tmp = TempDir::new("gov-state-missing-dir");
    let home = tmp.path().join("home");
    let paths = Paths::new(&home);
    assert!(!paths.state_dir.exists());
    let name = Value::String("get_governance_state".to_string());
    let err = lh_core::tools::dispatch_tool(&paths, Some(&name), &json!({"session_id": "x"}))
        .expect_err("missing session is a tool error");
    assert!(
        err.message().contains("不在助手状态里"),
        "{}",
        err.message()
    );
    assert!(
        !paths.state_dir.exists(),
        "dispatch gate and readonly state load must not create state_dir"
    );
    let err = lh_core::tools::dispatch_tool(&paths, Some(&name), &json!({}))
        .expect_err("no current session is a tool error");
    assert!(
        err.message().contains("current") || err.message().contains("session_id"),
        "{}",
        err.message()
    );
    assert!(!paths.state_dir.exists());
    assert!(!paths.config_file.exists());
}

#[test]
fn r10_p1_default_enums_must_await_user_and_no_nlp() {
    use lh_core::{RelayPackageInput, build_relay_package};
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: "C:/proj",
        handoff_prompt: "继续做任务",
        session_id: "session_1",
        capabilities: Some(&json!("- Skill: test-skill")),
        user_directives: Some(&json!("- 禁止事项：不要顺手改")),
        archive: None,
        work_line: None,
        handoff_intent: None,
        changed_scope: None,
        next_action: None,
        do_not: None,
        goal: None,
        handoff_id: None,
        now_ms: 1,
    });
    assert!(
        pkg.must_await_user,
        "missing work_line/handoff_intent defaults to await_user"
    );
    assert_eq!(pkg.work_line, "unknown");
    assert_eq!(pkg.handoff_intent, "unknown");
    assert!(!pkg.work_line_known);
    assert!(!pkg.handoff_intent_known);
    assert!(pkg.work_line_missing);
    assert!(
        pkg.warnings
            .iter()
            .any(|w| w.contains("工作线") && w.contains("await_user")),
        "{:?}",
        pkg.warnings
    );
    assert!(
        pkg.warnings
            .iter()
            .any(|w| w.contains("接管意图") && w.contains("await_user")),
        "{:?}",
        pkg.warnings
    );

    // The plugin does not parse "pause" from natural language: an explicit continue stays
    // continue even when the prompt text mentions 暂停; explicit enums are the only signal.
    let explicit = build_relay_package(&RelayPackageInput {
        cwd: "C:/proj",
        handoff_prompt: "用户要求暂停，别再继续",
        session_id: "session_1",
        capabilities: Some(&json!("- Skill: test-skill")),
        user_directives: Some(&json!("- 禁止事项：不要顺手改")),
        archive: None,
        work_line: Some("production"),
        handoff_intent: Some("continue"),
        changed_scope: None,
        next_action: None,
        do_not: None,
        goal: None,
        handoff_id: None,
        now_ms: 1,
    });
    assert!(
        !explicit.must_await_user,
        "explicit production+continue is honored; text is not parsed"
    );
    assert_eq!(explicit.handoff_intent, "continue");
}

use lh_core::config::{IntentGate, WriteScopeEnforce};
use lh_core::governance::scope_state::{
    ScopeState, VIOLATIONS_MAX, Violation, current_out_of_scope_paths,
    current_unbatched_write_paths, read_scope, write_scope,
};
use lh_core::governance::{
    hook_post_tool_use_sess, hook_pre_tool_use, hook_stop_governance, project_root_from_cwd,
};

fn l12m_v(kind: &str, detail: &str, at: i64, batch_id: Option<&str>, resolved: bool) -> Violation {
    Violation {
        kind: kind.to_string(),
        detail: detail.to_string(),
        at,
        batch_id: batch_id.map(str::to_string),
        resolved,
    }
}

fn l12m_store_scope(paths: &Paths, sid: &str, scope: &ScopeState) {
    let scope_owned = scope.clone();
    lh_core::lock::update_state(
        paths,
        &lh_core::lock::UpdateOptions {
            timeout_ms: Some(10_000),
            required: true,
        },
        move |s| {
            let sess = s.sessions.get_mut(sid).expect("session present");
            write_scope(sess, &scope_owned);
        },
    )
    .expect("update_state ok")
    .expect("lock acquired");
}

#[test]
fn l12m_v01_out_of_scope_dedup_across_pre_and_post_updates_at() {
    let mut s = ScopeState {
        paths: vec!["src/".to_string()],
        ..Default::default()
    };
    let d1 = "写集越界路径：other/a.rs".to_string();
    for now in [1_000i64, 2_000, 3_500] {
        s.push_violation(l12m_v("out_of_scope", &d1, now, None, false));
        assert_eq!(s.violations.len(), 1, "same (kind, detail) must dedup");
        assert!(
            s.downgraded_advisory,
            "D5 downgraded_advisory set on unresolved out_of_scope push"
        );
        assert!(!s.violations[0].resolved);
        assert_eq!(s.violations[0].at, now, "at refreshed to latest push time");
        assert!(s.violations[0].batch_id.is_none());
    }

    s.push_violation(l12m_v(
        "out_of_scope",
        "写集越界路径：other/b.rs",
        4_000,
        None,
        false,
    ));
    assert_eq!(s.violations.len(), 2, "distinct path pushes new violation");

    s.violations.push(l12m_v(
        "out_of_scope",
        "写集越界路径：other/resolved.rs",
        4_100,
        None,
        true,
    ));
    s.violations.push(l12m_v(
        "out_of_scope",
        "写集越界路径：src/in.rs",
        4_200,
        None,
        false,
    ));
    assert_eq!(
        current_out_of_scope_paths(&s),
        vec!["other/a.rs".to_string(), "other/b.rs".to_string()],
        "helper returns sorted unique unresolved paths still outside current scope.paths"
    );

    let fx = Fx::new(
        "l12m-v01-hooks",
        json!({"governance_enabled": true, "write_scope_enforce": "advisory"}),
    );
    l12m_store_scope(
        &fx.paths,
        &fx.sid,
        &ScopeState {
            task_id: Some("task_l12m_v01".to_string()),
            scope_id: Some("ws_l12m_v01".to_string()),
            scope_ids: vec!["ws_l12m_v01".to_string()],
            paths: vec!["src/".to_string()],
            next_batch_index: 1,
            ..Default::default()
        },
    );
    let cfg = lh_core::load_config(&fx.paths).expect("load config");
    let project_root = project_root_from_cwd(&fx.project.to_string_lossy());
    let cwd_s = fx.project.to_string_lossy().to_string();
    let payload = json!({
        "session_id": fx.sid.clone(),
        "cwd": cwd_s,
        "tool_name": "Write",
        "tool_input": {"path": "other/z.rs"}
    });
    let z_detail = "写集越界路径：other/z.rs";
    let t_pre = 1_700_000_000_000i64;
    let pre = hook_pre_tool_use(
        &fx.paths,
        &fx.state(),
        &fx.sid,
        &project_root,
        &cfg,
        &payload,
        t_pre,
    )
    .expect("pre hook ok");
    assert!(!pre.block);
    assert!(
        pre.stdout.is_empty() && pre.stderr.is_empty(),
        "Pre non-block must be channel-silent"
    );

    let mut sess_after_pre = fx.session();
    {
        let sc = read_scope(&sess_after_pre).expect("scope after pre");
        let hits: Vec<&Violation> = sc
            .violations
            .iter()
            .filter(|v| v.kind == "out_of_scope" && v.detail == z_detail)
            .collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].at, t_pre);
    }

    let t_post = t_pre + 1_234;
    hook_post_tool_use_sess(&mut sess_after_pre, &project_root, None, &payload, t_post);
    {
        let sc = read_scope(&sess_after_pre).expect("scope after post");
        let hits: Vec<&Violation> = sc
            .violations
            .iter()
            .filter(|v| v.kind == "out_of_scope" && v.detail == z_detail)
            .collect();
        assert_eq!(
            hits.len(),
            1,
            "one Pre plus one Post on same path must yield exactly 1 out_of_scope violation"
        );
        assert_eq!(
            hits[0].at, t_post,
            "Post push refreshes at on existing unresolved entry"
        );
        assert!(!hits[0].resolved);
    }

    let t_pre2 = t_post + 500;
    let pre2 = hook_pre_tool_use(
        &fx.paths,
        &fx.state(),
        &fx.sid,
        &project_root,
        &cfg,
        &payload,
        t_pre2,
    )
    .expect("second pre hook ok");
    assert!(!pre2.block);
    {
        let mut sc = read_scope(&fx.session()).expect("disk scope after second pre");
        let hits: Vec<&Violation> = sc
            .violations
            .iter()
            .filter(|v| v.kind == "out_of_scope" && v.detail == z_detail)
            .collect();
        assert_eq!(
            hits.len(),
            1,
            "repeated Pre on same path also dedups to one entry"
        );
        assert_eq!(hits[0].at, t_pre2, "second Pre refreshes at to t_pre2");
        assert!(current_out_of_scope_paths(&sc).contains(&"other/z.rs".to_string()));
        sc.paths.push("other/z.rs".to_string());
        assert!(
            current_out_of_scope_paths(&sc).is_empty(),
            "after extending scope.paths to include path, current_out_of_scope_paths drops it"
        );
    }
}

#[test]
fn l12m_v02_unbatched_write_dedup_atomic_and_distinct_paths_kept() {
    let mut s = ScopeState {
        paths: vec!["src/".to_string()],
        ..Default::default()
    };
    let da = "未调用 begin_write_batch 的写集内写入：src/a.rs".to_string();
    let db = "未调用 begin_write_batch 的写集内写入：src/b.rs".to_string();
    for now in [100i64, 200, 300] {
        s.push_violation(l12m_v("unbatched_write", &da, now, None, false));
        assert_eq!(s.violations.len(), 1);
        assert_eq!(s.violations[0].at, now);
        assert!(!s.violations[0].resolved);
        assert!(s.downgraded_advisory);
    }
    s.push_violation(l12m_v("unbatched_write", &db, 350, None, false));
    assert_eq!(
        s.violations.len(),
        2,
        "distinct unbatched paths kept separately"
    );

    s.push_violation(l12m_v(
        "out_of_scope",
        "写集越界路径：src/a.rs",
        360,
        None,
        false,
    ));
    s.push_violation(l12m_v(
        "out_of_scope",
        "写集越界路径：src/a.rs",
        370,
        None,
        false,
    ));
    assert_eq!(
        s.violations.len(),
        3,
        "same path in out_of_scope and unbatched_write coexist (1 each)"
    );
    assert_eq!(
        s.violations
            .iter()
            .filter(|v| v.kind == "unbatched_write" && v.detail == da)
            .count(),
        1
    );
    assert_eq!(
        s.violations
            .iter()
            .filter(|v| v.kind == "out_of_scope" && v.detail == "写集越界路径：src/a.rs")
            .count(),
        1
    );

    s.push_violation(l12m_v(
        "out_of_scope",
        "shared-detail-probe",
        380,
        None,
        false,
    ));
    s.push_violation(l12m_v(
        "unbatched_write",
        "shared-detail-probe",
        390,
        None,
        false,
    ));
    assert_eq!(
        s.violations
            .iter()
            .filter(|v| v.detail == "shared-detail-probe")
            .count(),
        2,
        "dedup key includes kind even when detail strings are identical"
    );

    s.violations.push(l12m_v(
        "unbatched_write",
        "未调用 begin_write_batch 的写集内写入：src/resolved.rs",
        400,
        None,
        true,
    ));
    s.violations.push(l12m_v(
        "unbatched_write",
        "bad-prefix:src/bad.rs",
        410,
        None,
        false,
    ));
    assert_eq!(
        current_unbatched_write_paths(&s),
        vec!["src/a.rs".to_string(), "src/b.rs".to_string()],
        "current_unbatched_write_paths sorted dedup exact-prefix unresolved only"
    );

    let keep_scope = ScopeState {
        violations: vec![l12m_v(
            "unbatched_write",
            "未调用 begin_write_batch 的写集内写入：src/keep.rs",
            500,
            Some("orig_batch"),
            false,
        )],
        ..Default::default()
    };
    let mut ks = keep_scope;
    ks.push_violation(l12m_v(
        "unbatched_write",
        "未调用 begin_write_batch 的写集内写入：src/keep.rs",
        600,
        Some("other_batch"),
        false,
    ));
    assert_eq!(ks.violations.len(), 1);
    assert_eq!(ks.violations[0].at, 600);
    assert_eq!(
        ks.violations[0].batch_id.as_deref(),
        Some("orig_batch"),
        "existing batch_id preserved on dedup hit"
    );
    assert!(!ks.violations[0].resolved);

    // Atomicity under real update_state lock with concurrent hook_post_tool_use_sess calls.
    let fx = Fx::new(
        "l12m-v02-atomic",
        json!({"governance_enabled": true, "write_scope_enforce": "advisory"}),
    );
    l12m_store_scope(
        &fx.paths,
        &fx.sid,
        &ScopeState {
            paths: vec!["src/".to_string()],
            ..Default::default()
        },
    );
    let project_root = project_root_from_cwd(&fx.project.to_string_lossy());
    let payload = json!({
        "session_id": fx.sid.clone(),
        "tool_name": "Write",
        "tool_input": {"path": "src/atomic.rs"}
    });
    std::thread::scope(|scope_t| {
        for t in 0..8i64 {
            let paths_ref = &fx.paths;
            let root_ref = &project_root;
            let payload_ref = &payload;
            let sid_ref = &fx.sid;
            scope_t.spawn(move || {
                lh_core::lock::update_state(
                    paths_ref,
                    &lh_core::lock::UpdateOptions {
                        timeout_ms: Some(15_000),
                        required: true,
                    },
                    |st| {
                        let sess = st.sessions.get_mut(sid_ref).unwrap();
                        hook_post_tool_use_sess(sess, root_ref, None, payload_ref, 10_000 + t);
                    },
                )
                .expect("concurrent update_state ok")
                .expect("concurrent lock acquired");
            });
        }
    });
    let after = read_scope(&fx.session()).unwrap();
    let atomic_hits = after
        .violations
        .iter()
        .filter(|v| {
            v.kind == "unbatched_write"
                && v.detail == "未调用 begin_write_batch 的写集内写入：src/atomic.rs"
        })
        .count();
    assert_eq!(
        atomic_hits, 1,
        "concurrent locked pushes dedup atomically to one"
    );
}

#[test]
fn l12m_v03_dedup_preserves_deny_loc_estimate_and_task_total_semantics() {
    let mut s = ScopeState::default();
    s.push_violation(l12m_v(
        "deny_action:git_push",
        "命中硬禁止动作 git_push（tool=Bash）",
        100,
        None,
        false,
    ));
    s.push_violation(l12m_v(
        "deny_action:git_push",
        "命中硬禁止动作 git_push（tool=Bash）",
        200,
        None,
        false,
    ));
    assert_eq!(
        s.violations
            .iter()
            .filter(|v| v.kind == "deny_action:git_push")
            .count(),
        2,
        "deny_action violations are never deduplicated"
    );

    s.push_violation(l12m_v(
        "loc_deviation",
        "loc 偏差明细",
        210,
        Some("batch_b1"),
        false,
    ));
    s.push_violation(l12m_v(
        "loc_deviation",
        "loc 偏差明细",
        220,
        Some("batch_b2"),
        false,
    ));
    assert_eq!(
        s.violations
            .iter()
            .filter(|v| v.kind == "loc_deviation" && v.detail == "loc 偏差明细")
            .count(),
        2,
        "loc_deviation across batches kept independently"
    );

    s.push_violation(l12m_v(
        "estimate_exceeded",
        "est detail",
        230,
        Some("b_est1"),
        false,
    ));
    s.push_violation(l12m_v(
        "estimate_exceeded",
        "est detail",
        240,
        Some("b_est2"),
        false,
    ));
    s.push_violation(l12m_v(
        "task_total_exceeded",
        "total detail",
        250,
        Some("b_tot1"),
        false,
    ));
    s.push_violation(l12m_v(
        "task_total_exceeded",
        "total detail",
        260,
        Some("b_tot2"),
        false,
    ));
    assert_eq!(
        s.violations
            .iter()
            .filter(|v| v.kind == "estimate_exceeded")
            .count(),
        2,
        "push_violation itself never merges estimate_exceeded"
    );
    assert_eq!(
        s.violations
            .iter()
            .filter(|v| v.kind == "task_total_exceeded")
            .count(),
        2,
        "push_violation itself never merges task_total_exceeded"
    );

    // Real reconcile_violations: deny_action audit events and loc_deviation info items resolve to
    // true, while estimate_exceeded and task_total_exceeded of non-settled batches (b_tot1/b_tot2
    // have no settled BatchRecord in s.batches) stay at their true unresolved state.
    s.reconcile_violations();
    let b1_loc: Vec<&Violation> = s
        .violations
        .iter()
        .filter(|v| v.kind == "loc_deviation" && v.batch_id.as_deref() == Some("batch_b1"))
        .collect();
    let b2_loc: Vec<&Violation> = s
        .violations
        .iter()
        .filter(|v| v.kind == "loc_deviation" && v.batch_id.as_deref() == Some("batch_b2"))
        .collect();
    assert_eq!(b1_loc.len(), 1);
    assert!(
        b1_loc[0].resolved,
        "loc_deviation converges to resolved:true info item on reconcile"
    );
    assert_eq!(b2_loc.len(), 1);
    assert!(
        b2_loc[0].resolved,
        "other batch loc_deviation also resolves to true info item"
    );
    assert!(
        s.violations
            .iter()
            .filter(|v| v.kind.starts_with("deny_action:"))
            .all(|v| v.resolved)
    );
    assert!(
        s.violations
            .iter()
            .filter(|v| v.kind == "estimate_exceeded" || v.kind == "task_total_exceeded")
            .all(|v| !v.resolved)
    );

    s.violations.push(l12m_v(
        "out_of_scope",
        "写集越界路径：other/r.rs",
        500,
        Some("keep_batch"),
        true,
    ));
    let before_len = s.violations.len();
    s.push_violation(l12m_v(
        "out_of_scope",
        "写集越界路径：other/r.rs",
        9_999,
        None,
        false,
    ));
    assert_eq!(
        s.violations.len(),
        before_len + 1,
        "resolved out_of_scope does not match dedup; new unresolved entry appended"
    );
    let resolved_old = s
        .violations
        .iter()
        .find(|v| v.detail == "写集越界路径：other/r.rs" && v.resolved)
        .expect("old resolved entry untouched");
    assert_eq!(resolved_old.at, 500);
    assert_eq!(resolved_old.batch_id.as_deref(), Some("keep_batch"));
    let new_open = s
        .violations
        .iter()
        .find(|v| v.detail == "写集越界路径：other/r.rs" && !v.resolved)
        .expect("new unresolved entry present");
    assert_eq!(new_open.at, 9_999);
    assert_eq!(
        current_out_of_scope_paths(&s),
        vec!["other/r.rs".to_string()]
    );
    assert!(s.downgraded_advisory);
}

#[test]
fn push_violation_downgrade_matrix_by_kind_and_resolved() {
    for (kind, resolved, expect_downgrade) in [
        ("out_of_scope", false, true),
        ("unbatched_write", false, true),
        ("task_total_exceeded", false, true),
        ("out_of_scope", true, false),
        ("unbatched_write", true, false),
        ("task_total_exceeded", true, false),
        ("deny_action:git_push", false, false),
        ("deny_action:git_push", true, false),
        ("loc_deviation", false, false),
        ("loc_deviation", true, false),
        ("estimate_exceeded", false, false),
        ("estimate_exceeded", true, false),
    ] {
        let mut s = ScopeState::default();
        s.push_violation(l12m_v(kind, "matrix-detail", 100, Some("b1"), resolved));
        assert_eq!(
            s.downgraded_advisory, expect_downgrade,
            "push downgrade matrix mismatch for kind={kind} resolved={resolved}"
        );
        s.reconcile_violations();
        assert_eq!(
            s.downgraded_advisory, expect_downgrade,
            "reconcile_violations must never mutate downgraded_advisory for kind={kind}"
        );
    }
}

#[test]
fn l12m_v04_violations_cap_evicts_resolved_first_and_stop_respects_downgrade() {
    assert_eq!(VIOLATIONS_MAX, 200, "VIOLATIONS_MAX pinned to 200");

    let mut s = ScopeState {
        paths: vec!["src/".to_string()],
        ..Default::default()
    };
    for i in 0..VIOLATIONS_MAX {
        let i_us = i as i64;
        let resolved = i < 60;
        let detail = if resolved {
            format!("resolved-item-{i:04}")
        } else {
            format!("open-item-{i:04}")
        };
        s.push_violation(l12m_v(
            "loc_deviation",
            &detail,
            10_000 + i_us,
            None,
            resolved,
        ));
        assert_eq!(
            s.violations.len(),
            i + 1,
            "no eviction before exceeding VIOLATIONS_MAX"
        );
        assert!(
            !s.downgraded_advisory,
            "loc_deviation (resolved true or false) never sets downgraded_advisory"
        );
    }
    assert_eq!(s.violations.len(), VIOLATIONS_MAX);

    s.push_violation(l12m_v(
        "loc_deviation",
        "open-item-0200",
        10_200,
        None,
        false,
    ));
    assert_eq!(
        s.violations.len(),
        VIOLATIONS_MAX,
        "201st push capped at 200"
    );
    assert!(
        !s.violations
            .iter()
            .any(|v| v.detail == "resolved-item-0000"),
        "oldest resolved:true evicted first, not oldest unresolved"
    );
    assert!(
        s.violations.iter().any(|v| v.detail == "open-item-0060"),
        "oldest unresolved survives while resolved entries exist"
    );
    assert!(s.violations.iter().any(|v| v.detail == "open-item-0200"));

    for i in 201..260 {
        let detail = format!("open-item-{i:04}");
        s.push_violation(l12m_v(
            "loc_deviation",
            &detail,
            10_000 + i as i64,
            None,
            false,
        ));
        assert_eq!(s.violations.len(), VIOLATIONS_MAX);
        assert!(!s.downgraded_advisory, "loc_deviation loop never degrades");
        assert!(
            s.violations.iter().any(|v| v.detail == detail),
            "newest push kept"
        );
    }
    assert_eq!(s.violations.iter().filter(|v| v.resolved).count(), 0);
    assert!(s.violations.iter().any(|v| v.detail == "open-item-0060"));

    s.push_violation(l12m_v(
        "loc_deviation",
        "open-item-0260",
        10_260,
        None,
        false,
    ));
    assert_eq!(s.violations.len(), VIOLATIONS_MAX);
    assert!(
        !s.violations.iter().any(|v| v.detail == "open-item-0060"),
        "once resolved all evicted, oldest unresolved is evicted"
    );
    assert!(s.violations.iter().any(|v| v.detail == "open-item-0061"));
    assert!(s.violations.iter().any(|v| v.detail == "open-item-0260"));
    assert!(!s.downgraded_advisory);

    // Tie-break on equal `at`: smallest original index evicted first.
    let mut tie = ScopeState::default();
    for i in 0..VIOLATIONS_MAX {
        tie.push_violation(l12m_v(
            "other_kind",
            &format!("tie-{i:04}"),
            777,
            None,
            false,
        ));
    }
    tie.push_violation(l12m_v("other_kind", "tie-0200", 777, None, false));
    assert_eq!(tie.violations.len(), VIOLATIONS_MAX);
    assert!(!tie.violations.iter().any(|v| v.detail == "tie-0000"));
    assert!(tie.violations.iter().any(|v| v.detail == "tie-0001"));
    assert!(tie.violations.iter().any(|v| v.detail == "tie-0200"));
    tie.push_violation(l12m_v("other_kind", "tie-0201", 777, None, false));
    assert!(!tie.violations.iter().any(|v| v.detail == "tie-0001"));
    assert!(tie.violations.iter().any(|v| v.detail == "tie-0002"));
    assert!(tie.violations.iter().any(|v| v.detail == "tie-0201"));

    // Pre-populated oversized list converges even on a dedup-hit push (no new element appended).
    let mut pre_over: Vec<Violation> = (0..(VIOLATIONS_MAX + 50))
        .map(|i| {
            l12m_v(
                "loc_deviation",
                &format!("pre-{i:04}"),
                1_000 + i as i64,
                None,
                false,
            )
        })
        .collect();
    pre_over[0] = l12m_v(
        "out_of_scope",
        "写集越界路径：dedup/hit.rs",
        99_999,
        None,
        false,
    );
    let mut over = ScopeState {
        violations: pre_over,
        ..Default::default()
    };
    assert_eq!(over.violations.len(), VIOLATIONS_MAX + 50);
    over.push_violation(l12m_v(
        "out_of_scope",
        "写集越界路径：dedup/hit.rs",
        120_000,
        None,
        false,
    ));
    assert_eq!(
        over.violations.len(),
        VIOLATIONS_MAX,
        "dedup-hit push also runs enforce_violations_cap on pre-oversized list"
    );
    let hit_entries: Vec<&Violation> = over
        .violations
        .iter()
        .filter(|v| v.detail == "写集越界路径：dedup/hit.rs")
        .collect();
    assert_eq!(hit_entries.len(), 1);
    assert_eq!(
        hit_entries[0].at, 120_000,
        "dedup hit refreshed at preserved"
    );
    assert!(over.downgraded_advisory);

    // Stop strict scope_strict block still fires with capped list containing unresolved entries.
    let fx = Fx::new(
        "l12m-v04-stop",
        json!({"governance_enabled": true, "write_scope_enforce": "strict"}),
    );
    let mut cfg = lh_core::load_config(&fx.paths).expect("load config");
    cfg.write_scope_enforce = WriteScopeEnforce::Strict;
    cfg.intent_gate = IntentGate::Off;

    let mut capped_scope = ScopeState {
        paths: vec!["src/".to_string()],
        stop_violation_blocked_once: false,
        ..Default::default()
    };
    for i in 0..230i64 {
        capped_scope.push_violation(l12m_v(
            "loc_deviation",
            &format!("stop-v-{i:03}"),
            50_000 + i,
            Some("b_stop"),
            i < 50,
        ));
    }
    assert_eq!(capped_scope.violations.len(), VIOLATIONS_MAX);
    assert!(
        !capped_scope.downgraded_advisory,
        "loc_deviation loop itself left downgraded_advisory=false"
    );
    assert!(capped_scope.violations.iter().any(|v| !v.resolved));
    capped_scope.downgraded_advisory = true;

    // With downgraded_advisory=true (explicitly set above to exercise downgrade gate), strict Stop respects self-downgrade
    // and does NOT block; StopGovResult carries only block_new (no lines field).
    let mut sess = fx.session();
    write_scope(&mut sess, &capped_scope);
    let now = 1_700_000_100_000i64;
    let r1 = hook_stop_governance(&mut sess, &cfg, now, false, 0);
    assert_eq!(r1.block_new, None);
    assert!(
        !read_scope(&sess).unwrap().stop_violation_blocked_once,
        "downgraded session must not consume stop_violation_blocked_once"
    );

    // With downgraded_advisory=false and unresolved task_total_exceeded, strict Stop blocks once.
    let mut strict_scope = ScopeState {
        paths: vec!["src/".to_string()],
        downgraded_advisory: false,
        stop_violation_blocked_once: false,
        ..Default::default()
    };
    strict_scope.push_violation(l12m_v(
        "task_total_exceeded",
        "实际累计超过 task_total 上限",
        60_000,
        Some("b_tot"),
        false,
    ));
    strict_scope.downgraded_advisory = false;
    let mut sess2 = fx.session();
    write_scope(&mut sess2, &strict_scope);
    let b1 = hook_stop_governance(&mut sess2, &cfg, now, false, 0);
    assert_eq!(b1.block_new, Some("scope_strict"));
    assert!(read_scope(&sess2).unwrap().stop_violation_blocked_once);
    let b2 = hook_stop_governance(&mut sess2, &cfg, now + 10, false, 0);
    assert_eq!(
        b2.block_new, None,
        "same turn second stop not blocked again"
    );

    // Non-blocking loc_deviation alone never triggers strict Stop block even when not downgraded.
    let mut loc_only = ScopeState {
        paths: vec!["src/".to_string()],
        downgraded_advisory: false,
        stop_violation_blocked_once: false,
        ..Default::default()
    };
    loc_only.violations.push(l12m_v(
        "loc_deviation",
        "仅 loc 偏差",
        61_000,
        Some("b_loc"),
        false,
    ));
    loc_only.violations.push(l12m_v(
        "estimate_exceeded",
        "仅估计超量",
        61_001,
        Some("b_loc"),
        false,
    ));
    let mut sess3 = fx.session();
    write_scope(&mut sess3, &loc_only);
    assert_eq!(
        hook_stop_governance(&mut sess3, &cfg, now, false, 0).block_new,
        None
    );
}

fn persist_scope_after_post(fx: &Fx, sess: &Session) {
    let sc = read_scope(sess).expect("scope present after hook");
    l12m_store_scope(&fx.paths, &fx.sid, &sc);
}

fn unresolved_violations_of(fx: &Fx) -> Vec<Value> {
    fx.scope()
        .and_then(|v| v.get("violations").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|v| v.get("resolved").and_then(Value::as_bool) != Some(true))
        .collect()
}

fn find_file_named(root: &std::path::Path, name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().and_then(|s| s.to_str()) == Some(name) {
                out.push(p);
            }
        }
    }
    out
}

#[test]
fn win_abs_path_case_preserves_declared_match_e2e() {
    let fx = Fx::new(
        "win-case-abs-e2e",
        json!({
            "governance_enabled": true,
            "write_scope_enforce": "advisory",
            "autonomy": {"vcs_requirement": "never_check"}
        }),
    );
    std::fs::create_dir_all(fx.project.join("Docs")).unwrap();
    let file = fx.project.join("Docs").join("AGENTS.md");
    std::fs::write(&file, b"v1").unwrap();
    let project_root = project_root_from_cwd(&fx.project.to_string_lossy());
    let cfg = lh_core::load_config(&fx.paths).unwrap();

    let decl = fx.call("declare_write_scope", json!({"paths": ["Docs/AGENTS.md"]}));
    assert_eq!(decl["ok"], json!(true), "{decl}");
    let task_id = decl["task_id"].as_str().unwrap().to_string();
    let scope_id = decl["scope_id"].as_str().unwrap().to_string();
    let norm_path = decl["paths"][0].as_str().unwrap().to_string();
    assert_eq!(norm_path, "Docs/AGENTS.md");

    let begin = fx.call(
        "begin_write_batch",
        json!({
            "task_id": task_id, "scope_id": scope_id, "batch_index": 1,
            "estimated_files": 1, "estimated_loc": 10, "paths": [norm_path]
        }),
    );
    assert_eq!(begin["ok"], json!(true), "{begin}");
    let batch_id = begin["batch_id"].as_str().unwrap().to_string();

    // 工具传混合大小写绝对路径（含小写盘符）：Pre 不得产生 out_of_scope 或 unbatched_write
    let mixed_abs = file.to_string_lossy().replace('\\', "/");
    let lower_abs = mixed_abs.to_lowercase();
    let payload = json!({
        "session_id": fx.sid, "cwd": fx.project.to_string_lossy(),
        "tool_name": "Edit", "tool_input": {"path": lower_abs}
    });
    let pre = hook_pre_tool_use(
        &fx.paths,
        &fx.state(),
        &fx.sid,
        &project_root,
        &cfg,
        &payload,
        1_700_000_000_000,
    )
    .unwrap();
    assert!(!pre.block);
    std::fs::write(&file, b"v2").unwrap();
    let mut sess = fx.session();
    hook_post_tool_use_sess(&mut sess, &project_root, None, &payload, 1_700_000_000_500);
    persist_scope_after_post(&fx, &sess);
    assert_eq!(
        unresolved_violations_of(&fx),
        Vec::<Value>::new(),
        "declared uppercase file must not be misjudged even when tool passes lowercase absolute path"
    );

    // files_changed 大小写形式不同也能子集匹配并结清（Windows 大小写不敏感）
    let files_changed = if cfg!(windows) {
        json!(["docs/agents.md"])
    } else {
        json!([norm_path.clone()])
    };
    let rec = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch_id,
            "files_changed": files_changed, "loc_changed": 4,
            "tests": [{"path": "Docs/AGENTS.md", "result": "pass", "command": "assert v2 written"}]
        }),
    );
    assert_eq!(rec["ok"], json!(true), "{rec}");
    let _ = mixed_abs;

    // 子目录 cwd + 相对 tool path：Pre hook 必须按真实 cwd 解析到 project_root 相对路径
    let begin2 = fx.call(
        "begin_write_batch",
        json!({
            "task_id": task_id, "scope_id": scope_id, "batch_index": 2,
            "estimated_files": 1, "estimated_loc": 10, "paths": [norm_path]
        }),
    );
    assert_eq!(begin2["ok"], json!(true), "{begin2}");
    let batch2_id = begin2["batch_id"].as_str().unwrap().to_string();
    let payload_rel = json!({
        "session_id": fx.sid, "cwd": fx.project.join("Docs").to_string_lossy(),
        "tool_name": "Edit", "tool_input": {"path": "AGENTS.md"}
    });
    let pre2 = hook_pre_tool_use(
        &fx.paths,
        &fx.state(),
        &fx.sid,
        &project_root,
        &cfg,
        &payload_rel,
        1_700_000_002_000,
    )
    .unwrap();
    assert!(!pre2.block);
    let mut sess2 = fx.session();
    hook_post_tool_use_sess(
        &mut sess2,
        &project_root,
        None,
        &payload_rel,
        1_700_000_002_100,
    );
    persist_scope_after_post(&fx, &sess2);
    assert_eq!(
        unresolved_violations_of(&fx),
        Vec::<Value>::new(),
        "relative tool path must resolve against payload cwd, not project_root"
    );
    let rec2 = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch2_id,
            "files_changed": [norm_path], "loc_changed": 4,
            "tests": [{"path": "Docs/AGENTS.md", "result": "pass", "command": "assert rel resolved"}]
        }),
    );
    assert_eq!(rec2["ok"], json!(true), "{rec2}");
}

#[test]
fn outside_project_quote_authorization_full_lifecycle_e2e() {
    let fx = Fx::new(
        "outside-quote-e2e",
        json!({"governance_enabled": true, "write_scope_enforce": "advisory"}),
    );
    let outside_dir = fx.home.join("outside_external");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let ext_file = outside_dir.join("Note.md");
    std::fs::write(&ext_file, b"before").unwrap();
    let ext_abs = ext_file.to_string_lossy().replace('\\', "/");
    let project_root = project_root_from_cwd(&fx.project.to_string_lossy());

    // A. 无 user_quote / 假 user_quote 声明项目外路径一律拒绝
    let no_quote = fx.call("declare_write_scope", json!({"paths": [ext_abs.clone()]}));
    assert_eq!(no_quote["ok"], json!(false), "{no_quote}");
    fx.seed_user_prompt(&fx.sid, "我授权你把它改正确");
    let bad_quote = fx.call(
        "declare_write_scope",
        json!({"paths": [ext_abs.clone()], "user_quote": "伪造的不在原话里的授权"}),
    );
    assert_eq!(bad_quote["ok"], json!(false), "{bad_quote}");

    // B. 未授权项目外写入在 strict（干净未降级态）下硬拦、在 advisory 记 out_of_scope（安全意图不减弱）
    let payload_ext = json!({
        "session_id": fx.sid, "cwd": fx.project.to_string_lossy(),
        "tool_name": "Write", "tool_input": {"path": ext_abs.clone()}
    });
    std::fs::write(
        &fx.paths.config_file,
        json!({"governance_enabled": true, "write_scope_enforce": "strict"}).to_string(),
    )
    .unwrap();
    let cfg_strict = lh_core::load_config(&fx.paths).unwrap();
    let pre_strict_unauth = hook_pre_tool_use(
        &fx.paths,
        &fx.state(),
        &fx.sid,
        &project_root,
        &cfg_strict,
        &payload_ext,
        1_700_000_010_000,
    )
    .unwrap();
    assert!(
        pre_strict_unauth.block,
        "unauthorized outside-project write must still be blocked in strict mode"
    );
    std::fs::write(
        &fx.paths.config_file,
        json!({"governance_enabled": true, "write_scope_enforce": "advisory"}).to_string(),
    )
    .unwrap();

    let cfg_adv = lh_core::load_config(&fx.paths).unwrap();
    let pre_unauth = hook_pre_tool_use(
        &fx.paths,
        &fx.state(),
        &fx.sid,
        &project_root,
        &cfg_adv,
        &payload_ext,
        1_700_000_010_500,
    )
    .unwrap();
    assert!(!pre_unauth.block);
    assert_eq!(unresolved_violations_of(&fx).len(), 1);

    // C. 先声明项目内路径，再用 extend_of + 真 user_quote 追加项目外路径（不覆盖原 scope.paths）
    let decl_in = fx.call(
        "declare_write_scope",
        json!({"paths": ["src/"], "user_quote": "我授权你把它改正确"}),
    );
    assert_eq!(decl_in["ok"], json!(true), "{decl_in}");
    let task_id = decl_in["task_id"].as_str().unwrap().to_string();
    let scope_id1 = decl_in["scope_id"].as_str().unwrap().to_string();
    let backup1 = decl_in["backup_path"].as_str().unwrap_or("").to_string();

    let ext_decl = fx.call(
        "declare_write_scope",
        json!({
            "extend_of": scope_id1, "reason": "老板明确授权修改该项目外文件",
            "paths": [ext_abs.clone()], "user_quote": "我授权你把它改正确"
        }),
    );
    assert_eq!(ext_decl["ok"], json!(true), "{ext_decl}");
    let scope_paths: Vec<String> = ext_decl["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(scope_paths.iter().any(|p| p == "src/"));
    assert!(scope_paths.iter().any(|p| p == &ext_abs));
    assert_eq!(
        ext_decl["violations"],
        json!([]),
        "historical unresolved out_of_scope must auto-resolve once path enters scope.paths: {ext_decl}"
    );
    assert_eq!(unresolved_violations_of(&fx), Vec::<Value>::new());
    let all_unresolved = read_scope(&fx.session()).unwrap().violations;
    assert!(
        all_unresolved
            .iter()
            .filter(|v| !v.resolved && v.kind == "out_of_scope")
            .collect::<Vec<_>>()
            .is_empty(),
        "no unresolved out_of_scope left in state"
    );

    // 自动备份真实覆盖项目外授权文件，且副本落在备份目录 _external/ 下而非覆盖源文件
    let effective_backup_rel = ext_decl["backup_path"].as_str().unwrap_or("").to_string();
    assert!(
        !effective_backup_rel.is_empty(),
        "prefer_vcs must produce backup_path"
    );
    let _ = backup1;
    let backup_root = fx.project.join(effective_backup_rel.trim_end_matches('/'));
    let ext_copies: Vec<PathBuf> = find_file_named(&backup_root, "Note.md")
        .into_iter()
        .filter(|p| {
            p.to_string_lossy()
                .replace('\\', "/")
                .contains("/_external/")
        })
        .collect();
    assert_eq!(
        ext_copies.len(),
        1,
        "external file must be backed up under _external/"
    );
    assert_eq!(
        std::fs::read_to_string(&ext_copies[0]).unwrap(),
        "before",
        "backup must copy source content without overwriting source"
    );
    assert_eq!(std::fs::read_to_string(&ext_file).unwrap(), "before");

    // D. begin + Pre/Post + record 全链路结清项目外授权文件
    let begin = fx.call(
        "begin_write_batch",
        json!({
            "task_id": task_id, "scope_id": ext_decl["scope_id"], "batch_index": 1,
            "estimated_files": 1, "estimated_loc": 40, "paths": [ext_abs.clone()]
        }),
    );
    assert_eq!(begin["ok"], json!(true), "{begin}");
    let batch_id = begin["batch_id"].as_str().unwrap().to_string();
    let cfg2 = lh_core::load_config(&fx.paths).unwrap();
    let pre_ok = hook_pre_tool_use(
        &fx.paths,
        &fx.state(),
        &fx.sid,
        &project_root,
        &cfg2,
        &payload_ext,
        1_700_000_020_000,
    )
    .unwrap();
    assert!(!pre_ok.block);
    std::fs::write(&ext_file, b"after").unwrap();
    let mut sess = fx.session();
    hook_post_tool_use_sess(
        &mut sess,
        &project_root,
        None,
        &payload_ext,
        1_700_000_020_100,
    );
    persist_scope_after_post(&fx, &sess);
    assert_eq!(
        unresolved_violations_of(&fx),
        Vec::<Value>::new(),
        "authorized outside write in open batch must produce zero violations"
    );

    let rec = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": task_id, "batch_id": batch_id,
            "files_changed": [ext_abs.clone()], "loc_changed": 20,
            "tests": [{"path": ext_abs.clone(), "result": "pass", "command": "assert file content == after"}]
        }),
    );
    assert_eq!(rec["ok"], json!(true), "{rec}");
    assert_eq!(std::fs::read_to_string(&ext_file).unwrap(), "after");
    assert_eq!(
        current_out_of_scope_paths(&read_scope(&fx.session()).unwrap()),
        Vec::<String>::new()
    );
}

#[test]
fn r16_f_r2_11_delete_batch_exemption_chdir_fail_closed_pre_hook() {
    use lh_core::governance::scope_state::read_scope;
    use lh_core::governance::{hook_pre_tool_use, project_root_from_cwd};
    use lh_core::load_config;
    let fx = Fx::new(
        "r16-f211-del-exempt",
        json!({"governance_enabled": true, "write_scope_enforce": "advisory", "boss_requirement_guard": false}),
    );
    std::fs::create_dir_all(fx.project.join("src")).unwrap();
    std::fs::write(fx.project.join("keep.txt"), "root keep").unwrap();
    std::fs::write(fx.project.join("src").join("keep.txt"), "src keep").unwrap();
    std::fs::create_dir_all(fx.project.join("keepdir")).unwrap();
    let q1 = "我确认删除 keep.txt";
    let q2 = "我确认删除 src/keep.txt";
    let wire_path = fx
        .home
        .join("sessions")
        .join("wd_test")
        .join("session_l10")
        .join("agents")
        .join("main")
        .join("wire.jsonl");
    let t = 1_700_000_000_000i64;
    let wlines = [
        json!({"type":"turn.prompt","agentId":"main","input":[{"type":"text","text":format!("删除 keep：{q1}")}],"origin":{"kind":"user"},"promptId":"mp_r16_f211_1","turnId":"1","trigger":"normal","time":t}).to_string(),
        json!({"type":"turn.prompt","agentId":"main","input":[{"type":"text","text":format!("删除 src keep：{q2}")}],"origin":{"kind":"user"},"promptId":"mp_r16_f211_2","turnId":"2","trigger":"normal","time":t+1}).to_string(),
    ];
    std::fs::write(&wire_path, format!("{}\n", wlines.join("\n"))).unwrap();
    let establish = |rel: &str, quote: &str, batch_index: i64| {
        let decl = fx.call(
            "declare_write_scope",
            json!({"paths": [rel], "user_quote": quote}),
        );
        assert_eq!(decl["ok"], json!(true), "declare failed: {decl}");
        let begin = fx.call("begin_write_batch", json!({
            "task_id": decl["task_id"], "scope_id": decl["scope_id"], "batch_index": batch_index,
            "estimated_files": 1, "estimated_loc": 5, "paths": [rel], "purpose": "task_product",
            "delete_confirmation_quote": quote
        }));
        assert_eq!(begin["ok"], json!(true), "begin failed: {begin}");
        begin["batch_id"].as_str().unwrap().to_string()
    };
    let b1_id = establish("keep.txt", q1, 1);
    let st1 = fx.state();
    let sc1 = read_scope(st1.sessions.get(&fx.sid).unwrap()).unwrap();
    assert!(
        sc1.batches
            .iter()
            .any(|b| b.batch_id == b1_id && b.delete_confirmed && b.status == "open")
    );
    let run_pre = |cmd: &str| {
        let st = fx.state();
        let cfg = load_config(&fx.paths).unwrap();
        let root = project_root_from_cwd(&fx.project.to_string_lossy());
        let payload = json!({"hook_event_name":"PreToolUse","session_id":fx.sid,"cwd":fx.project.to_string_lossy().to_string(),"tool_name":"Bash","tool_input":{"command":cmd}});
        hook_pre_tool_use(
            &fx.paths,
            &st,
            &fx.sid,
            &root,
            &cfg,
            &payload,
            lh_core::time_util::now_ms(),
        )
        .unwrap()
    };
    let chdir_del: [&str; 31] = [
        "env -C src rm keep.txt",
        "env -C src rm ./keep.txt",
        "env --chdir=src rm keep.txt",
        "env --chdir src rm keep.txt",
        "env --ch src rm keep.txt",
        "env --ch=src rm keep.txt",
        "env --c src rm keep.txt",
        "env -Csrc rm keep.txt",
        "env -iC src rm keep.txt",
        "env -vC src rm keep.txt",
        "env -ivC src rm keep.txt",
        "env -vC . rm keep.txt",
        "env -C . rm keep.txt",
        "env -C. rm keep.txt",
        "env -u HOME -C src rm keep.txt",
        "env -C src -u HOME rm keep.txt",
        "env -C src FOO=1 rm keep.txt",
        "env --uns HOME -C src rm keep.txt",
        "env -C src rm -f keep.txt",
        "env -C a -C b rm keep.txt",
        "env -i env -C src rm keep.txt",
        "command env -C src rm keep.txt",
        "git -C src clean -fd keep.txt",
        "git -C src clean -f keep.txt",
        "git -Csrc clean -fd keep.txt",
        "git -c k=v -C src clean -fd keep.txt",
        "env -C src git clean -fd keep.txt",
        "env -iC src git clean -fd keep.txt",
        "env -C src rmdir keepdir",
        "env -C src find keepdir -delete",
        "env -C src rm -rf keepdir",
    ];
    assert!(chdir_del.len() >= 25);
    for cmd in chdir_del {
        let pre = run_pre(cmd);
        assert!(
            pre.block && pre.stdout.is_empty(),
            "chdir delete form must block exit-2-equivalent (no exemption, empty stdout): {cmd} stderr={}",
            pre.stderr
        );
        assert!(
            pre.stderr.contains("delete_non_temp"),
            "block must be delete_non_temp: {cmd} stderr={}",
            pre.stderr
        );
    }
    for cmd in ["env -C src git push", "git -C src push"] {
        let pre = run_pre(cmd);
        assert!(
            pre.block && pre.stdout.is_empty(),
            "git_push deny unchanged under chdir: {cmd}"
        );
    }
    for cmd in [
        "rm keep.txt",
        "env -i rm keep.txt",
        "env -uC rm keep.txt",
        "env -iuC rm keep.txt",
        "env -u HOME rm keep.txt",
        "env -- rm keep.txt",
        "env --unset=C rm keep.txt",
        "git -c k=v clean -fd keep.txt",
        "git clean -fd keep.txt",
    ] {
        let pre = run_pre(cmd);
        assert!(
            !pre.block && pre.stdout.is_empty(),
            "legal declared-target exemption must stay allowed: {cmd} stderr={}",
            pre.stderr
        );
    }
    for cmd in [
        "env -C src echo hi",
        "env -C src git status",
        "env -iC src echo hi",
        "git -C src status",
        "git -C src diff --stat",
    ] {
        let pre = run_pre(cmd);
        assert!(
            !pre.block && pre.stdout.is_empty(),
            "safe non-delete chdir command must stay exit0-equivalent even with batch: {cmd}"
        );
    }
    let undeclared = run_pre("rm src/keep.txt");
    assert!(
        undeclared.block && undeclared.stdout.is_empty(),
        "under batch1-only, rm src/keep.txt is undeclared and must block"
    );
    let _b2_id = establish("src/keep.txt", q2, 2);
    let src_ok = run_pre("rm src/keep.txt");
    assert!(
        !src_ok.block && src_ok.stdout.is_empty(),
        "rm src/keep.txt exempt under its own declared batch: {}",
        src_ok.stderr
    );
    let root_still_ok = run_pre("rm keep.txt");
    assert!(
        !root_still_ok.block && root_still_ok.stdout.is_empty(),
        "rm keep.txt still exempt under batch1"
    );
}

// ================================================================ dialogue_mode A/B

#[test]
fn dialogue_mode_persists_in_intent_and_rejects_invalid_value() {
    let fx = Fx::new("icg-dialogue-persist", json!({}));

    // 模式B complete+continue 须 refined_requirement；dialogue_mode 落到 state.intent.dialogue_mode
    let mut b = complete_continue();
    b["dialogue_mode"] = json!("B");
    b["refined_requirement"] = json!("补全后的完整要求：产出报告并附验证记录");
    let resp_b = fx.review(b);
    assert_eq!(resp_b["ok"], json!(true), "{resp_b}");
    assert_eq!(resp_b["gate"], json!("complete"), "{resp_b}");
    let intent = fx.intent().expect("intent object");
    assert_intent_whitelist(&intent);
    assert_eq!(intent["dialogue_mode"], json!("B"));
    assert_eq!(intent["gate"], json!("complete"));

    // 模式A 纯问答：complete+continue 直接放行，无需 refined_requirement
    let mut a = complete_continue();
    a["dialogue_mode"] = json!("A");
    let resp_a = fx.review(a);
    assert_eq!(resp_a["ok"], json!(true), "{resp_a}");
    assert_eq!(resp_a["gate"], json!("complete"), "{resp_a}");
    assert_eq!(fx.intent().unwrap()["dialogue_mode"], json!("A"));

    // 非法 dialogue_mode 被拒且不覆盖上次成功写入的状态
    let mut bad = complete_continue();
    bad["dialogue_mode"] = json!("C");
    let resp_bad = fx.review(bad);
    assert_eq!(resp_bad["ok"], json!(false), "{resp_bad}");
    assert!(
        resp_bad["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("dialogue_mode"),
        "{resp_bad}"
    );
    assert_eq!(
        fx.intent().unwrap()["dialogue_mode"],
        json!("A"),
        "rejected review must not overwrite previous dialogue_mode"
    );

    // 数字类型同样报错
    let mut wrong_type = complete_continue();
    wrong_type["dialogue_mode"] = json!(1);
    let resp_type = fx.review(wrong_type);
    assert_eq!(resp_type["ok"], json!(false), "{resp_type}");
    assert!(
        resp_type["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("dialogue_mode"),
        "{resp_type}"
    );
}

#[test]
fn dialogue_mode_b_quality_risk_requires_adjudication_and_hard_stops() {
    let fx = Fx::new("icg-dialogue-quality", json!({}));

    // quality_risk 不得 continue（即使带 refined_requirement）
    let mut cont = complete_continue();
    cont["classification"] = json!("quality_risk");
    cont["dialogue_mode"] = json!("B");
    cont["refined_requirement"] = json!("重做");
    let r = fx.review(cont);
    assert_eq!(r["ok"], json!(false), "{r}");
    assert_eq!(r["gate"], json!("hard_stop"), "{r}");
    assert!(
        r["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("不得 continue"),
        "{r}"
    );

    // 模式B stop 缺 adjudication 被拒（停下时必须给问题点、意见与选项）
    let stop = json!({
        "classification": "quality_risk",
        "decision": "stop",
        "dialogue_mode": "B",
        "explicit_constraints": [],
        "preserved_verbatim": [],
        "tasks": tasks_one(),
    });
    let r = fx.review(stop.clone());
    assert_eq!(r["ok"], json!(false), "{r}");
    assert!(
        r["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("adjudication"),
        "{r}"
    );

    // adjudication 不完整（recommendation 空白 / options 含空白项）被拒
    let mut blank_rec = stop.clone();
    blank_rec["adjudication"] =
        json!({"issue": "品质风险", "recommendation": "  ", "options": ["方案一"]});
    let r = fx.review(blank_rec);
    assert_eq!(r["ok"], json!(false), "{r}");
    let mut blank_opt = stop.clone();
    blank_opt["adjudication"] =
        json!({"issue": "品质风险", "recommendation": "建议先确认", "options": ["方案一", " "]});
    let r = fx.review(blank_opt);
    assert_eq!(r["ok"], json!(false), "{r}");

    // 完整 adjudication -> hard_stop，且落库 gate/ dialogue_mode
    let mut ok_stop = stop;
    ok_stop["adjudication"] = json!({
        "issue": "按当前理解执行会导致产出品质差",
        "recommendation": "建议先按方案一执行并保留回滚点",
        "options": ["方案一：先做最小实现", "方案二：暂停等补充材料"],
    });
    let r = fx.review(ok_stop);
    assert_eq!(r["ok"], json!(true), "{r}");
    assert_eq!(r["gate"], json!("hard_stop"), "{r}");
    let intent = fx.intent().expect("intent object");
    assert_intent_whitelist(&intent);
    assert_eq!(intent["gate"], json!("hard_stop"));
    assert_eq!(intent["dialogue_mode"], json!("B"));
}

#[test]
fn dialogue_mode_omitted_old_quality_risk_still_stops_only() {
    let fx = Fx::new("icg-quality-legacy", json!({}));

    // 旧口径（省略 dialogue_mode）：quality_risk 只能 stop，且 stop 不要求 adjudication
    let mut cont = complete_continue();
    cont["classification"] = json!("quality_risk");
    let r = fx.review(cont);
    assert_eq!(r["ok"], json!(false), "{r}");
    assert_eq!(r["gate"], json!("hard_stop"), "{r}");
    assert!(
        r["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("quality_risk 类只能 stop"),
        "{r}"
    );

    let stop = json!({
        "classification": "quality_risk",
        "decision": "stop",
        "explicit_constraints": [],
        "preserved_verbatim": [],
        "tasks": tasks_one(),
    });
    let r = fx.review(stop);
    assert_eq!(r["ok"], json!(true), "{r}");
    assert_eq!(r["gate"], json!("hard_stop"), "{r}");
    let intent = fx.intent().expect("intent object");
    assert!(
        !intent.contains_key("dialogue_mode"),
        "omitted dialogue_mode must not be persisted: {intent:?}"
    );
}

#[test]
fn dialogue_mode_b_material_gap_continue_self_fills_even_in_ask_config() {
    let fx = Fx::new("icg-dialogue-fill", json!({}));

    let fill = json!({
        "classification": "material_gap",
        "decision": "continue",
        "dialogue_mode": "B",
        "gaps": [{"code": "G-TARGET", "detail": "产出物形态未说明"}],
        "assumptions": [{
            "id": "A1",
            "text": "默认产出 Markdown 报告",
            "basis": "参考历史交付习惯",
            "impact_if_wrong": "改格式重交付",
        }],
        "refined_requirement": "按补全后的完整要求产出 Markdown 报告并附验证记录",
        "explicit_constraints": [],
        "preserved_verbatim": [],
        "tasks": tasks_one(),
    });

    // ask 配置下模式B material_gap+continue 带完整 assumptions+refined_requirement 放行 self_fill_continue
    let r = fx.review(fill.clone());
    assert_eq!(r["ok"], json!(true), "{r}");
    assert_eq!(r["gate"], json!("self_fill_continue"), "{r}");

    // 缺 refined_requirement 被拒
    let mut no_refined = fill.clone();
    no_refined["refined_requirement"] = json!("   ");
    let r = fx.review(no_refined);
    assert_eq!(r["ok"], json!(false), "{r}");
    assert!(
        r["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("refined_requirement"),
        "{r}"
    );

    // 缺 assumptions 被拒
    let mut no_assumptions = fill.clone();
    no_assumptions["assumptions"] = json!([]);
    let r = fx.review(no_assumptions);
    assert_eq!(r["ok"], json!(false), "{r}");
    assert!(
        r["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("assumptions"),
        "{r}"
    );

    // G-CONFIRM 在模式B 不得 continue（需确认走 ask）
    let mut confirm = fill.clone();
    confirm["gaps"] = json!([{"code": "G-CONFIRM", "detail": "补全版待确认"}]);
    let r = fx.review(confirm);
    assert_eq!(r["ok"], json!(false), "{r}");
    assert!(
        r["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("G-CONFIRM"),
        "{r}"
    );

    // 模式A 纯问答不允许 material_gap
    let mut a = complete_continue();
    a["dialogue_mode"] = json!("A");
    a["classification"] = json!("material_gap");
    a["gaps"] = json!([{"code": "G-TARGET", "detail": "产出物形态未说明"}]);
    let r = fx.review(a);
    assert_eq!(r["ok"], json!(false), "{r}");
    assert!(
        r["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("模式A"),
        "{r}"
    );
}
