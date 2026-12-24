//! F2 cross-window isolation: `running_subagents` open-turn incremental check (B0-5).

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use lh_core::Paths;
use lh_core::running_subagents;
use serde_json::json;

const BASE: i64 = 1_780_000_000_000;

fn set_mtime(path: &Path, ms: i64) {
    let f = OpenOptions::new().write(true).open(path).unwrap();
    let t = UNIX_EPOCH + Duration::from_millis(ms as u64);
    f.set_times(fs::FileTimes::new().set_modified(t)).unwrap();
}

fn write_wire(root: &Path, agent: &str, lines: &[serde_json::Value], mtime_ms: i64) -> PathBuf {
    let p = root.join("agents").join(agent).join("wire.jsonl");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut text = String::new();
    for l in lines {
        text.push_str(&l.to_string());
        text.push('\n');
    }
    fs::write(&p, text).unwrap();
    set_mtime(&p, mtime_ms);
    p
}

fn session_root(home: &Path, sid: &str) -> PathBuf {
    let r = home.join("sessions").join("wd_test").join(sid);
    fs::create_dir_all(r.join("agents").join("main")).unwrap();
    r
}

fn has_wire_marker(markers: &[lh_core::subagents::Marker], agent_id: &str) -> bool {
    markers
        .iter()
        .any(|m| m.agent_id == agent_id && m.source == "wire")
}

#[test]
fn open_second_turn_prompt_is_running_even_after_prior_terminal() {
    let home = std::env::temp_dir().join(format!("lh-f2-pi-a-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let sid = "session_pi_a";
    let root = session_root(&home, sid);
    write_wire(&root, "main", &[], BASE);
    write_wire(
        &root,
        "agent-9",
        &[
            json!({"type":"turn.prompt","agentId":"agent-9","time":BASE-5000}),
            json!({"type":"turn.ended","agentId":"agent-9","reason":"completed","time":BASE-3000}),
            json!({"type":"prompt.completed","agentId":"agent-9","reason":"completed","time":BASE-2900}),
            json!({"type":"turn.prompt","agentId":"agent-9","time":BASE-200}),
        ],
        BASE,
    );
    write_wire(
        &root,
        "agent-8",
        &[
            json!({"type":"turn.prompt","agentId":"agent-8","time":BASE-6000}),
            json!({"type":"turn.ended","agentId":"agent-8","reason":"completed","time":BASE-4000}),
            json!({"type":"prompt.completed","agentId":"agent-8","reason":"completed","time":BASE-3900}),
        ],
        BASE,
    );
    let paths = Paths::new(&home);
    let markers = running_subagents(&paths, sid, None, BASE + 100);
    assert!(
        has_wire_marker(&markers, "agent-9"),
        "second open turn.prompt after terminal must count as running; markers={markers:?}"
    );
    assert!(
        !has_wire_marker(&markers, "agent-8"),
        "closed agent-8 must not be running; markers={markers:?}"
    );
    assert!(!markers.iter().any(|m| m.agent_id == "main"));
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn single_open_prompt_running_closed_not_running_and_main_never_listed() {
    let home = std::env::temp_dir().join(format!("lh-f2-pi-b-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let sid = "session_pi_b";
    let root = session_root(&home, sid);
    write_wire(
        &root,
        "main",
        &[json!({"type":"turn.prompt","agentId":"main","time":BASE-100})],
        BASE,
    );
    write_wire(
        &root,
        "agent-10",
        &[json!({"type":"turn.prompt","agentId":"agent-10","time":BASE-1000})],
        BASE,
    );
    write_wire(
        &root,
        "agent-11",
        &[
            json!({"type":"turn.prompt","agentId":"agent-11","time":BASE-2000}),
            json!({"type":"turn.ended","agentId":"agent-11","reason":"completed","time":BASE-1000}),
            json!({"type":"prompt.completed","agentId":"agent-11","reason":"completed","time":BASE-900}),
        ],
        BASE,
    );
    let paths = Paths::new(&home);
    let markers = running_subagents(&paths, sid, None, BASE + 100);
    assert!(
        has_wire_marker(&markers, "agent-10"),
        "agent-10 open: {markers:?}"
    );
    assert!(
        !has_wire_marker(&markers, "agent-11"),
        "agent-11 closed: {markers:?}"
    );
    assert!(
        !markers.iter().any(|m| m.agent_id == "main"),
        "main must never be listed: {markers:?}"
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn mtime_window_still_excludes_stale_open_turn_wire() {
    let home = std::env::temp_dir().join(format!("lh-f2-pi-c-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let sid = "session_pi_c";
    let root = session_root(&home, sid);
    write_wire(&root, "main", &[], BASE);
    write_wire(
        &root,
        "agent-12",
        &[
            json!({"type":"turn.prompt","agentId":"agent-12","time":BASE-5000}),
            json!({"type":"turn.ended","agentId":"agent-12","reason":"completed","time":BASE-3000}),
            json!({"type":"turn.prompt","agentId":"agent-12","time":BASE-200}),
        ],
        BASE - 3 * 3600 * 1000,
    );
    let paths = Paths::new(&home);
    let markers = running_subagents(&paths, sid, None, BASE + 100);
    assert!(
        !has_wire_marker(&markers, "agent-12"),
        "3-hour-old wire mtime must stay outside active window: {markers:?}"
    );
    let _ = fs::remove_dir_all(&home);
}
