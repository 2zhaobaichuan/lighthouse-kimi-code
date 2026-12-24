mod support;

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::*;

fn has_log(home: &TempHome, exact: &str) -> bool {
    log_messages(home).iter().any(|m| m == exact)
}

// F1: watchdog fires at (timeout-1)s, logs hook-timeout, exits 0, stdout/stderr empty.
#[test]
fn f1_watchdog_timeout_fails_open() {
    assert_eq!(lh_hook::HOOK_TIMEOUT_SECS, 10);
    assert_eq!(lh_hook::watchdog_delay_secs(10), 9);
    assert_eq!(lh_hook::watchdog_delay_secs(lh_hook::HOOK_TIMEOUT_SECS), 9);

    let home = basic_home("f1");
    let mut child = home.spawn_hook("heartbeat", &[("LIGHTHOUSE_HOOK_TIMEOUT_SECS", "2")]);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break Some(status);
        }
        if started.elapsed() > Duration::from_secs(6) {
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let elapsed = started.elapsed();
    let status = status.expect("watchdog did not terminate the process");
    // stdin pipe is still open here; now collect output and reap.
    let output = child.wait_with_output().expect("wait_with_output");
    assert_eq!(status.code(), Some(0), "exit code");
    assert!(
        output.stdout.is_empty(),
        "stdout={:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        output.stderr.is_empty(),
        "stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        elapsed >= Duration::from_millis(800),
        "watchdog fired too early: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "watchdog fired too late: {elapsed:?}"
    );
    let log = home.monitor_log();
    assert!(log.contains("hook-timeout heartbeat 2s"), "log={log}");

    // Invalid override values fall back to the 10s default (a quick run completes normally).
    let project = project_dir(&home);
    let sid = "session_f1_fallback";
    mk_session(&home, sid, &project, Some(60000));
    let quick = home.run_hook_env(
        "heartbeat",
        &json!({"session_id": sid}),
        &[("LIGHTHOUSE_HOOK_TIMEOUT_SECS", "0")],
    );
    assert_eq!(quick.status, 0);
    assert!(
        has_log(&home, &format!("heartbeat {sid} 60%")),
        "log={:?}",
        log_messages(&home)
    );
}

// F2 + F3: empty stdin, {}, broken JSON, null and non-object payloads all fail open as
// "missing session_id" with nothing written to state.
#[test]
fn f2_f3_empty_bad_json_and_null_are_no_input() {
    let home = basic_home("f23");
    let cases: Vec<&[u8]> = vec![
        b"",
        b"{}",
        b"{\"session_id\":",
        b"null",
        b"[]",
        b"\"just a string\"",
    ];
    for input in &cases {
        let out = home.run_hook_raw("user-prompt-submit", input, &[]);
        assert_eq!(out.status, 0, "input={:?}", String::from_utf8_lossy(input));
        assert!(
            out.stdout.is_empty() && out.stderr.is_empty(),
            "input={:?} stdout={} stderr={}",
            String::from_utf8_lossy(input),
            out.stdout,
            out.stderr
        );
    }
    let messages = log_messages(&home);
    let expected = "guard: missing session_id user-prompt-submit";
    assert_eq!(
        messages.iter().filter(|m| *m == expected).count(),
        cases.len(),
        "log={messages:?}"
    );
    assert!(!home.state_path().exists(), "state must stay untouched");
}

// F4: LIGHTHOUSE_HOOK_FORCE_PANIC=1 -> caught, logged, exit 0, no stdout/stderr noise.
#[test]
fn f4_forced_panic_is_caught_and_logged() {
    let home = basic_home("f4");
    let out = home.run_hook_env(
        "user-prompt-submit",
        &json!({"session_id": "sid"}),
        &[("LIGHTHOUSE_HOOK_FORCE_PANIC", "1")],
    );
    assert_eq!(out.status, 0);
    assert!(out.stdout.is_empty());
    assert!(out.stderr.is_empty(), "stderr={}", out.stderr);
    assert!(
        has_log(&home, "guard error: injected panic for test"),
        "log={:?}",
        log_messages(&home)
    );
    assert!(
        !home.state_path().exists(),
        "panic path must not write state"
    );
}

// F5: running subagent skips agent-scoped channels; main-window channels still run.
#[test]
fn f5_subagent_running_skips_agent_channels() {
    let home = basic_home("f5");
    let project = project_dir(&home);
    let sid = "session_f5";
    mk_session(&home, sid, &project, Some(60000));
    let _ = home.run_hook(
        "subagent-start",
        &json!({"session_id": sid, "agentName": "agent-77"}),
    );

    let stop = home.run_hook("stop", &json!({"session_id": sid}));
    assert_eq!(stop.status, 0);
    assert!(stop.stdout.is_empty() && stop.stderr.is_empty());
    assert!(
        has_log(
            &home,
            &format!("skip stop {sid} subagent running: agent-77")
        ),
        "log={:?}",
        log_messages(&home)
    );
    let st = home.state();
    assert_eq!(
        st.sessions
            .get(sid)
            .unwrap()
            .alerts
            .get("last_stop_block_at"),
        Some(&json!(0)),
        "stop under subagent must not write last_stop_block_at"
    );

    let skipped: Vec<(&str, Value)> = vec![
        ("post-tool-use", json!({"session_id": sid})),
        ("pre-compact", json!({"session_id": sid, "tokenCount": 5})),
        (
            "post-compact",
            json!({"session_id": sid, "estimatedTokenCount": 5}),
        ),
    ];
    for (channel, payload) in &skipped {
        let out = home.run_hook(channel, payload);
        assert_eq!(out.status, 0, "{channel}");
        assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{channel}");
        assert!(
            has_log(
                &home,
                &format!("skip {channel} {sid} subagent running: agent-77")
            ),
            "log={:?}",
            log_messages(&home)
        );
    }
    let st2 = home.state();
    let sess2 = st2.sessions.get(sid).unwrap();
    assert_eq!(
        sess2.get_extra("compaction_pending"),
        None,
        "pre-compact was skipped"
    );
    assert_eq!(
        sess2.extra.get("pre_compact_at"),
        None,
        "pre-compact was skipped"
    );

    let hb = home.run_hook("heartbeat", &json!({"session_id": sid}));
    assert_eq!(hb.status, 0);
    assert!(
        has_log(&home, &format!("heartbeat {sid} 60%")),
        "log={:?}",
        log_messages(&home)
    );
    let up = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        up.stdout.contains(&format!("本窗口 session_id={sid}")),
        "stdout={}",
        up.stdout
    );
    let ss = home.run_hook("session-start", &json!({"session_id": sid}));
    assert_eq!(ss.status, 0);
    assert!(
        has_log(&home, &format!("session-start {sid} {project}")),
        "log={:?}",
        log_messages(&home)
    );
    let se = home.run_hook("session-end", &json!({"session_id": sid}));
    assert_eq!(se.status, 0);
    assert!(
        has_log(&home, &format!("session-end {sid}")),
        "log={:?}",
        log_messages(&home)
    );
}

// F6: every-turn 20s anti-flood -> 2 / 0 / 2.
#[test]
fn f6_twenty_second_throttle_three_step() {
    let home = basic_home("f6");
    let project = project_dir(&home);
    let sid = "session_f6";
    mk_session(&home, sid, &project, Some(60000));
    home.write_config(&json!({"launch": "none", "enforce": "every-turn"}));
    let _ = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));

    let first = home.run_hook("stop", &json!({"session_id": sid}));
    let second = home.run_hook("stop", &json!({"session_id": sid}));
    home.update_state(|s| {
        s.sessions
            .get_mut(sid)
            .unwrap()
            .alerts
            .set("last_stop_block_at", now_ms() - 30000);
    });
    let third = home.run_hook("stop", &json!({"session_id": sid}));
    assert_eq!([first.status, second.status, third.status], [2, 0, 2]);
    assert!(
        first.stderr.contains("【必须换窗，不能直接结束】"),
        "first stderr={}",
        first.stderr
    );
    assert!(
        third.stderr.contains("【必须换窗，不能直接结束】"),
        "third stderr={}",
        third.stderr
    );
    assert!(second.stderr.is_empty());
}

struct SlowReader {
    delay: Duration,
}

impl Read for SlowReader {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        std::thread::sleep(self.delay);
        Ok(0)
    }
}

// F7: library-level stdin deadline -> timed_out, then handled as no input.
#[test]
fn f7_stdin_deadline_library_level() {
    let started = Instant::now();
    let read = lh_hook::read_stdin_with_deadline(
        SlowReader {
            delay: Duration::from_millis(800),
        },
        100,
    );
    let elapsed = started.elapsed();
    assert!(read.timed_out, "must report timed_out");
    assert!(read.bytes.is_empty());
    assert!(
        elapsed < Duration::from_millis(600),
        "must return at deadline, elapsed={elapsed:?}"
    );
    let home = basic_home("f7");
    let outcome = lh_hook::handle_stdin_read("user-prompt-submit", read, &home.paths(), now_ms());
    assert_eq!(outcome.exit_code, 0);
    assert!(outcome.stdout.is_empty() && outcome.stderr.is_empty());
    let messages = log_messages(&home);
    assert!(
        messages
            .iter()
            .any(|m| m == "stdin-timeout user-prompt-submit"),
        "log={messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m == "guard: missing session_id user-prompt-submit"),
        "log={messages:?}"
    );
    assert!(!home.state_path().exists());
}

// F8: state lock held by a live PID -> fail-open, no state writes, lock-timeout log.
#[test]
fn f8_state_lock_timeout_fails_open() {
    let home = basic_home("f8");
    let project = project_dir(&home);
    let sid = "session_f8";
    mk_session(&home, sid, &project, Some(60000));
    home.write_config(&json!({"launch": "none", "state_lock_timeout_ms": 100}));
    std::fs::write(
        home.lock_path(),
        json!({"pid": std::process::id(), "at": now_ms(), "owner": "x"}).to_string(),
    )
    .expect("write lock");

    let started = Instant::now();
    let out = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    let elapsed = started.elapsed();
    assert_eq!(out.status, 0);
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(
        !home.state_path().exists(),
        "locked run must not write state"
    );
    assert!(
        home.monitor_log()
            .contains("state lock timeout; skip update"),
        "log={}",
        home.monitor_log()
    );
    assert!(
        elapsed >= Duration::from_millis(80),
        "should wait for the configured lock timeout, elapsed={elapsed:?}"
    );

    let hb = home.run_hook("heartbeat", &json!({"session_id": sid}));
    assert_eq!(hb.status, 0);
    assert!(hb.stdout.is_empty() && hb.stderr.is_empty());
    let _ = std::fs::remove_file(home.lock_path());
}

// F9: multibyte UTF-8 session_id, byte-chunked pipe write matches a single write,
// JSON without trailing newline parses to EOF, half-written JSON at EOF -> no input.
#[test]
fn f9_multibyte_utf8_chunked_stdin_and_eof_semantics() {
    let sid = "会话_测试_session";
    let input = serde_json::to_vec(&json!({"session_id": sid})).expect("json");

    let home_single = basic_home("f9single");
    let project_single = project_dir(&home_single);
    mk_session(&home_single, sid, &project_single, Some(60000));
    let single = home_single.run_hook_raw("user-prompt-submit", &input, &[]);
    assert_eq!(single.status, 0);
    assert!(
        single.stdout.contains(&format!("本窗口 session_id={sid}")),
        "stdout={}",
        single.stdout
    );
    assert!(
        single.stdout.contains("内容已经太多（60%）"),
        "stdout={}",
        single.stdout
    );

    let home_chunked = basic_home("f9chunked");
    let project_chunked = project_dir(&home_chunked);
    mk_session(&home_chunked, sid, &project_chunked, Some(60000));
    let mut child = home_chunked.spawn_hook("user-prompt-submit", &[]);
    let cut = input
        .iter()
        .position(|b| *b >= 0x80)
        .expect("multibyte byte present")
        + 1;
    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(&input[..cut]).expect("chunk 1");
        stdin.flush().expect("flush 1");
        std::thread::sleep(Duration::from_millis(40));
        stdin.write_all(&input[cut..]).expect("chunk 2");
        stdin.flush().expect("flush 2");
    }
    let output = child.wait_with_output().expect("wait");
    let chunked_status = output.status.code().unwrap_or(-1);
    let chunked_stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let chunked_stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(chunked_status, 0);
    assert!(chunked_stderr.is_empty(), "stderr={chunked_stderr}");
    assert!(
        !chunked_stdout.contains('\u{FFFD}'),
        "replacement char in stdout"
    );

    let normalize = |text: &str, home: &TempHome| text.replace(&home.s(), "<HOME>");
    assert_eq!(
        normalize(&chunked_stdout, &home_chunked),
        normalize(&single.stdout, &home_single),
        "chunked stdout must equal single-write stdout"
    );

    let home_noeol = basic_home("f9noeol");
    let project_noeol = project_dir(&home_noeol);
    mk_session(&home_noeol, sid, &project_noeol, Some(60000));
    let noeol = home_noeol.run_hook_raw("user-prompt-submit", &input, &[]);
    assert_eq!(noeol.status, 0);
    assert!(noeol.stdout.contains(&format!("本窗口 session_id={sid}")));
    assert_eq!(
        normalize(&noeol.stdout, &home_noeol),
        normalize(&single.stdout, &home_single)
    );

    let home_half = basic_home("f9half");
    let half = home_half.run_hook_raw("user-prompt-submit", b"{\"session_id\":", &[]);
    assert_eq!(half.status, 0);
    assert!(half.stdout.is_empty() && half.stderr.is_empty());
    assert!(
        has_log(&home_half, "guard: missing session_id user-prompt-submit"),
        "log={:?}",
        log_messages(&home_half)
    );
}
