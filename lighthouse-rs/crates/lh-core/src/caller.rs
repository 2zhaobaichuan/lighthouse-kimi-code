//! Caller-source verification for the write tools (mcp-server.mjs:110-212): tool-name
//! matchers, `findRecentToolCall`, `assertMainCaller`, and session subagent reconciliation.

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::error::{Error, Result};
use crate::js::{js_string, js_trim, js_truthy, utf16_len};
use crate::lock::{UpdateOptions, update_state};
use crate::log::log;
use crate::paths::Paths;
use crate::state::State;
use crate::subagents::{
    CALLER_PROOF_WINDOW_MS, MAIN_AGENT_ID, list_agent_wires, read_tail, reconcile_subagent_markers,
    running_subagents, subagent_markers_all,
};
use crate::time_util::now_ms;

const RETRY_DELAYS_MS: [u64; 4] = [50, 150, 350, 500];
const PROOF_SMALL_MAX_BYTES: u64 = 2 * 1024 * 1024;
const PROOF_LARGE_MAX_BYTES: u64 = 16 * 1024 * 1024;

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
    },
    IntentMode {
        session_id: String,
        mode_action: String,
        scope_raw: String,
        source_quote: String,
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
                true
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
            } => {
                if !is_continuation_tool_caller_name(ev.get("name")) {
                    return false;
                }
                let args = args_object(ev);
                arg_trimmed(args, "session_id") == *session_id
                    && arg_trimmed(args, "goal_id") == *goal_id
                    && arg_trimmed(args, "action") == *action
                    && arg_trimmed(args, "source_quote") == js_trim(source_quote)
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
        }
    }
}

#[derive(Debug, Clone)]
pub struct CallerHit {
    pub agent_id: String,
    pub time: f64,
    pub tool: Option<Value>,
    pub file: PathBuf,
}

fn truthy_number(n: f64) -> bool {
    n != 0.0 && !n.is_nan()
}

/// `findRecentToolCall(sessionId, matcher, {windowMs, maxBytes})` (lib.mjs:603-632).
pub fn find_recent_tool_call(
    paths: &Paths,
    session_id: &str,
    matcher: &CallerMatcher,
    window_ms: f64,
    max_bytes: u64,
) -> Option<CallerHit> {
    if session_id.is_empty() {
        return None;
    }
    let now = now_ms();
    let now_f = now as f64;
    let mut best: Option<CallerHit> = None;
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
            let better = match &best {
                None => true,
                Some(b) => time > b.time,
            };
            if better {
                best = Some(CallerHit {
                    agent_id: agent.agent_id.clone(),
                    time,
                    tool: ev.get("name").filter(|v| js_truthy(v)).cloned(),
                    file: agent.wire.clone(),
                });
            }
        }
    }
    best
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
    let now = now_ms();
    reconcile_session_subagents(paths, state, session_id, now)?;
    let sess = state.sessions.get(session_id);
    Ok(running_subagents(paths, session_id, sess, now)
        .into_iter()
        .map(|marker| marker.agent_id)
        .collect())
}

/// `assertMainCaller({state, sessionId, action, matcher})` (mcp-server.mjs:146-179).
pub fn assert_main_caller(
    paths: &Paths,
    state: &mut State,
    session_id: &str,
    action: &str,
    matcher: &CallerMatcher,
) -> Result<CallerHit> {
    let subs = running_subagent_ids(paths, state, session_id)?;
    if !subs.is_empty() {
        return Err(Error::new(format!(
            "拒绝{action}：本会话有子代理正在运行或刚刚活跃（{}）。灯塔交班/暂停/人工接力绑定只能由主会话在子代理全部结束后发起；请先等子代理完成（或让它退出）。若它已经结束，插件会依据 wire/Agent 回执自动回收标记；证据不足时仍保持阻断，请勿跳过检查。（2.4 子代理隔离：子代理与主会话共用 session_id，不能只在参数里带 session_id 就当作主会话。）",
            subs.join("、")
        )));
    }
    let mut hit: Option<CallerHit> = None;
    let attempts = RETRY_DELAYS_MS
        .iter()
        .map(|delay| Some(*delay))
        .chain(std::iter::once(None));
    for delay in attempts {
        hit = find_recent_tool_call(
            paths,
            session_id,
            matcher,
            CALLER_PROOF_WINDOW_MS,
            PROOF_SMALL_MAX_BYTES,
        )
        .or_else(|| {
            find_recent_tool_call(
                paths,
                session_id,
                matcher,
                CALLER_PROOF_WINDOW_MS,
                PROOF_LARGE_MAX_BYTES,
            )
        });
        if hit.is_some() {
            break;
        }
        match delay {
            Some(ms) => thread::sleep(Duration::from_millis(ms)),
            None => break,
        }
    }
    if hit.is_some() {
        let mut fresh = crate::state::load_state(paths)?;
        let subs_after = running_subagent_ids(paths, &mut fresh, session_id)?;
        if !subs_after.is_empty() {
            return Err(Error::new(format!(
                "拒绝{action}：等待调用凭据期间检测到子代理正在运行或刚刚活跃（{}），请等其全部结束。",
                subs_after.join("、")
            )));
        }
    }
    let Some(hit) = hit else {
        return Err(Error::new(format!(
            "拒绝{action}：已短暂等待 wire.jsonl 落盘，仍无法从会话记录确认本次调用来自主会话。请核对本窗口 session_id 并重试；若这是子代理调用，请停止——子代理不得交班/暂停/绑定灯塔目标。"
        )));
    };
    if hit.agent_id != MAIN_AGENT_ID {
        return Err(Error::new(format!(
            "拒绝{action}：本次调用来自子代理 {}，不是主会话。子代理不得执行灯塔交班/暂停/目标绑定；请把结论返回主会话，由主会话决定是否交班。（2026-10-22 事故修复：子代理曾用父会话 session_id 触发换窗。）",
            hit.agent_id
        )));
    }
    Ok(hit)
}
