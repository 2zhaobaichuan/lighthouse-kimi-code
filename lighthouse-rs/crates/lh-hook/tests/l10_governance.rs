mod support;

use serde_json::{Value, json};
use support::*;

const SID: &str = "session_gov";

fn gov_home(tag: &str, mut cfg: Value) -> (TempHome, String) {
    let home = TempHome::new(tag);
    write_text(&home.path().join("config.toml"), CONFIG_TOML);
    if !cfg.is_object() {
        cfg = json!({});
    }
    let obj = cfg.as_object_mut().unwrap();
    if !obj.contains_key("launch") {
        obj.insert("launch".into(), json!("none"));
    }
    write_json(&home.config_path(), &cfg);
    let project = home.path().join("project");
    std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
    write_text(&project.join(".lighthouse").join("enabled"), "");
    write_text(
        &project.join(lh_core::ARCHIVE_FILENAME),
        "# 测试档案\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- 阶段目标：完成 A 后暂停\n\n## 四 进度快照\n### 下一步\n- 继续 B\n",
    );
    let project_s = project.to_string_lossy().to_string();
    mk_session(&home, SID, &project_s, Some(1000));
    let paths = home.paths();
    home.update_state(|s| {
        lh_core::register_session(
            s,
            &paths,
            SID,
            Some(&project_s),
            "session-start",
            "disk",
            now_ms(),
        )
        .unwrap();
    });
    (home, project_s)
}

fn run_hook(home: &TempHome, channel: &str, payload: &Value) -> HookRun {
    home.run_hook_env(channel, payload, &[("LIGHTHOUSE_NO_CLIPBOARD", "1")])
}

fn seeded_intent(home: &TempHome, intent: Value) {
    home.update_state(|s| {
        if let Some(sess) = s.sessions.get_mut(SID) {
            sess.set_extra("intent", intent.clone());
        }
    });
}

fn state_intent(home: &TempHome) -> Value {
    home.state()
        .sessions
        .get(SID)
        .and_then(|s| s.get_extra("intent"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn state_scope(home: &TempHome) -> Value {
    home.state()
        .sessions
        .get(SID)
        .and_then(|s| s.get_extra("scope"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn long_message() -> String {
    let line = "这是一条很长的需求说明，包含多个约束、交付标准与验收条件，需要逐条归纳。";
    let mut text = String::new();
    for i in 0..10 {
        text.push_str(line);
        if i < 9 {
            text.push_str(&format!("分段{i}\n"));
        }
    }
    assert!(text.chars().filter(|c| *c == '\n').count() >= 3);
    assert!(text.chars().count() >= 300);
    text
}

fn call_core(home: &TempHome, name: &str, args: Value) -> Value {
    let name_val = Value::String(name.to_string());
    lh_core::tools::dispatch_tool(&home.paths(), Some(&name_val), &args).expect("tool call")
}

// ---------------------------------------------------------------- §11.9 (1)

#[test]
fn user_prompt_intent_reminder_every_prompt_and_no_intent_prompted() {
    let (home, project) = gov_home("gov-up1", json!({}));
    for i in 0..5 {
        let run = run_hook(
            &home,
            "user-prompt-submit",
            &json!({"session_id": SID, "cwd": project, "prompt": format!("第{i}条真实用户消息")}),
        );
        assert_eq!(run.status, 0, "run {i}");
        assert!(
            run.stdout.contains("意图闸提醒") && run.stdout.contains("record_intent_review"),
            "every real user prompt must inject intent reminder (run {i}): {}",
            run.stdout
        );
        if i == 0 {
            assert!(
                run.stdout.contains("未过意图闸"),
                "first UPS补投 missing gate once: {}",
                run.stdout
            );
        } else {
            assert!(
                !run.stdout.contains("未过意图闸"),
                "missing gate not repeated at run {i}: {}",
                run.stdout
            );
        }
    }
    let intent = state_intent(&home);
    assert!(
        !intent
            .as_object()
            .map(|o| o.contains_key("intent_prompted"))
            .unwrap_or(false),
        "intent_prompted field must never be persisted: {intent}"
    );
    assert_eq!(intent["intent_missing_notified"], json!(true));
    if let Some(obj) = intent.as_object() {
        for key in obj.keys() {
            assert!(
                lh_core::governance::scope_state::INTENT_FIELDS.contains(&key.as_str()),
                "unexpected intent key {key}"
            );
        }
    }
}

#[test]
fn user_prompt_intent_reminder_still_injected_when_reviewed_this_turn() {
    let (home, project) = gov_home("gov-up-review", json!({}));
    let now = now_ms();
    home.update_state(|s| {
        if let Some(sess) = s.sessions.get_mut(SID) {
            sess.set_extra("last_user_prompt_at", json!(now));
            sess.set_extra(
                "intent",
                json!({"gate": "complete", "updated_at": now + 60_000}),
            );
        }
    });
    let run = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": project, "prompt": "短消息"}),
    );
    assert_eq!(run.status, 0);
    assert!(
        run.stdout.contains("意图闸提醒") && run.stdout.contains("record_intent_review"),
        "reviewed-this-turn must still receive intent reminder per D3: {}",
        run.stdout
    );
    let intent = state_intent(&home);
    assert_eq!(
        intent["updated_at"],
        json!(now + 60_000),
        "reminder must not touch intent.updated_at"
    );
    assert!(intent.get("intent_prompted").is_none());
}

// ---------------------------------------------------------------- §11.9 (2)(3) ICG-9/10

#[test]
fn stop_hard_stop_blocks_once_then_user_prompt_resets() {
    let (home, _project) = gov_home("gov-stop1", json!({}));
    seeded_intent(
        &home,
        json!({"gate": "hard_stop", "stop_blocked_once": false,
               "intent_missing_notified": true, "asks_remaining": {}, "updated_at": 1}),
    );
    let s1 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(s1.status, 2, "stderr={}", s1.stderr);
    assert!(
        s1.stderr.contains("已判定 hard_stop，必须向用户说明并停下"),
        "stderr={}",
        s1.stderr
    );
    assert!(
        s1.stderr
            .contains("说明时讲清问题点、你的意见与建议选项，供用户裁决"),
        "hard_stop must tell the model to present problems, opinion and options: stderr={}",
        s1.stderr
    );
    assert_eq!(state_intent(&home)["stop_blocked_once"], json!(true));
    let s2 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(
        s2.status, 0,
        "second stop stderr={} stdout={}",
        s2.stderr, s2.stdout
    );
    let s3 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(s3.status, 0);

    // user-prompt-submit resets stop_blocked_once, so the next Stop blocks once again
    let up = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": _project, "prompt": "继续"}),
    );
    assert_eq!(up.status, 0);
    assert_eq!(state_intent(&home)["stop_blocked_once"], json!(false));
    let s4 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(s4.status, 2, "stderr={}", s4.stderr);
    assert!(s4.stderr.contains("已判定 hard_stop，必须向用户说明并停下"));
    let s5 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(s5.status, 0);
}

#[test]
fn self_fill_injects_intent_reminder_off_silent_and_self_fill_keeps_hard_stop() {
    let (home_sf, project_sf) = gov_home("gov-sf", json!({}));
    seeded_intent(
        &home_sf,
        json!({"mode": "self_fill", "updated_at": 1,
               "gate": "hard_stop", "stop_blocked_once": false, "intent_missing_notified": true,
               "asks_remaining": {}}),
    );
    for _ in 0..5 {
        let run = run_hook(
            &home_sf,
            "user-prompt-submit",
            &json!({"session_id": SID, "cwd": project_sf, "prompt": "短消息"}),
        );
        assert!(
            run.stdout.contains("意图闸提醒") && run.stdout.contains("record_intent_review"),
            "self_fill must inject intent reminder: {}",
            run.stdout
        );
        assert!(!run.stdout.contains("未过意图闸"));
    }
    // self_fill does not exempt hard_stop
    let stop = run_hook(&home_sf, "stop", &json!({"session_id": SID}));
    assert_eq!(stop.status, 2, "self_fill hard_stop stderr={}", stop.stderr);
    assert!(
        stop.stderr
            .contains("已判定 hard_stop，必须向用户说明并停下")
    );

    // config intent_gate=off: zero reminders, hard_stop not blocked
    let (home_off, project_off) = gov_home("gov-off", json!({"intent_gate": "off"}));
    for _ in 0..5 {
        let run = run_hook(
            &home_off,
            "user-prompt-submit",
            &json!({"session_id": SID, "cwd": project_off, "prompt": "短消息"}),
        );
        assert!(
            !run.stdout.contains("意图闸提醒")
                && !run.stdout.contains("未过意图闸")
                && !run.stdout.contains("长需求：先归纳"),
            "off UPS must have zero governance reminders (activation message on 1st prompt is core): {}",
            run.stdout
        );
    }
    let sixth_off = run_hook(
        &home_off,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": project_off, "prompt": "第六句"}),
    );
    assert!(
        sixth_off.stdout.is_empty() && sixth_off.stderr.is_empty(),
        "after id_announced off UPS fully silent"
    );
    seeded_intent(
        &home_off,
        json!({"gate": "hard_stop", "stop_blocked_once": false,
               "intent_missing_notified": true, "asks_remaining": {}, "updated_at": 1}),
    );
    let stop = run_hook(&home_off, "stop", &json!({"session_id": SID}));
    assert_eq!(stop.status, 0, "off stop stderr={}", stop.stderr);
    assert!(
        !stop.stderr.contains("已判定 hard_stop"),
        "stderr={}",
        stop.stderr
    );
    assert!(
        !stop.stdout.contains("未过意图闸"),
        "stdout={}",
        stop.stdout
    );
}

// ---------------------------------------------------------------- §11.9 (4)

#[test]
fn induction_reminder_long_message_once_and_thresholds() {
    let (home, project) = gov_home("gov-ind", json!({}));
    let long = long_message();
    let first = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": project, "prompt": long}),
    );
    assert!(
        first.stdout.contains("长需求：先归纳"),
        "stdout={}",
        first.stdout
    );
    assert!(
        first.stdout.contains("record_task_induction"),
        "stdout={}",
        first.stdout
    );
    let induction = home
        .state()
        .sessions
        .get(SID)
        .and_then(|s| s.get_extra("induction"))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(induction["prompted"], json!(true));
    if let Some(obj) = induction.as_object() {
        for key in obj.keys() {
            assert!(
                [
                    "prompted",
                    "last_audit_file",
                    "induction_hash",
                    "count",
                    "task_count",
                    "updated_at"
                ]
                .contains(&key.as_str()),
                "unexpected induction key {key}"
            );
        }
    }
    let second = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": project, "prompt": long_message()}),
    );
    assert!(
        !second.stdout.contains("长需求：先归纳"),
        "second stdout={}",
        second.stdout
    );
    assert!(
        second.stdout.contains("意图闸提醒"),
        "intent reminder still delivered when induction not repeated: {}",
        second.stdout
    );

    // short message does not trigger; 4 newlines but <300 chars neither; long without newlines neither
    for (tag, prompt) in [
        ("short", "短消息".to_string()),
        ("short-nl", "a\nb\nc\nd".to_string()),
        ("long-no-nl", "x".repeat(400)),
    ] {
        let (h, p) = gov_home(&format!("gov-ind-{tag}"), json!({}));
        let run = run_hook(
            &h,
            "user-prompt-submit",
            &json!({"session_id": SID, "cwd": p, "prompt": prompt}),
        );
        assert!(
            !run.stdout.contains("长需求：先归纳"),
            "{tag} stdout={}",
            run.stdout
        );
    }

    // self_fill config still receives induction reminder and intent gate reminder (no self_fill exemption)
    let (h_sf, p_sf) = gov_home("gov-ind-sf", json!({"intent_gate": "self_fill"}));
    let run = run_hook(
        &h_sf,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": p_sf, "prompt": long_message()}),
    );
    assert!(
        run.stdout.contains("长需求：先归纳"),
        "self_fill still triggers induction reminder: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains("意图闸提醒"),
        "self_fill still receives intent reminder: {}",
        run.stdout
    );
    assert!(!run.stdout.contains("未过意图闸"));
}

// ---------------------------------------------------------------- §11.9 (5) D4

#[test]
fn intent_missing_reminder_via_next_ups_once_and_stop_silent() {
    let (home, project) = gov_home("gov-missing", json!({}));
    let s1 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(s1.status, 0);
    assert!(
        s1.stdout.is_empty() && s1.stderr.is_empty(),
        "Stop non-block must be silent: stdout={} stderr={}",
        s1.stdout,
        s1.stderr
    );
    assert_eq!(
        state_intent(&home),
        Value::Null,
        "Stop must not write intent_missing_notified or create intent object"
    );
    let ups1 = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": project, "prompt": "真实用户输入第一句", "is_steer": false}),
    );
    assert_eq!(ups1.status, 0);
    assert!(
        ups1.stdout.contains("未过意图闸") && ups1.stdout.contains("record_intent_review"),
        "UPS补投一次: {}",
        ups1.stdout
    );
    assert_eq!(state_intent(&home)["intent_missing_notified"], json!(true));
    assert!(
        state_intent(&home).get("updated_at").is_none(),
        "补投不改 intent.updated_at"
    );
    let ups2 = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": project, "prompt": "真实用户输入第二句", "is_steer": false}),
    );
    assert!(
        !ups2.stdout.contains("未过意图闸"),
        "UPS补投只一次: {}",
        ups2.stdout
    );
    let s2 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(s2.status, 0);
    assert!(s2.stdout.is_empty() && s2.stderr.is_empty());

    // record_intent_review complete -> Stop and later UPS both have no missing reminder
    let review = call_core(
        &home,
        "record_intent_review",
        json!({
            "session_id": SID,
            "classification": "complete",
            "decision": "continue",
            "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": []}],
        }),
    );
    assert_eq!(review["ok"], json!(true), "{review}");
    let s3 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(s3.status, 0);
    assert!(s3.stdout.is_empty());
    let ups_after = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "cwd": project, "prompt": "过闸后的输入", "is_steer": false}),
    );
    assert!(!ups_after.stdout.contains("未过意图闸"));

    // off / self_fill: UPS has no missing reminder (off also has no intent reminder; self_fill has intent reminder)
    let (h_off, _p_off) = gov_home("gov-missing-off", json!({"intent_gate": "off"}));
    let s = run_hook(
        &h_off,
        "user-prompt-submit",
        &json!({"session_id": SID, "prompt": "hi"}),
    );
    assert!(!s.stdout.contains("未过意图闸") && !s.stdout.contains("意图闸提醒"));
    let s_stop_off = run_hook(&h_off, "stop", &json!({"session_id": SID}));
    assert!(s_stop_off.stdout.is_empty());
    let (h_sf, _p_sf) = gov_home("gov-missing-sf", json!({"intent_gate": "self_fill"}));
    let s = run_hook(
        &h_sf,
        "user-prompt-submit",
        &json!({"session_id": SID, "prompt": "hi"}),
    );
    assert!(!s.stdout.contains("未过意图闸") && s.stdout.contains("意图闸提醒"));
    let s_stop_sf = run_hook(&h_sf, "stop", &json!({"session_id": SID}));
    assert!(s_stop_sf.stdout.is_empty());
}

// ---------------------------------------------------------------- §11.9 (6)

#[test]
fn induction_failed_reminder_via_next_ups_once_and_cleared_by_success() {
    let (home, _project) = gov_home("gov-indfail", json!({}));
    let bad_args = json!({
        "session_id": SID,
        "verbatim_items": [{"id": "V1", "text": "a", "duplicate_of": null},
                           {"id": "V2", "text": "b", "duplicate_of": null},
                           {"id": "V3", "text": "c", "duplicate_of": null}],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"],
                   "constraints": [], "from": ["V1"]}],
        "excluded": []
    });
    let bad = call_core(&home, "record_task_induction", bad_args.clone());
    assert_eq!(bad["ok"], json!(false), "{bad}");
    let flag_of = |h: &TempHome| {
        h.state()
            .sessions
            .get(SID)
            .unwrap()
            .get_extra("induction_failed")
            .cloned()
    };
    let s1 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(s1.status, 0);
    assert!(
        s1.stdout.is_empty(),
        "Stop must not emit induction_failed reminder: {}",
        s1.stdout
    );
    assert_eq!(
        flag_of(&home),
        Some(json!(true)),
        "Stop must not consume induction_failed flag"
    );
    let ups1 = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "prompt": "继续"}),
    );
    assert!(
        ups1.stdout.contains("record_task_induction") && ups1.stdout.contains("ok:false"),
        "UPS补投: {}",
        ups1.stdout
    );
    assert_eq!(
        flag_of(&home),
        Some(json!(false)),
        "UPS delivery clears flag to false"
    );
    let ups2 = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "prompt": "再输入"}),
    );
    assert!(
        !ups2.stdout.contains("record_task_induction"),
        "not repeated after flag cleared: {}",
        ups2.stdout
    );
    let s2 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert!(s2.stdout.is_empty());

    // failure again then success clears the flag -> no reminder on later UPS or Stop
    let _bad2 = call_core(&home, "record_task_induction", bad_args);
    assert_eq!(flag_of(&home), Some(json!(true)));
    let good = call_core(
        &home,
        "record_task_induction",
        json!({
            "session_id": SID,
            "verbatim_items": [{"id": "V1", "text": "a", "duplicate_of": null}],
            "explicit_constraints": [],
            "inferred": [],
            "missing": [],
            "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": [], "from": ["V1"]}],
            "excluded": []
        }),
    );
    assert_eq!(good["ok"], json!(true), "{good}");
    let ups_after_good = run_hook(
        &home,
        "user-prompt-submit",
        &json!({"session_id": SID, "prompt": "成功后输入"}),
    );
    assert!(!ups_after_good.stdout.contains("record_task_induction"));
    let s3 = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert!(s3.stdout.is_empty());
}

// ---------------------------------------------------------------- §11.9 (7) pre/post tool use

#[test]
fn pre_tool_use_strict_out_of_scope_blocks_then_degrades() {
    let (home, _project) = gov_home("gov-pre-strict", json!({"write_scope_enforce": "strict"}));
    let decl = call_core(
        &home,
        "declare_write_scope",
        json!({"session_id": SID, "paths": ["src/"]}),
    );
    assert_eq!(decl["ok"], json!(true), "{decl}");
    assert_eq!(decl["vcs_state"], json!("backup_verified"), "{decl}");

    // strict out-of-scope blocks on the first hit
    let blocked = run_hook(
        &home,
        "pre-tool-use",
        &json!({
            "session_id": SID,
            "tool_name": "Write",
            "tool_input": {"path": "other/x.rs"}
        }),
    );
    assert_eq!(blocked.status, 2, "stderr={}", blocked.stderr);
    for token in ["写集越界", "strict", "declare_write_scope", "C 级"] {
        assert!(
            blocked.stderr.contains(token),
            "missing {token}: {}",
            blocked.stderr
        );
    }
    assert!(!blocked.stderr.contains("extend_write_scope"));
    let scope = state_scope(&home);
    assert_eq!(
        scope["downgraded_advisory"],
        json!(false),
        "strict Pre blocked-before-exec oos must NOT self-downgrade strict enforcement"
    );
    assert!(
        scope["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == json!("out_of_scope")
                && v["detail"].as_str().unwrap_or("").contains("other/x.rs")
                && v["resolved"] == json!(true)),
        "strict Pre records resolved:true audit item for other/x.rs: {scope}"
    );
    assert!(
        !scope["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["resolved"] == json!(false)),
        "no unresolved ghost violations from strict Pre block"
    );

    // Second strict Pre on another path STILL blocks exit 2 (no self-downgrade bypass).
    let second_strict = run_hook(
        &home,
        "pre-tool-use",
        &json!({
            "session_id": SID,
            "tool_name": "Write",
            "tool_input": {"path": "other/y.rs"}
        }),
    );
    assert_eq!(second_strict.status, 2, "stderr={}", second_strict.stderr);
    assert_eq!(state_scope(&home)["downgraded_advisory"], json!(false));
    assert_eq!(
        state_scope(&home)["violations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["resolved"] == json!(false))
            .count(),
        0
    );

    // Self-downgrade now belongs to actual Post out-of-scope write violations (not Pre blocks).
    let post_real = run_hook(
        &home,
        "post-tool-use",
        &json!({
            "session_id": SID,
            "tool_name": "Write",
            "tool_input": {"path": "other/real_post.rs"}
        }),
    );
    assert_eq!(post_real.status, 0);
    assert_eq!(state_scope(&home)["downgraded_advisory"], json!(true));

    // After actual Post violation sets downgraded_advisory=true: advisory Pre no longer blocks
    // and records unresolved out_of_scope for other/y.rs.
    let advisory = run_hook(
        &home,
        "pre-tool-use",
        &json!({
            "session_id": SID,
            "tool_name": "Write",
            "tool_input": {"path": "other/y.rs"}
        }),
    );
    assert_eq!(advisory.status, 0, "stderr={}", advisory.stderr);
    assert!(
        advisory.stdout.is_empty() && advisory.stderr.is_empty(),
        "advisory Pre must be channel-silent (reminders via steer/next UPS): stdout={} stderr={}",
        advisory.stdout,
        advisory.stderr
    );
    assert!(
        state_scope(&home)["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == json!("out_of_scope")
                && v["detail"].as_str().unwrap_or("").contains("other/y.rs")
                && v["resolved"] == json!(false)),
        "advisory Pre still records unresolved out_of_scope for other/y.rs"
    );
    let gov = call_core(&home, "get_governance_state", json!({"session_id": SID}));
    assert_eq!(gov["enforcement"], json!("advisory"));
}

#[test]
fn pre_tool_use_advisory_records_and_unbatched_strict_stop_blocks_once() {
    // advisory home: out-of-scope only records + stdout notice
    let (home, _project) = gov_home("gov-pre-adv", json!({}));
    let decl = call_core(
        &home,
        "declare_write_scope",
        json!({"session_id": SID, "paths": ["src/"]}),
    );
    assert_eq!(decl["ok"], json!(true), "{decl}");
    let adv = run_hook(
        &home,
        "pre-tool-use",
        &json!({"session_id": SID, "tool_name": "write", "tool_input": {"path": "other/z.rs"}}),
    );
    assert_eq!(adv.status, 0);
    assert!(
        adv.stdout.is_empty() && adv.stderr.is_empty(),
        "advisory Pre stdout/stderr must both be empty"
    );
    let scope = state_scope(&home);
    assert!(
        scope["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == json!("out_of_scope"))
    );

    // strict home: in-scope write without begin_write_batch -> unbatched_write, Stop blocks once
    let (home2, _project2) = gov_home(
        "gov-pre-unbatched",
        json!({"write_scope_enforce": "strict"}),
    );
    let decl2 = call_core(
        &home2,
        "declare_write_scope",
        json!({"session_id": SID, "paths": ["src/"]}),
    );
    assert_eq!(decl2["ok"], json!(true), "{decl2}");
    let pre = run_hook(
        &home2,
        "pre-tool-use",
        &json!({"session_id": SID, "tool_name": "write", "tool_input": {"path": "src/a.rs"}}),
    );
    assert_eq!(
        pre.status, 2,
        "strict Pre now truly blocks unbatched in-scope write (§3.6): stderr={}",
        pre.stderr
    );
    assert!(pre.stderr.contains("begin_write_batch") && pre.stdout.is_empty());
    let scope2 = state_scope(&home2);
    assert!(
        scope2["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == json!("unbatched_write") && v["resolved"] == json!(true)),
        "strict Pre records resolved:true unbatched audit item: {scope2}"
    );
    assert_eq!(
        scope2["violations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["resolved"] == json!(false))
            .count(),
        0,
        "strict Pre unexecuted block leaves zero unresolved violations"
    );
    assert_eq!(scope2["downgraded_advisory"], json!(false));
    let ups_clean = run_hook(
        &home2,
        "user-prompt-submit",
        &json!({"session_id": SID, "prompt": "继续当前工作"}),
    );
    assert!(
        !ups_clean.stdout.contains("写集治理待处理"),
        "strict Pre blocked-before-exec must not trigger UPS pending-scope reminder: {}",
        ups_clean.stdout
    );

    // Real Post unbatched write creates an actual unresolved unbatched_write violation for Stop.
    let post_real = run_hook(
        &home2,
        "post-tool-use",
        &json!({"session_id": SID, "tool_name": "write", "tool_input": {"path": "src/a.rs"}}),
    );
    assert_eq!(post_real.status, 0);
    assert_eq!(
        state_scope(&home2)["violations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["kind"] == json!("unbatched_write")
                && v["detail"].as_str().unwrap_or("").contains("src/a.rs")
                && v["resolved"] == json!(false))
            .count(),
        1,
        "one real unresolved unbatched_write from Post (not merged with resolved:true Pre audit)"
    );

    // Reset self-downgrade flag so Stop's non-downgraded strict block-once path is exercised.
    home2.update_state(|s| {
        if let Some(sess) = s.sessions.get_mut(SID)
            && let Some(sc) = sess.get_extra("scope").and_then(Value::as_object).cloned()
        {
            let mut obj = sc;
            obj.insert("downgraded_advisory".into(), json!(false));
            obj.insert("stop_violation_blocked_once".into(), json!(false));
            sess.set_extra("scope", Value::Object(obj));
        }
    });
    let stop = run_hook(&home2, "stop", &json!({"session_id": SID}));
    assert_eq!(stop.status, 2, "stderr={}", stop.stderr);
    assert!(stop.stdout.is_empty());
    for token in [
        "写集审计",
        "declare_write_scope",
        "begin_write_batch",
        "回滚",
    ] {
        assert!(
            stop.stderr.contains(token),
            "missing {token}: {}",
            stop.stderr
        );
    }
    assert!(!stop.stderr.contains("extend_write_scope"));
    assert_eq!(
        state_scope(&home2)["stop_violation_blocked_once"],
        json!(true)
    );
    let stop2 = run_hook(&home2, "stop", &json!({"session_id": SID}));
    assert_eq!(stop2.status, 0, "second stop stderr={}", stop2.stderr);
}

#[test]
fn pre_tool_use_deny_actions_block_and_record() {
    // no declared scope: deny action creates a minimal scope object with task_id null
    let (home, _project) = gov_home("gov-deny", json!({}));
    for (tool_name, tool_input, action) in [
        (
            "Bash",
            json!({"command": "git push origin main"}),
            "git_push",
        ),
        (
            "Bash",
            json!({"command": "git reset --hard HEAD~1"}),
            "reset_hard",
        ),
        (
            "Bash",
            json!({"command": "cargo publish --dry-run"}),
            "publish",
        ),
        (
            "Bash",
            json!({"command": "echo k > .env"}),
            "credential_write",
        ),
        ("write", json!({"path": "Cargo.toml"}), "dependency_change"),
        ("edit", json!({"path": ".env"}), "credential_write"),
    ] {
        let run = run_hook(
            &home,
            "pre-tool-use",
            &json!({"session_id": SID, "tool_name": tool_name, "tool_input": tool_input}),
        );
        assert_eq!(
            run.status, 2,
            "{action}: stderr={} stdout={}",
            run.stderr, run.stdout
        );
        assert!(
            run.stderr.contains("命中硬禁止动作"),
            "{action} stderr={}",
            run.stderr
        );
        assert!(
            run.stderr.contains(action),
            "{action} stderr={}",
            run.stderr
        );
        assert!(
            run.stderr.contains("停下并询问用户"),
            "{action} stderr={}",
            run.stderr
        );
    }
    // Read-only Bash mentions of .env are NOT credential_write and do not block.
    for ro_cmd in ["cat .env", "grep KEY .env", "ls .env"] {
        let ro = run_hook(
            &home,
            "pre-tool-use",
            &json!({"session_id": SID, "tool_name": "Bash", "tool_input": {"command": ro_cmd}}),
        );
        assert_eq!(
            ro.status, 0,
            "read-only {ro_cmd} must not be denied: {}",
            ro.stderr
        );
        assert!(ro.stdout.is_empty() && ro.stderr.is_empty());
    }

    let scope = state_scope(&home);
    assert_eq!(scope["task_id"], Value::Null);
    let kinds: Vec<String> = scope["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["kind"].as_str().unwrap().to_string())
        .collect();
    for action in [
        "git_push",
        "reset_hard",
        "publish",
        "credential_write",
        "dependency_change",
    ] {
        assert!(
            kinds.contains(&format!("deny_action:{action}")),
            "{kinds:?}"
        );
    }
    assert_eq!(
        kinds
            .iter()
            .filter(|k| *k == "deny_action:credential_write")
            .count(),
        2,
        "only write/edit .env items counted (2), read-only commands add zero"
    );
    assert!(
        scope["violations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["kind"].as_str().unwrap_or("").starts_with("deny_action:"))
            .all(|v| v["resolved"] == json!(true)),
        "deny_action violations are resolved:true audit events"
    );
    assert_eq!(
        scope["downgraded_advisory"],
        json!(false),
        "deny_action resolved:true audit events never set downgraded_advisory"
    );
    // With strict active and downgraded_advisory=false, Stop still exits 0 on deny audit items alone.
    write_json(
        &home.config_path(),
        &json!({"launch": "none", "governance_enabled": true, "write_scope_enforce": "strict"}),
    );
    let gov_strict = call_core(&home, "get_governance_state", json!({"session_id": SID}));
    assert_eq!(gov_strict["enforcement"], json!("strict"));
    let stop_after_deny = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(
        stop_after_deny.status, 0,
        "deny_action audit items alone never trigger Stop block: {}",
        stop_after_deny.stderr
    );

    // non-deny command passes; deny_actions config filter is honored
    let ok_run = run_hook(
        &home,
        "pre-tool-use",
        &json!({"session_id": SID, "tool_name": "Bash", "tool_input": {"command": "git status"}}),
    );
    assert_eq!(ok_run.status, 0);
    assert!(ok_run.stderr.is_empty() && ok_run.stdout.is_empty());

    let (home_empty, _p) = gov_home("gov-deny-empty", json!({"deny_actions": []}));
    let run = run_hook(
        &home_empty,
        "pre-tool-use",
        &json!({"session_id": SID, "tool_name": "Bash", "tool_input": {"command": "git push"}}),
    );
    assert_eq!(
        run.status, 0,
        "deny_actions=[] disables blacklist: stderr={}",
        run.stderr
    );
    let rm_allowed = run_hook(
        &home_empty,
        "pre-tool-use",
        &json!({"session_id": SID, "tool_name": "Bash", "tool_input": {"command": "rm -rf src/foo"}}),
    );
    assert_eq!(
        rm_allowed.status, 0,
        "delete_non_temp disabled by deny_actions filter when empty: {}",
        rm_allowed.stderr
    );
}

#[test]
fn post_tool_use_audits_within_10s_throttle_and_ws13_estimate_exceeded() {
    let (home, _project) = gov_home("gov-post", json!({}));
    let decl = call_core(
        &home,
        "declare_write_scope",
        json!({"session_id": SID, "paths": ["src/"]}),
    );
    assert_eq!(decl["ok"], json!(true), "{decl}");
    let task_id = decl["task_id"].as_str().unwrap().to_string();
    let scope_id = decl["scope_id"].as_str().unwrap().to_string();
    let begin = call_core(
        &home,
        "begin_write_batch",
        json!({
            "session_id": SID, "task_id": task_id, "scope_id": scope_id,
            "batch_index": 1, "estimated_files": 3, "estimated_loc": 30,
            "paths": ["src/b1.rs", "src/b2.rs", "src/b3.rs"],
        }),
    );
    assert_eq!(begin["ok"], json!(true), "{begin}");
    let batch_id = begin["batch_id"].as_str().unwrap().to_string();

    // 8 different in-scope paths via PostToolUse within 10s: none may be dropped by throttle
    for i in 1..=8 {
        let run = run_hook(
            &home,
            "post-tool-use",
            &json!({
                "session_id": SID,
                "tool_name": "write",
                "tool_input": {"path": format!("src/u{i}.rs")}
            }),
        );
        assert_eq!(run.status, 0, "post {i}: stderr={}", run.stderr);
        assert!(
            run.stdout.is_empty() && run.stderr.is_empty(),
            "post must stay silent"
        );
    }
    let scope = state_scope(&home);
    let batch = &scope["batches"][0];
    assert_eq!(
        batch["actual_paths"].as_array().unwrap().len(),
        8,
        "{batch}"
    );
    assert_eq!(batch["status"], json!("open"));
    let violations = scope["violations"].as_array().unwrap();
    let exceeded = violations
        .iter()
        .find(|v| v["kind"] == json!("estimate_exceeded"))
        .expect("estimate_exceeded violation");
    assert_eq!(exceeded["batch_id"], json!(batch_id));
    let detail = exceeded["detail"].as_str().unwrap();
    assert!(
        detail.contains(&batch_id)
            && detail.contains("实际写入文件数 8")
            && detail.contains("超过估计 3"),
        "{detail}"
    );
    assert_eq!(
        scope["downgraded_advisory"],
        json!(false),
        "estimate_exceeded info record does not close strict enforcement"
    );
    write_json(
        &home.config_path(),
        &json!({"launch": "none", "governance_enabled": true, "write_scope_enforce": "strict"}),
    );
    let strict_pre_still_on = run_hook(
        &home,
        "pre-tool-use",
        &json!({
            "session_id": SID,
            "tool_name": "write",
            "tool_input": {"path": "other/ws13_strict_still_on.rs"}
        }),
    );
    assert_eq!(
        strict_pre_still_on.status, 2,
        "strict out-of-scope Pre still exit 2 when only estimate_exceeded was recorded: {}",
        strict_pre_still_on.stderr
    );
    assert_eq!(
        state_scope(&home)["downgraded_advisory"],
        json!(false),
        "strict Pre block itself also keeps downgraded_advisory=false"
    );
    let ledger = scope["ledger"].as_array().unwrap();
    let post_entries = ledger
        .iter()
        .filter(|e| e["kind"] == json!("post_tool_use"))
        .count();
    assert_eq!(
        post_entries, 8,
        "all 8 post-tool-use events recorded in ledger"
    );

    // record_scope_evidence settles the batch; estimate_exceeded is truthfully retained unresolved
    let ev = call_core(
        &home,
        "record_scope_evidence",
        json!({
            "session_id": SID, "task_id": task_id, "batch_id": batch_id,
            "files_changed": ["src/b1.rs"], "loc_changed": 30,
            "tests": [{"path": "tests/b1.rs", "result": "pass", "command": "cargo test"}],
        }),
    );
    assert_eq!(ev["ok"], json!(true), "{ev}");
    assert!(
        ev["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == json!("estimate_exceeded") && v["resolved"] == json!(false))
    );
    let scope_after = state_scope(&home);
    let resolved = scope_after["violations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == json!("estimate_exceeded"))
        .unwrap();
    assert_eq!(
        resolved["resolved"],
        json!(false),
        "estimate_exceeded must not be washed by settle: {resolved}"
    );
    assert_eq!(scope_after["batches"][0]["status"], json!("settled"));
    assert_eq!(scope_after["open_batch_id"], Value::Null);

    // out-of-scope write without open batch records out_of_scope once (deduped) and NOT unbatched_write
    let (home2, _p2) = gov_home("gov-post2", json!({}));
    let decl2 = call_core(
        &home2,
        "declare_write_scope",
        json!({"session_id": SID, "paths": ["src/"]}),
    );
    assert_eq!(decl2["ok"], json!(true));
    for _ in 0..2 {
        let run = run_hook(
            &home2,
            "post-tool-use",
            &json!({"session_id": SID, "tool_name": "edit", "tool_input": {"path": "other/q.rs"}}),
        );
        assert_eq!(run.status, 0);
    }
    let scope2 = state_scope(&home2);
    let kinds: Vec<&str> = scope2["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"out_of_scope"), "{kinds:?}");
    assert!(
        !kinds.contains(&"unbatched_write"),
        "out-of-scope write must not be double-penalized as unbatched_write: {kinds:?}"
    );
    assert_eq!(
        scope2["violations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["kind"] == json!("out_of_scope"))
            .count(),
        1,
        "two Post writes to same out-of-scope path dedup into one unresolved out_of_scope"
    );
    assert_eq!(scope2["downgraded_advisory"], json!(true));
}

// ---------------------------------------------------------------- §11.9 (8) governance_enabled=false

#[test]
fn governance_disabled_falls_back_to_l09_behaviour() {
    let (home, project) = gov_home("gov-disabled", json!({"governance_enabled": false}));
    // long message, 5 user prompts -> no intent or induction reminder
    for i in 0..5 {
        let run = run_hook(
            &home,
            "user-prompt-submit",
            &json!({"session_id": SID, "cwd": project, "prompt": long_message()}),
        );
        assert_eq!(run.status, 0);
        assert!(
            !run.stdout.contains("意图闸提醒"),
            "run {i} stdout={}",
            run.stdout
        );
        assert!(
            !run.stdout.contains("长需求：先归纳"),
            "run {i} stdout={}",
            run.stdout
        );
    }
    // stop with seeded hard_stop intent: no block, no reminder
    seeded_intent(
        &home,
        json!({"gate": "hard_stop", "stop_blocked_once": false, "updated_at": 1}),
    );
    let stop = run_hook(&home, "stop", &json!({"session_id": SID}));
    assert_eq!(stop.status, 0, "stderr={}", stop.stderr);
    assert!(!stop.stderr.contains("hard_stop"), "stderr={}", stop.stderr);
    assert!(
        !stop.stdout.contains("未过意图闸"),
        "stdout={}",
        stop.stdout
    );
    // pre-tool-use deny action and write scope are bypassed
    let pre = run_hook(
        &home,
        "pre-tool-use",
        &json!({"session_id": SID, "tool_name": "Bash", "tool_input": {"command": "git push"}}),
    );
    assert_eq!(pre.status, 0, "stderr={}", pre.stderr);
    assert!(pre.stdout.is_empty() && pre.stderr.is_empty());
    let post = run_hook(
        &home,
        "post-tool-use",
        &json!({"session_id": SID, "tool_name": "write", "tool_input": {"path": ".env"}}),
    );
    assert_eq!(post.status, 0);
    // no governance state written and no governance audit directory created
    let sess = home.state().sessions.get(SID).cloned().unwrap_or_default();
    assert!(sess.get_extra("scope").is_none());
    assert!(sess.get_extra("induction").is_none());
    let intent = sess.get_extra("intent").cloned().unwrap_or(Value::Null);
    assert_eq!(
        intent["gate"],
        json!("hard_stop"),
        "pre-seeded intent untouched"
    );
    assert!(!project.is_empty());
    // disabled governance path must not create .lighthouse/governance (or any audit file)
    let gov_dir = std::path::Path::new(&project)
        .join(".lighthouse")
        .join("governance");
    assert!(
        !gov_dir.exists(),
        "governance disabled must not create {}",
        gov_dir.display()
    );
    // governance tools are unreachable when disabled (handled by dispatch_tool)
    let name = Value::String("get_governance_state".to_string());
    let err =
        lh_core::tools::dispatch_tool(&home.paths(), Some(&name), &json!({"session_id": SID}))
            .unwrap_err();
    assert!(
        err.message().contains("未知工具：get_governance_state"),
        "{}",
        err.message()
    );

    // enabled contrast: one record_intent_review creates an audit file under .lighthouse/governance
    let (home_on, project_on) = gov_home("gov-disabled-contrast", json!({}));
    let resp = call_core(
        &home_on,
        "record_intent_review",
        json!({
            "session_id": SID,
            "classification": "complete",
            "decision": "continue",
            "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": []}],
        }),
    );
    assert_eq!(resp["ok"], json!(true), "{resp}");
    let gov_dir_on = std::path::Path::new(&project_on)
        .join(".lighthouse")
        .join("governance");
    let names: Vec<String> = std::fs::read_dir(&gov_dir_on)
        .expect("enabled governance dir exists")
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        !names.is_empty(),
        "enabled contrast must write an audit file"
    );
}
