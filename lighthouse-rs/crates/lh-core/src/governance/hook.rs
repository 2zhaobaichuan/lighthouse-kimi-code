//! Governance branch logic for hook channels: user-prompt-submit reminders, stop blocking,
//! pre-tool-use deny/scope checks and post-tool-use write-set auditing.
//!
//! Channel output contract (pure governance side):
//! - UPS returns reminder lines via return Vec (consumed by hook stdout which host appends).
//! - Pre non-block always returns empty PreToolOutcome (no dead stdout reminders); state records
//!   violations for Post `/steer` and next UPS delivery.
//! - Stop returns only `block_new` (`Some` maps to exit 2 + stderr in guard); never emits non-block
//!   reminder lines and never consumes `intent_missing_notified` or `induction_failed`.

use std::path::Path;

use lh_intent::{
    BashWriteScan, IntentMode, OUT_OF_SCOPE_DETAIL_PREFIX, UNBATCHED_DETAIL_PREFIX,
    check_bash_write_scan, check_batch_purpose_enabled, check_deny_action,
    check_is_stop_blocking_violation_kind, check_is_write_tool, check_path_in_scope,
    normalize_batch_purpose, normalize_gate, normalize_intent_mode, normalize_tool_name,
};
use serde_json::{Map, Value, json};

use crate::config::{Config, IntentGate};
use crate::error::Result;
use crate::lock::{UpdateOptions, update_state_try};
use crate::log::log;
use crate::paths::Paths;
use crate::state::{Session, State};

use super::scope::effective_scope_limits;
use super::scope_state::{
    INTENT_FIELDS, ScopeState, Violation, current_out_of_scope_paths,
    current_unbatched_write_paths, intent_bool, intent_str, read_induction_obj, read_intent_obj,
    read_scope, write_induction_obj, write_intent_obj, write_scope,
};
use super::strict_enforcement_active;

pub use crate::copy::{
    INDUCTION_FAILED_REMINDER, INDUCTION_REMINDER, INTENT_GATE_REMINDER, INTENT_MISSING_REMINDER,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreToolOutcome {
    pub block: bool,
    pub stdout: String,
    pub stderr: String,
}

impl PreToolOutcome {
    pub fn ok() -> Self {
        Self {
            block: false,
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopGovResult {
    /// `Some("hard_stop")`, `Some("scope_strict")` or `Some("boss_requirement_unreviewed")` when governance newly blocks this stop.
    pub block_new: Option<&'static str>,
}

fn payload_field<'a>(payload: &'a Value, names: &[&str]) -> Option<&'a Value> {
    for source in [
        Some(payload),
        payload.get("input_data"),
        payload.get("inputData"),
    ] {
        if let Some(v) = source
            && let Some(obj) = v.as_object()
        {
            for name in names {
                if let Some(found) = obj.get(*name)
                    && !found.is_null()
                {
                    return Some(found);
                }
            }
        }
    }
    None
}

pub(crate) fn tool_input_of(payload: &Value) -> Option<&Value> {
    if let Some(v) = payload.get("tool_input")
        && v.is_object()
    {
        return Some(v);
    }
    for holder in [payload.get("input_data"), payload.get("inputData")] {
        if let Some(h) = holder
            && let Some(v) = h.get("tool_input")
            && v.is_object()
        {
            return Some(v);
        }
    }
    None
}

pub(crate) fn tool_name_of(payload: &Value) -> Option<String> {
    payload_field(payload, &["tool_name"])
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn command_of(payload: &Value, tool_input: Option<&Value>) -> Option<String> {
    if let Some(obj) = tool_input.filter(|v| v.is_object())
        && let Some(Value::String(s)) = obj.get("command")
    {
        return Some(s.clone());
    }
    payload_field(payload, &["command"])
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn path_of(tool_input: Option<&Value>) -> Option<String> {
    let obj = tool_input?.as_object()?;
    for key in ["path", "file_path", "filePath", "target_file"] {
        if let Some(Value::String(s)) = obj.get(key) {
            return Some(s.clone());
        }
    }
    None
}

fn text_from_value(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            let mut parts: Vec<String> = Vec::new();
            for item in items {
                match item {
                    Value::String(s) => {
                        if !s.is_empty() {
                            parts.push(s.clone());
                        }
                    }
                    Value::Object(_) => {
                        if let Some(t) = item.get("text").and_then(Value::as_str)
                            && !t.is_empty()
                        {
                            parts.push(t.to_string());
                        }
                    }
                    _ => {}
                }
            }
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n"))
            }
        }
        _ => None,
    }
}

/// Extracts prompt/message text from `prompt` or `message` at top-level, `input_data`, or
/// `inputData` (in that priority per key: prompt first then message). Supports plain strings,
/// string arrays and `{type:"text", text:"..."}` object arrays.
pub fn message_text_of(payload: &Value) -> Option<String> {
    for key in ["prompt", "message"] {
        for source in [
            Some(payload),
            payload.get("input_data"),
            payload.get("inputData"),
        ] {
            if let Some(val) = source.and_then(|s| s.get(key))
                && let Some(text) = text_from_value(val)
            {
                return Some(text);
            }
        }
    }
    None
}

fn has_lighthouse_guard_meta(v: &Value, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    match v {
        Value::Object(map) => {
            if let Some(g) = map.get("lighthouse_guard")
                && g.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false)
            {
                return true;
            }
            map.values()
                .any(|child| has_lighthouse_guard_meta(child, depth + 1))
        }
        Value::Array(items) => items
            .iter()
            .any(|it| has_lighthouse_guard_meta(it, depth + 1)),
        _ => false,
    }
}

pub fn has_non_plugin_prompt_id(payload: &Value) -> bool {
    for key in ["prompt_id", "promptId", "messageId"] {
        if let Some(id) = payload_field(payload, &[key]).and_then(Value::as_str) {
            let t = id.trim();
            if !t.is_empty() {
                let is_lh = t.starts_with("lh-wait-")
                    || t.starts_with("lh-bossreq-")
                    || t.starts_with("lh-l10gov-");
                return !is_lh;
            }
        }
    }
    false
}

pub fn is_steer_payload(payload: &Value) -> bool {
    if payload_field(payload, &["is_steer", "isSteer"])
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    if has_lighthouse_guard_meta(payload, 0) {
        return true;
    }
    if has_non_plugin_prompt_id(payload) {
        return false;
    }
    for key in ["prompt_id", "promptId", "messageId"] {
        if let Some(id) = payload_field(payload, &[key]).and_then(Value::as_str)
            && (id.trim().starts_with("lh-wait-")
                || id.trim().starts_with("lh-bossreq-")
                || id.trim().starts_with("lh-l10gov-"))
        {
            return true;
        }
    }
    if let Some(text) = message_text_of(payload) {
        let t = text.trim_start();
        if t.starts_with("【灯塔子代理等待保护 · 非用户输入】")
            || t.starts_with("【灯塔子代理等待保护 · 送达复核】上条等待提醒经宿主排队延迟送达")
            || t.starts_with("【灯塔子代理等待保护 · 送达复核】此刻实时复核仍有 ")
        {
            return true;
        }
    }
    false
}

pub fn is_real_user_text(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty()
        && !t.starts_with("【灯塔自动提醒")
        && !t.starts_with("<hook_result")
        && !t.starts_with("<notification")
}

fn clean_intent_map(existing: Option<&Map<String, Value>>) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(obj) = existing {
        for field in INTENT_FIELDS {
            if let Some(v) = obj.get(field) {
                out.insert(field.to_string(), v.clone());
            }
        }
    }
    out
}

fn set_intent_flag(sess: &mut Session, key: &str, value: bool, touch_updated_at: Option<i64>) {
    let existing = read_intent_obj(sess);
    let mut map = clean_intent_map(existing.as_ref());
    map.insert(key.to_string(), Value::Bool(value));
    if let Some(ts) = touch_updated_at {
        map.insert("updated_at".to_string(), Value::from(ts));
    }
    write_intent_obj(sess, &map);
}

fn effective_mode(cfg: &Config, intent: Option<&Map<String, Value>>) -> IntentMode {
    let session_mode = intent
        .and_then(|o| o.get("mode"))
        .and_then(Value::as_str)
        .and_then(normalize_intent_mode);
    if let Some(mode) = session_mode {
        return mode;
    }
    match cfg.intent_gate {
        IntentGate::SelfFill => IntentMode::SelfFill,
        _ => IntentMode::Ask,
    }
}

/// `user-prompt-submit` governance increment: per-turn stop flag resets, per-real-message intent
/// reminder (also in self_fill; never in off / steer / hook-injected text), UPS missing-gate and
/// induction-failed补投, pending write-scope reminder, and once-per-session induction reminder.
pub fn hook_user_prompt_governance(
    sess: &mut Session,
    cfg: &Config,
    payload: &Value,
    now: i64,
) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let is_steer = is_steer_payload(payload);

    // 1. Reset per-turn stop flags only on non-steer real user prompts (steer is same prompt turn).
    if !is_steer {
        sess.extra.remove("req_stop_blocked_once");
        if let Some(mut intent) = read_intent_obj(sess)
            && intent_bool(Some(&intent), "stop_blocked_once")
        {
            intent.insert("stop_blocked_once".to_string(), Value::Bool(false));
            write_intent_obj(sess, &intent);
        }
        if let Some(mut scope) = read_scope(sess)
            && scope.stop_violation_blocked_once
        {
            scope.stop_violation_blocked_once = false;
            write_scope(sess, &scope);
        }
    }

    // 2. Shared inputs.
    let intent = read_intent_obj(sess);
    let mode = effective_mode(cfg, intent.as_ref());
    let msg = message_text_of(payload);

    // 3. Intent gate reminder on every real user prompt (not steer/hook, not off; self_fill too).
    if cfg.intent_gate != IntentGate::Off
        && !is_steer
        && msg.as_deref().map(is_real_user_text).unwrap_or(false)
    {
        lines.push(INTENT_GATE_REMINDER.to_string());
    }

    // 4. Missing-gate补投 (delivered once on a non-steer UPS, never consumed by Stop).
    let gate_valid = intent_str(intent.as_ref(), "gate")
        .and_then(normalize_gate)
        .is_some();
    if !is_steer
        && mode != IntentMode::SelfFill
        && cfg.intent_gate != IntentGate::Off
        && !gate_valid
        && !intent_bool(intent.as_ref(), "intent_missing_notified")
    {
        lines.push(INTENT_MISSING_REMINDER.to_string());
        set_intent_flag(sess, "intent_missing_notified", true, None);
    }

    // 5. Induction-failed补投 (flag cleared only when this UPS actually emits the reminder).
    if !is_steer
        && sess
            .extra
            .get("induction_failed")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        lines.push(INDUCTION_FAILED_REMINDER.to_string());
        sess.extra
            .insert("induction_failed".to_string(), Value::Bool(false));
    }

    // 6. Pending write-scope reminder (reconciled and recomputed from unresolved sets; self-clearing).
    if !is_steer && let Some(mut sc) = read_scope(sess) {
        sc.reconcile_violations();
        write_scope(sess, &sc);
        let oos = current_out_of_scope_paths(&sc);
        let unb = current_unbatched_write_paths(&sc);
        if !oos.is_empty() || !unb.is_empty() {
            lines.push(format!(
                "写集治理待处理：out_of_scope {} 项、unbatched_write {} 项待结清（declare_write_scope 纳入路径或 begin_write_batch + record_scope_evidence 结清）",
                oos.len(),
                unb.len()
            ));
        }
    }

    // 7. Long-message induction reminder (once per session, independent of self_fill).
    let induction = read_induction_obj(sess);
    let induction_prompted = induction
        .as_ref()
        .and_then(|o| o.get("prompted"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !is_steer && !induction_prompted && msg.as_deref().map(is_real_user_text).unwrap_or(false) {
        let text = msg.as_deref().unwrap_or("");
        let newlines = text.chars().filter(|c| *c == '\n').count();
        let char_len = text.chars().count();
        if newlines >= 3 && char_len >= 300 {
            lines.push(INDUCTION_REMINDER.to_string());
            let mut map = Map::new();
            if let Some(existing) = induction.as_ref() {
                for key in [
                    "prompted",
                    "last_audit_file",
                    "induction_hash",
                    "count",
                    "task_count",
                    "updated_at",
                ] {
                    if let Some(v) = existing.get(key) {
                        map.insert(key.to_string(), v.clone());
                    }
                }
            }
            map.insert("prompted".to_string(), Value::Bool(true));
            map.insert("updated_at".to_string(), Value::from(now));
            write_induction_obj(sess, &map);
        }
    }

    lines
}

/// `stop` governance increment. Caller guarantees governance on + project on + can_prompt and
/// passes whether the core context/stale rules already blocked this stop, plus reconciled main-wire
/// `unreviewed` boss-requirement count (`0` when `boss_requirement_guard` disabled or subagent).
/// Priority unchanged: core context block, then `hard_stop`, then `scope_strict`, then
/// `boss_requirement_unreviewed` (at most once per non-steer prompt via `req_stop_blocked_once`).
/// Never emits non-block reminder lines and never touches `intent_missing_notified` / `induction_failed`.
pub fn hook_stop_governance(
    sess: &mut Session,
    cfg: &Config,
    _now: i64,
    core_blocked: bool,
    unreviewed_count: usize,
) -> StopGovResult {
    let intent = read_intent_obj(sess);
    let scope = read_scope(sess);
    let gate_hard_stop = intent_str(intent.as_ref(), "gate") == Some("hard_stop");

    let hard_cond = cfg.intent_gate != IntentGate::Off
        && gate_hard_stop
        && !intent_bool(intent.as_ref(), "stop_blocked_once");
    let strict_cond = strict_enforcement_active(cfg, scope.as_ref())
        && scope
            .as_ref()
            .map(|s| {
                !s.stop_violation_blocked_once
                    && s.violations
                        .iter()
                        .any(|v| !v.resolved && check_is_stop_blocking_violation_kind(&v.kind))
            })
            .unwrap_or(false);

    if core_blocked {
        if hard_cond {
            set_intent_flag(sess, "stop_blocked_once", true, None);
        }
        if strict_cond && let Some(mut sc) = scope {
            sc.stop_violation_blocked_once = true;
            write_scope(sess, &sc);
        }
        return StopGovResult { block_new: None };
    }

    if hard_cond {
        set_intent_flag(sess, "stop_blocked_once", true, None);
        return StopGovResult {
            block_new: Some("hard_stop"),
        };
    }
    if strict_cond && let Some(mut sc) = scope {
        sc.stop_violation_blocked_once = true;
        write_scope(sess, &sc);
        return StopGovResult {
            block_new: Some("scope_strict"),
        };
    }

    let req_already_blocked = sess
        .extra
        .get("req_stop_blocked_once")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if cfg.boss_requirement_guard_enabled() && unreviewed_count > 0 && !req_already_blocked {
        sess.set_extra("req_stop_blocked_once", Value::Bool(true));
        return StopGovResult {
            block_new: Some("boss_requirement_unreviewed"),
        };
    }

    StopGovResult { block_new: None }
}

/// Resolves a Pre/Post tool write target via `lh_intent::normalize_hook_target_path` (lexical
/// `.`/`..` folding against `base_cwd`; project-relative inside `project_root`, normalized `C:/...`
/// absolute outside), never touching the hook process cwd. Rejected forms (empty/UNC/drive-relative)
/// fall back to trimmed forward-slash `raw`; empty/blank targets are skipped by callers first.
fn resolve_payload_path(project_root: &Path, base_cwd: &str, raw: &str) -> String {
    let root_str = project_root.to_string_lossy().replace('\\', "/");
    lh_intent::normalize_hook_target_path(raw, base_cwd, &root_str)
        .unwrap_or_else(|_| raw.trim().replace('\\', "/"))
}

fn payload_base_cwd(project_root: &Path, session_cwd: Option<&str>, payload: &Value) -> String {
    if let Some(c) = payload_field(payload, &["cwd"])
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return c.to_string();
    }
    if let Some(c) = session_cwd.map(str::trim).filter(|s| !s.is_empty()) {
        return c.to_string();
    }
    project_root.to_string_lossy().replace('\\', "/")
}

fn parse_payload_tool(payload: &Value) -> Option<(String, Option<String>, Option<String>)> {
    let raw_name = tool_name_of(payload)?;
    let normalized = normalize_tool_name(&raw_name);
    let tool_input = tool_input_of(payload);
    let command = command_of(payload, tool_input);
    let path = path_of(tool_input);
    Some((normalized, command, path))
}

/// True when a post-tool-use payload carries a concrete write target (write tool with path or
/// Bash write/unparsed redirect; bypasses the 10s core throttle and enables gov steer checks).
pub fn hook_payload_has_write_target(payload: &Value) -> bool {
    match parse_payload_tool(payload) {
        Some((tool_name, command, path)) => {
            if check_is_write_tool(&tool_name) {
                return path.is_some_and(|p| !p.trim().is_empty());
            }
            if tool_name == "bash" {
                let scan = check_bash_write_scan(command.as_deref().unwrap_or(""));
                return !scan.paths.is_empty() || scan.has_unparsed_write_like;
            }
            false
        }
        None => false,
    }
}

fn record_scope_mutation<F: FnOnce(&mut ScopeState)>(
    paths: &Paths,
    session_id: &str,
    now: i64,
    mutate: F,
) {
    let opts = UpdateOptions {
        timeout_ms: None,
        required: false,
    };
    let result = update_state_try(paths, &opts, |state: &mut State| -> Result<()> {
        let Some(sess_mut) = state.sessions.get_mut(session_id) else {
            return Ok(());
        };
        let mut scope = read_scope(sess_mut).unwrap_or_default();
        mutate(&mut scope);
        scope.reconcile_violations();
        scope.updated_at = now;
        write_scope(sess_mut, &scope);
        Ok(())
    });
    if let Err(err) = result {
        log(
            paths,
            &format!("governance hook state write failed: {}", err.message()),
        );
    }
}

fn unbatched_detail(path: &str) -> String {
    format!("{UNBATCHED_DETAIL_PREFIX}{path}")
}

fn out_of_scope_detail(path: &str) -> String {
    format!("{OUT_OF_SCOPE_DETAIL_PREFIX}{path}")
}

/// True when at least one open `delete_confirmed` batch has its `purpose` autonomy switch enabled
/// and covers ALL delete targets in its `paths` (a single confirmed batch must cover every target;
/// multi-target deletion never combines coverage across different batches). `open_batch_id` is not
/// required to point at that batch: any qualifying open confirmed batch in `batches` is considered
/// (batches containing `open_batch_id` first for deterministic preference).
fn delete_batch_exempt(
    cfg: &Config,
    scope_opt: Option<&ScopeState>,
    tool_name: &str,
    path: Option<&str>,
    scan: Option<&BashWriteScan>,
    project_root: &Path,
    base_cwd: &str,
) -> bool {
    let Some(sc) = scope_opt else {
        return false;
    };
    let raw_targets: Vec<&str> = if tool_name == "bash" {
        scan.map(|s| s.delete_targets.iter().map(String::as_str).collect())
            .unwrap_or_default()
    } else if tool_name == "delete_file" {
        path.into_iter().collect()
    } else {
        Vec::new()
    };
    if raw_targets.is_empty() {
        return false;
    }
    let mut rels: Vec<String> = Vec::with_capacity(raw_targets.len());
    for raw in raw_targets {
        if raw.trim().is_empty() {
            continue;
        }
        rels.push(resolve_payload_path(project_root, base_cwd, raw));
    }
    if rels.is_empty() {
        return false;
    }
    let batch_qualifies = |b: &super::scope_state::BatchRecord| -> bool {
        if b.status != "open" || !b.delete_confirmed {
            return false;
        }
        let Some(purpose) = normalize_batch_purpose(&b.purpose) else {
            return false;
        };
        check_batch_purpose_enabled(
            purpose,
            cfg.autonomy.cleanup,
            cfg.autonomy.refactor,
            cfg.autonomy.bugfix,
        ) && rels
            .iter()
            .all(|rel| b.paths.iter().any(|p| lh_intent::check_paths_equal(p, rel)))
    };
    let pointed_batch_qualifies = sc.open_batch_id.as_deref().is_some_and(|id| {
        sc.batches
            .iter()
            .find(|b| b.batch_id == id)
            .map(batch_qualifies)
            .unwrap_or(false)
    });
    pointed_batch_qualifies || sc.batches.iter().any(batch_qualifies)
}

/// `pre-tool-use` governance increment:
/// 1. structured deny actions first (never exempted by downgraded_advisory; `delete_non_temp` batch
///    exemption only skips the delete deny itself and continues all scope checks below — safe
///    because `delete_non_temp` is the LAST entry of `DENY_ACTION_NAMES`, so `git_push`, `publish`,
///    `reset_hard`, `credential_write`, `dependency_change` are always matched before it and a
///    command like `rm <exempt> && git push` is already stopped at `git_push`);
/// 2. Bash `scan.paths` / file `path` write targets (empty and non-unparsed Bash without deny → ok);
/// 3. Bash unparsed write ledger; in strict mode blocks `exit 2` with `begin_write_batch` guidance
///    without unresolved violations or downgrade;
/// 4. strict mode scope/unbatched blocks push `resolved:true` audit items (`blocked_before_exec:true`
///    ledger) and return `exit 2` on every attempt (never self-downgrade, never leave ghost
///    unresolved debt in UPS/`l10-gov`; self-service via `declare_write_scope`/`begin_write_batch`);
/// 5. non-strict (advisory or explicitly downgraded) mode records `resolved:false` `out_of_scope`
///    and `unbatched_write` and returns silent `ok()`. `deny_actions` and strict hard blocks (with
///    `resolved:true` audit) always execute unchanged.
pub fn hook_pre_tool_use(
    paths: &Paths,
    snap: &State,
    session_id: &str,
    project_root: &Path,
    cfg: &Config,
    payload: &Value,
    now: i64,
) -> Result<PreToolOutcome> {
    if !snap.sessions.contains_key(session_id) {
        return Ok(PreToolOutcome::ok());
    }
    let Some((tool_name, command, path)) = parse_payload_tool(payload) else {
        return Ok(PreToolOutcome::ok());
    };
    let scan = if tool_name == "bash" {
        Some(check_bash_write_scan(command.as_deref().unwrap_or("")))
    } else {
        None
    };
    let session_cwd_fallback = snap
        .sessions
        .get(session_id)
        .and_then(|sess| crate::tools::support::session_cwd_of(paths, session_id, sess));
    let base_cwd = payload_base_cwd(project_root, session_cwd_fallback.as_deref(), payload);

    let bash_has_cd = tool_name == "bash"
        && command
            .as_deref()
            .map(lh_intent::check_bash_changes_directory)
            .unwrap_or(false);
    if let Some(action) = check_deny_action(
        &tool_name,
        command.as_deref(),
        path.as_deref(),
        &cfg.deny_actions,
    ) {
        let scope_opt = snap.sessions.get(session_id).and_then(read_scope);
        let delete_exempt = action == "delete_non_temp"
            && !bash_has_cd
            && delete_batch_exempt(
                cfg,
                scope_opt.as_ref(),
                &tool_name,
                path.as_deref(),
                scan.as_ref(),
                project_root,
                &base_cwd,
            );
        if !delete_exempt {
            let kind = format!("deny_action:{action}");
            let detail =
                format!("命中硬禁止动作 {action}（tool={tool_name}），已在写入前拦截未执行");
            record_scope_mutation(paths, session_id, now, |scope| {
                scope.push_violation(Violation {
                    kind: kind.clone(),
                    detail: detail.clone(),
                    at: now,
                    batch_id: None,
                    resolved: true,
                });
                scope.push_ledger(json!({
                    "kind": "pre_tool_use_deny",
                    "action": action.as_str(),
                    "tool": tool_name.as_str(),
                    "path": path.as_deref(),
                    "resolved": true,
                    "at": now,
                }));
            });
            let stderr = if action == "delete_non_temp" {
                let cd_hint = if bash_has_cd {
                    " 检测到命令含 cd/pushd/Set-Location/chdir 切换目录：删除确认豁免不支持 cd 串联删除，请改用显式完整相对路径并在 begin_write_batch 的 paths 列出该路径（不要用 cd 串联删除）。"
                } else {
                    ""
                };
                format!(
                    "{detail}。删除非临时文件属 C 级：需用户明确确认目标后，在 begin_write_batch 的 paths 显式申报这些具体路径并在 delete_confirmation_quote 提供用户删除原话；当前未满足，已拦截。请停下并询问用户，不得自动执行。{cd_hint}\n"
                )
            } else {
                format!("{detail}。请停下并询问用户，不得自动执行。\n")
            };
            return Ok(PreToolOutcome {
                block: true,
                stdout: String::new(),
                stderr,
            });
        }
    }

    let write_targets: Vec<String> = if check_is_write_tool(&tool_name) {
        let Some(raw_path) = path else {
            return Ok(PreToolOutcome::ok());
        };
        if raw_path.trim().is_empty() {
            return Ok(PreToolOutcome::ok());
        }
        vec![resolve_payload_path(project_root, &base_cwd, &raw_path)]
    } else if tool_name == "bash" {
        let Some(scan_ref) = scan.as_ref() else {
            return Ok(PreToolOutcome::ok());
        };
        if scan_ref.paths.is_empty() && !scan_ref.has_unparsed_write_like {
            return Ok(PreToolOutcome::ok());
        }
        scan_ref
            .paths
            .iter()
            .filter(|raw| !raw.trim().is_empty())
            .map(|raw| resolve_payload_path(project_root, &base_cwd, raw))
            .collect()
    } else {
        return Ok(PreToolOutcome::ok());
    };

    let scope_opt = snap.sessions.get(session_id).and_then(read_scope);
    let strict_before = strict_enforcement_active(cfg, scope_opt.as_ref());

    if let Some(scan_ref) = scan.as_ref()
        && scan_ref.has_unparsed_write_like
    {
        record_scope_mutation(paths, session_id, now, |scope| {
            scope.push_ledger(json!({
                "kind": "bash_unparsed_write",
                "tool": tool_name.as_str(),
                "command": command.as_deref(),
                "strict": strict_before,
                "at": now,
            }));
        });
        if strict_before {
            return Ok(PreToolOutcome {
                block: true,
                stdout: String::new(),
                stderr: "strict 模式：Bash 含无法静态解析的写目标（如变量重定向 > $f），请拆成显式项目路径命令并在 begin_write_batch 申报（写入后用 record_scope_evidence 结清）。\n"
                    .to_string(),
            });
        }
    }

    let in_scope_rel = |rel: &str| -> bool {
        scope_opt
            .as_ref()
            .map(|sc| check_path_in_scope(&sc.paths, rel))
            .unwrap_or(false)
    };

    let mut oos_displays: Vec<String> = Vec::new();
    for rel in &write_targets {
        if !in_scope_rel(rel) && !oos_displays.contains(rel) {
            oos_displays.push(rel.clone());
        }
    }
    let mut unb_displays: Vec<String> = Vec::new();
    for rel in &write_targets {
        if !in_scope_rel(rel) {
            continue;
        }
        let covered_by_open_batch = scope_opt
            .as_ref()
            .and_then(|sc| sc.resolve_open_batch_for_path(rel))
            .is_some();
        if !covered_by_open_batch && !unb_displays.contains(rel) {
            unb_displays.push(rel.clone());
        }
    }

    if strict_before {
        if !oos_displays.is_empty() || !unb_displays.is_empty() {
            let oos_for_closure = oos_displays.clone();
            let unb_for_closure = unb_displays.clone();
            record_scope_mutation(paths, session_id, now, |scope| {
                for p in &oos_for_closure {
                    scope.push_violation(Violation {
                        kind: "out_of_scope".to_string(),
                        detail: out_of_scope_detail(p),
                        at: now,
                        batch_id: None,
                        resolved: true,
                    });
                    scope.push_ledger(json!({
                        "kind": "pre_tool_use_out_of_scope",
                        "tool": tool_name.as_str(),
                        "path": p,
                        "strict": true,
                        "blocked_before_exec": true,
                        "at": now,
                    }));
                }
                for p in &unb_for_closure {
                    scope.push_violation(Violation {
                        kind: "unbatched_write".to_string(),
                        detail: unbatched_detail(p),
                        at: now,
                        batch_id: None,
                        resolved: true,
                    });
                    scope.push_ledger(json!({
                        "kind": "pre_tool_use_unbatched",
                        "tool": tool_name.as_str(),
                        "path": p,
                        "strict": true,
                        "blocked_before_exec": true,
                        "at": now,
                    }));
                }
            });
            let mut parts: Vec<String> = Vec::new();
            if !oos_displays.is_empty() {
                parts.push(format!(
                    "写集越界（strict 模式）：{}（路径不在已声明 write_scope 内，已在写入前拦截未执行）。请用 declare_write_scope（新声明或 extend_of 带 reason 追加）把路径纳入写集，或改回声明内路径；跨出声明边界属 C 级，需询问用户",
                    oos_displays.join(", ")
                ));
            }
            if !unb_displays.is_empty() {
                parts.push(format!(
                    "未开批写入（strict）：{} 已在写入前拦截未执行。请先用 begin_write_batch 申报本批具体文件，写入后用 record_scope_evidence 结清",
                    unb_displays.join(", ")
                ));
            }
            return Ok(PreToolOutcome {
                block: true,
                stdout: String::new(),
                stderr: format!("{}。\n", parts.join("；")),
            });
        }
        return Ok(PreToolOutcome::ok());
    }

    if !oos_displays.is_empty() || !unb_displays.is_empty() {
        let oos_for_closure = oos_displays.clone();
        let unb_for_closure = unb_displays.clone();
        record_scope_mutation(paths, session_id, now, |scope| {
            for p in &oos_for_closure {
                scope.push_violation(Violation {
                    kind: "out_of_scope".to_string(),
                    detail: out_of_scope_detail(p),
                    at: now,
                    batch_id: None,
                    resolved: false,
                });
                scope.push_ledger(json!({
                    "kind": "pre_tool_use_out_of_scope",
                    "tool": tool_name.as_str(),
                    "path": p,
                    "strict": false,
                    "at": now,
                }));
            }
            for p in &unb_for_closure {
                scope.push_violation(Violation {
                    kind: "unbatched_write".to_string(),
                    detail: unbatched_detail(p),
                    at: now,
                    batch_id: None,
                    resolved: false,
                });
                scope.push_ledger(json!({
                    "kind": "pre_tool_use_unbatched",
                    "tool": tool_name.as_str(),
                    "path": p,
                    "at": now,
                }));
            }
        });
    }

    Ok(PreToolOutcome::ok())
}

/// Post write-set accounting under the unified owner-batch rule (`resolve_open_batch_for_path`):
/// - `!in_scope`: records `out_of_scope(resolved:false)` (deduped with Pre via `push_violation`) and
///   one `post_tool_use` ledger entry (`in_scope:false`); never touches `actual_paths`, never pushes
///   `unbatched_write` (out-of-scope double-penalty removed), never updates estimate/total counters.
///   Design note (tech-lead A-8 decision over reviewer's literal `b.paths`-only wording): `actual_paths`
///   holds in-scope writes attributed to this batch (both declared `b.paths` files and unplanned
///   in-scope writes attributed via `open_batch()` fallback), because mechanically restricting
///   `actual_paths` to `b.paths` would make `actual_paths.len() > estimated_files` unreachable under
///   rule 8 (`estimated_files >= paths.len()`) and turn `estimate_exceeded` into dead code, breaking
///   legitimate `ws13` estimate-deviation detection. Out-of-scope paths never pollute `actual_paths`.
/// - `in_scope && owner_idx Some`: adds `rel` to that batch's `actual_paths` (dedup), updates
///   `estimate_exceeded` by `batch_id` when `actual > estimated` (same detail format; never degrades),
///   and checks `projected` against `effective_scope_limits(scope).task_total_files` for
///   `task_total_exceeded` (`batch_id=Some(owner.batch_id)`, reconciled by `reconcile_violations`).
/// - `in_scope && owner_idx None`: pushes `unbatched_write(resolved:false)` through `push_violation`
///   (merges only with unresolved same-detail entries; an already-resolved historical entry never
///   suppresses a fresh unbatched write).
///
/// Ledger: `open_batch_id` is the actual owner batch's `batch_id` (or `null` when no owner batch),
/// `actual_files` is the owner batch's latest `actual_paths.len()` (`null` when no owner batch).
fn record_one_post_write(
    scope: &mut ScopeState,
    tool_name: &str,
    rel: &str,
    in_scope: bool,
    now: i64,
) {
    let owner_batch_id: Option<String> = if in_scope {
        scope
            .resolve_open_batch_for_path(rel)
            .map(|b| b.batch_id.clone())
    } else {
        None
    };
    let owner_idx = owner_batch_id.as_deref().and_then(|bid| {
        scope
            .batches
            .iter()
            .position(|b| b.batch_id == bid && b.status == "open")
    });

    let mut batch_info: Option<(String, u64, usize)> = None;
    if !in_scope {
        scope.push_violation(Violation {
            kind: "out_of_scope".to_string(),
            detail: out_of_scope_detail(rel),
            at: now,
            batch_id: None,
            resolved: false,
        });
    } else if let Some(idx) = owner_idx {
        if !scope.batches[idx]
            .actual_paths
            .iter()
            .any(|p| lh_intent::check_paths_equal(p, rel))
        {
            scope.batches[idx].actual_paths.push(rel.to_string());
        }
        let actual_len = scope.batches[idx].actual_paths.len();
        let estimated = scope.batches[idx].estimated_files;
        let bid = scope.batches[idx].batch_id.clone();
        batch_info = Some((bid, estimated, actual_len));
    } else {
        scope.push_violation(Violation {
            kind: "unbatched_write".to_string(),
            detail: unbatched_detail(rel),
            at: now,
            batch_id: None,
            resolved: false,
        });
    }

    if let Some((batch_id, estimated, actual)) = batch_info.as_ref() {
        let batch_id_s = batch_id.as_str();
        if (*actual as u64) > *estimated {
            let detail =
                format!("batch_id={batch_id_s} 实际写入文件数 {actual} 超过估计 {estimated}");
            if let Some(existing) = scope.violations.iter_mut().find(|v| {
                v.kind == "estimate_exceeded"
                    && v.batch_id.as_deref() == Some(batch_id_s)
                    && !v.resolved
            }) {
                existing.detail = detail;
                existing.at = now;
            } else {
                scope.push_violation(Violation {
                    kind: "estimate_exceeded".to_string(),
                    detail,
                    at: now,
                    batch_id: Some(batch_id_s.to_string()),
                    resolved: false,
                });
            }
        }

        let total_limit = effective_scope_limits(scope).task_total_files;
        let before_other = scope
            .budget_used
            .task_total_files
            .saturating_sub(*estimated);
        let projected = before_other.saturating_add(*actual as u64);
        if projected > total_limit {
            let detail = format!(
                "batch_id={batch_id_s} 实际累计文件数 {projected} 超过 task_total_files={total_limit}（已用 {before_other} + 实际 {actual}）"
            );
            if let Some(existing) = scope.violations.iter_mut().find(|v| {
                v.kind == "task_total_exceeded"
                    && v.batch_id.as_deref() == Some(batch_id_s)
                    && !v.resolved
            }) {
                existing.detail = detail;
                existing.at = now;
            } else {
                scope.push_violation(Violation {
                    kind: "task_total_exceeded".to_string(),
                    detail,
                    at: now,
                    batch_id: Some(batch_id_s.to_string()),
                    resolved: false,
                });
            }
        }
    }

    scope.push_ledger(json!({
        "kind": "post_tool_use",
        "tool": tool_name,
        "path": rel,
        "in_scope": in_scope,
        "open_batch_id": owner_batch_id,
        "actual_files": batch_info.map(|(_, _, len)| len),
        "at": now,
    }));
}

/// `post-tool-use` governance increment, mutating the session inside the core state closure.
/// Records file-write tool single path and identified Bash write paths using `resolve_open_batch_for_path`
/// attribution, then runs one final `reconcile_violations()` so violations of settled batches
/// (including `task_total_exceeded`) converge in the same pass.
pub fn hook_post_tool_use_sess(
    sess: &mut Session,
    project_root: &Path,
    session_cwd: Option<&str>,
    payload: &Value,
    now: i64,
) {
    let Some((tool_name, command, path)) = parse_payload_tool(payload) else {
        return;
    };
    let targets: Vec<String> = if check_is_write_tool(&tool_name) {
        let Some(raw_path) = path else {
            return;
        };
        if raw_path.trim().is_empty() {
            return;
        }
        vec![raw_path]
    } else if tool_name == "bash" {
        let scan = check_bash_write_scan(command.as_deref().unwrap_or(""));
        if scan.paths.is_empty() {
            return;
        }
        scan.paths
    } else {
        return;
    };

    let mut scope = read_scope(sess).unwrap_or_default();
    let base_cwd = payload_base_cwd(
        project_root,
        session_cwd.or_else(|| sess.extra.get("cwd").and_then(Value::as_str)),
        payload,
    );
    for raw in &targets {
        if raw.trim().is_empty() {
            continue;
        }
        let rel = resolve_payload_path(project_root, &base_cwd, raw);
        let in_scope = check_path_in_scope(&scope.paths, &rel);
        record_one_post_write(&mut scope, &tool_name, &rel, in_scope, now);
    }
    scope.reconcile_violations();
    scope.updated_at = now;
    write_scope(sess, &scope);
}
