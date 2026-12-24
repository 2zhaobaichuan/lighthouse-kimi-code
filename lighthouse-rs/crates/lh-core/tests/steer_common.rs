//! F2 `steer_common` pure classification, transport argument passing and state helpers.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::Paths;
use lh_core::api::encode_uri_component;
use lh_core::state::{Session, State, load_state, save_state};
use lh_core::steer_common::*;
use serde_json::{Value, json};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("lh-f2-sc-{}-{stamp}-{tag}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct RecordingTransport {
    get_res: TransportResult,
    post_res: TransportResult,
    gets: Mutex<Vec<(String, u64)>>,
    posts: Mutex<Vec<(String, Value, u64)>>,
}

impl SteerTransport for RecordingTransport {
    fn get(&self, api_path: &str, timeout_ms: u64) -> TransportResult {
        self.gets
            .lock()
            .unwrap()
            .push((api_path.to_string(), timeout_ms));
        self.get_res.clone()
    }

    fn post_json(&self, api_path: &str, body: &Value, timeout_ms: u64) -> TransportResult {
        self.posts
            .lock()
            .unwrap()
            .push((api_path.to_string(), body.clone(), timeout_ms));
        self.post_res.clone()
    }
}

#[test]
fn classify_steer_post_exhaustive_table() {
    let cases = [
        (
            TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 0})),
            },
            SteerPostOutcome::SentOk,
        ),
        (
            TransportResult::Ok {
                status: 200,
                json: Some(json!({})),
            },
            SteerPostOutcome::SentOk,
        ),
        (
            TransportResult::Ok {
                status: 201,
                json: Some(json!({"code": null})),
            },
            SteerPostOutcome::SentOk,
        ),
        (
            // is_steer_success_response requires an object json body.
            TransportResult::Ok {
                status: 204,
                json: None,
            },
            SteerPostOutcome::Failed(204),
        ),
        (
            TransportResult::Ok {
                status: 200,
                json: Some(json!({"code": 500})),
            },
            SteerPostOutcome::Failed(200),
        ),
        (
            TransportResult::Ok {
                status: 500,
                json: Some(json!({"code": 0})),
            },
            SteerPostOutcome::Failed(500),
        ),
        (TransportResult::Timeout, SteerPostOutcome::TimeoutAfterSend),
        (
            TransportResult::Failed("boom".to_string()),
            SteerPostOutcome::Failed(0),
        ),
    ];
    for (input, want) in cases {
        assert_eq!(classify_steer_post(&input), want, "input={input:?}");
    }
}

#[test]
fn classify_turn_activity_get_truth_table() {
    assert!(classify_turn_activity_get(&TransportResult::Ok {
        status: 200,
        json: Some(json!({"data": {"activity": "turn"}})),
    }));
    assert!(classify_turn_activity_get(&TransportResult::Ok {
        status: 204,
        json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
    }));
    for bad in [
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"data": {"activity": "idle"}})),
        },
        TransportResult::Ok {
            status: 500,
            json: Some(json!({"data": {"activity": "turn"}})),
        },
        TransportResult::Ok {
            status: 200,
            json: None,
        },
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 1, "data": {"activity": "turn"}})),
        },
        TransportResult::Timeout,
        TransportResult::Failed("net".to_string()),
    ] {
        assert!(
            !classify_turn_activity_get(&bad),
            "should be false: {bad:?}"
        );
    }
}

#[test]
fn precheck_and_post_pass_exact_path_body_and_timeouts() {
    let sid = "session f2/斜杠";
    let enc = encode_uri_component(sid);
    assert_eq!(session_api_path(sid), format!("/api/v1/sessions/{enc}"));
    assert_eq!(steer_api_path(sid), format!("/api/v1/sessions/{enc}/steer"));
    assert!(!enc.contains(' ') && !enc.contains('/'));

    let tr = RecordingTransport {
        get_res: TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
        },
        post_res: TransportResult::Timeout,
        gets: Mutex::new(Vec::new()),
        posts: Mutex::new(Vec::new()),
    };
    assert!(precheck_turn_activity(&tr, sid, 612));
    assert_eq!(
        tr.gets.lock().unwrap().as_slice(),
        &[(session_api_path(sid), 612)]
    );

    let body = json!({"content": [{"type": "text", "text": "hi"}], "metadata": {"a": 1}, "prompt_id": "p1"});
    let out = post_steer(&tr, sid, &body, 933);
    assert_eq!(out, SteerPostOutcome::TimeoutAfterSend);
    assert_eq!(
        tr.posts.lock().unwrap().as_slice(),
        &[(steer_api_path(sid), body.clone(), 933)]
    );

    let idle_tr = RecordingTransport {
        get_res: TransportResult::Ok {
            status: 200,
            json: Some(json!({"data": {"activity": "idle"}})),
        },
        post_res: TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0})),
        },
        gets: Mutex::new(Vec::new()),
        posts: Mutex::new(Vec::new()),
    };
    assert!(!precheck_turn_activity(&idle_tr, sid, 77));
    assert_eq!(
        post_steer(&idle_tr, sid, &body, 88),
        SteerPostOutcome::SentOk
    );
}

#[test]
fn state_update_and_restore_helpers_on_real_disk_state() {
    let tmp = TempDir::new("state");
    let paths = Paths::new(&tmp.0);
    let mut state = State::empty();
    let mut sess = Session::default();
    sess.set_extra("last_seen", json!(lh_core::time_util::now_ms()));
    sess.set_extra("keep_i", Value::from(41));
    sess.set_extra("keep_s", Value::String("before".to_string()));
    sess.set_extra("gone_i", Value::from(9));
    sess.set_extra("gone_s", Value::String("bye".to_string()));
    state.sessions.insert("sid1".to_string(), sess);
    state.current = Some("sid1".to_string());
    save_state(&paths, &state).unwrap();

    let opts = lh_core::steer_common::STEER_STATE_UPDATE_OPTS;
    assert_eq!(opts.timeout_ms, Some(2000));
    assert!(!opts.required);

    let st1 = apply_session_update(&paths, "sid1", |s| {
        assert_eq!(s.extra.get("keep_i"), Some(&json!(41)));
        s.set_extra("applied", json!("yes"));
        restore_extra_i64(s, "keep_i", Some(42));
        restore_extra_i64(s, "gone_i", None);
        restore_extra_string(s, "keep_s", Some("after".to_string()));
        restore_extra_string(s, "gone_s", None);
        true
    });
    assert_eq!(st1, StateApplyStatus::Applied(true));
    let loaded = load_state(&paths).unwrap();
    let s1 = loaded.sessions.get("sid1").unwrap();
    assert_eq!(s1.get_extra("applied"), Some(&json!("yes")));
    assert_eq!(s1.get_extra("keep_i"), Some(&json!(42)));
    assert_eq!(s1.get_extra("gone_i"), None);
    assert_eq!(s1.get_extra("keep_s"), Some(&json!("after")));
    assert_eq!(s1.get_extra("gone_s"), None);

    let st_false = apply_session_update(&paths, "sid1", |_s| false);
    assert_eq!(st_false, StateApplyStatus::Applied(false));
    let st_missing = apply_session_update(&paths, "sid_absent", |_s| {
        panic!("closure must not run for missing session")
    });
    assert_eq!(st_missing, StateApplyStatus::Applied(false));

    let tx = run_steer_state_tx(&paths, |s: &mut State| {
        if let Some(sess) = s.sessions.get_mut("sid1") {
            sess.set_extra("tx_key", json!(77));
        }
        555usize
    });
    assert_eq!(tx, Some(555));
    assert_eq!(
        load_state(&paths).unwrap().sessions["sid1"].get_extra("tx_key"),
        Some(&json!(77))
    );
}
