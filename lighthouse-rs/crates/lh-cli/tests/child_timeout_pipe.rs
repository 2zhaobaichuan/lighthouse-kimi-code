use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lh_cli::deploy::{StdinMode, run_child_bounded};
use lh_core::process::{CommandSpec, Runner, SystemRunner};

const HELPER_SRC: &str = r#"
use std::time::Duration;

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    match mode.as_str() {
        "grandchild" => {
            std::thread::sleep(Duration::from_secs(4));
        }
        "parent" => {
            let exe = std::env::current_exe().unwrap();
            let _child = std::process::Command::new(exe).arg("grandchild").spawn().unwrap();
            std::thread::sleep(Duration::from_secs(30));
        }
        "ok" => {
            println!("HELLO_PIPE");
        }
        _ => {}
    }
}
"#;

fn helper_exe() -> &'static PathBuf {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("lh-f3-pipe-helper-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create helper temp dir");
        let src = dir.join("pipe_helper.rs");
        let exe = dir.join(if cfg!(windows) {
            "pipe_helper.exe"
        } else {
            "pipe_helper"
        });
        std::fs::write(&src, HELPER_SRC).expect("write helper src");
        let out = Command::new("rustc")
            .args(["--edition", "2021"])
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .output()
            .expect("run rustc for helper");
        assert!(
            out.status.success(),
            "helper rustc failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        exe
    })
}

#[test]
fn process_system_runner_timeout_grandchild_pipe_bounded() {
    let exe = helper_exe().to_string_lossy().to_string();
    let spec = CommandSpec {
        program: exe,
        args: vec!["parent".to_string()],
        stdin: None,
        timeout_ms: 300,
        windows_hide: true,
    };
    let start = Instant::now();
    let out = SystemRunner.run(&spec);
    let elapsed = start.elapsed();
    assert!(out.timed_out, "expected timed_out=true, got {out:?}");
    assert!(out.error.is_some(), "expected ETIMEDOUT error, got {out:?}");
    assert!(
        elapsed < Duration::from_millis(2_000),
        "SystemRunner timeout took {elapsed:?} (grandchild pipe held run_system reader join)"
    );
}

#[test]
fn process_system_runner_normal_ok() {
    let exe = helper_exe().to_string_lossy().to_string();
    let spec = CommandSpec {
        program: exe,
        args: vec!["ok".to_string()],
        stdin: None,
        timeout_ms: 5_000,
        windows_hide: true,
    };
    let out = SystemRunner.run(&spec);
    assert_eq!(out.status, Some(0));
    assert!(!out.timed_out);
    assert!(out.error.is_none());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim_end_matches(['\r', '\n']),
        "HELLO_PIPE"
    );
}

#[test]
fn deploy_run_child_bounded_timeout_grandchild_pipe_bounded() {
    let mut cmd = Command::new(helper_exe());
    cmd.arg("parent");
    let start = Instant::now();
    let o = run_child_bounded(&mut cmd, StdinMode::Null, Duration::from_millis(300))
        .expect("run_child_bounded io ok");
    let elapsed = start.elapsed();
    assert!(o.timed_out, "expected timed_out=true, got {o:?}");
    assert!(
        elapsed < Duration::from_millis(2_000),
        "run_child_bounded timeout took {elapsed:?} (grandchild pipe held reader join)"
    );
}

#[test]
fn deploy_run_child_bounded_normal_ok() {
    let mut cmd = Command::new(helper_exe());
    cmd.arg("ok");
    let o = run_child_bounded(&mut cmd, StdinMode::Null, Duration::from_millis(5_000))
        .expect("run_child_bounded io ok");
    assert!(!o.timed_out);
    assert_eq!(o.exit_code, Some(0));
    assert!(String::from_utf8_lossy(&o.stdout).contains("HELLO_PIPE"));
}
