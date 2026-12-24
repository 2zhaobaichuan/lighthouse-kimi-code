//! L14 continuation directive (09 §6.7): pure evaluation, resume decision and read-side blocks.

pub mod tool;

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::js::{js_trim, utf16_len};
use crate::paths::Paths;
use crate::relay::read_relay_context;

pub use tool::tool_record_continuation_directive;

pub const CONTINUATION_TOOL_NAME: &str = "record_continuation_directive";
pub const WORK_LINE_SCOPE: [&str; 5] = [
    "production",
    "toolchain",
    "maintenance",
    "research",
    "mixed",
];
pub const STOP_CONDITIONS_ENUM: [&str; 5] = [
    "goal_complete",
    "quota_exhausted",
    "blocked_no_next_step",
    "hard_gate_requires_user",
    "user_revoke",
];
pub const STOP_REQUIRED: [&str; 2] = ["goal_complete", "quota_exhausted"];

pub fn is_continuation_tool(name: &str) -> bool {
    name == CONTINUATION_TOOL_NAME
}

pub fn read_continuation_enabled(paths: &Paths) -> bool {
    crate::governance::read_config_readonly(paths).continuation_enabled
}

/// Pure structural check of `source_quote`: type, non-blank after `js_trim`, UTF-16 length <= 500.
/// Never inspects the text content (no keyword or semantic matching).
pub fn valid_source_quote(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => !js_trim(s).is_empty() && utf16_len(s) <= 500,
        _ => false,
    }
}

pub fn validate_stop_conditions(v: Option<&Value>) -> bool {
    let Some(Value::Array(items)) = v else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    for item in items {
        match item.as_str() {
            Some(s) if STOP_CONDITIONS_ENUM.contains(&s) => {}
            _ => return false,
        }
    }
    let has = |req: &str| items.iter().any(|i| i.as_str() == Some(req));
    has(STOP_REQUIRED[0]) && has(STOP_REQUIRED[1])
}

pub fn validate_scope(v: Option<&Value>) -> bool {
    let Some(Value::Array(items)) = v else {
        return false;
    };
    !items.is_empty()
        && items
            .iter()
            .all(|i| i.as_str().is_some_and(|s| WORK_LINE_SCOPE.contains(&s)))
}

/// Pure mechanical grant field validation (rule 3). Returns `Err(rejected_reason)` on failure.
pub fn validate_grant_fields(args: &Value) -> std::result::Result<(), String> {
    match args.get("mode") {
        Some(Value::String(s)) if s == "until_done" => {}
        _ => return Err("mode 必须是 until_done".to_string()),
    }
    if !validate_scope(args.get("scope")) {
        return Err(
            "scope 必须是非空数组，且每项都属于 production/toolchain/maintenance/research/mixed"
                .to_string(),
        );
    }
    if !validate_stop_conditions(args.get("stop_conditions")) {
        return Err(
            "stop_conditions 必须是非空数组，每项属于封闭枚举且同时包含 goal_complete 与 quota_exhausted"
                .to_string(),
        );
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContinuationEval {
    pub present: bool,
    pub structurally_valid: bool,
    pub effective: bool,
    pub reason: &'static str,
    pub directive_id: Option<String>,
    pub source_quote: Option<String>,
    pub status: Option<String>,
}

pub fn is_structurally_valid_continuation(v: &Value) -> bool {
    let Some(m) = v.as_object() else {
        return false;
    };
    let non_empty_str = |k: &str| {
        m.get(k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    };
    match m.get("status").and_then(Value::as_str) {
        Some("active") | Some("revoked") => {}
        _ => return false,
    }
    if !non_empty_str("directive_id") || !non_empty_str("source_quote") {
        return false;
    }
    if !m.get("goal_id").is_some_and(Value::is_string) {
        return false;
    }
    if !validate_scope(m.get("scope")) || !validate_stop_conditions(m.get("stop_conditions")) {
        return false;
    }
    m.get("mode").and_then(Value::as_str) == Some("until_done")
}

pub fn evaluate_continuation(
    goal_cont: Option<&Value>,
    goal_exists: bool,
    goal_key: &str,
    goal_status: Option<&str>,
    work_line: Option<&str>,
) -> ContinuationEval {
    let present = goal_cont.is_some_and(|v| !v.is_null());
    let Some(raw) = goal_cont.filter(|v| !v.is_null()) else {
        return ContinuationEval {
            present: false,
            structurally_valid: false,
            effective: false,
            reason: "no_continuation",
            directive_id: None,
            source_quote: None,
            status: None,
        };
    };
    let directive_id = raw
        .get("directive_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let source_quote = raw
        .get("source_quote")
        .and_then(Value::as_str)
        .map(str::to_string);
    let status = raw
        .get("status")
        .and_then(Value::as_str)
        .map(str::to_string);
    let base = |reason: &'static str, effective: bool, valid: bool| ContinuationEval {
        present,
        structurally_valid: valid,
        effective,
        reason,
        directive_id: directive_id.clone(),
        source_quote: source_quote.clone(),
        status: status.clone(),
    };
    if !present {
        return base("no_continuation", false, false);
    }
    if !is_structurally_valid_continuation(raw) {
        return base("corrupt", false, false);
    }
    let stored_goal_id = raw.get("goal_id").and_then(Value::as_str).unwrap_or("");
    if stored_goal_id != goal_key {
        return base("goal_id_mismatch", false, true);
    }
    if !goal_exists {
        return base("goal_missing", false, true);
    }
    if matches!(goal_status, Some("closed") | Some("archived")) {
        return base("goal_closed", false, true);
    }
    if status.as_deref() == Some("revoked") {
        return base("status_revoked", false, true);
    }
    let in_scope = work_line
        .filter(|w| WORK_LINE_SCOPE.contains(w))
        .and_then(|w| {
            raw.get("scope")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().any(|x| x.as_str() == Some(w)))
        })
        .unwrap_or(false);
    if !in_scope {
        return base("work_line_not_in_scope", false, true);
    }
    base("active", true, true)
}

pub fn continuation_block(
    goal_cont: Option<&Value>,
    goal_exists: bool,
    goal_key: &str,
    goal_status: Option<&str>,
    work_line: Option<&str>,
    continuation_enabled: bool,
) -> Value {
    if !continuation_enabled {
        return Value::Null;
    }
    let Some(raw) = goal_cont.filter(|v| !v.is_null()) else {
        return Value::Null;
    };
    let eval = evaluate_continuation(Some(raw), goal_exists, goal_key, goal_status, work_line);
    let mut map = match raw.as_object() {
        Some(m) => m.clone(),
        None => {
            let mut m = Map::new();
            m.insert("raw".into(), raw.clone());
            m
        }
    };
    map.insert("effective".into(), Value::Bool(eval.effective));
    map.insert(
        "effective_reason".into(),
        Value::String(eval.reason.to_string()),
    );
    map.insert(
        "evaluated_work_line".into(),
        work_line
            .map(|w| Value::String(w.to_string()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "goal_status".into(),
        goal_status
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null),
    );
    Value::Object(map)
}

pub fn resume_decision(
    continuation_enabled: bool,
    eval: &ContinuationEval,
    work_line: &str,
    handoff_intent: &str,
    user_message_authorizes_continue: bool,
    user_continue_quote: Option<&str>,
) -> Value {
    if !continuation_enabled {
        let proceed = work_line == "production" && handoff_intent == "continue";
        let basis = if proceed {
            "handoff_intent_production_continue"
        } else {
            "default_ask"
        };
        return json!({
            "proceed": proceed,
            "basis": basis,
            "directive_id": Value::Null,
            "source_quote": Value::Null,
            "user_quote": Value::Null,
        });
    }
    if user_message_authorizes_continue {
        return json!({
            "proceed": true,
            "basis": "user_message",
            "directive_id": Value::Null,
            "source_quote": Value::Null,
            "user_quote": user_continue_quote.map(|s| Value::String(s.to_string())).unwrap_or(Value::Null),
        });
    }
    if eval.effective {
        return json!({
            "proceed": true,
            "basis": "directive",
            "directive_id": eval.directive_id.clone().map(Value::String).unwrap_or(Value::Null),
            "source_quote": eval.source_quote.clone().map(Value::String).unwrap_or(Value::Null),
            "user_quote": Value::Null,
        });
    }
    if work_line == "production" && handoff_intent == "continue" {
        return json!({
            "proceed": true,
            "basis": "handoff_intent_production_continue",
            "directive_id": Value::Null,
            "source_quote": Value::Null,
            "user_quote": Value::Null,
        });
    }
    json!({
        "proceed": false,
        "basis": "default_ask",
        "directive_id": Value::Null,
        "source_quote": Value::Null,
        "user_quote": Value::Null,
    })
}

pub fn validate_action_fields(
    action: &str,
    args: &Value,
    current_cont: Option<&Value>,
) -> std::result::Result<(), String> {
    match action {
        "grant" => validate_grant_fields(args),
        "revoke" => {
            let active = current_cont
                .and_then(Value::as_object)
                .and_then(|m| m.get("status"))
                .and_then(Value::as_str)
                == Some("active");
            if active {
                Ok(())
            } else {
                Err("当前目标无活跃持续指令可撤销".to_string())
            }
        }
        _ => Err("action 必须是 grant 或 revoke".to_string()),
    }
}

pub fn goal_work_line_from_archive(
    project_root: Option<&Path>,
    archive_path: Option<&str>,
) -> Option<String> {
    let (Some(root), Some(ap)) = (project_root, archive_path.filter(|s| !s.is_empty())) else {
        return None;
    };
    read_relay_context(&root.to_string_lossy(), Some(ap))
        .work_line
        .map(|w| w.as_str().to_string())
}
