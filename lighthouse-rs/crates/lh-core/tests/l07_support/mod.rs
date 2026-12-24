#![allow(dead_code)]

//! L07 test support: a no-clipboard `SwitchRuntime` wrapper for existing in-process switch
//! tests and a scripted `FakeRunner` for clipboard / cli-launch / switch tests. Nothing here
//! touches the real clipboard, runs clip.exe or starts a window.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::Paths;
use lh_core::process::{CommandOutput, CommandSpec, Platform, Runner};
use lh_core::tools::switch::{SwitchRuntime, tool_request_window_switch_with};
use serde_json::Value;

/// Drop-in replacement for `lh_core::tool_request_window_switch(paths, args)` used by the
/// existing in-process switch tests: same signature, clipboard disabled, everything else at
/// production defaults, so no test ever writes to the real clipboard.
pub fn tool_request_window_switch(paths: &Paths, args: &Value) -> lh_core::Result<Value> {
    let runtime = no_clipboard_runtime();
    tool_request_window_switch_with(paths, args, &runtime)
}

pub fn no_clipboard_runtime() -> SwitchRuntime<'static> {
    let mut runtime = SwitchRuntime::production();
    runtime.clipboard_disabled = true;
    runtime
}

pub fn runtime<'a>(
    platform: Platform,
    runner: &'a dyn Runner,
    clipboard_disabled: bool,
) -> SwitchRuntime<'a> {
    SwitchRuntime {
        platform,
        runner,
        clip_command: "clip.exe",
        clipboard_disabled,
    }
}

/// Scripted runner: records every call in order and pops the next scripted output.
pub struct FakeRunner {
    script: Mutex<VecDeque<CommandOutput>>,
    calls: Mutex<Vec<CommandSpec>>,
}

impl FakeRunner {
    pub fn new(script: Vec<CommandOutput>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn calls(&self) -> Vec<CommandSpec> {
        self.calls.lock().expect("calls lock").clone()
    }
}

impl Runner for FakeRunner {
    fn run(&self, spec: &CommandSpec) -> CommandOutput {
        self.calls.lock().expect("calls lock").push(spec.clone());
        self.script
            .lock()
            .expect("script lock")
            .pop_front()
            .unwrap_or_else(|| CommandOutput {
                status: None,
                stdout: Vec::new(),
                stderr: Vec::new(),
                error: Some("FakeRunner: no scripted response".to_string()),
                timed_out: false,
            })
    }
}

pub fn ok_status() -> CommandOutput {
    CommandOutput {
        status: Some(0),
        ..CommandOutput::default()
    }
}

pub fn status_only(status: i32) -> CommandOutput {
    CommandOutput {
        status: Some(status),
        ..CommandOutput::default()
    }
}

pub fn with_stderr(status: Option<i32>, stderr: &str) -> CommandOutput {
    CommandOutput {
        status,
        stderr: stderr.as_bytes().to_vec(),
        ..CommandOutput::default()
    }
}

pub fn with_stdout(status: Option<i32>, stdout: &str) -> CommandOutput {
    CommandOutput {
        status,
        stdout: stdout.as_bytes().to_vec(),
        ..CommandOutput::default()
    }
}

pub fn timed_out(program: &str) -> CommandOutput {
    CommandOutput {
        status: None,
        timed_out: true,
        error: Some(format!("spawnSync {program} ETIMEDOUT")),
        ..CommandOutput::default()
    }
}

pub fn spawn_error(message: &str) -> CommandOutput {
    CommandOutput {
        status: None,
        error: Some(message.to_string()),
        ..CommandOutput::default()
    }
}

/// UTF-16LE without BOM (Node `Buffer.from(text, 'utf16le')`).
pub fn utf16le(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect()
}

pub fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .collect();
    String::from_utf16_lossy(&units)
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("lh-l07-{tag}-{}-{stamp}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn paths(&self) -> Paths {
        Paths::new(&self.path)
    }

    pub fn log_text(&self) -> String {
        std::fs::read_to_string(self.path.join("lighthouse").join("monitor.log"))
            .unwrap_or_default()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
