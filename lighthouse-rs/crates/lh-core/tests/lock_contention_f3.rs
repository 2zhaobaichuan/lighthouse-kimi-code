use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lh_core::{
    Paths, UpdateOptions, acquire_state_lock, load_state, register_session, release_state_lock,
    update_state,
};
use serde_json::json;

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
            "lh-f3-lock-{tag}-{}-{nanos}-{n}",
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

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[test]
fn release_lock_retries_transient_share_violation() {
    let tmp = TempRoot::new("share");
    let paths = Paths::new(&tmp.root);
    paths.ensure_dirs().expect("ensure dirs");
    #[cfg(windows)]
    {
        let owner = acquire_state_lock(&paths, 2_000)
            .expect("acquire lock")
            .expect("lock acquired");
        use std::os::windows::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(&paths.lock_file)
            .expect("open lock file without FILE_SHARE_DELETE");
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            drop(f);
        });
        let start = Instant::now();
        release_state_lock(&paths, &owner);
        let elapsed = start.elapsed();
        h.join().expect("holder join");
        assert!(
            !paths.lock_file.exists(),
            "锁释放遇到瞬时共享冲突应重试并在句柄关闭后删除锁文件"
        );
        assert!(
            elapsed < Duration::from_millis(2_000),
            "release took {elapsed:?}"
        );
    }
    #[cfg(not(windows))]
    {
        let owner = acquire_state_lock(&paths, 2_000)
            .expect("acquire lock")
            .expect("lock acquired");
        release_state_lock(&paths, &owner);
        assert!(!paths.lock_file.exists());
    }
}

#[test]
fn single_lock_owner_acquire_release() {
    let tmp = TempRoot::new("single");
    let paths = Paths::new(&tmp.root);
    paths.ensure_dirs().expect("ensure dirs");
    let opts = UpdateOptions {
        timeout_ms: Some(2_000),
        required: true,
    };
    let out = update_state(&paths, &opts, |s| {
        let _ = register_session(s, &paths, "s_single", None, "test", "test", now_ms());
        if let Some(sess) = s.sessions.get_mut("s_single") {
            sess.set_extra("f3_count", json!(1));
        }
        s.current = Some("s_single".to_string());
        42
    });
    assert_eq!(out.expect("update_state ok"), Some(42));
    assert!(!paths.lock_file.exists(), "state.lock must be released");
    let st = load_state(&paths).expect("load_state");
    assert_eq!(
        st.sessions
            .get("s_single")
            .and_then(|s| s.get_extra("f3_count")),
        Some(&json!(1))
    );
}

#[test]
fn concurrent_16_threads_mixed_200_with_readers() {
    let tmp = TempRoot::new("mt16");
    let paths = Paths::new(&tmp.root);
    paths.ensure_dirs().expect("ensure dirs");
    let init_opts = UpdateOptions {
        timeout_ms: Some(20_000),
        required: true,
    };
    update_state(&paths, &init_opts, |s| {
        let _ = register_session(s, &paths, "s_lock", None, "test", "test", now_ms());
        s.current = Some("s_lock".to_string());
        if let Some(sess) = s.sessions.get_mut("s_lock") {
            sess.set_extra("f3_t_inc", json!(0));
            sess.set_extra("f3_t_dec", json!(0));
        }
    })
    .expect("init update")
    .expect("init lock");

    let errors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let opts = UpdateOptions {
        timeout_ms: Some(20_000),
        required: true,
    };

    let mut readers = Vec::new();
    for _ in 0..4 {
        let p = paths.clone();
        let stop_r = Arc::clone(&stop);
        let errs = Arc::clone(&errors);
        readers.push(std::thread::spawn(move || {
            while !stop_r.load(Ordering::Relaxed) {
                if let Err(e) = load_state(&p) {
                    errs.lock()
                        .unwrap()
                        .push(format!("reader load_state err: {}", e.message()));
                }
            }
        }));
    }

    let mut writers = Vec::new();
    for _ in 0..16 {
        let p = paths.clone();
        let errs = Arc::clone(&errors);
        let o = opts.clone();
        writers.push(std::thread::spawn(move || {
            for _ in 0..200 {
                match update_state(&p, &o, |s| {
                    if let Some(sess) = s.sessions.get_mut("s_lock") {
                        let inc = sess
                            .get_extra("f3_t_inc")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let dec = sess
                            .get_extra("f3_t_dec")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        sess.set_extra("f3_t_inc", json!(inc + 1));
                        sess.set_extra("f3_t_dec", json!(dec - 1));
                    }
                }) {
                    Ok(Some(())) => {}
                    Ok(None) => errs
                        .lock()
                        .unwrap()
                        .push("writer got Ok(None) with required=true".into()),
                    Err(e) => errs
                        .lock()
                        .unwrap()
                        .push(format!("writer err: {}", e.message())),
                }
            }
        }));
    }

    for w in writers {
        w.join().expect("writer join");
    }
    stop.store(true, Ordering::Relaxed);
    for r in readers {
        r.join().expect("reader join");
    }

    let errs = errors.lock().unwrap();
    assert!(
        errs.is_empty(),
        "lock/concurrency errors ({}): {:?}",
        errs.len(),
        &errs[..errs.len().min(10)]
    );
    for e in errs.iter() {
        for os in ["os error 5", "os error 32", "os error 33"] {
            assert!(!e.contains(os), "transient lock error leaked: {e}");
        }
    }
    let st = load_state(&paths).expect("final load_state");
    let sess = st.sessions.get("s_lock").expect("s_lock session");
    assert_eq!(
        sess.get_extra("f3_t_inc").and_then(|v| v.as_i64()),
        Some(3_200)
    );
    assert_eq!(
        sess.get_extra("f3_t_dec").and_then(|v| v.as_i64()),
        Some(-3_200)
    );
}

#[test]
fn concurrent_8_processes_mixed_200() {
    if std::env::var("F3_LOCK_MP_CHILD").ok().as_deref() == Some("1") {
        let home = std::env::var("F3_LOCK_SHARED_HOME").expect("F3_LOCK_SHARED_HOME");
        let paths = Paths::new(PathBuf::from(home));
        let opts = UpdateOptions {
            timeout_ms: Some(20_000),
            required: true,
        };
        for _ in 0..200 {
            match update_state(&paths, &opts, |s| {
                if let Some(sess) = s.sessions.get_mut("s_mp") {
                    let inc = sess
                        .get_extra("p_inc")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let dec = sess
                        .get_extra("p_dec")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    sess.set_extra("p_inc", json!(inc + 1));
                    sess.set_extra("p_dec", json!(dec - 1));
                }
            }) {
                Ok(Some(())) => {}
                _ => std::process::exit(2),
            }
        }
        return;
    }

    let tmp = TempRoot::new("mp8");
    let paths = Paths::new(&tmp.root);
    paths.ensure_dirs().expect("ensure dirs");
    let init_opts = UpdateOptions {
        timeout_ms: Some(20_000),
        required: true,
    };
    update_state(&paths, &init_opts, |s| {
        let _ = register_session(s, &paths, "s_mp", None, "test", "test", now_ms());
        s.current = Some("s_mp".to_string());
        if let Some(sess) = s.sessions.get_mut("s_mp") {
            sess.set_extra("p_inc", json!(0));
            sess.set_extra("p_dec", json!(0));
        }
    })
    .expect("init update")
    .expect("init lock");

    let home_str = tmp.root.to_string_lossy().to_string();
    let mut children = Vec::new();
    for _ in 0..8 {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "concurrent_8_processes_mixed_200", "--nocapture"])
            .env("F3_LOCK_MP_CHILD", "1")
            .env("F3_LOCK_SHARED_HOME", &home_str)
            .env("KIMI_CODE_HOME", &home_str)
            .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn worker child");
        children.push(child);
    }

    for child in children {
        let out = child.wait_with_output().expect("wait worker child");
        assert!(
            out.status.code() == Some(0),
            "worker exit {:?}, stderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let st = load_state(&paths).expect("final load_state");
    let sess = st.sessions.get("s_mp").expect("s_mp session");
    assert_eq!(
        sess.get_extra("p_inc").and_then(|v| v.as_i64()),
        Some(1_600)
    );
    assert_eq!(
        sess.get_extra("p_dec").and_then(|v| v.as_i64()),
        Some(-1_600)
    );
}

#[test]
fn atomic_same_target_concurrent_writes_zero_error_and_valid_bak() {
    {
        let tmp = TempRoot::new("atomic-seq-bak");
        let paths = Paths::new(&tmp.root);
        paths.ensure_dirs().expect("ensure dirs");
        let target = tmp.root.join("lighthouse").join("seq.json");
        let v1 = json!({"step": 1, "text": "previous-version-payload"});
        let v2 = json!({"step": 2, "text": "next-version-payload"});
        lh_core::save_json_atomic(&paths, &target, &v1).expect("write v1");
        assert!(!lh_core::with_suffix(&target, ".bak").exists());
        lh_core::save_json_atomic(&paths, &target, &v2).expect("write v2");
        let bak1 =
            std::fs::read_to_string(lh_core::with_suffix(&target, ".bak")).expect("read bak v1");
        assert_eq!(bak1, serde_json::to_string_pretty(&v1).unwrap());
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            serde_json::to_string_pretty(&v2).unwrap()
        );
    }

    for round in 0..2u32 {
        let tmp = TempRoot::new("atomic-mt");
        let paths = Paths::new(&tmp.root);
        paths.ensure_dirs().expect("ensure dirs");
        let target = tmp.root.join("lighthouse").join("atomic-shared.json");
        let bak_path = lh_core::with_suffix(&target, ".bak");
        let stop = Arc::new(AtomicBool::new(false));
        let reads_total = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let torn_total = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let torn_samples = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut observers = Vec::new();
        for _ in 0..2 {
            let bp = bak_path.clone();
            let st = Arc::clone(&stop);
            let rc = Arc::clone(&reads_total);
            let tc = Arc::clone(&torn_total);
            let ts = Arc::clone(&torn_samples);
            observers.push(std::thread::spawn(move || {
                while !st.load(Ordering::Relaxed) {
                    if let Ok(bytes) = std::fs::read(&bp) {
                        rc.fetch_add(1, Ordering::Relaxed);
                        let parsed_ok = match serde_json::from_slice::<serde_json::Value>(&bytes) {
                            Ok(v) => v
                                .get("writer")
                                .and_then(serde_json::Value::as_u64)
                                .is_some(),
                            Err(_) => false,
                        };
                        if !parsed_ok {
                            tc.fetch_add(1, Ordering::Relaxed);
                            let mut guard = ts.lock().unwrap();
                            if guard.len() < 5 {
                                guard.push(format!(
                                    "len={} head={}",
                                    bytes.len(),
                                    String::from_utf8_lossy(&bytes[..bytes.len().min(40)])
                                        .replace('\n', " ")
                                ));
                            }
                        }
                    }
                }
            }));
        }
        let mut handles = Vec::new();
        for w in 0..8u32 {
            let p = paths.clone();
            let t = target.clone();
            handles.push(std::thread::spawn(move || -> Vec<String> {
                let mut errs = Vec::new();
                for i in 0..30u32 {
                    let v = json!({"writer": w, "iter": i, "round": round, "pad": "abc123".repeat(8_000)});
                    if let Err(e) = lh_core::save_json_atomic(&p, &t, &v) {
                        errs.push(format!("w={w} i={i} {e}"));
                    }
                }
                errs
            }));
        }
        let mut all_errs = Vec::new();
        for h in handles {
            all_errs.extend(h.join().expect("writer thread join"));
        }
        stop.store(true, Ordering::Relaxed);
        for h in observers {
            h.join().expect("observer thread join");
        }
        let rt = reads_total.load(Ordering::Relaxed);
        let tt = torn_total.load(Ordering::Relaxed);
        eprintln!(
            "BAK_OBS round={round} bak_reads={rt} torn={tt} write_errs={}",
            all_errs.len()
        );
        let sample_errs: Vec<String> = all_errs.iter().take(4).cloned().collect();
        assert!(
            all_errs.is_empty(),
            "concurrent save_json_atomic must not fail under 8-thread same-target contention (round {round}): total={} sample={sample_errs:?}",
            all_errs.len()
        );
        assert_eq!(
            tt,
            0,
            "concurrent save_json_atomic must not fail: observed torn .bak content during concurrent writes (round {round}, bak_reads={rt}, torn={tt}, samples={:?})",
            torn_samples.lock().unwrap()
        );
        let final_v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&target).expect("read final target"))
                .expect("final target valid json");
        assert!(final_v["writer"].as_u64().unwrap() < 8 && final_v["iter"].as_u64().unwrap() < 30);
        if bak_path.exists() {
            let bak_txt = std::fs::read_to_string(&bak_path).expect("read bak text");
            serde_json::from_str::<serde_json::Value>(&bak_txt).expect("bak valid untorn json");
        }
        let leftovers: Vec<String> = std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".tmp-") || n.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "no tmp leftovers after concurrent saves: {leftovers:?}"
        );
    }
}
