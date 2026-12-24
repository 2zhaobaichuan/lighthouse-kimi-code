//! F2 L05-18 injection-env stripping, formal binary E2E and USAGE contract (B0-4).
//! Only std + `lh_cli::serde_json` + `CARGO_BIN_EXE_lighthouse-tool`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lh_cli::serde_json::{Value, json};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn has_bytes(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

struct TempHome {
    path: PathBuf,
}

impl TempHome {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "lh-f2-ftc-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(path.join("lighthouse")).unwrap();
        fs::create_dir_all(path.join("sessions").join("wd_test")).unwrap();
        fs::write(
            path.join("config.toml"),
            "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n",
        )
        .unwrap();
        write_json(
            &path.join("lighthouse").join("config.json"),
            &json!({"launch": "none", "governance_enabled": false, "trace_enabled": false}),
        );
        let proj = path.join("project");
        fs::create_dir_all(proj.join(".lighthouse")).unwrap();
        fs::write(proj.join(".lighthouse").join("enabled"), "").unwrap();
        Self { path }
    }

    fn project(&self) -> PathBuf {
        self.path.join("project")
    }

    fn seed_session(&self, sid: &str) -> PathBuf {
        let now = lh_now_ms();
        let proj = self.project().to_string_lossy().to_string();
        let root = self.path.join("sessions").join("wd_test").join(sid);
        let main = root.join("agents").join("main");
        fs::create_dir_all(&main).unwrap();
        let wire = format!(
            "{}\n{}\n",
            json!({"type": "llm.request", "modelAlias": "test/model"}),
            json!({"type": "token_counting.measured", "tokens": 60000, "time": now})
        );
        fs::write(main.join("wire.jsonl"), wire).unwrap();
        write_json(
            &root.join("state.json"),
            &json!({"id": sid, "cwd": proj, "createdAt": now, "updatedAt": now}),
        );
        main.join("wire.jsonl")
    }

    fn log(&self) -> String {
        fs::read_to_string(self.path.join("lighthouse").join("monitor.log")).unwrap_or_default()
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn lh_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn write_json(p: &Path, v: &Value) {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, lh_cli::serde_json::to_string(v).unwrap()).unwrap();
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).expect("read src dir").flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_rs(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

#[test]
fn l05_18_formal_binary_smoke_and_mz_positive_control() {
    let exe = env!("CARGO_BIN_EXE_lighthouse-tool");
    let bytes = fs::read(exe).unwrap();
    assert!(
        bytes.len() > 4096 && &bytes[..2] == b"MZ",
        "expected Windows PE binary"
    );
    let tmp_home = std::env::temp_dir().join(format!("lh-f2-help-{}", std::process::id()));
    fs::create_dir_all(&tmp_home).unwrap();
    let out = Command::new(exe)
        .arg("--help")
        .env("KIMI_CODE_HOME", &tmp_home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .output()
        .expect("run --help");
    let _ = fs::remove_dir_all(&tmp_home);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    assert!(!out.stdout.is_empty());
}

#[test]
fn l05_18_formal_binary_contains_no_injection_env_names() {
    let bytes = fs::read(env!("CARGO_BIN_EXE_lighthouse-tool")).unwrap();
    assert!(
        has_bytes(&bytes, b"lighthouse-tool"),
        "positive control string must exist in binary"
    );
    assert!(
        !has_bytes(
            &bytes,
            concat!("LIGHTHOUSE_HOOK_", "TIMEOUT_SECS").as_bytes()
        ),
        "formal binary still contains timeout injection env name"
    );
    assert!(
        !has_bytes(
            &bytes,
            concat!("LIGHTHOUSE_HOOK_", "FORCE_PANIC").as_bytes()
        ),
        "formal binary still contains panic injection env name"
    );
}

#[test]
fn l05_18_formal_hook_ignores_env_overrides_and_runs_normally() {
    let home = TempHome::new("env-e2e");
    let sid = "session_f2_l05_18_hb";
    home.seed_session(sid);
    let payload = json!({"session_id": sid, "cwd": home.project().to_string_lossy()}).to_string();

    let started = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_lighthouse-tool"))
        .args(["hook", "heartbeat"])
        .env("KIMI_CODE_HOME", &home.path)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .env("LIGHTHOUSE_HOOK_FORCE_PANIC", "1")
        .env("LIGHTHOUSE_HOOK_TIMEOUT_SECS", "1")
        .env_remove("LIGHTHOUSE_READ_ONLY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hook heartbeat");

    std::thread::sleep(Duration::from_millis(400));
    if let Some(st) = child.try_wait().expect("try_wait") {
        let out = child.wait_with_output().unwrap();
        panic!(
            "hook exited before stdin closed at {:?}: status={st:?} stdout={} stderr={} log={}",
            started.elapsed(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
            home.log()
        );
    }
    {
        let mut stdin = child.stdin.take().expect("stdin pipe");
        let _ = stdin.write_all(payload.as_bytes());
        let _ = stdin.flush();
    }
    let out = child.wait_with_output().expect("wait heartbeat child");
    assert_eq!(out.status.code(), Some(0), "exit code");
    assert!(out.stdout.is_empty(), "heartbeat stdout not empty");
    assert!(out.stderr.is_empty(), "heartbeat stderr not empty");
    let log1 = home.log();
    assert!(
        log1.contains(&format!("heartbeat {sid} 60%")),
        "normal heartbeat business line missing; log={log1}"
    );
    assert!(
        !log1.contains("hook-timeout"),
        "watchdog override fired: {log1}"
    );
    assert!(
        !log1.contains("injected panic") && !log1.contains("guard error"),
        "panic injected: {log1}"
    );

    // Second channel: user-prompt-submit with FORCE_PANIC=1 must run normally.
    let sid2 = "session_f2_l05_18_ups";
    home.seed_session(sid2);
    let mut child2 = Command::new(env!("CARGO_BIN_EXE_lighthouse-tool"))
        .args(["hook", "user-prompt-submit"])
        .env("KIMI_CODE_HOME", &home.path)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .env("LIGHTHOUSE_HOOK_FORCE_PANIC", "1")
        .env("LIGHTHOUSE_HOOK_TIMEOUT_SECS", "1")
        .env_remove("LIGHTHOUSE_READ_ONLY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hook ups");
    {
        let mut stdin = child2.stdin.take().expect("stdin2");
        let p2 = json!({"session_id": sid2, "cwd": home.project().to_string_lossy(), "prompt": "你好", "is_steer": false}).to_string();
        let _ = stdin.write_all(p2.as_bytes());
    }
    let out2 = child2.wait_with_output().expect("wait ups child");
    assert_eq!(out2.status.code(), Some(0));
    assert!(
        out2.stderr.is_empty(),
        "ups stderr={}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out2.stdout).contains("【灯塔自动生效】"),
        "ups business output missing: {}",
        String::from_utf8_lossy(&out2.stdout)
    );
    let log2 = home.log();
    assert!(
        !log2.contains("injected panic") && !log2.contains("guard error"),
        "ups panic log: {log2}"
    );
}

#[test]
fn cli_usage_lists_11_channels_and_302_selftest_and_no_stale_tags() {
    let exe = env!("CARGO_BIN_EXE_lighthouse-tool");
    let home = std::env::temp_dir().join(format!("lh-f2-usage-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    let out = Command::new(exe)
        .arg("--help")
        .env("KIMI_CODE_HOME", &home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .output()
        .expect("run --help");
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let stdout = String::from_utf8(out.stdout).unwrap();
    for name in [
        "hook",
        "selftest",
        "status",
        "init",
        "diagnose",
        "audit-no-node",
        "audit-intent-purity",
        "deploy",
        "rollback",
    ] {
        assert!(stdout.contains(name), "USAGE missing subcommand {name}");
    }
    assert!(
        stdout.contains("11 通道"),
        "USAGE must say 11 通道: {stdout}"
    );
    assert!(stdout.contains("302"), "USAGE must say 302");
    assert!(stdout.contains("274"), "USAGE may mention ledger A 274");
    assert!(!stdout.contains("10 通道"), "USAGE still says 10 通道");
    assert!(!stdout.contains("274 条"), "USAGE still says 274 条");
    assert!(!stdout.contains("（L08）"), "USAGE still has L08 tag");

    let bad = Command::new(exe)
        .arg("frobnicate")
        .env("KIMI_CODE_HOME", &home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .output()
        .expect("run unknown subcommand");
    let _ = fs::remove_dir_all(&home);
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
    let err = String::from_utf8(bad.stderr).unwrap();
    assert!(
        err.contains("302") && err.contains("11 通道"),
        "unknown cmd stderr stale: {err}"
    );
    assert!(!err.contains("10 通道") && !err.contains("274 条") && !err.contains("（L08）"));
}

#[test]
fn l05_18_hook_lib_src_outside_harness_has_no_env_literals() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lh-hook/src");
    let mut files = Vec::new();
    collect_rs(&src_dir, &mut files);
    assert!(
        files.len() >= 5,
        "expected to scan lh-hook src files, got {}",
        files.len()
    );
    let env_timeout = concat!("LIGHTHOUSE_HOOK_", "TIMEOUT_SECS");
    let env_panic = concat!("LIGHTHOUSE_HOOK_", "FORCE_PANIC");
    let mut harness_hits = 0;
    for f in &files {
        let text = fs::read_to_string(f).unwrap();
        let is_harness = f.file_name().and_then(|s| s.to_str()) == Some("hook-harness.rs")
            && f.parent()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
                == Some("bin");
        if is_harness {
            harness_hits += 1;
            assert!(
                text.contains(env_timeout) && text.contains(env_panic),
                "harness must read both envs: {}",
                f.display()
            );
        } else {
            assert!(
                !text.contains(env_timeout) && !text.contains(env_panic),
                "lib src contains injection env literal: {}",
                f.display()
            );
        }
    }
    assert_eq!(harness_hits, 1, "exactly one hook-harness.rs expected");
}
