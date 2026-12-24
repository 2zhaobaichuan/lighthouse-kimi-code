use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::governance::hook_post_tool_use_sess;
use lh_core::governance::scope_state::{ScopeSnapshot, ScopeState, read_scope, write_scope};
use lh_core::governance::{
    tool_begin_write_batch, tool_get_governance_state, tool_record_scope_evidence,
};
use lh_core::{Paths, Session, State, UpdateOptions, load_state, save_state, update_state};
use serde_json::{Value, json};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-settle-budget-{tag}-{}-{stamp}-{n}",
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

struct Fx {
    _tmp: TempDir,
    home: PathBuf,
    paths: Paths,
    project: PathBuf,
    sid: String,
}

impl Fx {
    fn new(tag: &str) -> Self {
        Self::with_cfg(tag, json!({"launch": "none", "governance_enabled": true}))
    }

    fn with_cfg(tag: &str, cfg: Value) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.0.clone();
        let paths = Paths::new(&home);
        let project = home.join("project");
        std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
        std::fs::write(project.join(".lighthouse").join("enabled"), "").unwrap();
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        std::fs::write(&paths.config_file, cfg.to_string()).unwrap();
        let sid = "session_settle_repro".to_string();
        let sdir = home.join("sessions").join("wd_test").join(&sid);
        std::fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
        std::fs::write(
            sdir.join("state.json"),
            json!({"id": sid, "cwd": project.to_string_lossy(), "createdAt": 1, "updatedAt": 1})
                .to_string(),
        )
        .unwrap();
        std::fs::write(sdir.join("agents").join("main").join("wire.jsonl"), "").unwrap();
        let mut sess = Session::default();
        sess.set_extra("cwd", Value::String(project.to_string_lossy().to_string()));
        sess.set_extra("cwd_source", Value::String("disk".into()));
        sess.set_extra("last_seen", Value::from(now_ms()));

        let mut sc = ScopeState {
            paths: vec!["src/".into()],
            scope_id: Some("ws_seed1".into()),
            scope_ids: vec!["ws_seed1".into()],
            task_id: Some("task_seed1".into()),
            next_batch_index: 1,
            downgraded_advisory: false,
            ..Default::default()
        };
        sc.scopes.insert(
            "ws_seed1".into(),
            ScopeSnapshot {
                paths: vec!["src/".into()],
                created_at: now_ms(),
            },
        );
        write_scope(&mut sess, &sc);

        let mut state = State::empty();
        state.sessions.insert(sid.clone(), sess);
        state.current = Some(sid.clone());
        save_state(&paths, &state).unwrap();
        Self {
            _tmp: tmp,
            home,
            paths,
            project,
            sid,
        }
    }

    fn begin_args(&self, index: u64, est_files: u64, est_loc: u64, paths_list: Value) -> Value {
        json!({
            "session_id": self.sid, "task_id": "task_seed1", "scope_id": "ws_seed1",
            "batch_index": index, "estimated_files": est_files, "estimated_loc": est_loc,
            "paths": paths_list,
        })
    }

    fn begin(&self, index: u64, est_files: u64, est_loc: u64, paths_list: Value) -> Value {
        tool_begin_write_batch(
            &self.paths,
            &self.begin_args(index, est_files, est_loc, paths_list),
        )
        .unwrap()
    }

    fn evidence(&self, batch_id: &str, files: Value, loc: u64) -> Value {
        tool_record_scope_evidence(
            &self.paths,
            &json!({
                "session_id": self.sid, "task_id": "task_seed1", "batch_id": batch_id,
                "files_changed": files, "loc_changed": loc,
                "tests": [{"path":"src/a.txt","result":"pass","command":"cargo test"}],
            }),
        )
        .unwrap()
    }

    fn scope_json(&self) -> Value {
        let st = load_state(&self.paths).unwrap();
        st.sessions
            .get(&self.sid)
            .and_then(|s| s.get_extra("scope"))
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn gov_scope(&self) -> Value {
        tool_get_governance_state(&self.paths, &json!({"session_id": self.sid})).unwrap()["scope"]
            .clone()
    }

    fn seed_user_quote(&self, text: &str) {
        let sdir = self
            .home
            .join("sessions")
            .join("wd_test")
            .join(&self.sid)
            .join("agents")
            .join("main");
        std::fs::create_dir_all(&sdir).unwrap();
        let sjson = self
            .home
            .join("sessions")
            .join("wd_test")
            .join(&self.sid)
            .join("state.json");
        if !sjson.exists() {
            std::fs::write(
                &sjson,
                json!({"id": self.sid, "cwd": self.project.to_string_lossy()}).to_string(),
            )
            .unwrap();
        }
        let wire = sdir.join("wire.jsonl");
        let mut content = std::fs::read_to_string(&wire).unwrap_or_default();
        content.push_str(
            &json!({
                "type": "turn.prompt",
                "time": now_ms(),
                "origin": {"kind": "user", "clientMetadata": [{"display_text": text}]},
                "input": [{"type": "text", "text": text}],
            })
            .to_string(),
        );
        content.push('\n');
        std::fs::write(&wire, content).unwrap();
    }
}

// ---------------------------------------------------------------- collected settle 5 tests (original assertions preserved)

#[test]
fn r_settle_budget_01_est10_actual500_updates_budget_used() {
    let fx = Fx::new("sb01");
    let b = fx.begin(1, 1, 10, json!(["src/a.txt"]));
    assert_eq!(b["ok"], json!(true), "begin sanity: {b}");
    let bid = b["batch_id"].as_str().unwrap();
    let before_loc = fx.scope_json()["budget_used"]["task_total_loc"]
        .as_u64()
        .unwrap();
    let ev = fx.evidence(bid, json!(["src/a.txt"]), 500);
    let sc = fx.scope_json();
    let gov_sc = fx.gov_scope();
    let after_loc = sc["budget_used"]["task_total_loc"].as_u64().unwrap();
    assert_eq!(
        before_loc, 10,
        "open batch contributes its estimate before settle"
    );
    assert_eq!(
        ev["ok"],
        json!(true),
        "settle within task_total succeeds: {ev}"
    );
    assert_eq!(
        after_loc, 500,
        "budget_used.task_total_loc must be updated to actual loc_changed on settle"
    );
    assert_eq!(gov_sc["budget_used"]["task_total_loc"], json!(500));
    assert_eq!(
        sc["budget_used"]["loc"],
        json!(500),
        "settled loc actual rollup"
    );
    assert_eq!(
        sc["budget_used"]["files"],
        json!(1),
        "settled files actual rollup"
    );
}

#[test]
fn r_settle_budget_02_loc_deviation_not_washed_resolved() {
    let fx = Fx::new("sb02");
    let b = fx.begin(1, 1, 10, json!(["src/a.txt"]));
    let bid = b["batch_id"].as_str().unwrap();
    let ev = fx.evidence(bid, json!(["src/a.txt"]), 500);
    let sc = fx.scope_json();
    let loc_devs: Vec<&Value> = sc["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "loc_deviation")
        .collect();
    let state_resolved: Vec<Value> = loc_devs.iter().map(|v| v["resolved"].clone()).collect();
    assert_eq!(ev["ok"], json!(true));
    assert!(
        !loc_devs.is_empty(),
        "loc_deviation info item must be recorded for 10->500 deviation"
    );
    assert_eq!(
        state_resolved,
        vec![json!(true)],
        "main spec §3.6 line 98 / fix1 §3.2: loc_deviation is recorded resolved:true as confirmed settlement info item"
    );
    assert_eq!(
        sc["downgraded_advisory"],
        json!(false),
        "loc_deviation info item must NOT set downgraded_advisory"
    );
    assert_eq!(
        sc["budget_used"]["loc"],
        json!(500),
        "loc_deviation still truthfully updates actual budget_used.loc to 500"
    );
    assert!(
        ev["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "loc_deviation"
                && v["resolved"] == json!(true)
                && v["detail"]
                    .as_str()
                    .map(|d| d.contains("500") && d.contains("10"))
                    .unwrap_or(false)),
        "returned violations still lists loc_deviation with truthful detail (not hidden)"
    );
}

#[test]
fn r_settle_budget_03_actual_over_task_total_loc_rejected() {
    let fx = Fx::new("sb03");
    let b = fx.begin(1, 1, 10, json!(["src/a.txt"]));
    let bid = b["batch_id"].as_str().unwrap();
    let ev = fx.evidence(bid, json!(["src/a.txt"]), 1500);
    let sc = fx.scope_json();
    assert_eq!(
        ev["ok"],
        json!(false),
        "actual loc_changed=1500 exceeding task_total_loc=1200 must not settle ok:true"
    );
    assert_eq!(ev["requires_c_level"], json!(true));
    assert_eq!(
        sc["batches"][0]["status"],
        json!("open"),
        "rejected batch stays open"
    );
    assert_eq!(
        sc["open_batch_id"],
        json!(bid),
        "open_batch_id unchanged on rejected settle"
    );
    assert_eq!(
        sc["budget_used"]["task_total_loc"],
        json!(10),
        "budget_used not changed by rejected settle"
    );
    assert!(
        sc["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "task_total_exceeded" && v["resolved"] == json!(false))
    );
}

#[test]
fn r_settle_budget_04_next_batch_blocked_after_actual_overrun() {
    let fx = Fx::new("sb04");
    let b1 = fx.begin(1, 1, 10, json!(["src/a.txt"]));
    let bid1 = b1["batch_id"].as_str().unwrap();
    let ev1 = fx.evidence(bid1, json!(["src/a.txt"]), 1500);
    let b2 = fx.begin(2, 1, 10, json!(["src/a.txt"]));
    assert_eq!(ev1["ok"], json!(false));
    assert_eq!(
        b2["ok"],
        json!(false),
        "next batch must be blocked once actual cumulative task_total_loc already exceeded 1200"
    );
    assert!(
        b2["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("task_total_exceeded")
    );
}

#[test]
fn r_settle_budget_05_estimate_exceeded_not_washed_on_settle() {
    let fx = Fx::new("sb05");
    let b = fx.begin(1, 1, 10, json!(["src/a.txt"]));
    assert_eq!(b["ok"], json!(true), "begin batch sanity: {b}");
    let bid = b["batch_id"].as_str().unwrap().to_string();
    let root = fx.project.clone();
    let paths = fx.paths.clone();
    let sid_owned = fx.sid.clone();
    update_state(&paths, &UpdateOptions::default(), move |st| {
        let sess = st.sessions.get_mut(&sid_owned).unwrap();
        for f in ["src/a.txt", "src/b.txt"] {
            hook_post_tool_use_sess(
                sess,
                &root,
                None,
                &json!({"tool_name":"Write","tool_input":{"file_path":f,"content":"x"}}),
                now_ms(),
            );
        }
    })
    .unwrap();

    let before_sc = fx.scope_json();
    let est_before: Vec<&Value> = before_sc["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "estimate_exceeded")
        .collect();
    assert!(
        !est_before.is_empty(),
        "post-tool-use must record estimate_exceeded for 2 actual > 1 estimated"
    );

    let ev = fx.evidence(&bid, json!(["src/a.txt"]), 10);
    let after_sc = fx.scope_json();
    let est_after: Vec<Value> = after_sc["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "estimate_exceeded")
        .cloned()
        .collect();
    assert_eq!(ev["ok"], json!(true));
    assert_eq!(est_after.len(), 1);
    assert_eq!(
        est_after[0]["resolved"],
        json!(false),
        "estimate_exceeded must not be auto-resolved by settle"
    );
}

// ---------------------------------------------------------------- expanded settle / purpose / budget tests

#[test]
fn over_budget_settle_fake_quote_rejected_and_real_quote_confirms() {
    let fx = Fx::new("sb-confirm");
    let b = fx.begin(1, 1, 10, json!(["src/a.txt"]));
    let bid = b["batch_id"].as_str().unwrap().to_string();

    // First overrun attempt without user_quote rejected -> unresolved task_total_exceeded recorded.
    let ev_reject = fx.evidence(&bid, json!(["src/a.txt"]), 1500);
    assert_eq!(ev_reject["ok"], json!(false));

    // Retry with a fake non-blank user_quote (not in wire) -> still rejected, batch stays open.
    let mut fake_args = json!({
        "session_id": fx.sid, "task_id": "task_seed1", "batch_id": bid,
        "files_changed": ["src/a.txt"], "loc_changed": 1500,
        "tests": [{"path":"src/a.txt","result":"pass","command":"cargo test"}],
        "user_quote": "伪造的用户同意超预算原话XYZ",
    });
    let fake_res = tool_record_scope_evidence(&fx.paths, &fake_args).unwrap();
    assert_eq!(fake_res["ok"], json!(false));
    assert_eq!(fx.scope_json()["batches"][0]["status"], json!("open"));

    // Retry with a REAL user quote present in user wire -> C-level confirm ok:true, task_total resolved.
    let real_q = "这批超预算没关系用户明确批准写够一千五百行";
    fx.seed_user_quote(real_q);
    fake_args["user_quote"] = json!(real_q);
    let ok_res = tool_record_scope_evidence(&fx.paths, &fake_args).unwrap();
    assert_eq!(
        ok_res["ok"],
        json!(true),
        "real user quote confirms budget overflow: {ok_res}"
    );
    let sc = fx.scope_json();
    assert_eq!(sc["batches"][0]["status"], json!("settled"));
    assert_eq!(
        sc["batches"][0]["evidence"]["over_budget_confirmed"],
        json!(true)
    );
    assert!(
        sc["violations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["kind"] == "task_total_exceeded")
            .all(|v| v["resolved"] == json!(true)),
        "task_total_exceeded resolved after verified confirmation"
    );
    assert_eq!(sc["budget_used"]["task_total_loc"], json!(1500));
    assert_eq!(sc["budget_used"]["loc"], json!(1500));
    assert_eq!(sc["budget_used"]["files"], json!(1));
}

#[test]
fn budget_used_settled_actual_plus_open_estimate_rule() {
    let fx = Fx::new("sb-mix");
    let b1 = fx.begin(1, 1, 10, json!(["src/a.txt"]));
    let bid1 = b1["batch_id"].as_str().unwrap().to_string();
    // loc 50 vs est 10 is >2x deviation (records loc_deviation unresolved) but settles ok and updates actual.
    let ev1 = fx.evidence(&bid1, json!(["src/a.txt"]), 50);
    assert_eq!(ev1["ok"], json!(true));
    let sc1 = fx.scope_json();
    assert_eq!(sc1["budget_used"]["loc"], json!(50));
    assert_eq!(sc1["budget_used"]["task_total_loc"], json!(50));

    let b2 = fx.begin(2, 1, 30, json!(["src/b.txt"]));
    assert_eq!(b2["ok"], json!(true), "{b2}");
    let sc2 = fx.scope_json();
    assert_eq!(
        sc2["budget_used"]["loc"],
        json!(50),
        "budget_used.loc sums settled actual only"
    );
    assert_eq!(
        sc2["budget_used"]["task_total_loc"],
        json!(80),
        "task_total_loc = settled actual 50 + open est 30"
    );
    assert_eq!(sc2["budget_used"]["files"], json!(1));
    assert_eq!(sc2["budget_used"]["task_total_files"], json!(2));
    // Also gov view budget_used matches persisted scope.
    assert_eq!(fx.gov_scope()["budget_used"]["task_total_loc"], json!(80));
    // read_scope helper roundtrip sees same budget_used.
    let st = load_state(&fx.paths).unwrap();
    let sc_r = read_scope(st.sessions.get(&fx.sid).unwrap()).unwrap();
    assert_eq!(sc_r.budget_used.task_total_loc, 80);
}

#[test]
fn waived_test_purpose_restriction_via_tools() {
    for purpose in ["refactor", "cleanup", "bugfix"] {
        let fx = Fx::with_cfg(
            &format!("waive-{purpose}"),
            json!({"launch":"none","governance_enabled":true}),
        );
        let mut bargs = fx.begin_args(1, 1, 50, json!(["src/a.txt"]));
        bargs["purpose"] = json!(purpose);
        let b = tool_begin_write_batch(&fx.paths, &bargs).unwrap();
        assert_eq!(
            b["ok"],
            json!(true),
            "purpose {purpose} enabled by default autonomy: {b}"
        );
        assert_eq!(fx.scope_json()["batches"][0]["purpose"], json!(purpose));
        let bid = b["batch_id"].as_str().unwrap();

        let quote = "用户明确说这批可以不跑测试";
        fx.seed_user_quote(quote);
        let ev = tool_record_scope_evidence(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": "task_seed1", "batch_id": bid,
                "files_changed": ["src/a.txt"], "loc_changed": 50,
                "tests": [], "user_waived_test": true, "user_quote": quote,
            }),
        )
        .unwrap();
        assert_eq!(ev["ok"], json!(false), "{purpose} waiver must be rejected");
        assert_eq!(ev["requires_c_level"], json!(true));
        let reason = ev["rejected_reason"].as_str().unwrap_or("");
        assert!(
            reason.contains("B 级重构/清理/修 bug 不接受测试豁免") && reason.contains(purpose),
            "{reason}"
        );
        assert_eq!(fx.scope_json()["batches"][0]["status"], json!("open"));
    }

    // task_product with real quote + no tests allowed; fake quote rejected first.
    let fx = Fx::new("waive-task-product");
    let b = fx.begin(1, 1, 50, json!(["src/a.txt"]));
    let bid = b["batch_id"].as_str().unwrap();
    let ev_fake = tool_record_scope_evidence(
        &fx.paths,
        &json!({
            "session_id": fx.sid, "task_id": "task_seed1", "batch_id": bid,
            "files_changed": ["src/a.txt"], "loc_changed": 50,
            "tests": [], "user_waived_test": true, "user_quote": "假豁免原话不存在",
        }),
    )
    .unwrap();
    assert_eq!(ev_fake["ok"], json!(false));

    let q = "用户说这批任务产物可以不测";
    fx.seed_user_quote(q);
    let ev_ok = tool_record_scope_evidence(
        &fx.paths,
        &json!({
            "session_id": fx.sid, "task_id": "task_seed1", "batch_id": bid,
            "files_changed": ["src/a.txt"], "loc_changed": 50,
            "tests": [], "user_waived_test": true, "user_quote": q,
        }),
    )
    .unwrap();
    assert_eq!(ev_ok["ok"], json!(true), "{ev_ok}");
    assert_eq!(
        fx.scope_json()["batches"][0]["evidence"]["user_waived_test"],
        json!(true)
    );
}

#[test]
fn autonomy_three_switches_true_false_matrix_and_invalid_purpose() {
    for (purpose, key) in [
        ("cleanup", "cleanup"),
        ("refactor", "refactor"),
        ("bugfix", "bugfix"),
    ] {
        let fx_off = Fx::with_cfg(
            &format!("sw-off-{purpose}"),
            json!({"launch":"none","governance_enabled":true,"autonomy":{key: false}}),
        );
        let mut b_off = fx_off.begin_args(1, 1, 10, json!(["src/a.txt"]));
        b_off["purpose"] = json!(purpose);
        let r_off = tool_begin_write_batch(&fx_off.paths, &b_off).unwrap();
        assert_eq!(
            r_off["ok"],
            json!(false),
            "{purpose} switch false must reject: {r_off}"
        );
        assert!(
            r_off["rejected_reason"]
                .as_str()
                .unwrap_or("")
                .contains("自动授权已被配置关闭")
        );
        assert_eq!(
            fx_off.scope_json()["batches"].as_array().unwrap().len(),
            0,
            "rejected begin adds no batch"
        );

        let fx_on = Fx::with_cfg(
            &format!("sw-on-{purpose}"),
            json!({"launch":"none","governance_enabled":true,"autonomy":{key: true}}),
        );
        let mut b_on = fx_on.begin_args(1, 1, 10, json!(["src/a.txt"]));
        b_on["purpose"] = json!(purpose);
        let r_on = tool_begin_write_batch(&fx_on.paths, &b_on).unwrap();
        assert_eq!(
            r_on["ok"],
            json!(true),
            "{purpose} switch true must pass: {r_on}"
        );
    }

    // task_product always allowed even with all three autonomy switches false.
    let fx_all_off = Fx::with_cfg(
        "sw-all-off",
        json!({"launch":"none","governance_enabled":true,"autonomy":{"cleanup":false,"refactor":false,"bugfix":false}}),
    );
    assert_eq!(
        fx_all_off.begin(1, 1, 10, json!(["src/a.txt"]))["ok"],
        json!(true)
    );

    // Invalid purpose value rejected with enum guidance.
    let mut bad_p = fx_all_off.begin_args(2, 1, 10, json!(["src/b.txt"]));
    bad_p["purpose"] = json!("bogus_purpose");
    let r_bad = tool_begin_write_batch(&fx_all_off.paths, &bad_p).unwrap();
    assert_eq!(r_bad["ok"], json!(false));
    assert!(
        r_bad["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("purpose")
    );
}

#[test]
fn delete_quote_rule9b_and_delete_confirmed_batch_field() {
    let fx = Fx::new("del-quote");
    // Fake delete quote rejected by 9b.
    let mut b1 = fx.begin_args(1, 1, 10, json!(["src/old.txt"]));
    b1["delete_confirmation_quote"] = json!("用户同意删除 src/old.txt 文件");
    let r_fake = tool_begin_write_batch(&fx.paths, &b1).unwrap();
    assert_eq!(r_fake["ok"], json!(false));
    assert!(
        r_fake["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("delete_confirmation_quote")
    );

    // Empty-string delete quote also treated as confirmation attempt and rejected (no fake confirm).
    let mut b_empty = fx.begin_args(1, 1, 10, json!(["src/old.txt"]));
    b_empty["delete_confirmation_quote"] = json!("   ");
    let r_empty = tool_begin_write_batch(&fx.paths, &b_empty).unwrap();
    assert_eq!(r_empty["ok"], json!(false));

    // Real user delete quote verified -> begin ok and delete_confirmed=true persisted on batch.
    let real_q = "用户确认删除 src/old.txt 这个旧文件";
    fx.seed_user_quote(real_q);
    let mut b_ok = fx.begin_args(1, 1, 10, json!(["src/old.txt"]));
    b_ok["delete_confirmation_quote"] = json!(real_q);
    let r_ok = tool_begin_write_batch(&fx.paths, &b_ok).unwrap();
    assert_eq!(r_ok["ok"], json!(true), "{r_ok}");
    let sc = fx.scope_json();
    assert_eq!(sc["batches"][0]["delete_confirmed"], json!(true));
    assert_eq!(sc["batches"][0]["purpose"], json!("task_product"));
}

#[test]
fn declare_new_task_and_restore_enforcement_require_verified_quote() {
    use lh_core::governance::tool_declare_write_scope;
    let fx = Fx::new("decl-quote");

    // OpenNewTask with fake quote rejected and old scope/violations untouched.
    let new_task_fake = tool_declare_write_scope(
        &fx.paths,
        &json!({
            "session_id": fx.sid, "paths": ["src/"], "new_task_approved_by_user": true,
            "user_quote": "老板从未说过开新任务的假原话",
        }),
    )
    .unwrap();
    assert_eq!(new_task_fake["ok"], json!(false));
    assert!(
        new_task_fake["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("原话未在用户真实消息中找到"),
        "unexpected reject body: {new_task_fake}"
    );

    // restore_enforcement with fake quote rejected -> downgraded_advisory unchanged.
    let restore_fake = tool_declare_write_scope(
        &fx.paths,
        &json!({
            "session_id": fx.sid, "paths": ["src/"], "restore_enforcement": true,
            "user_quote": "伪造的恢复严格原话",
        }),
    )
    .unwrap();
    assert_eq!(restore_fake["ok"], json!(false));
    assert_eq!(fx.scope_json()["downgraded_advisory"], json!(false)); // seed_scope set false

    // Make scope downgraded_advisory=true via push_violation, then restore with REAL quote -> false and out_of_scope reconciled.
    let old_v = lh_core::governance::scope_state::Violation {
        kind: "out_of_scope".to_string(),
        detail: "写集越界路径：other/old.rs".to_string(),
        at: 1,
        batch_id: None,
        resolved: false,
    };
    update_state(&fx.paths, &UpdateOptions::default(), |st| {
        let sess = st.sessions.get_mut(&fx.sid).unwrap();
        let mut sc = read_scope(sess).unwrap();
        sc.paths.push("other/old.rs".to_string());
        sc.push_violation(old_v);
        write_scope(sess, &sc);
    })
    .unwrap();
    assert_eq!(fx.scope_json()["downgraded_advisory"], json!(true));

    let rq = "用户明确要求恢复 strict 强制执行";
    fx.seed_user_quote(rq);
    // Note scope.paths already contains other/old.rs from previous declare call? Previous declares failed before write; here we added other/old.rs manually and re-declare ["src/"] (without extend_of) replaces scope.paths with ["src/"] -> other/old.rs no longer in scope -> stays unresolved; restore still clears downgraded_advisory.
    let r_real = tool_declare_write_scope(
        &fx.paths,
        &json!({
            "session_id": fx.sid, "paths": ["src/"], "restore_enforcement": true, "user_quote": rq,
        }),
    )
    .unwrap();
    assert_eq!(r_real["ok"], json!(true), "{r_real}");
    assert_eq!(fx.scope_json()["downgraded_advisory"], json!(false));
    assert_eq!(
        r_real["violations"].as_array().unwrap().len(),
        1,
        "unresolved out_of_scope for other/old.rs truthfully returned"
    );

    // Declare again adding other/old.rs into declared paths -> reconcile resolves that out_of_scope and return violations becomes [].
    let r_decl2 = tool_declare_write_scope(
        &fx.paths,
        &json!({"session_id": fx.sid, "paths": ["src/", "other/old.rs"]}),
    )
    .unwrap();
    assert_eq!(r_decl2["ok"], json!(true));
    assert_eq!(r_decl2["violations"], json!([]));
}

mod fix1_regression_tests {
    use super::*;
    use lh_core::governance::scope_state::{BatchRecord, Violation};
    use lh_core::governance::tool_declare_write_scope;

    fn set_task_file_limit(fx: &Fx, n: u64) {
        let sid = fx.sid.clone();
        update_state(&fx.paths, &UpdateOptions::default(), move |st| {
            let sess = st.sessions.get_mut(&sid).unwrap();
            let mut sc = read_scope(sess).unwrap();
            sc.effective_limits.task_total_files = n;
            write_scope(sess, &sc);
        })
        .unwrap();
    }

    fn unresolved_count(sc: &Value, kind: &str) -> usize {
        sc["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| v["kind"] == json!(kind) && v["resolved"] == json!(false))
                    .count()
            })
            .unwrap_or(0)
    }

    fn post_write(fx: &Fx, rel: &str, at: i64) {
        let root = fx.project.clone();
        let paths = fx.paths.clone();
        let sid = fx.sid.clone();
        let rel_s = rel.to_string();
        update_state(&paths, &UpdateOptions::default(), move |st| {
            let sess = st.sessions.get_mut(&sid).unwrap();
            hook_post_tool_use_sess(
                sess,
                &root,
                None,
                &json!({"tool_name": "Write", "tool_input": {"file_path": rel_s, "content": "x"}}),
                at,
            );
        })
        .unwrap();
    }

    fn batch_by_id<'a>(sc: &'a Value, bid: &str) -> Option<&'a Value> {
        sc["batches"]
            .as_array()?
            .iter()
            .find(|b| b["batch_id"] == json!(bid))
    }

    #[test]
    fn fix1_p1_2_tte_corrected_loc_resettle_and_next_begin() {
        let fx = Fx::new("fix1-tte-loc");
        let b1 = fx.begin(1, 1, 10, json!(["src/a.txt"]));
        assert_eq!(b1["ok"], json!(true), "{b1}");
        let bid = b1["batch_id"].as_str().unwrap_or("").to_string();
        let ev1 = fx.evidence(&bid, json!(["src/a.txt"]), 1500);
        let ev2 = fx.evidence(&bid, json!(["src/a.txt"]), 20);
        let sc = fx.scope_json();
        let tte_all: Vec<&Value> = sc["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| v["kind"] == json!("task_total_exceeded"))
                    .collect()
            })
            .unwrap_or_default();
        let tte_unres = unresolved_count(&sc, "task_total_exceeded");
        let b2 = fx.begin(2, 1, 10, json!(["src/b.txt"]));

        assert_eq!(ev1["ok"], json!(false));
        assert_eq!(
            ev2["ok"],
            json!(true),
            "corrected loc=20 settle must succeed: {ev2}"
        );
        assert!(
            !tte_all.is_empty(),
            "non-vacuous: rejected overrun recorded tte"
        );
        assert_eq!(
            tte_unres, 0,
            "all tte resolved after corrected settle: {tte_all:?}"
        );
        assert!(tte_all.iter().all(|v| v["resolved"] == json!(true)));
        assert_eq!(
            b2["ok"],
            json!(true),
            "next begin must pass after corrected settle: {b2}"
        );
    }

    #[test]
    fn fix1_p1_2_tte_corrected_files_resettle_and_next_begin() {
        let fx = Fx::new("fix1-tte-files");
        let b1 = fx.begin(1, 3, 20, json!(["src/f1.txt", "src/f2.txt", "src/f3.txt"]));
        assert_eq!(b1["ok"], json!(true), "{b1}");
        let bid = b1["batch_id"].as_str().unwrap_or("").to_string();
        set_task_file_limit(&fx, 2);
        let ev1 = fx.evidence(&bid, json!(["src/f1.txt", "src/f2.txt", "src/f3.txt"]), 20);
        let sc1 = fx.scope_json();
        let ev2 = fx.evidence(&bid, json!(["src/f1.txt"]), 20);
        let sc2 = fx.scope_json();
        let b2 = fx.begin(2, 1, 20, json!(["src/f2.txt"]));

        assert_eq!(
            ev1["ok"],
            json!(false),
            "3 files > task_total_files=2 must reject: {ev1}"
        );
        assert_eq!(unresolved_count(&sc1, "task_total_exceeded"), 1);
        assert_eq!(
            ev2["ok"],
            json!(true),
            "reduced files_changed settle must succeed: {ev2}"
        );
        assert_eq!(unresolved_count(&sc2, "task_total_exceeded"), 0, "{sc2}");
        assert_eq!(sc2["budget_used"]["task_total_files"], json!(1));
        assert_eq!(
            b2["ok"],
            json!(true),
            "next files batch begin allowed: {b2}"
        );
    }

    #[test]
    fn fix1_p1_2_tte_c_confirmed_overrun_next_batches_budget_used() {
        let fx = Fx::new("fix1-tte-cconf");
        let q = "这批允许超过一千二百行上限请继续确认执行";
        fx.seed_user_quote(q);
        let b1 = fx.begin(1, 1, 10, json!(["src/a.txt"]));
        let bid1 = b1["batch_id"].as_str().unwrap_or("").to_string();
        let ev_rej = fx.evidence(&bid1, json!(["src/a.txt"]), 1500);
        let settle_args = json!({
            "session_id": fx.sid, "task_id": "task_seed1", "batch_id": bid1,
            "files_changed": ["src/a.txt"], "loc_changed": 1500,
            "tests": [{"path":"src/a.txt","result":"pass","command":"cargo test"}],
            "user_quote": q,
        });
        let ev1 = tool_record_scope_evidence(&fx.paths, &settle_args).unwrap();
        let sc1 = fx.scope_json();

        let b2 = fx.begin(2, 1, 20, json!(["src/b.txt"]));
        let bid2 = b2["batch_id"].as_str().unwrap_or("").to_string();
        let mut ev2 = Value::Null;
        let mut b3 = Value::Null;
        let mut b4 = Value::Null;
        let mut b5_over = Value::Null;
        let mut b5_ok = Value::Null;
        if !bid2.is_empty() {
            ev2 = fx.evidence(&bid2, json!(["src/b.txt"]), 20);
            b3 = fx.begin(3, 1, 400, json!(["src/c.txt"]));
            b4 = fx.begin(4, 1, 400, json!(["src/d.txt"]));
            b5_over = fx.begin(5, 1, 400, json!(["src/e.txt"]));
            b5_ok = fx.begin(5, 1, 380, json!(["src/e.txt"]));
        }

        assert_eq!(ev_rej["ok"], json!(false));
        assert_eq!(ev1["ok"], json!(true), "{ev1}");
        assert_eq!(sc1["budget_used"]["task_total_loc"], json!(1500));
        assert_eq!(sc1["budget_used"]["loc"], json!(1500));
        assert_eq!(unresolved_count(&sc1, "task_total_exceeded"), 0);
        assert_eq!(
            b2["ok"],
            json!(true),
            "confirmed extra loc frees normal quota (spec B2 est 20): {b2}"
        );
        assert_eq!(b2["effective_limits"]["task_total_loc"], json!(1200));
        assert_eq!(
            ev2["ok"],
            json!(true),
            "settle within confirmed+effective budget: {ev2}"
        );
        assert_eq!(b3["ok"], json!(true), "consecutive batch B3 begin ok: {b3}");
        assert_eq!(b4["ok"], json!(true), "consecutive batch B4 begin ok: {b4}");
        // b5_over was rejected (adds nothing), then b5_ok opened with est_loc=380 (adds 380):
        // settled actual 1520 + open B3 400 + open B4 400 + open B5 380 = 2700 (= new effective limit).
        assert_eq!(
            fx.scope_json()["budget_used"]["task_total_loc"],
            json!(2700)
        );
        assert_eq!(fx.scope_json()["budget_used"]["loc"], json!(1520));
        assert_eq!(
            b5_over["ok"],
            json!(false),
            "exceeding new effective limit 2700 blocked by rule 6: {b5_over}"
        );
        assert_eq!(
            b5_over["must_reduce_to"]["estimated_loc"],
            json!(380),
            "must_reduce_to non-zero remaining budget"
        );
        assert_eq!(
            b5_ok["ok"],
            json!(true),
            "must_reduce_to suggestion is executable: {b5_ok}"
        );
    }

    #[test]
    fn fix1_p1_2_post_source_tte_converges_on_batch_settle() {
        let fx = Fx::new("fix1-post-tte");
        set_task_file_limit(&fx, 2);
        let b1 = fx.begin(1, 1, 20, json!(["src/a.txt"]));
        assert_eq!(b1["ok"], json!(true), "{b1}");
        let bid = b1["batch_id"].as_str().unwrap_or("").to_string();
        for (i, f) in ["src/u1.txt", "src/u2.txt", "src/u3.txt"]
            .iter()
            .enumerate()
        {
            post_write(&fx, f, now_ms() + i as i64);
        }
        let sc_mid = fx.scope_json();
        let tte_pre_unres = sc_mid["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| {
                        v["kind"] == json!("task_total_exceeded")
                            && v["resolved"] == json!(false)
                            && v["batch_id"] == json!(bid)
                    })
                    .count()
            })
            .unwrap_or(0);

        let ev = fx.evidence(&bid, json!(["src/a.txt"]), 20);
        let sc_after = fx.scope_json();
        let tte_post_unres = sc_after["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| {
                        v["kind"] == json!("task_total_exceeded") && v["resolved"] == json!(false)
                    })
                    .count()
            })
            .unwrap_or(usize::MAX);
        let b2 = fx.begin(2, 1, 20, json!(["src/b.txt"]));

        assert!(
            tte_pre_unres >= 1,
            "precondition: Post pushed batch tte: {sc_mid}"
        );
        assert_eq!(ev["ok"], json!(true), "compliant settle ok: {ev}");
        assert_eq!(
            tte_post_unres, 0,
            "Post tte for settled batch converged: {sc_after}"
        );
        assert_eq!(
            b2["ok"],
            json!(true),
            "next begin after Post tte convergence: {b2}"
        );
    }

    #[test]
    fn fix1_p2_4_multi_open_post_attribution_and_open_batch_repoint() {
        let fx = Fx::new("fix1-multi-open");
        let b1 = fx.begin(1, 2, 20, json!(["src/a.rs", "src/a2.rs"]));
        let b2 = fx.begin(2, 1, 10, json!(["src/b.rs"]));
        assert_eq!(b1["ok"], json!(true));
        assert_eq!(b2["ok"], json!(true));
        let bid1 = b1["batch_id"].as_str().unwrap_or("").to_string();
        let bid2 = b2["batch_id"].as_str().unwrap_or("").to_string();
        let t0 = now_ms();

        post_write(&fx, "src/a.rs", t0);
        post_write(&fx, "src/b.rs", t0 + 10);
        let sc_mid = fx.scope_json();
        let b1_act_mid = batch_by_id(&sc_mid, &bid1)
            .map(|b| b["actual_paths"].clone())
            .unwrap_or(Value::Null);
        let b2_act_mid = batch_by_id(&sc_mid, &bid2)
            .map(|b| b["actual_paths"].clone())
            .unwrap_or(Value::Null);

        let ev2 = fx.evidence(&bid2, json!(["src/b.rs"]), 10);
        let open_after_ev2 = fx.scope_json()["open_batch_id"].clone();
        post_write(&fx, "src/a2.rs", t0 + 100);
        let sc_end = fx.scope_json();
        let b1_act_end = batch_by_id(&sc_end, &bid1)
            .map(|b| b["actual_paths"].clone())
            .unwrap_or(Value::Null);
        let unb_a2 = sc_end["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| {
                        v["kind"] == json!("unbatched_write")
                            && v["resolved"] == json!(false)
                            && v["detail"].as_str().unwrap_or("").contains("src/a2.rs")
                    })
                    .count()
            })
            .unwrap_or(0);

        assert_eq!(ev2["ok"], json!(true), "{ev2}");
        assert!(
            b1_act_mid
                .as_array()
                .map(|a| a.iter().any(|p| p == "src/a.rs"))
                .unwrap_or(false),
            "B1 got src/a.rs: {b1_act_mid}"
        );
        assert!(
            !b2_act_mid
                .as_array()
                .map(|a| a.iter().any(|p| p == "src/a.rs"))
                .unwrap_or(false),
            "B2 must not own src/a.rs: {b2_act_mid}"
        );
        assert!(
            b2_act_mid
                .as_array()
                .map(|a| a.iter().any(|p| p == "src/b.rs"))
                .unwrap_or(false),
            "B2 got its own src/b.rs: {b2_act_mid}"
        );
        assert!(
            !b1_act_mid
                .as_array()
                .map(|a| a.iter().any(|p| p == "src/b.rs"))
                .unwrap_or(false),
            "B1 must not own B2's src/b.rs: {b1_act_mid}"
        );
        assert_eq!(
            open_after_ev2,
            json!(bid1),
            "open_batch_id repointed to remaining open B1"
        );
        assert!(
            b1_act_end
                .as_array()
                .map(|a| a.iter().any(|p| p == "src/a2.rs"))
                .unwrap_or(false),
            "B1 got src/a2.rs: {b1_act_end}"
        );
        assert_eq!(unb_a2, 0, "src/a2.rs covered by open B1 not unbatched");
    }

    #[test]
    fn fix1_p2_4_out_of_scope_post_not_in_actual_or_unbatched() {
        let fx1 = Fx::new("fix1-oos-with-b");
        let b1 = fx1.begin(1, 1, 20, json!(["src/a.rs"]));
        assert_eq!(b1["ok"], json!(true));
        post_write(&fx1, "other/outside.rs", now_ms());
        let sc1 = fx1.scope_json();
        let b1_act = sc1["batches"][0]["actual_paths"].clone();
        let oos_cnt = sc1["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| {
                        v["kind"] == json!("out_of_scope")
                            && v["detail"]
                                .as_str()
                                .unwrap_or("")
                                .contains("other/outside.rs")
                    })
                    .count()
            })
            .unwrap_or(0);
        let unb1 = sc1["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| {
                        v["kind"] == json!("unbatched_write")
                            && v["detail"]
                                .as_str()
                                .unwrap_or("")
                                .contains("other/outside.rs")
                    })
                    .count()
            })
            .unwrap_or(0);

        let fx2 = Fx::new("fix1-oos-no-b");
        post_write(&fx2, "other/outside2.rs", now_ms());
        let sc2 = fx2.scope_json();
        let unb2 = sc2["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| {
                        v["kind"] == json!("unbatched_write")
                            && v["detail"]
                                .as_str()
                                .unwrap_or("")
                                .contains("other/outside2.rs")
                    })
                    .count()
            })
            .unwrap_or(0);

        assert!(oos_cnt >= 1);
        assert_eq!(
            b1_act,
            json!([]),
            "out-of-scope path must not enter open batch actual_paths"
        );
        assert_eq!(
            unb1, 0,
            "out-of-scope path not double-counted as unbatched_write (batch open)"
        );
        assert_eq!(
            unb2, 0,
            "out-of-scope path not double-counted as unbatched_write (no open batch)"
        );
        assert_eq!(
            sc2["downgraded_advisory"],
            json!(true),
            "real unresolved oos still degrades"
        );
    }

    #[test]
    fn fix1_p2_4_unbatched_begin_at_time_guard() {
        let mk_batch = |id: &str, file: &str, created_at: i64, rec_at: i64| -> BatchRecord {
            serde_json::from_value(json!({
                "batch_id": id, "batch_index": 1, "scope_id": "ws_seed1",
                "paths": [file], "estimated_files": 1, "estimated_loc": 10,
                "actual_paths": [file],
                "evidence": {"files_changed": [file], "loc_changed": 10, "recorded_at": rec_at},
                "status": "settled", "purpose": "task_product", "delete_confirmed": false,
                "created_at": created_at
            }))
            .unwrap()
        };
        let mut sc = ScopeState {
            paths: vec!["src/".to_string()],
            batches: vec![
                mk_batch("b_old", "src/old.rs", 999, 5000),
                mk_batch("b_eq", "src/eq.rs", 1000, 5000),
                mk_batch("b_legacy", "src/legacy.rs", 0, 1500),
            ],
            ..Default::default()
        };
        for p in ["src/old.rs", "src/eq.rs", "src/legacy.rs"] {
            sc.push_violation(Violation {
                kind: "unbatched_write".to_string(),
                detail: format!("{}{p}", lh_intent::UNBATCHED_DETAIL_PREFIX),
                at: 1000,
                batch_id: None,
                resolved: false,
            });
        }
        sc.reconcile_violations();
        let resolved_for = |p: &str| -> Option<bool> {
            sc.violations
                .iter()
                .find(|v| v.detail.contains(p))
                .map(|v| v.resolved)
        };
        assert_eq!(
            resolved_for("src/old.rs"),
            Some(false),
            "batch opened before violation (created_at 999 < at 1000) must not wash unbatched_write despite later settle recorded_at"
        );
        assert_eq!(
            resolved_for("src/eq.rs"),
            Some(true),
            "later/same-ms batch (created_at == at 1000) covering path resolves unbatched_write"
        );
        assert_eq!(
            resolved_for("src/legacy.rs"),
            Some(true),
            "legacy batch with created_at==0 falls back to settle recorded_at (1500 >= 1000)"
        );
    }

    #[test]
    fn fix1_p2_4_resolved_unbatched_does_not_suppress_new_unbatched() {
        let fx = Fx::new("fix1-unb-reopen");
        let detail = format!("{}src/a.txt", lh_intent::UNBATCHED_DETAIL_PREFIX);
        update_state(&fx.paths, &UpdateOptions::default(), |st| {
            let sess = st.sessions.get_mut(&fx.sid).unwrap();
            let mut sc = read_scope(sess).unwrap();
            sc.violations.push(Violation {
                kind: "unbatched_write".to_string(),
                detail: detail.clone(),
                at: 1,
                batch_id: None,
                resolved: true,
            });
            write_scope(sess, &sc);
        })
        .unwrap();
        post_write(&fx, "src/a.txt", 10_000);
        let sc_after = fx.scope_json();
        let arr = sc_after["violations"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let matching: Vec<&Value> = arr
            .iter()
            .filter(|v| {
                v["kind"] == json!("unbatched_write")
                    && v["detail"].as_str() == Some(detail.as_str())
            })
            .collect();
        let unres = matching
            .iter()
            .filter(|v| v["resolved"] == json!(false))
            .count();
        let res = matching
            .iter()
            .filter(|v| v["resolved"] == json!(true))
            .count();
        assert_eq!(res, 1, "old resolved unbatched_write stays resolved");
        assert_eq!(
            unres, 1,
            "new unbatched write after prior resolved entry must record fresh unresolved item: {matching:?}"
        );
    }

    #[test]
    fn fix1_control_scope_settle_normal_budget_and_estimate() {
        let fx = Fx::new("fix1-settle-ctl");
        let b = fx.begin(1, 1, 50, json!(["src/a.txt"]));
        assert_eq!(b["ok"], json!(true));
        let bid = b["batch_id"].as_str().unwrap_or("").to_string();
        let ev = fx.evidence(&bid, json!(["src/a.txt"]), 50);
        assert_eq!(ev["ok"], json!(true));
        let sc = fx.scope_json();
        assert_eq!(sc["budget_used"]["task_total_loc"], json!(50));
        assert_eq!(sc["budget_used"]["task_total_files"], json!(1));
        assert_eq!(sc["downgraded_advisory"], json!(false));
    }

    #[test]
    fn fix2_p2_2_c_confirm_files_over_mrt_verbatim_begin_ok() {
        let fx = Fx::new("fix2-mrt-files");
        let q = "用户明确批准这批文件数超一点继续干下去";
        fx.seed_user_quote(q);
        let b1 = fx.begin(1, 3, 10, json!(["src/a1.txt", "src/a2.txt", "src/a3.txt"]));
        assert_eq!(b1["ok"], json!(true), "{b1}");
        let bid1 = b1["batch_id"].as_str().unwrap().to_string();
        let td = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "paths": ["src/"], "limits": {"task_total_files": 2}
            }),
        )
        .unwrap();
        assert_eq!(td["ok"], json!(true), "{td}");
        let ev1 = tool_record_scope_evidence(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": "task_seed1", "batch_id": bid1,
                "files_changed": ["src/a1.txt", "src/a2.txt", "src/a3.txt"], "loc_changed": 10,
                "tests": [{"path":"src/a1.txt","result":"pass","command":"cargo test"}],
                "user_quote": q,
            }),
        )
        .unwrap();
        assert_eq!(ev1["ok"], json!(true), "C-confirm files settle: {ev1}");
        let sc1 = fx.scope_json();
        assert_eq!(sc1["effective_limits"]["task_total_files"], json!(2));
        assert_eq!(sc1["budget_used"]["task_total_files"], json!(3));

        let b2_over = fx.begin(2, 3, 10, json!(["src/b1.txt", "src/b2.txt", "src/b3.txt"]));
        assert_eq!(b2_over["ok"], json!(false), "{b2_over}");
        let mrt = b2_over["must_reduce_to"].clone();
        assert_eq!(mrt["estimated_files"], json!(2), "{b2_over}");
        assert_eq!(
            mrt["estimated_loc"],
            json!(400),
            "rem_loc 1200 must clamp to max_loc 400: {b2_over}"
        );
        let est_f = mrt["estimated_files"].as_u64().unwrap();
        let est_loc = mrt["estimated_loc"].as_u64().unwrap();
        let verbatim = fx.begin(2, est_f, est_loc, json!(["src/b1.txt", "src/b2.txt"]));
        assert_eq!(verbatim["ok"], json!(true), "verbatim mrt fill: {verbatim}");
        let sc_after = fx.scope_json();
        assert_eq!(
            sc_after["effective_limits"]["task_total_files"],
            json!(2),
            "stored effective_limits untampered"
        );
        assert_eq!(
            sc_after["budget_used"]["task_total_files"],
            json!(3 + est_f)
        );
    }

    #[test]
    fn fix2_p2_2_loc_over_mrt_files_clamped_verbatim_begin_ok() {
        let fx = Fx::new("fix2-mrt-loc");
        let b1 = fx.begin(1, 1, 400, json!(["src/l1.txt"]));
        let b2 = fx.begin(2, 1, 400, json!(["src/l2.txt"]));
        let b3 = fx.begin(3, 1, 380, json!(["src/l3.txt"]));
        assert_eq!(b1["ok"], json!(true), "{b1}");
        assert_eq!(b2["ok"], json!(true), "{b2}");
        assert_eq!(b3["ok"], json!(true), "{b3}");
        let sc0 = fx.scope_json();
        assert_eq!(sc0["budget_used"]["task_total_loc"], json!(1180));
        assert_eq!(sc0["budget_used"]["task_total_files"], json!(3));

        let over = fx.begin(4, 1, 30, json!(["src/l4.txt"]));
        assert_eq!(over["ok"], json!(false), "{over}");
        let mrt = over["must_reduce_to"].clone();
        assert_eq!(
            mrt["estimated_files"],
            json!(12),
            "rem_files 37 must clamp to max_files 12: {over}"
        );
        assert_eq!(mrt["estimated_loc"], json!(20), "{over}");
        let est_f = mrt["estimated_files"].as_u64().unwrap();
        let est_loc = mrt["estimated_loc"].as_u64().unwrap();
        let fill_files: Vec<String> = (0..12).map(|i| format!("src/m_{i}.txt")).collect();
        let verbatim = fx.begin(4, est_f, est_loc, json!(fill_files));
        assert_eq!(
            verbatim["ok"],
            json!(true),
            "verbatim loc_over mrt: {verbatim}"
        );
        assert_eq!(
            fx.scope_json()["budget_used"]["task_total_loc"],
            json!(1200)
        );
        assert_eq!(
            fx.scope_json()["effective_limits"]["task_total_files"],
            json!(40)
        );
    }

    #[test]
    fn fix2_p2_2_rem_files_zero_marker_and_quote_recovery_begin_ok() {
        let fx = Fx::new("fix2-mrt-zero");
        let q = "用户批准本次超额结算两个文件并允许继续";
        fx.seed_user_quote(q);
        let b1 = fx.begin(1, 2, 20, json!(["src/z1.txt", "src/z2.txt"]));
        assert_eq!(b1["ok"], json!(true), "{b1}");
        let bid1 = b1["batch_id"].as_str().unwrap().to_string();
        let td = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "paths": ["src/"], "limits": {"task_total_files": 1}
            }),
        )
        .unwrap();
        assert_eq!(td["ok"], json!(true), "{td}");
        let sc0 = fx.scope_json();
        assert_eq!(sc0["budget_used"]["task_total_files"], json!(2));
        assert_eq!(sc0["effective_limits"]["task_total_files"], json!(1));

        let over = fx.begin(2, 1, 10, json!(["src/z3.txt"]));
        assert_eq!(over["ok"], json!(false), "{over}");
        assert_eq!(
            over["must_reduce_to"]["estimated_files"],
            json!(0),
            "{over}"
        );
        let reason = over["rejected_reason"].as_str().unwrap_or("");
        assert!(reason.contains("user_quote"), "{reason}");
        assert!(reason.contains("C"), "{reason}");
        assert!(
            reason.contains("open") || reason.contains("结清"),
            "{reason}"
        );
        assert!(reason.contains("不可直接照填"), "{reason}");
        assert!(
            !reason.contains("大于最大可放行 estimated_files"),
            "{reason}"
        );
        let sc1 = fx.scope_json();
        assert_eq!(sc1["budget_used"], sc0["budget_used"]);
        assert_eq!(sc1["effective_limits"], sc0["effective_limits"]);
        assert_eq!(unresolved_count(&sc1, "task_total_exceeded"), 0);

        let ev = tool_record_scope_evidence(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": "task_seed1", "batch_id": bid1,
                "files_changed": ["src/z1.txt", "src/z2.txt"], "loc_changed": 20,
                "tests": [{"path":"src/z1.txt","result":"pass","command":"cargo test"}],
                "user_quote": q,
            }),
        )
        .unwrap();
        assert_eq!(
            ev["ok"],
            json!(true),
            "real user_quote C-confirm settle: {ev}"
        );
        let sc2 = fx.scope_json();
        assert_eq!(sc2["task_id"], json!("task_seed1"));
        assert_eq!(sc2["effective_limits"]["task_total_files"], json!(1));
        assert_eq!(sc2["budget_used"]["task_total_files"], json!(2));
        assert_eq!(unresolved_count(&sc2, "task_total_exceeded"), 0);

        let b_next = fx.begin(2, 1, 10, json!(["src/z4.txt"]));
        assert_eq!(
            b_next["ok"],
            json!(true),
            "begin after user_quote C recovery must pass: {b_next}"
        );
    }
}

mod fix3_regression_tests {
    use super::*;
    use lh_core::governance::tool_declare_write_scope;

    #[test]
    fn fix3_p2_1_tool_loc_tighten_overdrawn_guidance_walks_declare_new_task_recovery() {
        let fx = Fx::new("fix3-p2-1-declare-rec");
        let b1 = fx.begin(1, 1, 300, json!(["src/a.txt"]));
        assert_eq!(
            b1["ok"],
            json!(true),
            "initial begin within 1200 limit: {b1}"
        );
        let bid1 = b1["batch_id"].as_str().unwrap().to_string();
        let ev1 = fx.evidence(&bid1, json!(["src/a.txt"]), 300);
        assert_eq!(
            ev1["ok"],
            json!(true),
            "settle loc=300 without quote: {ev1}"
        );
        let sc0 = fx.scope_json();
        assert_eq!(sc0["budget_used"]["task_total_loc"], json!(300));
        assert_eq!(sc0["budget_used"]["task_total_files"], json!(1));

        let td = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "paths": ["src/"], "limits": {"task_total_loc": 200}
            }),
        )
        .unwrap();
        assert_eq!(
            td["ok"],
            json!(true),
            "tighten task_total_loc to 200 must succeed: {td}"
        );
        let sc1 = fx.scope_json();
        assert_eq!(
            sc1["task_id"],
            json!("task_seed1"),
            "tighten reuses current task"
        );
        assert_eq!(sc1["effective_limits"]["task_total_loc"], json!(200));
        assert_eq!(sc1["budget_used"]["task_total_loc"], json!(300));
        assert_eq!(sc1["budget_used"]["task_total_files"], json!(1));

        let over = fx.begin(2, 1, 10, json!(["src/b.txt"]));
        assert_eq!(
            over["ok"],
            json!(false),
            "rule 6 must reject overdrawn loc: {over}"
        );
        assert_eq!(over["must_reduce_to"]["estimated_loc"], json!(0), "{over}");
        let reason = over["rejected_reason"].as_str().unwrap_or("");
        for token in [
            "不可直接照填",
            "透支",
            "record_scope_evidence",
            "declare_write_scope",
            "begin_write_batch 无 user_quote",
            "user_quote",
            "C",
            "open",
            "结清",
        ] {
            assert!(
                reason.contains(token),
                "missing {token:?} in reason: {reason}"
            );
        }
        assert!(
            reason.contains("仍超上限") || reason.contains("超过上限"),
            "{reason}"
        );
        assert!(!reason.contains("拆批"), "{reason}");
        assert!(
            !reason.contains("大于最大可放行 estimated_files"),
            "{reason}"
        );
        let sc_after_reject = fx.scope_json();
        assert_eq!(
            sc_after_reject["effective_limits"]["task_total_loc"],
            json!(200),
            "stored effective_limits.task_total_loc stays 200 (not silently reset to 1200)"
        );
        assert_eq!(sc_after_reject["budget_used"], sc1["budget_used"]);
        assert_eq!(sc_after_reject["task_id"], json!("task_seed1"));

        let q = "老板明确批准：当前任务行数上限收紧后已超支，现批准开新任务重置累计预算继续施工";
        fx.seed_user_quote(q);
        let td_new = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid,
                "paths": ["src/"],
                "new_task_approved_by_user": true,
                "user_quote": q,
            }),
        )
        .unwrap();
        assert_eq!(
            td_new["ok"],
            json!(true),
            "declare new task with real quote: {td_new}"
        );
        let new_task = td_new["task_id"].as_str().unwrap().to_string();
        let new_scope = td_new["scope_id"].as_str().unwrap().to_string();
        assert_ne!(new_task, "task_seed1", "must issue a fresh task_id");
        assert_eq!(
            td_new["budget_used"]["task_total_loc"],
            json!(0),
            "new task loc budget reset: {td_new}"
        );
        let sc_new = fx.scope_json();
        assert_eq!(sc_new["task_id"], json!(new_task));
        assert_eq!(sc_new["budget_used"]["task_total_loc"], json!(0));
        assert_eq!(sc_new["budget_used"]["task_total_files"], json!(0));

        let next_idx = sc_new["next_batch_index"].as_u64().unwrap();
        let b_ok = tool_begin_write_batch(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": new_task, "scope_id": new_scope,
                "batch_index": next_idx, "estimated_files": 1, "estimated_loc": 50,
                "paths": ["src/recovered.txt"],
            }),
        )
        .unwrap();
        assert_eq!(
            b_ok["ok"],
            json!(true),
            "begin under recovered new task must pass: {b_ok}"
        );
    }

    #[test]
    fn fix3_p2_1_tool_open_batch_est_overdraw_recovers_via_record_scope_evidence() {
        let fx = Fx::new("fix3-p2-1-open-rec");
        let b1 = fx.begin(1, 1, 120, json!(["src/a.txt"]));
        assert_eq!(b1["ok"], json!(true), "{b1}");
        let bid1 = b1["batch_id"].as_str().unwrap().to_string();
        let ev1 = fx.evidence(&bid1, json!(["src/a.txt"]), 120);
        assert_eq!(ev1["ok"], json!(true), "{ev1}");
        assert_eq!(fx.scope_json()["budget_used"]["task_total_loc"], json!(120));

        let b2 = fx.begin(2, 1, 80, json!(["src/b.txt"]));
        assert_eq!(b2["ok"], json!(true), "open batch est 80 within 1200: {b2}");
        let bid2 = b2["batch_id"].as_str().unwrap().to_string();
        assert_eq!(fx.scope_json()["budget_used"]["task_total_loc"], json!(200));

        let td = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "paths": ["src/"], "limits": {"task_total_loc": 150}
            }),
        )
        .unwrap();
        assert_eq!(td["ok"], json!(true), "tighten task_total_loc to 150: {td}");
        let sc1 = fx.scope_json();
        assert_eq!(sc1["task_id"], json!("task_seed1"));
        assert_eq!(sc1["effective_limits"]["task_total_loc"], json!(150));
        assert_eq!(
            sc1["budget_used"]["task_total_loc"],
            json!(200),
            "budget_used still includes open batch estimate 80 + settled 120"
        );
        assert_eq!(
            sc1["open_batch_id"].as_str(),
            Some(bid2.as_str()),
            "b2 remains open: {sc1}"
        );

        let next_idx = sc1["next_batch_index"].as_u64().unwrap();
        let over = tool_begin_write_batch(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": sc1["task_id"], "scope_id": sc1["scope_id"],
                "batch_index": next_idx, "estimated_files": 1, "estimated_loc": 10,
                "paths": ["src/c.txt"],
            }),
        )
        .unwrap();
        assert_eq!(
            over["ok"],
            json!(false),
            "rule 6 must reject while open est pushes over limit: {over}"
        );
        assert_eq!(over["must_reduce_to"]["estimated_loc"], json!(0), "{over}");
        let reason = over["rejected_reason"].as_str().unwrap_or("");
        for token in [
            "不可直接照填",
            "record_scope_evidence",
            "begin_write_batch 无 user_quote",
            "user_quote",
            "open",
            "结清",
        ] {
            assert!(
                reason.contains(token),
                "missing {token:?} in reason: {reason}"
            );
        }
        assert!(!reason.contains("拆批"), "{reason}");

        let ev = tool_record_scope_evidence(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": "task_seed1", "batch_id": bid2,
                "files_changed": ["src/b.txt"], "loc_changed": 20,
                "tests": [{"path":"src/b.txt","result":"pass","command":"cargo test"}],
            }),
        )
        .unwrap();
        assert_eq!(
            ev["ok"],
            json!(true),
            "settle open batch with smaller actual loc=20: {ev}"
        );
        let sc2 = fx.scope_json();
        let used_after = sc2["budget_used"]["task_total_loc"].as_u64().unwrap();
        assert_eq!(used_after, 140, "120 settled + 20 actual = 140");
        assert!(
            used_after <= 150,
            "budget_used loc must drop <= tightened limit 150"
        );
        assert_eq!(
            sc2["task_id"],
            json!("task_seed1"),
            "recovered inside same task without new task"
        );

        let idx2 = sc2["next_batch_index"].as_u64().unwrap();
        let b_ok = tool_begin_write_batch(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": sc2["task_id"], "scope_id": sc2["scope_id"],
                "batch_index": idx2, "estimated_files": 1, "estimated_loc": 10,
                "paths": ["src/d.txt"],
            }),
        )
        .unwrap();
        assert_eq!(
            b_ok["ok"],
            json!(true),
            "begin after record_scope_evidence recovery must pass: {b_ok}"
        );
    }
}

mod fix4_regression_tests {
    use super::*;
    use lh_core::governance::tool_declare_write_scope;

    #[test]
    fn fix4_p2_1_tool_zero_max_files_tighten_fake_quote_denied_real_quote_new_task_recovers() {
        let fx = Fx::new("fix4-zero-maxf");
        let td0 = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "paths": ["src/"],
                "limits": {"max_files": 0, "task_total_loc": 100}
            }),
        )
        .unwrap();
        assert_eq!(
            td0["ok"],
            json!(true),
            "tighten max_files to 0 must succeed: {td0}"
        );
        let sc0 = fx.scope_json();
        assert_eq!(sc0["effective_limits"]["max_files"], json!(0));
        assert_eq!(sc0["effective_limits"]["task_total_loc"], json!(100));
        let old_task = sc0["task_id"].as_str().unwrap().to_string();

        let next0 = sc0["next_batch_index"].as_u64().unwrap();
        let over5 = tool_begin_write_batch(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": sc0["task_id"], "scope_id": sc0["scope_id"],
                "batch_index": next0, "estimated_files": 1, "estimated_loc": 10,
                "paths": ["src/a.txt"],
            }),
        )
        .unwrap();
        assert_eq!(
            over5["ok"],
            json!(false),
            "rule 5 must reject est_files=1 at max_files=0: {over5}"
        );
        let r5 = over5["rejected_reason"].as_str().unwrap_or("");
        assert!(r5.contains("超过每批上限 max_files=0"), "{r5}");
        assert!(
            over5["must_reduce_to"].is_null(),
            "rule 5 mrt must be null: {over5}"
        );

        let sc_pre = fx.scope_json();
        let next1 = sc_pre["next_batch_index"].as_u64().unwrap();
        assert_eq!(
            next1, next0,
            "rejected rule 5 batch must not consume batch index"
        );
        let over = tool_begin_write_batch(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": sc_pre["task_id"], "scope_id": sc_pre["scope_id"],
                "batch_index": next1, "estimated_files": 0, "estimated_loc": 120,
                "paths": ["src/a.txt"],
            }),
        )
        .unwrap();
        assert_eq!(
            over["ok"],
            json!(false),
            "rule 6 loc_over must reject: {over}"
        );
        assert_eq!(
            over["must_reduce_to"]["estimated_files"],
            json!(0),
            "{over}"
        );
        let reason = over["rejected_reason"].as_str().unwrap_or("");
        for token in [
            "不可直接照填",
            "max_files",
            "begin_write_batch 无 user_quote",
            "declare_write_scope",
            "record_scope_evidence",
        ] {
            assert!(
                reason.contains(token),
                "missing {token:?} in reason: {reason}"
            );
        }
        assert!(
            !reason.contains("拆批"),
            "must not suggest split batch at max_files=0: {reason}"
        );
        let sc_post = fx.scope_json();
        assert_eq!(
            sc_post["budget_used"], sc_pre["budget_used"],
            "budget_used unchanged on reject"
        );
        assert_eq!(sc_post["effective_limits"]["max_files"], json!(0));
        assert_eq!(sc_post["task_id"], sc_pre["task_id"]);
        assert_eq!(sc_post["task_id"].as_str().unwrap(), old_task.as_str());

        let relax = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "paths": ["src/"], "limits": {"max_files": 12}
            }),
        )
        .unwrap();
        assert_eq!(
            relax["ok"],
            json!(false),
            "relaxing limits must reject: {relax}"
        );
        assert!(
            relax["rejected_reason"]
                .as_str()
                .unwrap_or("")
                .contains("limits 只能收紧"),
            "{relax}"
        );

        let sc_before_fake = fx.scope_json();
        let fake_q = "这句所谓的老板批准从未写入任何用户消息纯属编造伪造原话";
        let bad_new = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "paths": ["src/"],
                "new_task_approved_by_user": true, "user_quote": fake_q,
            }),
        )
        .unwrap();
        assert_eq!(
            bad_new["ok"],
            json!(false),
            "forged quote new task must reject: {bad_new}"
        );
        let sc_after_fake = fx.scope_json();
        assert_eq!(
            sc_after_fake["task_id"], sc_before_fake["task_id"],
            "old task_id unchanged"
        );
        assert_eq!(
            sc_after_fake["effective_limits"], sc_before_fake["effective_limits"],
            "effective_limits unchanged after forged quote rejection"
        );
        assert_eq!(sc_after_fake["budget_used"], sc_before_fake["budget_used"]);

        let q = "老板明确批准：同意开新任务恢复每批文件数上限并继续施工";
        fx.seed_user_quote(q);
        let td_new = tool_declare_write_scope(
            &fx.paths,
            &json!({
                "session_id": fx.sid,
                "paths": ["src/"],
                "new_task_approved_by_user": true,
                "user_quote": q,
            }),
        )
        .unwrap();
        assert_eq!(
            td_new["ok"],
            json!(true),
            "real quote new task must succeed: {td_new}"
        );
        let new_task = td_new["task_id"].as_str().unwrap().to_string();
        let new_scope = td_new["scope_id"].as_str().unwrap().to_string();
        assert_ne!(new_task, old_task, "must issue a fresh task_id");
        let sc_new = fx.scope_json();
        let mf_new = sc_new["effective_limits"]["max_files"].as_u64().unwrap();
        assert!(mf_new > 0, "new task max_files restored > 0: {mf_new}");
        assert_eq!(mf_new, 12, "new task max_files equals config default 12");
        assert_eq!(sc_new["budget_used"]["task_total_loc"], json!(0));
        assert_eq!(sc_new["budget_used"]["task_total_files"], json!(0));
        let next_new = sc_new["next_batch_index"].as_u64().unwrap();
        let b_ok = tool_begin_write_batch(
            &fx.paths,
            &json!({
                "session_id": fx.sid, "task_id": new_task, "scope_id": new_scope,
                "batch_index": next_new, "estimated_files": 1, "estimated_loc": 50,
                "paths": ["src/recovered.txt"],
            }),
        )
        .unwrap();
        assert_eq!(
            b_ok["ok"],
            json!(true),
            "begin after new task recovery must pass: {b_ok}"
        );
    }
}
