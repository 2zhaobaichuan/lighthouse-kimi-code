mod support;

use std::io::{Cursor, Read};
use std::time::{Duration, Instant};

use serde_json::json;
use support::*;

struct SlowReader {
    delay: Duration,
    data: Vec<u8>,
    sent: bool,
}

impl Read for SlowReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.sent {
            return Ok(0);
        }
        std::thread::sleep(self.delay);
        let n = self.data.len().min(buf.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.sent = true;
        Ok(n)
    }
}

struct ErrorAfterData {
    data: Option<Vec<u8>>,
}

impl Read for ErrorAfterData {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.data.take() {
            Some(data) => {
                let n = data.len().min(buf.len());
                buf[..n].copy_from_slice(&data[..n]);
                Ok(n)
            }
            None => Err(std::io::Error::other("boom")),
        }
    }
}

#[test]
fn run_hook_library_entry_missing_session_and_outcomes() {
    let home = basic_home("libapi");
    let paths = home.paths();
    let missing = lh_hook::run_hook("mystery", &json!({}), &paths, now_ms());
    assert_eq!(missing, lh_hook::HookOutcome::ok());
    assert!(
        log_messages(&home)
            .iter()
            .any(|m| m == "guard: missing session_id mystery")
    );

    let project = project_dir(&home);
    let sid = "session_libapi";
    mk_session(&home, sid, &project, Some(60000));
    let outcome = lh_hook::run_hook(
        "user-prompt-submit",
        &json!({"session_id": sid}),
        &paths,
        now_ms(),
    );
    assert_eq!(outcome.exit_code, 0);
    assert!(outcome.stderr.is_empty());
    assert!(outcome.stdout.contains(&format!("本窗口 session_id={sid}")));
    assert!(outcome.stdout.ends_with('\n'));

    let stop = lh_hook::run_hook("stop", &json!({"session_id": sid}), &paths, now_ms());
    assert_eq!(stop.exit_code, 2);
    assert!(stop.stdout.is_empty());
    assert!(!stop.stderr.is_empty() && stop.stderr.ends_with('\n'));
    assert!(stop.stderr.contains("【必须换窗，不能直接结束】"));
}

#[test]
fn read_stdin_with_deadline_handles_eof_timeout_and_errors() {
    let read = lh_hook::read_stdin_with_deadline(Cursor::new(b"{\"a\":1}".to_vec()), 1000);
    assert!(!read.timed_out);
    assert_eq!(read.bytes, b"{\"a\":1}".to_vec());

    let empty = lh_hook::read_stdin_with_deadline(Cursor::new(Vec::new()), 1000);
    assert!(!empty.timed_out);
    assert!(empty.bytes.is_empty());

    let err = lh_hook::read_stdin_with_deadline(
        ErrorAfterData {
            data: Some(b"partial".to_vec()),
        },
        1000,
    );
    assert!(!err.timed_out, "read error counts as EOF");
    assert_eq!(err.bytes, b"partial".to_vec());

    let started = Instant::now();
    let slow = lh_hook::read_stdin_with_deadline(
        SlowReader {
            delay: Duration::from_millis(800),
            data: b"{\"session_id\":\"x\"}".to_vec(),
            sent: false,
        },
        100,
    );
    let elapsed = started.elapsed();
    assert!(slow.timed_out, "slow reader must time out");
    assert!(
        slow.bytes.is_empty(),
        "timed-out partial bytes are discarded"
    );
    assert!(
        elapsed < Duration::from_millis(600),
        "deadline should return promptly: {elapsed:?}"
    );

    let home = basic_home("libtimeout");
    let outcome = lh_hook::handle_stdin_read("stop", slow, &home.paths(), now_ms());
    assert_eq!(outcome.exit_code, 0);
    assert!(outcome.stdout.is_empty() && outcome.stderr.is_empty());
    let messages = log_messages(&home);
    assert!(
        messages.iter().any(|m| m == "stdin-timeout stop"),
        "log={messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m == "guard: missing session_id stop"),
        "log={messages:?}"
    );
    assert!(!home.state_path().exists());
}

#[test]
fn handle_stdin_read_parses_json_payload() {
    let home = basic_home("libstdin");
    let project = project_dir(&home);
    let sid = "session_libstdin";
    mk_session(&home, sid, &project, Some(60000));
    let bytes = serde_json::to_vec(&json!({"session_id": sid})).expect("json");
    let outcome = lh_hook::handle_stdin_read(
        "user-prompt-submit",
        lh_hook::StdinRead {
            bytes,
            timed_out: false,
        },
        &home.paths(),
        now_ms(),
    );
    assert_eq!(outcome.exit_code, 0);
    assert!(outcome.stdout.contains(&format!("本窗口 session_id={sid}")));
    assert!(home.state().sessions.contains_key(sid));
}
