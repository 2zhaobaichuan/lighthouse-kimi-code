//! F2 cross-window owner functions, open-turn helper and presence-bound instance pick.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use lh_core::Paths;
use lh_core::api::{find_server_instance_for_session, find_server_instances};
use lh_core::subagents::{
    non_main_prompt_owner, non_main_prompt_owner_from_times, tail_has_open_turn,
};
use serde_json::json;

fn set_mtime(path: &Path, ms: i64) {
    let f = OpenOptions::new().write(true).open(path).unwrap();
    let t = UNIX_EPOCH + Duration::from_millis(ms as u64);
    f.set_times(fs::FileTimes::new().set_modified(t)).unwrap();
}

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

struct TempRoot(PathBuf);

impl TempRoot {
    fn new(tag: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p =
            std::env::temp_dir().join(format!("lh-f2-sso-{tag}-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn non_main_prompt_owner_from_times_grid_and_tiebreak() {
    let now = 1_000_000i64;
    for (t, want) in [
        (now, true),
        (now - 5000, true),
        (now - 5001, false),
        (now + 5000, true),
        (now + 5001, false),
    ] {
        let got = non_main_prompt_owner_from_times(None, &[("agent-1".to_string(), t)], now);
        assert_eq!(got.is_some(), want, "t offset {} must be {}", t - now, want);
    }
    assert_eq!(
        non_main_prompt_owner_from_times(
            None,
            &[
                ("main".to_string(), now),
                (String::new(), now),
                ("agent-x".to_string(), now - 9000),
            ],
            now,
        ),
        None
    );
    assert_eq!(
        non_main_prompt_owner_from_times(
            None,
            &[
                ("agent-a".to_string(), now - 10),
                ("agent-b".to_string(), now - 20)
            ],
            now,
        ),
        Some("agent-a".to_string()),
        "max t wins"
    );
    for order in [
        vec![("agent-a".to_string(), now), ("agent-b".to_string(), now)],
        vec![("agent-b".to_string(), now), ("agent-a".to_string(), now)],
    ] {
        assert_eq!(
            non_main_prompt_owner_from_times(None, &order, now),
            Some("agent-a".to_string()),
            "tie must deterministically pick lexicographically smallest agent_id"
        );
    }

    let list = vec![("agent-nm".to_string(), now)];
    assert_eq!(
        non_main_prompt_owner_from_times(None, &list, now),
        Some("agent-nm".into())
    );
    assert_eq!(
        non_main_prompt_owner_from_times(Some(now - 6000), &list, now),
        Some("agent-nm".into()),
        "stale main config outside window ignored"
    );
    assert_eq!(
        non_main_prompt_owner_from_times(Some(now - 1), &list, now),
        Some("agent-nm".into()),
        "main older than non-main ignored"
    );
    assert_eq!(
        non_main_prompt_owner_from_times(Some(now), &list, now),
        None,
        "mt == t_nm goes to main conservatively"
    );
    assert_eq!(
        non_main_prompt_owner_from_times(Some(now + 1), &list, now),
        None,
        "mt > t_nm goes to main"
    );
}

#[test]
fn non_main_prompt_owner_io_last_line_and_mtime_rules() {
    let tmp = TempRoot::new("owner-io");
    let paths = Paths::new(&tmp.0);
    let now = 1_780_000_000_000i64;
    let sid = "session_owner_io";
    let sroot = tmp.0.join("sessions").join("wd_test").join(sid);
    fs::create_dir_all(sroot.join("agents").join("main")).unwrap();

    let a9 = sroot.join("agents").join("agent-9").join("wire.jsonl");
    write_file(
        &a9,
        &format!("{}\n", json!({"type":"config.update","time":now})),
    );
    set_mtime(&a9, now);
    assert_eq!(
        non_main_prompt_owner(&paths, sid, now).as_deref(),
        Some("agent-9")
    );

    // Last line is turn.prompt -> not config.update anymore.
    write_file(
        &a9,
        &format!(
            "{}\n{}\n",
            json!({"type":"config.update","time":now}),
            json!({"type":"turn.prompt","time":now+1})
        ),
    );
    set_mtime(&a9, now);
    assert_eq!(non_main_prompt_owner(&paths, sid, now), None);

    // Fresh mtime but stale record time inside config.update.
    write_file(
        &a9,
        &format!("{}\n", json!({"type":"config.update","time":now-6000})),
    );
    set_mtime(&a9, now);
    assert_eq!(non_main_prompt_owner(&paths, sid, now), None);

    // Half-written last line must return None, never fall back to earlier complete line.
    write_file(
        &a9,
        &format!(
            "{}\n{{\"type\":\"config.update\",\"time\":",
            json!({"type":"config.update","time":now})
        ),
    );
    set_mtime(&a9, now);
    assert_eq!(non_main_prompt_owner(&paths, sid, now), None);

    // Main last-line config.update with greater time suppresses non-main owner.
    write_file(
        &a9,
        &format!("{}\n", json!({"type":"config.update","time":now})),
    );
    set_mtime(&a9, now);
    let mw = sroot.join("agents").join("main").join("wire.jsonl");
    write_file(
        &mw,
        &format!("{}\n", json!({"type":"config.update","time":now+50})),
    );
    set_mtime(&mw, now);
    assert_eq!(non_main_prompt_owner(&paths, sid, now), None);

    // Non-main mtime older than 15s skipped by IO prefilter.
    write_file(
        &a9,
        &format!("{}\n", json!({"type":"config.update","time":now})),
    );
    set_mtime(&a9, now - 20_000);
    assert_eq!(non_main_prompt_owner(&paths, sid, now), None);

    assert_eq!(non_main_prompt_owner(&paths, "   ", now), None);
    assert_eq!(
        non_main_prompt_owner(&paths, "session_missing_xyz", now),
        None
    );
}

#[test]
fn tail_has_open_turn_branches_and_truncation() {
    let prompt = json!({"type":"turn.prompt","time":100}).to_string();
    let ended_cancel = json!({"type":"turn.ended","reason":"cancelled","time":200}).to_string();
    let pcomplete = json!({"type":"prompt.completed","reason":"completed","time":300}).to_string();
    assert!(tail_has_open_turn(&format!("{prompt}\n"), false));
    assert!(!tail_has_open_turn(
        &format!("{prompt}\n{ended_cancel}\n"),
        false
    ));
    assert!(!tail_has_open_turn(
        &format!(
            "{prompt}\n{ended_cancel}\n{}\n{prompt}\n",
            json!({"type":"turn.prompt","time":50})
        ),
        false
    ));
    assert!(!tail_has_open_turn(
        &format!(
            "{prompt}\n{}\n",
            json!({"type":"prompt.completed","reason":"completed","time":200})
        ),
        false
    ));
    assert!(tail_has_open_turn(
        &format!(
            "{prompt}\n{pcomplete}\n{}\n",
            json!({"type":"turn.prompt","time":350})
        ),
        true
    ));
    assert!(tail_has_open_turn(
        &format!("{}\n", json!({"type":"agent.turn.started","time":500})),
        false
    ));
    assert!(
        !tail_has_open_turn("{\"type\":\"turn.prompt\",\"time\":\n", false),
        "unterminated json line skipped"
    );
    assert!(!tail_has_open_turn(
        "partial-first-line-without-newline? {\"type\":\n",
        true
    ));
    let partial_then_open = format!("\"truncated tail junk\"\n{prompt}\n");
    assert!(
        tail_has_open_turn(&partial_then_open, true),
        "truncated drops partial first line then sees open prompt"
    );
    assert!(!tail_has_open_turn(
        "{\"type\":\"turn.prompt\",\"time\":0}\n",
        false
    ));
    assert!(tail_has_open_turn(
        "{\"event\":{\"type\":\"turn.prompt\",\"time\":88}}\n",
        false
    ));
}

#[test]
fn find_server_instance_for_session_presence_pid_and_fallback() {
    let tmp = TempRoot::new("inst");
    let paths = Paths::new(&tmp.0);
    let now = 1_780_000_000_000i64;
    let sid = "session_presence_pid";
    let inst_dir = tmp.0.join("server").join("instances");
    let write_inst = |name: &str, port: u32, pid: i64, hb: i64| {
        write_file(
            &inst_dir.join(format!("{name}.json")),
            &json!({"host": "127.0.0.1", "port": port, "pid": pid, "heartbeat_at": hb, "server_id": name}).to_string(),
        );
    };
    write_inst("instA", 11111, 1111, now - 1000);
    write_inst("instB", 22222, 2222, now - 10);
    fs::write(inst_dir.join("ignored.tmp"), b"{}").unwrap();

    let all = find_server_instances(&paths, now);
    assert_eq!(
        all.len(),
        2,
        "both fresh instances listed, non-json ignored"
    );
    assert_eq!(all[0].port, 22222, "B newer heartbeat first");
    assert_eq!(all[1].port, 11111);

    let no_presence = find_server_instance_for_session(&paths, sid, now).unwrap();
    assert_eq!(
        no_presence.port, 22222,
        "no presence falls back to newest B"
    );

    let sdir = tmp.0.join("sessions").join("wd_test").join(sid);
    let pres = sdir.join("presence").join("1111-test.json");
    write_file(&pres, &json!({"pid": 1111}).to_string());
    let picked_a = find_server_instance_for_session(&paths, sid, now).unwrap();
    assert_eq!(
        picked_a.port, 11111,
        "presence pid 1111 must pick A despite B newer heartbeat"
    );

    write_file(&pres, &json!({"pid": 9999}).to_string());
    assert_eq!(
        find_server_instance_for_session(&paths, sid, now)
            .unwrap()
            .port,
        22222,
        "unmatched presence pid falls back to B"
    );

    write_file(&pres, &json!({"pid": 1111}).to_string());
    write_inst("instA", 11111, 1111, now - 130_000);
    assert_eq!(
        find_server_instance_for_session(&paths, sid, now)
            .unwrap()
            .port,
        22222,
        "stale A must not be selected"
    );

    write_inst("instA", 11111, 0, now - 100);
    assert_eq!(
        find_server_instance_for_session(&paths, sid, now)
            .unwrap()
            .port,
        22222,
        "instance pid 0 not matched"
    );
    write_inst("instA", 11111, -5, now - 100);
    assert_eq!(
        find_server_instance_for_session(&paths, sid, now)
            .unwrap()
            .port,
        22222,
        "instance negative pid not matched"
    );
    write_file(&pres, &json!({"pid": -5}).to_string());
    assert_eq!(
        find_server_instance_for_session(&paths, sid, now)
            .unwrap()
            .port,
        22222,
        "negative presence pid ignored too"
    );
}
