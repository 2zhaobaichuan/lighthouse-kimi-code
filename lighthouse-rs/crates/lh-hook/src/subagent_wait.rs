//! R9 subagent wait guard (PostToolUse exact `tool_call_id` ownership, never Pre guessing).
//!
//! Real host facts this module relies on:
//! - PreToolUse payload has no agent identity and `tool.call` is not yet in `wire.jsonl`, so Pre
//!   never blocks on the subagent wait guard (only shared `deny_actions` / strict scope still block Pre).
//! - PostToolUse payload carries `tool_call_id` and `tool_output` truncated to 2000 UTF-16 code units;
//!   `event.toolCallId == tool_call_id` in `agents/<id>/wire.jsonl` `tool.call` identifies the caller.
//! - `/steer` (`POST /api/v1/sessions/<sid>/steer`) resolves `mainAgentScope` when `agent_id` is omitted
//!   or `"main"`; we pass `"agent_id":"main"` explicitly AND only call it when `owner == "main"`.
//! - On host v2.10.0 `tool.result` is appended to `wire.jsonl` AFTER PostToolUse returns, while Bash's
//!   `agents/main/tasks/<taskId>/output.log` is closed before `afterExecute`. `updatedToolOutput` is
//!   returned only from losslessly recovered full text: wire `tool.result` pure text/pure text parts
//!   (with `tcid` line prefilter), or ONLY the newest non-empty `output.log` mtime candidate group
//!   (within 50ms of max mtime, group <=32 and byte-identical, mtime within `[now-120s, now+10s]`,
//!   <=256,000 bytes, valid UTF-8, UTF-16 prefix consistent, rewritten <=45,000 UTF-16). It NEVER falls
//!   back to older `output.log` files when the newest candidate fails any check; otherwise it omits
//!   `updatedToolOutput` and relies only on throttled `/steer` (skipped without local KAP server).

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use lh_core::api::{find_server_instance_for_session, read_server_token};
use lh_core::caller::{find_wire_tool_result_output, resolve_tool_call_owner};
use lh_core::config::Config;
use lh_core::error::{Error, Result};
use lh_core::js::js_number;
use lh_core::log::log;
use lh_core::paths::Paths;
use lh_core::steer_common::{self, SteerPostOutcome};
use lh_core::subagents::{MAIN_AGENT_ID, list_agent_wires};
use serde_json::{Value, json};

use crate::HookOutcome;
use crate::l15_guard::{
    L15_HTTP_GET_TIMEOUT_MS, L15_HTTP_POST_TIMEOUT_MS, fnv1a64_hex, safe_session_id_fragment,
};
use crate::l15_http::{L15Transport, LhCoreApiTransport, is_allowed_loopback_host};

pub const SUBAGENT_WAIT_STEER_MIN_INTERVAL_MS: i64 = 12_000;
pub const SUBAGENT_WAIT_STEER_LOCK_BUDGET_MS: u64 = 400;
pub const SUBAGENT_WAIT_MAX_REWRITE_UTF16: usize = 45_000;
pub const SUBAGENT_WAIT_MAX_LOG_FILE_BYTES: u64 = 256_000;
pub const SUBAGENT_WAIT_MAX_TASK_CANDIDATES: usize = 32;
const HOST_TOOL_OUTPUT_SLICE_UTF16: usize = 2_000;

const LIGHTHOUSE_WHITELIST_TAILS: [&str; 5] = [
    "get_context_status",
    "get_monitor_state",
    "defer_handoff",
    "record_continuation_directive",
    "record_scope_evidence",
];

fn is_wait_trunc_hash_shape(rest: &str) -> bool {
    let hex_part = rest.strip_prefix('-').unwrap_or(rest);
    hex_part.len() == 8 && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_lighthouse_wait_tail(tail: &str) -> bool {
    LIGHTHOUSE_WHITELIST_TAILS.contains(&tail)
        || tail
            .strip_prefix("record_co_")
            .map(is_wait_trunc_hash_shape)
            .unwrap_or(false)
        || tail
            .strip_prefix("record_sco_")
            .map(is_wait_trunc_hash_shape)
            .unwrap_or(false)
}

pub fn is_subagent_wait_whitelisted(tool_name: &str) -> bool {
    let lower = tool_name.trim().to_ascii_lowercase();
    if lower.contains("__") {
        let Some((before_tail, tail)) = lower.rsplit_once("__") else {
            return false;
        };
        let after_mcp = before_tail.strip_prefix("mcp__").unwrap_or(before_tail);
        let srv = after_mcp.split_once("__").map(|x| x.0).unwrap_or(after_mcp);
        let is_lighthouse_srv =
            srv == "lighthouse-assistant" || srv == "plugin-lighthouse_lighthouse-assistant";
        return is_lighthouse_srv && is_lighthouse_wait_tail(tail);
    }
    let compact: String = lower.chars().filter(|c| *c != '_').collect();
    matches!(
        compact.as_str(),
        "tasklist" | "taskoutput" | "todolist" | "selecttools"
    ) || is_lighthouse_wait_tail(&lower)
}

fn payload_str<'a>(payload: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for src in [
        Some(payload),
        payload.get("input_data"),
        payload.get("inputData"),
    ]
    .into_iter()
    .flatten()
    {
        for key in keys {
            if let Some(s) = src.get(*key).and_then(Value::as_str) {
                return Some(s);
            }
        }
    }
    None
}

pub fn build_subagent_wait_guidance(tool_name: &str, subs: &[String]) -> String {
    let count = subs.len();
    let ids = subs.join("、");
    format!(
        "【灯塔子代理等待保护 · 非用户输入】你（主会话）刚在 {count} 个后台子代理（{ids}）运行期间调用了非白名单工具 {tool_name}（本次由 PostToolUse 按 tool_call_id 精确匹配 main wire 确认调用者）。子代理尚未返回反馈；按老板规则主窗口必须停止继续干活。本工具已执行且本工具结果已返回（未谎称未执行、不截断原输出）。从现在起请立即停止调用任何非白名单工具：立即用一句简短进度说明结束本回合（子代理完成后宿主自动唤醒你），或调用白名单 TaskOutput 阻塞等待子代理结果。老板批准并行才可用专项授权 record_continuation_directive 豁免：传 action=\"grant\"、allow_subagent_parallel=true、session_id（本窗口ID）、goal_id（当前绑定目标ID）、source_quote（同一真实用户消息连续子串且含「子代理」或 subagent）及可选 minutes（默认60，1-1440），写入未过期 subagent_parallel_until 才生效（普通持续指令 grant 不豁免；撤销传 action=\"revoke\"、allow_subagent_parallel=true 与真原话）；老板也可在 config.json 设 subagent_parallel_approved=true 或临时设 subagent_wait_guard=false。如需暂停换窗提醒可用白名单 defer_handoff（主会话专属，子代理冒充仍拒）。白名单只含内置 TaskList/TaskOutput/TodoList/select_tools 与灯塔自身 server（精确 lighthouse-assistant 或 plugin-lighthouse_lighthouse-assistant）的 get_context_status/get_monitor_state/defer_handoff/record_continuation_directive/record_scope_evidence（含 record_co_/record_sco_ 截断名），不含 TaskStop/Agent/request_window_switch/Write/Bash/Read/Grep。"
    )
}

pub fn build_subagent_wait_steer_body(
    session_id: &str,
    text: &str,
    now_ms: i64,
    salt: &str,
) -> Value {
    let sid_frag: String = safe_session_id_fragment(session_id)
        .chars()
        .take(32)
        .collect();
    let hash = fnv1a64_hex(format!("{text}|{salt}").as_bytes());
    let prompt_id = format!("lh-wait-{sid_frag}-{now_ms}-{hash}");
    json!({
        "content": [{"type": "text", "text": text}],
        "agent_id": "main",
        "metadata": {"lighthouse_guard": "subagent_wait"},
        "prompt_id": prompt_id,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitSteerOutcome {
    SkippedThrottled,
    SkippedPrecheck,
    SentOk,
    TimeoutAfterSend,
    Failed(u16),
}

struct SidecarLockGuard {
    path: PathBuf,
}

impl Drop for SidecarLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn acquire_sidecar_lock(lock_path: &Path, budget_ms: u64) -> Option<SidecarLockGuard> {
    let start = Instant::now();
    loop {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)
        {
            Ok(_) => {
                return Some(SidecarLockGuard {
                    path: lock_path.to_path_buf(),
                });
            }
            Err(_) => {
                let removed_stale = std::fs::metadata(lock_path)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|mt| std::time::SystemTime::now().duration_since(mt).ok())
                    .map(|age| age > Duration::from_secs(30))
                    .unwrap_or(false)
                    && std::fs::remove_file(lock_path).is_ok();
                if removed_stale {
                    continue;
                }
                if start.elapsed() >= Duration::from_millis(budget_ms) {
                    return None;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn write_sidecar_at(target: &Path, at_ms: i64) -> std::io::Result<()> {
    let dir = match target.parent() {
        Some(d) => d,
        None => Path::new("."),
    };
    let name = target
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "sidecar".to_string());
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        crate::l15_guard::fnv1a64_hex(format!("{target:?}").as_bytes())
    ));
    let bytes = serde_json::to_vec(&json!({"last_steer_at": at_ms}))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Err(e) = std::fs::write(&tmp, &bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn read_sidecar_at(target: &Path) -> i64 {
    std::fs::read_to_string(target)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("last_steer_at").and_then(Value::as_i64))
        .unwrap_or(0)
}

fn rollback_sidecar_claim(lock_path: &Path, sidecar_path: &Path, claimed_at: i64, prev_at: i64) {
    if let Some(_guard) = acquire_sidecar_lock(lock_path, 200)
        && read_sidecar_at(sidecar_path) == claimed_at
    {
        let _ = write_sidecar_at(sidecar_path, prev_at);
    }
}

pub fn run_wait_steer_with_transport(
    paths: &Paths,
    session_id: &str,
    now_ms: i64,
    text: &str,
    transport: &dyn L15Transport,
) -> WaitSteerOutcome {
    let dir = paths.state_dir.join("subagent_wait_steer");
    if std::fs::create_dir_all(&dir).is_err() {
        return WaitSteerOutcome::SkippedThrottled;
    }
    let stem = format!(
        "{}-{}",
        safe_session_id_fragment(session_id)
            .chars()
            .take(32)
            .collect::<String>(),
        fnv1a64_hex(session_id.as_bytes())
    );
    let lock_path = dir.join(format!("{stem}.lock"));
    let sidecar_path = dir.join(format!("{stem}.json"));

    let claim_prev = {
        let Some(_guard) = acquire_sidecar_lock(&lock_path, SUBAGENT_WAIT_STEER_LOCK_BUDGET_MS)
        else {
            return WaitSteerOutcome::SkippedThrottled;
        };
        let prev_at = read_sidecar_at(&sidecar_path);
        let effective_prev = if prev_at > now_ms.saturating_add(60_000) {
            0
        } else {
            prev_at
        };
        if effective_prev > 0
            && now_ms.saturating_sub(effective_prev) < SUBAGENT_WAIT_STEER_MIN_INTERVAL_MS
        {
            return WaitSteerOutcome::SkippedThrottled;
        }
        if steer_common::l15_steer_sent_recently(
            paths,
            session_id,
            now_ms,
            SUBAGENT_WAIT_STEER_MIN_INTERVAL_MS,
        ) {
            return WaitSteerOutcome::SkippedThrottled;
        }
        if write_sidecar_at(&sidecar_path, now_ms).is_err() {
            return WaitSteerOutcome::SkippedThrottled;
        }
        effective_prev
    };

    if !steer_common::precheck_turn_activity(transport, session_id, L15_HTTP_GET_TIMEOUT_MS) {
        rollback_sidecar_claim(&lock_path, &sidecar_path, now_ms, claim_prev);
        log(
            paths,
            &format!("subagent-wait-steer skip reason=activity-precheck sid={session_id}"),
        );
        return WaitSteerOutcome::SkippedPrecheck;
    }

    let salt = format!("{session_id}|{now_ms}");
    let body = build_subagent_wait_steer_body(session_id, text, now_ms, &salt);
    match steer_common::post_steer(transport, session_id, &body, L15_HTTP_POST_TIMEOUT_MS) {
        SteerPostOutcome::SentOk => {
            log(paths, &format!("subagent-wait-steer ok sid={session_id}"));
            WaitSteerOutcome::SentOk
        }
        SteerPostOutcome::TimeoutAfterSend => {
            log(
                paths,
                &format!(
                    "subagent-wait-steer timeout-after-send sid={session_id} note=dispatched_cooldown"
                ),
            );
            WaitSteerOutcome::TimeoutAfterSend
        }
        SteerPostOutcome::Failed(status) => {
            rollback_sidecar_claim(&lock_path, &sidecar_path, now_ms, claim_prev);
            log(
                paths,
                &format!("subagent-wait-steer failed sid={session_id} status={status}"),
            );
            WaitSteerOutcome::Failed(status)
        }
    }
}

pub fn maybe_send_wait_steer(
    paths: &Paths,
    session_id: &str,
    now_ms: i64,
    text: &str,
) -> WaitSteerOutcome {
    let Some(inst) = find_server_instance_for_session(paths, session_id, now_ms) else {
        return WaitSteerOutcome::SkippedPrecheck;
    };
    if !is_allowed_loopback_host(&inst.host) {
        return WaitSteerOutcome::SkippedPrecheck;
    }
    let Some(token) = read_server_token(paths).filter(|t| !t.trim().is_empty()) else {
        return WaitSteerOutcome::SkippedPrecheck;
    };
    let Some(transport) = LhCoreApiTransport::new(inst, token) else {
        return WaitSteerOutcome::SkippedPrecheck;
    };
    run_wait_steer_with_transport(paths, session_id, now_ms, text, &transport)
}

fn host_tool_output_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                if item.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(t) = item.get("text").and_then(Value::as_str)
                {
                    out.push_str(t);
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// Checks `full_text` matches what the host sliced into `payload.tool_output` (`slice(0, 2000)` on
/// UTF-16 code units): exact equality when `pto` has <2000 UTF-16 units (provably untruncated),
/// exact UTF-16 prefix match when `pto` has 2000 units (may be truncated).
fn slice_prefix_consistent(full_text: &str, pto: &str) -> bool {
    let pto_u: Vec<u16> = pto.encode_utf16().collect();
    let mut fu = full_text.encode_utf16();
    for unit in &pto_u {
        if fu.next() != Some(*unit) {
            return false;
        }
    }
    if pto_u.len() < HOST_TOOL_OUTPUT_SLICE_UTF16 {
        fu.next().is_none()
    } else {
        true
    }
}

fn all_text_parts(v: &Value) -> bool {
    match v {
        Value::Array(items) => items.iter().all(|p| {
            p.get("type").and_then(Value::as_str) == Some("text")
                && p.get("text").and_then(Value::as_str).is_some()
        }),
        _ => false,
    }
}

/// Bound reconstruction to ONLY the newest non-empty `output.log` candidate group (never falls
/// back to older files when the newest fails any check):
/// - max mtime among all non-empty `output.log`; candidates within `<50ms` of that max;
/// - candidate set must have exactly ONE distinct byte content and `<=` group size cap;
/// - unique newest candidate mtime in `[now - 120s, now + 10s]`, size `<= 256_000` bytes, valid UTF-8,
///   UTF-16 prefix consistent with `payload.tool_output` and total rewritten UTF-16 within limit.
fn reconstruct_from_main_output_logs(
    paths: &Paths,
    session_id: &str,
    pto: &str,
    suffix: &str,
    now_ms: i64,
) -> Option<Value> {
    let main_wire = list_agent_wires(paths, session_id)
        .into_iter()
        .find(|w| w.agent_id == MAIN_AGENT_ID)?;
    let main_dir = main_wire.wire.parent()?.to_path_buf();
    let tasks_dir = main_dir.join("tasks");
    let mut non_empty: Vec<(i64, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(&tasks_dir).ok()?.flatten() {
        let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
        if !is_dir {
            continue;
        }
        let log_path = entry.path().join("output.log");
        let Ok(meta) = std::fs::metadata(&log_path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        non_empty.push((mtime_ms, log_path));
    }
    let max_mtime = non_empty.iter().map(|(m, _)| *m).max()?;
    let latest_group: Vec<&(i64, PathBuf)> = non_empty
        .iter()
        .filter(|(m, _)| (max_mtime - m).abs() < 50)
        .collect();
    if latest_group.is_empty() || latest_group.len() > SUBAGENT_WAIT_MAX_TASK_CANDIDATES {
        return None;
    }

    let mut distinct_bytes: HashSet<Vec<u8>> = HashSet::new();
    for (_, path) in &latest_group {
        let Ok(bytes) = std::fs::read(path) else {
            return None;
        };
        distinct_bytes.insert(bytes);
        if distinct_bytes.len() != 1 {
            return None;
        }
    }
    let bytes = distinct_bytes.into_iter().next()?;

    if max_mtime < now_ms.saturating_sub(120_000) || max_mtime > now_ms.saturating_add(10_000) {
        return None;
    }
    if bytes.len() > SUBAGENT_WAIT_MAX_LOG_FILE_BYTES as usize || bytes.is_empty() {
        return None;
    }
    let full = std::str::from_utf8(&bytes).ok()?;
    if !slice_prefix_consistent(full, pto) {
        return None;
    }
    if full.encode_utf16().count() + suffix.encode_utf16().count() > SUBAGENT_WAIT_MAX_REWRITE_UTF16
    {
        return None;
    }
    Some(Value::String(format!("{full}{suffix}")))
}

fn build_updated_tool_output(
    paths: &Paths,
    session_id: &str,
    tool_name: &str,
    tool_call_id: &str,
    pto: Option<&str>,
    suffix: &str,
    now_ms: i64,
) -> Option<Value> {
    let pto = pto?;
    if let Some(out_val) =
        find_wire_tool_result_output(paths, session_id, MAIN_AGENT_ID, tool_call_id)
    {
        let text = host_tool_output_text(&out_val)?;
        if !slice_prefix_consistent(&text, pto) {
            return None;
        }
        match &out_val {
            Value::String(s) => {
                if s.encode_utf16().count() + suffix.encode_utf16().count()
                    > SUBAGENT_WAIT_MAX_REWRITE_UTF16
                {
                    return None;
                }
                return Some(Value::String(format!("{s}{suffix}")));
            }
            Value::Array(parts) if all_text_parts(&out_val) => {
                let mut new_parts = parts.clone();
                new_parts.push(json!({"type": "text", "text": suffix}));
                let total_text =
                    host_tool_output_text(&Value::Array(new_parts.clone())).unwrap_or_default();
                if total_text.encode_utf16().count() > SUBAGENT_WAIT_MAX_REWRITE_UTF16 {
                    return None;
                }
                return Some(Value::Array(new_parts));
            }
            _ => return None,
        }
    }

    if tool_name.trim() == "Bash" {
        return reconstruct_from_main_output_logs(paths, session_id, pto, suffix, now_ms);
    }
    None
}

pub fn post_tool_wait_intervention(
    paths: &Paths,
    session_id: &str,
    cfg: &Config,
    payload: &Value,
    now: i64,
) -> Result<Option<HookOutcome>> {
    post_tool_wait_intervention_with_transport(paths, session_id, cfg, payload, now, None)
}

pub fn post_tool_wait_intervention_with_transport(
    paths: &Paths,
    session_id: &str,
    cfg: &Config,
    payload: &Value,
    now: i64,
    steer_transport: Option<&dyn L15Transport>,
) -> Result<Option<HookOutcome>> {
    if !cfg.subagent_wait_guard_enabled() || cfg.subagent_parallel_approved() {
        return Ok(None);
    }
    let tool_name = payload_str(payload, &["tool_name"])
        .unwrap_or("")
        .trim()
        .to_string();
    if tool_name.is_empty() || is_subagent_wait_whitelisted(&tool_name) {
        return Ok(None);
    }
    let Some(tool_call_id) = payload_str(payload, &["tool_call_id", "toolCallId"])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };

    let owner = resolve_tool_call_owner(paths, session_id, tool_call_id, Some(&tool_name));
    if owner.as_deref() != Some(MAIN_AGENT_ID) {
        return Ok(None);
    }

    let mut st = lh_core::load_state(paths)?;
    let units = lh_core::subagents::running_subagent_units_excluding_call(
        paths,
        &mut st,
        session_id,
        Some(tool_call_id),
    )?;
    if units.is_empty() {
        return Ok(None);
    }
    let parallel_until = st
        .sessions
        .get(session_id)
        .and_then(|s| s.get_extra("subagent_parallel_until"))
        .map(js_number)
        .unwrap_or(0.0);
    if parallel_until.is_finite() && parallel_until > now as f64 {
        return Ok(None);
    }

    let cur_pos = lh_core::subagents::find_main_tool_call_position(paths, session_id, tool_call_id);
    let mut subs: Vec<String> = Vec::new();
    for u in &units {
        if u.linked_call_foreground || is_same_parallel_spawn(u, &cur_pos) {
            continue;
        }
        if !subs.contains(&u.agent_id) {
            subs.push(u.agent_id.clone());
        }
    }
    if subs.is_empty() {
        return Ok(None);
    }

    subs.sort();
    let guidance = build_subagent_wait_guidance(&tool_name, &subs);
    let steer_outcome = match steer_transport {
        Some(t) => run_wait_steer_with_transport(paths, session_id, now, &guidance, t),
        None => maybe_send_wait_steer(paths, session_id, now, &guidance),
    };

    let suffix = format!("\n\n{guidance}");
    let updated = build_updated_tool_output(
        paths,
        session_id,
        &tool_name,
        tool_call_id,
        payload_str(payload, &["tool_output"]),
        &suffix,
        now,
    );
    let stdout = match &updated {
        Some(val) => serde_json::to_string(&json!({
            "hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "updatedToolOutput": val,
            }
        }))
        .map_err(|e| Error::new(e.to_string()))?,
        None => String::new(),
    };
    log(
        paths,
        &format!(
            "subagent-wait-post {session_id} tool={tool_name} subs={} updated_output={} steer={steer_outcome:?}",
            subs.join(","),
            updated.is_some(),
        ),
    );
    Ok(Some(HookOutcome {
        exit_code: 0,
        stdout,
        stderr: String::new(),
    }))
}

fn is_same_parallel_spawn(
    u: &lh_core::subagents::RunningSubagentUnit,
    cur_pos: &Option<(Option<String>, Option<i64>, Option<String>)>,
) -> bool {
    let Some((cur_turn, cur_step, cur_su)) = cur_pos else {
        return false;
    };
    let turn_match = u
        .turn_id
        .as_deref()
        .zip(cur_turn.as_deref())
        .map(|(a, b)| a == b)
        .unwrap_or(false);
    if !turn_match {
        return false;
    }
    let step_match = u.step.is_some() && u.step == *cur_step;
    let su_match = u.step_uuid.as_deref().is_some() && u.step_uuid.as_deref() == cur_su.as_deref();
    step_match || su_match
}

pub fn subagent_wait_delivery_recheck_line(
    paths: &Paths,
    session_id: &str,
    payload: &Value,
) -> Option<String> {
    let pid = payload_str(payload, &["prompt_id", "promptId"]).unwrap_or("");
    let text = lh_core::governance::hook::message_text_of(payload);
    let by_prefix = !lh_core::governance::hook::has_non_plugin_prompt_id(payload)
        && text
            .as_deref()
            .map(|t| {
                t.trim_start()
                    .starts_with("【灯塔子代理等待保护 · 非用户输入】")
            })
            .unwrap_or(false);
    if !pid.starts_with("lh-wait-") && !by_prefix {
        return None;
    }

    let now_ms_i64 = chrono_now_ms(paths);
    let guard_off = lh_core::load_config(paths)
        .map(|c| !c.subagent_wait_guard_enabled())
        .unwrap_or(false);
    let mut st = lh_core::load_state(paths).ok()?;
    let units =
        lh_core::subagents::running_subagent_units_excluding_call(paths, &mut st, session_id, None)
            .unwrap_or_default();
    let parallel_until = st
        .sessions
        .get(session_id)
        .and_then(|s| s.get_extra("subagent_parallel_until"))
        .map(js_number)
        .unwrap_or(0.0);
    let parallel_active = parallel_until.is_finite() && parallel_until > now_ms_i64 as f64;

    let mut ids: Vec<String> = Vec::new();
    for u in &units {
        if !u.linked_call_foreground && !ids.contains(&u.agent_id) {
            ids.push(u.agent_id.clone());
        }
    }

    if guard_off || parallel_active || ids.is_empty() {
        Some(
            "【灯塔子代理等待保护 · 送达复核】上条等待提醒经宿主排队延迟送达；此刻实时复核已无运行中的后台子代理（或守卫已停用/已获并行授权），上条「子代理尚未返回反馈」与立即停手指令已失效作废。请忽略上条停止指令，继续按老板当前任务正常工作。"
                .to_string(),
        )
    } else {
        Some(format!(
            "【灯塔子代理等待保护 · 送达复核】此刻实时复核仍有 {} 个后台子代理运行中（{}），上条提醒仍适用；主窗口请结束本回合等待或用白名单 TaskOutput 等待（老板最新指令优先）。",
            ids.len(),
            ids.join("、")
        ))
    }
}

fn chrono_now_ms(paths: &Paths) -> i64 {
    let _ = paths;
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
