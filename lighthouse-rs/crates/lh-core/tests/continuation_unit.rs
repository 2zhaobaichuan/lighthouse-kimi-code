use lh_core::config::{
    Config, DEFAULT_CONTINUATION_ENABLED, KNOWN_KEYS, build_config, load_config,
};
use lh_core::continuation::{
    CONTINUATION_TOOL_NAME, STOP_CONDITIONS_ENUM, STOP_REQUIRED, WORK_LINE_SCOPE,
    continuation_block, evaluate_continuation, is_continuation_tool, resume_decision,
};
use lh_core::relay::{
    ContinuationSwitchCtx, RelayPackageInput, build_relay_package,
    build_relay_package_with_continuation,
};
use lh_core::state::{Goal, State};
use lh_core::state_v4::{collect_v4_export, v4_export_required};
use serde_json::{Map, Value, json};

const ORIG_27_KEYS: [&str; 27] = [
    "threshold",
    "model_limit",
    "launch",
    "enforce",
    "relay_require_context",
    "excluded_paths",
    "reminder_step_pct",
    "freshness_ms",
    "wire_active_ms",
    "production_wire_active_ms",
    "stale_remind_ms",
    "stale_block_ms",
    "stale_remind_interval_ms",
    "unknown_limit_warn_tokens",
    "log_max_bytes",
    "log_keep",
    "state_lock_timeout_ms",
    "api_timeout_ms",
    "api_attempts",
    "governance_enabled",
    "intent_gate",
    "intent_gate_ask_budget",
    "intent_gate_scope_default",
    "write_scope_enforce",
    "autonomy",
    "deny_actions",
    "trace_enabled",
];

fn assert_resume_5_keys(v: &Value) {
    let m = v.as_object().expect("resume_decision object");
    assert_eq!(m.len(), 5, "resume_decision must have exactly 5 keys: {v}");
    for k in [
        "proceed",
        "basis",
        "directive_id",
        "source_quote",
        "user_quote",
    ] {
        assert!(m.contains_key(k), "missing key {k}");
    }
    assert!(m["proceed"].is_boolean());
    assert!(m["basis"].is_string());
}

#[test]
fn l14_cfg_01_continuation_enabled_config_contract() {
    assert_eq!(CONTINUATION_TOOL_NAME, "record_continuation_directive");
    assert!(is_continuation_tool("record_continuation_directive"));
    assert!(!is_continuation_tool("x_record_continuation_directive"));
    assert!(!is_continuation_tool("record_continuation_directive_extra"));
    assert_eq!(WORK_LINE_SCOPE.len(), 5);
    assert_eq!(STOP_CONDITIONS_ENUM.len(), 5);
    assert_eq!(STOP_REQUIRED, ["goal_complete", "quota_exhausted"]);

    let default_cont_flag: bool = DEFAULT_CONTINUATION_ENABLED;
    assert!(default_cont_flag);
    assert_eq!(KNOWN_KEYS.len(), 28);
    assert_eq!(&KNOWN_KEYS[..27], &ORIG_27_KEYS[..]);
    assert_eq!(KNOWN_KEYS[27], "continuation_enabled");

    let def = Config::default();
    assert!(def.continuation_enabled);
    assert!(!def.extra.contains_key("continuation_enabled"));
    assert_eq!(def, build_config(None).unwrap());
    let ser = serde_json::to_value(&def).unwrap();
    let obj = ser.as_object().unwrap();
    assert_eq!(obj.len(), 28);
    assert_eq!(obj["continuation_enabled"], json!(true));

    let on_values = [
        json!(true),
        json!("false"),
        json!(0),
        json!(1),
        Value::Null,
        json!([]),
        json!({}),
    ];
    for v in on_values {
        let mut m = Map::new();
        m.insert("continuation_enabled".into(), v.clone());
        let cfg = build_config(Some(m)).unwrap();
        assert!(cfg.continuation_enabled, "only literal false disables: {v}");
        assert!(!cfg.extra.contains_key("continuation_enabled"));
    }
    let mut off_map = Map::new();
    off_map.insert("continuation_enabled".into(), json!(false));
    let off_cfg = build_config(Some(off_map)).unwrap();
    assert!(!off_cfg.continuation_enabled);
    assert!(!off_cfg.extra.contains_key("continuation_enabled"));

    // defaults map participates as base when user map only overrides unrelated keys.
    let mut partial = Map::new();
    partial.insert("threshold".into(), json!(0.7));
    let partial_cfg = build_config(Some(partial)).unwrap();
    assert!(partial_cfg.continuation_enabled);
    assert_eq!(partial_cfg.threshold, 0.7);

    // Pure continuation_block & evaluate_continuation basic contracts.
    assert_eq!(
        continuation_block(None, true, "g1", Some("active"), Some("toolchain"), true),
        Value::Null
    );
    let sample = json!({
        "directive_id": "abc", "goal_id": "g1", "status": "active", "mode": "until_done",
        "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "原话", "source_session_id": "s1", "issued_at": 1
    });
    assert_eq!(
        continuation_block(
            Some(&sample),
            true,
            "g1",
            Some("active"),
            Some("toolchain"),
            false
        ),
        Value::Null
    );
    let ev = evaluate_continuation(Some(&sample), true, "g1", None, Some("toolchain"));
    assert!(ev.present && ev.structurally_valid && ev.effective);
    assert_eq!(ev.reason, "active");
}

#[test]
fn l14_res_01_resume_decision_priority_and_keys() {
    let eval_active = evaluate_continuation(
        Some(&json!({
            "directive_id": "d-123", "goal_id": "g1", "status": "active", "mode": "until_done",
            "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"],
            "source_quote": "一直做", "source_session_id": "s1", "issued_at": 10
        })),
        true,
        "g1",
        Some("active"),
        Some("toolchain"),
    );
    assert!(eval_active.effective);

    // 1. All four conditions hit at once -> user_message wins.
    let r1 = resume_decision(
        true,
        &eval_active,
        "toolchain",
        "continue",
        true,
        Some("本轮用户：继续做吧"),
    );
    assert_resume_5_keys(&r1);
    assert_eq!(r1["proceed"], json!(true));
    assert_eq!(r1["basis"], json!("user_message"));
    assert_eq!(r1["user_quote"], json!("本轮用户：继续做吧"));
    assert_eq!(r1["directive_id"], Value::Null);
    assert_eq!(r1["source_quote"], Value::Null);

    // 2. directive + production/continue (no UM) -> directive wins.
    let r2 = resume_decision(true, &eval_active, "production", "continue", false, None);
    assert_resume_5_keys(&r2);
    assert_eq!(r2["proceed"], json!(true));
    assert_eq!(r2["basis"], json!("directive"));
    assert_eq!(r2["directive_id"], json!("d-123"));
    assert_eq!(r2["source_quote"], json!("一直做"));
    assert_eq!(r2["user_quote"], Value::Null);

    // 3. Only production + continue -> handoff_intent_production_continue.
    let empty_eval = evaluate_continuation(None, true, "g1", Some("active"), Some("production"));
    let r3 = resume_decision(
        true,
        &empty_eval,
        "production",
        "continue",
        false,
        Some("ignored quote when flag false"),
    );
    assert_resume_5_keys(&r3);
    assert_eq!(
        r3,
        json!({
            "proceed": true, "basis": "handoff_intent_production_continue",
            "directive_id": Value::Null, "source_quote": Value::Null, "user_quote": Value::Null
        })
    );

    // 4. Nothing matches -> default_ask with proceed=false and three null fields.
    let empty_eval_for_r4 =
        evaluate_continuation(None, true, "g1", Some("active"), Some("production"));
    let r4 = resume_decision(
        true,
        &empty_eval_for_r4,
        "production",
        "await_user",
        false,
        None,
    );
    assert_resume_5_keys(&r4);
    assert_eq!(
        r4,
        json!({
            "proceed": false, "basis": "default_ask",
            "directive_id": Value::Null, "source_quote": Value::Null, "user_quote": Value::Null
        })
    );

    // Rollback mode: ignores directive and user message entirely.
    let r5 = resume_decision(true, &eval_active, "toolchain", "continue", true, Some("q"));
    assert_eq!(r5["basis"], json!("user_message"));
    let r6 = resume_decision(
        false,
        &eval_active,
        "toolchain",
        "continue",
        true,
        Some("q"),
    );
    assert_eq!(r6["basis"], json!("default_ask"));
    assert_eq!(r6["proceed"], json!(false));
    assert_eq!(r6["user_quote"], Value::Null);
    let r7 = resume_decision(false, &eval_active, "production", "continue", false, None);
    assert_eq!(r7["basis"], json!("handoff_intent_production_continue"));
    assert_eq!(r7["proceed"], json!(true));
    assert_eq!(r7["directive_id"], Value::Null);
}

fn strip_rewritten_parts(block: &str) -> (String, Vec<String>) {
    let b_anchor = "复工判定（硬规则，与下文冲突时以本节为准）：";
    let s1_anchor = "一、本项目所需能力（插件 / Skill / MCP；灯塔插件本身强制加载，不列）";
    let start = block.find(b_anchor).expect("block anchor");
    let end = block.find(s1_anchor).expect("s1 anchor");
    let prefix = block[..start].to_string();
    let suffix_lines: Vec<String> = block[end..]
        .split('\n')
        .filter(|l| !l.starts_with("0. **复工判定（先做这一条）**："))
        .map(str::to_string)
        .collect();
    (prefix, suffix_lines)
}

#[test]
fn l14_res_02_truth_table_20_and_package_rewrite() {
    for wl in WORK_LINE_SCOPE {
        for hi in ["continue", "await_user", "await_decision", "closed"] {
            let do_not_v = Value::String("- 禁止事项原文".to_string());
            let input = RelayPackageInput {
                cwd: "D:/temp/proj",
                handoff_prompt: "下一步：继续测试 X",
                session_id: "s_unit",
                capabilities: None,
                user_directives: None,
                archive: None,
                work_line: Some(wl),
                handoff_intent: Some(hi),
                changed_scope: Some("改动范围原文"),
                next_action: Some("第一动作原文"),
                do_not: Some(&do_not_v),
                goal: None,
                handoff_id: Some("h_unit_1"),
                now_ms: 1_700_000_000_000,
            };
            let orig = build_relay_package(&input);
            assert_eq!(
                orig.must_await_user,
                !(wl == "production" && hi == "continue"),
                "2.8.0 original must_await_user formula"
            );

            let eval = evaluate_continuation(None, true, "g1", Some("active"), Some(wl));
            let resume = resume_decision(true, &eval, wl, hi, false, None);
            assert_resume_5_keys(&resume);
            let expected_proceed = wl == "production" && hi == "continue";
            assert_eq!(resume["proceed"], json!(expected_proceed));
            if expected_proceed {
                assert_eq!(resume["basis"], json!("handoff_intent_production_continue"));
            } else {
                assert_eq!(resume["basis"], json!("default_ask"));
            }

            let (modified, built_resume) = build_relay_package_with_continuation(
                &input,
                ContinuationSwitchCtx {
                    cont_enabled: true,
                    goal_cont: None,
                    goal_exists: true,
                    goal_key: "g1",
                    goal_status: Some("active"),
                    um_flag: false,
                    um_quote: None,
                },
            );
            assert_eq!(
                built_resume, resume,
                "builder resume matches resume_decision"
            );
            assert_eq!(modified.must_await_user, !expected_proceed);
            assert_eq!(modified.must_await_user, orig.must_await_user);
            let resume_sec_start = modified.block.find("复工判定（硬规则").unwrap();
            let resume_sec_end = modified.block.find("一、本项目所需能力").unwrap();
            let resume_section = &modified.block[resume_sec_start..resume_sec_end];
            let item0_line = modified
                .block
                .split('\n')
                .find(|l| l.starts_with("0. **复工判定（先做这一条）**："))
                .unwrap();
            for bad in ["不得开工", "不得自行开工项目生产", "禁止执行项目生产"]
            {
                assert!(
                    !resume_section.contains(bad) && !item0_line.contains(bad),
                    "rewritten 复工判定 block and item 0 must not contain {bad}"
                );
            }
            assert!(resume_section.contains("resume_decision："));
            assert_eq!(
                strip_rewritten_parts(&modified.block),
                strip_rewritten_parts(&orig.block),
                "only 复工判定 block and item 0 may change"
            );
            if !expected_proceed {
                for token in ["验签", "汇报", "询问用户"] {
                    assert!(
                        resume_section.contains(token),
                        "default_ask 复工判定 block keeps conservative token {token}"
                    );
                }
            }
        }
    }
}

#[test]
fn l14_v4_01_state_v4_export_real_continuation() {
    let active_cont = json!({
        "directive_id": "0123456789abcdef",
        "goal_id": "g1",
        "status": "active",
        "mode": "until_done",
        "scope": ["toolchain", "maintenance"],
        "stop_conditions": ["goal_complete", "quota_exhausted", "user_revoke"],
        "source_quote": "一直推进直到本次额度耗尽或意外中断",
        "source_session_id": "session_main_1",
        "issued_at": 1_700_000_000_123i64
    });
    let mut revoked_cont = active_cont.clone();
    revoked_cont["goal_id"] = json!("g2");
    revoked_cont["status"] = json!("revoked");
    revoked_cont["directive_id"] = json!("fedcba9876543210");

    for ver in [3u64, 4u64] {
        let mut st = State {
            version: ver,
            ..State::empty()
        };
        let mut g1_fields = Map::new();
        g1_fields.insert("id".into(), json!("g1"));
        g1_fields.insert("continuation".into(), active_cont.clone());
        st.goals.insert("g1".into(), Goal::new(g1_fields));
        let mut g2_fields = Map::new();
        g2_fields.insert("id".into(), json!("g2"));
        g2_fields.insert("continuation".into(), revoked_cont.clone());
        st.goals.insert("g2".into(), Goal::new(g2_fields));

        assert!(v4_export_required(&st), "version={ver} export required");
        let exp = collect_v4_export(&st, 1_700_000_000_999);
        assert_eq!(exp["state_version"], json!(ver));
        let hits: Vec<&str> = exp["hit_fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(hits.contains(&"goals[].continuation"));
        assert_eq!(exp["goals"]["g1"]["continuation"], active_cont);
        assert_eq!(exp["goals"]["g2"]["continuation"], revoked_cont);
        assert_eq!(
            exp["goals"]["g1"]["continuation"]
                .as_object()
                .unwrap()
                .len(),
            9
        );
    }

    // Also prove load_config default is continuation_enabled=true.
    let dir = std::env::temp_dir().join(format!("lh-l14-cfg01-ro-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = lh_core::Paths::new(&dir);
    assert!(load_config(&p).unwrap().continuation_enabled);
    let _ = std::fs::remove_dir_all(&dir);
}
