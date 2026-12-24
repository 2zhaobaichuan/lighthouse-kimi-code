//! L05 lh-core additions: `register_session` (lib.mjs:1322-1403) and the subagent marker
//! write side (lib.mjs:827-849).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::{
    ARCHIVE_FILENAME, Alerts, CURRENT_STALE_MS, Handoff, Paths, Session, SessionStatus, State,
    default_goal_archive, join_node_path, record_subagent_start, record_subagent_stop,
    register_session,
};
use serde_json::{Map, Value, json};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "lh-l05-core-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn paths(&self) -> Paths {
        Paths::new(&self.path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn existing_session(extra_pairs: &[(&str, Value)]) -> Session {
    let mut extra = Map::new();
    for (k, v) in extra_pairs {
        extra.insert((*k).to_string(), v.clone());
    }
    Session {
        status: SessionStatus::Active,
        alerts: Alerts::default(),
        measure: None,
        subagents: Map::new(),
        extra,
    }
}

fn handoff(pairs: &[(&str, Value)]) -> Handoff {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert((*k).to_string(), v.clone());
    }
    Handoff::new(map)
}

#[test]
fn new_session_defaults_include_null_extras() {
    let dir = TempDir::new("defaults");
    let paths = dir.paths();
    let mut state = State::empty();
    register_session(
        &mut state,
        &paths,
        "sid",
        None,
        "session-start",
        "payload",
        1000,
    )
    .expect("register");
    let sess = state.sessions.get("sid").expect("session");
    assert_eq!(sess.status, SessionStatus::Active);
    assert_eq!(sess.alerts.get_bool("soft"), Some(false));
    assert_eq!(sess.alerts.fields.len(), 13);
    assert_eq!(sess.measure, None);
    assert!(sess.subagents.is_empty());
    for key in [
        "cwd",
        "cwd_source",
        "cwd_hint",
        "skip_reason",
        "ended_at",
        "goal_title",
        "goal_objective",
        "goal_archive",
    ] {
        assert_eq!(sess.get_extra(key), Some(&Value::Null), "extra {key}");
    }
    assert_eq!(sess.get_extra("first_seen"), Some(&json!(1000)));
    assert_eq!(sess.get_extra("last_seen"), Some(&json!(1000)));
    assert_eq!(sess.get_extra("id_announced"), Some(&json!(false)));
    assert_eq!(sess.get_extra("skip_until"), Some(&json!(0)));
    assert_eq!(sess.get_extra("subagent_last_seen"), Some(&json!(0)));
    assert_eq!(sess.get_extra("goal_id"), Some(&json!("goal_sid")));
    assert_eq!(state.current.as_deref(), Some("sid"));

    let mut untouched = State::empty();
    register_session(
        &mut untouched,
        &paths,
        "",
        None,
        "session-start",
        "payload",
        1000,
    )
    .expect("empty id");
    assert!(untouched.sessions.is_empty());
    assert_eq!(untouched.current, None);
}

#[test]
fn cwd_trust_rules_and_hint() {
    let dir = TempDir::new("cwd");
    let paths = dir.paths();
    let mut state = State::empty();
    register_session(
        &mut state,
        &paths,
        "sid",
        Some("C:\\Events\\Install Dir"),
        "user-prompt-submit",
        "payload",
        10,
    )
    .expect("register");
    let sess = state.sessions.get("sid").unwrap();
    assert_eq!(sess.get_extra("cwd"), Some(&Value::Null));
    assert_eq!(sess.get_extra("cwd_source"), Some(&Value::Null));
    assert_eq!(
        sess.get_extra("cwd_hint"),
        Some(&json!("C:\\Events\\Install Dir"))
    );

    // payload cwd never overwrites an existing hint; disk cwd still sets cwd.
    register_session(
        &mut state,
        &paths,
        "sid",
        Some("C:\\Other"),
        "heartbeat",
        "payload",
        11,
    )
    .expect("register 2");
    let sess = state.sessions.get("sid").unwrap();
    assert_eq!(
        sess.get_extra("cwd_hint"),
        Some(&json!("C:\\Events\\Install Dir"))
    );
    register_session(
        &mut state,
        &paths,
        "sid",
        Some("C:\\Project"),
        "heartbeat",
        "disk",
        12,
    )
    .expect("register 3");
    let sess = state.sessions.get("sid").unwrap();
    assert_eq!(sess.get_extra("cwd"), Some(&json!("C:\\Project")));
    assert_eq!(sess.get_extra("cwd_source"), Some(&json!("disk")));
    assert_eq!(sess.get_extra("last_seen"), Some(&json!(12)));

    let mut server_state = State::empty();
    register_session(
        &mut server_state,
        &paths,
        "sid2",
        Some("/srv/project"),
        "session-start",
        "server",
        20,
    )
    .expect("server register");
    let s2 = server_state.sessions.get("sid2").unwrap();
    assert_eq!(s2.get_extra("cwd"), Some(&json!("/srv/project")));
    assert_eq!(s2.get_extra("cwd_source"), Some(&json!("server")));

    // empty cwd string is falsy and leaves everything untouched
    let mut empty_cwd = State::empty();
    register_session(
        &mut empty_cwd,
        &paths,
        "sid3",
        Some(""),
        "session-start",
        "disk",
        30,
    )
    .expect("empty cwd");
    let s3 = empty_cwd.sessions.get("sid3").unwrap();
    assert_eq!(s3.get_extra("cwd"), Some(&Value::Null));
    assert_eq!(s3.get_extra("cwd_hint"), Some(&Value::Null));
}

#[test]
fn revival_only_on_user_prompt_submit() {
    let dir = TempDir::new("revive");
    let paths = dir.paths();
    for (status, channel, expect_revived) in [
        (SessionStatus::Ended, "user-prompt-submit", true),
        (SessionStatus::HandedOff, "user-prompt-submit", true),
        (SessionStatus::Ended, "heartbeat", false),
        (SessionStatus::HandedOff, "session-start", false),
        (SessionStatus::Active, "user-prompt-submit", false),
    ] {
        let mut state = State::empty();
        let mut sess = existing_session(&[]);
        sess.status = status;
        sess.alerts.set("soft", true);
        sess.set_extra("id_announced", true);
        sess.set_extra("skip_until", json!(9999999999999i64));
        sess.set_extra("skip_reason", json!("busy"));
        sess.set_extra("ended_at", json!(1234));
        state.sessions.insert("sid".into(), sess);
        register_session(&mut state, &paths, "sid", None, channel, "payload", 50)
            .expect("register");
        let after = state.sessions.get("sid").unwrap();
        if expect_revived {
            assert_eq!(after.status, SessionStatus::Active);
            assert_eq!(after.alerts.get_bool("soft"), Some(false));
            assert_eq!(after.get_extra("id_announced"), Some(&json!(false)));
            assert_eq!(after.get_extra("skip_until"), Some(&json!(0)));
            assert_eq!(after.get_extra("skip_reason"), Some(&Value::Null));
            assert_eq!(after.get_extra("ended_at"), Some(&Value::Null));
        } else {
            assert_eq!(after.status, status);
            assert_eq!(after.alerts.get_bool("soft"), Some(true));
            assert_eq!(after.get_extra("id_announced"), Some(&json!(true)));
            assert_eq!(after.get_extra("skip_reason"), Some(&json!("busy")));
            assert_eq!(after.get_extra("ended_at"), Some(&json!(1234)));
        }
    }
}

#[test]
fn linked_handoff_inherits_goal_fields() {
    let dir = TempDir::new("linked");
    let paths = dir.paths();
    let mut state = State::empty();
    state
        .sessions
        .insert("sid".into(), existing_session(&[("last_seen", json!(1))]));
    state.handoffs.push(handoff(&[
        ("to", json!("sid")),
        ("goal_id", json!("goal_linked")),
        ("goal_title", json!("Linked Title")),
        ("goal_objective", json!("Linked Objective")),
        ("goal_archive", json!("C:\\p\\linked-archive.md")),
    ]));
    // Later handoff without truthy goal_id is skipped by find().
    state
        .handoffs
        .push(handoff(&[("to", json!("sid")), ("goal_id", json!(""))]));
    state.handoffs.push(handoff(&[
        ("to", json!("other")),
        ("goal_id", json!("goal_x")),
    ]));
    register_session(&mut state, &paths, "sid", None, "heartbeat", "payload", 77)
        .expect("register");
    let sess = state.sessions.get("sid").unwrap();
    assert_eq!(sess.get_extra("goal_id"), Some(&json!("goal_linked")));
    assert_eq!(sess.get_extra("goal_title"), Some(&json!("Linked Title")));
    assert_eq!(
        sess.get_extra("goal_objective"),
        Some(&json!("Linked Objective"))
    );
    assert_eq!(
        sess.get_extra("goal_archive"),
        Some(&json!("C:\\p\\linked-archive.md"))
    );
    assert!(state.goals.is_empty(), "no cwd -> no upsertGoal");

    // Session-owned goal fields win over the linked handoff.
    let mut owned = State::empty();
    owned.sessions.insert(
        "sid2".into(),
        existing_session(&[
            ("goal_id", json!("goal_own")),
            ("goal_title", json!("Own")),
            ("goal_archive", json!("C:\\own.md")),
        ]),
    );
    owned.handoffs.push(handoff(&[
        ("to", json!("sid2")),
        ("goal_id", json!("goal_linked")),
        ("goal_title", json!("Linked")),
        ("goal_archive", json!("C:\\linked.md")),
    ]));
    register_session(&mut owned, &paths, "sid2", None, "heartbeat", "payload", 88)
        .expect("register owned");
    let s2 = owned.sessions.get("sid2").unwrap();
    assert_eq!(s2.get_extra("goal_id"), Some(&json!("goal_own")));
    assert_eq!(s2.get_extra("goal_title"), Some(&json!("Own")));
    assert_eq!(s2.get_extra("goal_archive"), Some(&json!("C:\\own.md")));
    assert_eq!(s2.get_extra("goal_objective"), Some(&Value::Null));
}

#[test]
fn legacy_archive_binding_for_existing_session() {
    let dir = TempDir::new("legacy");
    let paths = dir.paths();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).expect("project");
    let archive = join_node_path(&project, &[ARCHIVE_FILENAME]);
    std::fs::write(&archive, "# archive\n").expect("archive file");
    let project_s = project.to_string_lossy().to_string();

    let mut state = State::empty();
    state.sessions.insert(
        "sid".into(),
        existing_session(&[
            ("cwd", json!(project_s)),
            ("cwd_source", json!("disk")),
            ("last_seen", json!(1)),
        ]),
    );
    register_session(&mut state, &paths, "sid", None, "heartbeat", "payload", 500)
        .expect("register");
    let sess = state.sessions.get("sid").unwrap();
    let expected_archive = archive.to_string_lossy().to_string();
    assert_eq!(
        sess.get_extra("goal_archive"),
        Some(&json!(expected_archive))
    );
    let goal = state.goals.get("goal_sid").expect("goal");
    assert_eq!(goal.get("archive_path"), Some(&json!(expected_archive)));
    assert_eq!(goal.get("project_root"), Some(&json!(project_s)));

    // A brand-new session does not treat the root archive as legacy: it gets its own archive.
    let mut fresh = State::empty();
    register_session(
        &mut fresh,
        &paths,
        "sid_new",
        Some(&project_s),
        "heartbeat",
        "disk",
        600,
    )
    .expect("register fresh");
    let expected_default = default_goal_archive(&project_s, "goal_sid_new")
        .expect("default archive")
        .to_string_lossy()
        .to_string();
    assert_eq!(
        fresh
            .sessions
            .get("sid_new")
            .unwrap()
            .get_extra("goal_archive"),
        Some(&json!(expected_default))
    );
}

#[test]
fn nested_root_migration_replaces_archive() {
    let dir = TempDir::new("nested");
    let paths = dir.paths();
    let parent = dir.path().join("parent");
    let child = parent.join("child");
    std::fs::create_dir_all(child.join(".lighthouse")).expect("child meta");
    std::fs::write(child.join(".lighthouse").join("enabled"), "").expect("enabled");
    let parent_s = parent.to_string_lossy().to_string();
    let child_s = child.to_string_lossy().to_string();

    let mut state = State::empty();
    state.goals.insert(
        "goal_sid".into(),
        lh_core::Goal::new(
            json!({"id": "goal_sid", "project_root": parent_s, "archive_path": "C:\\old.md"})
                .as_object()
                .unwrap()
                .clone(),
        ),
    );
    state.sessions.insert(
        "sid".into(),
        existing_session(&[
            ("cwd", json!(child_s)),
            ("cwd_source", json!("disk")),
            ("goal_archive", json!("C:\\old.md")),
            ("last_seen", json!(1)),
        ]),
    );
    register_session(&mut state, &paths, "sid", None, "heartbeat", "payload", 700)
        .expect("register");
    let expected = default_goal_archive(&child_s, "goal_sid")
        .expect("default")
        .to_string_lossy()
        .to_string();
    let sess = state.sessions.get("sid").unwrap();
    assert_eq!(sess.get_extra("goal_archive"), Some(&json!(expected)));
    let goal = state.goals.get("goal_sid").unwrap();
    assert_eq!(goal.get("project_root"), Some(&json!(child_s)));
    assert_eq!(goal.get("archive_path"), Some(&json!(expected)));
}

#[test]
fn upsert_error_returns_err_and_keeps_side_effects() {
    let dir = TempDir::new("upserterr");
    let paths = dir.paths();
    let other = dir.path().join("other");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let project_s = project.to_string_lossy().to_string();
    let other_s = other.to_string_lossy().to_string();

    let mut state = State::empty();
    state.goals.insert(
        "goal_sid".into(),
        lh_core::Goal::new(
            json!({"id": "goal_sid", "project_root": other_s})
                .as_object()
                .unwrap()
                .clone(),
        ),
    );
    let err = register_session(
        &mut state,
        &paths,
        "sid",
        Some(&project_s),
        "user-prompt-submit",
        "disk",
        900,
    )
    .expect_err("cross-project conflict");
    assert_eq!(
        err.message(),
        format!("目标 goal_sid 已属于另一个项目目录（{other_s}），拒绝跨项目串接。")
    );
    let sess = state.sessions.get("sid").expect("session side effect kept");
    assert_eq!(sess.get_extra("cwd"), Some(&json!(project_s)));
    assert_eq!(sess.get_extra("cwd_source"), Some(&json!("disk")));
    assert_eq!(sess.get_extra("last_seen"), Some(&json!(900)));
    assert_eq!(sess.get_extra("goal_id"), None);
    assert_eq!(
        state.goals.get("goal_sid").unwrap().get("project_root"),
        Some(&json!(other_s))
    );
    assert_eq!(
        state.current, None,
        "takeover not reached after upsert error"
    );
}

#[test]
fn current_takeover_rules() {
    let dir = TempDir::new("current");
    let paths = dir.paths();
    let now = 1_000_000i64;

    let make_state = |current_status: SessionStatus, cur_last_seen: i64| {
        let mut state = State::empty();
        let mut cur = existing_session(&[("last_seen", json!(cur_last_seen))]);
        cur.status = current_status;
        state.sessions.insert("cur".into(), cur);
        state.current = Some("cur".into());
        state
    };

    // fresh active current + non-user-prompt non-passive channel -> keep
    let mut s = make_state(SessionStatus::Active, now - 1000);
    register_session(&mut s, &paths, "sid", None, "session-start", "payload", now).unwrap();
    assert_eq!(s.current.as_deref(), Some("cur"));
    // user-prompt-submit steals regardless
    register_session(
        &mut s,
        &paths,
        "sid",
        None,
        "user-prompt-submit",
        "payload",
        now,
    )
    .unwrap();
    assert_eq!(s.current.as_deref(), Some("sid"));

    // passive channels never steal, even when current is gone/stale
    for ch in ["heartbeat", "subagent-start", "subagent-stop"] {
        let mut s = make_state(SessionStatus::Active, now - 1000);
        s.sessions.get_mut("cur").unwrap().status = SessionStatus::Ended;
        register_session(&mut s, &paths, "sid", None, ch, "payload", now).unwrap();
        assert_eq!(s.current.as_deref(), Some("cur"), "passive {ch}");
    }
    // stale current (> CURRENT_STALE_MS) is taken over by session-start
    let mut s = make_state(SessionStatus::Active, now - CURRENT_STALE_MS as i64 - 1);
    register_session(&mut s, &paths, "sid", None, "session-start", "payload", now).unwrap();
    assert_eq!(s.current.as_deref(), Some("sid"));
    // exactly CURRENT_STALE_MS is not > threshold -> keep
    let mut s = make_state(SessionStatus::Active, now - CURRENT_STALE_MS as i64);
    register_session(&mut s, &paths, "sid", None, "session-start", "payload", now).unwrap();
    assert_eq!(s.current.as_deref(), Some("cur"));
    // ended current is gone
    let mut s = make_state(SessionStatus::Ended, now - 10);
    register_session(&mut s, &paths, "sid", None, "session-start", "payload", now).unwrap();
    assert_eq!(s.current.as_deref(), Some("sid"));
    // missing current session (dangling) is gone
    let mut s = State::empty();
    s.current = Some("ghost".into());
    register_session(&mut s, &paths, "sid", None, "heartbeat", "payload", now).unwrap();
    assert_eq!(
        s.current.as_deref(),
        Some("ghost"),
        "passive heartbeat does not steal even if ghost"
    );
    register_session(&mut s, &paths, "sid", None, "post-tool-use", "payload", now).unwrap();
    assert_eq!(s.current.as_deref(), Some("sid"));
}

#[test]
fn record_subagent_start_stop_semantics() {
    let mut state = State::empty();
    let mut sess = existing_session(&[]);
    sess.set_extra("subagent_last_seen", json!(5));
    state.sessions.insert("sid".into(), sess);

    // missing session is a no-op
    record_subagent_start(&mut state, "missing", Some("coder"), 10);
    assert!(!state.sessions.contains_key("missing"));

    // None -> "subagent"
    record_subagent_start(&mut state, "sid", None, 100);
    let marker = state
        .sessions
        .get("sid")
        .unwrap()
        .subagents
        .get("subagent")
        .cloned()
        .expect("subagent marker");
    assert_eq!(marker, json!({"started_at": 100, "count": 1}));
    assert_eq!(
        state
            .sessions
            .get("sid")
            .unwrap()
            .get_extra("subagent_last_seen"),
        Some(&json!(100))
    );

    // truncation to 120 UTF-16 code units
    let long_name = "a".repeat(130);
    record_subagent_start(&mut state, "sid", Some(&long_name), 200);
    let subagents = state.sessions.get("sid").unwrap().subagents.clone();
    assert!(subagents.contains_key(&"a".repeat(120)));
    assert!(!subagents.contains_key(&long_name));

    // increments count and refreshes started_at
    record_subagent_start(&mut state, "sid", Some("coder"), 300);
    record_subagent_start(&mut state, "sid", Some("coder"), 400);
    let coder = state
        .sessions
        .get("sid")
        .unwrap()
        .subagents
        .get("coder")
        .cloned()
        .unwrap();
    assert_eq!(coder, json!({"started_at": 400, "count": 2}));

    // stop 2 -> 1 keeps other fields
    if let Some(Value::Object(map)) = state
        .sessions
        .get_mut("sid")
        .unwrap()
        .subagents
        .get_mut("coder")
    {
        map.insert("note".into(), json!("keep"));
    }
    record_subagent_stop(&mut state, "sid", Some("coder"), 500);
    let coder = state
        .sessions
        .get("sid")
        .unwrap()
        .subagents
        .get("coder")
        .cloned()
        .unwrap();
    assert_eq!(
        coder,
        json!({"started_at": 400, "note": "keep", "count": 1})
    );
    assert_eq!(
        state
            .sessions
            .get("sid")
            .unwrap()
            .get_extra("subagent_last_seen"),
        Some(&json!(500))
    );

    // stop 1 -> removed and last_seen updated
    record_subagent_stop(&mut state, "sid", Some("coder"), 600);
    assert!(
        !state
            .sessions
            .get("sid")
            .unwrap()
            .subagents
            .contains_key("coder")
    );
    assert_eq!(
        state
            .sessions
            .get("sid")
            .unwrap()
            .get_extra("subagent_last_seen"),
        Some(&json!(600))
    );

    // stop missing marker does not touch subagent_last_seen
    record_subagent_stop(&mut state, "sid", Some("nobody"), 700);
    assert_eq!(
        state
            .sessions
            .get("sid")
            .unwrap()
            .get_extra("subagent_last_seen"),
        Some(&json!(600))
    );

    // numeric string count is coerced like JS Number()
    state
        .sessions
        .get_mut("sid")
        .unwrap()
        .subagents
        .insert("strcount".into(), json!({"started_at": 1, "count": "2"}));
    record_subagent_stop(&mut state, "sid", Some("strcount"), 800);
    assert_eq!(
        state.sessions.get("sid").unwrap().subagents.get("strcount"),
        Some(&json!({"started_at": 1, "count": 1}))
    );

    // count <= 0 or non-numeric behaves as 1 -> removed
    state
        .sessions
        .get_mut("sid")
        .unwrap()
        .subagents
        .insert("zero".into(), json!({"started_at": 1, "count": 0}));
    record_subagent_stop(&mut state, "sid", Some("zero"), 900);
    assert!(
        !state
            .sessions
            .get("sid")
            .unwrap()
            .subagents
            .contains_key("zero")
    );

    // non-object / falsey previous values are treated as absent
    // truthy non-object prev: Number(prev.count) is NaN -> treated as 1 -> removed, last_seen updated
    state
        .sessions
        .get_mut("sid")
        .unwrap()
        .subagents
        .insert("weird".into(), json!("not-an-object"));
    record_subagent_stop(&mut state, "sid", Some("weird"), 950);
    assert!(
        !state
            .sessions
            .get("sid")
            .unwrap()
            .subagents
            .contains_key("weird")
    );
    assert_eq!(
        state
            .sessions
            .get("sid")
            .unwrap()
            .get_extra("subagent_last_seen"),
        Some(&json!(950))
    );
    // falsy prev (null) is treated as absent and does not update last_seen
    state
        .sessions
        .get_mut("sid")
        .unwrap()
        .subagents
        .insert("nullprev".into(), Value::Null);
    record_subagent_stop(&mut state, "sid", Some("nullprev"), 955);
    assert_eq!(
        state
            .sessions
            .get("sid")
            .unwrap()
            .get_extra("subagent_last_seen"),
        Some(&json!(950))
    );
    record_subagent_start(&mut state, "sid", Some("weird"), 960);
    assert_eq!(
        state.sessions.get("sid").unwrap().subagents.get("weird"),
        Some(&json!({"started_at": 960, "count": 1}))
    );

    // empty session_id is ignored
    record_subagent_stop(&mut state, "", Some("coder"), 1000);
    record_subagent_start(&mut state, "", Some("coder"), 1000);
    assert!(!state.sessions.contains_key(""));
}
