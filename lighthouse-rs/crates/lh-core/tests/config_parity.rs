mod common;

use common::TempDir;
use lh_core::{
    Autonomy, Config, Enforce, IntentGate, IntentScope, Launch, Paths, VcsRequirement,
    WriteScopeEnforce, load_config,
};
use serde_json::json;

fn write_config(paths: &Paths, text: &str) {
    paths.ensure_dirs().unwrap();
    std::fs::write(&paths.config_file, text).unwrap();
}

fn load_text(text: &str) -> Result<Config, lh_core::Error> {
    let tmp = TempDir::new("cfg");
    let paths = Paths::new(tmp.path());
    write_config(&paths, text);
    load_config(&paths)
}

fn load_value(value: serde_json::Value) -> Result<Config, lh_core::Error> {
    load_text(&value.to_string())
}

#[test]
fn host_existing_001_threshold_default_0_5() {
    let tmp = TempDir::new("cfg001");
    let paths = Paths::new(tmp.path());
    let cfg = load_config(&paths).unwrap();
    assert_eq!(cfg.threshold, 0.5);
    assert_eq!(Config::default().threshold, 0.5);
}

#[test]
fn host_existing_002_model_limit_default_null() {
    let tmp = TempDir::new("cfg002");
    let paths = Paths::new(tmp.path());
    let cfg = load_config(&paths).unwrap();
    assert_eq!(cfg.model_limit, None);
    assert_eq!(Config::default().model_limit, None);
}

#[test]
fn host_existing_003_launch_none_accepted() {
    let cfg = load_value(json!({ "launch": "none" })).unwrap();
    assert_eq!(cfg.launch, Launch::None);
    assert_eq!(cfg.launch.as_str(), "none");

    let cfg = load_value(json!({ "launch": "cli" })).unwrap();
    assert_eq!(cfg.launch, Launch::Cli);

    let cfg = load_value(json!({ "launch": "api" })).unwrap();
    assert_eq!(cfg.launch, Launch::Api);

    for bad in [json!("bogus"), json!(1), json!(null), json!(true)] {
        let cfg = load_value(json!({ "launch": bad })).unwrap();
        assert_eq!(cfg.launch, Launch::Api);
    }
}

#[test]
fn host_existing_004_reminder_step_pct_default_5() {
    let tmp = TempDir::new("cfg004");
    let paths = Paths::new(tmp.path());
    assert_eq!(load_config(&paths).unwrap().reminder_step_pct, 5);
    assert_eq!(Config::default().reminder_step_pct, 5);

    assert_eq!(
        load_value(json!({ "reminder_step_pct": 7.9 }))
            .unwrap()
            .reminder_step_pct,
        7
    );
    assert_eq!(
        load_value(json!({ "reminder_step_pct": 0 }))
            .unwrap()
            .reminder_step_pct,
        5
    );
    assert_eq!(
        load_value(json!({ "reminder_step_pct": -3 }))
            .unwrap()
            .reminder_step_pct,
        5
    );
    assert_eq!(
        load_value(json!({ "reminder_step_pct": "10" }))
            .unwrap()
            .reminder_step_pct,
        10
    );
    assert_eq!(
        load_value(json!({ "reminder_step_pct": 250 }))
            .unwrap()
            .reminder_step_pct,
        100
    );
}

#[test]
fn host_existing_007_threshold_50_normalized_to_0_5() {
    let cfg = load_value(json!({ "launch": "none", "threshold": 50 })).unwrap();
    assert_eq!(cfg.threshold, 0.5);

    let cases: [(serde_json::Value, f64); 12] = [
        (json!(100), 1.0),
        (json!(101), 0.5),
        (json!(2), 0.02),
        (json!(0.75), 0.75),
        (json!("0.6"), 0.6),
        (json!("50"), 0.5),
        (json!(true), 1.0),
        (json!(false), 0.5),
        (json!(null), 0.5),
        (json!("abc"), 0.5),
        (json!(-1), 0.5),
        (json!([0.8]), 0.8),
    ];
    for (value, expected) in cases {
        let cfg = load_value(json!({ "threshold": value })).unwrap();
        assert_eq!(cfg.threshold, expected, "threshold input {value}");
    }
}

#[test]
fn host_existing_159_config_corrupt_fail_closed() {
    let tmp = TempDir::new("cfg159");
    let paths = Paths::new(tmp.path());
    write_config(&paths, "{ broken");
    let err = load_config(&paths).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("灯塔配置不可读或 JSON 损坏"), "{msg}");
    assert!(msg.contains("为防误开新窗口"), "{msg}");

    write_config(&paths, "");
    let err = load_config(&paths).unwrap_err();
    assert!(err.to_string().contains("灯塔配置不可读或 JSON 损坏"));

    for text in ["[1, 2]", "\"str\"", "42", "null", "true"] {
        write_config(&paths, text);
        let err = load_config(&paths).unwrap_err();
        assert!(
            err.to_string().contains("灯塔配置必须是 JSON 对象"),
            "input {text}: {err}"
        );
    }
}

#[test]
fn host_existing_176_excluded_paths_relative_rejected() {
    let tmp = TempDir::new("cfg176");
    let paths = Paths::new(tmp.path());

    write_config(
        &paths,
        r#"{"launch":"none","excluded_paths":["relative/path"]}"#,
    );
    let err = load_config(&paths).unwrap_err();
    assert!(err.to_string().contains("excluded_paths"), "{err}");
    assert!(err.to_string().contains("无效绝对目录"), "{err}");

    write_config(&paths, r#"{"excluded_paths":"C:\\abs"}"#);
    let err = load_config(&paths).unwrap_err();
    assert_eq!(
        err.to_string(),
        "灯塔配置 excluded_paths 必须是绝对目录字符串数组。"
    );

    for bad in [
        json!([1]),
        json!([null]),
        json!([""]),
        json!(["   "]),
        json!([true]),
        json!([{"a": 1}]),
    ] {
        write_config(&paths, &json!({ "excluded_paths": bad }).to_string());
        let err = load_config(&paths).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("excluded_paths"), "{msg}");
        assert!(msg.contains("无效绝对目录"), "{msg}");
    }
}

#[test]
fn excluded_paths_valid_are_resolved() {
    let tmp = TempDir::new("cfg-excl");
    let excluded = tmp.path().join("excluded-project");
    std::fs::create_dir_all(&excluded).unwrap();
    let raw = excluded.to_string_lossy().to_string();
    let with_spaces = format!("  {raw}  ");
    let cfg = load_value(json!({ "excluded_paths": [with_spaces] })).unwrap();
    assert_eq!(cfg.excluded_paths.len(), 1);
    assert_eq!(cfg.excluded_paths[0], excluded);
    assert!(cfg.excluded_paths[0].is_absolute());

    let cfg = load_value(json!({ "excluded_paths": [] })).unwrap();
    assert!(cfg.excluded_paths.is_empty());
}

#[test]
fn defaults_for_all_27_keys() {
    let tmp = TempDir::new("cfg-defaults");
    let paths = Paths::new(tmp.path());
    let cfg = load_config(&paths).unwrap();
    assert_eq!(cfg.threshold, 0.5);
    assert_eq!(cfg.model_limit, None);
    assert_eq!(cfg.launch, Launch::Api);
    assert_eq!(cfg.enforce, Enforce::Once);
    assert!(cfg.relay_require_context);
    assert!(cfg.excluded_paths.is_empty());
    assert_eq!(cfg.reminder_step_pct, 5);
    assert_eq!(cfg.freshness_ms, 300_000);
    assert_eq!(cfg.wire_active_ms, 300_000);
    assert_eq!(cfg.production_wire_active_ms, 1_800_000);
    assert_eq!(cfg.stale_remind_ms, 600_000);
    assert_eq!(cfg.stale_block_ms, 1_200_000);
    assert_eq!(cfg.stale_remind_interval_ms, 300_000);
    assert_eq!(cfg.unknown_limit_warn_tokens, 200_000);
    assert_eq!(cfg.log_max_bytes, 2_097_152);
    assert_eq!(cfg.log_keep, 3);
    assert_eq!(cfg.state_lock_timeout_ms, 3_000);
    assert_eq!(cfg.api_timeout_ms, 6_000);
    assert_eq!(cfg.api_attempts, 2);
    assert!(cfg.governance_enabled);
    assert_eq!(cfg.intent_gate, IntentGate::Ask);
    assert_eq!(cfg.intent_gate_ask_budget, 3);
    assert_eq!(cfg.intent_gate_scope_default, IntentScope::Session);
    assert_eq!(cfg.write_scope_enforce, WriteScopeEnforce::Advisory);
    assert_eq!(cfg.autonomy, Autonomy::default());
    assert!(cfg.autonomy.cleanup);
    assert!(cfg.autonomy.refactor);
    assert!(cfg.autonomy.bugfix);
    assert_eq!(cfg.autonomy.max_files, 12);
    assert_eq!(cfg.autonomy.max_loc, 400);
    assert_eq!(cfg.autonomy.task_total_files, 40);
    assert_eq!(cfg.autonomy.task_total_loc, 1200);
    assert_eq!(cfg.autonomy.max_scope_extensions, 3);
    assert_eq!(cfg.autonomy.vcs_requirement, VcsRequirement::PreferVcs);
    assert_eq!(cfg.autonomy.backup_dir, ".lighthouse/backup/");
    assert_eq!(cfg.autonomy.backup_keep, 10);
    assert!(cfg.autonomy.backup_exclude.is_empty());
    assert_eq!(
        cfg.deny_actions,
        vec![
            "git_push",
            "publish",
            "reset_hard",
            "credential_write",
            "dependency_change",
            "delete_non_temp"
        ]
    );
    assert_eq!(
        lh_intent::normalize_deny_action("delete_non_temp"),
        Some("delete_non_temp")
    );
    assert!(cfg.extra.is_empty());
    assert!(cfg.trace_enabled);
    assert_eq!(cfg, Config::default());

    let value = serde_json::to_value(&cfg).unwrap();
    let obj = value.as_object().unwrap();
    assert_eq!(obj.len(), 28);
    assert_eq!(obj["trace_enabled"], json!(true));
    assert_eq!(lh_core::config::KNOWN_KEYS.len(), 28);
    let default_trace_flag: bool = lh_core::config::DEFAULT_TRACE_ENABLED;
    assert!(default_trace_flag);
    assert!(lh_core::config::KNOWN_KEYS.contains(&"continuation_enabled"));
    assert_eq!(obj["continuation_enabled"], json!(true));
    assert!(cfg.continuation_enabled);
    let cont_off = load_value(json!({"continuation_enabled": false})).unwrap();
    assert!(!cont_off.continuation_enabled);
    assert!(!cont_off.extra.contains_key("continuation_enabled"));
    assert_eq!(obj["production_wire_active_ms"], json!(1_800_000));
    assert_eq!(obj["governance_enabled"], json!(true));
    assert_eq!(obj["intent_gate"], json!("ask"));
    assert_eq!(obj["intent_gate_ask_budget"], json!(3));
    assert_eq!(obj["intent_gate_scope_default"], json!("session"));
    assert_eq!(obj["write_scope_enforce"], json!("advisory"));
    assert_eq!(
        obj["autonomy"],
        json!({
            "cleanup": true,
            "refactor": true,
            "bugfix": true,
            "max_files": 12,
            "max_loc": 400,
            "task_total_files": 40,
            "task_total_loc": 1200,
            "max_scope_extensions": 3,
            "vcs_requirement": "prefer_vcs",
            "backup_dir": ".lighthouse/backup/",
            "backup_keep": 10,
            "backup_exclude": []
        })
    );
    assert_eq!(
        obj["deny_actions"],
        json!([
            "git_push",
            "publish",
            "reset_hard",
            "credential_write",
            "dependency_change",
            "delete_non_temp"
        ])
    );
}

#[test]
fn trace_enabled_only_literal_false_disables() {
    let cfg = load_value(json!({})).unwrap();
    assert!(cfg.trace_enabled);
    assert!(!cfg.extra.contains_key("trace_enabled"));
    for value in [
        json!(true),
        json!("false"),
        json!(0),
        json!(1),
        json!(null),
        json!([]),
        json!({}),
    ] {
        let cfg = load_value(json!({ "trace_enabled": value })).unwrap();
        assert!(cfg.trace_enabled, "value {value}");
        assert!(!cfg.extra.contains_key("trace_enabled"));
    }
    let cfg = load_value(json!({ "trace_enabled": false })).unwrap();
    assert!(!cfg.trace_enabled);
    assert!(!cfg.extra.contains_key("trace_enabled"));
}

#[test]
fn governance_enabled_only_literal_false_disables() {
    let cfg = load_value(json!({})).unwrap();
    assert!(cfg.governance_enabled);
    for value in [
        json!(true),
        json!("false"),
        json!(0),
        json!(null),
        json!([]),
    ] {
        let cfg = load_value(json!({ "governance_enabled": value })).unwrap();
        assert!(cfg.governance_enabled, "value {value}");
    }
    let cfg = load_value(json!({ "governance_enabled": false })).unwrap();
    assert!(!cfg.governance_enabled);
}

#[test]
fn intent_gate_and_scope_and_enforce_normalization() {
    for (value, expected) in [
        ("ask", IntentGate::Ask),
        ("self_fill", IntentGate::SelfFill),
        ("off", IntentGate::Off),
        ("bogus", IntentGate::Ask),
    ] {
        let cfg = load_value(json!({ "intent_gate": value })).unwrap();
        assert_eq!(cfg.intent_gate, expected, "value {value}");
    }
    for bad in [json!(1), json!(null), json!(true)] {
        let cfg = load_value(json!({ "intent_gate": bad.clone() })).unwrap();
        assert_eq!(cfg.intent_gate, IntentGate::Ask, "value {bad}");
    }

    let cfg = load_value(json!({ "intent_gate_ask_budget": 5 })).unwrap();
    assert_eq!(cfg.intent_gate_ask_budget, 5);
    let cfg = load_value(json!({ "intent_gate_ask_budget": 2.9 })).unwrap();
    assert_eq!(cfg.intent_gate_ask_budget, 2);
    let cfg = load_value(json!({ "intent_gate_ask_budget": "7" })).unwrap();
    assert_eq!(cfg.intent_gate_ask_budget, 7);
    for bad in [json!(0), json!(-1), json!("abc"), json!(null), json!([])] {
        let cfg = load_value(json!({ "intent_gate_ask_budget": bad.clone() })).unwrap();
        assert_eq!(cfg.intent_gate_ask_budget, 3, "value {bad}");
    }

    let cfg = load_value(json!({ "intent_gate_scope_default": "global" })).unwrap();
    assert_eq!(cfg.intent_gate_scope_default, IntentScope::Global);
    let cfg = load_value(json!({ "intent_gate_scope_default": "bogus" })).unwrap();
    assert_eq!(cfg.intent_gate_scope_default, IntentScope::Session);

    let cfg = load_value(json!({ "write_scope_enforce": "strict" })).unwrap();
    assert_eq!(cfg.write_scope_enforce, WriteScopeEnforce::Strict);
    let cfg = load_value(json!({ "write_scope_enforce": "bogus" })).unwrap();
    assert_eq!(cfg.write_scope_enforce, WriteScopeEnforce::Advisory);
}

#[test]
fn autonomy_subfields_normalize_independently() {
    let cfg = load_value(json!({ "autonomy": "not-an-object" })).unwrap();
    assert_eq!(cfg.autonomy, Autonomy::default());
    let cfg = load_value(json!({ "autonomy": null })).unwrap();
    assert_eq!(cfg.autonomy, Autonomy::default());

    let cfg = load_value(json!({
        "autonomy": {
            "cleanup": false,
            "refactor": "false",
            "bugfix": 0,
            "max_files": 5,
            "max_loc": 0,
            "task_total_files": "8",
            "task_total_loc": 2.9,
            "max_scope_extensions": -1,
            "vcs_requirement": "require_vcs",
            "backup_dir": ".bk/",
            "backup_keep": 3,
            "backup_exclude": ["dist/", 1, null, "tmp"]
        }
    }))
    .unwrap();
    assert!(!cfg.autonomy.cleanup);
    assert!(cfg.autonomy.refactor, "only literal false disables");
    assert!(cfg.autonomy.bugfix);
    assert_eq!(cfg.autonomy.max_files, 5);
    assert_eq!(cfg.autonomy.max_loc, 400);
    assert_eq!(cfg.autonomy.task_total_files, 8);
    assert_eq!(cfg.autonomy.task_total_loc, 2);
    assert_eq!(cfg.autonomy.max_scope_extensions, 3);
    assert_eq!(cfg.autonomy.vcs_requirement, VcsRequirement::RequireVcs);
    assert_eq!(cfg.autonomy.backup_dir, ".bk/");
    assert_eq!(cfg.autonomy.backup_keep, 3);
    assert_eq!(cfg.autonomy.backup_exclude, vec!["dist/", "tmp"]);

    let cfg = load_value(json!({ "autonomy": { "vcs_requirement": "never_check" } })).unwrap();
    assert_eq!(cfg.autonomy.vcs_requirement, VcsRequirement::NeverCheck);
    let cfg = load_value(json!({ "autonomy": { "vcs_requirement": "bogus" } })).unwrap();
    assert_eq!(cfg.autonomy.vcs_requirement, VcsRequirement::PreferVcs);
    let cfg = load_value(json!({ "autonomy": { "backup_dir": "" } })).unwrap();
    assert_eq!(cfg.autonomy.backup_dir, ".lighthouse/backup/");
    let cfg = load_value(json!({ "autonomy": { "backup_keep": 0 } })).unwrap();
    assert_eq!(cfg.autonomy.backup_keep, 10);
    let cfg = load_value(json!({ "autonomy": { "backup_exclude": "x" } })).unwrap();
    assert!(cfg.autonomy.backup_exclude.is_empty());
}

#[test]
fn deny_actions_normalization() {
    let cfg = load_value(json!({ "deny_actions": [" GIT_PUSH ", 1, "publish", "git_push", "", " DELETE_NON_TEMP "] }))
        .unwrap();
    assert_eq!(
        cfg.deny_actions,
        vec!["git_push", "publish", "delete_non_temp"]
    );
    let cfg = load_value(json!({ "deny_actions": [] })).unwrap();
    assert!(cfg.deny_actions.is_empty());
    for bad in [json!("git_push"), json!(1), json!(null), json!({})] {
        let cfg = load_value(json!({ "deny_actions": bad.clone() })).unwrap();
        assert_eq!(
            cfg.deny_actions,
            vec![
                "git_push",
                "publish",
                "reset_hard",
                "credential_write",
                "dependency_change",
                "delete_non_temp"
            ],
            "value {bad}"
        );
    }
}

#[test]
fn unknown_keys_passthrough_and_relay_require_work_line() {
    let cfg = load_value(json!({
        "launch": "none",
        "relay_require_context": false,
        "relay_require_work_line": true,
        "future_key": { "nested": [1, 2, 3] },
        "another": "x"
    }))
    .unwrap();
    assert!(!cfg.relay_require_context);
    assert!(cfg.relay_require_work_line());
    assert_eq!(
        cfg.extra_value("future_key"),
        Some(&json!({ "nested": [1, 2, 3] }))
    );
    assert_eq!(cfg.extra_value("another"), Some(&json!("x")));
    assert_eq!(
        cfg.extra_value("relay_require_work_line"),
        Some(&json!(true))
    );

    let cfg = load_value(json!({ "relay_require_context": 0 })).unwrap();
    assert!(cfg.relay_require_context, "only literal false disables it");
    let cfg = load_value(json!({ "relay_require_context": "false" })).unwrap();
    assert!(cfg.relay_require_context);

    let cfg = load_value(json!({})).unwrap();
    assert!(
        !cfg.relay_require_work_line(),
        "missing key defaults to false"
    );

    for value in [json!("true"), json!(1), json!(null), json!(false)] {
        let cfg = load_value(json!({ "relay_require_work_line": value })).unwrap();
        assert!(!cfg.relay_require_work_line(), "value {value}");
    }

    let value = serde_json::to_value(&cfg).unwrap();
    assert_eq!(value["launch"], json!("api"));
    assert_eq!(value["enforce"], json!("once"));
}

#[test]
fn positive_integer_keys_floor_or_default() {
    let keys = [
        ("unknown_limit_warn_tokens", 200_000u64),
        ("log_max_bytes", 2_097_152),
        ("state_lock_timeout_ms", 3_000),
        ("api_timeout_ms", 6_000),
        ("api_attempts", 2),
        ("freshness_ms", 300_000),
        ("wire_active_ms", 300_000),
        ("stale_remind_ms", 600_000),
        ("stale_block_ms", 1_200_000),
        ("stale_remind_interval_ms", 300_000),
        ("production_wire_active_ms", 1_800_000),
    ];
    for (key, default) in keys {
        let get = |cfg: &Config| -> u64 {
            match key {
                "unknown_limit_warn_tokens" => cfg.unknown_limit_warn_tokens,
                "log_max_bytes" => cfg.log_max_bytes,
                "state_lock_timeout_ms" => cfg.state_lock_timeout_ms,
                "api_timeout_ms" => cfg.api_timeout_ms,
                "api_attempts" => cfg.api_attempts,
                "freshness_ms" => cfg.freshness_ms,
                "wire_active_ms" => cfg.wire_active_ms,
                "stale_remind_ms" => cfg.stale_remind_ms,
                "stale_block_ms" => cfg.stale_block_ms,
                "stale_remind_interval_ms" => cfg.stale_remind_interval_ms,
                "production_wire_active_ms" => cfg.production_wire_active_ms,
                _ => unreachable!(),
            }
        };
        let with = |v: serde_json::Value| load_value(json!({ key: v })).unwrap();
        assert_eq!(get(&with(json!(123.9))), 123, "{key} floor");
        assert_eq!(get(&with(json!("456"))), 456, "{key} numeric string");
        assert_eq!(get(&with(json!(true))), 1, "{key} bool");
        for bad in [
            json!(0),
            json!(-5),
            json!("abc"),
            json!(null),
            json!([]),
            json!({}),
        ] {
            assert_eq!(get(&with(bad.clone())), default, "{key} invalid {bad}");
        }
    }
    let cfg = load_value(json!({ "production_wire_active_ms": 900_000 })).unwrap();
    assert_eq!(cfg.production_wire_active_ms, 900_000);
}

#[test]
fn log_keep_bounds_and_enforce_normalization() {
    let get = |v: serde_json::Value| load_value(json!({ "log_keep": v })).unwrap().log_keep;
    assert_eq!(get(json!(99)), 20);
    assert_eq!(get(json!(4.9)), 4);
    assert_eq!(get(json!("2")), 2);
    assert_eq!(get(json!(1e9)), 20);
    assert_eq!(get(json!(0)), 3);
    assert_eq!(get(json!(-1)), 3);
    assert_eq!(get(json!("x")), 3);

    assert_eq!(
        load_value(json!({ "enforce": "every-turn" }))
            .unwrap()
            .enforce,
        Enforce::EveryTurn
    );
    assert_eq!(
        load_value(json!({ "enforce": "bogus" })).unwrap().enforce,
        Enforce::Once
    );
    assert_eq!(
        load_value(json!({ "model_limit": "100000" }))
            .unwrap()
            .model_limit,
        Some(100000.0)
    );
    assert_eq!(
        load_value(json!({ "model_limit": 0 })).unwrap().model_limit,
        None
    );
    assert_eq!(
        load_value(json!({ "model_limit": -1 }))
            .unwrap()
            .model_limit,
        None
    );
    assert_eq!(
        load_value(json!({ "model_limit": "abc" }))
            .unwrap()
            .model_limit,
        None
    );
}
