//! Caller-source verification for the write tools (mcp-server.mjs:110-212): tool-name
//! matchers, `findRecentToolCall`, `assertMainCaller`, and session subagent reconciliation.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::governance::hook::{tool_input_of, tool_name_of};
use crate::js::{js_string, js_trim, js_truthy, utf16_len};
use crate::lock::{UpdateOptions, update_state};
use crate::log::log;
use crate::paths::Paths;
use crate::state::{Session, State, load_state};
use crate::subagents::{
    MAIN_AGENT_ID, list_agent_wires, read_tail, reconcile_subagent_markers,
    running_subagents_excluding_call, subagent_markers_all,
};
use crate::time_util::now_ms;

const RETRY_DELAYS_MS: [u64; 4] = [50, 150, 350, 500];
const PENDING_CALLS_TTL_MS: i64 = 60_000;
const PENDING_CALLS_FUTURE_SKEW_MS: i64 = 5_000;
const PENDING_PROOFS_MAX_KEEP: usize = 64;
const CONSUMED_PROOF_TTL_MS: i64 = 600_000;
const CONSUMED_PROOF_MAX_KEEP: usize = 512;
const PROTECTED_TOOL_BASES: [&str; 5] = [
    "request_window_switch",
    "adopt_handoff",
    "defer_handoff",
    "record_continuation_directive",
    "record_intent_review",
];
const NO_PROOF_REASON: &str = "已短暂等待 wire.jsonl 落盘，仍无法从会话记录确认本次调用来自主会话。请核对本窗口 session_id 并重试；若这是子代理调用，请停止——子代理不得交班/暂停/绑定灯塔目标。";

static PROVENANCE_SEQ: AtomicU64 = AtomicU64::new(1);

fn name_string(name: Option<&Value>) -> String {
    match name {
        Some(v) if js_truthy(v) => js_string(v),
        _ => String::new(),
    }
}

fn is_stem_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'
}

fn is_hash_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

fn truncated_pair_ok(stem: &str, hash: &str, full_name: &str) -> bool {
    let stem_chars = stem.chars().count();
    let full_chars = full_name.chars().count();
    stem_chars >= 6
        && stem_chars < full_chars
        && hash.chars().count() >= 6
        && hash.chars().all(is_hash_char)
        && stem.chars().all(is_stem_char)
        && full_name.starts_with(stem)
}

fn is_truncated_tool_segment(seg: &str, full_name: &str) -> bool {
    if let Some((raw_stem, hash)) = seg.rsplit_once('-') {
        let stem = raw_stem.strip_suffix('_').unwrap_or(raw_stem);
        if truncated_pair_ok(stem, hash, full_name) {
            return true;
        }
    }
    if let Some((stem, hash)) = seg.rsplit_once('_')
        && truncated_pair_ok(stem, hash, full_name)
    {
        return true;
    }
    false
}

/// Unified MCP tool-name matcher: exact full name (`plain` or `...__full_name` after last `__`),
/// or host truncated segment (`<stem>[-_]<hash>` forms such as `record_co_-20324490` and
/// `request_wi_7e90185c`) with stem/hash length and charset constraints. No loose `contains`.
pub fn is_tool_caller_name(name: Option<&Value>, full_name: &str) -> bool {
    if full_name.is_empty() {
        return false;
    }
    let s = name_string(name).to_lowercase();
    if s.is_empty() {
        return false;
    }
    let seg = s.rsplit_once("__").map(|x| x.1).unwrap_or(s.as_str());
    if s == full_name || seg == full_name {
        return true;
    }
    if seg.starts_with(full_name) {
        return false;
    }
    is_truncated_tool_segment(seg, full_name)
}

/// `isSwitchToolName(name)` (mcp-server.mjs:117-120, unified exact/truncated matcher).
pub fn is_switch_tool_name(name: Option<&Value>) -> bool {
    is_tool_caller_name(name, "request_window_switch")
}

/// `isDeferToolName(name)` (mcp-server.mjs:122-124).
pub fn is_defer_tool_name(name: Option<&Value>) -> bool {
    is_tool_caller_name(name, "defer_handoff")
}

/// `isAdoptToolName(name)` (mcp-server.mjs:126-128).
pub fn is_adopt_tool_name(name: Option<&Value>) -> bool {
    is_tool_caller_name(name, "adopt_handoff")
}

pub fn is_continuation_tool_caller_name(name: Option<&Value>) -> bool {
    is_tool_caller_name(name, "record_continuation_directive")
}

fn recent_tool_name_matches(ev_name: Option<&Value>, tool_name: &str) -> bool {
    let full_lower = tool_name.trim().to_lowercase();
    if full_lower.is_empty() {
        return false;
    }
    if is_tool_caller_name(ev_name, &full_lower) {
        return true;
    }
    if let Some((_, seg)) = full_lower.rsplit_once("__")
        && seg != full_lower
    {
        return is_tool_caller_name(ev_name, seg);
    }
    false
}

fn args_object(ev: &Value) -> Option<&serde_json::Map<String, Value>> {
    ev.get("args").and_then(Value::as_object)
}

fn arg_or_empty_string(args: Option<&serde_json::Map<String, Value>>, key: &str) -> String {
    match args.and_then(|a| a.get(key)) {
        Some(v) if js_truthy(v) => js_string(v),
        _ => String::new(),
    }
}

fn arg_trimmed(args: Option<&serde_json::Map<String, Value>>, key: &str) -> String {
    js_trim(&arg_or_empty_string(args, key)).to_string()
}

fn norm_mode_field(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !js_trim(s).is_empty() => Some(js_trim(s).to_string()),
        _ => None,
    }
}

fn norm_str_array_field(v: Option<&Value>) -> Option<Value> {
    match v {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let mut strs: Vec<String> = items
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| x.to_string())
                })
                .collect();
            strs.sort();
            Some(Value::Array(strs.into_iter().map(Value::String).collect()))
        }
        Some(other) => Some(other.clone()),
    }
}

fn ev_call_id(ev: &Value, file: &std::path::Path, time: f64) -> String {
    ev.get("uuid")
        .filter(|v| js_truthy(v))
        .map(js_string)
        .or_else(|| ev.get("toolCallId").filter(|v| js_truthy(v)).map(js_string))
        .unwrap_or_else(|| format!("{}:{}", file.display(), time))
}

fn wire_args_map(ev: &Value) -> Option<&serde_json::Map<String, Value>> {
    ev.get("args")
        .and_then(Value::as_object)
        .or_else(|| ev.get("input").and_then(Value::as_object))
        .or_else(|| ev.get("arguments").and_then(Value::as_object))
}

/// Caller-proof matchers (mcp-server.mjs:181-212 plus L14 continuation).
#[derive(Debug, Clone)]
pub enum CallerMatcher {
    Switch {
        session_id: String,
        prompt: String,
        dry_run: bool,
    },
    Defer {
        session_id: String,
        /// `None` when `args.reason` was absent or null (matcher does not compare reason).
        reason_raw: Option<String>,
        minutes_raw: Option<Value>,
    },
    Adopt {
        session_id: String,
        handoff_id: String,
    },
    Continuation {
        session_id: String,
        goal_id: String,
        action: String,
        source_quote: String,
        mode: Option<Value>,
        scope: Option<Value>,
        stop_conditions: Option<Value>,
        allow_subagent_parallel: bool,
    },
    IntentMode {
        session_id: String,
        mode_action: String,
        scope_raw: String,
        source_quote: String,
    },
    RiskConsent {
        session_id: String,
        mode_action: String,
        scope_raw: String,
        source_quote: String,
        risk_consent: Value,
    },
    TaskInductionReq {
        session_id: String,
        requirement_updates: Value,
    },
    RecentTool {
        tool_name: String,
        tool_input: Option<Value>,
    },
}

impl CallerMatcher {
    pub fn matches(&self, ev: &Value) -> bool {
        match self {
            CallerMatcher::Switch {
                session_id,
                prompt,
                dry_run,
            } => {
                if !is_switch_tool_name(ev.get("name")) {
                    return false;
                }
                let args = args_object(ev);
                if arg_trimmed(args, "session_id") != *session_id {
                    return false;
                }
                let wire_dry = args
                    .and_then(|a| a.get("dry_run"))
                    .map(js_truthy)
                    .unwrap_or(false);
                if wire_dry != *dry_run {
                    return false;
                }
                let p = arg_trimmed(args, "handoff_prompt");
                if p == *prompt {
                    return true;
                }
                if utf16_len(&p) != utf16_len(prompt) {
                    return false;
                }
                let p_units: Vec<u16> = p.encode_utf16().take(200).collect();
                let pr_units: Vec<u16> = prompt.encode_utf16().take(200).collect();
                p_units == pr_units
            }
            CallerMatcher::Defer {
                session_id,
                reason_raw,
                minutes_raw,
            } => {
                if !is_defer_tool_name(ev.get("name")) {
                    return false;
                }
                let args = args_object(ev);
                if arg_trimmed(args, "session_id") != *session_id {
                    return false;
                }
                if let Some(raw) = reason_raw
                    && arg_or_empty_string(args, "reason") != *raw
                {
                    return false;
                }
                let ma = crate::tools::defer::normalize_defer_minutes(minutes_raw.as_ref());
                let mb = crate::tools::defer::normalize_defer_minutes(
                    args.and_then(|a| a.get("minutes")),
                );
                (ma - mb).abs() < 1e-9
            }
            CallerMatcher::Adopt {
                session_id,
                handoff_id,
            } => {
                if !is_adopt_tool_name(ev.get("name")) {
                    return false;
                }
                let args = args_object(ev);
                arg_trimmed(args, "session_id") == *session_id
                    && arg_trimmed(args, "handoff_id") == *handoff_id
            }
            CallerMatcher::Continuation {
                session_id,
                goal_id,
                action,
                source_quote,
                mode,
                scope,
                stop_conditions,
                allow_subagent_parallel,
            } => {
                if !is_continuation_tool_caller_name(ev.get("name")) {
                    return false;
                }
                let args = args_object(ev);
                arg_trimmed(args, "session_id") == *session_id
                    && arg_trimmed(args, "goal_id") == *goal_id
                    && arg_trimmed(args, "action") == *action
                    && arg_trimmed(args, "source_quote") == js_trim(source_quote)
                    && norm_mode_field(mode.as_ref())
                        == norm_mode_field(args.and_then(|a| a.get("mode")))
                    && norm_str_array_field(scope.as_ref())
                        == norm_str_array_field(args.and_then(|a| a.get("scope")))
                    && norm_str_array_field(stop_conditions.as_ref())
                        == norm_str_array_field(args.and_then(|a| a.get("stop_conditions")))
                    && *allow_subagent_parallel
                        == (args.and_then(|a| a.get("allow_subagent_parallel"))
                            == Some(&Value::Bool(true)))
            }
            CallerMatcher::IntentMode {
                session_id,
                mode_action,
                scope_raw,
                source_quote,
            } => {
                if !is_tool_caller_name(ev.get("name"), "record_intent_review") {
                    return false;
                }
                let args = args_object(ev);
                let wire_scope = args
                    .and_then(|a| a.get("scope"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                arg_trimmed(args, "session_id") == *session_id
                    && arg_trimmed(args, "mode_action") == *mode_action
                    && wire_scope == scope_raw.as_str()
                    && arg_trimmed(args, "source_quote") == js_trim(source_quote)
            }
            CallerMatcher::RiskConsent {
                session_id,
                mode_action,
                scope_raw,
                source_quote,
                risk_consent,
            } => {
                if !is_tool_caller_name(ev.get("name"), "record_intent_review") {
                    return false;
                }
                let args = args_object(ev);
                let wire_scope = args
                    .and_then(|a| a.get("scope"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                arg_trimmed(args, "session_id") == *session_id
                    && arg_trimmed(args, "mode_action") == *mode_action
                    && wire_scope == scope_raw.as_str()
                    && arg_trimmed(args, "source_quote") == js_trim(source_quote)
                    && args.and_then(|a| a.get("risk_consent")) == Some(risk_consent)
            }
            CallerMatcher::TaskInductionReq {
                session_id,
                requirement_updates,
            } => {
                if !is_tool_caller_name(ev.get("name"), "record_task_induction") {
                    return false;
                }
                let args = args_object(ev);
                arg_trimmed(args, "session_id") == *session_id
                    && args.and_then(|a| a.get("requirement_updates")) == Some(requirement_updates)
            }
            CallerMatcher::RecentTool {
                tool_name,
                tool_input,
            } => {
                if !recent_tool_name_matches(ev.get("name"), tool_name) {
                    return false;
                }
                if let Some(want) = tool_input.as_ref().filter(|v| !v.is_null()) {
                    let Some(want_map) = want.as_object() else {
                        return false;
                    };
                    return wire_args_map(ev) == Some(want_map);
                }
                true
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct CallerHit {
    pub agent_id: String,
    pub time: f64,
    pub tool: Option<Value>,
    pub file: PathBuf,
    pub call_id: String,
}

fn truthy_number(n: f64) -> bool {
    n != 0.0 && !n.is_nan()
}

fn scan_recent_tool_calls<F: FnMut(CallerHit)>(
    paths: &Paths,
    session_id: &str,
    matcher: &CallerMatcher,
    window_ms: f64,
    max_bytes: u64,
    mut visit: F,
) {
    if session_id.is_empty() {
        return;
    }
    let now = now_ms();
    let now_f = now as f64;
    for agent in list_agent_wires(paths, session_id) {
        let (text, truncated) = read_tail(&agent.wire, max_bytes);
        if text.is_empty() {
            continue;
        }
        let mut lines: Vec<&str> = text.split('\n').collect();
        if truncated && !lines.is_empty() {
            lines.remove(0);
        }
        for line in lines {
            if line.is_empty() || !line.contains("\"tool.call\"") {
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
            let time = {
                let raw = record
                    .get("time")
                    .filter(|v| js_truthy(v))
                    .or_else(|| ev.get("time").filter(|v| js_truthy(v)));
                match raw {
                    Some(v) => crate::js::js_number(v),
                    None => 0.0,
                }
            };
            if !truthy_number(time) || time > now_f + 60_000.0 || now_f - time > window_ms {
                continue;
            }
            if !matcher.matches(ev) {
                continue;
            }
            visit(CallerHit {
                agent_id: agent.agent_id.clone(),
                time,
                tool: ev.get("name").filter(|v| js_truthy(v)).cloned(),
                call_id: ev_call_id(ev, &agent.wire, time),
                file: agent.wire.clone(),
            });
        }
    }
}

/// `findRecentToolCall(sessionId, matcher, {windowMs, maxBytes})` (lib.mjs:603-632).
pub fn find_recent_tool_call(
    paths: &Paths,
    session_id: &str,
    matcher: &CallerMatcher,
    window_ms: f64,
    max_bytes: u64,
) -> Option<CallerHit> {
    let mut best: Option<CallerHit> = None;
    scan_recent_tool_calls(paths, session_id, matcher, window_ms, max_bytes, |hit| {
        let better = match &best {
            None => true,
            Some(b) => hit.time > b.time,
        };
        if better {
            best = Some(hit);
        }
    });
    best
}

/// Latest matching `tool.call` within `window_ms` separately for main and non-main agent wires.
pub fn find_recent_main_and_sub_tool_calls(
    paths: &Paths,
    session_id: &str,
    matcher: &CallerMatcher,
    window_ms: f64,
    max_bytes: u64,
) -> (Option<CallerHit>, Option<CallerHit>) {
    let mut best_main: Option<CallerHit> = None;
    let mut best_sub: Option<CallerHit> = None;
    scan_recent_tool_calls(paths, session_id, matcher, window_ms, max_bytes, |hit| {
        if hit.agent_id == MAIN_AGENT_ID {
            if best_main
                .as_ref()
                .map(|b| hit.time > b.time)
                .unwrap_or(true)
            {
                best_main = Some(hit);
            }
        } else if best_sub.as_ref().map(|b| hit.time > b.time).unwrap_or(true) {
            best_sub = Some(hit);
        }
    });
    (best_main, best_sub)
}

fn proof_entry_valid(it: &Value, cutoff: f64) -> bool {
    let at_ok = it
        .get("at")
        .and_then(Value::as_f64)
        .map(|at| at.is_finite() && at >= cutoff)
        .unwrap_or(false);
    let id_ok = it
        .get("id")
        .and_then(Value::as_str)
        .map(|id| !id.is_empty())
        .unwrap_or(false);
    at_ok && id_ok
}

fn prune_proof_items(raw: Option<&Value>, now: i64) -> Vec<Value> {
    let cutoff = (now - CONSUMED_PROOF_TTL_MS) as f64;
    raw.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|it| proof_entry_valid(it, cutoff))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn tail_matches_base(tail: &str, expected_base: &str) -> bool {
    if tail == expected_base {
        return true;
    }
    match expected_base {
        "request_window_switch" => tail.starts_with("request_wi_"),
        "record_continuation_directive" => tail.starts_with("record_co_"),
        "record_intent_review" => tail.starts_with("record_in_"),
        "record_task_induction" => is_truncated_tool_segment(tail, expected_base),
        "adopt_handoff" => tail.starts_with("adopt_ha_"),
        _ => false,
    }
}

/// Matches hook `tool_name` against a protected base tool name. Bare names (no `__`) match exact
/// base or bare truncated prefix. Any `__`-qualified name (`mcp__...` or server-qualified) requires
/// the server segment to be EXACTLY `lighthouse-assistant` or `plugin-lighthouse_lighthouse-assistant`
/// before matching the tool segment (full base or truncated prefix). Foreign servers such as
/// `mcp__evil__defer_handoff` or `mcp__plugin-lighthouse__record_co_-20324490` never match.
pub fn hook_tool_matches_base(raw_tool_name: &str, expected_base: &str) -> bool {
    let s = raw_tool_name.trim();
    if s.is_empty() || expected_base.is_empty() {
        return false;
    }
    if s.contains("__") {
        let after_mcp = s.strip_prefix("mcp__").unwrap_or(s);
        let Some((srv, tail)) = after_mcp.split_once("__") else {
            return false;
        };
        if srv != "plugin-lighthouse_lighthouse-assistant" && srv != "lighthouse-assistant" {
            return false;
        }
        return tail_matches_base(tail, expected_base);
    }
    tail_matches_base(s, expected_base)
}

fn safe_session_file_stem(session_id: &str) -> String {
    let stem: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if stem.is_empty() {
        "_".to_string()
    } else {
        stem
    }
}

fn fnv1a64_hex(data: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn is_safe_tcid_file_stem(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn tool_call_id_file_stem(tool_call_id: &str) -> String {
    if is_safe_tcid_file_stem(tool_call_id) {
        tool_call_id.to_string()
    } else {
        format!("~{}", fnv1a64_hex(tool_call_id.as_bytes()))
    }
}

/// Per-session pending caller-proof directory `<state_dir>/caller_proofs/<safe_sid>/`.
/// Public so tests derive blocker/file paths from the exact production rule.
pub fn caller_proofs_session_dir(paths: &Paths, session_id: &str) -> PathBuf {
    paths
        .state_dir
        .join("caller_proofs")
        .join(safe_session_file_stem(session_id))
}

/// Exact file path for one `tool_call_id` pending proof inside that session's directory.
pub fn caller_proof_file_path(paths: &Paths, session_id: &str, tool_call_id: &str) -> PathBuf {
    caller_proofs_session_dir(paths, session_id).join(format!(
        "{}.json",
        tool_call_id_file_stem(tool_call_id.trim())
    ))
}

fn entry_sort_key(v: &Value) -> (i64, String) {
    let at = v.get("at").and_then(Value::as_i64).unwrap_or(0);
    let id = v.get("id").and_then(Value::as_str).unwrap_or("");
    (at, id.to_string())
}

/// Best-effort lock-free garbage collection of expired (>60s) and oldest-beyond-64 `.json` files.
/// Correctness NEVER depends on GC succeeding: readers independently filter `at` and newest 64.
fn gc_session_proofs_dir(dir: &Path, now_ms: i64) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut live: Vec<(PathBuf, i64, String)> = Vec::new();
    for entry in rd.flatten().take(256) {
        let p = entry.path();
        if p.extension().and_then(|s| s.to_str()) != Some("json") || !p.is_file() {
            continue;
        }
        let parsed = std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let at_ms = parsed
            .as_ref()
            .and_then(|v| v.get("at").and_then(Value::as_i64))
            .unwrap_or_else(|| {
                std::fs::metadata(&p)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(now_ms)
            });
        if now_ms.saturating_sub(at_ms) > PENDING_CALLS_TTL_MS {
            let _ = std::fs::remove_file(&p);
            continue;
        }
        let key = parsed
            .as_ref()
            .map(entry_sort_key)
            .unwrap_or((at_ms, String::new()));
        live.push((p, key.0, key.1));
    }
    if live.len() > PENDING_PROOFS_MAX_KEEP {
        live.sort_by(|a, b| (a.1, a.2.as_str(), &a.0).cmp(&(b.1, b.2.as_str(), &b.0)));
        let remove_n = live.len() - PENDING_PROOFS_MAX_KEEP;
        for (p, _, _) in live.into_iter().take(remove_n) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Lock-free read of pending per-call `.json` files under `<caller_proofs>/<safe_sid>/`.
/// Skips `.tmp`/non-`.json` files and filename/`tool_call_id` mismatches; logs and skips corrupt
/// files without panicking or discarding valid sibling proofs. Returns newest 64 entries by
/// `(at, id)` sorted ascending. Never reads or writes `state.json`.
pub(crate) fn read_pending_entries(paths: &Paths, session_id: &str) -> Vec<Value> {
    let dir = caller_proofs_session_dir(paths, session_id);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut items: Vec<Value> = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|s| s.to_str()) != Some("json") || !p.is_file() {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        let Ok(text) = std::fs::read_to_string(&p) else {
            log(
                paths,
                &format!("caller-proof-read-skip session={session_id} file={fname}"),
            );
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&text) else {
            log(
                paths,
                &format!("caller-proof-corrupt-skip session={session_id} file={fname}"),
            );
            continue;
        };
        let tc = entry_tool_call_id(&val);
        if tc.is_empty() {
            log(
                paths,
                &format!("caller-proof-no-tcid-skip session={session_id} file={fname}"),
            );
            continue;
        }
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if stem != tool_call_id_file_stem(tc) {
            log(
                paths,
                &format!("caller-proof-filename-mismatch session={session_id} file={fname}"),
            );
            continue;
        }
        items.push(val);
    }
    items.sort_by_key(entry_sort_key);
    if items.len() > PENDING_PROOFS_MAX_KEEP {
        let drop_n = items.len() - PENDING_PROOFS_MAX_KEEP;
        items.drain(0..drop_n);
    }
    items
}

/// Writes ONE lock-free atomic per-call pending proof file on Pre allow (`exit_code == 0`).
/// File is `<caller_proofs>/<safe_sid>/<tcid-or-hash>.json` containing a single JSON object
/// `{id, tool_call_id, tool, input, at}` (never `caller_agent`), via unique tmp + `fs::rename`.
/// Returns `Err` on any real I/O/serialization failure or blocked target (directory/corrupt existing
/// file), which the Pre wrapper converts into `exit_code = 2` so an unrecorded call never executes.
/// Non-protected tools and missing `tool_call_id` return `Ok(())` with zero filesystem writes.
/// Never touches `state.json` or `state.lock`, never `sync_all`, never creates `.lock` files.
pub fn record_pending_caller_tool_call(
    paths: &Paths,
    session_id: &str,
    payload: &Value,
    now_ms: i64,
) -> Result<()> {
    let Some(raw_tool) = tool_name_of(payload) else {
        return Ok(());
    };
    let base_protected = PROTECTED_TOOL_BASES
        .iter()
        .any(|b| hook_tool_matches_base(&raw_tool, b));
    let req_updates_protected = !base_protected
        && hook_tool_matches_base(&raw_tool, "record_task_induction")
        && tool_input_of(payload)
            .and_then(|ti| ti.get("requirement_updates"))
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());
    if !base_protected && !req_updates_protected {
        return Ok(());
    }
    if session_id.trim().is_empty() {
        return Ok(());
    }
    let Some(tool_call_id) = ["tool_call_id", "toolCallId"]
        .iter()
        .filter_map(|k| payload.get(*k).and_then(Value::as_str).map(str::trim))
        .find(|s| !s.is_empty())
    else {
        return Ok(());
    };

    let target = caller_proof_file_path(paths, session_id, tool_call_id);
    if target.exists() {
        let meta = std::fs::metadata(&target)
            .map_err(|e| Error::new(format!("读取已有凭据文件元数据失败：{e}")))?;
        if meta.is_dir() {
            return Err(Error::new("目标凭据路径已存在且为目录，拒绝覆盖"));
        }
        let existing_txt = std::fs::read_to_string(&target)
            .map_err(|e| Error::new(format!("读取已有同名凭据文件失败：{e}")))?;
        let existing_val: Value = serde_json::from_str(&existing_txt)
            .map_err(|e| Error::new(format!("已有同名凭据文件 JSON 损坏：{e}")))?;
        // 幂等仅按 tool_call_id 复用既有文件（此处不比 input/tool/id）。
        // 后续 MCP 视图选择会重核 input/tool 匹配，且 commit_caller_proof_in_lock 在提交锁内重跑同一纯函数；
        // 故同名异 input 预置文件只会导致安全 fail-closed 拒而不会越权放行。
        if entry_tool_call_id(&existing_val) == tool_call_id {
            return Ok(());
        }
        return Err(Error::new("已有同名凭据文件 tool_call_id 不一致，拒绝覆盖"));
    }

    let dir = caller_proofs_session_dir(paths, session_id);
    if dir.exists() {
        let is_dir = std::fs::metadata(&dir)
            .map(|m| m.is_dir())
            .map_err(|e| Error::new(format!("检查凭据目录失败：{e}")))?;
        if !is_dir {
            return Err(Error::new("会话凭据目录路径被普通文件占用，无法创建目录"));
        }
    } else {
        std::fs::create_dir_all(&dir)
            .map_err(|e| Error::new(format!("创建会话凭据目录失败：{e}")))?;
    }

    let input_val = match tool_input_of(payload) {
        Some(v) if v.is_object() => v.clone(),
        _ => json!({}),
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = PROVENANCE_SEQ.fetch_add(1, Ordering::SeqCst);
    let provenance_id = format!("{:032x}{:08x}{:016x}", nanos, std::process::id(), seq);
    let entry = json!({
        "id": provenance_id,
        "tool_call_id": tool_call_id,
        "tool": raw_tool,
        "input": input_val,
        "at": now_ms,
    });
    let bytes =
        serde_json::to_vec(&entry).map_err(|e| Error::new(format!("序列化凭据失败：{e}")))?;
    let tmp_path = dir.join(format!(".tmp-{}-{seq}-{nanos}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp_path, &bytes) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::new(format!("写入临时凭据文件失败：{e}")));
    }
    if let Err(e) = std::fs::rename(&tmp_path, &target) {
        // Idempotent race: another Pre for the same tool_call_id already landed the same proof.
        let raced_ok = target.is_file()
            && std::fs::read_to_string(&target)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .map(|v| entry_tool_call_id(&v) == tool_call_id)
                .unwrap_or(false);
        let _ = std::fs::remove_file(&tmp_path);
        if raced_ok {
            gc_session_proofs_dir(&dir, now_ms);
            return Ok(());
        }
        return Err(Error::new(format!("原子替换凭据文件失败：{e}")));
    }

    gc_session_proofs_dir(&dir, now_ms);
    Ok(())
}

fn matcher_expected_base(matcher: &CallerMatcher) -> Option<&'static str> {
    match matcher {
        CallerMatcher::Switch { .. } => Some("request_window_switch"),
        CallerMatcher::Defer { .. } => Some("defer_handoff"),
        CallerMatcher::Continuation { .. } => Some("record_continuation_directive"),
        CallerMatcher::Adopt { .. } => Some("adopt_handoff"),
        CallerMatcher::IntentMode { .. } => Some("record_intent_review"),
        CallerMatcher::RiskConsent { .. } => Some("record_intent_review"),
        CallerMatcher::TaskInductionReq { .. } => Some("record_task_induction"),
        CallerMatcher::RecentTool { .. } => None,
    }
}

fn consumed_id_set(sess: &Session) -> HashSet<String> {
    sess.extra
        .get("consumed_caller_proofs")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|it| {
                    it.get("id")
                        .and_then(Value::as_str)
                        .or_else(|| it.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn entry_tool_call_id(entry: &Value) -> &str {
    entry
        .get("tool_call_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
}

fn normalized_entry_input(entry: &Value) -> Value {
    match entry.get("input") {
        Some(v) if v.is_object() => v.clone(),
        _ => json!({}),
    }
}

/// Single shared candidate filter used by BOTH `select_main_provenance` and `build_provenance_view`:
/// unconsumed non-empty `id`, `at` in `[now_ms - 60_000, now_ms + 5_000]`, `tool` matching `expected_base`,
/// and normalized `input` matching `matcher`.
fn is_provenance_candidate(
    entry: &Value,
    consumed_ids: &HashSet<String>,
    matcher: &CallerMatcher,
    expected_base: &str,
    now_ms: i64,
) -> bool {
    let Some(id) = entry
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    if consumed_ids.contains(id) {
        return false;
    }
    let Some(at) = entry.get("at").and_then(Value::as_i64) else {
        return false;
    };
    if at < now_ms - PENDING_CALLS_TTL_MS || at > now_ms + PENDING_CALLS_FUTURE_SKEW_MS {
        return false;
    }
    let tool = entry.get("tool").and_then(Value::as_str).unwrap_or("");
    if !hook_tool_matches_base(tool, expected_base) {
        return false;
    }
    matcher.matches(&json!({
        "type": "tool.call",
        "name": expected_base,
        "args": normalized_entry_input(entry),
    }))
}

#[derive(Debug, Clone)]
pub struct ProvenanceView {
    pub owners: HashMap<String, String>,
    pub all_resolved: bool,
    pub unproven_non_main_calls: bool,
}

impl Default for ProvenanceView {
    fn default() -> Self {
        Self {
            owners: HashMap::new(),
            all_resolved: true,
            unproven_non_main_calls: false,
        }
    }
}

struct ScannedWireCall {
    agent_id: String,
    tcid: String,
    name: String,
    args: Option<serde_json::Map<String, Value>>,
    time: f64,
    ev: Value,
}

/// Read-only attribution view resolved by `tool_call_id` (`Pre.tool_call_id`) against `event.toolCallId`
/// in every agent `wire.jsonl` of the session (never `event.uuid`, never `state.json`, no locks).
/// Candidates are pre-filtered by `is_provenance_candidate`; zero candidates returns immediately with
/// zero directory/wire reads. A `tool_call_id` absent from all wire files stays absent from `owners`
/// (`all_resolved=false` so caller retries async wire flush); a `tool_call_id` present in wire with
/// non-matching params/tool or multiple owner agentIds maps to `"unknown"` (deterministic non-main).
pub fn build_provenance_view(
    paths: &Paths,
    session_id: &str,
    matcher: &CallerMatcher,
    pending_entries: &[Value],
    now_ms: i64,
) -> ProvenanceView {
    let Some(expected_base) = matcher_expected_base(matcher) else {
        return ProvenanceView::default();
    };
    let no_consumed = HashSet::new();
    let candidates: Vec<&Value> = pending_entries
        .iter()
        .filter(|e| is_provenance_candidate(e, &no_consumed, matcher, expected_base, now_ms))
        .collect();
    if candidates.is_empty() {
        return ProvenanceView::default();
    }

    let mut wanted: HashSet<String> = HashSet::new();
    let mut tc_inputs: HashMap<String, Vec<Value>> = HashMap::new();
    let mut has_empty_tcid = false;
    for entry in &candidates {
        let tc = entry_tool_call_id(entry);
        if tc.is_empty() {
            has_empty_tcid = true;
            continue;
        }
        wanted.insert(tc.to_string());
        tc_inputs
            .entry(tc.to_string())
            .or_default()
            .push(normalized_entry_input(entry));
    }

    let scan = scan_session_tool_wires(paths, session_id, 8 * 1024 * 1024, true, false, None);

    let mut owners: HashMap<String, String> = HashMap::new();
    for (tc, cand_inputs) in &tc_inputs {
        if let Some(owner) =
            tc_owner_from_scan(&scan.calls, tc, Some(cand_inputs.as_slice()), &|n| {
                hook_tool_matches_base(n, expected_base)
            })
        {
            owners.insert(tc.clone(), owner);
        }
    }
    let all_resolved = !has_empty_tcid && wanted.iter().all(|tc| owners.contains_key(tc));

    let min_t = (now_ms - PENDING_CALLS_TTL_MS) as f64;
    let max_t = (now_ms + PENDING_CALLS_FUTURE_SKEW_MS) as f64;
    let mut unproven_non_main_calls = false;
    for call in &scan.calls {
        if call.agent_id == MAIN_AGENT_ID {
            continue;
        }
        if !call.tcid.is_empty() && wanted.contains(&call.tcid) {
            continue;
        }
        if !call.tcid.is_empty() && scan.completed_tcids.contains(&call.tcid) {
            continue;
        }
        if !truthy_number(call.time) || call.time < min_t || call.time > max_t {
            continue;
        }
        if !hook_tool_matches_base(&call.name, expected_base) {
            continue;
        }
        if matcher.matches(&call.ev) {
            unproven_non_main_calls = true;
            break;
        }
    }

    ProvenanceView {
        owners,
        all_resolved,
        unproven_non_main_calls,
    }
}

struct ToolWireScan {
    calls: Vec<ScannedWireCall>,
    completed_tcids: HashSet<String>,
    json_parsed_lines: usize,
}

/// Single wire scanner for both R7 provenance (`build_provenance_view`) and R9 Post owner
/// attribution. Pre-filters lines by substrings BEFORE `serde_json` parsing:
/// - always skips lines without `"tool.call"` (and without `"tool.result"` when `parse_results`);
/// - when `tcid_substr` is `Some`, only lines containing that exact `tool_call_id` substring and
///   matching `event.toolCallId` after parse are collected (and `tool.result` lines skipped);
/// - `reverse_lines` iterates each wire's tail lines newest-first;
/// - `stop_on_owner_conflict` (used only by `resolve_tool_call_owner`) returns early as soon as
///   ≥2 distinct owner agent directories have a matching `tool.call` (guaranteed `unknown`).
fn scan_session_tool_wires(
    paths: &Paths,
    session_id: &str,
    max_bytes: u64,
    parse_results: bool,
    reverse_lines: bool,
    tcid_substr: Option<&str>,
) -> ToolWireScan {
    let mut scanned: Vec<ScannedWireCall> = Vec::new();
    let mut completed_tcids: HashSet<String> = HashSet::new();
    let mut json_parsed_lines = 0usize;
    for agent in list_agent_wires(paths, session_id) {
        let (text, truncated) = read_tail(&agent.wire, max_bytes);
        if text.is_empty() {
            continue;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let iter: Box<dyn Iterator<Item = (usize, &str)> + '_> = if reverse_lines {
            Box::new(lines.iter().enumerate().rev().map(|(i, s)| (i, *s)))
        } else {
            Box::new(lines.iter().enumerate().map(|(i, s)| (i, *s)))
        };
        for (idx, line) in iter {
            if truncated && idx == 0 {
                continue;
            }
            if line.is_empty() {
                continue;
            }
            let has_call = line.contains("\"tool.call\"");
            if !has_call && (!parse_results || !line.contains("\"tool.result\"")) {
                continue;
            }
            if let Some(tc) = tcid_substr
                && !line.contains(tc)
            {
                continue;
            }
            json_parsed_lines += 1;
            let Ok(record) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(ev) = record.get("event").filter(|v| v.is_object()) else {
                continue;
            };
            match ev.get("type").and_then(Value::as_str) {
                Some("tool.result") if parse_results => {
                    if let Some(tc) = ev
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        completed_tcids.insert(tc.to_string());
                    }
                }
                Some("tool.call") => {
                    let call_tcid = ev.get("toolCallId").and_then(Value::as_str).unwrap_or("");
                    if let Some(tc) = tcid_substr
                        && call_tcid != tc
                    {
                        continue;
                    }
                    let time = {
                        let raw = record
                            .get("time")
                            .filter(|v| js_truthy(v))
                            .or_else(|| ev.get("time").filter(|v| js_truthy(v)));
                        match raw {
                            Some(v) => crate::js::js_number(v),
                            None => 0.0,
                        }
                    };
                    scanned.push(ScannedWireCall {
                        agent_id: agent.agent_id.clone(),
                        tcid: call_tcid.to_string(),
                        name: ev
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        args: wire_args_map(ev).cloned(),
                        time,
                        ev: ev.clone(),
                    });
                    if tcid_substr.is_some() && scanned.len() >= 2 {
                        let mut owners: HashSet<&str> = HashSet::new();
                        for c in &scanned {
                            owners.insert(c.agent_id.as_str());
                            if owners.len() >= 2 {
                                return ToolWireScan {
                                    calls: std::mem::take(&mut scanned),
                                    completed_tcids,
                                    json_parsed_lines,
                                };
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    ToolWireScan {
        calls: scanned,
        completed_tcids,
        json_parsed_lines,
    }
}

fn tc_owner_from_scan(
    calls: &[ScannedWireCall],
    tc: &str,
    cand_inputs: Option<&[Value]>,
    name_matches: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let mut found_any_call_with_tc = false;
    let mut own_set: HashSet<&str> = HashSet::new();
    for call in calls {
        if call.tcid != tc {
            continue;
        }
        found_any_call_with_tc = true;
        let args_ok = match cand_inputs {
            None => true,
            Some(list) => list.iter().any(|ci| {
                call.args
                    .as_ref()
                    .zip(ci.as_object())
                    .map(|(wm, cm)| wm == cm)
                    .unwrap_or(false)
            }),
        };
        if name_matches(&call.name) && args_ok {
            own_set.insert(call.agent_id.as_str());
        }
    }
    if !found_any_call_with_tc {
        return None;
    }
    Some(if own_set.len() == 1 {
        own_set.into_iter().next().unwrap_or("unknown").to_string()
    } else {
        "unknown".to_string()
    })
}

/// Shared `tool_call_id` (`event.toolCallId`) ownership resolution over every agent `wire.jsonl`
/// of `session_id`, built on the exact same `scan_session_tool_wires` + `tc_owner_from_scan` code as
/// R7 `build_provenance_view`. Returns `Some(agent_dir_id)` (`"main"` or `"agent-X"`) ONLY when a
/// matching `tool.call` (exact `name` when `tool_name` non-empty) resolves to exactly one owner
/// agent directory; returns `None` when not yet landed in any wire or ambiguous/conflicting (`unknown`).
/// Pure read-only: never reads `state.json`, never takes state locks, never writes files.
fn resolve_tool_call_owner_inner(
    paths: &Paths,
    session_id: &str,
    tool_call_id: &str,
    tool_name: Option<&str>,
) -> (Option<String>, usize) {
    let tc = tool_call_id.trim();
    if tc.is_empty() || session_id.trim().is_empty() {
        return (None, 0);
    }
    let tn = tool_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let name_matches = |n: &str| tn.as_deref().map(|want| n == want).unwrap_or(true);
    let scan = scan_session_tool_wires(paths, session_id, 8 * 1024 * 1024, false, true, Some(tc));
    let owner = tc_owner_from_scan(&scan.calls, tc, None, &name_matches).filter(|o| o != "unknown");
    (owner, scan.json_parsed_lines)
}

pub fn resolve_tool_call_owner(
    paths: &Paths,
    session_id: &str,
    tool_call_id: &str,
    tool_name: Option<&str>,
) -> Option<String> {
    resolve_tool_call_owner_inner(paths, session_id, tool_call_id, tool_name).0
}

/// Structural test/observability helper exposing how many lines `resolve_tool_call_owner` actually
/// JSON-parsed (proves line prefilter skipped unrelated history without flaky wall-clock asserts).
#[doc(hidden)]
pub fn resolve_tool_call_owner_parsed_line_count(
    paths: &Paths,
    session_id: &str,
    tool_call_id: &str,
    tool_name: Option<&str>,
) -> (Option<String>, usize) {
    resolve_tool_call_owner_inner(paths, session_id, tool_call_id, tool_name)
}

/// Finds the latest `tool.result` record with `event.toolCallId == tool_call_id` in the specified
/// agent's `wire.jsonl` and returns `event.result.output` (`Value::String` or content parts array).
/// Pure read-only; returns `None` if not yet on disk or `output` field absent.
pub fn find_wire_tool_result_output(
    paths: &Paths,
    session_id: &str,
    agent_id: &str,
    tool_call_id: &str,
) -> Option<Value> {
    let tc = tool_call_id.trim();
    if tc.is_empty() || session_id.trim().is_empty() || agent_id.is_empty() {
        return None;
    }
    let agent = list_agent_wires(paths, session_id)
        .into_iter()
        .find(|w| w.agent_id == agent_id)?;
    let (text, truncated) = read_tail(&agent.wire, 16 * 1024 * 1024);
    if text.is_empty() {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate().rev() {
        if truncated && idx == 0 {
            break;
        }
        if line.is_empty() || !line.contains("\"tool.result\"") || !line.contains(tc) {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ev) = record.get("event").filter(|v| v.is_object()) else {
            continue;
        };
        if ev.get("type").and_then(Value::as_str) != Some("tool.result") {
            continue;
        }
        if ev.get("toolCallId").and_then(Value::as_str) != Some(tc) {
            continue;
        }
        if let Some(out) = ev.get("result").and_then(|r| r.get("output")) {
            return Some(out.clone());
        }
    }
    None
}

/// Builds a `ProvenanceView` from standalone pending entries without reading `state.json` or locks.
pub fn provenance_view_for(
    paths: &Paths,
    session_id: &str,
    matcher: &CallerMatcher,
    now_ms: i64,
) -> ProvenanceView {
    let pending = read_pending_entries(paths, session_id);
    build_provenance_view(paths, session_id, matcher, &pending, now_ms)
}

/// Pure selection over standalone pending entries using the shared `is_provenance_candidate` filter
/// and pre-resolved `view.owners` (keyed by `tool_call_id`; missing tcid/unlanded tcid -> `"unknown"`).
/// `view.unproven_non_main_calls` adds an `"unknown"` non-main candidate. Main + non-main -> mixed
/// fail-closed; only non-main -> `不是主会话` or `来源不明`; only main -> newest `(id, at)`; none -> `NO_PROOF_REASON`.
pub fn select_main_provenance(
    pending_entries: &[Value],
    sess: &Session,
    matcher: &CallerMatcher,
    now_ms: i64,
    view: &ProvenanceView,
) -> std::result::Result<(String, i64), String> {
    let Some(expected_base) = matcher_expected_base(matcher) else {
        return Err(NO_PROOF_REASON.to_string());
    };
    let consumed_ids = consumed_id_set(sess);

    let mut main_cands: Vec<(i64, String)> = Vec::new();
    let mut non_main_cands: Vec<String> = Vec::new();

    for entry in pending_entries {
        if !is_provenance_candidate(entry, &consumed_ids, matcher, expected_base, now_ms) {
            continue;
        }
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let at = entry.get("at").and_then(Value::as_i64).unwrap_or(0);
        let caller_agent = view
            .owners
            .get(entry_tool_call_id(entry))
            .map(String::as_str)
            .unwrap_or("unknown");
        if caller_agent == MAIN_AGENT_ID {
            main_cands.push((at, id));
        } else {
            non_main_cands.push(caller_agent.to_string());
        }
    }

    if view.unproven_non_main_calls {
        non_main_cands.push("unknown".to_string());
    }

    if !main_cands.is_empty() && !non_main_cands.is_empty() {
        return Err(
            "检测到同名参数调用来源混杂，为安全起见本次不授权，请稍后重试（PreToolUse 来源凭据来源混杂）"
                .to_string(),
        );
    }
    if main_cands.is_empty() {
        if let Some(agent_id) = non_main_cands
            .iter()
            .find(|a| a.as_str() != "unknown" && !a.is_empty())
        {
            return Err(format!(
                "本次调用来自子代理 {agent_id}，不是主会话。子代理不得执行灯塔交班/暂停/目标绑定；请把结论返回主会话，由主会话决定是否交班。（2026-10-22 事故修复：子代理曾用父会话 session_id 触发换窗。）"
            ));
        }
        if !non_main_cands.is_empty() {
            return Err(
                "无法确认本次调用的主会话来源（PreToolUse 来源凭据 caller_agent=unknown，来源不明）"
                    .to_string(),
            );
        }
        return Err(NO_PROOF_REASON.to_string());
    }

    main_cands.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    main_cands
        .pop()
        .map(|(at, id)| (id, at))
        .ok_or_else(|| NO_PROOF_REASON.to_string())
}

/// Must be called inside the business's own `update_state`/`update_state_try` commit closure right
/// before it returns `Ok`: reads standalone pending file lock-free, reruns `select_main_provenance`
/// against in-lock `state` (`consumed_caller_proofs`) and pre-built `view` and requires the chosen id
/// to equal `call_id` (any pending entry added after `view` was built falls back to `unknown` and
/// fails closed), then pushes `{id, at}` to `consumed_caller_proofs` (10 min TTL prune, newest 512 kept)
/// in the SAME `state.json` write as business. On `Err` `update_state_try` aborts before `save_state`.
pub(crate) fn commit_caller_proof_in_lock(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    call_id: &str,
    matcher: &CallerMatcher,
    view: &ProvenanceView,
    now: i64,
) -> Result<()> {
    let pending = read_pending_entries(paths, session_id);
    {
        let Some(sess) = state.sessions.get(session_id) else {
            return Err(Error::new(format!("会话 {session_id} 不在助手状态里")));
        };
        match select_main_provenance(&pending, sess, matcher, now, view) {
            Ok((chosen_id, _)) if chosen_id == call_id => {}
            Ok(_) => {
                return Err(Error::new(
                    "PreToolUse 来源凭据在提交锁内复核失配（选中其它凭据），拒绝提交",
                ));
            }
            Err(reason) => {
                return Err(Error::new(format!(
                    "PreToolUse 来源凭据提交锁内复核失败：{reason}"
                )));
            }
        }
    }

    let sess = state
        .sessions
        .get_mut(session_id)
        .expect("session verified above");
    let mut items = prune_proof_items(sess.extra.get("consumed_caller_proofs"), now);
    items.push(json!({"id": call_id, "at": now}));
    items.sort_by(|a, b| {
        let at_a = a.get("at").and_then(Value::as_i64).unwrap_or(0);
        let at_b = b.get("at").and_then(Value::as_i64).unwrap_or(0);
        at_a.cmp(&at_b)
    });
    if items.len() > CONSUMED_PROOF_MAX_KEEP {
        items.drain(0..items.len() - CONSUMED_PROOF_MAX_KEEP);
    }
    sess.set_extra("consumed_caller_proofs", Value::Array(items));
    Ok(())
}

/// Symmetric rollback of a committed caller proof inside `update_state` lock when a reserved switch
/// rolls back: removes exact `call_id` from `consumed_caller_proofs` only (leaves the standalone
/// pending entry intact so it can be retried within its 60s TTL).
pub(crate) fn release_caller_proof_in_lock(state: &mut State, session_id: &str, call_id: &str) {
    if call_id.is_empty() {
        return;
    }
    let Some(sess) = state.sessions.get_mut(session_id) else {
        return;
    };
    let mut items = prune_proof_items(sess.extra.get("consumed_caller_proofs"), now_ms());
    items.retain(|it| it.get("id").and_then(Value::as_str) != Some(call_id));
    sess.set_extra("consumed_caller_proofs", Value::Array(items));
}

/// `reconcileSessionSubagents(state, sessionId)` (mcp-server.mjs:130-138). Reconciles in the
/// locked on-disk state, mirrors the result into `state`, and logs the recovery.
pub fn reconcile_session_subagents(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    now: i64,
) -> Result<()> {
    let has_markers = state
        .sessions
        .get(session_id)
        .map(|sess| !subagent_markers_all(Some(sess)).is_empty())
        .unwrap_or(false);
    if !has_markers {
        return Ok(());
    }
    let recovered = update_state(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: false,
        },
        |loaded| reconcile_subagent_markers(paths, loaded, session_id, now),
    )?;
    let Some(names) = recovered else {
        return Ok(());
    };
    if names.is_empty() {
        return Ok(());
    }
    if let Some(sess) = state.sessions.get_mut(session_id) {
        for name in &names {
            sess.subagents.remove(name);
        }
        sess.set_extra("subagent_last_seen", Value::from(now));
        log(
            paths,
            &format!("subagent-recovered {} {}", session_id, names.join(",")),
        );
    }
    Ok(())
}

/// `runningSubagentIds(state, sessionId)` (mcp-server.mjs:140-144).
pub fn running_subagent_ids(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
) -> Result<Vec<String>> {
    running_subagent_ids_excluding_call(paths, state, session_id, None)
}

pub fn running_subagent_ids_excluding_call(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    exclude_call_id: Option<&str>,
) -> Result<Vec<String>> {
    let now = now_ms();
    reconcile_session_subagents(paths, state, session_id, now)?;
    let sess = state.sessions.get(session_id);
    Ok(
        running_subagents_excluding_call(paths, session_id, sess, now, exclude_call_id)
            .into_iter()
            .map(|marker| marker.agent_id)
            .collect(),
    )
}

fn assert_main_caller_inner(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    action: &str,
    matcher: &CallerMatcher,
    allow_running_subagents: bool,
) -> Result<CallerHit> {
    if !allow_running_subagents {
        let subs = running_subagent_ids(paths, state, session_id)?;
        if !subs.is_empty() {
            return Err(Error::new(format!(
                "拒绝{action}：本会话有子代理正在运行或刚刚活跃（{}）。灯塔交班/人工接力绑定只能由主会话在子代理全部结束后发起；请先等子代理完成（或让它退出）。若它已经结束，插件会依据 wire/Agent 回执自动回收标记；证据不足时仍保持阻断，请勿跳过检查。（2.4 子代理隔离：子代理与主会话共用 session_id，不能只在参数里带 session_id 就当作主会话。）主窗口请勿继续刷其它工具空等：应结束本回合让子代理继续运行（完成后宿主会自动唤醒），或调用 TaskOutput 阻塞等待子代理结果；如需暂停换窗提醒可调用 defer_handoff（子代理运行中也可调用）。",
                subs.join("、")
            )));
        }
    }
    let _ = state;
    let mut hit: Option<CallerHit> = None;
    let mut last_reason = NO_PROOF_REASON.to_string();
    let attempts = RETRY_DELAYS_MS
        .iter()
        .map(|delay| Some(*delay))
        .chain(std::iter::once(None));
    for delay in attempts {
        let now_i = now_ms();
        let pending = read_pending_entries(paths, session_id);
        let st = load_state(paths)?;
        if let Some(sess) = st.sessions.get(session_id) {
            let view = build_provenance_view(paths, session_id, matcher, &pending, now_i);
            match select_main_provenance(&pending, sess, matcher, now_i, &view) {
                Ok((pid, entry_at)) => {
                    let entry_tool = pending
                        .iter()
                        .find(|e| e.get("id").and_then(Value::as_str) == Some(pid.as_str()))
                        .and_then(|e| e.get("tool").and_then(Value::as_str))
                        .unwrap_or("unknown")
                        .to_string();
                    hit = Some(CallerHit {
                        agent_id: MAIN_AGENT_ID.to_string(),
                        time: entry_at as f64,
                        tool: Some(Value::String(entry_tool)),
                        file: caller_proofs_session_dir(paths, session_id),
                        call_id: pid,
                    });
                    break;
                }
                Err(reason) => {
                    last_reason = reason;
                    if view.all_resolved {
                        break;
                    }
                }
            }
        }
        match delay {
            Some(ms) => thread::sleep(Duration::from_millis(ms)),
            None => break,
        }
    }
    if hit.is_some() && !allow_running_subagents {
        let mut fresh = crate::state::load_state(paths)?;
        let subs_after = running_subagent_ids(paths, &mut fresh, session_id)?;
        if !subs_after.is_empty() {
            return Err(Error::new(format!(
                "拒绝{action}：等待调用凭据期间检测到子代理正在运行或刚刚活跃（{}），请等其全部结束。主窗口请勿继续刷其它工具空等，应结束本回合或用 TaskOutput 阻塞等待子代理完成（完成后宿主自动唤醒）；如需暂停提醒可调用 defer_handoff（子代理运行中也可调用）。",
                subs_after.join("、")
            )));
        }
    }
    let Some(hit) = hit else {
        return Err(Error::new(format!("拒绝{action}：{last_reason}")));
    };
    Ok(hit)
}

/// `assertMainCaller({state, sessionId, action, matcher})` (mcp-server.mjs:146-179).
pub fn assert_main_caller(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    action: &str,
    matcher: &CallerMatcher,
) -> Result<CallerHit> {
    assert_main_caller_inner(paths, state, session_id, action, matcher, false)
}

/// Main-caller wire proof check that tolerates running subagents (for `defer_handoff` and
/// `record_continuation_directive`); `hit.agent_id == MAIN_AGENT_ID` is still enforced.
pub fn assert_main_caller_allow_subagents(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    action: &str,
    matcher: &CallerMatcher,
) -> Result<CallerHit> {
    assert_main_caller_inner(paths, state, session_id, action, matcher, true)
}
