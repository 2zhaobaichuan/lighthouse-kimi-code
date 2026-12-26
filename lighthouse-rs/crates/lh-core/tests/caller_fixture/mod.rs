#![allow(dead_code)]

//! Shared R7 caller-provenance fixture matching the real host contract:
//! - PreToolUse stdin JSON has exactly 8 keys (`hook_event_name`, `session_id`, `cwd`,
//!   `client_type`, `session_title`, `tool_name`, `tool_input`, `tool_call_id`) and NEVER carries
//!   `transcript_path`/`agent_id`/`agent_name`.
//! - wire.jsonl `tool.call` records carry `event.toolCallId == Pre.tool_call_id`, `event.name == Pre.tool_name`,
//!   `event.args == Pre.tool_input`, and a distinct `event.uuid` (`uuid` is never used as provenance key).

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::Paths;
use serde_json::{Value, json};

static FIXTURE_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn next_seq() -> u64 {
    FIXTURE_SEQ.fetch_add(1, Ordering::Relaxed)
}

pub fn unique_tool_call_id() -> String {
    let n = next_seq();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("tool_{}_{}_{}", std::process::id(), nanos, n)
}

fn unique_uuid() -> String {
    let n = next_seq();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("uuid-{nanos:032x}-{n:016x}-{}", std::process::id())
}

pub fn default_cwd_for_home(home: &Path) -> String {
    home.join("project").to_string_lossy().to_string()
}

pub fn assert_real_pre_keys(payload: &Value) {
    let obj = payload.as_object().expect("Pre payload must be an object");
    assert!(
        obj.len() == 7 || obj.len() == 8,
        "real host PreToolUse payload must have 7 or 8 keys, got {obj:?}"
    );
    for k in [
        "hook_event_name",
        "session_id",
        "cwd",
        "client_type",
        "tool_name",
        "tool_input",
        "tool_call_id",
    ] {
        assert!(obj.contains_key(k), "Pre payload missing key {k}: {obj:?}");
    }
    if obj.len() == 8 {
        assert!(
            obj.contains_key("session_title"),
            "8-key Pre payload differs from 7 mandatory keys only by session_title: {obj:?}"
        );
    }
    for forbidden in [
        "transcript_path",
        "transcriptPath",
        "agent_id",
        "agentId",
        "agent_name",
        "agentName",
    ] {
        assert!(
            !obj.contains_key(forbidden),
            "real host PreToolUse payload never carries {forbidden}: {obj:?}"
        );
    }
}

pub fn real_pre_payload(
    session_id: &str,
    cwd: &str,
    tool_name: &str,
    input: &Value,
    tool_call_id: &str,
) -> Value {
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "session_id": session_id,
        "cwd": cwd,
        "client_type": "kimi_code_cli",
        "session_title": "test session",
        "tool_name": tool_name,
        "tool_input": input,
        "tool_call_id": tool_call_id,
    });
    assert_real_pre_keys(&payload);
    payload
}

/// Real-shaped non-error PostToolUse stdin payload: top-level `tool_call_id`, `tool_output`
/// (`full_output` sliced to the host's first 2000 UTF-16 code units unless `tool_output_override`
/// is given), never `transcript_path`/`agent_id`.
pub fn real_post_payload(
    session_id: &str,
    cwd: &str,
    tool_name: &str,
    input: &Value,
    tool_call_id: &str,
    tool_output: &str,
) -> Value {
    json!({
        "hook_event_name": "PostToolUse",
        "session_id": session_id,
        "cwd": cwd,
        "client_type": "kimi_code_cli",
        "session_title": "test session",
        "tool_name": tool_name,
        "tool_input": input,
        "tool_call_id": tool_call_id,
        "tool_output": tool_output,
    })
}

/// JS `toolOutputText(output).slice(0, 2000)` (UTF-16 code units) equivalent for text outputs.
pub fn host_tool_output_prefix(full_output: &str) -> String {
    let u: Vec<u16> = full_output.encode_utf16().take(2000).collect();
    String::from_utf16_lossy(&u)
}

/// Real-shaped wire `context.append_loop_event` / `tool.result` record (`event.toolCallId` and
/// `event.result.output`, matching host v2.10.0 wire structure).
pub fn wire_tool_result_record(
    agent_id: &str,
    tool_call_id: &str,
    output: Value,
    time_ms: i64,
) -> Value {
    json!({
        "type": "context.append_loop_event",
        "agentId": agent_id,
        "event": {
            "type": "tool.result",
            "parentUuid": unique_uuid(),
            "toolCallId": tool_call_id,
            "result": {
                "output": output,
                "durationMs": 12,
            },
        },
        "time": time_ms,
    })
}

pub fn append_wire_tool_result(
    wire_path: &Path,
    agent_id: &str,
    tool_call_id: &str,
    output: Value,
    time_ms: i64,
) {
    append_wire_line(
        wire_path,
        &wire_tool_result_record(agent_id, tool_call_id, output, time_ms),
    );
}

pub fn wire_line_count(wire_path: &Path) -> usize {
    std::fs::read_to_string(wire_path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count()
}

pub fn wire_tool_call_record(
    agent_id: &str,
    tool_name: &str,
    input: &Value,
    tool_call_id: &str,
    time_ms: i64,
) -> Value {
    let uuid = unique_uuid();
    assert_ne!(
        uuid, tool_call_id,
        "fixture uuid must differ from toolCallId"
    );
    json!({
        "type": "context.append_loop_event",
        "agentId": agent_id,
        "event": {
            "type": "tool.call",
            "uuid": uuid,
            "turnId": "0",
            "step": 1,
            "callIndex": 0,
            "toolCallId": tool_call_id,
            "name": tool_name,
            "args": input,
            "argsRaw": input.to_string(),
        },
        "time": time_ms,
    })
}

pub fn append_wire_line(wire_path: &Path, record: &Value) {
    if let Some(parent) = wire_path.parent() {
        std::fs::create_dir_all(parent).expect("create wire parent dir");
    }
    let mut handle = OpenOptions::new()
        .create(true)
        .append(true)
        .open(wire_path)
        .expect("open wire for append");
    handle
        .write_all(
            serde_json::to_string(record)
                .expect("serialize wire record")
                .as_bytes(),
        )
        .expect("write wire record");
    handle.write_all(b"\n").expect("write wire newline");
}

/// Returns `<state_dir>/caller_proofs/<safe_sid>/` directory for test assertions.
pub fn caller_proofs_session_dir_for_test(paths: &Paths, session_id: &str) -> PathBuf {
    lh_core::caller::caller_proofs_session_dir(paths, session_id)
}

/// Reads all valid per-call `.json` pending proof entries for a session from the directory layout
/// (single source test helper replacing old single-file `<safe_sid>.json` array reads), sorted by
/// `(at, id)` ascending.
pub fn read_pending_caller_proofs(paths: &Paths, session_id: &str) -> Vec<Value> {
    let dir = lh_core::caller::caller_proofs_session_dir(paths, session_id);
    let mut out: Vec<Value> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) != Some("json") || !p.is_file() {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&p)
                && let Ok(v) = serde_json::from_str::<Value>(&text)
                && v.is_object()
            {
                out.push(v);
            }
        }
    }
    out.sort_by_key(|v| {
        (
            v.get("at").and_then(Value::as_i64).unwrap_or(0),
            v.get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        )
    });
    out
}

/// Filename -> raw bytes snapshot of all files directly inside a session's `caller_proofs/<safe>/`
/// directory (for asserting zero new lock/tmp or unchanged pending files across operations).
pub fn pending_caller_files_snapshot(
    paths: &Paths,
    session_id: &str,
) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut map = std::collections::BTreeMap::new();
    let dir = lh_core::caller::caller_proofs_session_dir(paths, session_id);
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if let Ok(bytes) = std::fs::read(e.path()) {
                map.insert(e.file_name().to_string_lossy().to_string(), bytes);
            }
        }
    }
    map
}

/// Calls `record_pending_caller_tool_call` ONLY (no wire `tool.call`). Returns the `tool_call_id`.
pub fn record_pre_only(
    paths: &Paths,
    session_id: &str,
    cwd: &str,
    tool_name: &str,
    input: &Value,
    time_ms: i64,
) -> String {
    let tcid = unique_tool_call_id();
    let payload = real_pre_payload(session_id, cwd, tool_name, input, &tcid);
    let _ = lh_core::caller::record_pending_caller_tool_call(paths, session_id, &payload, time_ms);
    tcid
}

/// Appends a wire `tool.call` for an existing `tool_call_id` (with a fresh distinct `uuid`).
pub fn append_wire_tool_call_for_tcid(
    wire_path: &Path,
    agent_id: &str,
    tool_name: &str,
    input: &Value,
    tool_call_id: &str,
    time_ms: i64,
) {
    append_wire_line(
        wire_path,
        &wire_tool_call_record(agent_id, tool_name, input, tool_call_id, time_ms),
    );
}

/// Writes wire `tool.call` ONLY (no Pre provenance). Returns `tool_call_id` (which never lands in pending).
pub fn write_wire_tool_call_only(
    wire_path: &Path,
    agent_id: &str,
    tool_name: &str,
    input: &Value,
    time_ms: i64,
) -> String {
    let tcid = unique_tool_call_id();
    append_wire_tool_call_for_tcid(wire_path, agent_id, tool_name, input, &tcid, time_ms);
    tcid
}

/// Real host order: Pre provenance first, then async wire `tool.call` with the same `tool_call_id`.
#[allow(clippy::too_many_arguments)]
pub fn record_caller_call_with_wire(
    paths: &Paths,
    wire_path: &Path,
    session_id: &str,
    agent_id: &str,
    cwd: &str,
    tool_name: &str,
    input: &Value,
    time_ms: i64,
) -> String {
    let tcid = record_pre_only(paths, session_id, cwd, tool_name, input, time_ms);
    append_wire_tool_call_for_tcid(wire_path, agent_id, tool_name, input, &tcid, time_ms);
    tcid
}

/// Appends the real host pair for a genuine user prompt on main wire: `turn.prompt` (`origin.kind="user"`,
/// non-steer, indexed by `quote_verify`) AND `context.append_message` (`message.role="user"`,
/// `origin.kind="user"`, non-steer). Returns the `context.append_message` JSON value for inspection.
pub fn append_real_user_message(main_wire: &Path, text: &str) -> Value {
    let t = now_ms();
    let n = next_seq();
    append_wire_line(
        main_wire,
        &json!({
            "type": "turn.prompt",
            "agentId": "main",
            "input": [{"type": "text", "text": text}],
            "origin": {"kind": "user"},
            "promptId": format!("mp_{t}_{n}"),
            "turnId": format!("{t}"),
            "trigger": "normal",
            "time": t,
        }),
    );
    let msg = json!({
        "type": "context.append_message",
        "agentId": "main",
        "message": {
            "role": "user",
            "content": [{"type": "text", "text": text}],
            "toolCalls": [],
            "origin": {"kind": "user"},
        },
        "time": t + 1,
    });
    append_wire_line(main_wire, &msg);
    msg
}

pub fn agent_wire_from_session_dir(session_dir: &Path, agent_id: &str) -> PathBuf {
    session_dir.join("agents").join(agent_id).join("wire.jsonl")
}

#[derive(Debug, Clone)]
pub struct ProcOut {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Locate a workspace binary (e.g. `lighthouse-tool.exe` / `lighthouse-mcp.exe`) built in the same
/// Cargo target dir by searching `current_exe()` ancestors (same pattern as `package_f3_portable`).
pub fn find_workspace_bin(bin_name: &str) -> PathBuf {
    let cur = std::env::current_exe().expect("current_exe");
    for anc in cur.ancestors() {
        let candidate = anc.join(bin_name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!(
        "{bin_name} not found in ancestors of {} (build workspace bins/tests first)",
        cur.display()
    );
}

/// Spawn production `lighthouse-tool.exe hook <channel>` subprocess with isolated C: home/tmp/cwd.
/// Never touches `state.json` or `caller_proofs` in the parent process.
pub fn run_tool_hook_subprocess(
    home: &Path,
    cwd: &Path,
    channel: &str,
    payload: &Value,
    extra_env: &[(&str, &str)],
) -> ProcOut {
    run_tool_hook_subprocess_with_bin(
        &find_workspace_bin("lighthouse-tool.exe"),
        home,
        cwd,
        channel,
        payload,
        extra_env,
    )
}

pub fn run_tool_hook_subprocess_with_bin(
    bin: &Path,
    home: &Path,
    cwd: &Path,
    channel: &str,
    payload: &Value,
    extra_env: &[(&str, &str)],
) -> ProcOut {
    let tmp = home.join("hook_tmp_dir");
    std::fs::create_dir_all(&tmp).expect("create isolated hook TEMP/TMP dir");
    let mut cmd = std::process::Command::new(bin);
    cmd.args(["hook", channel])
        .current_dir(cwd)
        .env("KIMI_CODE_HOME", home)
        .env("TEMP", &tmp)
        .env("TMP", &tmp)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .spawn()
        .expect("spawn lighthouse-tool.exe hook subprocess");
    {
        let mut stdin = child.stdin.take().expect("child stdin");
        stdin
            .write_all(serde_json::to_string(payload).unwrap().as_bytes())
            .expect("write hook stdin");
    }
    let out = child.wait_with_output().expect("wait hook subprocess");
    ProcOut {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
    }
}

pub fn tcid_in_session_wires(session_dir: &Path, tcid: &str) -> bool {
    let agents_dir = session_dir.join("agents");
    if let Ok(rd) = std::fs::read_dir(&agents_dir) {
        for e in rd.flatten() {
            let wp = e.path().join("wire.jsonl");
            if let Ok(txt) = std::fs::read_to_string(wp)
                && txt.contains(tcid)
            {
                return true;
            }
        }
    }
    false
}

/// Real production PreToolUse via `lighthouse-tool.exe hook pre-tool-use` child process with 7 or 8
/// real keys (never `transcript_path`/`agent_id`/`agent_name`), asserting `tool_call_id` absent from
/// all session wires immediately before spawn. Does NOT write `tool.call` to any wire (host lands it
/// after Pre returns via `append_wire_tool_call_for_tcid` into the chosen owner's wire).
pub fn real_pre_subprocess(
    home: &Path,
    session_dir: &Path,
    project_cwd: &Path,
    session_id: &str,
    tool_name: &str,
    input: &Value,
    seven_keys: bool,
) -> (ProcOut, String) {
    let tcid = unique_tool_call_id();
    assert!(
        !tcid_in_session_wires(session_dir, &tcid),
        "tcid must not exist in any session wire before Pre"
    );
    let mut payload = real_pre_payload(
        session_id,
        &project_cwd.to_string_lossy(),
        tool_name,
        input,
        &tcid,
    );
    if seven_keys {
        payload.as_object_mut().unwrap().remove("session_title");
    }
    assert_real_pre_keys(&payload);
    assert!(!tcid_in_session_wires(session_dir, &tcid));
    let out = run_tool_hook_subprocess(home, project_cwd, "pre-tool-use", &payload, &[]);
    (out, tcid)
}

/// Production `lighthouse-mcp.exe` JSON-RPC stdio call helper with isolated C: cwd/home/tmp.
pub fn run_mcp_stdio_subprocess(
    mcp_bin: &Path,
    home: &Path,
    cwd: &Path,
    requests: &[Value],
) -> ProcOut {
    let tmp = home.join("mcp_tmp_dir");
    std::fs::create_dir_all(&tmp).expect("create isolated mcp TEMP/TMP dir");
    let mut cmd = std::process::Command::new(mcp_bin);
    cmd.current_dir(cwd)
        .env("KIMI_CODE_HOME", home)
        .env("TEMP", &tmp)
        .env("TMP", &tmp)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().expect("spawn lighthouse-mcp.exe");
    {
        let mut stdin = child.stdin.take().expect("mcp stdin");
        let mut buf = String::new();
        for r in requests {
            buf.push_str(&serde_json::to_string(r).unwrap());
            buf.push('\n');
        }
        stdin.write_all(buf.as_bytes()).expect("write mcp stdin");
    }
    let out = child.wait_with_output().expect("wait mcp subprocess");
    ProcOut {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
    }
}
