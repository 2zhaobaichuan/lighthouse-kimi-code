//! Subagent isolation read side (lib.mjs:568-825): agent wires, caller-proof lookups,
//! lifecycle parsing, termination inspection and marker reconciliation.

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

/// `readAgentLifecycle(agent)` (lib.mjs:670-692): scans the last 4 MB of an agent wire.
pub fn read_agent_lifecycle(agent: &AgentWire) -> AgentLifecycle {
    let (tail_text, truncated) = read_tail(&agent.wire, 4 * 1024 * 1024);
    let mut lines: Vec<&str> = tail_text.split('\n').collect();
    if truncated && !lines.is_empty() {
        lines.remove(0);
    }
    let mut last_start = 0.0f64;
    let mut last_terminal = 0.0f64;
    let mut parse_error = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let record: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                parse_error = true;
                continue;
            }
        };
        let event = match record.get("event") {
            Some(v) if v.is_object() => v.clone(),
            _ => Value::Object(Map::new()),
        };
        let event_type = first_truthy_string(&record, &event, "type");
        let time = lifecycle_record_time(&record);
        if (event_type == "agent.turn.started" || event_type == "turn.started")
            && truthy_number(time)
            && time > last_start
        {
            last_start = time;
        }
        let ended = lifecycle_terminal_time(&record);
        if truthy_number(ended) && ended > last_terminal {
            last_terminal = ended;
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
    AgentLifecycle {
        agent_id: agent.agent_id.clone(),
        wire: agent.wire.clone(),
        mtime_ms: agent.mtime_ms,
        size: agent.size,
        last_start,
        last_terminal,
        state,
        parse_error,
    }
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

/// `readAgentCallProofs(sessionId)` (lib.mjs:711-745).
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
    let mut complete = true;
    let mut calls: Vec<AgentCall> = Vec::new();
    for line in text.split('\n') {
        if line.is_empty() {
            continue;
        }
        let record: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                complete = false;
                continue;
            }
        };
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
            let call = AgentCall {
                id: call_id.clone(),
                time: lifecycle_record_time(&record),
                background: args.get("run_in_background") == Some(&Value::Bool(true)),
                resume: args
                    .get("resume")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                result: None,
            };
            match existing {
                Some(idx) => calls[idx] = call,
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
                agent_ids: output_agent_ids(result.get("output").unwrap_or(&Value::Null)),
            });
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
    match &call.result {
        None => {
            let resumed = call
                .resume
                .as_deref()
                .and_then(|resume| agents.iter().find(|a| a.agent_id == resume));
            match resumed {
                Some(agent) if agent.last_terminal >= call.time => {
                    terminal_at = agent.last_terminal;
                }
                _ => pending = true,
            }
        }
        Some(result) if result.is_error => {
            terminal_at = result.time;
        }
        Some(result) if call.background => {
            let ids = &result.agent_ids;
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
    let mut agents: Vec<AgentLifecycle> = list_agent_wires(paths, session_id)
        .iter()
        .filter(|a| a.agent_id != MAIN_AGENT_ID)
        .map(read_agent_lifecycle)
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
    let mut out: Vec<Marker> = subagent_markers_all(sess);
    for agent in list_agent_wires(paths, session_id) {
        if agent.agent_id == MAIN_AGENT_ID {
            continue;
        }
        if (now as f64) - agent.mtime_ms > SUBAGENT_WIRE_ACTIVE_MS {
            continue;
        }
        let lifecycle = read_agent_lifecycle(&agent);
        if lifecycle.state == LifecycleState::Ended && !wire_has_open_turn(&agent) {
            continue;
        }
        if out.iter().any(|m| m.agent_id == agent.agent_id) {
            continue;
        }
        out.push(Marker {
            agent_id: agent.agent_id.clone(),
            started_at: agent.mtime_ms,
            source: "wire",
        });
    }
    let agents: Vec<AgentLifecycle> = list_agent_wires(paths, session_id)
        .iter()
        .filter(|a| a.agent_id != MAIN_AGENT_ID)
        .map(read_agent_lifecycle)
        .collect();
    let main = read_agent_call_proofs(paths, session_id);
    for call in &main.calls {
        let (pending, _terminal) = agent_call_terminal_state(call, &agents);
        if !pending {
            continue;
        }
        let agent_id = if let Some(resume) = call.resume.as_ref().filter(|s| !s.is_empty()) {
            resume.clone()
        } else if let Some(first) = call
            .result
            .as_ref()
            .and_then(|r| r.agent_ids.first())
            .filter(|s| !s.is_empty())
        {
            first.clone()
        } else {
            format!("call:{}", call.id)
        };
        if out.iter().any(|m| m.agent_id == agent_id) {
            continue;
        }
        out.push(Marker {
            agent_id,
            started_at: call.time,
            source: "pending_call",
        });
    }
    out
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
