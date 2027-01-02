use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::governance::hook::message_text_of;
use lh_core::governance::hook::{INDUCTION_FAILED_REMINDER, INTENT_GATE_REMINDER};
use lh_core::{Paths, UpdateOptions, load_state, update_state};
use lh_hook::run_hook;
use serde_json::{Value, json};

const SID: &str = "session_ind_repro";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct TempDir(PathBuf);
static SEED: AtomicU64 = AtomicU64::new(0);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEED.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-ups-delivery-{tag}-{}-{stamp}-{n}",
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

struct GovHome {
    _tmp: TempDir,
    paths: Paths,
    project_str: String,
}

impl GovHome {
    fn new(tag: &str, mut cfg_extra: Value) -> Self {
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
            "threshold": 0.99, "reminder_step_pct": 5.0,
        });
        if let Some(obj) = cfg_extra.as_object_mut() {
            let base = cfg.as_object_mut().unwrap();
            for (k, v) in obj.iter() {
                base.insert(k.clone(), v.clone());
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
        let now = now_ms();

        let sdir = home.join("sessions").join("wd_test").join(SID);
        std::fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
        std::fs::write(
            sdir.join("state.json"),
            json!({"id":SID,"cwd":project_str,"createdAt":now,"updatedAt":now}).to_string(),
        )
        .unwrap();
        std::fs::write(
            sdir.join("agents").join("main").join("wire.jsonl"),
            format!(
                "{}\n{}\n",
                json!({"type":"llm.request","modelAlias":"test/model","time":now - 100}),
                json!({"type":"token_counting.measured","tokens":1000,"time":now})
            ),
        )
        .unwrap();

        let p2 = paths.clone();
        let prj = project_str.clone();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            lh_core::register_session(s, &p2, SID, Some(&prj), "session-start", "disk", now)
                .unwrap();
            if let Some(sess) = s.sessions.get_mut(SID) {
                sess.set_extra("id_announced", Value::Bool(true));
            }
        })
        .unwrap()
        .unwrap();

        Self {
            _tmp: tmp,
            paths,
            project_str,
        }
    }

    fn extra_obj(&self, key: &str) -> Value {
        load_state(&self.paths)
            .ok()
            .and_then(|st| st.sessions.get(SID).and_then(|s| s.get_extra(key)).cloned())
            .unwrap_or(Value::Null)
    }

    fn patch_sess<F: FnOnce(&mut lh_core::Session)>(&self, f: F) {
        update_state(&self.paths, &UpdateOptions::default(), |s| {
            if let Some(sess) = s.sessions.get_mut(SID) {
                f(sess);
            }
        })
        .unwrap();
    }

    fn ups_payload(&self, prompt: Value, is_steer: bool) -> Value {
        json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": SID,
            "cwd": self.project_str,
            "prompt": prompt,
            "is_steer": is_steer,
        })
    }

    fn stop(&self) -> lh_hook::HookOutcome {
        run_hook(
            "stop",
            &json!({"hook_event_name":"Stop","session_id":SID,"cwd":self.project_str}),
            &self.paths,
            now_ms(),
        )
    }
}

fn long_text() -> String {
    let line = "这是一条很长的需求说明，包含多个约束、交付标准与验收条件，需要逐条归纳。";
    let mut text = String::new();
    for i in 0..10 {
        text.push_str(line);
        if i < 9 {
            text.push_str(&format!("分段{i}\n"));
        }
    }
    text
}

// ---------------------------------------------------------------- collected ind (original assertions preserved)

#[test]
fn r_ind_hook_01_host_array_prompt_triggers_induction() {
    let h = GovHome::new("ind-arr", json!({}));
    let text = long_text();
    let char_len = text.chars().count();
    let newlines = text.chars().filter(|c| *c == '\n').count();
    assert!(
        char_len >= 300 && newlines >= 3,
        "fixture long text meets 09:1360 thresholds"
    );

    let payload = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": SID,
        "cwd": h.project_str,
        "prompt": [{"type": "text", "text": text}],
        "is_steer": false,
    });
    let out = run_hook("user-prompt-submit", &payload, &h.paths, now_ms());
    let induction = h.extra_obj("induction");
    let has_reminder = out.stdout.contains("长需求：先归纳");
    let prompted = induction
        .get("prompted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    assert!(
        has_reminder && prompted,
        "host array prompt with >300 chars and >=3 newlines must trigger INDUCTION_REMINDER and set prompted=true; got stdout={:?} prompted={prompted}",
        out.stdout
    );
}

#[test]
fn r_ind_hook_02_string_prompt_control_triggers_induction() {
    let h = GovHome::new("ind-str", json!({}));
    let text = long_text();
    let payload = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": SID,
        "cwd": h.project_str,
        "prompt": text,
        "is_steer": false,
    });
    let out = run_hook("user-prompt-submit", &payload, &h.paths, now_ms());
    let induction = h.extra_obj("induction");
    let has_reminder = out.stdout.contains("长需求：先归纳");
    let prompted = induction
        .get("prompted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    assert!(
        has_reminder && prompted,
        "control: string prompt with same text must trigger INDUCTION_REMINDER"
    );
}

#[test]
fn r_ind_hook_03_self_fill_config_string_prompt_still_triggers_induction() {
    let h = GovHome::new("ind-sf", json!({"intent_gate": "self_fill"}));
    let text = long_text();
    let payload = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": SID,
        "cwd": h.project_str,
        "prompt": text,
        "is_steer": false,
    });
    let out = run_hook("user-prompt-submit", &payload, &h.paths, now_ms());
    let induction = h.extra_obj("induction");
    let has_reminder = out.stdout.contains("长需求：先归纳");
    let prompted = induction
        .get("prompted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    assert!(
        has_reminder && prompted,
        "induction reminder has no self_fill exemption"
    );
}

// ---------------------------------------------------------------- expanded UPS / prompt-shape / §3.8 delivery rules

#[test]
fn message_text_of_shapes_matrix() {
    assert_eq!(
        message_text_of(&json!({"prompt": "abc"})),
        Some("abc".to_string())
    );
    assert_eq!(
        message_text_of(&json!({"prompt": ["a", "b"]})),
        Some("a\nb".to_string())
    );
    assert_eq!(
        message_text_of(
            &json!({"prompt": [{"type": "text", "text": "t1"}, {"type": "text", "text": "t2"}]})
        ),
        Some("t1\nt2".to_string())
    );
    assert_eq!(
        message_text_of(&json!({"prompt": [
            {"type": "image", "url": "x"},
            {"type": "text", "text": ""},
            {"type": "text", "text": "real"},
            123
        ]})),
        Some("real".to_string())
    );
    assert_eq!(
        message_text_of(
            &json!({"input_data": {"prompt": [{"text": "nested1"}, {"text": "nested2"}]}})
        ),
        Some("nested1\nnested2".to_string())
    );
    assert_eq!(
        message_text_of(&json!({"inputData": {"prompt": ["in1", "in2"]}})),
        Some("in1\nin2".to_string())
    );
    assert_eq!(
        message_text_of(&json!({"inputData": {"message": ["m1", "m2"]}})),
        Some("m1\nm2".to_string())
    );
    // Direct prompt beats input_data prompt and message.
    assert_eq!(
        message_text_of(
            &json!({"prompt": "direct", "input_data": {"prompt": "nested"}, "message": "msg"})
        ),
        Some("direct".to_string())
    );
    assert_eq!(message_text_of(&json!({})), None);
    assert_eq!(message_text_of(&json!({"prompt": []})), None);
    assert_eq!(
        message_text_of(&json!({"prompt": [{"type": "image"}]})),
        None
    );
}

#[test]
fn steer_and_hook_and_notification_prefixes_do_not_trigger_ups_reminders() {
    let h = GovHome::new("ups-excl", json!({}));
    let long = long_text();
    let steer_out = run_hook(
        "user-prompt-submit",
        &h.ups_payload(json!(long), true),
        &h.paths,
        now_ms(),
    );
    assert_eq!(steer_out.exit_code, 0);
    assert!(
        steer_out.stdout.is_empty(),
        "steer payload triggers no reminders: {}",
        steer_out.stdout
    );
    assert_eq!(h.extra_obj("induction"), Value::Null);

    for prefix in [
        "【灯塔自动提醒 · 非用户输入】",
        "<hook_result",
        "<notification",
    ] {
        let txt = format!("{prefix}\n{long}");
        let o = run_hook(
            "user-prompt-submit",
            &h.ups_payload(json!(txt), false),
            &h.paths,
            now_ms(),
        );
        assert!(
            !o.stdout.contains("意图闸提醒") && !o.stdout.contains("长需求：先归纳"),
            "prefix {prefix} must not trigger intent/induction reminder: {}",
            o.stdout
        );
    }
    // Also generic 自动提醒 prefix without exact suffix and task-notification style
    let o2 = run_hook(
        "user-prompt-submit",
        &h.ups_payload(json!(format!("【灯塔自动提醒】\n{long}")), false),
        &h.paths,
        now_ms(),
    );
    assert!(!o2.stdout.contains("意图闸提醒") && !o2.stdout.contains("长需求：先归纳"));
}

#[test]
fn intent_reminder_every_real_message_including_self_fill_and_off_silent_and_no_field_pollution() {
    // self_fill (session mode with updated_at=1 seed) gets intent reminder without touching intent.updated_at or intent_prompted.
    let h_sf = GovHome::new("ups-sf", json!({}));
    h_sf.patch_sess(|sess| {
        sess.set_extra(
            "intent",
            json!({"mode": "self_fill", "updated_at": 1, "gate": "complete"}),
        );
    });
    let o_sf = run_hook(
        "user-prompt-submit",
        &h_sf.ups_payload(json!("正常短输入"), false),
        &h_sf.paths,
        now_ms(),
    );
    assert!(
        o_sf.stdout.contains(INTENT_GATE_REMINDER),
        "self_fill gets INTENT_GATE_REMINDER: {}",
        o_sf.stdout
    );
    for token in [
        "用户表达可能不完整/有省略",
        "dialogue_mode",
        "complete+continue",
        "空 gaps",
        "refined_requirement",
        "assumptions",
        "quality_risk",
        "adjudication",
        "G-CONFIRM",
        "record_intent_review",
        "write_scope",
        "begin_write_batch",
        "record_scope_evidence",
        "补全不得违背原意",
    ] {
        assert!(
            o_sf.stdout.contains(token),
            "intent reminder missing element {token}"
        );
    }
    let intent_sf = h_sf.extra_obj("intent");
    assert_eq!(
        intent_sf["updated_at"],
        json!(1),
        "intent reminder did not touch intent.updated_at"
    );
    assert!(intent_sf.get("intent_prompted").is_none());

    // 3 consecutive real user messages all inject reminder; state intent has no intent_prompted.
    let h3 = GovHome::new("ups-3", json!({}));
    for i in 0..3 {
        let o = run_hook(
            "user-prompt-submit",
            &h3.ups_payload(json!(format!("第{i}条真实消息")), false),
            &h3.paths,
            now_ms(),
        );
        assert_eq!(o.exit_code, 0);
        assert!(
            o.stdout.contains(INTENT_GATE_REMINDER) && o.stdout.contains("record_intent_review")
        );
    }
    let intent3 = h3.extra_obj("intent");
    assert!(intent3.get("intent_prompted").is_none());
    assert!(
        intent3.get("updated_at").is_none(),
        "no review and no flag touch updated_at -> updated_at absent"
    );

    // off config: neither intent reminder nor missing-gate reminder.
    let h_off = GovHome::new("ups-off", json!({"intent_gate": "off"}));
    let o_off = run_hook(
        "user-prompt-submit",
        &h_off.ups_payload(json!("hi"), false),
        &h_off.paths,
        now_ms(),
    );
    assert!(
        o_off.stdout.is_empty(),
        "off UPS silent on governance reminders: {}",
        o_off.stdout
    );
}

#[test]
fn missing_gate_and_induction_failed_delivered_once_via_ups_not_stop_and_steer_does_not_consume() {
    let h = GovHome::new("ups-missing", json!({}));
    // 1) Missing gate: Stop silent, flag stays absent/false; steer UPS does not deliver or consume; next real UPS delivers once.
    let s1 = h.stop();
    assert_eq!(s1.exit_code, 0);
    assert!(s1.stdout.is_empty() && s1.stderr.is_empty());
    assert_ne!(
        h.extra_obj("intent")
            .get("intent_missing_notified")
            .cloned(),
        Some(json!(true))
    );

    let steer_ups = run_hook(
        "user-prompt-submit",
        &h.ups_payload(json!("steer text"), true),
        &h.paths,
        now_ms(),
    );
    assert!(!steer_ups.stdout.contains("未过意图闸"));
    assert_ne!(
        h.extra_obj("intent")
            .get("intent_missing_notified")
            .cloned(),
        Some(json!(true))
    );

    let u1 = run_hook(
        "user-prompt-submit",
        &h.ups_payload(json!("真实用户消息1"), false),
        &h.paths,
        now_ms(),
    );
    assert_eq!(u1.exit_code, 0);
    assert!(u1.stdout.contains("未过意图闸") && u1.stdout.contains("record_intent_review"));
    assert_eq!(
        h.extra_obj("intent")["intent_missing_notified"],
        json!(true)
    );
    let u2 = run_hook(
        "user-prompt-submit",
        &h.ups_payload(json!("真实用户消息2"), false),
        &h.paths,
        now_ms(),
    );
    assert!(!u2.stdout.contains("未过意图闸"));
    assert!(
        u2.stdout.contains("意图闸提醒"),
        "INTENT_GATE_REMINDER still delivered alongside: {}",
        u2.stdout
    );

    // self_fill mode never emits missing-gate reminder even if flag false.
    let h_sf = GovHome::new("ups-missing-sf", json!({"intent_gate": "self_fill"}));
    let sf_ups = run_hook(
        "user-prompt-submit",
        &h_sf.ups_payload(json!("消息"), false),
        &h_sf.paths,
        now_ms(),
    );
    assert!(!sf_ups.stdout.contains("未过意图闸"));

    // 2) induction_failed=true: Stop does not emit or clear; steer UPS does not consume; real UPS emits once & clears; then cleared.
    let h_ind = GovHome::new("ups-indfail", json!({}));
    h_ind.patch_sess(|sess| sess.set_extra("induction_failed", json!(true)));
    let is1 = h_ind.stop();
    assert_eq!(is1.exit_code, 0);
    assert!(is1.stdout.is_empty());
    assert_eq!(h_ind.extra_obj("induction_failed"), json!(true));

    let st_ups = run_hook(
        "user-prompt-submit",
        &h_ind.ups_payload(json!("steer"), true),
        &h_ind.paths,
        now_ms(),
    );
    assert!(!st_ups.stdout.contains(INDUCTION_FAILED_REMINDER));
    assert_eq!(h_ind.extra_obj("induction_failed"), json!(true));

    let iu1 = run_hook(
        "user-prompt-submit",
        &h_ind.ups_payload(json!("真实用户输入"), false),
        &h_ind.paths,
        now_ms(),
    );
    assert!(
        iu1.stdout.contains(INDUCTION_FAILED_REMINDER)
            && iu1.stdout.contains("record_task_induction")
    );
    assert_eq!(h_ind.extra_obj("induction_failed"), json!(false));
    let iu2 = run_hook(
        "user-prompt-submit",
        &h_ind.ups_payload(json!("再输入"), false),
        &h_ind.paths,
        now_ms(),
    );
    assert!(!iu2.stdout.contains("record_task_induction") && !iu2.stdout.contains("ok:false"));

    // 3) hard_stop regression still exit 2 with block stderr and empty stdout; second Stop same turn exit 0 silent.
    let h_hs = GovHome::new("ups-hardstop", json!({}));
    h_hs.patch_sess(|sess| {
        sess.set_extra(
            "intent",
            json!({"gate": "hard_stop", "stop_blocked_once": false}),
        );
    });
    let hs1 = h_hs.stop();
    assert_eq!(hs1.exit_code, 2);
    assert!(hs1.stderr.contains("hard_stop") && hs1.stdout.is_empty());
    let hs2 = h_hs.stop();
    assert_eq!(hs2.exit_code, 0);
    assert!(hs2.stdout.is_empty() && hs2.stderr.is_empty());
}
