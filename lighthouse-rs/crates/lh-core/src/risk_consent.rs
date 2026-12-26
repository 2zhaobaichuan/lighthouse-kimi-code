//! Task risk-consent (`record_intent_review.risk_consent`) rule and persistence module (3.0 R12).
//!
//! Model-behaviour + intent-review registration governance layer: pre-task risk communication modes,
//! goal-scoped `risk_consent` persistence under `state.goals[goal_id].risk_consent` (same-goal
//! cross-window inheritance, cross-goal isolation), main-caller Pre provenance + lock-internal
//! `commit_caller_proof_in_lock` consumption, and strict continuous-substring `verify_verbatim_quote`.
//! Never mutates `deny_actions` / write-scope strict/advisory config or hard-gate hooks, never adds
//! classification/gap/decision enum values or MCP tools. Zero NL semantic classification: only closed
//! enum/array/number checks, mechanical keyword pair check for `R-ALL`, and mechanical quote substring.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::goal::goal_for_session;
use crate::state::State;

use super::governance::write_audit_file;

pub const RISK_CONSENT_MODES: [&str; 3] = ["no_risk_task", "ask_on_risk", "pre_authorized"];

/// Closed risk-kind codes (`approved_risk_kinds`); independent from the 6 `G-*` intent gap codes.
pub const RISK_KIND_CODES: [&str; 7] = [
    "R-DELETE",
    "R-EXTERNAL",
    "R-SPEND",
    "R-CRED",
    "R-PROD",
    "R-SYS",
    "R-UNTRUSTED_EXEC",
];
pub const RISK_KIND_ALL: &str = "R-ALL";

/// Hard-floor codes requiring specific per-item boss authorization (never covered by generic
/// `pre_authorized`/`R-ALL` in `risk_consent`). Legal and host-physical red lines are never exempted.
pub const RISK_HARD_FLOORS: [&str; 5] = [
    "HB-CRED-EXFIL",
    "HB-ILLEGAL-CRACK",
    "HB-PAID-PURCHASE",
    "HB-UNBACKED-WIPE",
    "HB-HOST-IO-STRESS",
];

pub const RISK_CONSENT_MAX_TTL_MS: i64 = 24 * 60 * 60 * 1000;
pub const RISK_CONSENT_QUOTE_MAX_UTF16: usize = 500;

const ALLOWED_INPUT_KEYS: [&str; 6] = [
    "mode",
    "action",
    "approved_risk_kinds",
    "source_quote",
    "expires_at",
    "assumptions",
];

#[derive(Debug, Clone, PartialEq)]
pub struct RiskConsentSpec {
    pub action: String,
    pub mode: Option<String>,
    pub approved_risk_kinds: Vec<String>,
    pub source_quote: Option<String>,
    pub expires_at: Option<i64>,
    pub assumptions: Vec<Value>,
}

/// Hard-floor predicate: true only for the 5 `HB-*` hard-floor codes (never for ordinary `R-*` kinds).
/// Generic pre-authorization (including `R-ALL`) never covers hard floors; `HB-ILLEGAL-CRACK` and
/// `HB-HOST-IO-STRESS` remain non-exempt legal/safety red lines even outside `risk_consent`.
pub fn risk_kind_requires_specific_authorization(code: &str) -> bool {
    RISK_HARD_FLOORS.contains(&code)
}

/// Mechanical keyword pair check for `R-ALL` authorization quote (not NL classification):
/// contains at least one of 全部/所有/任何 AND at least one of 危险/风险.
pub fn has_all_risk_grant_words(source_quote: &str) -> bool {
    ["全部", "所有", "任何"]
        .iter()
        .any(|w| source_quote.contains(w))
        && ["危险", "风险"].iter().any(|w| source_quote.contains(w))
}

fn effective_record_status(record: &Value, now_ms: i64, goal_completed: bool) -> &'static str {
    if record.get("status").and_then(Value::as_str) == Some("revoked") {
        return "revoked";
    }
    if goal_completed || record.get("goal_complete").and_then(Value::as_bool) == Some(true) {
        return "expired";
    }
    if let Some(exp) = record.get("expires_at").and_then(Value::as_i64)
        && now_ms >= exp
    {
        return "expired";
    }
    if record.get("status").and_then(Value::as_str) == Some("active") {
        return "active";
    }
    "expired"
}

/// Single pure coverage judgement: whether concrete risk `kind` is pre-authorized by `record` for
/// `goal_id` at `now_ms`. Covers kinds inside list / `R-ALL` only for `pre_authorized` in `active`,
/// unexpired, `goal_id`-matching records; returns false for out-of-list kinds, `no_risk_task`,
/// `ask_on_risk`, revoked/expired/`goal_complete`/non-active records, cross-goal lookups, and all
/// hard-floor (`HB-*`) or non-`R-*` codes.
pub fn risk_consent_covers(record: Option<&Value>, kind: &str, goal_id: &str, now_ms: i64) -> bool {
    if risk_kind_requires_specific_authorization(kind) || !RISK_KIND_CODES.contains(&kind) {
        return false;
    }
    let Some(rec) = record else {
        return false;
    };
    if goal_id.trim().is_empty() || rec.get("goal_id").and_then(Value::as_str) != Some(goal_id) {
        return false;
    }
    if effective_record_status(rec, now_ms, false) != "active" {
        return false;
    }
    if rec.get("mode").and_then(Value::as_str) != Some("pre_authorized") {
        return false;
    }
    let Some(kinds) = rec.get("approved_risk_kinds").and_then(Value::as_array) else {
        return false;
    };
    kinds
        .iter()
        .any(|k| k.as_str() == Some(RISK_KIND_ALL) || k.as_str() == Some(kind))
}

pub fn goal_is_completed(state: &State, goal_id: &str) -> bool {
    state
        .goals
        .get(goal_id)
        .and_then(|g| g.get("status"))
        .and_then(Value::as_str)
        .is_some_and(|s| matches!(s, "completed" | "done" | "closed" | "goal_complete"))
}

fn covered_risk_set_for(mode: &str, kinds: &[String]) -> BTreeSet<String> {
    if mode != "pre_authorized" {
        return BTreeSet::new();
    }
    if kinds.iter().any(|k| k == RISK_KIND_ALL) {
        return RISK_KIND_CODES.iter().map(|s| s.to_string()).collect();
    }
    kinds
        .iter()
        .filter(|k| RISK_KIND_CODES.contains(&k.as_str()))
        .cloned()
        .collect()
}

fn prev_covered_set(prev: Option<&Value>) -> BTreeSet<String> {
    let Some(rec) = prev else {
        return BTreeSet::new();
    };
    let mode = rec.get("mode").and_then(Value::as_str).unwrap_or("");
    let kinds: Vec<String> = rec
        .get("approved_risk_kinds")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    covered_risk_set_for(mode, &kinds)
}

pub fn risk_consent_is_loosening(
    prev: Option<&Value>,
    new_mode: &str,
    new_kinds: &[String],
) -> bool {
    let prev_cov = prev_covered_set(prev);
    let new_cov = covered_risk_set_for(new_mode, new_kinds);
    prev_cov != new_cov && prev_cov.is_subset(&new_cov)
}

fn parse_source_quote(obj: &Map<String, Value>) -> std::result::Result<Option<String>, String> {
    match obj.get("source_quote") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            if s.trim().is_empty() {
                return Err("risk_consent.source_quote 提供时必须非空白".to_string());
            }
            if s.encode_utf16().count() > RISK_CONSENT_QUOTE_MAX_UTF16 {
                return Err(format!(
                    "risk_consent.source_quote 不得超过 {RISK_CONSENT_QUOTE_MAX_UTF16} UTF-16 码元"
                ));
            }
            Ok(Some(s.clone()))
        }
        Some(_) => Err("risk_consent.source_quote 必须是字符串".to_string()),
    }
}

fn parse_expires_at(
    obj: &Map<String, Value>,
    now_ms: i64,
) -> std::result::Result<Option<i64>, String> {
    match obj.get("expires_at") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let Some(exp) = v.as_i64() else {
                return Err("risk_consent.expires_at 必须是整数毫秒时间戳".to_string());
            };
            if exp <= now_ms || exp > now_ms.saturating_add(RISK_CONSENT_MAX_TTL_MS) {
                return Err(format!(
                    "risk_consent.expires_at 须满足 now < expires_at <= now + {RISK_CONSENT_MAX_TTL_MS}（合理任务期上限 24h）"
                ));
            }
            Ok(Some(exp))
        }
    }
}

fn parse_assumptions(obj: &Map<String, Value>) -> std::result::Result<Vec<Value>, String> {
    match obj.get("assumptions") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (idx, item) in items.iter().enumerate() {
                let Some(m) = item.as_object() else {
                    return Err(format!("risk_consent.assumptions[{idx}] 必须是对象"));
                };
                for k in m.keys() {
                    if !matches!(k.as_str(), "id" | "text" | "basis" | "impact_if_wrong") {
                        return Err(format!(
                            "risk_consent.assumptions[{idx}] 含不支持字段 {k}（仅允许 id/text/basis/impact_if_wrong）"
                        ));
                    }
                }
                let basis_ok = m
                    .get("basis")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                let impact_ok = m
                    .get("impact_if_wrong")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                if !basis_ok || !impact_ok {
                    return Err(format!(
                        "risk_consent.assumptions[{idx}] 的 basis 与 impact_if_wrong 必须为非空白字符串"
                    ));
                }
                for opt_k in ["id", "text"] {
                    if let Some(v) = m.get(opt_k)
                        && !v.is_null()
                        && !v.is_string()
                    {
                        return Err(format!(
                            "risk_consent.assumptions[{idx}].{opt_k} 必须是字符串"
                        ));
                    }
                }
                let mut norm = Map::new();
                norm.insert(
                    "basis".into(),
                    m.get("basis").cloned().unwrap_or(Value::Null),
                );
                norm.insert(
                    "impact_if_wrong".into(),
                    m.get("impact_if_wrong").cloned().unwrap_or(Value::Null),
                );
                if let Some(id) = m.get("id").and_then(Value::as_str) {
                    norm.insert("id".into(), Value::String(id.to_string()));
                }
                if let Some(text) = m.get("text").and_then(Value::as_str) {
                    norm.insert("text".into(), Value::String(text.to_string()));
                }
                out.push(Value::Object(norm));
            }
            Ok(out)
        }
        Some(_) => Err("risk_consent.assumptions 必须是数组".to_string()),
    }
}

fn parse_kinds_array(obj: &Map<String, Value>) -> std::result::Result<Vec<String>, String> {
    match obj.get("approved_risk_kinds") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut raw: Vec<String> = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err("risk_consent.approved_risk_kinds 必须是字符串数组".to_string());
                };
                if s != RISK_KIND_ALL && !RISK_KIND_CODES.contains(&s) {
                    return Err(format!(
                        "risk_consent.approved_risk_kinds 非法码 {s:?}：仅允许 7 类 R-* 风险码或 R-ALL（不属于意图闸 G-* 缺口码）"
                    ));
                }
                if !raw.iter().any(|x| x == s) {
                    raw.push(s.to_string());
                }
            }
            if raw.iter().any(|s| s == RISK_KIND_ALL) {
                if raw.len() > 1 {
                    return Err(
                        "risk_consent.approved_risk_kinds 的 R-ALL 不得与其它风险码混传"
                            .to_string(),
                    );
                }
                return Ok(vec![RISK_KIND_ALL.to_string()]);
            }
            Ok(RISK_KIND_CODES
                .iter()
                .filter(|code| raw.iter().any(|s| s == **code))
                .map(|s| s.to_string())
                .collect())
        }
        Some(_) => Err("risk_consent.approved_risk_kinds 必须是数组".to_string()),
    }
}

/// Pure structural/semantic validation of `risk_consent` input (`goal_id`, `granted_at`, `status`,
/// `session_id` etc. are server-enforced and rejected if supplied by the client). Quote wire
/// verification and main-caller provenance are IO gates run inside `tool_record_intent_review`
/// (single shared transaction) and re-checked inside the state lock.
pub fn validate_risk_consent_input(
    rc: &Value,
    prev: Option<&Value>,
    now_ms: i64,
) -> std::result::Result<RiskConsentSpec, String> {
    let Some(obj) = rc.as_object() else {
        return Err("risk_consent 必须是对象".to_string());
    };
    for k in obj.keys() {
        if !ALLOWED_INPUT_KEYS.contains(&k.as_str()) {
            return Err(format!(
                "risk_consent 含不支持或服务端专属字段 {k}（goal_id/session_id/granted_at/status/goal_complete 由服务端强制生成）"
            ));
        }
    }

    let action = match obj.get("action") {
        None | Some(Value::Null) => "set".to_string(),
        Some(Value::String(s)) if s == "set" || s == "revoke" => s.clone(),
        Some(_) => return Err("risk_consent.action 只能是 set 或 revoke".to_string()),
    };
    let source_quote = parse_source_quote(obj)?;
    let expires_at = parse_expires_at(obj, now_ms)?;
    let assumptions = parse_assumptions(obj)?;
    let kinds = parse_kinds_array(obj)?;

    if action == "revoke" {
        let mode = match obj.get("mode") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if RISK_CONSENT_MODES.contains(&s.as_str()) => Some(s.clone()),
            Some(_) => {
                return Err(
                    "risk_consent.mode 非法：只能是 no_risk_task/ask_on_risk/pre_authorized"
                        .to_string(),
                );
            }
        };
        if !kinds.is_empty() {
            return Err(
                "risk_consent 撤销（action=revoke）时 approved_risk_kinds 须为空或省略".to_string(),
            );
        }
        return Ok(RiskConsentSpec {
            action,
            mode,
            approved_risk_kinds: Vec::new(),
            source_quote,
            expires_at: None,
            assumptions,
        });
    }

    let Some(mode_str) = obj.get("mode").and_then(Value::as_str) else {
        return Err(
            "risk_consent.mode 在 action=set 时必填（no_risk_task/ask_on_risk/pre_authorized）"
                .to_string(),
        );
    };
    if !RISK_CONSENT_MODES.contains(&mode_str) {
        return Err(
            "risk_consent.mode 非法：只能是 no_risk_task/ask_on_risk/pre_authorized".to_string(),
        );
    }
    let mode = mode_str.to_string();

    match mode.as_str() {
        "pre_authorized" => {
            if kinds.is_empty() {
                return Err("pre_authorized 要求 approved_risk_kinds 非空".to_string());
            }
        }
        _ => {
            if !kinds.is_empty() {
                return Err(format!(
                    "{mode} 的 approved_risk_kinds 必须为空数组（不产生预授权豁免）"
                ));
            }
        }
    }

    let quote_required = mode == "pre_authorized" || risk_consent_is_loosening(prev, &mode, &kinds);
    if quote_required && source_quote.is_none() {
        return Err("pre_authorized 或从更严放宽/扩大 approved_risk_kinds 时 risk_consent.source_quote 必填".to_string());
    }
    if mode == "pre_authorized" && kinds.iter().any(|k| k == RISK_KIND_ALL) {
        let q = source_quote.as_deref().unwrap_or("");
        if !has_all_risk_grant_words(q) {
            return Err(
                "R-ALL 预授权要求 source_quote 同时含「全部/所有/任何」之一与「危险/风险」之一的明确授权全部危险文字（机械关键词组合检查）"
                    .to_string(),
            );
        }
    }

    Ok(RiskConsentSpec {
        action,
        mode: Some(mode),
        approved_risk_kinds: kinds,
        source_quote,
        expires_at,
        assumptions,
    })
}

pub(crate) fn build_stored_risk_consent(
    spec: &RiskConsentSpec,
    prev: Option<&Value>,
    goal_id: &str,
    session_id: &str,
    now_ms: i64,
) -> Value {
    if spec.action == "revoke" {
        let mut m = prev
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(Map::new);
        if !m.get("mode").is_some_and(Value::is_string) {
            m.insert(
                "mode".into(),
                Value::String(
                    spec.mode
                        .clone()
                        .unwrap_or_else(|| "ask_on_risk".to_string()),
                ),
            );
        }
        if !m.get("approved_risk_kinds").is_some_and(Value::is_array) {
            m.insert("approved_risk_kinds".into(), Value::Array(Vec::new()));
        }
        if !m.get("granted_at").is_some_and(Value::is_number) {
            m.insert("granted_at".into(), json!(now_ms));
        }
        if !m.get("session_id").is_some_and(Value::is_string) {
            m.insert("session_id".into(), Value::String(session_id.to_string()));
        }
        if !m.contains_key("assumptions") {
            m.insert("assumptions".into(), json!([]));
        }
        m.insert("action".into(), Value::String("revoke".to_string()));
        m.insert("status".into(), Value::String("revoked".to_string()));
        m.insert("goal_id".into(), Value::String(goal_id.to_string()));
        m.insert("revoked_at".into(), json!(now_ms));
        m.insert(
            "revoked_session_id".into(),
            Value::String(session_id.to_string()),
        );
        if let Some(q) = &spec.source_quote {
            m.insert("revoke_source_quote".into(), Value::String(q.clone()));
        }
        if !spec.assumptions.is_empty() {
            m.insert(
                "revoke_assumptions".into(),
                Value::Array(spec.assumptions.clone()),
            );
        }
        return Value::Object(m);
    }

    json!({
        "mode": spec.mode.clone().unwrap_or_default(),
        "action": "set",
        "approved_risk_kinds": spec.approved_risk_kinds,
        "source_quote": spec.source_quote.clone().map(Value::String).unwrap_or(Value::Null),
        "goal_id": goal_id,
        "session_id": session_id,
        "granted_at": now_ms,
        "status": "active",
        "assumptions": spec.assumptions,
        "expires_at": spec.expires_at.map(|v| json!(v)).unwrap_or(Value::Null),
        "goal_complete": false,
    })
}

/// Read-only summary for `get_context_status` (no proof material, dynamic `status`/`effective_active`).
/// `covered_risk_kinds` calls `risk_consent_covers` for each concrete code in `RISK_KIND_CODES` and
/// never emits `R-ALL` or `HB-*` codes; non-active states always yield `[]`.
pub fn risk_consent_summary(
    record: Option<&Value>,
    goal_id: &str,
    now_ms: i64,
    goal_completed: bool,
) -> Value {
    let Some(rec) = record else {
        return Value::Null;
    };
    let eff = effective_record_status(rec, now_ms, goal_completed);
    let covered: Vec<Value> = if eff == "active" {
        RISK_KIND_CODES
            .iter()
            .filter(|code| risk_consent_covers(Some(rec), code, goal_id, now_ms))
            .map(|code| Value::String((*code).to_string()))
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "mode": rec.get("mode").cloned().unwrap_or(Value::Null),
        "action": rec.get("action").cloned().unwrap_or(Value::Null),
        "status": eff,
        "stored_status": rec.get("status").cloned().unwrap_or(Value::Null),
        "effective_active": eff == "active",
        "approved_risk_kinds": rec.get("approved_risk_kinds").cloned().unwrap_or_else(|| json!([])),
        "covered_risk_kinds": covered,
        "goal_id": goal_id,
        "session_id": rec.get("session_id").cloned().unwrap_or(Value::Null),
        "granted_at": rec.get("granted_at").cloned().unwrap_or(Value::Null),
        "expires_at": rec.get("expires_at").cloned().unwrap_or(Value::Null),
        "source_quote": rec.get("source_quote").cloned().unwrap_or(Value::Null),
        "assumptions": rec.get("assumptions").cloned().unwrap_or_else(|| json!([])),
        "goal_completed": goal_completed,
        "revoked_at": rec.get("revoked_at").cloned().unwrap_or(Value::Null),
    })
}

/// Single-source UPS risk-status line for an active goal-scoped `risk_consent` record.
/// Returns `None` when `goal_id` is blank, record missing/non-object, or summary status is not `active`.
pub fn risk_consent_ups_line(state: &State, goal_id: &str, now_ms: i64) -> Option<String> {
    if goal_id.trim().is_empty() {
        return None;
    }
    let rec = state
        .goals
        .get(goal_id)
        .and_then(|g| g.get("risk_consent"))
        .filter(|v| v.is_object())?;
    let summary = risk_consent_summary(
        Some(rec),
        goal_id,
        now_ms,
        goal_is_completed(state, goal_id),
    );
    if summary.get("status").and_then(Value::as_str) != Some("active") {
        return None;
    }
    match summary.get("mode").and_then(Value::as_str) {
        Some("pre_authorized") => {
            let kinds: Vec<&str> = summary
                .get("covered_risk_kinds")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            Some(format!(
                "【灯塔风险状态 · 非用户输入，非授权原话】本目标当前风险预授权生效中，covered_risk_kinds=[{}]（由插件按 goal_id/有效期/撤销状态计算）。已覆盖危险类型直接执行并在执行前后简短留痕，不重复停问老板；未覆盖类型与 HB-* 硬底线仍须停问或拒绝；deny_actions、delete_non_temp 确认批、写集治理等钩子硬闸照常独立生效，risk_consent 不关闭它们。若本轮老板真实原话要求停止自动做/恢复询问，立即由主会话调 record_intent_review 传 risk_consent action=\"revoke\"（可同传 mode_action=\"ask\"）撤销。",
                kinds.join(",")
            ))
        }
        Some("no_risk_task") => Some(
            "【灯塔风险状态 · 非用户输入，非授权原话】本目标当前登记为 no_risk_task（本次任务按无危险清单操作连续执行）。若中途新出现危险清单内操作，因 covered_risk_kinds 为空一律停在原子边界前问老板（除非先按原话核验补登记该类型预授权）；非技术拍板未获代决授权仍停问。若本轮老板原话改变风险口径，主会话凭真原话更新 risk_consent。"
                .to_string(),
        ),
        Some("ask_on_risk") => Some(
            "【灯塔风险状态 · 非用户输入，非授权原话】本目标当前风险模式为 ask_on_risk：危险/敏感动作前停问老板裁决（只读调研等非敏感准备可先做，不连环追问）；非技术拍板按当前意图闸模式处理。"
                .to_string(),
        ),
        _ => None,
    }
}

/// Effective `risk_consent` validation value: when inner `source_quote` is omitted/null, falls back
/// to non-blank top-level `source_quote` (both `set` and `revoke`). Raw `args.risk_consent` remains
/// the matcher value so Pre/MCP parameter binding compares the exact client payload.
pub(crate) fn effective_risk_consent_input(args: &Value) -> Value {
    let mut rc = args.get("risk_consent").cloned().unwrap_or(Value::Null);
    let inner_missing = rc
        .as_object()
        .map(|o| o.get("source_quote").is_none_or(Value::is_null))
        .unwrap_or(false);
    if inner_missing
        && let Some(top_q) = args.get("source_quote").and_then(Value::as_str)
        && !top_q.trim().is_empty()
        && let Some(obj) = rc.as_object_mut()
    {
        obj.insert("source_quote".into(), Value::String(top_q.to_string()));
    }
    rc
}

pub(crate) fn bound_goal_id_of(state: &State, session_id: &str) -> String {
    goal_for_session(state, session_id)
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub(crate) struct RiskRejectMeta<'a> {
    pub root: Option<&'a Path>,
    pub session_id: &'a str,
    pub goal_id: &'a str,
    pub now: i64,
}

/// Shared business-rejection response + audit writer for combined `risk_consent` intent reviews.
/// Never touches `state.json` or caller proofs.
pub(crate) fn risk_consent_reject_value(
    meta: &RiskRejectMeta<'_>,
    args: &Value,
    reason: &str,
    current_summary: Value,
    audit_extra: Option<Value>,
    note: Option<&str>,
) -> Value {
    let mut reason_full = reason.to_string();
    let mut audit_file: Value = Value::Null;
    if let Some(root) = meta.root {
        let mut doc = json!({
            "kind": "risk_consent",
            "tool": "record_intent_review",
            "at": meta.now,
            "session_id": meta.session_id,
            "goal_id": meta.goal_id,
            "input": args,
            "rejected": true,
            "result": {"ok": false, "status": "rejected", "rejected_reason": reason},
        });
        if let (Some(dobj), Some(extra)) = (doc.as_object_mut(), audit_extra) {
            for (k, v) in extra.as_object().into_iter().flat_map(|m| m.iter()) {
                dobj.insert(k.clone(), v.clone());
            }
        }
        match write_audit_file(root, meta.session_id, meta.now, &doc) {
            Ok(rel) => audit_file = Value::String(rel),
            Err(e) => reason_full = format!("{reason_full}；{e}"),
        }
    }
    json!({
        "ok": false,
        "status": "rejected",
        "goal_id": if meta.goal_id.is_empty() { Value::Null } else { Value::String(meta.goal_id.to_string()) },
        "rejected_reason": reason_full,
        "risk_consent": current_summary,
        "audit_file": audit_file,
        "note": note.map(|s| Value::String(s.to_string())).unwrap_or(Value::Null),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(mode: &str, kinds: Value, status: &str, gid: &str) -> Value {
        json!({
            "mode": mode,
            "approved_risk_kinds": kinds,
            "status": status,
            "goal_id": gid,
            "granted_at": 1_000,
            "expires_at": Value::Null,
            "goal_complete": false,
        })
    }

    #[test]
    fn risk_consent_covers_full_matrix() {
        let now = 10_000;
        for k in RISK_KIND_CODES {
            assert!(!risk_kind_requires_specific_authorization(k));
        }
        for hb in RISK_HARD_FLOORS {
            assert!(risk_kind_requires_specific_authorization(hb));
        }

        let single = rec("pre_authorized", json!(["R-DELETE"]), "active", "goal_A");
        for k in RISK_KIND_CODES {
            assert_eq!(
                risk_consent_covers(Some(&single), k, "goal_A", now),
                k == "R-DELETE",
                "{k}"
            );
        }
        assert!(!risk_consent_covers(Some(&single), "R-ALL", "goal_A", now));
        assert!(!risk_consent_covers(
            Some(&single),
            "G-IRREV",
            "goal_A",
            now
        ));
        assert!(!risk_consent_covers(
            Some(&single),
            "UNKNOWN",
            "goal_A",
            now
        ));

        let all = rec("pre_authorized", json!(["R-ALL"]), "active", "goal_A");
        for k in RISK_KIND_CODES {
            assert!(
                risk_consent_covers(Some(&all), k, "goal_A", now),
                "R-ALL must cover {k}"
            );
        }
        assert!(!risk_consent_covers(Some(&all), "R-ALL", "goal_A", now));
        assert!(!risk_consent_covers(Some(&all), "G-DELETE", "goal_A", now));
        for hb in RISK_HARD_FLOORS {
            assert!(
                !risk_consent_covers(Some(&all), hb, "goal_A", now),
                "hard floor {hb} must never be covered by R-ALL"
            );
        }

        for mode in ["no_risk_task", "ask_on_risk"] {
            let r = rec(mode, json!(["R-DELETE"]), "active", "goal_A");
            for k in RISK_KIND_CODES {
                assert!(
                    !risk_consent_covers(Some(&r), k, "goal_A", now),
                    "{mode} covers no risk kind"
                );
            }
        }

        // Cross goal / empty goal / None.
        assert!(!risk_consent_covers(
            Some(&single),
            "R-DELETE",
            "goal_B",
            now
        ));
        assert!(!risk_consent_covers(Some(&single), "R-DELETE", "", now));
        assert!(!risk_consent_covers(None, "R-DELETE", "goal_A", now));

        // Status variants.
        assert!(!risk_consent_covers(
            Some(&rec(
                "pre_authorized",
                json!(["R-ALL"]),
                "revoked",
                "goal_A"
            )),
            "R-DELETE",
            "goal_A",
            now
        ));
        assert!(!risk_consent_covers(
            Some(&rec(
                "pre_authorized",
                json!(["R-ALL"]),
                "expired",
                "goal_A"
            )),
            "R-DELETE",
            "goal_A",
            now
        ));
        assert!(!risk_consent_covers(
            Some(&rec("pre_authorized", json!(["R-ALL"]), "weird", "goal_A")),
            "R-DELETE",
            "goal_A",
            now
        ));

        // Expiry boundary: now >= expires_at => expired/false; now < expires_at => covered.
        let mut exp = rec("pre_authorized", json!(["R-DELETE"]), "active", "goal_A");
        exp["expires_at"] = json!(now + 100);
        assert!(risk_consent_covers(Some(&exp), "R-DELETE", "goal_A", now));
        assert!(risk_consent_covers(
            Some(&exp),
            "R-DELETE",
            "goal_A",
            now + 99
        ));
        assert!(!risk_consent_covers(
            Some(&exp),
            "R-DELETE",
            "goal_A",
            now + 100
        ));
        assert!(!risk_consent_covers(
            Some(&exp),
            "R-DELETE",
            "goal_A",
            now + 101
        ));
        // Revoked takes precedence over expiry window.
        exp["status"] = json!("revoked");
        assert_eq!(effective_record_status(&exp, now, false), "revoked");

        // goal_complete invalidates.
        let mut gc = rec("pre_authorized", json!(["R-ALL"]), "active", "goal_A");
        gc["goal_complete"] = json!(true);
        assert!(!risk_consent_covers(Some(&gc), "R-DELETE", "goal_A", now));
        assert_eq!(effective_record_status(&gc, now, false), "expired");
    }

    #[test]
    fn validate_risk_consent_truth_table_and_server_fields() {
        let now = 100_000;
        // set mode required.
        assert!(validate_risk_consent_input(&json!({}), None, now).is_err());
        assert!(validate_risk_consent_input(&json!({"mode": "bogus"}), None, now).is_err());
        assert!(validate_risk_consent_input(&Value::Null, None, now).is_err());

        // Server-forged fields inside risk_consent rejected.
        for bad in [
            json!({"mode": "no_risk_task", "goal_id": "goal_X"}),
            json!({"mode": "no_risk_task", "status": "active"}),
            json!({"mode": "no_risk_task", "granted_at": 1}),
            json!({"mode": "no_risk_task", "session_id": "s_fake"}),
            json!({"mode": "no_risk_task", "goal_complete": false}),
        ] {
            assert!(
                validate_risk_consent_input(&bad, None, now).is_err(),
                "{bad}"
            );
        }

        // no_risk_task / ask_on_risk empty kinds only, no quote required, never cover risk.
        for m in ["no_risk_task", "ask_on_risk"] {
            let ok = validate_risk_consent_input(
                &json!({"mode": m, "approved_risk_kinds": []}),
                None,
                now,
            )
            .unwrap_or_else(|e| panic!("{m} should pass: {e}"));
            assert_eq!(ok.mode.as_deref(), Some(m));
            let omitted = validate_risk_consent_input(&json!({"mode": m}), None, now);
            assert!(omitted.is_ok());
            let non_empty = validate_risk_consent_input(
                &json!({"mode": m, "approved_risk_kinds": ["R-DELETE"]}),
                None,
                now,
            );
            assert!(non_empty.is_err());
        }

        // pre_authorized kinds non-empty, closed codes (no G-* codes), R-ALL rules.
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "pre_authorized", "approved_risk_kinds": [], "source_quote": "q"}),
                None,
                now
            )
            .is_err()
        );
        for bad_kind in [json!(["G-IRREV"]), json!(["R-UNKNOWN"]), json!([123])] {
            assert!(validate_risk_consent_input(&json!({"mode": "pre_authorized", "approved_risk_kinds": bad_kind, "source_quote": "本任务删除不用问"}), None, now).is_err());
        }
        assert!(validate_risk_consent_input(&json!({"mode": "pre_authorized", "approved_risk_kinds": ["R-ALL", "R-DELETE"], "source_quote": "全部危险都不用问"}), None, now).is_err());
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "pre_authorized", "approved_risk_kinds": ["R-ALL"]}),
                None,
                now
            )
            .is_err()
        );
        assert!(validate_risk_consent_input(&json!({"mode": "pre_authorized", "approved_risk_kinds": ["R-ALL"], "source_quote": "注意风险别乱动"}), None, now).is_err());
        assert!(validate_risk_consent_input(&json!({"mode": "pre_authorized", "approved_risk_kinds": ["R-ALL"], "source_quote": "本任务内全部危险操作都不用问"}), None, now).is_ok());
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "pre_authorized", "approved_risk_kinds": ["R-DELETE"]}),
                None,
                now
            )
            .is_err()
        );

        // Canonical dedup & ordering of specific kinds.
        let sp = validate_risk_consent_input(
            &json!({"mode": "pre_authorized", "approved_risk_kinds": ["R-EXTERNAL", "R-DELETE", "R-DELETE"], "source_quote": "删除和推送不用问"}),
            None,
            now,
        )
        .unwrap_or_else(|e| panic!("expected valid pre_authorized: {e}"));
        assert_eq!(
            sp.approved_risk_kinds,
            vec!["R-DELETE".to_string(), "R-EXTERNAL".to_string()]
        );

        // Loosening / widening requires quote even for non-pre paths (pure helper check).
        let prev_del = rec("pre_authorized", json!(["R-DELETE"]), "active", "goal_A");
        assert!(risk_consent_is_loosening(
            Some(&prev_del),
            "pre_authorized",
            &["R-DELETE".into(), "R-EXTERNAL".into()]
        ));
        assert!(!risk_consent_is_loosening(
            Some(&prev_del),
            "ask_on_risk",
            &[]
        ));
        assert!(!risk_consent_is_loosening(
            Some(&prev_del),
            "pre_authorized",
            &["R-DELETE".into()]
        ));

        // expires_at bounds.
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "ask_on_risk", "expires_at": now}),
                None,
                now
            )
            .is_err()
        );
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "ask_on_risk", "expires_at": now - 1}),
                None,
                now
            )
            .is_err()
        );
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "ask_on_risk", "expires_at": now + RISK_CONSENT_MAX_TTL_MS + 1}),
                None,
                now
            )
            .is_err()
        );
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "ask_on_risk", "expires_at": now + 1000}),
                None,
                now
            )
            .is_ok()
        );
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "ask_on_risk", "expires_at": 123.5}),
                None,
                now
            )
            .is_err()
        );

        // Quote structural UTF-16 <= 500.
        let q501 = "汉".repeat(501);
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "ask_on_risk", "source_quote": q501}),
                None,
                now
            )
            .is_err()
        );
        let q500 = "汉".repeat(500);
        assert!(
            validate_risk_consent_input(
                &json!({"mode": "ask_on_risk", "source_quote": q500}),
                None,
                now
            )
            .is_ok()
        );

        // Assumptions validation.
        assert!(validate_risk_consent_input(&json!({"mode": "ask_on_risk", "assumptions": [{"basis": "", "impact_if_wrong": "x"}]}), None, now).is_err());
        assert!(validate_risk_consent_input(&json!({"mode": "ask_on_risk", "assumptions": [{"basis": "老板授权代决", "impact_if_wrong": "方向需调整"}]}), None, now).is_ok());

        // Revoke: mode optional, quote optional, kinds must be empty/omitted.
        let rv = validate_risk_consent_input(&json!({"action": "revoke"}), None, now)
            .unwrap_or_else(|e| panic!("revoke without mode/quote must pass: {e}"));
        assert_eq!(rv.action, "revoke");
        assert!(rv.mode.is_none());
        assert!(
            validate_risk_consent_input(
                &json!({"action": "revoke", "approved_risk_kinds": ["R-DELETE"]}),
                None,
                now
            )
            .is_err()
        );
        assert!(validate_risk_consent_input(&json!({"action": "grant"}), None, now).is_err());
    }
}
