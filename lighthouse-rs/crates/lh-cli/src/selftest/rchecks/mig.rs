//! STATE-v4 迁移与导出 (MIG-P1 / MIG-N1 / MIG-P2).

use std::collections::BTreeMap;

use lh_core::{
    Goal, Handoff, State, UpdateOptions, collect_v4_export, load_state, update_state,
    v4_export_required,
};
use serde_json::{Map, Value, json};

use crate::selftest::ctx::Ctx;
use crate::selftest::rchecks::common::paths_home;

fn obj_map(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn sha_of_file(path: &std::path::Path) -> String {
    std::fs::read(path)
        .map(|bytes| crate::sha256::sha256_hex(&bytes))
        .unwrap_or_default()
}

pub fn run(ctx: &mut Ctx) {
    mig_p1(ctx);
    mig_n1(ctx);
    mig_p2(ctx);
}

/// MIG-P1: v3 is loaded read-only; the first write upgrades to v4 and fills generation=1 +
/// legacy_unverified=true without inventing a head.
pub fn mig_p1(ctx: &mut Ctx) {
    let paths = paths_home(ctx, "r-l09-mig");
    paths.ensure_dirs().unwrap();
    let raw = json!({
        "version": 3,
        "sessions": {},
        "goals": {"g_old": {"title": "旧目标", "custom": "keep"}},
        "handoffs": [{"id": "h_old", "goal_id": "g_old", "status": "delivered", "to": "s_x", "unknown_field": 123}]
    });
    std::fs::write(&paths.state_file, raw.to_string()).unwrap();
    let sha_before = sha_of_file(&paths.state_file);
    let loaded = load_state(&paths).unwrap();
    let load_ok = loaded.version == 3 && sha_of_file(&paths.state_file) == sha_before;
    let _ = update_state(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(5000),
            required: true,
        },
        |s| {
            s.extra.insert("mig_p1_touch".into(), json!(1));
        },
    );
    let disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.state_file).unwrap()).unwrap();
    let goal = &disk["goals"]["g_old"];
    let h = &disk["handoffs"][0];
    let head_absent = goal
        .get("current_handoff_id")
        .map(|v| v.is_null())
        .unwrap_or(true);
    let ok = load_ok
        && disk["version"] == json!(4)
        && goal["generation"] == json!(1)
        && goal["custom"] == json!("keep")
        && h["generation"] == json!(1)
        && h["legacy_unverified"] == json!(true)
        && h["unknown_field"] == json!(123)
        && head_absent;
    ctx.check(
        "MIG-P1",
        ok,
        format!(
            "load_ok={load_ok} version={} gen={} h_gen={} legacy={} head_absent={head_absent}",
            disk["version"], goal["generation"], h["generation"], h["legacy_unverified"]
        ),
    );
}

/// MIG-N1: v4 -> v3 degraded -> v4 round trip keeps real generations and capsule fields.
pub fn mig_n1(ctx: &mut Ctx) {
    let paths = paths_home(ctx, "r-l09-mig-n1");
    paths.ensure_dirs().unwrap();
    let raw = json!({
        "version": 3,
        "sessions": {},
        "goals": {"g1": {"generation": 3, "current_handoff_id": "h2", "current_generation": 3, "head_revision": 2}},
        "handoffs": [
            {"id": "h1", "goal_id": "g1", "generation": 2, "status": "launched", "superseded_by": "h2", "superseded_at": 111},
            {"id": "h2", "goal_id": "g1", "generation": 3, "status": "delivered", "legacy_unverified": false,
             "state_manifest": {"capsule_id": "c1"}, "state_manifest_sha256": "abc", "prompt_revision": "sha256:x"}
        ]
    });
    std::fs::write(&paths.state_file, raw.to_string()).unwrap();
    let loaded = load_state(&paths).unwrap();
    let version_ok = loaded.version == 3;
    let _ = update_state(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(5000),
            required: true,
        },
        |s| {
            s.extra.insert("extra_marker".into(), json!(1));
        },
    );
    let disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.state_file).unwrap()).unwrap();
    let ok = version_ok
        && disk["version"] == json!(4)
        && disk["goals"]["g1"]["generation"] == json!(3)
        && disk["goals"]["g1"]["current_handoff_id"] == json!("h2")
        && disk["goals"]["g1"]["head_revision"] == json!(2)
        && disk["handoffs"][0]["generation"] == json!(2)
        && disk["handoffs"][0]["superseded_by"] == json!("h2")
        && disk["handoffs"][0]["superseded_at"] == json!(111)
        && disk["handoffs"][1]["generation"] == json!(3)
        && disk["handoffs"][1]["legacy_unverified"] == json!(false)
        && disk["handoffs"][1]["state_manifest"]["capsule_id"] == json!("c1")
        && disk["handoffs"][1]["state_manifest_sha256"] == json!("abc")
        && disk["handoffs"][1]["prompt_revision"] == json!("sha256:x");
    ctx.check(
        "MIG-N1",
        ok,
        format!(
            "version_ok={version_ok} disk_version={} g1_gen={} h2_legacy={}",
            disk["version"],
            disk["goals"]["g1"]["generation"],
            disk["handoffs"][1]["legacy_unverified"]
        ),
    );
}

fn state_with(version: u64, goals: Vec<(&str, Value)>, handoffs: Vec<Value>) -> State {
    let mut st = State {
        version,
        current: None,
        sessions: BTreeMap::new(),
        goals: BTreeMap::new(),
        handoffs: Vec::new(),
        extra: Map::new(),
    };
    for (gid, g) in goals {
        st.goals.insert(gid.to_string(), Goal::new(obj_map(g)));
    }
    for h in handoffs {
        st.handoffs.push(Handoff::new(obj_map(h)));
    }
    st
}

/// MIG-P2: rollback export trigger is field-based (independent of version); export header
/// records version and hit fields.
pub fn mig_p2(ctx: &mut Ctx) {
    // (a) version=3, no v4 fields
    let a = state_with(3, vec![("g", json!({"id": "g"}))], vec![]);
    let a_ok = !v4_export_required(&a);

    // (b) version=3, goals.g.generation=1
    let b = state_with(3, vec![("g", json!({"id": "g", "generation": 1}))], vec![]);
    let export_b = collect_v4_export(&b, 12345);
    let b_ok = v4_export_required(&b)
        && export_b["state_version"] == json!(3)
        && export_b["exported_at"] == json!(12345)
        && export_b["hit_fields"] == json!(["goals[].generation"]);

    // (c) version=4, no v4 fields
    let c = state_with(4, vec![("g", json!({"id": "g"}))], vec![]);
    let c_ok = !v4_export_required(&c);

    // (d) version=4 with generation + continuation + handoff v4 fields
    let d = state_with(
        4,
        vec![(
            "g",
            json!({"id": "g", "generation": 1, "continuation": {"status": "active"}}),
        )],
        vec![json!({
            "id": "h1",
            "goal_id": "g",
            "state_manifest": {},
            "prompt_revision": "r",
            "superseded_by": "x"
        })],
    );
    let export_d = collect_v4_export(&d, 777);
    let d_ok = v4_export_required(&d)
        && export_d["state_version"] == json!(4)
        && export_d["hit_fields"]
            == json!([
                "goals[].generation",
                "goals[].continuation",
                "handoffs[].state_manifest",
                "handoffs[].prompt_revision",
                "handoffs[].superseded_by"
            ])
        && export_d["goals"]["g"]["generation"] == json!(1)
        && export_d["goals"]["g"]["continuation"] == json!({"status": "active"})
        && export_d["handoffs"][0]["id"] == json!("h1")
        && export_d["handoffs"][0]["state_manifest"] == json!({})
        && export_d["handoffs"][0]["prompt_revision"] == json!("r")
        && export_d["handoffs"][0]["superseded_by"] == json!("x");
    let ok = a_ok && b_ok && c_ok && d_ok;
    ctx.check(
        "MIG-P2",
        ok,
        format!(
            "a={a_ok} b={b_ok} c={c_ok} d={d_ok} hit_b={:?} hit_d={:?}",
            export_b["hit_fields"], export_d["hit_fields"]
        ),
    );
}
