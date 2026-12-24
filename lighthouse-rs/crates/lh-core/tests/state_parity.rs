mod common;

use common::TempDir;
use lh_core::state::ALERT_KEYS;
use lh_core::{
    Paths, SessionStatus, State, UpdateOptions, load_state, load_state_with_now, prune_state,
    save_state, update_state, with_suffix,
};
use serde_json::{Value, json};

const NOW: i64 = 1_700_000_000_000;

fn write_state(paths: &Paths, value: &Value) {
    paths.ensure_dirs().unwrap();
    std::fs::write(&paths.state_file, value.to_string()).unwrap();
}

#[test]
fn missing_state_file_returns_empty_state() {
    let tmp = TempDir::new("st-empty");
    let paths = Paths::new(tmp.path());
    let state = load_state(&paths).unwrap();
    assert_eq!(state, State::empty());
    assert_eq!(state.version, 4);
    assert_eq!(state.current, None);
    assert!(state.sessions.is_empty());
    assert!(state.goals.is_empty());
    assert!(state.handoffs.is_empty());
    assert!(state.extra.is_empty());
}

#[test]
fn state_normalization_defaults_and_unknown_preservation() {
    let tmp = TempDir::new("st-norm");
    let paths = Paths::new(tmp.path());
    write_state(
        &paths,
        &json!({
            "version": 1,
            "future_top_level": { "keep": true },
            "sessions": {
                "s1": {
                    "cwd": "C:/proj",
                    "last_seen": NOW - 1000,
                    "goal_id": "goal_s1",
                    "registration_error": "x",
                    "goal_title": "T",
                    "unknown_field": [1, 2]
                },
                "bad": "not-an-object",
                "arr": [1, 2]
            }
        }),
    );
    let state = load_state_with_now(&paths, NOW).unwrap();
    assert_eq!(state.version, 1);
    assert_eq!(state.current, None);
    assert!(state.goals.is_empty());
    assert!(state.handoffs.is_empty());
    assert_eq!(
        state.extra.get("future_top_level"),
        Some(&json!({"keep": true}))
    );
    assert_eq!(state.sessions.len(), 1, "non-object sessions removed");
    let s1 = state.sessions.get("s1").unwrap();
    assert_eq!(s1.status, SessionStatus::Active);
    assert_eq!(s1.measure, None);
    assert!(s1.subagents.is_empty());
    for key in ALERT_KEYS {
        assert!(s1.alerts.get(key).is_some(), "missing alert key {key}");
    }
    assert_eq!(s1.alerts.fields.len(), 13);
    assert_eq!(s1.alerts.get("soft"), Some(&json!(false)));
    assert_eq!(s1.alerts.get("last_pct"), Some(&json!(null)));
    assert_eq!(s1.extra.get("cwd"), Some(&json!("C:/proj")));
    assert_eq!(s1.extra.get("registration_error"), Some(&json!("x")));
    assert_eq!(s1.extra.get("goal_title"), Some(&json!("T")));
    assert_eq!(s1.extra.get("unknown_field"), Some(&json!([1, 2])));
    assert_eq!(s1.last_seen(), (NOW - 1000) as f64);
    assert_eq!(s1.goal_id(), Some("goal_s1"));

    // Serializing back keeps unknown fields and the 13 alert keys.
    let out = serde_json::to_value(&state).unwrap();
    assert_eq!(out["future_top_level"]["keep"], json!(true));
    assert_eq!(out["sessions"]["s1"]["registration_error"], json!("x"));
    assert_eq!(out["sessions"]["s1"]["alerts"]["measure_blocks"], json!(0));
    assert_eq!(out["version"], json!(1));
}

#[test]
fn alerts_merge_preserves_existing_and_unknown_keys() {
    let tmp = TempDir::new("st-alerts");
    let paths = Paths::new(tmp.path());
    write_state(
        &paths,
        &json!({
            "sessions": {
                "s1": { "alerts": { "soft": true, "last_pct": 42.5, "custom_alert": 7 } },
                "s2": { "alerts": [1, 2] },
                "s3": { "alerts": "weird" }
            }
        }),
    );
    let state = load_state_with_now(&paths, NOW).unwrap();
    let s1 = state.sessions.get("s1").unwrap();
    assert_eq!(s1.alerts.fields.len(), 14);
    assert_eq!(s1.alerts.get("soft"), Some(&json!(true)));
    assert_eq!(s1.alerts.get("last_pct"), Some(&json!(42.5)));
    assert_eq!(s1.alerts.get("custom_alert"), Some(&json!(7)));
    assert_eq!(s1.alerts.get("stop"), Some(&json!(false)));
    for id in ["s2", "s3"] {
        let alerts = &state.sessions.get(id).unwrap().alerts;
        assert_eq!(alerts.fields.len(), 13, "{id}");
        assert_eq!(alerts.get("soft"), Some(&json!(false)));
    }
}

#[test]
fn status_measure_and_subagents_normalization() {
    let tmp = TempDir::new("st-sub");
    let paths = Paths::new(tmp.path());
    write_state(
        &paths,
        &json!({
            "sessions": {
                "s1": {
                    "status": "handed_off",
                    "measure": { "tokens": 10, "custom": 1 },
                    "subagents": {
                        "": { "started_at": NOW },
                        "no_start": {},
                        "zero_start": { "started_at": 0 },
                        "bad_start": { "started_at": "abc" },
                        "expired": { "started_at": NOW - 7_200_001 },
                        "fresh": { "started_at": NOW - 1000, "agent": "agent-1" },
                        "non_object": "x"
                    }
                },
                "s2": { "status": "bogus", "measure": [1], "subagents": [1] },
                "s3": { "status": "ended", "measure": null, "subagents": { "a": { "started_at": NOW - 7_200_000 } } }
            }
        }),
    );
    let state = load_state_with_now(&paths, NOW).unwrap();
    let s1 = state.sessions.get("s1").unwrap();
    assert_eq!(s1.status, SessionStatus::HandedOff);
    assert_eq!(
        s1.measure.as_ref().and_then(|m| m.get("tokens")),
        Some(&json!(10))
    );
    assert_eq!(
        s1.measure.as_ref().and_then(|m| m.get("custom")),
        Some(&json!(1))
    );
    // L09: only empty-name / non-object subagent entries are dropped; expired and legacy
    // markers (missing / zero / non-numeric started_at) are preserved until reconciled.
    let names: Vec<&str> = s1.subagents.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        vec!["bad_start", "expired", "fresh", "no_start", "zero_start"]
    );
    assert_eq!(s1.subagents["fresh"]["agent"], json!("agent-1"));
    assert_eq!(
        s1.subagents["expired"]["started_at"],
        json!(NOW - 7_200_001)
    );

    let s2 = state.sessions.get("s2").unwrap();
    assert_eq!(s2.status, SessionStatus::Active);
    assert_eq!(s2.measure, None);
    assert!(s2.subagents.is_empty());

    let s3 = state.sessions.get("s3").unwrap();
    assert_eq!(s3.status, SessionStatus::Ended);
    assert_eq!(s3.subagents.len(), 1, "exactly at TTL edge is kept");
}

#[test]
fn skip_until_expired_resets_alerts_but_future_keeps_them() {
    let tmp = TempDir::new("st-skip");
    let paths = Paths::new(tmp.path());
    write_state(
        &paths,
        &json!({
            "sessions": {
                "expired": {
                    "skip_until": NOW - 1,
                    "skip_reason": "user",
                    "alerts": { "soft": true, "custom_alert": 1 }
                },
                "string_expired": { "skip_until": (NOW - 5).to_string() },
                "future": {
                    "skip_until": NOW + 60_000,
                    "skip_reason": "user",
                    "alerts": { "soft": true }
                },
                "zero": { "skip_until": 0, "skip_reason": null }
            }
        }),
    );
    let state = load_state_with_now(&paths, NOW).unwrap();
    let expired = state.sessions.get("expired").unwrap();
    assert_eq!(expired.extra.get("skip_until"), Some(&json!(0)));
    assert_eq!(expired.extra.get("skip_reason"), Some(&json!(null)));
    assert_eq!(expired.alerts.fields.len(), 13);
    assert_eq!(expired.alerts.get("soft"), Some(&json!(false)));
    assert!(expired.alerts.get("custom_alert").is_none());

    let string_expired = state.sessions.get("string_expired").unwrap();
    assert_eq!(string_expired.extra.get("skip_until"), Some(&json!(0)));
    assert_eq!(string_expired.extra.get("skip_reason"), Some(&json!(null)));
    assert_eq!(string_expired.alerts.get("soft"), Some(&json!(false)));

    let future = state.sessions.get("future").unwrap();
    assert_eq!(future.extra.get("skip_until"), Some(&json!(NOW + 60_000)));
    assert_eq!(future.alerts.get("soft"), Some(&json!(true)));

    let zero = state.sessions.get("zero").unwrap();
    assert_eq!(zero.extra.get("skip_until"), Some(&json!(0)));
}

#[test]
fn current_normalization() {
    let tmp = TempDir::new("st-cur");
    let paths = Paths::new(tmp.path());
    write_state(
        &paths,
        &json!({ "current": "s1", "sessions": { "s1": {} } }),
    );
    assert_eq!(
        load_state_with_now(&paths, NOW).unwrap().current.as_deref(),
        Some("s1")
    );

    write_state(
        &paths,
        &json!({ "current": "ghost", "sessions": { "s1": {} } }),
    );
    assert_eq!(load_state_with_now(&paths, NOW).unwrap().current, None);

    write_state(
        &paths,
        &json!({ "current": "bad", "sessions": { "bad": "nope" } }),
    );
    assert_eq!(load_state_with_now(&paths, NOW).unwrap().current, None);

    write_state(&paths, &json!({ "current": 5, "sessions": {} }));
    assert_eq!(load_state_with_now(&paths, NOW).unwrap().current, None);
}

#[test]
fn invalid_state_structure_errors() {
    let tmp = TempDir::new("st-invalid");
    let paths = Paths::new(tmp.path());
    for value in [
        json!([]),
        json!("str"),
        json!(42),
        json!(null),
        json!({}),
        json!({ "foo": 1 }),
        json!({ "sessions": null }),
        json!({ "sessions": [] }),
        json!({ "sessions": "x" }),
    ] {
        write_state(&paths, &value);
        let err = load_state_with_now(&paths, NOW).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("灯塔状态结构无效"), "input {value}: {msg}");
        assert!(msg.contains("已拒绝按空状态继续"), "input {value}: {msg}");
    }
}

#[test]
fn goals_array_and_handoffs_object_are_normalized() {
    let tmp = TempDir::new("st-goals");
    let paths = Paths::new(tmp.path());
    write_state(
        &paths,
        &json!({
            "sessions": {},
            "goals": [1, 2],
            "handoffs": { "a": 1 }
        }),
    );
    let state = load_state_with_now(&paths, NOW).unwrap();
    assert!(state.goals.is_empty());
    assert!(state.handoffs.is_empty());
}

#[test]
fn host_existing_160_recover_from_valid_bak() {
    let tmp = TempDir::new("st-bak");
    let paths = Paths::new(tmp.path());
    let good = json!({
        "version": 3,
        "current": "session_a",
        "sessions": { "session_a": { "cwd": "C:/p", "last_seen": NOW - 10 } },
        "goals": {},
        "handoffs": []
    });
    write_state(&paths, &good);
    std::fs::copy(
        &paths.state_file,
        lh_core::with_suffix(&paths.state_file, ".bak"),
    )
    .unwrap();
    std::fs::write(&paths.state_file, "{ broken").unwrap();
    let recovered = load_state_with_now(&paths, NOW).unwrap();
    assert!(recovered.sessions.contains_key("session_a"));
    assert_eq!(recovered.current.as_deref(), Some("session_a"));
}

#[test]
fn host_existing_143_save_state_creates_bak_and_pretty_json() {
    let tmp = TempDir::new("st-save");
    let paths = Paths::new(tmp.path());
    let mut state = State::empty();
    state.extra.insert("marker".into(), json!(1));
    save_state(&paths, &state).unwrap();
    assert!(paths.state_file.exists());
    assert!(!lh_core::with_suffix(&paths.state_file, ".bak").exists());

    state.extra.insert("marker".into(), json!(2));
    save_state(&paths, &state).unwrap();
    let bak_path = lh_core::with_suffix(&paths.state_file, ".bak");
    assert!(bak_path.exists(), "state.json.bak must be generated");
    let bak: Value = serde_json::from_str(&std::fs::read_to_string(&bak_path).unwrap()).unwrap();
    assert_eq!(bak["marker"], json!(1));
    let current: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.state_file).unwrap()).unwrap();
    assert_eq!(current["marker"], json!(2));
    assert_eq!(current["version"], json!(4));

    let text = std::fs::read_to_string(&paths.state_file).unwrap();
    assert!(text.starts_with("{\n  \""), "2-space pretty JSON: {text}");
    // No tmp leftovers after a successful save.
    let names: Vec<String> = std::fs::read_dir(&paths.state_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        !names.iter().any(|n| n.contains(".tmp-")),
        "leftover tmp files: {names:?}"
    );
}

#[test]
fn prune_old_sessions_but_keep_current() {
    let tmp = TempDir::new("prune-age");
    let paths = Paths::new(tmp.path());
    let day = 24 * 3600 * 1000i64;
    write_state(
        &paths,
        &json!({
            "current": "cur",
            "sessions": {
                "cur": { "last_seen": NOW - 8 * day },
                "old": { "last_seen": NOW - 8 * day },
                "recent": { "last_seen": NOW - 6 * day },
                "fresh": { "last_seen": NOW - 1000 },
                "missing": {}
            }
        }),
    );
    let mut state = load_state_with_now(&paths, NOW).unwrap();
    prune_state(&mut state, NOW);
    let mut ids: Vec<&str> = state.sessions.keys().map(String::as_str).collect();
    ids.sort();
    assert_eq!(ids, vec!["cur", "fresh", "recent"]);
    assert_eq!(state.current.as_deref(), Some("cur"));
}

#[test]
fn prune_sessions_over_200() {
    let tmp = TempDir::new("prune-sess");
    let paths = Paths::new(tmp.path());
    let mut sessions = serde_json::Map::new();
    for i in 0..205 {
        sessions.insert(format!("s{i:03}"), json!({ "last_seen": NOW - 10_000 + i }));
    }
    write_state(
        &paths,
        &json!({ "current": "s204", "sessions": Value::Object(sessions) }),
    );
    let mut state = load_state_with_now(&paths, NOW).unwrap();
    prune_state(&mut state, NOW);
    assert_eq!(state.sessions.len(), 200);
    for i in 0..5 {
        assert!(!state.sessions.contains_key(&format!("s{i:03}")));
    }
    assert!(state.sessions.contains_key("s005"));
    assert!(state.sessions.contains_key("s204"));

    // Node keeps `current` even when it is among the oldest: 201 remain in that corner.
    let mut sessions = serde_json::Map::new();
    for i in 0..205 {
        sessions.insert(format!("s{i:03}"), json!({ "last_seen": NOW - 10_000 + i }));
    }
    write_state(
        &paths,
        &json!({ "current": "s000", "sessions": Value::Object(sessions) }),
    );
    let mut state = load_state_with_now(&paths, NOW).unwrap();
    prune_state(&mut state, NOW);
    assert_eq!(state.sessions.len(), 201);
    assert!(state.sessions.contains_key("s000"));
    assert_eq!(state.current.as_deref(), Some("s000"));
}

#[test]
fn prune_goals_over_200_only_unreferenced() {
    let tmp = TempDir::new("prune-goals");
    let paths = Paths::new(tmp.path());
    let mut goals = serde_json::Map::new();
    for i in 0..205 {
        goals.insert(
            format!("g{i:03}"),
            json!({ "id": format!("g{i:03}"), "updated_at": 1000 + i }),
        );
    }
    write_state(
        &paths,
        &json!({
            "sessions": {
                "s1": { "last_seen": NOW - 1000, "goal_id": "g000" },
                "s2": { "last_seen": NOW - 1000, "goal_id": "g001" }
            },
            "goals": Value::Object(goals)
        }),
    );
    let mut state = load_state_with_now(&paths, NOW).unwrap();
    prune_state(&mut state, NOW);
    assert_eq!(state.goals.len(), 200);
    assert!(state.goals.contains_key("g000"), "referenced oldest kept");
    assert!(state.goals.contains_key("g001"), "referenced kept");
    assert!(!state.goals.contains_key("g002"));
    assert!(!state.goals.contains_key("g006"));
    assert!(state.goals.contains_key("g007"));
}

#[test]
fn prune_handoffs_keep_last_50_and_invalid_current() {
    let tmp = TempDir::new("prune-h");
    let paths = Paths::new(tmp.path());
    let handoffs: Vec<Value> = (0..60).map(|i| json!({ "i": i })).collect();
    write_state(
        &paths,
        &json!({ "current": "ghost", "sessions": {}, "handoffs": handoffs }),
    );
    let mut state = load_state_with_now(&paths, NOW).unwrap();
    // current "ghost" is already nulled by loadState; set it back to exercise prune.
    state.current = Some("ghost".to_string());
    prune_state(&mut state, NOW);
    assert_eq!(state.current, None);
    assert_eq!(state.handoffs.len(), 50);
    assert_eq!(state.handoffs.first().unwrap().get("i"), Some(&json!(10)));
    assert_eq!(state.handoffs.last().unwrap().get("i"), Some(&json!(59)));
}

#[test]
fn unknown_fields_roundtrip_at_every_level() {
    let tmp = TempDir::new("st-round");
    let paths = Paths::new(tmp.path());
    write_state(
        &paths,
        &json!({
            "version": 3,
            "current": "s1",
            "future_v4": { "x": 1 },
            "sessions": {
                "s1": {
                    "status": "active",
                    "cwd": "C:/p",
                    "last_seen": NOW,
                    "goal_id": "g1",
                    "goal_title": "title",
                    "goal_objective": "obj",
                    "goal_archive": "C:/p/.lighthouse/goals/x.md",
                    "registration_error": "err",
                    "id_announced": true,
                    "skip_until": 0,
                    "skip_reason": null,
                    "subagent_last_seen": 0,
                    "log_last": "x",
                    "intent": { "kind": "complete" }
                }
            },
            "goals": {
                "g1": {
                    "id": "g1",
                    "project_root": "C:/p",
                    "title": null,
                    "objective": null,
                    "archive_path": "C:/p/.lighthouse/goals/x.md",
                    "created_at": 1,
                    "updated_at": 2,
                    "last_session_id": "s1",
                    "status": "active",
                    "generation": 1,
                    "continuation": { "granted": true }
                }
            },
            "handoffs": [
                { "id": "h_1", "generation": 1, "state_manifest": { "sha": "abc" }, "future_field": [1] }
            ]
        }),
    );
    let state = load_state_with_now(&paths, NOW).unwrap();
    let out = serde_json::to_value(&state).unwrap();
    assert_eq!(out["future_v4"], json!({ "x": 1 }));
    for key in [
        "cwd",
        "goal_id",
        "goal_title",
        "goal_objective",
        "goal_archive",
        "registration_error",
        "id_announced",
        "skip_until",
        "skip_reason",
        "log_last",
    ] {
        assert_eq!(
            out["sessions"]["s1"][key],
            json!({
                "cwd": "C:/p", "goal_id": "g1", "goal_title": "title", "goal_objective": "obj",
                "goal_archive": "C:/p/.lighthouse/goals/x.md", "registration_error": "err",
                "id_announced": true, "skip_until": 0, "skip_reason": null, "log_last": "x"
            })[key],
            "session key {key}"
        );
    }
    assert_eq!(
        out["sessions"]["s1"]["intent"],
        json!({ "kind": "complete" })
    );
    assert_eq!(out["goals"]["g1"]["generation"], json!(1));
    assert_eq!(
        out["goals"]["g1"]["continuation"],
        json!({ "granted": true })
    );
    assert_eq!(out["goals"]["g1"]["title"], json!(null));
    assert_eq!(out["handoffs"][0]["generation"], json!(1));
    assert_eq!(out["handoffs"][0]["future_field"], json!([1]));

    // And the typed model reads goal helpers back.
    let goal = state.goals.get("g1").unwrap();
    assert_eq!(goal.id(), Some("g1"));
    assert_eq!(goal.project_root(), Some("C:/p"));
    assert_eq!(goal.updated_at(), 2.0);
}

#[test]
fn update_state_mutator_runs_under_lock_and_releases_it() {
    let tmp = TempDir::new("st-update");
    let paths = Paths::new(tmp.path());
    let result: Option<u64> = update_state(&paths, &UpdateOptions::default(), |state| {
        let n = state
            .extra
            .get("test_counter")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        state.extra.insert("test_counter".into(), json!(n));
        n
    })
    .unwrap();
    assert_eq!(result, Some(1));
    assert!(!paths.lock_file.exists(), "lock released");
    let loaded = load_state(&paths).unwrap();
    assert_eq!(loaded.extra.get("test_counter"), Some(&json!(1)));
}

#[test]
fn structure_error_does_not_fall_back_to_valid_bak() {
    let tmp = TempDir::new("st-nofallback");
    let paths = Paths::new(tmp.path());
    write_state(&paths, &json!({ "version": 3, "sessions": { "s1": {} } }));
    std::fs::copy(&paths.state_file, with_suffix(&paths.state_file, ".bak")).unwrap();
    // Main parses as JSON but is not a valid state object: Node does not try .bak.
    std::fs::write(&paths.state_file, json!({ "foo": 1 }).to_string()).unwrap();
    let err = load_state_with_now(&paths, NOW).unwrap_err();
    assert!(err.to_string().contains("灯塔状态结构无效"), "{err}");
}

#[test]
fn missing_main_file_ignores_bak_and_returns_empty() {
    let tmp = TempDir::new("st-missing-main");
    let paths = Paths::new(tmp.path());
    write_state(
        &paths,
        &json!({ "version": 3, "sessions": { "s1": { "last_seen": NOW } } }),
    );
    std::fs::rename(&paths.state_file, with_suffix(&paths.state_file, ".bak")).unwrap();
    let state = load_state_with_now(&paths, NOW).unwrap();
    assert_eq!(
        state,
        State::empty(),
        "Node only reads .bak when main exists but is unparseable"
    );
}
