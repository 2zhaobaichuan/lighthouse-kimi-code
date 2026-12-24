//! Subprocess abstraction for the `spawnSync` calls in `setClipboard`, `findKimiExe` and
//! `launchKimiWindow` (lib.mjs:1414-1458, 1808-1845). Production uses `SystemRunner`; tests
//! inject a fake runner so no real clipboard or window is ever touched.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The Node `process.platform` branches used by the clipboard and cli-launch code:
/// `win32` → Windows, `darwin` → MacOs, everything else → Linux.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }
}

/// One `spawnSync(program, args, { input, timeout, windowsHide })` call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub stdin: Option<Vec<u8>>,
    pub timeout_ms: u64,
    pub windows_hide: bool,
}

/// The `r` result of `spawnSync`: `status` (`r.status`), raw `stdout`/`stderr` buffers,
/// `error.message` (`error`) and whether the timeout killed the child (`timed_out`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub error: Option<String>,
    pub timed_out: bool,
}

pub trait Runner {
    fn run(&self, spec: &CommandSpec) -> CommandOutput;
}

/// Real `std::process::Command` runner.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRunner;

pub static SYSTEM_RUNNER: SystemRunner = SystemRunner;

pub const PIPE_DRAIN_NORMAL_GRACE_MS: u64 = 2_000;
pub const PIPE_DRAIN_AFTER_KILL_GRACE_MS: u64 = 400;
pub const STDIN_JOIN_GRACE_MS: u64 = 300;

/// Bounded join for piped stdout/stderr reader threads under one shared deadline budget.
/// Unfinished handles are dropped (detached) so a grandchild holding a pipe cannot block forever.
pub fn join_readers_bounded(
    out: Option<std::thread::JoinHandle<Vec<u8>>>,
    err: Option<std::thread::JoinHandle<Vec<u8>>>,
    budget_ms: u64,
) -> (Vec<u8>, Vec<u8>) {
    let deadline = Instant::now() + Duration::from_millis(budget_ms);
    while out.as_ref().is_some_and(|h| !h.is_finished())
        || err.as_ref().is_some_and(|h| !h.is_finished())
    {
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let take = |h: Option<std::thread::JoinHandle<Vec<u8>>>| -> Vec<u8> {
        match h {
            Some(h) if h.is_finished() => h.join().unwrap_or_default(),
            Some(h) => {
                drop(h);
                Vec::new()
            }
            None => Vec::new(),
        }
    };
    (take(out), take(err))
}

/// Bounded join for a unit-returning thread (e.g. stdin writer) with one deadline budget.
pub fn join_unit_bounded(h: Option<std::thread::JoinHandle<()>>, budget_ms: u64) {
    let Some(h) = h else { return };
    let deadline = Instant::now() + Duration::from_millis(budget_ms);
    while !h.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    if h.is_finished() {
        let _ = h.join();
    } else {
        drop(h);
    }
}

impl Runner for SystemRunner {
    fn run(&self, spec: &CommandSpec) -> CommandOutput {
        run_system(spec)
    }
}

/// JS template interpolation of `r.status`: `Some(n)` → `n`, `None` → `null`.
pub(crate) fn status_str(status: Option<i32>) -> String {
    match status {
        Some(code) => code.to_string(),
        None => "null".to_string(),
    }
}

fn run_system(spec: &CommandSpec) -> CommandOutput {
    let mut command = Command::new(&spec.program);
    command.args(&spec.args);
    command.stdin(if spec.stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    #[cfg(windows)]
    if spec.windows_hide {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW (0x0800_0000): the Node `windowsHide: true` option.
        command.creation_flags(0x0800_0000);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return CommandOutput {
                status: None,
                stdout: Vec::new(),
                stderr: Vec::new(),
                error: Some(err.to_string()),
                timed_out: false,
            };
        }
    };
    // Concurrent stdin writer / stdout reader / stderr reader threads prevent pipe deadlocks
    // when either side fills its pipe buffer.
    let stdin_thread = child.stdin.take().map(|mut stdin| {
        let data = spec.stdin.clone();
        std::thread::spawn(move || {
            if let Some(data) = data {
                let _ = stdin.write_all(&data);
            }
            let _ = stdin.flush();
        })
    });
    let stdout_thread = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_thread = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        })
    });
    let deadline =
        (spec.timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(spec.timeout_ms));
    let mut timed_out = false;
    let mut wait_error: Option<String> = None;
    let mut status: Option<i32> = None;
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                status = exit.code();
                break;
            }
            Ok(None) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => {
                wait_error = Some(err.to_string());
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let had_wait_error = wait_error.is_some();
    let drain_budget = if timed_out || had_wait_error {
        PIPE_DRAIN_AFTER_KILL_GRACE_MS
    } else {
        PIPE_DRAIN_NORMAL_GRACE_MS
    };
    let (stdout, stderr) = join_readers_bounded(stdout_thread, stderr_thread, drain_budget);
    join_unit_bounded(stdin_thread, STDIN_JOIN_GRACE_MS);
    let error = if timed_out {
        Some(format!("spawnSync {} ETIMEDOUT", spec.program))
    } else {
        wait_error
    };
    CommandOutput {
        status: if timed_out { None } else { status },
        stdout,
        stderr,
        error,
        timed_out,
    }
}
