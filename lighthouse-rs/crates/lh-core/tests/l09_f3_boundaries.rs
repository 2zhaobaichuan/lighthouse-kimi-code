mod l06_support;
mod l07_support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::tools::switch::{SwitchRuntime, tool_request_window_switch_with};
use lh_core::{
    Goal, Handoff, HeadResolution, Paths, State, UpdateOptions, canonical_json_sha256, goal_head,
    last_user_prompt_at_of, load_state, prompt_revision_for, register_session, update_state,
};
use serde_json::{Map, Value, json};

use l06_support::{
    FakeRequest, FakeResponse, FakeServer, L06Fixture, add_registered_session, api_args,
    default_goal_id, mk_session, now_ms, record_switch_call, with_extra,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempRoot {
    root: PathBuf,
}

impl TempRoot {
    fn new(tag: &str) -> Self {
        let n = TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "lh-f3-l09-{tag}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create temp root");
        Self { root }
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn goal_from(v: Value) -> Goal {
    Goal::new(v.as_object().cloned().expect("goal object"))
}

fn handoff_from(v: Value) -> Handoff {
    Handoff::new(v.as_object().cloned().expect("handoff object"))
}

fn user_prompt_submit(paths: &Paths, sid: &str, now: i64) {
    update_state(
        paths,
        &UpdateOptions {
            timeout_ms: Some(5_000),
            required: true,
        },
        |s| {
            let _ = lh_core::register_session(
                s,
                paths,
                sid,
                None,
                "user-prompt-submit",
                "payload",
                now,
            );
        },
    )
    .expect("user_prompt_submit update")
    .expect("user_prompt_submit lock");
}

fn switch_none(
    paths: &Paths,
    home: &l06_support::TempHome,
    sid: &str,
    args: &Value,
) -> lh_core::Result<Value> {
    record_switch_call(home, sid, args);
    let mut rt = SwitchRuntime::production();
    rt.clipboard_disabled = true;
    tool_request_window_switch_with(paths, args, &rt)
}

fn err_msg(res: lh_core::Result<Value>) -> String {
    match res {
        Ok(v) => panic!("expected Err, got Ok {v}"),
        Err(e) => e.message().to_string(),
    }
}

fn run_on_created_case(tag: &str, new_id: &'static str, seed_status: bool) -> Option<Value> {
    let fx = L06Fixture::new(tag);
    fx.enable_api(1);
    let paths_c = fx.paths();
    let paths_outer = fx.paths();
    let cwd_c = fx.project.clone();
    let cwd_get = fx.project.clone();
    let server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            return FakeResponse::ok_data(json!({
                "id": req.path.trim_start_matches("/api/v1/sessions/"),
                "title": "源会话",
                "agent_config": {"model": "test/model"},
                "workspace_id": "ws_good",
                "cwd": cwd_get,
                "status": "idle"
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            update_state(
                &paths_c,
                &UpdateOptions {
                    timeout_ms: Some(10_000),
                    required: true,
                },
                |s| {
                    register_session(
                        s,
                        &paths_c,
                        new_id,
                        Some(&cwd_c),
                        "server",
                        "server",
                        now_ms(),
                    )
                    .expect("register child in side effect");
                    if seed_status && let Some(sess) = s.sessions.get_mut(new_id) {
                        sess.set_extra("activation_status", json!("prompt_seen"));
                    }
                },
            )
            .expect("side effect update_state")
            .expect("side effect lock");
            return FakeResponse::ok_data(json!({"id": new_id, "workspace_id": "ws_good"}));
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    fx.home.add_instance("f3-oc.json", server.port, now_ms());
    let source = "session_f3_oncreated_source";
    mk_session(&fx.home, source, &fx.project, Some(1_000));
    add_registered_session(&fx.home, source, &fx.project);
    let args = api_args(source, "F3 on_created 保 prompt_seen");
    record_switch_call(&fx.home, source, &args);
    let mut rt = SwitchRuntime::production();
    rt.clipboard_disabled = true;
    let res = tool_request_window_switch_with(&paths_outer, &args, &rt);
    let _ = res.unwrap_or_else(|e| panic!("switch failed: {}", e.message()));
    let st = load_state(&paths_outer).unwrap();
    st.sessions
        .get(new_id)
        .and_then(|s| s.get_extra("activation_status"))
        .cloned()
}

#[test]
fn on_created_keeps_prompt_seen_status() {
    let got = run_on_created_case("f3-oncreated", "session_f3_oncreated_child", true);
    assert_eq!(
        got,
        Some(json!("prompt_seen")),
        "on_created must not overwrite prompt_seen status"
    );
}

#[test]
fn on_created_sets_pending_when_status_absent() {
    let got = run_on_created_case("f3-oncreated-none", "session_f3_oncreated_child2", false);
    let s = got.as_ref().and_then(Value::as_str).unwrap_or("");
    assert!(
        ["pending", "delivered"].contains(&s),
        "absent status should become pending/delivered, got {got:?}"
    );
}

#[test]
fn goal_head_current_skips_failed_and_keeps_inflight() {
    let mut st = State::empty();
    st.goals.insert(
        "g".to_string(),
        goal_from(json!({"id": "g", "current_handoff_id": "h_fail"})),
    );
    st.handoffs.push(handoff_from(json!({
        "id": "h_fail", "goal_id": "g", "status": "failed", "from": "s_fail_src", "to": "s_fail_dst"
    })));
    st.handoffs.push(handoff_from(json!({
        "id": "h_live", "goal_id": "g", "status": "delivered", "from": "s_live_src", "to": "s_live_dst"
    })));
    assert_eq!(
        goal_head(&st, "g"),
        HeadResolution::Unique("h_live".to_string()),
        "failed current_handoff_id must not be returned as head"
    );

    let mut only_fail = State::empty();
    only_fail.goals.insert(
        "g".to_string(),
        goal_from(json!({"id": "g", "current_handoff_id": "h_fail"})),
    );
    only_fail.handoffs.push(handoff_from(json!({
        "id": "h_fail", "goal_id": "g", "status": "failed", "from": "s_fail_src", "to": "s_fail_dst"
    })));
    assert_eq!(goal_head(&only_fail, "g"), HeadResolution::None);

    for st_name in ["preparing", "launching", "created", "launched", "delivered"] {
        let mut s = State::empty();
        s.goals.insert(
            "g".to_string(),
            goal_from(json!({"id": "g", "current_handoff_id": "h_cur"})),
        );
        s.handoffs.push(handoff_from(json!({
            "id": "h_cur", "goal_id": "g", "status": st_name, "from": "src_a", "to": "dst_a"
        })));
        assert_eq!(
            goal_head(&s, "g"),
            HeadResolution::Unique("h_cur".to_string()),
            "inflight/current status {st_name} must remain head"
        );
    }
}

#[test]
fn state_version_non_u64_fails_closed_no_overwrite() {
    let tmp = TempRoot::new("verbad");
    let paths = Paths::new(&tmp.root);
    paths.ensure_dirs().unwrap();
    let bak_path = lh_core::with_suffix(&paths.state_file, ".bak");
    std::fs::write(
        &bak_path,
        serde_json::to_vec(&json!({"version": 4, "sessions": {}, "goals": {}, "handoffs": []}))
            .unwrap(),
    )
    .unwrap();

    for bad in [
        json!(1.5),
        json!(-1),
        json!("4"),
        json!(null),
        json!(true),
        json!([4]),
        json!({"v": 4}),
    ] {
        let bytes = serde_json::to_vec(&json!({
            "version": bad, "sessions": {}, "goals": {}, "handoffs": []
        }))
        .unwrap();
        std::fs::write(&paths.state_file, &bytes).unwrap();
        let res = lh_core::load_state(&paths);
        assert!(
            res.is_err(),
            "non-u64 version {bad} must fail closed, got {res:?}"
        );
        let after = std::fs::read(&paths.state_file).unwrap();
        assert_eq!(
            after, bytes,
            "load_state must not overwrite bad-version state.json"
        );
    }
}

#[test]
fn state_version_missing_and_valid_u64_preserved() {
    let tmp = TempRoot::new("verok");
    let paths = Paths::new(&tmp.root);
    paths.ensure_dirs().unwrap();
    std::fs::write(
        &paths.state_file,
        serde_json::to_vec(&json!({"sessions": {}, "goals": {}, "handoffs": []})).unwrap(),
    )
    .unwrap();
    let st = lh_core::load_state(&paths).expect("missing version defaults to 4");
    assert_eq!(st.version, 4);
    for v in [1u64, 3, 4] {
        std::fs::write(
            &paths.state_file,
            serde_json::to_vec(&json!({"version": v, "sessions": {}, "goals": {}, "handoffs": []}))
                .unwrap(),
        )
        .unwrap();
        let st = lh_core::load_state(&paths).expect("valid u64 version loads");
        assert_eq!(st.version, v);
    }
}

#[test]
fn canonical_sha_fixed_vectors_and_key_permutations() {
    let v1 = json!({"b": [3, {"y": 2, "x": 1}], "a": "你好", "c": null});
    assert_eq!(
        canonical_json_sha256(&v1),
        "de432254658efbe1570548562c0563f84a669751dabd4fb6c2c5e899ed79d762"
    );
    let v2 = json!({"z": 0, "a": [true, false, null], "m": {"k2": "line\n\"q\"", "k1": "灯塔"}});
    assert_eq!(
        canonical_json_sha256(&v2),
        "8d49645d70bbbd53270a2d25d4386c594a1627d7d795ada3ab35b36cd79b1efe"
    );
    let v3 = json!({"b": {"d": [{"y": true, "x": "甲"}], "c": 2}, "a": 1});
    assert_eq!(
        canonical_json_sha256(&v3),
        "afd1e3c2c3c80f5ec78bc1db6335be0e041e4ca43e10ca47a078be2cc0e8ddbc"
    );

    let mut m_a = Map::new();
    m_a.insert("b".into(), json!([3, {"x": 1, "y": 2}]));
    m_a.insert("a".into(), json!("你好"));
    m_a.insert("c".into(), Value::Null);
    let mut m_b = Map::new();
    m_b.insert("c".into(), Value::Null);
    m_b.insert("a".into(), json!("你好"));
    m_b.insert("b".into(), json!([3, {"y": 2, "x": 1}]));
    let mut m_c = Map::new();
    m_c.insert("a".into(), json!("你好"));
    m_c.insert("c".into(), Value::Null);
    m_c.insert("b".into(), json!([3, {"y": 2, "x": 1}]));
    for m in [m_a, m_b, m_c] {
        assert_eq!(
            canonical_json_sha256(&Value::Object(m)),
            "de432254658efbe1570548562c0563f84a669751dabd4fb6c2c5e899ed79d762"
        );
    }
    assert_ne!(
        canonical_json_sha256(&json!([1, 2])),
        canonical_json_sha256(&json!([2, 1])),
        "array order must be preserved"
    );
}

#[test]
fn r09_zero_sentinel_and_nonzero_snapshot_boundaries() {
    let fx = L06Fixture::new("f3-r09");
    let paths = fx.paths();
    let t0 = now_ms();

    // Non-zero snapshot: any new user message stales formal switch regardless of text changes.
    let sid = "l09_f3_r09_nonzero";
    mk_session(&fx.home, sid, &fx.project, Some(60_000));
    add_registered_session(&fx.home, sid, &fx.project);
    user_prompt_submit(&paths, sid, t0);
    let dry = with_extra(api_args(sid, "F3 R09 文本甲"), json!({"dry_run": true}));
    switch_none(&paths, &fx.home, sid, &dry).expect("nonzero dry ok");
    user_prompt_submit(&paths, sid, t0 + 10);
    let same_err = err_msg(switch_none(
        &paths,
        &fx.home,
        sid,
        &api_args(sid, "F3 R09 文本甲"),
    ));
    assert!(same_err.contains("prompt revision stale"), "{same_err}");
    let diff_err = err_msg(switch_none(
        &paths,
        &fx.home,
        sid,
        &api_args(sid, "F3 R09 文本乙"),
    ));
    assert!(diff_err.contains("prompt revision stale"), "{diff_err}");

    // Zero sentinel: dry-run before any user prompt, then user prompt advances timestamp;
    // a different formal prompt is a new input and is NOT rejected by the snapshot check.
    let sid_z = "l09_f3_r09_zero_diff";
    mk_session(&fx.home, sid_z, &fx.project, Some(60_000));
    add_registered_session(&fx.home, sid_z, &fx.project);
    assert_eq!(
        last_user_prompt_at_of(load_state(&paths).unwrap().sessions.get(sid_z)),
        0
    );
    switch_none(
        &paths,
        &fx.home,
        sid_z,
        &with_extra(api_args(sid_z, "F3 零哨兵甲"), json!({"dry_run": true})),
    )
    .expect("zero dry ok");
    let dry_rec = load_state(&paths).unwrap().sessions[sid_z]
        .get_extra("dry_run")
        .cloned()
        .expect("dry_run record");
    assert_eq!(dry_rec.get("last_user_prompt_at"), Some(&json!(0)));
    user_prompt_submit(&paths, sid_z, t0 + 20);
    let res_z = switch_none(&paths, &fx.home, sid_z, &api_args(sid_z, "F3 零哨兵乙"));
    match res_z {
        Ok(_) => {}
        Err(e) => {
            let m = e.message();
            assert!(
                !m.contains("prompt revision stale"),
                "0 sentinel must not stale: {m}"
            );
            panic!("unexpected non-stale failure: {m}");
        }
    }

    // Zero sentinel with no subsequent message and same formal text also passes.
    let consume_z = PathBuf::from(&fx.project).join(lh_core::HANDOFF_FILENAME);
    if consume_z.exists() {
        std::fs::remove_file(&consume_z).unwrap();
    }
    let sid_z2 = "l09_f3_r09_zero_same";
    mk_session(&fx.home, sid_z2, &fx.project, Some(60_000));
    add_registered_session(&fx.home, sid_z2, &fx.project);
    switch_none(
        &paths,
        &fx.home,
        sid_z2,
        &with_extra(api_args(sid_z2, "F3 零哨兵同文"), json!({"dry_run": true})),
    )
    .expect("zero dry2 ok");
    switch_none(&paths, &fx.home, sid_z2, &api_args(sid_z2, "F3 零哨兵同文"))
        .expect("zero sentinel same text formal ok");
}

#[test]
fn expected_current_handoff_id_revival_boundaries() {
    let fx = L06Fixture::new("f3-r06");
    let paths = fx.paths();
    let sid = "l09_f3_expected_src";
    mk_session(&fx.home, sid, &fx.project, Some(60_000));
    add_registered_session(&fx.home, sid, &fx.project);
    let goal_id = default_goal_id(sid);

    // Non-revived formal switch without expected_current_handoff_id is allowed.
    let out1 = switch_none(&paths, &fx.home, sid, &api_args(sid, "F3 第一代")).expect("H1 ok");
    assert_eq!(out1["ok"], json!(true));
    let st1 = load_state(&paths).unwrap();
    let h1_id = st1.goals[&goal_id]
        .get("current_handoff_id")
        .and_then(Value::as_str)
        .expect("head id")
        .to_string();

    // Revive same session and goal via user-prompt-submit.
    std::fs::remove_file(PathBuf::from(&fx.project).join(lh_core::HANDOFF_FILENAME)).unwrap();
    user_prompt_submit(&paths, sid, now_ms());
    assert_eq!(
        load_state(&paths).unwrap().sessions[sid].status,
        lh_core::SessionStatus::Active
    );

    // Revived without expected -> rejected.
    let msg_missing = err_msg(switch_none(
        &paths,
        &fx.home,
        sid,
        &api_args(sid, "F3 第二代"),
    ));
    assert!(
        msg_missing.contains("expected_current_handoff_id"),
        "{msg_missing}"
    );

    // Revived with wrong expected -> rejected.
    let wrong = with_extra(
        api_args(sid, "F3 第二代"),
        json!({"expected_current_handoff_id": "h_wrong"}),
    );
    let msg_wrong = err_msg(switch_none(&paths, &fx.home, sid, &wrong));
    assert!(
        msg_wrong.contains("expected_current_handoff_id") && msg_wrong.contains("不符"),
        "{msg_wrong}"
    );

    // Revived with correct expected -> accepted with generation 2.
    let good = with_extra(
        api_args(sid, "F3 第二代"),
        json!({"expected_current_handoff_id": h1_id}),
    );
    switch_none(&paths, &fx.home, sid, &good).expect("H2 ok with correct expected");
    let st2 = load_state(&paths).unwrap();
    assert!(
        st2.handoffs
            .iter()
            .any(|h| { h.get_str("from") == Some(sid) && h.get("generation") == Some(&json!(2)) }),
        "expected generation 2 handoff"
    );
}

#[test]
fn dry_run_snapshot_consistency_stress() {
    let fx = L06Fixture::new("f3-dry-stress");
    let paths = fx.paths();
    let sid = "l09_f3_dry_stress_src";
    mk_session(&fx.home, sid, &fx.project, Some(60_000));
    add_registered_session(&fx.home, sid, &fx.project);
    let t0 = now_ms();
    user_prompt_submit(&paths, sid, t0);
    let prompt_text = "F3 dry-run 并发一致性守护文本";

    let committed: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(vec![t0]));
    let committed_w = Arc::clone(&committed);
    let paths_w = paths.clone();
    let writer = std::thread::spawn(move || {
        for i in 1..=150i64 {
            let val = t0 + i;
            let c = Arc::clone(&committed_w);
            update_state(
                &paths_w,
                &UpdateOptions {
                    timeout_ms: Some(10_000),
                    required: true,
                },
                move |s| {
                    if let Some(sess) = s.sessions.get_mut(sid) {
                        sess.set_extra("last_user_prompt_at", Value::from(val));
                    }
                    c.lock().unwrap().push(val);
                },
            )
            .expect("writer update")
            .expect("writer lock");
        }
    });

    for _ in 0..40 {
        let args = with_extra(api_args(sid, prompt_text), json!({"dry_run": true}));
        let out = switch_none(&paths, &fx.home, sid, &args).expect("dry-run stress ok");
        let rev = out["prompt_revision"]
            .as_str()
            .expect("prompt_revision str");
        let log_vals = committed.lock().unwrap();
        let matched = log_vals
            .iter()
            .any(|v| *v >= t0 && prompt_revision_for(prompt_text, *v, sid) == rev);
        assert!(
            matched,
            "dry-run prompt_revision {rev} must match a committed last_user_prompt_at snapshot"
        );
    }
    writer.join().expect("writer join");

    for _ in 0..10 {
        let args = with_extra(api_args(sid, prompt_text), json!({"dry_run": true}));
        let out = switch_none(&paths, &fx.home, sid, &args).expect("post-writer dry ok");
        let rev = out["prompt_revision"].as_str().unwrap_or("");
        let log_vals = committed.lock().unwrap();
        assert!(
            log_vals
                .iter()
                .any(|v| prompt_revision_for(prompt_text, *v, sid) == rev)
        );
    }
    assert!(
        !paths.lock_file.exists(),
        "lock released after dry-run stress"
    );
}
