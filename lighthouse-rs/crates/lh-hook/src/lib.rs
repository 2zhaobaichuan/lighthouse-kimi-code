//! Lighthouse hook implementation library (context-guard.mjs 2.8.0, 11 channels).
//!
//! `run_process` is the formal production entry for `lighthouse-tool hook <channel>` and
//! reads no test override environment variables. `run_hook` is the deterministic library
//! entry (injected clock, no stdin/stdout/exit, no test panic injection). Test-only explicit
//! injection lives in `run_process_with_timeout_and_panic` / `run_hook_test_inject` and is
//! wired solely by the `hook-harness` test binary.

pub mod boss_req_steer;
pub mod gov_steer;
mod guard;
pub mod l15_guard;
pub mod l15_http;
mod messages;
pub mod subagent_wait;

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

fn hex4_value(b: &[u8]) -> Option<u16> {
    if b.len() != 4 {
        return None;
    }
    u16::from_str_radix(std::str::from_utf8(b).ok()?, 16).ok()
}

/// Replaces lone `\uD800`–`\uDFFF` escapes with `\uFFFD` while preserving valid UTF-16 surrogate
/// pairs and every other escape byte sequence unchanged. Used only after a first strict
/// `serde_json` parse failed (e.g. host sliced a surrogate pair at 2000 UTF-16 code units).
fn repair_lone_surrogate_escapes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'u' {
                if i + 6 <= bytes.len()
                    && let Some(u) = hex4_value(&bytes[i + 2..i + 6])
                {
                    if (0xD800..=0xDBFF).contains(&u) {
                        if i + 12 <= bytes.len()
                            && bytes[i + 6] == b'\\'
                            && bytes[i + 7] == b'u'
                            && let Some(lo) = hex4_value(&bytes[i + 8..i + 12])
                            && (0xDC00..=0xDFFF).contains(&lo)
                        {
                            out.extend_from_slice(&bytes[i..i + 12]);
                            i += 12;
                            continue;
                        }
                        out.extend_from_slice(b"\\uFFFD");
                        i += 6;
                        continue;
                    } else if (0xDC00..=0xDFFF).contains(&u) {
                        out.extend_from_slice(b"\\uFFFD");
                        i += 6;
                        continue;
                    } else {
                        out.extend_from_slice(&bytes[i..i + 6]);
                        i += 6;
                        continue;
                    }
                }
                out.push(bytes[i]);
                out.push(bytes[i + 1]);
                i += 2;
                continue;
            } else if i + 1 < bytes.len() {
                out.push(bytes[i]);
                out.push(bytes[i + 1]);
                i += 2;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn parse_payload(bytes: &[u8]) -> Value {
    if bytes.is_empty() {
        return Value::Object(Map::new());
    }
    if let Ok(v) = serde_json::from_slice::<Value>(bytes) {
        return v;
    }
    let repaired = repair_lone_surrogate_escapes(bytes);
    serde_json::from_slice::<Value>(&repaired).unwrap_or_else(|_| Value::Object(Map::new()))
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

/// Base names mirrored from `caller.rs`'s private `PROTECTED_TOOL_BASES` (R10 boundary forbids
/// editing `caller.rs` code); matching semantics come from `caller.rs`'s public single function
/// `hook_tool_matches_base` (exact server + truncated-prefix rules identical to Pre proof writes).
const PROTECTED_PRE_BASES: [&str; 5] = [
    "request_window_switch",
    "adopt_handoff",
    "defer_handoff",
    "record_continuation_directive",
    "record_intent_review",
];

fn is_protected_pre_tool_name(tool_name: &str) -> bool {
    PROTECTED_PRE_BASES
        .iter()
        .any(|base| lh_core::caller::hook_tool_matches_base(tool_name, base))
}

fn is_protected_pre_payload(channel: &str, payload: &Value) -> bool {
    if channel != "pre-tool-use" {
        return false;
    }
    ["tool_name", "toolName"]
        .iter()
        .filter_map(|k| payload.get(*k).and_then(Value::as_str))
        .next()
        .map(is_protected_pre_tool_name)
        .unwrap_or(false)
}

/// Pure decision for watchdog/panic fallback exit codes: protected Pre fail-closed exit 2
/// (blocks unrecorded protected tool execution); non-protected Pre / other channels stay 0.
fn guard_fail_closed_exit_code(channel: &str, is_protected_pre: bool) -> i32 {
    if channel == "pre-tool-use" && is_protected_pre {
        2
    } else {
        0
    }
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
        Err(panic_err) => {
            log(paths, &format!("guard error: {}", panic_message(panic_err)));
            let code =
                guard_fail_closed_exit_code(channel, is_protected_pre_payload(channel, payload));
            if code == 2 {
                HookOutcome {
                    exit_code: 2,
                    stdout: String::new(),
                    stderr: "来源凭据保护异常（Pre 处理 panic），为防无凭据执行已安全拦截本次受保护工具。\n"
                        .to_string(),
                }
            } else {
                HookOutcome::ok()
            }
        }
    }
}

/// Deterministic library entry: runs one hook channel against `paths` at injected `now_ms`.
/// Never exits the process, never touches stdin/stdout/stderr, never injects test panics;
/// non-protected panics/errors are turned into a `guard error: <message>` log and exit 0;
/// protected-tool Pre panics fail closed with exit 2 (empty stdout) and zero proof writes.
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

fn start_watchdog(
    paths: &Paths,
    channel: &str,
    timeout_secs: u64,
    protected_pre: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let delay = Duration::from_secs(watchdog_delay_secs(timeout_secs));
    let paths = paths.clone();
    let channel = channel.to_string();
    thread::spawn(move || {
        thread::sleep(delay);
        log(
            &paths,
            &format!("hook-timeout {} {}s", channel, timeout_secs),
        );
        let exit_code = guard_fail_closed_exit_code(
            &channel,
            protected_pre.load(std::sync::atomic::Ordering::SeqCst),
        );
        std::process::exit(exit_code);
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
/// and starts a watchdog that fails open (exit 0) for non-protected channels/tools or before
/// payload/tool_name is parsed, and fails closed (exit 2) once a protected-tool Pre payload
/// has been parsed and is being dispatched.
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
    let protected_pre = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    start_watchdog(
        &paths,
        channel,
        timeout_secs,
        std::sync::Arc::clone(&protected_pre),
    );
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let stdin = std::io::stdin();
        let read = read_stdin_with_deadline(stdin, STDIN_DEADLINE_MS);
        if read.timed_out {
            log(&paths, &format!("stdin-timeout {}", channel));
            run_hook_catching(
                channel,
                &Value::Object(Map::new()),
                &paths,
                current_time_ms(),
                force_panic,
            )
        } else {
            let payload = parse_payload(&read.bytes);
            if is_protected_pre_payload(channel, &payload) {
                protected_pre.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            run_hook_catching(channel, &payload, &paths, current_time_ms(), force_panic)
        }
    }));
    match outcome {
        Ok(outcome) => {
            write_outputs(&outcome);
            outcome.exit_code
        }
        Err(panic_err) => {
            log(
                &paths,
                &format!("guard error: {}", panic_message(panic_err)),
            );
            guard_fail_closed_exit_code(
                channel,
                protected_pre.load(std::sync::atomic::Ordering::SeqCst),
            )
        }
    }
}

#[cfg(test)]
mod r10_o1_unit_tests {
    use super::*;

    #[test]
    fn r10_o1_watchdog_and_panic_exit_code_matrix() {
        assert_eq!(guard_fail_closed_exit_code("pre-tool-use", true), 2);
        assert_eq!(guard_fail_closed_exit_code("pre-tool-use", false), 0);
        assert_eq!(guard_fail_closed_exit_code("post-tool-use", true), 0);
        assert_eq!(guard_fail_closed_exit_code("user-prompt-submit", true), 0);
        assert_eq!(guard_fail_closed_exit_code("stop", true), 0);
        assert_eq!(guard_fail_closed_exit_code("session-start", true), 0);
    }

    #[test]
    fn r10_o1_protected_pre_tool_and_payload_detection_matrix() {
        for good in [
            "request_window_switch",
            "adopt_handoff",
            "defer_handoff",
            "record_continuation_directive",
            "record_intent_review",
            "mcp__lighthouse-assistant__defer_handoff",
            "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff",
            "mcp__lighthouse-assistant__request_wi_7e90185c",
            "mcp__lighthouse-assistant__record_co_-20324490",
            "mcp__lighthouse-assistant__record_in_-31e93e2c",
        ] {
            assert!(is_protected_pre_tool_name(good), "{good} must be protected");
        }
        for bad in [
            "Bash",
            "Write",
            "Read",
            "TaskOutput",
            "mcp__evil__defer_handoff",
        ] {
            assert!(
                !is_protected_pre_tool_name(bad),
                "{bad} must NOT be protected"
            );
        }
        let prot_payload = serde_json::json!({"session_id": "s1", "tool_name": "defer_handoff"});
        assert!(is_protected_pre_payload("pre-tool-use", &prot_payload));
        assert!(!is_protected_pre_payload("post-tool-use", &prot_payload));
        assert!(!is_protected_pre_payload(
            "pre-tool-use",
            &serde_json::json!({})
        ));
    }
}
