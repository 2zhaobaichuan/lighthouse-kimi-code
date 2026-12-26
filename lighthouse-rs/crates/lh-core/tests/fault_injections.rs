mod common;

use std::path::PathBuf;

use common::{TempDir, set_mtime_secs_ago};
use lh_core::time_util::now_ms;
use lh_core::{
    Config, Paths, UpdateOptions, acquire_state_lock, load_state, log, release_state_lock,
    rotate_log_if_needed, save_json_atomic_with_now, update_state, with_suffix,
};
use serde_json::{Value, json};

fn lock_json(paths: &Paths) -> Value {
    serde_json::from_str(&std::fs::read_to_string(&paths.lock_file).unwrap()).unwrap()
}

// ---------------------------------------------------------------- F1
#[test]
fn f1_lock_held_by_live_process_fails_open_or_requires() {
    let tmp = TempDir::new("f1");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();

    let my_pid = std::process::id();
    let lock_body = json!({ "pid": my_pid, "at": 1, "owner": "someone-else" }).to_string();
    std::fs::write(&paths.lock_file, &lock_body).unwrap();
    let before = std::fs::read(&paths.lock_file).unwrap();

    // Fresh lock held by a live pid: acquire times out, lock untouched.
    assert_eq!(acquire_state_lock(&paths, 80).unwrap(), None);
    assert!(paths.lock_file.exists());
    assert_eq!(std::fs::read(&paths.lock_file).unwrap(), before);

    // required=true: the caller gets an explicit lock-timeout error.
    let err = update_state(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(80),
            required: true,
        },
        |_state| (),
    )
    .unwrap_err();
    assert!(err.to_string().contains("状态文件锁超时"), "{err}");
    assert!(paths.lock_file.exists());
    assert_eq!(std::fs::read(&paths.lock_file).unwrap(), before);
    assert!(!paths.state_file.exists(), "state must not be written");

    // required=false (hook path): fail-open -> Ok(None) plus a log line.
    let outcome: Option<()> = update_state(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(80),
            required: false,
        },
        |state| {
            state.extra.insert("touched".into(), json!(true));
        },
    )
    .unwrap();
    assert_eq!(outcome, None);
    assert!(paths.lock_file.exists());
    assert!(!paths.state_file.exists(), "state must not be written");
    let log_text = std::fs::read_to_string(&paths.log_file).unwrap_or_default();
    assert!(
        log_text.contains("state lock timeout; skip update"),
        "log: {log_text}"
    );

    // HOST-EXISTING-161: a stale (>15s) lock owned by a live pid must not be stolen.
    set_mtime_secs_ago(&paths.lock_file, 20);
    assert_eq!(acquire_state_lock(&paths, 80).unwrap(), None);
    assert!(paths.lock_file.exists());

    // HOST-EXISTING-162: a non-owner cannot delete the lock.
    release_state_lock(&paths, "not-the-owner");
    assert!(paths.lock_file.exists());
    assert_eq!(lock_json(&paths)["owner"], json!("someone-else"));

    // HOST-EXISTING-164: the owner acquires and releases cleanly.
    std::fs::remove_file(&paths.lock_file).unwrap();
    let owner = acquire_state_lock(&paths, 500).unwrap().expect("free lock");
    let content = lock_json(&paths);
    assert_eq!(content["pid"], json!(my_pid));
    assert_eq!(content["owner"], json!(owner));
    assert!(content["at"].as_i64().unwrap() > 0);
    release_state_lock(&paths, &owner);
    assert!(!paths.lock_file.exists());
}

// ---------------------------------------------------------------- F2
#[test]
fn f2_stale_dead_pid_lock_is_recovered() {
    let tmp = TempDir::new("f2");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();

    // Fresh lock with a dead pid is NOT recovered (staleness gate is mtime > 15s).
    std::fs::write(
        &paths.lock_file,
        json!({ "pid": 99999999, "owner": "dead" }).to_string(),
    )
    .unwrap();
    assert_eq!(acquire_state_lock(&paths, 80).unwrap(), None);
    assert!(paths.lock_file.exists());

    // HOST-EXISTING-163: stale lock with a dead pid is deleted and re-acquired.
    set_mtime_secs_ago(&paths.lock_file, 20);
    let owner = acquire_state_lock(&paths, 200).unwrap().expect("recovered");
    let content = lock_json(&paths);
    assert_eq!(content["owner"], json!(owner));
    assert_eq!(content["pid"], json!(std::process::id()));
    release_state_lock(&paths, &owner);
    assert!(!paths.lock_file.exists());

    // Stale lock with non-numeric / negative / non-integer pids is also recovered.
    for bad_pid in [
        json!("abc"),
        json!(-5),
        json!(3.5),
        json!(null),
        json!(u64::MAX),
    ] {
        std::fs::write(
            &paths.lock_file,
            json!({ "pid": bad_pid, "owner": "dead" }).to_string(),
        )
        .unwrap();
        set_mtime_secs_ago(&paths.lock_file, 20);
        let acquired = acquire_state_lock(&paths, 200).unwrap();
        assert!(acquired.is_some(), "bad pid {bad_pid} should be dead");
        if let Some(owner) = acquired {
            release_state_lock(&paths, &owner);
        }
        assert!(!paths.lock_file.exists());
    }

    // Stale lock file with unparseable JSON is treated as dead.
    std::fs::write(&paths.lock_file, "{ not json").unwrap();
    set_mtime_secs_ago(&paths.lock_file, 20);
    let owner = acquire_state_lock(&paths, 200)
        .unwrap()
        .expect("garbage recovered");
    release_state_lock(&paths, &owner);
    assert!(!paths.lock_file.exists());
}

// ---------------------------------------------------------------- F3
#[test]
fn f3_state_and_bak_both_corrupt_refuses_overwrite() {
    let tmp = TempDir::new("f3");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();
    std::fs::write(&paths.state_file, "{ broken main").unwrap();
    let bak = with_suffix(&paths.state_file, ".bak");
    std::fs::write(&bak, "{ broken backup").unwrap();
    let main_before = std::fs::read(&paths.state_file).unwrap();
    let bak_before = std::fs::read(&bak).unwrap();

    let err = load_state(&paths).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("灯塔状态及备份均不可读"), "{msg}");
    assert!(msg.contains("均不可读"), "{msg}");
    assert!(msg.contains("已拒绝用空状态覆盖"), "{msg}");

    let err = update_state(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(500),
            required: true,
        },
        |state| {
            state
                .extra
                .insert("should_not_be_written".into(), json!(true));
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("均不可读"), "{err}");
    assert!(!paths.lock_file.exists(), "lock released after error");

    assert_eq!(std::fs::read(&paths.state_file).unwrap(), main_before);
    assert_eq!(std::fs::read(&bak).unwrap(), bak_before);
}

// ---------------------------------------------------------------- F4
#[test]
fn f4_tmp_residue_older_than_1h_cleaned_fresh_kept() {
    let tmp = TempDir::new("f4");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();
    let now = now_ms();

    let old_tmp = with_suffix(&paths.state_file, ".tmp-111-1600000000000");
    let fresh_tmp = with_suffix(&paths.state_file, ".tmp-222-1600000001000");
    let unrelated = paths.state_dir.join("other.json.tmp-333");
    std::fs::write(&old_tmp, "old").unwrap();
    std::fs::write(&fresh_tmp, "fresh").unwrap();
    std::fs::write(&unrelated, "other").unwrap();
    set_mtime_secs_ago(&old_tmp, 2 * 3600);
    set_mtime_secs_ago(&fresh_tmp, 1800);
    set_mtime_secs_ago(&unrelated, 2 * 3600);

    let state = json!({
        "version": 3,
        "current": null,
        "sessions": {},
        "goals": {},
        "handoffs": []
    });
    save_json_atomic_with_now(&paths, &paths.state_file, &state, now).unwrap();

    assert!(!old_tmp.exists(), "tmp older than 1h must be removed");
    assert!(fresh_tmp.exists(), "tmp younger than 1h must be kept");
    assert!(unrelated.exists(), "unrelated prefix must be untouched");
    assert!(paths.state_file.exists());
    let parsed: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.state_file).unwrap()).unwrap();
    assert_eq!(parsed["version"], json!(3));
}

// ---------------------------------------------------------------- F5
fn assert_iso_line(line: &str, msg: &str) {
    let bytes = line.as_bytes();
    assert_eq!(bytes.len(), 1 + 24 + 2 + msg.len() + 1, "line: {line:?}");
    assert_eq!(bytes[0], b'[');
    assert_eq!(bytes[5], b'-');
    assert_eq!(bytes[8], b'-');
    assert_eq!(bytes[11], b'T');
    assert_eq!(bytes[14], b':');
    assert_eq!(bytes[17], b':');
    assert_eq!(bytes[20], b'.');
    assert_eq!(bytes[24], b'Z');
    assert_eq!(bytes[25], b']');
    assert_eq!(bytes[26], b' ');
    for (i, b) in bytes.iter().enumerate() {
        let digit_pos = matches!(
            i,
            1..=4 | 6..=7 | 9..=10 | 12..=13 | 15..=16 | 18..=19 | 21..=23
        );
        if digit_pos {
            assert!(b.is_ascii_digit(), "pos {i} not digit in {line:?}");
        }
    }
    assert!(line.ends_with(&format!("] {msg}\n")), "line: {line:?}");
}

#[test]
fn f5_log_rotation_over_2mb_to_dot1() {
    let tmp = TempDir::new("f5a");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();
    std::fs::write(&paths.log_file, vec![b'x'; 3 * 1024 * 1024]).unwrap();
    log(&paths, "rotation-test");
    let rotated = with_suffix(&paths.log_file, ".1");
    let size = std::fs::metadata(&rotated).unwrap().len();
    assert!(size >= 2 * 1024 * 1024, "rotated size {size}");
    assert_eq!(size, 3 * 1024 * 1024);
    let line = std::fs::read_to_string(&paths.log_file).unwrap();
    assert_iso_line(&line, "rotation-test");
}

#[test]
fn f5_log_rotate_keeps_log_keep_copies_in_order() {
    let tmp = TempDir::new("f5b");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();
    let cfg = Config {
        log_keep: 3,
        ..Config::default()
    };
    std::fs::write(&paths.log_file, vec![b'A'; 3 * 1024 * 1024]).unwrap();
    std::fs::write(with_suffix(&paths.log_file, ".1"), "B1").unwrap();
    std::fs::write(with_suffix(&paths.log_file, ".2"), "C2").unwrap();
    std::fs::write(with_suffix(&paths.log_file, ".3"), "D3").unwrap();
    rotate_log_if_needed(&paths, &cfg);

    let d1 = with_suffix(&paths.log_file, ".1");
    let d2 = with_suffix(&paths.log_file, ".2");
    let d3 = with_suffix(&paths.log_file, ".3");
    assert_eq!(std::fs::metadata(&d1).unwrap().len(), 3 * 1024 * 1024);
    assert_eq!(
        std::fs::read_to_string(&d1).unwrap().as_bytes()[..1],
        [b'A']
    );
    assert_eq!(std::fs::read_to_string(&d2).unwrap(), "B1");
    assert_eq!(std::fs::read_to_string(&d3).unwrap(), "C2");
    assert!(!with_suffix(&paths.log_file, ".4").exists());
    assert!(!paths.log_file.exists(), "original renamed away");
}

#[test]
fn f5_log_rotate_sparse_history_and_keep_1() {
    let tmp = TempDir::new("f5c");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();
    let cfg3 = Config {
        log_keep: 3,
        ..Config::default()
    };
    std::fs::write(&paths.log_file, vec![b'Z'; 2 * 1024 * 1024]).unwrap();
    std::fs::write(with_suffix(&paths.log_file, ".1"), "OLD1").unwrap();
    rotate_log_if_needed(&paths, &cfg3);
    assert_eq!(
        std::fs::metadata(with_suffix(&paths.log_file, ".1"))
            .unwrap()
            .len(),
        2 * 1024 * 1024
    );
    assert_eq!(
        std::fs::read_to_string(with_suffix(&paths.log_file, ".2")).unwrap(),
        "OLD1"
    );
    assert!(!with_suffix(&paths.log_file, ".3").exists());

    let tmp1 = TempDir::new("f5d");
    let paths1 = Paths::new(tmp1.path());
    paths1.ensure_dirs().unwrap();
    let cfg1 = Config {
        log_keep: 1,
        ..Config::default()
    };
    std::fs::write(&paths1.log_file, vec![b'K'; 2 * 1024 * 1024]).unwrap();
    std::fs::write(with_suffix(&paths1.log_file, ".1"), "one").unwrap();
    std::fs::write(with_suffix(&paths1.log_file, ".2"), "two").unwrap();
    rotate_log_if_needed(&paths1, &cfg1);
    assert_eq!(
        std::fs::metadata(with_suffix(&paths1.log_file, ".1"))
            .unwrap()
            .len(),
        2 * 1024 * 1024
    );
    assert_eq!(
        std::fs::read_to_string(with_suffix(&paths1.log_file, ".2")).unwrap(),
        "two",
        "keep=1 leaves .2 untouched"
    );
    assert!(!with_suffix(&paths1.log_file, ".3").exists());
}

#[test]
fn f5_log_swallows_append_failure() {
    let tmp = TempDir::new("f5e");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();
    std::fs::create_dir_all(&paths.log_file).unwrap();
    log(&paths, "cannot-append");
    assert!(paths.log_file.is_dir(), "log() must not panic or delete");
}

// ---------------------------------------------------------------- F6
#[test]
fn f6_worker_process() {
    let Some(home) = std::env::var_os("LH_L01_F6_HOME") else {
        return;
    };
    let paths = Paths::new(PathBuf::from(home));
    let mut bad = 0u32;
    for _ in 0..50 {
        let result = update_state(&paths, &UpdateOptions::default(), |state| {
            let cur = state
                .extra
                .get("test_counter")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            state
                .extra
                .insert("test_counter".into(), Value::from(cur + 1));
            cur + 1
        })
        .expect("update_state io error");
        if result.is_none() {
            bad += 1;
        }
    }
    if bad > 0 {
        std::process::exit(2);
    }
}

#[test]
fn f6_concurrent_two_processes_50_increments() {
    let tmp = TempDir::new("f6");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();
    std::fs::write(
        &paths.state_file,
        json!({
            "version": 3,
            "current": null,
            "sessions": {},
            "goals": {},
            "handoffs": [],
            "test_counter": 0
        })
        .to_string(),
    )
    .unwrap();

    let exe = std::env::current_exe().unwrap();
    let spawn = |label: &str| {
        std::process::Command::new(&exe)
            .args(["--exact", "f6_worker_process", "--nocapture"])
            .env("LH_L01_F6_HOME", tmp.path())
            .env("LH_L01_F6_CHILD", label)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn worker")
    };
    let child_a = spawn("a");
    let child_b = spawn("b");
    let out_a = child_a.wait_with_output().unwrap();
    let out_b = child_b.wait_with_output().unwrap();
    assert_eq!(
        out_a.status.code(),
        Some(0),
        "child a failed: {}",
        String::from_utf8_lossy(&out_a.stderr)
    );
    assert_eq!(
        out_b.status.code(),
        Some(0),
        "child b failed: {}",
        String::from_utf8_lossy(&out_b.stderr)
    );

    let state = load_state(&paths).unwrap();
    let counter = state
        .extra
        .get("test_counter")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    assert_eq!(counter, 100, "100 updates without loss");
    let log_text = std::fs::read_to_string(&paths.log_file).unwrap_or_default();
    assert!(
        !log_text.contains("state lock timeout"),
        "no lock timeouts expected: {log_text}"
    );
    assert!(!paths.lock_file.exists(), "lock released at the end");
}

#[test]
fn update_state_mutator_panic_releases_lock_and_preserves_disk_state() {
    let tmp = TempDir::new("f-lock-panic-update");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();
    update_state(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(500),
            required: true,
        },
        |state| {
            state.extra.insert("committed".into(), json!(1));
        },
    )
    .unwrap()
    .unwrap();
    let before = std::fs::read(&paths.state_file).unwrap();

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = update_state(
            &paths,
            &UpdateOptions {
                timeout_ms: Some(500),
                required: true,
            },
            |state| -> () {
                state.extra.insert("committed".into(), json!(2));
                panic!("inject mutator panic");
            },
        );
    }));
    assert!(panicked.is_err(), "mutator panic must propagate");
    assert!(
        !paths.lock_file.exists(),
        "state.lock must be released on mutator panic"
    );
    assert_eq!(
        std::fs::read(&paths.state_file).unwrap(),
        before,
        "panicking update must not write state.json"
    );

    let next = update_state(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(80),
            required: true,
        },
        |state| {
            state.extra.insert("after_panic".into(), json!(true));
            7
        },
    )
    .unwrap();
    assert_eq!(next, Some(7), "next caller acquires lock without 15s stall");
    assert!(!paths.lock_file.exists());
}

#[test]
fn update_state_try_mutator_panic_releases_lock_for_immediate_reuse() {
    let tmp = TempDir::new("f-lock-panic-try");
    let paths = Paths::new(tmp.path());
    paths.ensure_dirs().unwrap();

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = lh_core::update_state_try(
            &paths,
            &UpdateOptions {
                timeout_ms: Some(500),
                required: true,
            },
            |_state| -> lh_core::Result<()> {
                panic!("inject try mutator panic");
            },
        );
    }));
    assert!(panicked.is_err(), "mutator panic must propagate");
    assert!(
        !paths.lock_file.exists(),
        "state.lock must be released on update_state_try panic"
    );

    let next = lh_core::update_state_try(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(80),
            required: true,
        },
        |_state| -> lh_core::Result<u32> { Ok(42) },
    )
    .unwrap();
    assert_eq!(next, Some(42));
    assert!(!paths.lock_file.exists());
}
