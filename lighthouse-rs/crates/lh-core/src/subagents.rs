//! Subagent isolation read side (lib.mjs:568-825): agent wires, caller-proof lookups,
//! lifecycle parsing, termination inspection and marker reconciliation.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::js::{js_number, js_string, js_trim, js_truthy};
use crate::paths::{Paths, SUBAGENT_TTL_MS, join_node_path};
use crate::sessions::find_session_dir;
use crate::state::{Session, State};
use crate::time_util::{file_mtime_ms, now_ms};
use crate::wire::read_range;

pub const MAIN_AGENT_ID: &str = "main";
pub const LIVE_SESSION_MS: i64 = 1_800_000;
pub const SUBAGENT_WIRE_ACTIVE_MS: f64 = 120_000.0;
pub const CALLER_PROOF_WINDOW_MS: f64 = 600_000.0;

const SUBAGENT_TERMINAL_REASONS: [&str; 9] = [
    "completed",
    "cancelled",
    "canceled",
    "user_cancelled",
    "error",
    "failed",
    "aborted",
    "exception",
    "crashed",
];
const SUBAGENT_TERMINAL_OUTCOMES: [&str; 9] = [
    "done",
    "completed",
    "cancelled",
    "canceled",
    "error",
    "failed",
    "aborted",
    "exception",
    "crashed",
];

#[derive(Debug, Clone)]
pub struct AgentWire {
    pub agent_id: String,
    pub wire: PathBuf,
    pub mtime_ms: f64,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub agent_id: String,
    pub started_at: f64,
    pub source: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleState {
    Running,
    Ended,
    Unknown,
}

impl LifecycleState {
    pub fn as_str(self) -> &'static str {
        match self {
            LifecycleState::Running => "running",
            LifecycleState::Ended => "ended",
            LifecycleState::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentLifecycle {
    pub agent_id: String,
    pub wire: PathBuf,
    pub mtime_ms: f64,
    pub size: u64,
    pub last_start: f64,
    pub last_terminal: f64,
    pub state: LifecycleState,
    pub parse_error: bool,
}

#[derive(Debug, Clone)]
pub struct AgentCallResult {
    pub time: f64,
    pub is_error: bool,
    pub agent_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AgentCall {
    pub id: String,
    pub time: f64,
    pub background: bool,
    pub resume: Option<String>,
    pub result: Option<AgentCallResult>,
    pub turn_id: Option<String>,
    pub step: Option<i64>,
    pub step_uuid: Option<String>,
    pub subagent_type: Option<String>,
    pub spawned_ids: Vec<String>,
    pub spawned_name: Option<String>,
    pub spawned_background: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunningSubagentUnit {
    pub agent_id: String,
    pub started_at: f64,
    pub source: &'static str,
    pub linked_call_foreground: bool,
    pub turn_id: Option<String>,
    pub step: Option<i64>,
    pub step_uuid: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CallProofs {
    pub complete: bool,
    pub calls: Vec<AgentCall>,
}

#[derive(Debug, Clone)]
pub struct TerminationProof {
    pub agents: Vec<AgentLifecycle>,
    pub complete: bool,
    pub pending: bool,
    pub latest_terminal_at: f64,
    pub running: Vec<AgentLifecycle>,
    pub unknown: Vec<AgentLifecycle>,
}

fn truthy_number(n: f64) -> bool {
    n != 0.0 && !n.is_nan()
}

/// `listAgentWires(sessionId)` (lib.mjs:568-590): every agent wire under `agents/`, main
/// first when the directory listing lacks it. Directory names are sorted for determinism.
pub fn list_agent_wires(paths: &Paths, session_id: &str) -> Vec<AgentWire> {
    let Some(dir) = find_session_dir(paths, session_id) else {
        return Vec::new();
    };
    let agents_dir = join_node_path(&dir, &["agents"]);
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&agents_dir) {
        for entry in entries.flatten() {
            let is_dir = entry
                .file_type()
                .map(|file_type| file_type.is_dir())
                .unwrap_or(false);
            if is_dir {
                names.push(entry.file_name().to_string_lossy().to_string());
            }
        }
    } else {
        return Vec::new();
    }
    names.sort();
    if !names.iter().any(|name| name == MAIN_AGENT_ID) {
        names.insert(0, MAIN_AGENT_ID.to_string());
    }
    let mut out = Vec::new();
    for name in names {
        let wire = join_node_path(&agents_dir, &[&name, "wire.jsonl"]);
        let Ok(meta) = std::fs::metadata(&wire) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        out.push(AgentWire {
            agent_id: name,
            wire,
            mtime_ms: file_mtime_ms(&meta).map(|v| v as f64).unwrap_or(0.0),
            size: meta.len(),
        });
    }
    out
}

/// `readTail(file, maxBytes)` (lib.mjs:593-598).
pub fn read_tail(file: &Path, max_bytes: u64) -> (String, bool) {
    let Ok(meta) = std::fs::metadata(file) else {
        return (String::new(), false);
    };
    let size = meta.len();
    let from = size.saturating_sub(max_bytes);
    (read_range(file, from, size), from > 0)
}

/// `subagentMarkers(sess, now)` (lib.mjs:635-644).
pub fn subagent_markers(sess: Option<&Session>, now: i64) -> Vec<Marker> {
    let Some(sess) = sess else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, v) in &sess.subagents {
        if name.is_empty() || !v.is_object() {
            continue;
        }
        let started = match v.get("started_at") {
            Some(x) => {
                let n = js_number(x);
                if truthy_number(n) { n } else { 0.0 }
            }
            None => 0.0,
        };
        if truthy_number(started) && (now as f64) - started <= SUBAGENT_TTL_MS as f64 {
            out.push(Marker {
                agent_id: name.clone(),
                started_at: started,
                source: "marker",
            });
        }
    }
    out
}

/// All markers in `sess.subagents`: every non-empty key holding an object, including
/// expired and legacy entries with missing/invalid `started_at` (stored as `0`).
pub fn subagent_markers_all(sess: Option<&Session>) -> Vec<Marker> {
    let Some(sess) = sess else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, v) in &sess.subagents {
        if name.is_empty() || !v.is_object() {
            continue;
        }
        let started = match v.get("started_at") {
            Some(x) => {
                let n = js_number(x);
                if truthy_number(n) { n } else { 0.0 }
            }
            None => 0.0,
        };
        out.push(Marker {
            agent_id: name.clone(),
            started_at: started,
            source: "marker",
        });
    }
    out
}

/// `lifecycleRecordTime(record)` (lib.mjs:653-655).
pub fn lifecycle_record_time(record: &Value) -> f64 {
    let time = record.get("time").filter(|v| js_truthy(v)).or_else(|| {
        record
            .get("event")
            .and_then(|event| event.get("time"))
            .filter(|v| js_truthy(v))
    });
    match time {
        Some(v) => js_number(v),
        None => 0.0,
    }
}

fn first_truthy_string(record: &Value, event: &Value, key: &str) -> String {
    match record.get(key).filter(|v| js_truthy(v)) {
        Some(v) => js_string(v),
        None => match event.get(key).filter(|v| js_truthy(v)) {
            Some(v) => js_string(v),
            None => String::new(),
        },
    }
}

/// `lifecycleTerminalTime(record)` (lib.mjs:657-668).
pub fn lifecycle_terminal_time(record: &Value) -> f64 {
    let event = match record.get("event") {
        Some(v) if v.is_object() => v.clone(),
        _ => Value::Object(Map::new()),
    };
    let event_type = first_truthy_string(record, &event, "type");
    let reason = first_truthy_string(record, &event, "reason").to_lowercase();
    let outcome = first_truthy_string(record, &event, "outcome").to_lowercase();
    let time = lifecycle_record_time(record);
    if !truthy_number(time) {
        return 0.0;
    }
    if event_type == "turn.ended" && SUBAGENT_TERMINAL_REASONS.contains(&reason.as_str()) {
        return time;
    }
    if event_type == "prompt.completed" && SUBAGENT_TERMINAL_REASONS.contains(&reason.as_str()) {
        return time;
    }
    if event_type == "agent.turn.ended" && SUBAGENT_TERMINAL_OUTCOMES.contains(&outcome.as_str()) {
        return time;
    }
    0.0
}

#[derive(Debug, Clone, Default)]
pub struct WireIdentityFacts {
    pub profile_name: Option<String>,
    pub has_btw_marker: bool,
    pub has_subagent_prompt: bool,
}

struct WireScanOut {
    lifecycle: AgentLifecycle,
    open_turn: bool,
    facts: WireIdentityFacts,
}

/// Single streaming pass over an agent wire: computes lifecycle (`turn.prompt`/`turn.started` starts,
/// any invalid JSON line including unterminated fragments sets `parse_error` fail-closed) and identity facts.
fn scan_agent_wire(agent: &AgentWire) -> WireScanOut {
    let mut last_start = 0.0f64;
    let mut last_terminal = 0.0f64;
    let mut parse_error = false;
    let mut facts = WireIdentityFacts::default();
    let empty_ev = Value::Object(Map::new());

    if let Ok(file) = File::open(&agent.wire) {
        let mut reader = BufReader::new(file);
        let mut buf: Vec<u8> = Vec::with_capacity(8192);
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let has_nl = buf.last() == Some(&b'\n');
            let mut slice: &[u8] = &buf;
            if has_nl {
                slice = &slice[..slice.len() - 1];
                if slice.last() == Some(&b'\r') {
                    slice = &slice[..slice.len() - 1];
                }
            }
            if slice.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            let record: Value = match serde_json::from_slice(slice) {
                Ok(v) => v,
                Err(_) => {
                    parse_error = true;
                    continue;
                }
            };
            let ev = record
                .get("event")
                .filter(|v| v.is_object())
                .unwrap_or(&empty_ev);
            let event_type = first_truthy_string(&record, ev, "type");
            let inner_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
            let top_type = record.get("type").and_then(Value::as_str).unwrap_or("");
            let time = lifecycle_record_time(&record);
            if (event_type == "agent.turn.started"
                || event_type == "turn.started"
                || inner_type == "turn.started"
                || inner_type == "agent.turn.started"
                || top_type == "turn.prompt")
                && truthy_number(time)
                && time > last_start
            {
                last_start = time;
            }
            let ended = lifecycle_terminal_time(&record);
            if truthy_number(ended) && ended > last_terminal {
                last_terminal = ended;
            }
            if facts.profile_name.is_none()
                && top_type == "profile.bind"
                && let Some(p) = record.get("profileName").and_then(Value::as_str)
            {
                facts.profile_name = Some(p.to_string());
            }
            if !facts.has_btw_marker
                && top_type == "context.append_message"
                && let Some(orig) = record.get("message").and_then(|m| m.get("origin"))
                && orig.get("kind").and_then(Value::as_str) == Some("injection")
                && orig.get("variant").and_then(Value::as_str) == Some("btw")
            {
                facts.has_btw_marker = true;
            }
            if !facts.has_subagent_prompt && top_type == "turn.prompt" {
                let is_sub_origin = |o: &Value| {
                    o.get("kind").and_then(Value::as_str) == Some("system_trigger")
                        && o.get("name").and_then(Value::as_str) == Some("subagent")
                };
                if record.get("origin").map(is_sub_origin).unwrap_or(false)
                    || ev.get("origin").map(is_sub_origin).unwrap_or(false)
                {
                    facts.has_subagent_prompt = true;
                }
            }
        }
    }

    let state = if parse_error {
        LifecycleState::Unknown
    } else if last_start > last_terminal {
        LifecycleState::Running
    } else if truthy_number(last_terminal) {
        LifecycleState::Ended
    } else {
        LifecycleState::Unknown
    };
    let open_turn = last_start > last_terminal;
    WireScanOut {
        lifecycle: AgentLifecycle {
            agent_id: agent.agent_id.clone(),
            wire: agent.wire.clone(),
            mtime_ms: agent.mtime_ms,
            size: agent.size,
            last_start,
            last_terminal,
            state,
            parse_error,
        },
        open_turn,
        facts,
    }
}

/// `readAgentLifecycle(agent)` (lib.mjs:670-692): single-pass full wire scan (v1.5 `turn.prompt` aware).
pub fn read_agent_lifecycle(agent: &AgentWire) -> AgentLifecycle {
    scan_agent_wire(agent).lifecycle
}

fn flag_is_true(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true))) || v.and_then(Value::as_str) == Some("true")
}

/// Host-aligned non-main agent classification (mirrors host `agentRole` plus `btw` wire evidence):
/// `btw` side-channel labels/injections never count as subagents; fork-subagents and swarm members do.
pub fn is_subagent_identity(
    agent_id: &str,
    host_meta: Option<&Value>,
    facts: &WireIdentityFacts,
) -> bool {
    if agent_id.is_empty() || agent_id == MAIN_AGENT_ID {
        return false;
    }
    let btw_label = flag_is_true(host_meta.and_then(|m| m.get("btw")))
        || flag_is_true(
            host_meta
                .and_then(|m| m.get("labels"))
                .and_then(|l| l.get("btw")),
        );
    if btw_label || facts.has_btw_marker {
        return false;
    }
    if let Some(m) = host_meta.filter(|v| v.is_object()) {
        let has_parent = m
            .get("parentAgentId")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
            || m.get("labels")
                .and_then(|l| l.get("parentAgentId"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
        if m.get("type").and_then(Value::as_str) == Some("sub") || has_parent {
            return true;
        }
        return facts.has_subagent_prompt;
    }
    if facts.has_subagent_prompt {
        return true;
    }
    if facts.profile_name.as_deref() == Some("agent") {
        return false;
    }
    true
}

fn read_host_agents_map(paths: &Paths, session_id: &str) -> Option<Map<String, Value>> {
    let dir = find_session_dir(paths, session_id)?;
    let text = std::fs::read_to_string(dir.join("state.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v.get("agents").and_then(Value::as_object).cloned()
}

#[derive(Debug, Clone)]
pub struct SubagentWireState {
    pub agent: AgentWire,
    pub lifecycle: AgentLifecycle,
    pub open_turn: bool,
}

/// Real subagent wires (excluding `main` and host `btw` side-channel agents) with lifecycle/open-turn
/// computed in a single scan each, shared by running/termination/L15 consumers.
pub fn list_subagent_wire_states(paths: &Paths, session_id: &str) -> Vec<SubagentWireState> {
    let host = read_host_agents_map(paths, session_id);
    let mut out = Vec::new();
    for agent in list_agent_wires(paths, session_id) {
        if agent.agent_id == MAIN_AGENT_ID {
            continue;
        }
        let scan = scan_agent_wire(&agent);
        if is_subagent_identity(
            &agent.agent_id,
            host.as_ref().and_then(|m| m.get(&agent.agent_id)),
            &scan.facts,
        ) {
            out.push(SubagentWireState {
                agent,
                lifecycle: scan.lifecycle,
                open_turn: scan.open_turn,
            });
        }
    }
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn scan_agent_ids(text: &str, out: &mut Vec<String>) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 6 <= bytes.len() {
        if &bytes[i..i + 6] != b"agent-" {
            i += 1;
            continue;
        }
        if i > 0 && is_word_byte(bytes[i - 1]) {
            i += 1;
            continue;
        }
        let digits_start = i + 6;
        let mut j = digits_start;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j == digits_start {
            i += 1;
            continue;
        }
        if j < bytes.len() && is_word_byte(bytes[j]) {
            i += 1;
            continue;
        }
        let found = text[i..j].to_string();
        if !out.contains(&found) {
            out.push(found);
        }
        i = j;
    }
}

/// `outputAgentIds(value)` (lib.mjs:694-709): JSON strings matching `\bagent-\d+\b`,
/// depth ≤ 8, first-seen order.
pub fn output_agent_ids(value: &Value) -> Vec<String> {
    fn visit(value: &Value, depth: usize, out: &mut Vec<String>) {
        if depth > 8 || value.is_null() {
            return;
        }
        if let Value::String(s) = value {
            scan_agent_ids(s, out);
            return;
        }
        match value {
            Value::Array(items) => {
                for child in items {
                    visit(child, depth + 1, out);
                }
            }
            Value::Object(map) => {
                for child in map.values() {
                    visit(child, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    visit(value, 0, &mut out);
    out
}

fn is_exact_agent_id(s: &str) -> bool {
    s.strip_prefix("agent-")
        .map(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(false)
}

fn push_unique_id(out: &mut Vec<String>, id: &str) {
    if !out.iter().any(|x| x == id) {
        out.push(id.to_string());
    }
}

/// Extracts declared `agent_id` fields or `agent_id:`/`agent_id=` line headers first so report prose
/// mentioning other `agent-N` IDs cannot pollute call ownership; falls back to legacy `output_agent_ids`.
fn declared_agent_ids(value: &Value) -> Vec<String> {
    fn visit_fields(v: &Value, depth: usize, out: &mut Vec<String>) {
        if depth > 8 || out.len() >= 64 {
            return;
        }
        match v {
            Value::Object(map) => {
                for key in ["agent_id", "agentId"] {
                    if let Some(s) = map
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|s| is_exact_agent_id(s))
                    {
                        push_unique_id(out, s);
                    }
                }
                for child in map.values() {
                    visit_fields(child, depth + 1, out);
                }
            }
            Value::Array(items) => {
                for child in items {
                    visit_fields(child, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    fn visit_text_headers(v: &Value, depth: usize, out: &mut Vec<String>) {
        if depth > 8 || out.len() >= 64 {
            return;
        }
        match v {
            Value::String(s) => {
                if !s.contains("agent_id") {
                    return;
                }
                for line in s.lines() {
                    if line.trim().is_empty() {
                        break;
                    }
                    let t = line.trim_start();
                    if let Some(rest) = t
                        .strip_prefix("agent_id:")
                        .or_else(|| t.strip_prefix("agent_id="))
                        && let Some(tok) = rest.split_whitespace().next()
                        && is_exact_agent_id(tok)
                    {
                        push_unique_id(out, tok);
                    }
                }
            }
            Value::Array(items) => {
                for child in items {
                    visit_text_headers(child, depth + 1, out);
                }
            }
            Value::Object(map) => {
                for child in map.values() {
                    visit_text_headers(child, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    visit_fields(value, 0, &mut out);
    if !out.is_empty() {
        return out;
    }
    visit_text_headers(value, 0, &mut out);
    if !out.is_empty() {
        return out;
    }
    output_agent_ids(value)
}

/// `readAgentCallProofs(sessionId)` (lib.mjs:711-745).
fn opt_str(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn call_linked_ids(call: &AgentCall) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for s in &call.spawned_ids {
        if !s.is_empty() && !ids.contains(s) {
            ids.push(s.clone());
        }
    }
    if let Some(r) = call.resume.as_ref().filter(|s| !s.is_empty())
        && !ids.contains(r)
    {
        ids.push(r.clone());
    }
    if let Some(res) = &call.result {
        for s in &res.agent_ids {
            if !s.is_empty() && !ids.contains(s) {
                ids.push(s.clone());
            }
        }
    }
    ids
}

fn call_is_background(call: &AgentCall) -> bool {
    call.spawned_background.unwrap_or(call.background)
}

pub fn read_agent_call_proofs(paths: &Paths, session_id: &str) -> CallProofs {
    let wires = list_agent_wires(paths, session_id);
    let Some(main) = wires.iter().find(|a| a.agent_id == MAIN_AGENT_ID) else {
        return CallProofs {
            complete: false,
            calls: Vec::new(),
        };
    };
    let (tail_text, truncated) = read_tail(&main.wire, 16 * 1024 * 1024);
    let text = if truncated {
        read_range(&main.wire, 0, main.size)
    } else {
        tail_text
    };
    struct SpawnRec {
        parent_call: String,
        sub_id: String,
        name: Option<String>,
        bg: Option<bool>,
        order: usize,
    }
    let mut complete = true;
    let mut calls: Vec<AgentCall> = Vec::new();
    let mut spawns: Vec<SpawnRec> = Vec::new();
    for line in text.split('\n') {
        if line.trim().is_empty() {
            continue;
        }
        let record: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                complete = false;
                continue;
            }
        };
        let top_type = record.get("type").and_then(Value::as_str).unwrap_or("");
        if top_type == "subagent.spawned" {
            let sub_id = opt_str(
                record
                    .get("subagentId")
                    .or_else(|| record.get("subagent_id")),
            );
            let parent = opt_str(
                record
                    .get("parentToolCallId")
                    .or_else(|| record.get("parent_tool_call_id")),
            );
            if let (Some(sub_id), Some(parent_call)) = (sub_id, parent) {
                let bg = record
                    .get("runInBackground")
                    .or_else(|| record.get("run_in_background"))
                    .and_then(Value::as_bool);
                spawns.push(SpawnRec {
                    parent_call,
                    sub_id,
                    name: opt_str(
                        record
                            .get("subagentName")
                            .or_else(|| record.get("subagent_name")),
                    ),
                    bg,
                    order: spawns.len(),
                });
            }
            continue;
        }
        let event = match record.get("event") {
            Some(v) if v.is_object() => v.clone(),
            _ => Value::Object(Map::new()),
        };
        let call_id = match event.get("toolCallId").filter(|v| js_truthy(v)) {
            Some(v) => js_string(v),
            None => String::new(),
        };
        if call_id.is_empty() {
            continue;
        }
        let event_type = event.get("type").and_then(Value::as_str).unwrap_or("");
        let existing = calls.iter().position(|call| call.id == call_id);
        if event_type == "tool.call"
            && matches!(
                event.get("name").and_then(Value::as_str),
                Some("Agent") | Some("AgentSwarm")
            )
        {
            let args = match event.get("args") {
                Some(v) if v.is_object() => v.clone(),
                _ => Value::Object(Map::new()),
            };
            let step = event.get("step").and_then(Value::as_f64).map(|n| n as i64);
            let call = AgentCall {
                id: call_id.clone(),
                time: lifecycle_record_time(&record),
                background: args.get("run_in_background") == Some(&Value::Bool(true))
                    || args.get("runInBackground") == Some(&Value::Bool(true)),
                resume: args
                    .get("resume")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                result: None,
                turn_id: opt_str(event.get("turnId").or_else(|| record.get("turnId"))),
                step,
                step_uuid: opt_str(event.get("stepUuid")),
                subagent_type: opt_str(
                    args.get("subagent_type")
                        .or_else(|| args.get("subagentType")),
                ),
                spawned_ids: Vec::new(),
                spawned_name: None,
                spawned_background: None,
            };
            match existing {
                Some(idx) => {
                    let prev_res = calls[idx].result.clone();
                    let mut merged = call;
                    if prev_res.is_some() {
                        merged.result = prev_res;
                    }
                    calls[idx] = merged;
                }
                None => calls.push(call),
            }
        } else if event_type == "tool.result"
            && let Some(idx) = existing
        {
            let result = match event.get("result") {
                Some(v) if v.is_object() => v.clone(),
                _ => Value::Object(Map::new()),
            };
            calls[idx].result = Some(AgentCallResult {
                time: lifecycle_record_time(&record),
                is_error: result.get("isError") == Some(&Value::Bool(true)),
                agent_ids: declared_agent_ids(result.get("output").unwrap_or(&Value::Null)),
            });
        }
    }
    for call in calls.iter_mut() {
        let mut linked: Vec<&SpawnRec> =
            spawns.iter().filter(|s| s.parent_call == call.id).collect();
        linked.sort_by_key(|s| s.order);
        for s in linked {
            if !call.spawned_ids.contains(&s.sub_id) {
                call.spawned_ids.push(s.sub_id.clone());
            }
            if call.spawned_name.is_none() {
                call.spawned_name = s.name.clone();
            }
            if call.spawned_background.is_none() {
                call.spawned_background = s.bg;
            }
        }
    }
    CallProofs { complete, calls }
}

/// Pending judgment for one main-wire Agent call: `(pending, terminal_at)`.
fn agent_call_terminal_state(call: &AgentCall, agents: &[AgentLifecycle]) -> (bool, f64) {
    if !truthy_number(call.time) {
        return (true, 0.0);
    }
    let mut terminal_at = 0.0f64;
    let mut pending = false;
    let linked_ids = call_linked_ids(call);
    match &call.result {
        None => {
            if linked_ids.is_empty() {
                pending = true;
            } else {
                let terms: Vec<Option<f64>> = linked_ids
                    .iter()
                    .map(|id| {
                        agents.iter().find(|a| a.agent_id == *id).and_then(|a| {
                            if a.state != LifecycleState::Running
                                && a.last_terminal >= call.time
                                && truthy_number(a.last_terminal)
                            {
                                Some(a.last_terminal)
                            } else {
                                None
                            }
                        })
                    })
                    .collect();
                if terms.iter().all(|t| t.is_some()) {
                    terminal_at = terms.iter().filter_map(|t| *t).fold(0.0f64, f64::max);
                } else {
                    pending = true;
                }
            }
        }
        Some(result) if result.is_error => {
            terminal_at = result.time;
        }
        Some(result) if call_is_background(call) => {
            let ids = if linked_ids.is_empty() {
                &result.agent_ids
            } else {
                &linked_ids
            };
            let terminal_times: Vec<f64> = ids
                .iter()
                .map(|id| {
                    agents
                        .iter()
                        .find(|a| a.agent_id == *id)
                        .map(|a| a.last_terminal)
                        .unwrap_or(0.0)
                })
                .collect();
            if !ids.is_empty() && terminal_times.iter().all(|t| *t >= call.time) {
                terminal_at = terminal_times.iter().copied().fold(result.time, f64::max);
            } else {
                pending = true;
            }
        }
        Some(result) => {
            terminal_at = result.time;
        }
    }
    if pending {
        return (true, 0.0);
    }
    if !truthy_number(terminal_at) {
        return (false, 0.0);
    }
    (false, terminal_at)
}

/// `inspectSubagentTermination(sessionId)` (lib.mjs:747-793).
pub fn inspect_subagent_termination(paths: &Paths, session_id: &str) -> TerminationProof {
    let mut agents: Vec<AgentLifecycle> = list_subagent_wire_states(paths, session_id)
        .into_iter()
        .map(|s| s.lifecycle)
        .collect();
    let main = read_agent_call_proofs(paths, session_id);
    let mut pending = false;
    let mut latest_terminal_at = agents
        .iter()
        .map(|a| a.last_terminal)
        .fold(0.0f64, f64::max);

    for call in &main.calls {
        let (call_pending, terminal_at) = agent_call_terminal_state(call, &agents);
        if call_pending {
            pending = true;
            continue;
        }
        if !truthy_number(terminal_at) {
            continue;
        }
        if terminal_at > latest_terminal_at {
            latest_terminal_at = terminal_at;
        }
        let mut ids: Vec<String> = Vec::new();
        if let Some(result) = &call.result {
            for id in &result.agent_ids {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        if let Some(resume) = &call.resume
            && !ids.contains(resume)
        {
            ids.push(resume.clone());
        }
        for id in ids {
            if let Some(agent) = agents.iter_mut().find(|a| a.agent_id == id) {
                if agent.parse_error || agent.last_start > terminal_at {
                    continue;
                }
                if terminal_at > agent.last_terminal {
                    agent.last_terminal = terminal_at;
                }
                agent.state = LifecycleState::Ended;
            }
        }
    }

    let running = agents
        .iter()
        .filter(|a| a.state == LifecycleState::Running)
        .cloned()
        .collect();
    let unknown = agents
        .iter()
        .filter(|a| a.state == LifecycleState::Unknown)
        .cloned()
        .collect();
    TerminationProof {
        agents,
        complete: main.complete,
        pending,
        latest_terminal_at,
        running,
        unknown,
    }
}

/// `reconcileSubagentMarkers(state, sessionId, now)` (lib.mjs:796-809). `paths` is needed
/// because the Node version reads wires from the global `SESSIONS_DIR`.
pub fn reconcile_subagent_markers(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    now: i64,
) -> Vec<String> {
    let markers = {
        let sess = state.sessions.get(session_id);
        subagent_markers_all(sess)
    };
    // Always inspect termination evidence, even when there are no markers (R04).
    let proof = inspect_subagent_termination(paths, session_id);
    if markers.is_empty() {
        return Vec::new();
    }
    if markers
        .iter()
        .any(|m| !(m.started_at.is_finite() && m.started_at > 0.0))
    {
        // Legacy unparseable marker: unprovable, fail-closed, delete nothing.
        return Vec::new();
    }
    let latest_start = markers
        .iter()
        .map(|m| m.started_at)
        .fold(f64::NEG_INFINITY, f64::max);
    let proven = proof.complete
        && !proof.pending
        && proof.running.is_empty()
        && proof.unknown.is_empty()
        && proof.latest_terminal_at >= latest_start;
    if !proven {
        return Vec::new();
    }
    let mut names: Vec<String> = Vec::new();
    for marker in &markers {
        if !names.contains(&marker.agent_id) {
            names.push(marker.agent_id.clone());
        }
    }
    if let Some(sess) = state.sessions.get_mut(session_id) {
        for name in &names {
            sess.subagents.remove(name);
        }
        sess.set_extra("subagent_last_seen", Value::from(now));
    }
    names
}

/// Pure open-turn check over a wire tail: last `turn.prompt`/`turn.started`/`agent.turn.started`
/// time strictly greater than last terminal time, using the same helpers and truncation rule
/// as `read_agent_lifecycle` (which itself stays unchanged for parity).
pub fn tail_has_open_turn(tail_text: &str, truncated: bool) -> bool {
    let mut lines: Vec<&str> = tail_text.split('\n').collect();
    if truncated && !lines.is_empty() {
        lines.remove(0);
    }
    let mut last_start = 0.0f64;
    let mut last_terminal = 0.0f64;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let record: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let event = match record.get("event") {
            Some(v) if v.is_object() => v.clone(),
            _ => Value::Object(Map::new()),
        };
        let event_type = first_truthy_string(&record, &event, "type");
        if matches!(
            event_type.as_str(),
            "turn.prompt" | "turn.started" | "agent.turn.started"
        ) {
            let t = lifecycle_record_time(&record);
            if truthy_number(t) {
                last_start = last_start.max(t);
            }
        }
        let ended = lifecycle_terminal_time(&record);
        if truthy_number(ended) && ended > last_terminal {
            last_terminal = ended;
        }
    }
    last_start > last_terminal
}

pub fn wire_has_open_turn(agent: &AgentWire) -> bool {
    let (text, truncated) = read_tail(&agent.wire, 4 * 1024 * 1024);
    tail_has_open_turn(&text, truncated)
}

fn pre_prompt_config_time(agent: &AgentWire) -> Option<i64> {
    let (text, _) = read_tail(&agent.wire, 65_536);
    let last_line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    let v: Value = serde_json::from_str(last_line).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("config.update") {
        return None;
    }
    v.get("time").and_then(Value::as_f64).and_then(|t| {
        if t.is_finite() && t > 0.0 {
            Some(t as i64)
        } else {
            None
        }
    })
}

pub fn non_main_prompt_owner_from_times(
    main_cfg_time: Option<i64>,
    nonmain_cfg_times: &[(String, i64)],
    now_ms: i64,
) -> Option<String> {
    let mut best: Option<(&str, i64)> = None;
    for (aid, t) in nonmain_cfg_times {
        if aid.is_empty() || aid == "main" {
            continue;
        }
        let age = now_ms.saturating_sub(*t);
        if !(-5_000..=5_000).contains(&age) {
            continue;
        }
        let better = match best {
            None => true,
            Some((baid, bt)) => *t > bt || (*t == bt && aid.as_str() < baid),
        };
        if better {
            best = Some((aid.as_str(), *t));
        }
    }
    let (aid, t_nm) = best?;
    if let Some(mt) = main_cfg_time {
        let m_age = now_ms.saturating_sub(mt);
        if (-5_000..=5_000).contains(&m_age) && mt >= t_nm {
            return None;
        }
    }
    Some(aid.to_string())
}

pub fn non_main_prompt_owner(paths: &Paths, session_id: &str, now_ms: i64) -> Option<String> {
    if session_id.trim().is_empty() {
        return None;
    }
    let mut main_cfg_time: Option<i64> = None;
    let mut nonmain: Vec<(String, i64)> = Vec::new();
    for w in list_agent_wires(paths, session_id) {
        let m_age = now_ms.saturating_sub(w.mtime_ms as i64);
        if !(-5_000..=15_000).contains(&m_age) {
            continue;
        }
        if let Some(ct) = pre_prompt_config_time(&w) {
            if w.agent_id == "main" {
                main_cfg_time = Some(ct);
            } else {
                nonmain.push((w.agent_id.clone(), ct));
            }
        }
    }
    non_main_prompt_owner_from_times(main_cfg_time, &nonmain, now_ms)
}

/// `runningSubagents(sessionId, sess, now)` (lib.mjs:812-823), hardened by L09: the union of
/// all markers (expired/legacy included), recently-active non-ended agent wires, and pending
/// main-wire Agent/AgentSwarm calls (deduplicated by agent_id).
pub fn running_subagents(
    paths: &Paths,
    session_id: &str,
    sess: Option<&Session>,
    now: i64,
) -> Vec<Marker> {
    running_subagents_excluding_call(paths, session_id, sess, now, None)
}

pub fn running_subagents_excluding_call(
    paths: &Paths,
    session_id: &str,
    sess: Option<&Session>,
    now: i64,
    exclude_call_id: Option<&str>,
) -> Vec<Marker> {
    build_running_units(paths, session_id, sess, now, exclude_call_id)
        .into_iter()
        .map(|u| Marker {
            agent_id: u.agent_id,
            started_at: u.started_at,
            source: u.source,
        })
        .collect()
}

const MARKER_SLOT_MATCH_WINDOW_MS: f64 = 120_000.0;
const MARKER_CALL_SKEW_MS: f64 = 30_000.0;

fn build_running_units(
    paths: &Paths,
    session_id: &str,
    sess: Option<&Session>,
    now: i64,
    exclude_call_id: Option<&str>,
) -> Vec<RunningSubagentUnit> {
    let states = list_subagent_wire_states(paths, session_id);
    let agents_lc: Vec<AgentLifecycle> = states.iter().map(|s| s.lifecycle.clone()).collect();
    let main = read_agent_call_proofs(paths, session_id);

    let is_terminal_for_call = |id: &str, call_time: f64| -> bool {
        agents_lc.iter().any(|a| {
            a.agent_id == id
                && a.state != LifecycleState::Running
                && a.last_terminal >= call_time
                && truthy_number(a.last_terminal)
        })
    };
    let labels_of = |call: &AgentCall| -> Vec<String> {
        let mut ls: Vec<String> = Vec::new();
        for s in [call.subagent_type.as_deref(), call.spawned_name.as_deref()]
            .into_iter()
            .flatten()
        {
            if !s.is_empty() && !ls.iter().any(|x| x == s) {
                ls.push(s.to_string());
            }
        }
        ls
    };

    let mut unit_labels: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();

    let mut wire_units: Vec<RunningSubagentUnit> = Vec::new();
    for s in &states {
        if (now as f64) - s.agent.mtime_ms > SUBAGENT_WIRE_ACTIVE_MS {
            continue;
        }
        if s.lifecycle.state == LifecycleState::Ended && !s.open_turn {
            continue;
        }
        let call = main
            .calls
            .iter()
            .filter(|c| call_linked_ids(c).contains(&s.agent.agent_id))
            .max_by(|a, b| {
                a.time
                    .partial_cmp(&b.time)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        if let Some(c) = call {
            unit_labels.insert(s.agent.agent_id.clone(), labels_of(c));
        }
        wire_units.push(RunningSubagentUnit {
            agent_id: s.agent.agent_id.clone(),
            started_at: s.agent.mtime_ms,
            source: "wire",
            linked_call_foreground: call.map(|c| !call_is_background(c)).unwrap_or(false),
            turn_id: call.and_then(|c| c.turn_id.clone()),
            step: call.and_then(|c| c.step),
            step_uuid: call.and_then(|c| c.step_uuid.clone()),
        });
    }

    let mut call_units: Vec<RunningSubagentUnit> = Vec::new();
    for call in &main.calls {
        let is_excluded = exclude_call_id.is_some_and(|ex| call.id == ex);
        let ids = call_linked_ids(call);
        let live_ids: Vec<String> = ids
            .iter()
            .filter(|id| !is_terminal_for_call(id, call.time))
            .cloned()
            .collect();
        let target_ids: Vec<String> = if is_excluded {
            live_ids
        } else {
            let (pending, _t) = agent_call_terminal_state(call, &agents_lc);
            if !pending {
                continue;
            }
            if !live_ids.is_empty() {
                live_ids
            } else if ids.is_empty() {
                vec![format!("call:{}", call.id)]
            } else {
                Vec::new()
            }
        };
        for id in target_ids {
            unit_labels
                .entry(id.clone())
                .or_insert_with(|| labels_of(call));
            if call_units.iter().any(|u| u.agent_id == id)
                || wire_units.iter().any(|u| u.agent_id == id)
            {
                continue;
            }
            call_units.push(RunningSubagentUnit {
                agent_id: id,
                started_at: call.time,
                source: "pending_call",
                linked_call_foreground: !call_is_background(call),
                turn_id: call.turn_id.clone(),
                step: call.step,
                step_uuid: call.step_uuid.clone(),
            });
        }
    }

    let mut base_units: Vec<RunningSubagentUnit> = Vec::new();
    for u in wire_units.into_iter().chain(call_units) {
        if !base_units.iter().any(|x| x.agent_id == u.agent_id) {
            base_units.push(u);
        }
    }

    let mut out: Vec<RunningSubagentUnit> = Vec::new();
    for m in subagent_markers_all(sess) {
        if base_units.iter().any(|u| u.agent_id == m.agent_id)
            || out.iter().any(|u| u.agent_id == m.agent_id)
        {
            continue;
        }
        let count = sess
            .and_then(|s| s.subagents.get(&m.agent_id))
            .and_then(|v| v.get("count"))
            .map(js_number)
            .filter(|n| n.is_finite() && *n > 0.0)
            .map(|n| n as usize)
            .unwrap_or(1);
        let label = m.agent_id.as_str();
        let live_units_for_label = base_units
            .iter()
            .filter(|u| {
                unit_labels
                    .get(&u.agent_id)
                    .map(|ls| ls.iter().any(|l| l == label))
                    .unwrap_or(false)
            })
            .count();
        let mut settled_ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut settled_placeholder_calls: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        for c in &main.calls {
            let matches_label = c.subagent_type.as_deref() == Some(label)
                || c.spawned_name.as_deref() == Some(label);
            if !matches_label {
                continue;
            }
            if !(m.started_at.is_finite()
                && m.started_at > 0.0
                && c.time + MARKER_SLOT_MATCH_WINDOW_MS >= m.started_at
                && c.time <= m.started_at + MARKER_CALL_SKEW_MS)
            {
                continue;
            }
            let linked = call_linked_ids(c);
            if linked.is_empty() {
                let is_excluded = exclude_call_id.is_some_and(|ex| ex == c.id);
                let (pending, _t) = agent_call_terminal_state(c, &agents_lc);
                let placeholder_id = format!("call:{}", c.id);
                let placeholder_live = !is_excluded
                    && pending
                    && base_units.iter().any(|u| {
                        u.agent_id == placeholder_id
                            && unit_labels
                                .get(&u.agent_id)
                                .map(|ls| ls.iter().any(|l| l == label))
                                .unwrap_or(false)
                    });
                if !placeholder_live {
                    settled_placeholder_calls.insert(c.id.clone());
                }
                continue;
            }
            for id in &linked {
                if is_terminal_for_call(id, c.time) {
                    settled_ids.insert(id.clone());
                }
            }
        }
        let settled_slots = settled_ids.len() + settled_placeholder_calls.len();
        let accounted = (live_units_for_label + settled_slots).min(count);
        let residual = count - accounted;
        for k in 0..residual {
            let marker_id = if k == 0 {
                m.agent_id.clone()
            } else {
                format!("{label}#marker-{k}")
            };
            if base_units.iter().any(|u| u.agent_id == marker_id)
                || out.iter().any(|u| u.agent_id == marker_id)
            {
                continue;
            }
            out.push(RunningSubagentUnit {
                agent_id: marker_id,
                started_at: m.started_at,
                source: "marker",
                linked_call_foreground: false,
                turn_id: None,
                step: None,
                step_uuid: None,
            });
        }
    }
    for u in base_units {
        if !out.iter().any(|x| x.agent_id == u.agent_id) {
            out.push(u);
        }
    }
    out
}

pub fn running_subagent_units_excluding_call(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    exclude_call_id: Option<&str>,
) -> crate::error::Result<Vec<RunningSubagentUnit>> {
    let now = now_ms();
    crate::caller::reconcile_session_subagents(paths, state, session_id, now)?;
    let sess = state.sessions.get(session_id);
    Ok(build_running_units(
        paths,
        session_id,
        sess,
        now,
        exclude_call_id,
    ))
}

pub fn find_main_tool_call_position(
    paths: &Paths,
    session_id: &str,
    tool_call_id: &str,
) -> Option<(Option<String>, Option<i64>, Option<String>)> {
    if tool_call_id.is_empty() {
        return None;
    }
    let wires = list_agent_wires(paths, session_id);
    let main = wires.iter().find(|a| a.agent_id == MAIN_AGENT_ID)?;
    let (tail_text, truncated) = read_tail(&main.wire, 16 * 1024 * 1024);
    let text = if truncated {
        read_range(&main.wire, 0, main.size)
    } else {
        tail_text
    };
    for line in text.lines().rev() {
        if !line.contains(tool_call_id) {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ev) = record.get("event").filter(|v| v.is_object()) else {
            continue;
        };
        if ev.get("type").and_then(Value::as_str) != Some("tool.call") {
            continue;
        }
        if ev.get("toolCallId").and_then(Value::as_str) != Some(tool_call_id) {
            continue;
        }
        let step = ev.get("step").and_then(Value::as_f64).map(|n| n as i64);
        return Some((
            opt_str(ev.get("turnId").or_else(|| record.get("turnId"))),
            step,
            opt_str(ev.get("stepUuid")),
        ));
    }
    None
}

/// Helper matching Node's `(wantedId || '').toString().trim()` for an optional property value.
pub fn wanted_id_from_value(wanted_id: Option<&Value>) -> Option<String> {
    let raw = match wanted_id {
        Some(v) if js_truthy(v) => js_string(v),
        _ => String::new(),
    };
    let trimmed = js_trim(&raw);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Convenience: current epoch ms (re-exported for tool code).
pub fn current_ms() -> i64 {
    now_ms()
}
