use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::subagents::LifecycleState;
use lh_core::{
    Paths, UpdateOptions, list_agent_wires, load_state, load_state_with_now, read_agent_lifecycle,
    register_session, update_state,
};
use lh_hook::l15_guard::{l15_subagent_counts, run_l15_with_transport};
use lh_hook::l15_http::{L15Transport, TransportResult};
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempHomeGuard {
    root: PathBuf,
}

impl TempHomeGuard {
    fn new(tag: &str) -> Self {
        let n = TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "lh-l15-recheck-{tag}-{}-{nanos}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("lighthouse")).expect("create lighthouse dir");
        fs::create_dir_all(root.join("sessions").join("wd_l15r")).expect("create sessions dir");
        Self { root }
    }
}

impl Drop for TempHomeGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct SpyInner {
    get_count: AtomicUsize,
    post_count: AtomicUsize,
    get_res: TransportResult,
    post_res: TransportResult,
    on_first_get: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

struct SpyTransport {
    inner: Arc<SpyInner>,
}

impl SpyTransport {
    fn new(get_res: TransportResult, on_first_get: Option<Box<dyn FnOnce() + Send>>) -> Self {
        Self {
            inner: Arc::new(SpyInner {
                get_count: AtomicUsize::new(0),
                post_count: AtomicUsize::new(0),
                get_res,
                post_res: TransportResult::Ok {
                    status: 200,
                    json: Some(json!({"code": 0})),
                },
                on_first_get: Mutex::new(on_first_get),
            }),
        }
    }

    fn get_count(&self) -> usize {
        self.inner.get_count.load(Ordering::SeqCst)
    }

    fn post_count(&self) -> usize {
        self.inner.post_count.load(Ordering::SeqCst)
    }
}

impl L15Transport for SpyTransport {
    fn get(&self, _api_path: &str, _timeout_ms: u64) -> TransportResult {
        self.inner.get_count.fetch_add(1, Ordering::SeqCst);
        let cb = self.inner.on_first_get.lock().unwrap().take();
        if let Some(cb) = cb {
            cb();
        }
        self.inner.get_res.clone()
    }

    fn post_json(&self, _api_path: &str, _body: &Value, _timeout_ms: u64) -> TransportResult {
        self.inner.post_count.fetch_add(1, Ordering::SeqCst);
        self.inner.post_res.clone()
    }
}

fn active_turn_get() -> TransportResult {
    TransportResult::Ok {
        status: 200,
        json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
    }
}

fn write_json(path: &Path, v: &Value) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, serde_json::to_string_pretty(v).unwrap()).unwrap();
}

struct L15Seed {
    _guard: TempHomeGuard,
    paths: Paths,
    sdir: PathBuf,
    now_f: i64,
}

fn seed_session(tag: &str) -> L15Seed {
    let guard = TempHomeGuard::new(tag);
    let root = guard.root.clone();
    let now_f = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let sid = "session_l15_recheck";
    let cwd_dir = root.join("proj");
    fs::create_dir_all(&cwd_dir).unwrap();
    let cwd_str = cwd_dir.to_string_lossy().replace('\\', "/");
    let sdir = root.join("sessions").join("wd_l15r").join(sid);
    fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
    write_json(
        &sdir.join("state.json"),
        &json!({"id": sid, "cwd": cwd_str, "createdAt": now_f, "updatedAt": now_f}),
    );
    let wire = format!(
        "{}\n{}\n",
        json!({"type": "llm.request", "modelAlias": "test/model", "time": now_f - 1100}),
        json!({"type": "token_counting.measured", "tokens": 820_000, "time": now_f - 1000})
    );
    fs::write(sdir.join("agents").join("main").join("wire.jsonl"), wire).unwrap();
    write_json(
        &root.join("lighthouse").join("config.json"),
        &json!({"model_limit": 1_000_000, "governance_enabled": false}),
    );
    let paths = Paths::new(&root);
    paths.ensure_dirs().unwrap();
    update_state(&paths, &UpdateOptions::default(), |s| {
        register_session(
            s,
            &paths,
            sid,
            Some(&cwd_str),
            "session-start",
            "disk",
            now_f,
        )
        .unwrap();
    })
    .unwrap()
    .unwrap();
    update_state(&paths, &UpdateOptions::default(), |s| {
        if let Some(sess) = s.sessions.get_mut(sid) {
            sess.set_extra("l15_last_steer_at", Value::from(777i64));
            sess.set_extra("l15_last_steer_band", Value::from(-1i64));
        }
    })
    .unwrap()
    .unwrap();
    L15Seed {
        _guard: guard,
        paths,
        sdir,
        now_f,
    }
}

fn read_extra_i64(paths: &Paths, sid: &str, key: &str) -> Option<i64> {
    load_state(paths)
        .unwrap()
        .sessions
        .get(sid)?
        .get_extra(key)?
        .as_i64()
}

#[test]
fn l15_recheck_blocks_post_when_subagent_starts_during_get() {
    let seed = seed_session("block");
    let sid = "session_l15_recheck";
    let sdir_cb = seed.sdir.clone();
    let now_cb = seed.now_f;
    let cb = Box::new(move || {
        let adir = sdir_cb.join("agents").join("agent-late-sub");
        fs::create_dir_all(&adir).unwrap();
        fs::write(
            adir.join("wire.jsonl"),
            format!(
                "{}\n",
                json!({"type": "agent.turn.started", "time": now_cb})
            ),
        )
        .unwrap();
    });
    let spy = SpyTransport::new(active_turn_get(), Some(cb));
    let cfg = lh_core::load_config(&seed.paths).unwrap();
    let sess0 = load_state_with_now(&seed.paths, seed.now_f)
        .unwrap()
        .sessions
        .get(sid)
        .cloned();
    run_l15_with_transport(
        &seed.paths,
        sid,
        sess0.as_ref(),
        &cfg,
        true,
        seed.now_f,
        Some(&spy),
    );

    assert_eq!(spy.get_count(), 1, "应先完成一次 precheck GET");
    assert_eq!(
        spy.post_count(),
        0,
        "GET 后复查发现新活跃子代理时不得发 POST"
    );

    let wires = list_agent_wires(&seed.paths, sid);
    let late = wires
        .iter()
        .find(|w| w.agent_id == "agent-late-sub")
        .expect("late sub wire");
    let lc = read_agent_lifecycle(late);
    assert_ne!(
        lc.state,
        LifecycleState::Ended,
        "late subagent must be non-Ended"
    );
    let st = load_state(&seed.paths).unwrap();
    let counts = l15_subagent_counts(&seed.paths, sid, st.sessions.get(sid), seed.now_f);
    assert!(
        counts.1 > 0,
        "active_ttl_wire_count must include late subagent, got {counts:?}"
    );

    assert_eq!(
        read_extra_i64(&seed.paths, sid, "l15_last_steer_at"),
        Some(777)
    );
    assert_eq!(
        read_extra_i64(&seed.paths, sid, "l15_last_steer_band"),
        Some(-1)
    );
}

#[test]
fn l15_recheck_allows_post_when_still_no_subagent() {
    let seed = seed_session("allow");
    let sid = "session_l15_recheck";
    let spy = SpyTransport::new(active_turn_get(), None);
    let cfg = lh_core::load_config(&seed.paths).unwrap();
    let sess0 = load_state_with_now(&seed.paths, seed.now_f)
        .unwrap()
        .sessions
        .get(sid)
        .cloned();
    run_l15_with_transport(
        &seed.paths,
        sid,
        sess0.as_ref(),
        &cfg,
        true,
        seed.now_f,
        Some(&spy),
    );
    assert_eq!(spy.get_count(), 1);
    assert_eq!(spy.post_count(), 1, "no subagent must still POST once");
    assert_eq!(
        read_extra_i64(&seed.paths, sid, "l15_last_steer_at"),
        Some(seed.now_f)
    );
}

#[test]
fn l15_recheck_not_reached_when_precheck_fails() {
    let seed = seed_session("pfail");
    let sid = "session_l15_recheck";
    let idle_get = TransportResult::Ok {
        status: 200,
        json: Some(json!({"code": 0, "data": {"activity": "idle"}})),
    };
    let spy = SpyTransport::new(idle_get, None);
    let cfg = lh_core::load_config(&seed.paths).unwrap();
    let sess0 = load_state_with_now(&seed.paths, seed.now_f)
        .unwrap()
        .sessions
        .get(sid)
        .cloned();
    run_l15_with_transport(
        &seed.paths,
        sid,
        sess0.as_ref(),
        &cfg,
        true,
        seed.now_f,
        Some(&spy),
    );
    assert_eq!(spy.get_count(), 1);
    assert_eq!(spy.post_count(), 0);
    assert_eq!(
        read_extra_i64(&seed.paths, sid, "l15_last_steer_at"),
        Some(777)
    );
}
