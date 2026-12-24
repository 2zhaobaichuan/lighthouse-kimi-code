//! L07 `process.rs` tests: Platform mapping, FakeRunner scripting and harmless SystemRunner
//! smoke checks (exit status, stdin→stdout, timeout kill, spawn failure).

mod l07_support;

use std::time::Instant;

use l07_support::{FakeRunner, ok_status, with_stdout};
use lh_core::process::{CommandOutput, CommandSpec, Platform, Runner, SYSTEM_RUNNER, SystemRunner};

#[test]
fn l07_platform_current_matches_target_os() {
    let current = Platform::current();
    if cfg!(target_os = "windows") {
        assert_eq!(current, Platform::Windows);
    } else if cfg!(target_os = "macos") {
        assert_eq!(current, Platform::MacOs);
    } else {
        assert_eq!(current, Platform::Linux);
    }
}

#[test]
fn l07_fake_runner_records_calls_and_pops_script_in_order() {
    let runner = FakeRunner::new(vec![ok_status(), with_stdout(Some(2), "second")]);
    let first = runner.run(&CommandSpec {
        program: "first.exe".to_string(),
        args: vec!["a".to_string()],
        stdin: Some(b"in".to_vec()),
        timeout_ms: 10,
        windows_hide: true,
    });
    assert_eq!(first.status, Some(0));
    let second = runner.run(&CommandSpec {
        program: "second.exe".to_string(),
        ..CommandSpec::default()
    });
    assert_eq!(second.status, Some(2));
    assert_eq!(second.stdout, b"second".to_vec());
    let third = runner.run(&CommandSpec {
        program: "third.exe".to_string(),
        ..CommandSpec::default()
    });
    assert_eq!(third.status, None);
    assert!(
        third
            .error
            .unwrap_or_default()
            .contains("no scripted response")
    );
    let calls = runner.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].program, "first.exe");
    assert_eq!(calls[0].args, vec!["a".to_string()]);
    assert_eq!(calls[0].stdin, Some(b"in".to_vec()));
    assert_eq!(calls[0].timeout_ms, 10);
    assert!(calls[0].windows_hide);
    assert_eq!(calls[1].program, "second.exe");
    assert_eq!(calls[2].program, "third.exe");
}

#[cfg(windows)]
#[test]
fn l07_system_runner_exit_status_and_hide_flag() {
    let visible = SYSTEM_RUNNER.run(&CommandSpec {
        program: "cmd.exe".to_string(),
        args: vec!["/C".to_string(), "exit".to_string(), "3".to_string()],
        stdin: None,
        timeout_ms: 5000,
        windows_hide: false,
    });
    assert_eq!(visible.status, Some(3));
    assert!(!visible.timed_out);
    assert_eq!(visible.error, None);

    let hidden = SystemRunner.run(&CommandSpec {
        program: "cmd.exe".to_string(),
        args: vec!["/C".to_string(), "exit".to_string(), "0".to_string()],
        stdin: None,
        timeout_ms: 5000,
        windows_hide: true,
    });
    assert_eq!(hidden.status, Some(0));
    assert!(!hidden.timed_out);
    assert_eq!(hidden.error, None);
}

#[cfg(windows)]
#[test]
fn l07_system_runner_stdin_to_stdout() {
    let out = SYSTEM_RUNNER.run(&CommandSpec {
        program: "cmd.exe".to_string(),
        args: vec!["/C".to_string(), "more".to_string()],
        stdin: Some(b"hello l07\nother line\n".to_vec()),
        timeout_ms: 5000,
        windows_hide: true,
    });
    assert_eq!(
        out.status,
        Some(0),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("hello l07"), "stdout={stdout:?}");
    assert!(stdout.contains("other line"), "stdout={stdout:?}");
    assert_eq!(out.error, None);
    assert!(!out.timed_out);
}

#[cfg(windows)]
#[test]
fn l07_system_runner_timeout_kills_child() {
    let started = Instant::now();
    let out = SYSTEM_RUNNER.run(&CommandSpec {
        program: "ping".to_string(),
        args: vec!["-n".to_string(), "6".to_string(), "127.0.0.1".to_string()],
        stdin: None,
        timeout_ms: 100,
        windows_hide: true,
    });
    let elapsed = started.elapsed();
    assert!(out.timed_out, "out={out:?}");
    assert_eq!(out.status, None);
    assert_eq!(out.error.as_deref(), Some("spawnSync ping ETIMEDOUT"));
    // ping -n 6 would run about five seconds; the 100ms timeout must kill it promptly.
    assert!(elapsed.as_millis() < 4000, "elapsed={elapsed:?}");
}

#[test]
fn l07_system_runner_spawn_failure_is_reported_not_panicked() {
    let out = SYSTEM_RUNNER.run(&CommandSpec {
        program: "lh-l07-no-such-program-5f1c.exe".to_string(),
        args: Vec::new(),
        stdin: None,
        timeout_ms: 5000,
        windows_hide: false,
    });
    assert_eq!(out.status, None);
    assert!(!out.timed_out);
    assert!(out.error.is_some_and(|error| !error.is_empty()));
    assert!(out.stdout.is_empty());
    assert!(out.stderr.is_empty());
}

#[test]
fn l07_command_output_defaults_are_neutral() {
    let out = CommandOutput::default();
    assert_eq!(out.status, None);
    assert!(out.stdout.is_empty());
    assert!(out.stderr.is_empty());
    assert_eq!(out.error, None);
    assert!(!out.timed_out);
}
