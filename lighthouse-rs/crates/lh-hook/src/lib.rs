//! Lighthouse hook implementation library (context-guard.mjs 2.8.0, 11 channels).
//!
//! `run_process` is the formal production entry for `lighthouse-tool hook <channel>` and
//! reads no test override environment variables. `run_hook` is the deterministic library
//! entry (injected clock, no stdin/stdout/exit, no test panic injection). Test-only explicit
//! injection lives in `run_process_with_timeout_and_panic` / `run_hook_test_inject` and is
//! wired solely by the `hook-harness` test binary.

pub mod gov_steer;
mod guard;
pub mod l15_guard;
pub mod l15_http;
mod messages;

use std::any::Any;
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use lh_core::log::log;
use lh_core::paths::Paths;
use lh_core::time_util::now_ms as current_time_ms;
use serde_json::{Map, Value};

/// Matches `kimi.plugin.json` "timeout": 10 on all eleven hook channels.
pub const HOOK_TIMEOUT_SECS: u64 = 10;
/// Node `readStdin` fallback `setTimeout(finish, 10000)` (context-guard.mjs:36).
pub const STDIN_DEADLINE_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookOutcome {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl HookOutcome {
    pub fn ok() -> Self {
        Self {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdinRead {
    pub bytes: Vec<u8>,
    pub timed_out: bool,
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "internal panic".to_string()
    }
}

/// Reads `reader` to EOF with a total deadline. A read error counts as EOF (Node's
/// `stdin.on('error', finish)`); hitting the deadline reports `timed_out = true` with no bytes.
pub fn read_stdin_with_deadline<R: Read + Send + 'static>(
    mut reader: R,
    deadline_ms: u64,
) -> StdinRead {
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    thread::spawn(move || {
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        let _ = tx.send(buf);
    });
    match rx.recv_timeout(Duration::from_millis(deadline_ms)) {
        Ok(bytes) => StdinRead {
            bytes,
            timed_out: false,
        },
        Err(RecvTimeoutError::Timeout) => StdinRead {
            bytes: Vec::new(),
            timed_out: true,
        },
        Err(RecvTimeoutError::Disconnected) => StdinRead {
            bytes: Vec::new(),
            timed_out: false,
        },
    }
}

fn parse_payload(bytes: &[u8]) -> Value {
    if bytes.is_empty() {
        return Value::Object(Map::new());
    }
    serde_json::from_slice::<Value>(bytes).unwrap_or_else(|_| Value::Object(Map::new()))
}

fn handle_stdin_read_opts(
    channel: &str,
    read: StdinRead,
    paths: &Paths,
    now_ms: i64,
    force_panic: bool,
) -> HookOutcome {
    let payload = if read.timed_out {
        log(paths, &format!("stdin-timeout {}", channel));
        Value::Object(Map::new())
    } else {
        parse_payload(&read.bytes)
    };
    run_hook_catching(channel, &payload, paths, now_ms, force_panic)
}

/// Applies a completed stdin read: a timed-out read is "no input" (`{}`) plus a
/// `stdin-timeout <channel>` log line, then runs `run_hook` with no test injection.
pub fn handle_stdin_read(
    channel: &str,
    read: StdinRead,
    paths: &Paths,
    now_ms: i64,
) -> HookOutcome {
    handle_stdin_read_opts(channel, read, paths, now_ms, false)
}

fn run_hook_catching(
    channel: &str,
    payload: &Value,
    paths: &Paths,
    now_ms: i64,
    force_panic: bool,
) -> HookOutcome {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if force_panic {
            panic!("injected panic for test");
        }
        guard::run_hook_inner(channel, payload, paths, now_ms)
    }));
    match outcome {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(err)) => {
            log(paths, &format!("guard error: {}", err.message()));
            HookOutcome::ok()
        }
        Err(payload) => {
            log(paths, &format!("guard error: {}", panic_message(payload)));
            HookOutcome::ok()
        }
    }
}

/// Deterministic library entry: runs one hook channel against `paths` at injected `now_ms`.
/// Never exits the process, never touches stdin/stdout/stderr, never injects test panics;
/// panics and error paths are turned into a `guard error: <message>` log and exit 0.
pub fn run_hook(channel: &str, payload: &Value, paths: &Paths, now_ms: i64) -> HookOutcome {
    run_hook_catching(channel, payload, paths, now_ms, false)
}

/// Test-only explicit panic injection; production `run_hook`/`run_process` never pass true.
#[doc(hidden)]
pub fn run_hook_test_inject(
    channel: &str,
    payload: &Value,
    paths: &Paths,
    now_ms: i64,
    force_panic: bool,
) -> HookOutcome {
    run_hook_catching(channel, payload, paths, now_ms, force_panic)
}

/// Watchdog fires after `(timeout - 1)s` (09 §4.4.2: the 1 s lead is the race margin).
pub fn watchdog_delay_secs(timeout_secs: u64) -> u64 {
    timeout_secs.saturating_sub(1)
}

fn start_watchdog(paths: &Paths, channel: &str, timeout_secs: u64) {
    let delay = Duration::from_secs(watchdog_delay_secs(timeout_secs));
    let paths = paths.clone();
    let channel = channel.to_string();
    thread::spawn(move || {
        thread::sleep(delay);
        log(
            &paths,
            &format!("hook-timeout {} {}s", channel, timeout_secs),
        );
        std::process::exit(0);
    });
}

fn write_outputs(outcome: &HookOutcome) {
    if !outcome.stdout.is_empty() {
        let mut out = std::io::stdout();
        let _ = out.write_all(outcome.stdout.as_bytes());
        let _ = out.flush();
    }
    if !outcome.stderr.is_empty() {
        let mut err = std::io::stderr();
        let _ = err.write_all(outcome.stderr.as_bytes());
        let _ = err.flush();
    }
}

/// Formal production process entry for one hook channel: fixed `HOOK_TIMEOUT_SECS` timeout
/// and no panic injection, never reads test override env vars. Returns 0 allow / 2 block.
pub fn run_process(channel: &str) -> i32 {
    run_process_with_timeout_and_panic(channel, HOOK_TIMEOUT_SECS, false)
}

/// Process-level body parameterized by explicit timeout and panic flag for the test-only
/// `hook-harness` binary. Wraps everything in `catch_unwind`, installs a silent panic hook,
/// and starts the fail-open watchdog.
#[doc(hidden)]
pub fn run_process_with_timeout_and_panic(
    channel: &str,
    timeout_secs: u64,
    force_panic: bool,
) -> i32 {
    let channel = if channel.is_empty() {
        "unknown"
    } else {
        channel
    };
    let paths = Paths::from_env();
    std::panic::set_hook(Box::new(|_info| {}));
    start_watchdog(&paths, channel, timeout_secs);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let stdin = std::io::stdin();
        let read = read_stdin_with_deadline(stdin, STDIN_DEADLINE_MS);
        handle_stdin_read_opts(channel, read, &paths, current_time_ms(), force_panic)
    }));
    match outcome {
        Ok(outcome) => {
            write_outputs(&outcome);
            outcome.exit_code
        }
        Err(payload) => {
            log(&paths, &format!("guard error: {}", panic_message(payload)));
            0
        }
    }
}
