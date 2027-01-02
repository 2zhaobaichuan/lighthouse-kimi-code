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

use crate::caller::{CallerMatcher, assert_main_caller, commit_caller_proof_in_lock};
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

    let dialogue_mode: Option<lh_intent::DialogueMode> =
        match obj.and_then(|o| o.get("dialogue_mode")) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => match lh_intent::normalize_dialogue_mode(s) {
                Some(m) => Some(m),
                None => {
                    note_error(
                        &mut parse_error,
                        "dialogue_mode 非法：只能是 A 或 B".to_string(),
                    );
                    None
                }
            },
            Some(_) => {
                note_error(
                    &mut parse_error,
                    "dialogue_mode 非法：只能是 A 或 B".to_string(),
                );
                None
            }
        };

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

    let refined_requirement = match obj.and_then(|o| o.get("refined_requirement")) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => {
            note_error(
                &mut parse_error,
                "refined_requirement 必须是字符串".to_string(),
            );
            String::new()
        }
    };

    let mut adjudication: Option<lh_intent::AdjudicationInput> = None;
    if let Some(value) = obj.and_then(|o| o.get("adjudication"))
        && !value.is_null()
    {
        match value.as_object() {
            None => note_error(&mut parse_error, "adjudication 必须是对象".to_string()),
            Some(adj_obj) => {
                let issue = opt_string(adj_obj, "issue", "adjudication.issue", &mut parse_error);
                let recommendation = opt_string(
                    adj_obj,
                    "recommendation",
                    "adjudication.recommendation",
                    &mut parse_error,
                );
                let options = parse_string_array(
                    adj_obj.get("options"),
                    "adjudication.options",
                    &mut parse_error,
                );
                adjudication = Some(lh_intent::AdjudicationInput {
                    issue,
                    recommendation,
                    options,
                });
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
        dialogue_mode,
        refined_requirement,
        adjudication,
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

type IntentTxOutput = (String, Map<String, Value>, Option<Value>, bool);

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

fn intent_mode_of_session(sess_intent: Option<&Map<String, Value>>) -> Value {
    sess_intent
        .and_then(|o| o.get("mode"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn attach_intent_response_fields(
    mut v: Value,
    gate: &str,
    mode: Value,
    intent_obj: Value,
    asks: &BTreeMap<String, u64>,
    must_ask_before: Value,
) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.insert("gate".into(), Value::String(gate.to_string()));
        o.insert("mode".into(), mode);
        o.insert("intent".into(), intent_obj);
        o.insert("asks_remaining".into(), asks_to_value(asks));
        o.insert("must_ask_before".into(), must_ask_before);
    }
    v
}

/// MCP entry: `record_intent_review` — single entry and single transaction for both ordinary intent
/// reviews and optional `risk_consent` sub-transactions.
///
/// Audit boundary (L10-17): an audit file proves a call was recorded (with its outcome), never
/// that a rejected call was accepted or applied.
pub fn tool_record_intent_review(paths: &Paths, args: &Value) -> Result<Value> {
    let has_risk = args.get("risk_consent").is_some_and(|v| !v.is_null());
    let mut state = load_state(paths)?;
    let (session_id, sess) = match resolve_target_session(&state, args.get("session_id")) {
        Ok(pair) => pair,
        Err(err) if has_risk => {
            let now0 = crate::time_util::now_ms();
            return Ok(crate::risk_consent::risk_consent_reject_value(
                &crate::risk_consent::RiskRejectMeta {
                    root: None,
                    session_id: "",
                    goal_id: "",
                    now: now0,
                },
                args,
                err.message(),
                Value::Null,
                None,
                None,
            ));
        }
        Err(err) => return Err(err),
    };
    let cfg = load_config(paths)?;
    let input = parse_intent_input(args);
    let intent_obj = read_intent_obj(&sess);
    let ctx = intent_context(&cfg, intent_obj.as_ref());
    let outcome = check_intent_review(&input, &ctx);
    let now = crate::time_util::now_ms();
    let project_root = session_project_root(paths, &session_id, &sess);
    let risk_goal_id = if has_risk {
        crate::risk_consent::bound_goal_id_of(&state, &session_id)
    } else {
        String::new()
    };

    let fresh_rc_summary = |st: &State| -> Value {
        crate::risk_consent::risk_consent_summary(
            st.goals
                .get(&risk_goal_id)
                .and_then(|g| g.get("risk_consent")),
            &risk_goal_id,
            crate::time_util::now_ms(),
            crate::risk_consent::goal_is_completed(st, &risk_goal_id),
        )
    };
    let risk_reject = |reason: &str,
                       summary: Value,
                       gate: &str,
                       extra_audit: Option<Value>,
                       note: Option<&str>| {
        let v = crate::risk_consent::risk_consent_reject_value(
            &crate::risk_consent::RiskRejectMeta {
                root: project_root.as_deref(),
                session_id: &session_id,
                goal_id: &risk_goal_id,
                now: crate::time_util::now_ms(),
            },
            args,
            reason,
            summary,
            extra_audit,
            note,
        );
        attach_intent_response_fields(
            v,
            gate,
            intent_mode_of_session(intent_obj.as_ref()),
            intent_obj
                .as_ref()
                .map(|m| Value::Object(m.clone()))
                .unwrap_or(Value::Null),
            &read_asks_remaining(intent_obj.as_ref()),
            json!(outcome.must_ask_before),
        )
    };

    if outcome.off_short_circuit && !has_risk {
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
        if has_risk {
            let reason = outcome
                .rejected_reason
                .clone()
                .unwrap_or_else(|| "意图评审未通过".to_string());
            let summary = fresh_rc_summary(&state);
            return Ok(risk_reject(
                &reason,
                summary,
                gate_str(outcome.gate),
                Some(json!({
                    "intent_result": {
                        "ok": outcome.ok,
                        "gate": gate_str(outcome.gate),
                        "rejected_reason": outcome.rejected_reason,
                    }
                })),
                None,
            ));
        }
        let audit_result =
            write_rejection_audit(project_root.as_deref(), &session_id, now, args, &outcome);
        return match audit_result {
            Ok(path) => Ok(response_json(&outcome, Some(&path))),
            Err(err) => Ok(rejection_with_audit_failure(outcome, err)),
        };
    }

    // Tool-layer read-only IO gates run after pure rules pass and before any state/config write.
    let mode_caller_proof: RefCell<Option<(crate::caller::CallerHit, CallerMatcher)>> =
        RefCell::new(None);
    let mut off_note: Option<String> = None;
    let io_gate_reason: Option<String> = (|| {
        if has_risk {
            if risk_goal_id.trim().is_empty() {
                return Some("无法解析当前会话绑定 goal_id".to_string());
            }
            if args.get("goal_id").is_some_and(|v| !v.is_null()) {
                return Some(
                    "risk_consent 的 goal_id 由服务端按会话绑定目标强制生成，不接受客户端传顶层 goal_id（且 risk_consent 内也不接受 goal_id 字段）"
                        .to_string(),
                );
            }
            let rc_eff = crate::risk_consent::effective_risk_consent_input(args);
            let prev = state
                .goals
                .get(&risk_goal_id)
                .and_then(|g| g.get("risk_consent"));
            let spec = match crate::risk_consent::validate_risk_consent_input(&rc_eff, prev, now) {
                Ok(s) => s,
                Err(reason) => return Some(reason),
            };
            if let Some(q) = &spec.source_quote
                && let Err(why) = verify_verbatim_quote(paths, &state, &session_id, q)
            {
                return Some(format!(
                    "risk_consent source_quote 原话核验未通过（须为单条真实用户消息连续子串，拒绝跨段拼接/伪造及接力包/通知/hook/steer 注入文本）：{why}"
                ));
            }
            if let Some(top_q) = args
                .get("source_quote")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                && spec.source_quote.as_deref() != Some(top_q)
                && let Err(why) = verify_verbatim_quote(paths, &state, &session_id, top_q)
            {
                return Some(format!(
                    "顶层 source_quote 原话核验未通过（与内层 risk_consent.source_quote 各自独立核验）：{why}"
                ));
            }
        }
        if !outcome.off_short_circuit {
            for pv in &input.preserved_verbatim {
                if let Err(reason) = verify_verbatim_quote(paths, &state, &session_id, &pv.verbatim)
                {
                    return Some(format!("preserved_verbatim 原话核验未通过：{reason}"));
                }
            }
            if let Some(mode) = input.mode_action {
                let target_str = mode_str(mode);
                let quote = input.source_quote.as_deref().unwrap_or("");
                if let Err(reason) = verify_authorization_quote(paths, &state, &session_id, quote) {
                    return Some(reason);
                }
                if !has_risk {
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
                    match assert_main_caller(
                        paths,
                        &mut state,
                        &session_id,
                        "修改意图闸模式",
                        &matcher,
                    ) {
                        Ok(hit) => *mode_caller_proof.borrow_mut() = Some((hit, matcher)),
                        Err(err) => return Some(err.message().to_string()),
                    }
                }
            }
        }
        if has_risk {
            if outcome.off_short_circuit {
                off_note = Some(if input.mode_action.is_some() {
                    "intent_gate=off：mode_action 因意图闸关闭未生效，未写会话意图 mode/普通意图状态；已按主会话凭据写入 risk_consent"
                        .to_string()
                } else {
                    "intent_gate=off：未写会话普通意图状态，仅写入 risk_consent".to_string()
                });
            }
            let mode_action_raw = args
                .get("mode_action")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let scope_raw = args
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let top_sq_raw = args
                .get("source_quote")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let matcher = CallerMatcher::RiskConsent {
                session_id: session_id.clone(),
                mode_action: mode_action_raw,
                scope_raw,
                source_quote: top_sq_raw,
                risk_consent: args.get("risk_consent").cloned().unwrap_or(Value::Null),
            };
            match assert_main_caller(
                paths,
                &mut state,
                &session_id,
                "登记/修改/撤销风险确认（risk_consent，仅主会话）",
                &matcher,
            ) {
                Ok(hit) => *mode_caller_proof.borrow_mut() = Some((hit, matcher)),
                Err(err) => return Some(err.message().to_string()),
            }
        }
        None
    })();

    if let Some(reason) = io_gate_reason {
        if has_risk {
            let summary = fresh_rc_summary(&state);
            return Ok(risk_reject(
                &reason,
                summary,
                if outcome.off_short_circuit {
                    gate_str(outcome.gate)
                } else {
                    "ask"
                },
                None,
                off_note.as_deref(),
            ));
        }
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
    let captured_fail_reason: RefCell<Option<String>> = RefCell::new(None);
    let final_asks: RefCell<Option<BTreeMap<String, u64>>> = RefCell::new(None);
    let config_written: RefCell<bool> = RefCell::new(false);
    let config_snapshot =
        if !outcome.off_short_circuit && outcome.apply_scope == Some(ScopeKind::Global) {
            Some(snapshot_config(paths))
        } else {
            None
        };
    let opts = UpdateOptions {
        timeout_ms: None,
        required: true,
    };
    let proof_view = mode_caller_proof
        .borrow()
        .as_ref()
        .map(|(_, m)| crate::caller::provenance_view_for(paths, &session_id, m, now));
    let off_short = outcome.off_short_circuit;
    let update_result = update_state_try(
        paths,
        &opts,
        |state: &mut State| -> Result<IntentTxOutput> {
            let fail = |msg: String, code: &'static str| -> Error {
                *captured_fail_reason.borrow_mut() = Some(msg);
                Error::new(code)
            };
            let Some(sess_new) = state.sessions.get(&session_id).cloned() else {
                return Err(Error::new("intent-review-session-missing"));
            };
            let intent_new = read_intent_obj(&sess_new);
            let ctx_new = intent_context(&cfg, intent_new.as_ref());
            let recheck = check_intent_review(&input, &ctx_new);
            let apply_intent = if off_short {
                if !recheck.off_short_circuit && !recheck.ok {
                    *captured_recheck.borrow_mut() = Some(recheck);
                    return Err(Error::new("intent-recheck-rejected"));
                }
                false
            } else {
                if !recheck.ok || recheck.off_short_circuit {
                    *captured_recheck.borrow_mut() = Some(recheck);
                    return Err(Error::new("intent-recheck-rejected"));
                }
                true
            };

            let mut stored_rc: Option<Value> = None;
            if has_risk {
                let gid_in_lock = crate::risk_consent::bound_goal_id_of(state, &session_id);
                if gid_in_lock != risk_goal_id {
                    return Err(fail(
                        format!(
                            "提交锁内会话绑定 goal_id 已变化（{risk_goal_id} → {gid_in_lock}），拒绝写入"
                        ),
                        "risk-consent-goal-changed",
                    ));
                }
                let now_in = crate::time_util::now_ms();
                let prev_in = state
                    .goals
                    .get(&risk_goal_id)
                    .and_then(|g| g.get("risk_consent"));
                let rc_eff_in = crate::risk_consent::effective_risk_consent_input(args);
                let spec_in = match crate::risk_consent::validate_risk_consent_input(
                    &rc_eff_in, prev_in, now_in,
                ) {
                    Ok(sp) => sp,
                    Err(reason) => {
                        return Err(fail(
                            format!("提交锁内 risk_consent 复核失败：{reason}"),
                            "risk-consent-recheck",
                        ));
                    }
                };
                if let Some(q) = &spec_in.source_quote
                    && let Err(why) = verify_verbatim_quote(paths, state, &session_id, q)
                {
                    return Err(fail(
                        format!("提交锁内 risk_consent 原话复核失败：{why}"),
                        "risk-consent-quote-recheck",
                    ));
                }
                stored_rc = Some(crate::risk_consent::build_stored_risk_consent(
                    &spec_in,
                    prev_in,
                    &risk_goal_id,
                    &session_id,
                    now_in,
                ));
            }

            let root = match &project_root {
                Some(root) => root.clone(),
                None => {
                    let msg = "审计写入失败：无法确定项目根（会话缺少 cwd）".to_string();
                    *captured_audit_err.borrow_mut() = Some(msg);
                    return Err(Error::new("intent-audit-failed"));
                }
            };
            let doc = if has_risk {
                json!({
                    "kind": "risk_consent",
                    "tool": "record_intent_review",
                    "at": now,
                    "session_id": session_id,
                    "goal_id": risk_goal_id,
                    "caller_agent": mode_caller_proof.borrow().as_ref().map(|(h, _)| h.agent_id.as_str()).unwrap_or(""),
                    "input": args,
                    "rejected": false,
                    "result": {
                        "ok": true,
                        "status": "applied",
                        "gate": gate_str(recheck.gate),
                        "risk_consent": stored_rc,
                        "intent_applied": apply_intent,
                        "apply_mode": recheck.apply_mode.map(mode_str),
                        "apply_scope": recheck.apply_scope.map(scope_kind_str),
                        "note": off_note,
                    },
                })
            } else {
                audit_document(&session_id, now, args, &recheck)
            };
            let audit_path = match write_audit_file(&root, &session_id, now, &doc) {
                Ok(p) => p,
                Err(err) => {
                    *captured_audit_err.borrow_mut() = Some(err);
                    return Err(Error::new("intent-audit-failed"));
                }
            };
            // Global config write happens after in-lock recheck and audit file, before state write.
            if apply_intent
                && recheck.apply_scope == Some(ScopeKind::Global)
                && let Some(target_mode) = recheck.apply_mode
            {
                if let Err(config_err) = write_global_intent_gate(paths, mode_str(target_mode)) {
                    *captured_config_err.borrow_mut() = Some(config_err);
                    return Err(Error::new("intent-config-failed"));
                }
                *config_written.borrow_mut() = true;
            }

            let merged_intent = if apply_intent {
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
                if let Some(dm) = input.dialogue_mode {
                    updates.insert("dialogue_mode".into(), Value::String(dm.to_string()));
                }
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
                merged
            } else {
                intent_new.unwrap_or_default()
            };

            if let Some(stored) = &stored_rc {
                let g = state.goals.entry(risk_goal_id.clone()).or_default();
                if g.get("id").is_none() {
                    g.fields
                        .insert("id".into(), Value::String(risk_goal_id.clone()));
                }
                g.fields.insert("risk_consent".into(), stored.clone());
                g.fields.insert("updated_at".into(), json!(now));
            }

            if let Some((ch, m)) = mode_caller_proof.borrow().as_ref() {
                let view = proof_view
                    .as_ref()
                    .expect("proof_view built whenever mode_caller_proof is present");
                commit_caller_proof_in_lock(paths, state, &session_id, &ch.call_id, m, view, now)?;
            }
            *final_asks.borrow_mut() = Some(recheck.asks_remaining.clone());
            let goal_completed = crate::risk_consent::goal_is_completed(state, &risk_goal_id);
            Ok((audit_path, merged_intent, stored_rc, goal_completed))
        },
    );

    match update_result {
        Ok(Some((audit_path, merged_intent, stored_rc, goal_completed))) => {
            let mut final_outcome = outcome.clone();
            if let Some(asks) = final_asks.borrow_mut().take() {
                final_outcome.asks_remaining = asks;
            }
            if !has_risk {
                return Ok(response_json(&final_outcome, Some(&audit_path)));
            }
            let summary = crate::risk_consent::risk_consent_summary(
                stored_rc.as_ref(),
                &risk_goal_id,
                crate::time_util::now_ms(),
                goal_completed,
            );
            let mode_val = if outcome.off_short_circuit {
                intent_mode_of_session(Some(&merged_intent))
            } else {
                merged_intent.get("mode").cloned().unwrap_or(Value::Null)
            };
            let mut v = json!({
                "ok": true,
                "status": "applied",
                "action": stored_rc.as_ref().and_then(|s| s.get("action")).cloned().unwrap_or(Value::Null),
                "goal_id": risk_goal_id,
                "risk_consent": summary,
                "rejected_reason": Value::Null,
                "audit_file": audit_path,
                "note": off_note.map(Value::String).unwrap_or(Value::Null),
            });
            v = attach_intent_response_fields(
                v,
                gate_str(outcome.gate),
                mode_val,
                Value::Object(merged_intent),
                &final_outcome.asks_remaining,
                json!(outcome.must_ask_before),
            );
            Ok(v)
        }
        Ok(None) => Err(Error::new("状态更新失败：未获得状态锁")),
        Err(err) => {
            if *config_written.borrow()
                && let Some(snapshot) = &config_snapshot
            {
                let ordinary_non_cfg_err = captured_recheck.borrow().is_none()
                    && captured_audit_err.borrow().is_none()
                    && captured_config_err.borrow().is_none();
                if (has_risk || ordinary_non_cfg_err)
                    && let Err(restore_err) = restore_config(paths, snapshot)
                {
                    crate::log::log(
                        paths,
                        &format!("{restore_err}；state 未保存，config 回滚未完成"),
                    );
                }
            }
            if let Some(rejected) = captured_recheck.borrow_mut().take() {
                if has_risk {
                    let reason = rejected
                        .rejected_reason
                        .clone()
                        .unwrap_or_else(|| "提交锁内意图复核未通过".to_string());
                    let summary = load_state(paths)
                        .ok()
                        .map(|st| fresh_rc_summary(&st))
                        .unwrap_or_else(|| fresh_rc_summary(&state));
                    return Ok(risk_reject(
                        &reason,
                        summary,
                        gate_str(rejected.gate),
                        None,
                        off_note.as_deref(),
                    ));
                }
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
            if let Some(reason) = captured_fail_reason.borrow_mut().take() {
                let summary = load_state(paths)
                    .ok()
                    .map(|st| fresh_rc_summary(&st))
                    .unwrap_or_else(|| fresh_rc_summary(&state));
                return Ok(risk_reject(
                    &reason,
                    summary,
                    if outcome.off_short_circuit {
                        gate_str(outcome.gate)
                    } else {
                        "ask"
                    },
                    None,
                    off_note.as_deref(),
                ));
            }
            if let Some(audit_err) = captured_audit_err.borrow_mut().take() {
                if has_risk {
                    let summary = load_state(paths)
                        .ok()
                        .map(|st| fresh_rc_summary(&st))
                        .unwrap_or_else(|| fresh_rc_summary(&state));
                    return Ok(risk_reject(
                        &audit_err,
                        summary,
                        gate_str(outcome.gate),
                        None,
                        off_note.as_deref(),
                    ));
                }
                let mut failed = outcome.clone();
                failed.ok = false;
                failed.rejected_reason = Some(audit_err);
                return Ok(response_json(&failed, None));
            }
            if let Some(config_err) = captured_config_err.borrow_mut().take() {
                if has_risk {
                    let summary = load_state(paths)
                        .ok()
                        .map(|st| fresh_rc_summary(&st))
                        .unwrap_or_else(|| fresh_rc_summary(&state));
                    return Ok(risk_reject(
                        &config_err,
                        summary,
                        gate_str(outcome.gate),
                        None,
                        off_note.as_deref(),
                    ));
                }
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
            if has_risk {
                let summary = load_state(paths)
                    .ok()
                    .map(|st| fresh_rc_summary(&st))
                    .unwrap_or_else(|| fresh_rc_summary(&state));
                return Ok(risk_reject(
                    &format!(
                        "risk_consent 提交未成功（state 与凭据均未变更）：{}",
                        err.message()
                    ),
                    summary,
                    gate_str(outcome.gate),
                    Some(json!({"caller_agent": "main"})),
                    off_note.as_deref(),
                ));
            }
            Err(err)
        }
    }
}
