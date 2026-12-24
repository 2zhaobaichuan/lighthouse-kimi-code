//! `record_intent_review` (ICG): JSON parsing, pure rule evaluation, quote/caller IO gates,
//! audit file and state/config mode writes.

use std::cell::RefCell;
use std::collections::BTreeMap;

use lh_intent::{
    AssumptionInput, ConstraintInput, Gate, IntentGapInput, IntentGateConfig, IntentMode,
    IntentReviewContext, IntentReviewInput, IntentReviewOutcome, PreservedInput, ScopeKind,
    TaskInput, check_intent_review,
};
use serde_json::{Map, Value, json};

use crate::caller::{CallerMatcher, assert_main_caller};
use crate::config::{IntentScope, load_config};
use crate::error::{Error, Result};
use crate::lock::{UpdateOptions, update_state_try};
use crate::paths::Paths;
use crate::quote_verify::{verify_authorization_quote, verify_verbatim_quote};
use crate::state::{State, load_state};
use crate::tools::support::resolve_target_session;

use super::scope_state::{
    asks_to_value, merge_intent_whitelist, read_asks_remaining, read_intent_obj, write_intent_obj,
};
use super::{session_project_root, write_audit_file};

fn note_error(slot: &mut Option<String>, message: String) {
    if slot.is_none() {
        *slot = Some(message);
    }
}

fn parse_string_array(
    value: Option<&Value>,
    field: &str,
    parse_error: &mut Option<String>,
) -> Vec<String> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => note_error(parse_error, format!("{field}[] 必须是字符串数组")),
                }
            }
            out
        }
        Some(_) => {
            note_error(parse_error, format!("{field} 必须是数组"));
            Vec::new()
        }
    }
}

fn opt_string(
    obj: &Map<String, Value>,
    key: &str,
    field: &str,
    parse_error: &mut Option<String>,
) -> String {
    match obj.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => {
            note_error(parse_error, format!("{field} 必须是字符串"));
            String::new()
        }
    }
}

fn parse_intent_input(args: &Value) -> IntentReviewInput {
    let mut parse_error: Option<String> = None;
    let obj = args.as_object();
    let classification = obj
        .and_then(|o| o.get("classification"))
        .and_then(Value::as_str)
        .and_then(lh_intent::normalize_classification);
    let decision = obj
        .and_then(|o| o.get("decision"))
        .and_then(Value::as_str)
        .and_then(lh_intent::normalize_decision);

    let mut scope: Option<ScopeKind> = None;
    if let Some(value) = obj.and_then(|o| o.get("scope"))
        && !value.is_null()
    {
        match value.as_str().and_then(lh_intent::normalize_scope_kind) {
            Some(kind) => scope = Some(kind),
            None => note_error(
                &mut parse_error,
                "scope 非法：只能是 session 或 global".to_string(),
            ),
        }
    }

    let mode_action: Option<IntentMode> = match obj.and_then(|o| o.get("mode_action")) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match s.trim() {
            "self_fill" => Some(IntentMode::SelfFill),
            "ask" => Some(IntentMode::Ask),
            _ => {
                note_error(
                    &mut parse_error,
                    "mode_action 非法：只能是 self_fill 或 ask（off 只能由用户改 config.json）"
                        .to_string(),
                );
                None
            }
        },
        Some(_) => {
            note_error(
                &mut parse_error,
                "mode_action 非法：只能是 self_fill 或 ask（off 只能由用户改 config.json）"
                    .to_string(),
            );
            None
        }
    };

    let source_quote: Option<String> = match obj.and_then(|o| o.get("source_quote")) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            note_error(
                &mut parse_error,
                "source_quote 必须是字符串或 null".to_string(),
            );
            None
        }
    };

    let mut gaps: Vec<IntentGapInput> = Vec::new();
    if let Some(value) = obj.and_then(|o| o.get("gaps"))
        && !value.is_null()
    {
        match value.as_array() {
            None => note_error(&mut parse_error, "gaps 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        note_error(&mut parse_error, format!("gaps[{idx}] 必须是对象"));
                        continue;
                    };
                    let (code, raw_code) = match item_obj.get("code") {
                        None | Some(Value::Null) => (None, String::new()),
                        Some(Value::String(s)) => (lh_intent::normalize_gap_code(s), s.clone()),
                        Some(_) => {
                            note_error(&mut parse_error, format!("gaps[{idx}].code 必须是字符串"));
                            (None, String::new())
                        }
                    };
                    let detail = opt_string(
                        item_obj,
                        "detail",
                        &format!("gaps[{idx}].detail"),
                        &mut parse_error,
                    );
                    gaps.push(IntentGapInput {
                        code,
                        raw_code,
                        detail,
                    });
                }
            }
        }
    }

    let mut explicit_constraints: Vec<ConstraintInput> = Vec::new();
    if let Some(value) = obj.and_then(|o| o.get("explicit_constraints"))
        && !value.is_null()
    {
        match value.as_array() {
            None => note_error(
                &mut parse_error,
                "explicit_constraints 必须是数组".to_string(),
            ),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        note_error(
                            &mut parse_error,
                            format!("explicit_constraints[{idx}] 必须是对象"),
                        );
                        continue;
                    };
                    let id = match item_obj.get("id") {
                        Some(Value::String(s)) => s.clone(),
                        _ => {
                            note_error(
                                &mut parse_error,
                                format!("explicit_constraints[{idx}].id 必须是字符串"),
                            );
                            String::new()
                        }
                    };
                    let text = opt_string(
                        item_obj,
                        "text",
                        &format!("explicit_constraints[{idx}].text"),
                        &mut parse_error,
                    );
                    explicit_constraints.push(ConstraintInput { id, text });
                }
            }
        }
    }

    let mut preserved_verbatim: Vec<PreservedInput> = Vec::new();
    if let Some(value) = obj.and_then(|o| o.get("preserved_verbatim"))
        && !value.is_null()
    {
        match value.as_array() {
            None => note_error(
                &mut parse_error,
                "preserved_verbatim 必须是数组".to_string(),
            ),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        note_error(
                            &mut parse_error,
                            format!("preserved_verbatim[{idx}] 必须是对象"),
                        );
                        continue;
                    };
                    let constraint_id = match item_obj.get("constraint_id") {
                        Some(Value::String(s)) => s.clone(),
                        _ => {
                            note_error(
                                &mut parse_error,
                                format!("preserved_verbatim[{idx}].constraint_id 必须是字符串"),
                            );
                            String::new()
                        }
                    };
                    let verbatim = opt_string(
                        item_obj,
                        "verbatim",
                        &format!("preserved_verbatim[{idx}].verbatim"),
                        &mut parse_error,
                    );
                    preserved_verbatim.push(PreservedInput {
                        constraint_id,
                        verbatim,
                    });
                }
            }
        }
    }

    let mut assumptions: Vec<AssumptionInput> = Vec::new();
    if let Some(value) = obj.and_then(|o| o.get("assumptions"))
        && !value.is_null()
    {
        match value.as_array() {
            None => note_error(&mut parse_error, "assumptions 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        note_error(&mut parse_error, format!("assumptions[{idx}] 必须是对象"));
                        continue;
                    };
                    let id = opt_string(
                        item_obj,
                        "id",
                        &format!("assumptions[{idx}].id"),
                        &mut parse_error,
                    );
                    let text = opt_string(
                        item_obj,
                        "text",
                        &format!("assumptions[{idx}].text"),
                        &mut parse_error,
                    );
                    let basis = opt_string(
                        item_obj,
                        "basis",
                        &format!("assumptions[{idx}].basis"),
                        &mut parse_error,
                    );
                    let impact_if_wrong = opt_string(
                        item_obj,
                        "impact_if_wrong",
                        &format!("assumptions[{idx}].impact_if_wrong"),
                        &mut parse_error,
                    );
                    assumptions.push(AssumptionInput {
                        id,
                        text,
                        basis,
                        impact_if_wrong,
                    });
                }
            }
        }
    }

    let mut tasks: Vec<TaskInput> = Vec::new();
    if let Some(value) = obj.and_then(|o| o.get("tasks"))
        && !value.is_null()
    {
        match value.as_array() {
            None => note_error(&mut parse_error, "tasks 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        note_error(&mut parse_error, format!("tasks[{idx}] 必须是对象"));
                        continue;
                    };
                    let id = match item_obj.get("id") {
                        Some(Value::String(s)) => s.clone(),
                        _ => {
                            note_error(&mut parse_error, format!("tasks[{idx}].id 必须是字符串"));
                            String::new()
                        }
                    };
                    let text = opt_string(
                        item_obj,
                        "text",
                        &format!("tasks[{idx}].text"),
                        &mut parse_error,
                    );
                    let acceptance = parse_string_array(
                        item_obj.get("acceptance"),
                        &format!("tasks[{idx}].acceptance"),
                        &mut parse_error,
                    );
                    let constraints = parse_string_array(
                        item_obj.get("constraints"),
                        &format!("tasks[{idx}].constraints"),
                        &mut parse_error,
                    );
                    tasks.push(TaskInput {
                        id,
                        text,
                        acceptance,
                        constraints,
                    });
                }
            }
        }
    }

    IntentReviewInput {
        parse_error,
        classification,
        decision,
        gaps,
        explicit_constraints,
        preserved_verbatim,
        assumptions,
        tasks,
        scope,
        mode_action,
        source_quote,
    }
}

fn lh_gate_from_config(gate: crate::config::IntentGate) -> IntentGateConfig {
    match gate {
        crate::config::IntentGate::Ask => IntentGateConfig::Ask,
        crate::config::IntentGate::SelfFill => IntentGateConfig::SelfFill,
        crate::config::IntentGate::Off => IntentGateConfig::Off,
    }
}

fn intent_context(
    cfg: &crate::config::Config,
    intent: Option<&Map<String, Value>>,
) -> IntentReviewContext {
    let session_mode = intent
        .and_then(|o| o.get("mode"))
        .and_then(Value::as_str)
        .and_then(lh_intent::normalize_intent_mode);
    let scope_default = match cfg.intent_gate_scope_default {
        IntentScope::Global => ScopeKind::Global,
        IntentScope::Session => ScopeKind::Session,
    };
    IntentReviewContext {
        config_intent_gate: lh_gate_from_config(cfg.intent_gate),
        ask_budget: cfg.intent_gate_ask_budget,
        session_mode,
        asks_remaining: read_asks_remaining(intent),
        scope_default,
    }
}

fn gate_str(gate: Gate) -> &'static str {
    lh_intent::normalize_gate_str(gate)
}

fn mode_str(mode: IntentMode) -> &'static str {
    match mode {
        IntentMode::Ask => "ask",
        IntentMode::SelfFill => "self_fill",
    }
}

fn scope_kind_str(scope: ScopeKind) -> &'static str {
    match scope {
        ScopeKind::Session => "session",
        ScopeKind::Global => "global",
    }
}

fn asks_json(asks: &BTreeMap<String, u64>) -> Value {
    asks_to_value(asks)
}

fn audit_document(session_id: &str, at: i64, args: &Value, outcome: &IntentReviewOutcome) -> Value {
    json!({
        "tool": "record_intent_review",
        "session_id": session_id,
        "at": at,
        "input": args,
        "result": {
            "ok": outcome.ok,
            "gate": gate_str(outcome.gate),
            "rejected_reason": outcome.rejected_reason,
            "asks_remaining": asks_json(&outcome.asks_remaining),
            "must_ask_before": outcome.must_ask_before,
            "apply_mode": outcome.apply_mode.map(|m| Value::String(mode_str(m).to_string())).unwrap_or(Value::Null),
            "apply_scope": outcome.apply_scope.map(|s| Value::String(scope_kind_str(s).to_string())).unwrap_or(Value::Null),
            "mode_action": args.get("mode_action").cloned().unwrap_or(Value::Null),
        },
        "rules_checked": outcome.rules_checked,
    })
}

fn response_json(outcome: &IntentReviewOutcome, audit_file: Option<&str>) -> Value {
    json!({
        "ok": outcome.ok,
        "gate": gate_str(outcome.gate),
        "rejected_reason": outcome.rejected_reason,
        "asks_remaining": asks_json(&outcome.asks_remaining),
        "must_ask_before": outcome.must_ask_before,
        "audit_file": audit_file,
    })
}

fn write_global_intent_gate(paths: &Paths, gate_value: &str) -> std::result::Result<(), String> {
    if let Err(err) = paths.ensure_dirs() {
        return Err(format!("配置写入失败：{}", err.message()));
    }
    let mut map = Map::new();
    if paths.config_file.exists() {
        let text = std::fs::read_to_string(&paths.config_file)
            .map_err(|e| format!("配置写入失败：读取 config.json 失败（{e}）"))?;
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|e| format!("配置写入失败：config.json 解析失败（{e}）"))?;
        let Some(obj) = parsed.as_object() else {
            return Err("配置写入失败：config.json 不是 JSON 对象".to_string());
        };
        map = obj.clone();
    }
    map.insert("intent_gate".into(), Value::String(gate_value.to_string()));
    crate::atomic::save_json_atomic(paths, &paths.config_file, &Value::Object(map))
        .map_err(|e| format!("配置写入失败：{}", e.message()))
}

enum ConfigSnapshot {
    Missing,
    Present(Vec<u8>),
}

fn snapshot_config(paths: &Paths) -> ConfigSnapshot {
    match std::fs::read(&paths.config_file) {
        Ok(bytes) => ConfigSnapshot::Present(bytes),
        Err(_) => ConfigSnapshot::Missing,
    }
}

fn restore_config(paths: &Paths, snapshot: &ConfigSnapshot) -> std::result::Result<(), String> {
    match snapshot {
        ConfigSnapshot::Missing => match std::fs::remove_file(&paths.config_file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("配置回滚失败：无法删除 config.json（{e}）")),
        },
        ConfigSnapshot::Present(bytes) => {
            let tmp = crate::atomic::with_suffix(
                &paths.config_file,
                &format!(
                    ".restore-{}-{}",
                    std::process::id(),
                    crate::time_util::now_ms()
                ),
            );
            std::fs::write(&tmp, bytes)
                .map_err(|e| format!("配置回滚失败：写入临时文件失败（{e}）"))?;
            match std::fs::rename(&tmp, &paths.config_file) {
                Ok(()) => Ok(()),
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    Err(format!("配置回滚失败：改回 config.json 失败（{e}）"))
                }
            }
        }
    }
}

fn write_rejection_audit(
    root: Option<&std::path::Path>,
    session_id: &str,
    at: i64,
    args: &Value,
    outcome: &IntentReviewOutcome,
) -> std::result::Result<String, String> {
    let Some(root) = root else {
        return Err("审计写入失败：无法确定项目根（会话缺少 cwd）".to_string());
    };
    let doc = audit_document(session_id, at, args, outcome);
    write_audit_file(root, session_id, at, &doc)
}

fn rejection_with_audit_failure(mut outcome: IntentReviewOutcome, audit_err: String) -> Value {
    let original = outcome.rejected_reason.take().unwrap_or_default();
    outcome.ok = false;
    outcome.rejected_reason = Some(if original.is_empty() {
        audit_err
    } else {
        format!("{original}；{audit_err}")
    });
    response_json(&outcome, None)
}

/// MCP entry: `record_intent_review`.
///
/// Audit boundary (L10-17): an audit file proves a call was recorded (with its outcome), never
/// that a rejected call was accepted or applied.
pub fn tool_record_intent_review(paths: &Paths, args: &Value) -> Result<Value> {
    let mut state = load_state(paths)?;
    let (session_id, sess) = resolve_target_session(&state, args.get("session_id"))?;
    let cfg = load_config(paths)?;
    let input = parse_intent_input(args);
    let intent_obj = read_intent_obj(&sess);
    let ctx = intent_context(&cfg, intent_obj.as_ref());
    let outcome = check_intent_review(&input, &ctx);
    let now = crate::time_util::now_ms();
    let project_root = session_project_root(paths, &session_id, &sess);

    if outcome.off_short_circuit {
        let doc = audit_document(&session_id, now, args, &outcome);
        let audit_result = match &project_root {
            Some(root) => write_audit_file(root, &session_id, now, &doc),
            None => Err("审计写入失败：无法确定项目根（会话缺少 cwd）".to_string()),
        };
        return match audit_result {
            Ok(path) => Ok(response_json(&outcome, Some(&path))),
            Err(err) => Ok(rejection_with_audit_failure(outcome, err)),
        };
    }

    if !outcome.ok {
        let audit_result =
            write_rejection_audit(project_root.as_deref(), &session_id, now, args, &outcome);
        return match audit_result {
            Ok(path) => Ok(response_json(&outcome, Some(&path))),
            Err(err) => Ok(rejection_with_audit_failure(outcome, err)),
        };
    }

    // Tool-layer read-only IO gates run after pure rules pass and before any state/config write.
    let io_gate_reason: Option<String> = (|| {
        for pv in &input.preserved_verbatim {
            if let Err(reason) = verify_verbatim_quote(paths, &state, &session_id, &pv.verbatim) {
                return Some(format!("preserved_verbatim 原话核验未通过：{reason}"));
            }
        }
        if let Some(mode) = input.mode_action {
            let target_str = mode_str(mode);
            let quote = input.source_quote.as_deref().unwrap_or("");
            if let Err(reason) = verify_authorization_quote(paths, &state, &session_id, quote) {
                return Some(reason);
            }
            let scope_raw = args
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let matcher = CallerMatcher::IntentMode {
                session_id: session_id.clone(),
                mode_action: target_str.to_string(),
                scope_raw,
                source_quote: quote.to_string(),
            };
            if let Err(err) =
                assert_main_caller(paths, &mut state, &session_id, "修改意图闸模式", &matcher)
            {
                return Some(err.message().to_string());
            }
        }
        None
    })();

    if let Some(reason) = io_gate_reason {
        let mut failed = outcome.clone();
        failed.ok = false;
        failed.gate = Gate::Ask;
        failed.rejected_reason = Some(reason);
        failed.apply_scope = None;
        failed.apply_mode = None;
        let audit_result =
            write_rejection_audit(project_root.as_deref(), &session_id, now, args, &failed);
        return match audit_result {
            Ok(path) => Ok(response_json(&failed, Some(&path))),
            Err(err) => Ok(rejection_with_audit_failure(failed, err)),
        };
    }

    let captured_recheck: RefCell<Option<IntentReviewOutcome>> = RefCell::new(None);
    let captured_audit_err: RefCell<Option<String>> = RefCell::new(None);
    let captured_config_err: RefCell<Option<String>> = RefCell::new(None);
    let final_asks: RefCell<Option<BTreeMap<String, u64>>> = RefCell::new(None);
    let config_written: RefCell<bool> = RefCell::new(false);
    let config_snapshot = if outcome.apply_scope == Some(ScopeKind::Global) {
        Some(snapshot_config(paths))
    } else {
        None
    };
    let opts = UpdateOptions {
        timeout_ms: None,
        required: true,
    };
    let update_result = update_state_try(paths, &opts, |state: &mut State| -> Result<String> {
        let Some(sess_new) = state.sessions.get(&session_id).cloned() else {
            return Err(Error::new("intent-review-session-missing"));
        };
        let intent_new = read_intent_obj(&sess_new);
        let ctx_new = intent_context(&cfg, intent_new.as_ref());
        let recheck = check_intent_review(&input, &ctx_new);
        if !recheck.ok || recheck.off_short_circuit {
            *captured_recheck.borrow_mut() = Some(recheck);
            return Err(Error::new("intent-recheck-rejected"));
        }
        let root = match &project_root {
            Some(root) => root.clone(),
            None => {
                let msg = "审计写入失败：无法确定项目根（会话缺少 cwd）".to_string();
                *captured_audit_err.borrow_mut() = Some(msg);
                return Err(Error::new("intent-audit-failed"));
            }
        };
        let doc = audit_document(&session_id, now, args, &recheck);
        let audit_path = match write_audit_file(&root, &session_id, now, &doc) {
            Ok(p) => p,
            Err(err) => {
                *captured_audit_err.borrow_mut() = Some(err);
                return Err(Error::new("intent-audit-failed"));
            }
        };
        // Global config write happens after in-lock recheck and audit file, before state write.
        if recheck.apply_scope == Some(ScopeKind::Global)
            && let Some(target_mode) = recheck.apply_mode
        {
            if let Err(config_err) = write_global_intent_gate(paths, mode_str(target_mode)) {
                *captured_config_err.borrow_mut() = Some(config_err);
                return Err(Error::new("intent-config-failed"));
            }
            *config_written.borrow_mut() = true;
        }
        let gate = gate_str(recheck.gate);
        let mut updates = Map::new();
        updates.insert("gate".into(), Value::String(gate.to_string()));
        if let Some(target_mode) = recheck.apply_mode {
            updates.insert(
                "mode".into(),
                Value::String(mode_str(target_mode).to_string()),
            );
        }
        updates.insert("stop_blocked_once".into(), Value::Bool(false));
        updates.insert(
            "asks_remaining".into(),
            asks_to_value(&recheck.asks_remaining),
        );
        updates.insert("audit_file".into(), Value::String(audit_path.clone()));
        let merged = merge_intent_whitelist(intent_new.as_ref(), &updates, now);
        let Some(sess_mut) = state.sessions.get_mut(&session_id) else {
            return Err(Error::new("intent-review-session-missing"));
        };
        write_intent_obj(sess_mut, &merged);
        *final_asks.borrow_mut() = Some(recheck.asks_remaining.clone());
        Ok(audit_path)
    });

    match update_result {
        Ok(Some(audit_path)) => {
            let mut final_outcome = outcome.clone();
            if let Some(asks) = final_asks.borrow_mut().take() {
                final_outcome.asks_remaining = asks;
            }
            Ok(response_json(&final_outcome, Some(&audit_path)))
        }
        Ok(None) => Err(Error::new("状态更新失败：未获得状态锁")),
        Err(err) => {
            if let Some(rejected) = captured_recheck.borrow_mut().take() {
                let audit_result = write_rejection_audit(
                    project_root.as_deref(),
                    &session_id,
                    now,
                    args,
                    &rejected,
                );
                return match audit_result {
                    Ok(path) => Ok(response_json(&rejected, Some(&path))),
                    Err(audit_err) => Ok(rejection_with_audit_failure(rejected, audit_err)),
                };
            }
            if let Some(audit_err) = captured_audit_err.borrow_mut().take() {
                let mut failed = outcome.clone();
                failed.ok = false;
                failed.rejected_reason = Some(audit_err);
                return Ok(response_json(&failed, None));
            }
            if let Some(config_err) = captured_config_err.borrow_mut().take() {
                let mut failed = outcome.clone();
                failed.ok = false;
                failed.rejected_reason = Some(config_err);
                let audit_result =
                    write_rejection_audit(project_root.as_deref(), &session_id, now, args, &failed);
                return match audit_result {
                    Ok(path) => Ok(response_json(&failed, Some(&path))),
                    Err(audit_err) => Ok(rejection_with_audit_failure(failed, audit_err)),
                };
            }
            if *config_written.borrow()
                && let Some(snapshot) = &config_snapshot
                && let Err(restore_err) = restore_config(paths, snapshot)
            {
                crate::log::log(
                    paths,
                    &format!("{restore_err}；state 未保存，config 回滚未完成"),
                );
            }
            Err(err)
        }
    }
}
