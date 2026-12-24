//! L09 core tests: state v4 migration/export, prompt revision, capsule validation,
//! subagent reconciliation hardening (R03/R04), revival/generation rules (R06/R07),
//! R14 activation status, and adopt current-head checks.

mod l06_support;
mod l07_support;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use lh_core::state::{Session, empty_alerts_map};
use lh_core::state_v4::int_at_least;
use lh_core::subagents::{
    reconcile_subagent_markers, running_subagents, subagent_markers, subagent_markers_all,
};
use lh_core::tools::{tool_adopt_handoff, tool_get_context_status};
use lh_core::{
    Goal, Handoff, HeadResolution, Paths, SessionStatus, State, UpdateOptions,
    V4_EXPORT_HIT_FIELDS, canonical_json_sha256, capsule_status_view, collect_v4_export,
    finalized_activation_status, goal_head, handoff_generation, handoff_legacy_unverified,
    last_user_prompt_at_of, load_state, migrate_state_v4, positive_int, prompt_revision_for,
    revived_same_goal, save_state, update_state, v4_export_required, v4_sha256_hex,
    validate_state_manifest,
};
use serde_json::{Map, Value, json};

use l06_support::{
    L06Fixture, TempHome, add_registered_session, api_args, default_goal_id, mk_session,
    record_adopt_call, record_switch_call, with_extra,
};

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct FileCleanup(PathBuf);

impl Drop for FileCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn mutate_state<F: FnOnce(&mut State)>(paths: &Paths, f: F) {
    update_state(
        paths,
        &UpdateOptions {
            timeout_ms: Some(5000),
            required: true,
        },
        f,
    )
    .expect("update_state");
}

fn user_prompt_submit(paths: &Paths, sid: &str, now: i64) {
    mutate_state(paths, |s| {
        let _ =
            lh_core::register_session(s, paths, sid, None, "user-prompt-submit", "payload", now);
    });
}

fn goal_from(map: Value) -> Goal {
    Goal::new(map.as_object().cloned().unwrap_or_default())
}

fn handoff_from(map: Value) -> Handoff {
    Handoff::new(map.as_object().cloned().unwrap_or_default())
}

fn switch_call(fx: &L06Fixture, sid: &str, args: &Value) -> lh_core::Result<Value> {
    record_switch_call(&fx.home, sid, args);
    l07_support::tool_request_window_switch(&fx.paths(), args)
}

fn err_text(result: lh_core::Result<Value>) -> String {
    match result {
        Ok(value) => panic!("expected error, got {value}"),
        Err(err) => err.message().to_string(),
    }
}

// ---------------------------------------------------------------- state v4

#[test]
fn migrate_state_v4_is_idempotent_and_preserves_real_generations() {
    let mut state = State::empty();
    state.goals.insert(
        "g1".into(),
        goal_from(json!({"id": "g1", "generation": 2, "continuation": {"status": "active"}})),
    );
    state.goals.insert(
        "g2".into(),
        goal_from(json!({"id": "g2", "custom": "keep"})),
    );
    state.handoffs.push(handoff_from(json!({
        "id": "h1",
        "generation": 2,
        "legacy_unverified": false,
        "state_manifest": {"capsule_id": "c1"},
        "unknown_field": [1, 2],
    })));
    state.handoffs.push(handoff_from(json!({"id": "h2"})));
    state
        .handoffs
        .push(handoff_from(json!({"id": "h3", "state_manifest": {}})));

    migrate_state_v4(&mut state);
    let once = state.clone();
    migrate_state_v4(&mut state);
    assert_eq!(state, once, "migration must be idempotent");
    assert_eq!(state.version, 4);

    let g1 = state.goals.get("g1").unwrap();
    assert_eq!(
        g1.get("generation"),
        Some(&json!(2)),
        "real generation kept"
    );
    assert_eq!(g1.get("continuation"), Some(&json!({"status": "active"})));
    let g2 = state.goals.get("g2").unwrap();
    assert_eq!(g2.get("generation"), Some(&json!(1)));
    assert_eq!(g2.get("custom"), Some(&json!("keep")));

    let h1 = &state.handoffs[0];
    assert_eq!(h1.get("generation"), Some(&json!(2)));
    assert_eq!(h1.get("legacy_unverified"), Some(&json!(false)));
    assert_eq!(h1.get("unknown_field"), Some(&json!([1, 2])));
    let h2 = &state.handoffs[1];
    assert_eq!(h2.get("generation"), Some(&json!(1)));
    assert_eq!(h2.get("legacy_unverified"), Some(&json!(true)));
    let h3 = &state.handoffs[2];
    assert_eq!(h3.get("generation"), Some(&json!(1)));
    assert_eq!(h3.get("legacy_unverified"), Some(&json!(false)));
}

#[test]
fn load_is_read_only_and_first_write_upgrades_to_v4() {
    let home = TempHome::new("l09-mig");
    let _cleanup = Cleanup(home.path().to_path_buf());
    let paths = home.paths();
    paths.ensure_dirs().unwrap();
    let raw = json!({
        "version": 3,
        "sessions": {},
        "goals": {"g_old": {"title": "旧目标", "custom": "keep"}},
        "handoffs": [{"id": "h_old", "goal_id": "g_old", "status": "delivered", "to": "s_x", "unknown_field": 123}]
    });
    std::fs::write(&paths.state_file, raw.to_string()).unwrap();
    let before = std::fs::read(&paths.state_file).unwrap();
    let loaded = load_state(&paths).unwrap();
    assert_eq!(loaded.version, 3, "load keeps the file's numeric version");
    assert_eq!(
        std::fs::read(&paths.state_file).unwrap(),
        before,
        "load_state must not touch state.json"
    );

    mutate_state(&paths, |s| {
        s.extra.insert("harmless".into(), json!(1));
    });
    let disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.state_file).unwrap()).unwrap();
    assert_eq!(disk["version"], json!(4));
    assert_eq!(disk["goals"]["g_old"]["generation"], json!(1));
    assert_eq!(disk["goals"]["g_old"]["custom"], json!("keep"));
    assert!(
        disk["goals"]["g_old"]
            .get("current_handoff_id")
            .map(|v| v.is_null())
            .unwrap_or(true)
    );
    assert_eq!(disk["handoffs"][0]["generation"], json!(1));
    assert_eq!(disk["handoffs"][0]["legacy_unverified"], json!(true));
    assert_eq!(disk["handoffs"][0]["unknown_field"], json!(123));
}

#[test]
fn v4_to_v3_to_v4_roundtrip_keeps_real_generations() {
    let home = TempHome::new("l09-mig-n1");
    let _cleanup = Cleanup(home.path().to_path_buf());
    let paths = home.paths();
    paths.ensure_dirs().unwrap();
    let degraded = json!({
        "version": 3,
        "sessions": {},
        "goals": {"g1": {"generation": 3, "current_handoff_id": "h2", "current_generation": 3, "head_revision": 2}},
        "handoffs": [
            {"id": "h1", "goal_id": "g1", "generation": 2, "status": "launched", "superseded_by": "h2", "superseded_at": 111},
            {"id": "h2", "goal_id": "g1", "generation": 3, "status": "delivered", "legacy_unverified": false,
             "state_manifest": {"capsule_id": "c1"}, "state_manifest_sha256": "abc", "prompt_revision": "sha256:x"}
        ]
    });
    std::fs::write(&paths.state_file, degraded.to_string()).unwrap();
    let loaded = load_state(&paths).unwrap();
    assert_eq!(loaded.version, 3);

    mutate_state(&paths, |s| {
        s.extra.insert("extra_marker".into(), json!(1));
    });
    let disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.state_file).unwrap()).unwrap();
    assert_eq!(disk["version"], json!(4));
    assert_eq!(disk["goals"]["g1"]["generation"], json!(3));
    assert_eq!(disk["goals"]["g1"]["current_handoff_id"], json!("h2"));
    assert_eq!(disk["goals"]["g1"]["current_generation"], json!(3));
    assert_eq!(disk["goals"]["g1"]["head_revision"], json!(2));
    assert_eq!(disk["handoffs"][0]["generation"], json!(2));
    assert_eq!(disk["handoffs"][0]["superseded_by"], json!("h2"));
    assert_eq!(disk["handoffs"][0]["superseded_at"], json!(111));
    assert_eq!(disk["handoffs"][1]["generation"], json!(3));
    assert_eq!(
        disk["handoffs"][1]["legacy_unverified"],
        json!(false),
        "existing legacy_unverified=false must not be refilled as true"
    );
    assert_eq!(
        disk["handoffs"][1]["state_manifest"]["capsule_id"],
        json!("c1")
    );
    assert_eq!(disk["handoffs"][1]["state_manifest_sha256"], json!("abc"));
    assert_eq!(disk["handoffs"][1]["prompt_revision"], json!("sha256:x"));
}

#[test]
fn legacy_subagent_markers_are_preserved_on_load() {
    let home = TempHome::new("l09-legacy-markers");
    let _cleanup = Cleanup(home.path().to_path_buf());
    let paths = home.paths();
    paths.ensure_dirs().unwrap();
    let now = 1_700_000_000_000i64;
    let raw = json!({
        "version": 3,
        "sessions": {
            "s1": {
                "subagents": {
                    "": {"started_at": now},
                    "non_object": "x",
                    "no_start": {},
                    "zero_start": {"started_at": 0},
                    "bad_start": {"started_at": "abc"},
                    "expired": {"started_at": now - 7_200_001},
                    "fresh": {"started_at": now - 1000}
                }
            }
        }
    });
    std::fs::write(&paths.state_file, raw.to_string()).unwrap();
    let state = lh_core::load_state_with_now(&paths, now).unwrap();
    let sess = state.sessions.get("s1").unwrap();
    let names: Vec<&str> = sess.subagents.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        vec!["bad_start", "expired", "fresh", "no_start", "zero_start"]
    );

    let all = subagent_markers_all(Some(sess));
    let all_names: Vec<&str> = all.iter().map(|m| m.agent_id.as_str()).collect();
    assert_eq!(
        all_names,
        vec!["bad_start", "expired", "fresh", "no_start", "zero_start"]
    );
    for marker in &all {
        if marker.agent_id == "fresh" {
            assert_eq!(marker.started_at, (now - 1000) as f64);
        } else if marker.agent_id == "expired" {
            assert_eq!(marker.started_at, (now - 7_200_001) as f64);
        } else {
            assert_eq!(marker.started_at, 0.0, "legacy unparseable -> 0");
        }
        assert_eq!(marker.source, "marker");
    }
    let ttl = subagent_markers(Some(sess), now);
    assert_eq!(ttl.len(), 1);
    assert_eq!(ttl[0].agent_id, "fresh");
    assert!(subagent_markers_all(None).is_empty());
}

#[test]
fn v4_export_required_depends_on_fields_not_version() {
    let plain = State {
        version: 3,
        ..State::empty()
    };
    assert!(!v4_export_required(&plain));

    let mut b = State {
        version: 3,
        ..State::empty()
    };
    b.goals
        .insert("g".into(), goal_from(json!({"id": "g", "generation": 1})));
    assert!(v4_export_required(&b));
    let export_b = collect_v4_export(&b, 12345);
    assert_eq!(export_b["exported_at"], json!(12345));
    assert_eq!(export_b["state_version"], json!(3));
    assert_eq!(export_b["hit_fields"], json!(["goals[].generation"]));
    assert_eq!(export_b["goals"]["g"]["generation"], json!(1));

    let mut c = State {
        version: 4,
        ..State::empty()
    };
    c.sessions.insert("s1".into(), Session::default());
    assert!(
        !v4_export_required(&c),
        "version alone never triggers export"
    );

    let mut d = State {
        version: 4,
        ..State::empty()
    };
    d.goals.insert(
        "g".into(),
        goal_from(json!({"id": "g", "generation": 1, "continuation": {"status": "active"}})),
    );
    d.handoffs.push(handoff_from(json!({
        "id": "h1",
        "goal_id": "g",
        "state_manifest": {},
        "prompt_revision": "r",
        "superseded_by": "x"
    })));
    assert!(v4_export_required(&d));
    let export_d = collect_v4_export(&d, 999);
    assert_eq!(
        export_d["hit_fields"],
        json!([
            "goals[].generation",
            "goals[].continuation",
            "handoffs[].state_manifest",
            "handoffs[].prompt_revision",
            "handoffs[].superseded_by"
        ])
    );
    assert_eq!(export_d["state_version"], json!(4));
    assert_eq!(
        export_d["goals"]["g"]["continuation"],
        json!({"status": "active"})
    );
    assert_eq!(export_d["goals"]["g"]["generation"], json!(1));
    assert_eq!(export_d["handoffs"][0]["id"], json!("h1"));
    assert_eq!(export_d["handoffs"][0]["state_manifest"], json!({}));
    assert_eq!(export_d["handoffs"][0]["prompt_revision"], json!("r"));
    assert_eq!(export_d["handoffs"][0]["superseded_by"], json!("x"));
    assert_eq!(V4_EXPORT_HIT_FIELDS.len(), 6);
}

// ---------------------------------------------------------------- prompt revision / canonical sha

#[test]
fn prompt_revision_formula_and_last_user_prompt_at() {
    let rev = prompt_revision_for("hello", 42, "sid-1");
    let expected = format!("sha256:{}", v4_sha256_hex("hello\n42\nsid-1".as_bytes()));
    assert_eq!(rev, expected);
    assert_eq!(rev.len(), 7 + 64);
    assert!(rev.starts_with("sha256:"));
    assert_ne!(rev, prompt_revision_for("hello!", 42, "sid-1"));
    assert_ne!(rev, prompt_revision_for("hello", 43, "sid-1"));
    assert_ne!(rev, prompt_revision_for("hello", 42, "sid-2"));
    assert_eq!(
        prompt_revision_for("p", 0, "s"),
        format!("sha256:{}", v4_sha256_hex("p\n0\ns".as_bytes()))
    );

    assert_eq!(last_user_prompt_at_of(None), 0);
    assert_eq!(last_user_prompt_at_of(Some(&Session::default())), 0);
    let mut sess = Session::default();
    sess.set_extra("last_user_prompt_at", json!(1234));
    assert_eq!(last_user_prompt_at_of(Some(&sess)), 1234);
    sess.set_extra("last_user_prompt_at", json!(0));
    assert_eq!(last_user_prompt_at_of(Some(&sess)), 0);
    sess.set_extra("last_user_prompt_at", json!("not-a-number"));
    assert_eq!(last_user_prompt_at_of(Some(&sess)), 0);
}

#[test]
fn canonical_json_sha256_sorts_keys_recursively() {
    let value = json!({"b": 1, "a": {"z": true, "y": [1, 2, {"d": 4, "c": 3}]}});
    let canonical = r#"{"a":{"y":[1,2,{"c":3,"d":4}],"z":true},"b":1}"#;
    assert_eq!(
        canonical_json_sha256(&value),
        v4_sha256_hex(canonical.as_bytes())
    );

    let mut m = Map::new();
    m.insert("z".into(), json!(1));
    m.insert("a".into(), json!(2));
    let ordered_other_way = Value::Object(m);
    assert_eq!(
        canonical_json_sha256(&value),
        canonical_json_sha256(&json!({"a": {"y": [1, 2, {"c": 3, "d": 4}], "z": true}, "b": 1}))
    );
    assert_ne!(
        canonical_json_sha256(&ordered_other_way),
        canonical_json_sha256(&json!({"a": 2, "z": 2}))
    );
}

// ---------------------------------------------------------------- goal head / revived / R14 helper

#[test]
fn goal_head_resolution_legacy_current_and_ambiguous() {
    let mut state = State::empty();
    assert_eq!(goal_head(&state, "g"), HeadResolution::None);

    state.handoffs.push(handoff_from(json!({
        "id": "h1", "from": "s03", "to": "s04", "goal_id": "g", "status": "delivered", "at": 1
    })));
    assert_eq!(goal_head(&state, "g"), HeadResolution::Unique("h1".into()));

    state.handoffs.push(handoff_from(json!({
        "id": "h2", "from": "s04", "to": "s05", "goal_id": "g", "status": "delivered", "at": 2
    })));
    assert_eq!(
        goal_head(&state, "g"),
        HeadResolution::Unique("h2".into()),
        "h1.to is the from of live h2, so h1 is not a head candidate"
    );

    // current_handoff_id wins over legacy candidates.
    state.goals.insert(
        "g".into(),
        goal_from(json!({"id": "g", "current_handoff_id": "h1"})),
    );
    assert_eq!(goal_head(&state, "g"), HeadResolution::Unique("h1".into()));
    // Missing current id falls back to legacy.
    state.goals.insert(
        "g".into(),
        goal_from(json!({"id": "g", "current_handoff_id": "ghost"})),
    );
    assert_eq!(goal_head(&state, "g"), HeadResolution::Unique("h2".into()));

    // Multi-branch legacy: three delivered candidates with equal `at` and null `to`.
    let mut multi = State::empty();
    for id in ["m1", "m2", "m3"] {
        multi.handoffs.push(handoff_from(json!({
            "id": id, "from": "s03", "to": null, "goal_id": "gm", "status": "delivered", "at": 5
        })));
    }
    match goal_head(&multi, "gm") {
        HeadResolution::Ambiguous(ids) => assert_eq!(ids, vec!["m1", "m2", "m3"]),
        other => panic!("expected ambiguous, got {other:?}"),
    }

    // superseded_by / failed / non-safe statuses are not candidates.
    let mut filtered = State::empty();
    filtered.handoffs.push(handoff_from(json!({
        "id": "f1", "from": "a", "to": "b", "goal_id": "gf", "status": "failed"
    })));
    filtered.handoffs.push(handoff_from(json!({
        "id": "f2", "from": "a", "to": "c", "goal_id": "gf", "status": "delivered", "superseded_by": "x"
    })));
    filtered.handoffs.push(handoff_from(json!({
        "id": "f3", "from": "a", "to": "d", "goal_id": "gf", "status": "preparing"
    })));
    assert_eq!(goal_head(&filtered, "gf"), HeadResolution::None);
}

#[test]
fn revived_same_goal_and_finalized_activation_status() {
    let mut state = State::empty();
    state.handoffs.push(handoff_from(json!({
        "id": "h1", "from": "src", "goal_id": "g1", "status": "launched"
    })));
    assert!(revived_same_goal(&state, "src", "g1"));
    assert!(
        !revived_same_goal(&state, "src", "g2"),
        "cross-goal must stay allowed (274 ledger 271/273)"
    );
    assert!(!revived_same_goal(&state, "other", "g1"));

    state.handoffs[0]
        .fields
        .insert("status".into(), json!("failed"));
    assert!(!revived_same_goal(&state, "src", "g1"));

    assert_eq!(finalized_activation_status(None), Some("delivered"));
    assert_eq!(
        finalized_activation_status(Some("pending")),
        Some("delivered")
    );
    assert_eq!(finalized_activation_status(Some("prompt_seen")), None);
    assert_eq!(finalized_activation_status(Some("delivered")), None);
    assert_eq!(finalized_activation_status(Some("other")), None);
}

// ---------------------------------------------------------------- capsule validation

fn temp_manifest(tag: &str, bytes: &[u8]) -> (PathBuf, String) {
    let path = std::env::temp_dir().join(format!(
        "l09-capsule-{tag}-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&path, bytes).unwrap();
    let sha = v4_sha256_hex(bytes);
    (path, sha)
}

fn capsule_envelope(goal_id: &str, generation: i64, manifest_path: &Path, file_sha: &str) -> Value {
    json!({
        "schema_version": 1,
        "capsule_id": "cap_l09_unit",
        "goal_id": goal_id,
        "generation": generation,
        "parent_handoff_id": null,
        "source_store_id": "store_unit",
        "source_revision_set_id": "revset_unit_1",
        "source_digest": format!("sha256:{}", v4_sha256_hex(b"source")),
        "manifest_path": manifest_path.to_string_lossy().to_string(),
        "manifest_sha256": file_sha,
        "created_at": 1_700_000_000_000i64,
        "runtime_observation_ref": {"source": "unit"},
        "payload": {"graph_digest": format!("sha256:{}", v4_sha256_hex(b"graph"))},
        "status": {"revoked": false, "disputed": false, "immutable": false, "accepted": false}
    })
}

#[test]
fn capsule_validation_accepts_recomputes_and_rejects_schema_errors() {
    let (manifest_path, file_sha) = temp_manifest("ok", b"{\"source\":\"unit\",\"n\":1}\n");
    let _cleanup = FileCleanup(manifest_path.clone());
    let envelope = capsule_envelope("goal_x", 2, &manifest_path, &file_sha);
    let snapshot = envelope.clone();
    let digest = validate_state_manifest(&envelope, "goal_x", 2, None).expect("valid capsule");
    assert_eq!(digest, canonical_json_sha256(&envelope));
    assert_eq!(digest, canonical_json_sha256(&snapshot));
    assert_eq!(
        envelope, snapshot,
        "validation must not mutate the envelope"
    );

    // manifest bytes changed -> stale
    std::fs::write(&manifest_path, b"{\"source\":\"unit\",\"n\":2}\n").unwrap();
    let err = validate_state_manifest(&envelope, "goal_x", 2, None).unwrap_err();
    let msg = err.message().to_string();
    assert!(msg.contains("stale"), "{msg}");
    assert!(msg.contains("manifest"), "{msg}");
    // restore bytes for remaining checks
    std::fs::write(&manifest_path, b"{\"source\":\"unit\",\"n\":1}\n").unwrap();

    // missing source_digest
    let mut missing = envelope.clone();
    missing.as_object_mut().unwrap().remove("source_digest");
    let msg = validate_state_manifest(&missing, "goal_x", 2, None)
        .unwrap_err()
        .message()
        .to_string();
    assert!(msg.contains("state_manifest"), "{msg}");
    assert!(msg.contains("缺少"), "{msg}");

    // generation mismatch
    let msg = validate_state_manifest(&envelope, "goal_x", 99, None)
        .unwrap_err()
        .message()
        .to_string();
    assert!(msg.contains("state_manifest"), "{msg}");
    assert!(msg.contains("generation"), "{msg}");

    // goal_id mismatch
    let msg = validate_state_manifest(&envelope, "goal_other", 2, None)
        .unwrap_err()
        .message()
        .to_string();
    assert!(msg.contains("state_manifest"), "{msg}");
    assert!(msg.contains("goal_id"), "{msg}");

    // parent mismatch when envelope declares a string
    let mut with_parent = envelope.clone();
    with_parent
        .as_object_mut()
        .unwrap()
        .insert("parent_handoff_id".into(), json!("h_parent"));
    assert!(validate_state_manifest(&with_parent, "goal_x", 2, Some("h_parent")).is_ok());
    let msg = validate_state_manifest(&with_parent, "goal_x", 2, None)
        .unwrap_err()
        .message()
        .to_string();
    assert!(
        msg.contains("state_manifest") && msg.contains("不符"),
        "{msg}"
    );

    // missing manifest file
    let mut missing_file = envelope.clone();
    missing_file.as_object_mut().unwrap().insert(
        "manifest_path".into(),
        json!(manifest_path.to_string_lossy().to_string() + ".gone"),
    );
    let msg = validate_state_manifest(&missing_file, "goal_x", 2, None)
        .unwrap_err()
        .message()
        .to_string();
    assert!(msg.contains("state_manifest"), "{msg}");

    // bad status type
    let mut bad_status = envelope.clone();
    bad_status
        .as_object_mut()
        .unwrap()
        .insert("status".into(), json!({"revoked": "yes"}));
    let msg = validate_state_manifest(&bad_status, "goal_x", 2, None)
        .unwrap_err()
        .message()
        .to_string();
    assert!(msg.contains("state_manifest"), "{msg}");
}

#[test]
fn capsule_status_view_never_promotes_disputed_to_accepted() {
    assert_eq!(capsule_status_view(None), Value::Null);
    assert_eq!(capsule_status_view(Some(&Value::Null)), Value::Null);
    assert_eq!(
        capsule_status_view(Some(&json!({"capsule_id": "c"}))),
        json!({
            "revoked": false, "disputed": false, "immutable": false,
            "accepted": false, "effective_accepted": false
        })
    );
    let all = capsule_status_view(Some(&json!({
        "status": {"revoked": true, "disputed": true, "immutable": true, "accepted": false}
    })));
    assert_eq!(
        all,
        json!({
            "revoked": true, "disputed": true, "immutable": true,
            "accepted": false, "effective_accepted": false
        })
    );
    let disputed_accepted = capsule_status_view(Some(&json!({
        "status": {"revoked": false, "disputed": true, "immutable": false, "accepted": true}
    })));
    assert_eq!(disputed_accepted["accepted"], json!(true));
    assert_eq!(disputed_accepted["effective_accepted"], json!(false));
    let revoked_accepted = capsule_status_view(Some(&json!({
        "status": {"revoked": true, "disputed": false, "immutable": false, "accepted": true}
    })));
    assert_eq!(revoked_accepted["effective_accepted"], json!(false));
    let accepted = capsule_status_view(Some(&json!({
        "status": {"revoked": false, "disputed": false, "immutable": true, "accepted": true}
    })));
    assert_eq!(accepted["effective_accepted"], json!(true));
}

// ---------------------------------------------------------------- subagents hardening (R03/R04)

fn agent_wire(home: &TempHome, sid: &str, agent: &str) -> PathBuf {
    home.path()
        .join("sessions")
        .join("wd_test")
        .join(sid)
        .join("agents")
        .join(agent)
        .join("wire.jsonl")
}

fn write_wire_lines(path: &Path, lines: &[Value]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
    std::fs::write(path, format!("{}\n", text.join("\n"))).unwrap();
}

fn lifecycle_lines(start: i64, terminal: Option<&str>) -> Vec<Value> {
    let mut out = vec![json!({"type": "agent.turn.started", "time": start})];
    if terminal == Some("completed") {
        out.push(json!({"type": "agent.turn.ended", "outcome": "done", "time": start + 1000}));
        out.push(json!({"type": "turn.ended", "reason": "completed", "time": start + 1001}));
    }
    out
}

fn agent_call_lines(call_id: &str, time: i64, result: Option<&str>) -> Vec<Value> {
    let mut out = vec![json!({
        "type": "context.append_loop_event",
        "agentId": "main",
        "time": time,
        "event": {
            "type": "tool.call",
            "toolCallId": call_id,
            "name": "Agent",
            "args": {"subagent_type": "coder"}
        }
    })];
    if let Some(status) = result {
        out.push(json!({
            "type": "context.append_loop_event",
            "agentId": "main",
            "time": time + 1002,
            "event": {
                "type": "tool.result",
                "toolCallId": call_id,
                "result": {"output": format!("agent_id=agent-0\nstatus={status}"), "isError": false}
            }
        }));
    }
    out
}

fn set_mtime_secs_ago(path: &Path, secs: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    let when = SystemTime::now() - Duration::from_secs(secs);
    file.set_modified(when).unwrap();
}

fn marker_session(entries: &[(&str, Option<i64>)]) -> Session {
    let mut sess = Session {
        status: SessionStatus::Active,
        alerts: lh_core::Alerts {
            fields: empty_alerts_map(),
        },
        measure: None,
        subagents: Map::new(),
        extra: Map::new(),
    };
    for (name, started) in entries {
        let value = match started {
            Some(t) => json!({"started_at": t}),
            None => json!({}),
        };
        sess.subagents.insert((*name).to_string(), value);
    }
    sess
}

#[test]
fn pending_main_wire_agent_call_blocks_without_markers_or_age_limit() {
    let home = TempHome::new("l09-pending");
    let _cleanup = Cleanup(home.path().to_path_buf());
    let paths = home.paths();
    let now = l06_support::now_ms();
    let old = now - 3 * 3600 * 1000;
    let sid = "s_pending_call";
    mk_session(&home, sid, "C:\\proj", None);
    write_wire_lines(
        &agent_wire(&home, sid, "main"),
        &agent_call_lines("call_l09", old, None),
    );

    let mut state = State::empty();
    state.sessions.insert(sid.to_string(), Session::default());
    // No markers at all: reconcile still inspects evidence and deletes nothing.
    let recovered = reconcile_subagent_markers(&paths, &mut state, sid, now);
    assert!(recovered.is_empty());
    assert!(
        state.sessions[sid]
            .get_extra("subagent_last_seen")
            .is_none(),
        "no markers -> no subagent_last_seen write"
    );

    let running = running_subagents(&paths, sid, Some(&Session::default()), now);
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].agent_id, "call:call_l09");
    assert_eq!(running[0].source, "pending_call");
    assert_eq!(running[0].started_at, old as f64);

    // Through get_context_status: markers cleared, pending call still reported.
    let mut s2 = Session::default();
    s2.set_extra("cwd", json!("C:\\proj"));
    s2.set_extra("last_seen", json!(now));
    mutate_state(&paths, |s| {
        s.sessions.insert(sid.to_string(), s2.clone());
    });
    let status = tool_get_context_status(&paths, &json!({"session_id": sid})).expect("status");
    let subs: Vec<String> = status["subagents_running"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(subs, vec!["call:call_l09".to_string()]);
}

#[test]
fn expired_marker_blocks_until_complete_evidence_reclaims_it() {
    let home = TempHome::new("l09-reconcile");
    let _cleanup = Cleanup(home.path().to_path_buf());
    let paths = home.paths();
    let now = l06_support::now_ms();
    let old = now - 3 * 3600 * 1000;

    // 1) expired marker, no terminal evidence -> blocks, not reclaimed
    let sid = "s_expired_marker";
    mk_session(&home, sid, "C:\\proj", None);
    write_wire_lines(&agent_wire(&home, sid, "main"), &[]);
    let mut state = State::empty();
    state
        .sessions
        .insert(sid.to_string(), marker_session(&[("coder", Some(old))]));
    assert!(reconcile_subagent_markers(&paths, &mut state, sid, now).is_empty());
    assert!(state.sessions[sid].subagents.contains_key("coder"));
    assert!(
        state.sessions[sid]
            .get_extra("subagent_last_seen")
            .is_none()
    );
    let running = running_subagents(&paths, sid, state.sessions.get(sid), now);
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].agent_id, "coder");
    assert_eq!(running[0].source, "marker");

    // 2) legacy unparseable marker (no started_at) -> fail-closed even with empty proof
    let sid_legacy = "s_legacy_marker";
    mk_session(&home, sid_legacy, "C:\\proj", None);
    write_wire_lines(&agent_wire(&home, sid_legacy, "main"), &[]);
    let mut legacy_state = State::empty();
    legacy_state
        .sessions
        .insert(sid_legacy.to_string(), marker_session(&[("legacy", None)]));
    assert!(reconcile_subagent_markers(&paths, &mut legacy_state, sid_legacy, now).is_empty());
    assert!(
        legacy_state.sessions[sid_legacy]
            .subagents
            .contains_key("legacy")
    );
    let running_legacy = running_subagents(
        &paths,
        sid_legacy,
        legacy_state.sessions.get(sid_legacy),
        now,
    );
    assert_eq!(running_legacy.len(), 1);
    assert_eq!(running_legacy[0].started_at, 0.0);

    // 3) complete terminal evidence -> expired marker reclaimed, last_seen written
    let sid_ok = "s_proven_marker";
    mk_session(&home, sid_ok, "C:\\proj", None);
    write_wire_lines(
        &agent_wire(&home, sid_ok, "main"),
        &agent_call_lines("call_ok", old, Some("completed")),
    );
    write_wire_lines(
        &agent_wire(&home, sid_ok, "agent-0"),
        &lifecycle_lines(old, Some("completed")),
    );
    let mut ok_state = State::empty();
    ok_state
        .sessions
        .insert(sid_ok.to_string(), marker_session(&[("coder", Some(old))]));
    let reconcile_now = now + 10;
    let names = reconcile_subagent_markers(&paths, &mut ok_state, sid_ok, reconcile_now);
    assert_eq!(names, vec!["coder"]);
    assert!(!ok_state.sessions[sid_ok].subagents.contains_key("coder"));
    assert_eq!(
        ok_state.sessions[sid_ok].get_extra("subagent_last_seen"),
        Some(&json!(reconcile_now))
    );
    assert!(running_subagents(&paths, sid_ok, ok_state.sessions.get(sid_ok), now).is_empty());

    // 4) wire fallback is in the union and stale mtime hides only the wire source
    let sid_running = "s_wire_running";
    mk_session(&home, sid_running, "C:\\proj", None);
    write_wire_lines(&agent_wire(&home, sid_running, "main"), &[]);
    write_wire_lines(
        &agent_wire(&home, sid_running, "agent-1"),
        &lifecycle_lines(now, None),
    );
    let mut union_state = State::empty();
    union_state.sessions.insert(
        sid_running.to_string(),
        marker_session(&[("coder", Some(old))]),
    );
    let union = running_subagents(
        &paths,
        sid_running,
        union_state.sessions.get(sid_running),
        now,
    );
    let ids: Vec<(&str, &str)> = union
        .iter()
        .map(|m| (m.agent_id.as_str(), m.source))
        .collect();
    assert_eq!(ids, vec![("coder", "marker"), ("agent-1", "wire")]);
    set_mtime_secs_ago(&agent_wire(&home, sid_running, "agent-1"), 3 * 3600);
    let union_after = running_subagents(
        &paths,
        sid_running,
        union_state.sessions.get(sid_running),
        now,
    );
    assert_eq!(union_after.len(), 1);
    assert_eq!(union_after[0].agent_id, "coder");
}

// ---------------------------------------------------------------- switch integration

#[test]
fn formal_switch_writes_generation_chain_and_revival_rules() {
    let fx = L06Fixture::new("l09-gen");
    let _cleanup = Cleanup(fx.home.path().to_path_buf());
    let paths = fx.paths();
    let sid = "l09_gen_src";
    mk_session(&fx.home, sid, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid, &fx.project);
    let goal_id = default_goal_id(sid);

    let h1_args = api_args(sid, "L09 第一代");
    let out1 = switch_call(&fx, sid, &h1_args).expect("H1 ok");
    assert_eq!(out1["ok"], json!(true));
    let st = load_state(&paths).unwrap();
    let h1 = st
        .handoffs
        .iter()
        .find(|h| h.get_str("from") == Some(sid))
        .cloned()
        .expect("H1 record");
    let h1_id = h1.get_str("id").unwrap().to_string();
    assert_eq!(h1.get("generation"), Some(&json!(1)));
    assert!(matches!(
        h1.get("parent_handoff_id"),
        None | Some(Value::Null)
    ));
    assert!(matches!(h1.get("supersedes"), None | Some(Value::Null)));
    assert_eq!(h1.get("legacy_unverified"), Some(&json!(true)));
    assert_eq!(h1.get("state_manifest"), Some(&Value::Null));
    assert_eq!(
        h1.get("prompt_revision"),
        Some(&json!(prompt_revision_for("L09 第一代", 0, sid)))
    );
    let g = st.goals.get(&goal_id).unwrap();
    assert_eq!(g.get("current_handoff_id"), Some(&json!(h1_id)));
    assert_eq!(g.get("current_generation"), Some(&json!(1)));
    let rev1 = int_at_least(g.get("head_revision"), 0.0).unwrap();
    assert!(rev1 >= 1);

    // consume file removed; revive session via user-prompt-submit
    let consume = Path::new(&fx.project).join(lh_core::HANDOFF_FILENAME);
    std::fs::remove_file(&consume).unwrap();
    user_prompt_submit(&paths, sid, l06_support::now_ms());
    assert_eq!(
        load_state(&paths).unwrap().sessions[sid].status,
        SessionStatus::Active
    );

    // R06-P1: revived same-goal formal switch without expected id is rejected
    let missing = api_args(sid, "L09 第二代");
    let msg = err_text(switch_call(&fx, sid, &missing));
    assert!(msg.contains("expected_current_handoff_id"), "{msg}");
    let st = load_state(&paths).unwrap();
    assert_eq!(
        st.handoffs
            .iter()
            .filter(|h| h.get_str("from") == Some(sid))
            .count(),
        1
    );
    assert_eq!(
        st.goals[&goal_id].get("current_handoff_id"),
        Some(&json!(h1_id))
    );
    assert_eq!(st.sessions[sid].status, SessionStatus::Active);

    // R06-N2: wrong expected id -> mismatch
    let wrong = with_extra(
        api_args(sid, "L09 第二代"),
        json!({"expected_current_handoff_id": "h_wrong"}),
    );
    let msg = err_text(switch_call(&fx, sid, &wrong));
    assert!(msg.contains("expected_current_handoff_id"), "{msg}");
    assert!(msg.contains("不符"), "{msg}");
    assert_eq!(
        load_state(&paths)
            .unwrap()
            .handoffs
            .iter()
            .filter(|h| h.get_str("from") == Some(sid))
            .count(),
        1
    );

    // R06-N1: correct expected id -> new generation
    let good = with_extra(
        api_args(sid, "L09 第二代"),
        json!({"expected_current_handoff_id": h1_id.clone()}),
    );
    switch_call(&fx, sid, &good).expect("H2 ok");
    let st = load_state(&paths).unwrap();
    let h2 = st
        .handoffs
        .iter()
        .find(|h| h.get_str("from") == Some(sid) && h.get_str("id") != Some(h1_id.as_str()))
        .cloned()
        .expect("H2 record");
    let h2_id = h2.get_str("id").unwrap().to_string();
    assert_eq!(h2.get("generation"), Some(&json!(2)));
    assert_eq!(h2.get("parent_handoff_id"), Some(&json!(h1_id)));
    assert_eq!(h2.get("supersedes"), Some(&json!(h1_id)));
    assert!(matches!(h2.get("superseded_by"), None | Some(Value::Null)));
    let h1_after = st
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(h1_id.as_str()))
        .unwrap()
        .clone();
    assert_eq!(h1_after.get("superseded_by"), Some(&json!(h2_id)));
    assert!(
        h1_after
            .get("superseded_at")
            .and_then(Value::as_f64)
            .is_some_and(|n| n > 0.0)
    );
    let g = st.goals.get(&goal_id).unwrap();
    assert_eq!(g.get("current_handoff_id"), Some(&json!(h2_id)));
    assert_eq!(g.get("current_generation"), Some(&json!(2)));
    assert!(handoff_generation(&h2) >= 2);
    assert_eq!(
        int_at_least(g.get("generation"), 1.0).unwrap(),
        2,
        "goal generation tracks the max chain generation"
    );
    assert_eq!(int_at_least(g.get("head_revision"), 0.0).unwrap(), rev1 + 1);
    assert_eq!(st.sessions[sid].status, SessionStatus::HandedOff);
    assert_eq!(
        st.sessions[sid].get_extra("handoff_owner"),
        Some(&json!(h2_id))
    );
    std::fs::remove_file(&consume).unwrap();

    // Cross-goal revival stays allowed (no expected id required for a different goal).
    let sid2 = "l09_gen_cross";
    mk_session(&fx.home, sid2, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid2, &fx.project);
    switch_call(&fx, sid2, &api_args(sid2, "跨目标 H1")).expect("cross H1 ok");
    std::fs::remove_file(&consume).unwrap();
    user_prompt_submit(&paths, sid2, l06_support::now_ms());
    let cross = with_extra(
        api_args(sid2, "跨目标 H2"),
        json!({"goal_id": "goal_l09_cross_other"}),
    );
    let out = switch_call(&fx, sid2, &cross).expect("cross-goal H2 allowed");
    assert_eq!(out["ok"], json!(true));
    let st = load_state(&paths).unwrap();
    let last = st
        .handoffs
        .iter()
        .rev()
        .find(|h| h.get_str("from") == Some(sid2))
        .cloned()
        .unwrap();
    assert_eq!(last.get("goal_id"), Some(&json!("goal_l09_cross_other")));
    assert_eq!(last.get("generation"), Some(&json!(1)));
}

#[test]
fn dry_run_records_prompt_revision_and_formal_stale_rules() {
    let fx = L06Fixture::new("l09-r09");
    let _cleanup = Cleanup(fx.home.path().to_path_buf());
    let paths = fx.paths();
    let sid = "l09_r09_p1";
    mk_session(&fx.home, sid, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid, &fx.project);
    let t0 = l06_support::now_ms();
    user_prompt_submit(&paths, sid, t0);

    let dry = with_extra(api_args(sid, "R09 同文本"), json!({"dry_run": true}));
    let out = switch_call(&fx, sid, &dry).expect("dry ok");
    let rev = out["prompt_revision"]
        .as_str()
        .expect("prompt_revision")
        .to_string();
    assert!(rev.starts_with("sha256:"));
    assert_eq!(rev.len(), 7 + 64);
    assert_eq!(out["dry_run"], json!(true));
    assert!(out["capsule_status"].is_null());
    let expected = prompt_revision_for("R09 同文本", t0, sid);
    assert_eq!(rev, expected);

    let st = load_state(&paths).unwrap();
    let dry_record = st.sessions[sid]
        .get_extra("dry_run")
        .cloned()
        .expect("dry_run record");
    assert_eq!(dry_record.get("prompt_revision"), Some(&json!(rev)));
    assert_eq!(dry_record.get("last_user_prompt_at"), Some(&json!(t0)));
    assert!(dry_record.get("at").and_then(Value::as_f64).is_some());
    assert!(st.handoffs.is_empty(), "dry-run must not add handoffs");
    assert!(
        st.goals[&default_goal_id(sid)]
            .get("current_handoff_id")
            .map(|v| v.is_null())
            .unwrap_or(true)
    );

    // formal with the same text and no new user message passes and keeps prompt_revision
    let formal = api_args(sid, "R09 同文本");
    switch_call(&fx, sid, &formal).expect("formal ok");
    let st = load_state(&paths).unwrap();
    let h = st
        .handoffs
        .iter()
        .find(|h| h.get_str("from") == Some(sid))
        .unwrap();
    assert_eq!(h.get("prompt_revision"), Some(&json!(rev)));
    std::fs::remove_file(Path::new(&fx.project).join(lh_core::HANDOFF_FILENAME)).unwrap();

    // stale: new user message after dry-run -> formal same text rejected
    let sid2 = "l09_r09_n1";
    mk_session(&fx.home, sid2, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid2, &fx.project);
    user_prompt_submit(&paths, sid2, t0);
    let dry2 = with_extra(api_args(sid2, "R09 stale 文本"), json!({"dry_run": true}));
    switch_call(&fx, sid2, &dry2).expect("dry2 ok");
    user_prompt_submit(&paths, sid2, t0 + 10);
    let formal2 = api_args(sid2, "R09 stale 文本");
    let msg = err_text(switch_call(&fx, sid2, &formal2));
    assert!(msg.contains("prompt revision stale"), "{msg}");
    let st = load_state(&paths).unwrap();
    assert!(!st.handoffs.iter().any(|h| h.get_str("from") == Some(sid2)));
    assert_eq!(st.sessions[sid2].status, SessionStatus::Active);

    // a different prompt after dry-run is a new handoff input (allowed; keeps 274 flows green)
    let sid3 = "l09_r09_diff";
    mk_session(&fx.home, sid3, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid3, &fx.project);
    user_prompt_submit(&paths, sid3, t0);
    switch_call(
        &fx,
        sid3,
        &with_extra(api_args(sid3, "R09 演练甲"), json!({"dry_run": true})),
    )
    .expect("dry diff ok");
    switch_call(&fx, sid3, &api_args(sid3, "R09 正式乙")).expect("formal different prompt ok");
    std::fs::remove_file(Path::new(&fx.project).join(lh_core::HANDOFF_FILENAME)).unwrap();

    // stale snapshot: new user message + a different prompt text is still rejected
    let sid4 = "l09_r09_snapdiff";
    mk_session(&fx.home, sid4, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid4, &fx.project);
    user_prompt_submit(&paths, sid4, t0);
    switch_call(
        &fx,
        sid4,
        &with_extra(api_args(sid4, "R09 快照文本甲"), json!({"dry_run": true})),
    )
    .expect("dry4 ok");
    user_prompt_submit(&paths, sid4, t0 + 10);
    let msg = err_text(switch_call(&fx, sid4, &api_args(sid4, "R09 快照文本乙")));
    assert!(msg.contains("prompt revision stale"), "{msg}");
    let st = load_state(&paths).unwrap();
    assert!(!st.handoffs.iter().any(|h| h.get_str("from") == Some(sid4)));
    assert_eq!(st.sessions[sid4].status, SessionStatus::Active);

    // a legacy dry_run record without `last_user_prompt_at` skips the snapshot check and falls
    // back to the same-text comparison (not falsely rejected for the missing field)
    let sid5 = "l09_r09_legacy_rec";
    mk_session(&fx.home, sid5, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid5, &fx.project);
    user_prompt_submit(&paths, sid5, t0);
    switch_call(
        &fx,
        sid5,
        &with_extra(api_args(sid5, "R09 旧记录文本"), json!({"dry_run": true})),
    )
    .expect("dry5 ok");
    mutate_state(&paths, |s| {
        if let Some(Value::Object(rec)) = s
            .sessions
            .get_mut(sid5)
            .and_then(|sess| sess.extra.get_mut("dry_run"))
        {
            rec.remove("last_user_prompt_at");
        }
    });
    let legacy_rec = load_state(&paths).unwrap().sessions[sid5]
        .get_extra("dry_run")
        .cloned()
        .expect("legacy dry_run record");
    assert!(legacy_rec.get("last_user_prompt_at").is_none());
    switch_call(&fx, sid5, &api_args(sid5, "R09 旧记录文本")).expect("legacy record formal ok");
    let st = load_state(&paths).unwrap();
    assert!(st.handoffs.iter().any(|h| h.get_str("from") == Some(sid5)));
    std::fs::remove_file(Path::new(&fx.project).join(lh_core::HANDOFF_FILENAME)).unwrap();

    // zero snapshot compat (274 ledger 044→167): a dry-run on a session that never had a user
    // prompt records 0 (the `last_user_prompt_at_of` sentinel); a later user prompt plus a
    // different formal prompt is treated as a new handoff input
    let sid6 = "l09_r09_zero_snap";
    let t6 = l06_support::now_ms() + 50;
    mk_session(&fx.home, sid6, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid6, &fx.project);
    switch_call(
        &fx,
        sid6,
        &with_extra(api_args(sid6, "R09 零快照甲"), json!({"dry_run": true})),
    )
    .expect("dry6 ok");
    let rec6 = load_state(&paths).unwrap().sessions[sid6]
        .get_extra("dry_run")
        .cloned()
        .expect("dry6 record");
    assert_eq!(rec6.get("last_user_prompt_at"), Some(&json!(0)));
    user_prompt_submit(&paths, sid6, t6);
    switch_call(&fx, sid6, &api_args(sid6, "R09 零快照乙")).expect("zero snapshot new prompt ok");
}

#[test]
fn dry_run_with_existing_head_leaves_head_and_superseded_fields_untouched() {
    let fx = L06Fixture::new("l09-dry-head");
    let _cleanup = Cleanup(fx.home.path().to_path_buf());
    let paths = fx.paths();
    let consume = Path::new(&fx.project).join(lh_core::HANDOFF_FILENAME);
    let sid = "l09_dry_head_src";
    mk_session(&fx.home, sid, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid, &fx.project);
    let goal_id = default_goal_id(sid);

    switch_call(&fx, sid, &api_args(sid, "L09 H1")).expect("H1 ok");
    std::fs::remove_file(&consume).unwrap();
    let h1_id = load_state(&paths).unwrap().goals[&goal_id]
        .get("current_handoff_id")
        .and_then(Value::as_str)
        .expect("H1 head")
        .to_string();
    user_prompt_submit(&paths, sid, l06_support::now_ms());
    switch_call(
        &fx,
        sid,
        &with_extra(
            api_args(sid, "L09 H2"),
            json!({"expected_current_handoff_id": h1_id}),
        ),
    )
    .expect("H2 ok");
    std::fs::remove_file(&consume).unwrap();
    user_prompt_submit(&paths, sid, l06_support::now_ms());

    let st_before = load_state(&paths).unwrap();
    let g_before = st_before.goals[&goal_id].clone();
    let h2_id = g_before
        .get("current_handoff_id")
        .and_then(Value::as_str)
        .expect("H2 head")
        .to_string();
    assert_ne!(h2_id, h1_id);
    let h1_before = st_before
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(h1_id.as_str()))
        .cloned()
        .expect("H1 record");
    let snapshot = |g: &Goal, h: &Handoff| {
        (
            g.get("current_handoff_id").cloned(),
            g.get("current_generation").cloned(),
            g.get("head_revision").cloned(),
            h.get("superseded_by").cloned(),
            h.get("superseded_at").cloned(),
        )
    };
    let before = snapshot(&g_before, &h1_before);
    assert_eq!(before.0, Some(json!(h2_id)));
    assert_eq!(before.3, Some(json!(h2_id)));
    assert!(
        before
            .2
            .as_ref()
            .and_then(Value::as_f64)
            .is_some_and(|n| n >= 2.0)
    );
    assert!(
        before
            .4
            .as_ref()
            .and_then(Value::as_f64)
            .is_some_and(|n| n > 0.0)
    );

    let dry = with_extra(api_args(sid, "L09 干跑复验"), json!({"dry_run": true}));
    let out = switch_call(&fx, sid, &dry).expect("dry ok");
    assert_eq!(out["dry_run"], json!(true));

    let st_after = load_state(&paths).unwrap();
    let g_after = st_after.goals[&goal_id].clone();
    let h1_after = st_after
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(h1_id.as_str()))
        .cloned()
        .expect("H1 record after dry-run");
    assert_eq!(snapshot(&g_after, &h1_after), before);
    assert_eq!(st_after.handoffs.len(), st_before.handoffs.len());
    assert_eq!(
        st_after
            .handoffs
            .iter()
            .filter(|h| h.get_str("from") == Some(sid))
            .count(),
        2
    );
}

#[test]
fn capsule_is_validated_persisted_and_status_preserved() {
    let fx = L06Fixture::new("l09-r11");
    let _cleanup = Cleanup(fx.home.path().to_path_buf());
    let paths = fx.paths();

    let sid = "l09_r11_p1";
    mk_session(&fx.home, sid, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid, &fx.project);
    let goal_id = default_goal_id(sid);
    let manifest_path = Path::new(&fx.project).join("l09_r11_manifest.json");
    let manifest_bytes = b"{\"source\":\"l09\",\"n\":1}\n";
    std::fs::write(&manifest_path, manifest_bytes).unwrap();
    let file_sha = v4_sha256_hex(manifest_bytes);
    let envelope = capsule_envelope(&goal_id, 1, &manifest_path, &file_sha);
    let args = with_extra(
        api_args(sid, "R11 capsule 正式交班"),
        json!({"state_manifest": envelope.clone()}),
    );
    let out = switch_call(&fx, sid, &args).expect("capsule switch ok");
    assert_eq!(out["ok"], json!(true));
    assert_eq!(
        out["capsule_status"],
        json!({"revoked": false, "disputed": false, "immutable": false, "accepted": false, "effective_accepted": false})
    );
    let st = load_state(&paths).unwrap();
    let h = st
        .handoffs
        .iter()
        .find(|h| h.get_str("from") == Some(sid))
        .unwrap()
        .clone();
    assert_eq!(
        h.get("state_manifest"),
        Some(&envelope),
        "envelope carried verbatim"
    );
    assert_eq!(
        h.get("state_manifest_sha256"),
        Some(&json!(canonical_json_sha256(&envelope)))
    );
    assert_eq!(
        h.get("state_manifest_sha256"),
        Some(&json!(canonical_json_sha256(
            h.get("state_manifest").unwrap()
        )))
    );
    assert_eq!(h.get("legacy_unverified"), Some(&json!(false)));
    assert_eq!(h.get("generation"), Some(&json!(1)));
    assert!(matches!(
        h.get("parent_handoff_id"),
        None | Some(Value::Null)
    ));
    // independent recompute of the manifest file digest
    let disk_bytes = std::fs::read(&manifest_path).unwrap();
    assert_eq!(
        v4_sha256_hex(&disk_bytes),
        envelope["manifest_sha256"].as_str().unwrap()
    );
    assert_eq!(
        v4_sha256_hex(&disk_bytes),
        h.get("state_manifest").unwrap()["manifest_sha256"]
            .as_str()
            .unwrap()
    );
    std::fs::remove_file(Path::new(&fx.project).join(lh_core::HANDOFF_FILENAME)).unwrap();

    // R12-N1: disputed + accepted stays verbatim and is never promoted
    let sid2 = "l09_r12_n1";
    mk_session(&fx.home, sid2, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid2, &fx.project);
    let mut envelope2 = capsule_envelope(&default_goal_id(sid2), 1, &manifest_path, &file_sha);
    envelope2.as_object_mut().unwrap().insert(
        "status".into(),
        json!({"revoked": false, "disputed": true, "immutable": false, "accepted": true}),
    );
    let args2 = with_extra(
        api_args(sid2, "R12 disputed 原样携带"),
        json!({"state_manifest": envelope2.clone()}),
    );
    let out2 = switch_call(&fx, sid2, &args2).expect("disputed switch ok");
    assert_eq!(out2["capsule_status"]["disputed"], json!(true));
    assert_eq!(out2["capsule_status"]["accepted"], json!(true));
    assert_eq!(out2["capsule_status"]["effective_accepted"], json!(false));
    let st = load_state(&paths).unwrap();
    let h2 = st
        .handoffs
        .iter()
        .find(|h| h.get_str("from") == Some(sid2))
        .unwrap()
        .clone();
    assert_eq!(
        h2.get("state_manifest").unwrap()["status"],
        json!({"revoked": false, "disputed": true, "immutable": false, "accepted": true})
    );
    let reloaded = load_state(&paths).unwrap();
    let h2_again = reloaded
        .handoffs
        .iter()
        .find(|h| h.get_str("from") == Some(sid2))
        .unwrap();
    assert_eq!(h2_again.get("state_manifest"), h2.get("state_manifest"));
    std::fs::remove_file(Path::new(&fx.project).join(lh_core::HANDOFF_FILENAME)).unwrap();

    // stale digest: manifest bytes change -> rejected with stale + manifest
    let sid3 = "l09_r11_n1";
    mk_session(&fx.home, sid3, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid3, &fx.project);
    let bad_manifest = Path::new(&fx.project).join("l09_r11n1_manifest.json");
    std::fs::write(&bad_manifest, manifest_bytes).unwrap();
    let envelope3 = capsule_envelope(&default_goal_id(sid3), 1, &bad_manifest, &file_sha);
    std::fs::write(&bad_manifest, b"{\"source\":\"l09\",\"n\":2}\n").unwrap();
    let args3 = with_extra(
        api_args(sid3, "R11 stale"),
        json!({"state_manifest": envelope3}),
    );
    let msg = err_text(switch_call(&fx, sid3, &args3));
    assert!(msg.contains("stale"), "{msg}");
    assert!(msg.contains("manifest"), "{msg}");
    assert!(
        !load_state(&paths)
            .unwrap()
            .handoffs
            .iter()
            .any(|h| h.get_str("from") == Some(sid3))
    );

    // schema negatives: (a) missing source_digest, (b) wrong generation, (c) wrong goal_id
    let sid4 = "l09_r11_n2";
    mk_session(&fx.home, sid4, &fx.project, Some(60000));
    add_registered_session(&fx.home, sid4, &fx.project);
    let base = capsule_envelope(&default_goal_id(sid4), 1, &manifest_path, &file_sha);
    let mut missing_field = base.clone();
    missing_field
        .as_object_mut()
        .unwrap()
        .remove("source_digest");
    let mut wrong_gen = base.clone();
    wrong_gen
        .as_object_mut()
        .unwrap()
        .insert("generation".into(), json!(99));
    let mut wrong_goal = base.clone();
    wrong_goal
        .as_object_mut()
        .unwrap()
        .insert("goal_id".into(), json!("goal_other"));
    for (tag, env, must_contain) in [
        ("a", missing_field, "state_manifest"),
        ("b", wrong_gen, "generation"),
        ("c", wrong_goal, "state_manifest"),
    ] {
        let a = with_extra(
            api_args(sid4, &format!("R11 negative {tag}")),
            json!({"state_manifest": env}),
        );
        let msg = err_text(switch_call(&fx, sid4, &a));
        assert!(msg.contains("state_manifest"), "{tag}: {msg}");
        assert!(msg.contains(must_contain), "{tag}: {msg}");
    }
    assert!(
        !load_state(&paths)
            .unwrap()
            .handoffs
            .iter()
            .any(|h| h.get_str("from") == Some(sid4))
    );
}

#[test]
fn adopt_requires_unique_current_head_and_reports_legacy_fields() {
    let fx = L06Fixture::new("l09-adopt");
    let _cleanup = Cleanup(fx.home.path().to_path_buf());
    let paths = fx.paths();
    let project = fx.project.clone();
    let target = "l09_adopt_target";
    mk_session(&fx.home, target, &project, Some(60000));
    add_registered_session(&fx.home, target, &project);
    let now = l06_support::now_ms();
    let archive = l06_support::default_archive(&project, "g_manual_l09");
    mutate_state(&paths, |s| {
        s.goals.insert(
            "g_manual_l09".into(),
            goal_from(json!({
                "id": "g_manual_l09",
                "project_root": project,
                "archive_path": archive,
                "title": "人工目标",
                "created_at": now,
                "updated_at": now,
                "status": "active",
                "generation": 2,
                "current_handoff_id": "h2",
                "current_generation": 2,
                "head_revision": 2
            })),
        );
        s.handoffs.push(handoff_from(json!({
            "id": "h1", "from": "s_src_l09", "to": null, "cwd": project, "project_root": project,
            "goal_id": "g_manual_l09", "goal_title": "人工目标", "goal_archive": archive,
            "at": now - 10, "method": "none", "status": "launched",
            "superseded_by": "h2", "superseded_at": now, "generation": 1
        })));
        s.handoffs.push(handoff_from(json!({
            "id": "h2", "from": "s_src_l09", "to": null, "cwd": project, "project_root": project,
            "goal_id": "g_manual_l09", "goal_title": "人工目标", "goal_archive": archive,
            "at": now, "method": "none", "status": "launched",
            "generation": 2, "parent_handoff_id": "h1", "supersedes": "h1"
        })));
        if let Some(sess) = s.sessions.get_mut(target) {
            sess.set_extra("goal_id", json!("g_manual_l09"));
            sess.set_extra("goal_title", json!("人工目标"));
            sess.set_extra("goal_archive", json!(archive));
        }
    });

    // adopt superseded generation -> rejected with "不是当前 head"
    let args_h1 = json!({"session_id": target, "handoff_id": "h1"});
    record_adopt_call(&fx.home, target, &args_h1);
    let msg = err_text(tool_adopt_handoff(&paths, &args_h1));
    assert!(msg.contains("不是当前 head"), "{msg}");
    let st = load_state(&paths).unwrap();
    assert!(
        st.handoffs
            .iter()
            .find(|h| h.get_str("id") == Some("h1"))
            .unwrap()
            .get("to")
            .map(|v| v.is_null())
            .unwrap_or(true)
    );
    assert!(st.sessions[target].get_extra("handoff_id").is_none());

    // adopt current head -> ok with legacy_unverified=true (no capsule) + capsule_status null
    let args_h2 = json!({"session_id": target, "handoff_id": "h2"});
    record_adopt_call(&fx.home, target, &args_h2);
    let out = tool_adopt_handoff(&paths, &args_h2).expect("adopt head ok");
    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["handoff_id"], json!("h2"));
    assert_eq!(out["legacy_unverified"], json!(true));
    assert!(out["capsule_status"].is_null());
    let st = load_state(&paths).unwrap();
    let h2 = st
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some("h2"))
        .unwrap()
        .clone();
    assert_eq!(h2.get("to"), Some(&json!(target)));
    let target_sess = &st.sessions[target];
    assert_eq!(target_sess.get_extra("handoff_id"), Some(&json!("h2")));
    assert_eq!(
        target_sess.get_extra("activation_status"),
        Some(&json!("prompt_seen"))
    );
    let goal = st.goals.get("g_manual_l09").unwrap();
    assert_eq!(goal.get("current_handoff_id"), Some(&json!("h2")));
    assert_eq!(goal.get("current_generation"), Some(&json!(2)));
    assert_eq!(goal.get("generation"), Some(&json!(2)));

    // multi-branch legacy goal: adopt rejected with 多分支 + head
    let target2 = "l09_adopt_target2";
    mk_session(&fx.home, target2, &project, Some(60000));
    add_registered_session(&fx.home, target2, &project);
    mutate_state(&paths, |s| {
        s.goals.insert(
            "g_multi_l09".into(),
            goal_from(json!({
                "id": "g_multi_l09",
                "project_root": project,
                "archive_path": l06_support::default_archive(&project, "g_multi_l09"),
                "created_at": now,
                "updated_at": now,
                "status": "active"
            })),
        );
        for id in ["m1", "m2", "m3"] {
            s.handoffs.push(handoff_from(json!({
                "id": id, "from": "s_src_multi", "to": null, "cwd": project,
                "project_root": project, "goal_id": "g_multi_l09",
                "goal_title": "多分支目标", "goal_archive": l06_support::default_archive(&project, "g_multi_l09"),
                "at": now, "method": "none", "status": "delivered"
            })));
        }
        if let Some(sess) = s.sessions.get_mut(target2) {
            sess.set_extra("goal_id", json!("g_multi_l09"));
            sess.set_extra("goal_title", json!("多分支目标"));
            sess.set_extra(
                "goal_archive",
                json!(l06_support::default_archive(&project, "g_multi_l09")),
            );
        }
    });
    let args_m1 = json!({"session_id": target2, "handoff_id": "m1"});
    record_adopt_call(&fx.home, target2, &args_m1);
    let msg = err_text(tool_adopt_handoff(&paths, &args_m1));
    assert!(msg.contains("多分支"), "{msg}");
    assert!(msg.contains("head"), "{msg}");
    let st = load_state(&paths).unwrap();
    assert!(!st.handoffs.iter().any(|h| h.get_str("to") == Some(target2)));
    assert!(st.sessions[target2].get_extra("handoff_id").is_none());
    assert!(
        !st.handoffs
            .iter()
            .filter(|h| h.get_str("goal_id") == Some("g_multi_l09"))
            .any(|h| h.get("manual_adoption").is_some())
    );
}

#[test]
fn legacy_unverified_helper_and_generation_fallbacks() {
    let plain = handoff_from(json!({"id": "h"}));
    assert!(handoff_legacy_unverified(&plain));
    assert_eq!(handoff_generation(&plain), 1);
    let legacy_flag = handoff_from(json!({"id": "h", "legacy_unverified": false}));
    assert!(!handoff_legacy_unverified(&legacy_flag));
    let capsule_only = handoff_from(json!({"id": "h", "state_manifest": {}}));
    assert!(!handoff_legacy_unverified(&capsule_only));
    assert_eq!(positive_int(Some(&json!(3))), Some(3));
    assert_eq!(positive_int(Some(&json!(0))), None);
    assert_eq!(positive_int(Some(&json!(1.5))), None);
    assert_eq!(positive_int(Some(&json!("2"))), None);
    assert_eq!(positive_int(None), None);

    // save_state migrates a copy (caller's in-memory state stays untouched)
    let home = TempHome::new("l09-save-copy");
    let _cleanup = Cleanup(home.path().to_path_buf());
    let paths = home.paths();
    let mut state = State {
        version: 3,
        ..State::empty()
    };
    state.handoffs.push(handoff_from(json!({"id": "h_only"})));
    save_state(&paths, &state).unwrap();
    assert_eq!(state.version, 3, "caller copy is not mutated");
    let disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.state_file).unwrap()).unwrap();
    assert_eq!(disk["version"], json!(4));
    assert_eq!(disk["handoffs"][0]["generation"], json!(1));
    assert_eq!(disk["handoffs"][0]["legacy_unverified"], json!(true));
}
