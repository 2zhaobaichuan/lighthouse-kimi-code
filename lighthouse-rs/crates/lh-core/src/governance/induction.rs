//! `record_task_induction`: structural N1—N6 validation, canonical hash de-duplication, audit
//! file and six-field `induction` state write.

use lh_intent::{
    DedupeMapItem, ExcludedItem, ExplicitConstraintItem, InductionInput, InductionTask,
    InferredItem, MissingItem, VerbatimItem, check_induction,
};
use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::lock::{UpdateOptions, update_state_try};
use crate::paths::Paths;
use crate::state::{Session, load_state};
use crate::tools::support::resolve_target_session;

use super::scope_state::{intent_str, intent_u64, read_induction_obj, write_induction_obj};
use super::{session_project_root, write_audit_file};

fn push_err(errors: &mut Vec<String>, message: String) {
    errors.push(message);
}

fn read_opt_string(
    obj: &Map<String, Value>,
    key: &str,
    field: &str,
    errors: &mut Vec<String>,
) -> String {
    match obj.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => {
            push_err(errors, format!("{field} 必须是字符串"));
            String::new()
        }
    }
}

fn read_required_id(
    obj: &Map<String, Value>,
    field: &str,
    errors: &mut Vec<String>,
) -> Option<String> {
    match obj.get("id") {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => {
            push_err(errors, format!("{field}.id 缺失或非字符串"));
            None
        }
    }
}

fn read_string_list(
    obj: &Map<String, Value>,
    key: &str,
    field: &str,
    errors: &mut Vec<String>,
) -> Vec<String> {
    match obj.get(key) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for (idx, item) in items.iter().enumerate() {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => push_err(errors, format!("{field}[{idx}] 必须是字符串")),
                }
            }
            out
        }
        Some(_) => {
            push_err(errors, format!("{field} 必须是字符串数组"));
            Vec::new()
        }
    }
}

fn parse_input(args: &Value) -> InductionInput {
    let mut input = InductionInput::default();
    let mut errors: Vec<String> = Vec::new();
    let Some(obj) = args.as_object() else {
        input.parse_errors = vec!["入参必须是对象".to_string()];
        return input;
    };

    if let Some(value) = obj.get("verbatim_items")
        && !value.is_null()
    {
        match value.as_array() {
            None => push_err(&mut errors, "verbatim_items 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        push_err(&mut errors, format!("verbatim_items[{idx}] 必须是对象"));
                        continue;
                    };
                    let Some(id) =
                        read_required_id(item_obj, &format!("verbatim_items[{idx}]"), &mut errors)
                    else {
                        continue;
                    };
                    let text = read_opt_string(
                        item_obj,
                        "text",
                        &format!("verbatim_items[{idx}].text"),
                        &mut errors,
                    );
                    let duplicate_of = match item_obj.get("duplicate_of") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        Some(_) => {
                            push_err(
                                &mut errors,
                                format!("verbatim_items[{idx}].duplicate_of 必须是字符串或 null"),
                            );
                            None
                        }
                    };
                    input.verbatim_items.push(VerbatimItem {
                        id,
                        text,
                        duplicate_of,
                    });
                }
            }
        }
    }

    if let Some(value) = obj.get("explicit_constraints")
        && !value.is_null()
    {
        match value.as_array() {
            None => push_err(&mut errors, "explicit_constraints 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        push_err(
                            &mut errors,
                            format!("explicit_constraints[{idx}] 必须是对象"),
                        );
                        continue;
                    };
                    let Some(id) = read_required_id(
                        item_obj,
                        &format!("explicit_constraints[{idx}]"),
                        &mut errors,
                    ) else {
                        continue;
                    };
                    let text = read_opt_string(
                        item_obj,
                        "text",
                        &format!("explicit_constraints[{idx}].text"),
                        &mut errors,
                    );
                    input
                        .explicit_constraints
                        .push(ExplicitConstraintItem { id, text });
                }
            }
        }
    }

    if let Some(value) = obj.get("inferred")
        && !value.is_null()
    {
        match value.as_array() {
            None => push_err(&mut errors, "inferred 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        push_err(&mut errors, format!("inferred[{idx}] 必须是对象"));
                        continue;
                    };
                    let Some(id) =
                        read_required_id(item_obj, &format!("inferred[{idx}]"), &mut errors)
                    else {
                        continue;
                    };
                    let text = read_opt_string(
                        item_obj,
                        "text",
                        &format!("inferred[{idx}].text"),
                        &mut errors,
                    );
                    let basis = read_opt_string(
                        item_obj,
                        "basis",
                        &format!("inferred[{idx}].basis"),
                        &mut errors,
                    );
                    let if_wrong = read_opt_string(
                        item_obj,
                        "if_wrong",
                        &format!("inferred[{idx}].if_wrong"),
                        &mut errors,
                    );
                    input.inferred.push(InferredItem {
                        id,
                        text,
                        basis,
                        if_wrong,
                    });
                }
            }
        }
    }

    if let Some(value) = obj.get("missing")
        && !value.is_null()
    {
        match value.as_array() {
            None => push_err(&mut errors, "missing 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        push_err(&mut errors, format!("missing[{idx}] 必须是对象"));
                        continue;
                    };
                    let Some(id) =
                        read_required_id(item_obj, &format!("missing[{idx}]"), &mut errors)
                    else {
                        continue;
                    };
                    let text = read_opt_string(
                        item_obj,
                        "text",
                        &format!("missing[{idx}].text"),
                        &mut errors,
                    );
                    let why_blocking = match item_obj.get("why_blocking") {
                        None | Some(Value::Null) => false,
                        Some(Value::Bool(b)) => *b,
                        Some(_) => {
                            push_err(
                                &mut errors,
                                format!("missing[{idx}].why_blocking 必须是布尔值"),
                            );
                            false
                        }
                    };
                    let gap_code = match item_obj.get("gap_code") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        Some(_) => {
                            push_err(
                                &mut errors,
                                format!("missing[{idx}].gap_code 必须是字符串或 null"),
                            );
                            None
                        }
                    };
                    input.missing.push(MissingItem {
                        id,
                        text,
                        why_blocking,
                        gap_code,
                    });
                }
            }
        }
    }

    if let Some(value) = obj.get("tasks")
        && !value.is_null()
    {
        match value.as_array() {
            None => push_err(&mut errors, "tasks 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        push_err(&mut errors, format!("tasks[{idx}] 必须是对象"));
                        continue;
                    };
                    let Some(id) =
                        read_required_id(item_obj, &format!("tasks[{idx}]"), &mut errors)
                    else {
                        continue;
                    };
                    let text = read_opt_string(
                        item_obj,
                        "text",
                        &format!("tasks[{idx}].text"),
                        &mut errors,
                    );
                    let acceptance = read_string_list(
                        item_obj,
                        "acceptance",
                        &format!("tasks[{idx}].acceptance"),
                        &mut errors,
                    );
                    let constraints = read_string_list(
                        item_obj,
                        "constraints",
                        &format!("tasks[{idx}].constraints"),
                        &mut errors,
                    );
                    let from = read_string_list(
                        item_obj,
                        "from",
                        &format!("tasks[{idx}].from"),
                        &mut errors,
                    );
                    input.tasks.push(InductionTask {
                        id,
                        text,
                        acceptance,
                        constraints,
                        from,
                    });
                }
            }
        }
    }

    if let Some(value) = obj.get("dedupe_map")
        && !value.is_null()
    {
        match value.as_array() {
            None => push_err(&mut errors, "dedupe_map 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        push_err(&mut errors, format!("dedupe_map[{idx}] 必须是对象"));
                        continue;
                    };
                    let from = read_string_list(
                        item_obj,
                        "from",
                        &format!("dedupe_map[{idx}].from"),
                        &mut errors,
                    );
                    let to = match item_obj.get("to") {
                        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
                        _ => {
                            push_err(&mut errors, format!("dedupe_map[{idx}].to 缺失或非字符串"));
                            continue;
                        }
                    };
                    input.dedupe_map.push(DedupeMapItem { from, to });
                }
            }
        }
    }

    if let Some(value) = obj.get("excluded")
        && !value.is_null()
    {
        match value.as_array() {
            None => push_err(&mut errors, "excluded 必须是数组".to_string()),
            Some(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let Some(item_obj) = item.as_object() else {
                        push_err(&mut errors, format!("excluded[{idx}] 必须是对象"));
                        continue;
                    };
                    let Some(id) =
                        read_required_id(item_obj, &format!("excluded[{idx}]"), &mut errors)
                    else {
                        continue;
                    };
                    let text = read_opt_string(
                        item_obj,
                        "text",
                        &format!("excluded[{idx}].text"),
                        &mut errors,
                    );
                    let reason = read_opt_string(
                        item_obj,
                        "reason",
                        &format!("excluded[{idx}].reason"),
                        &mut errors,
                    );
                    input.excluded.push(ExcludedItem { id, text, reason });
                }
            }
        }
    }

    input.parse_errors = errors;
    input
}

fn induction_structure_value(input: &InductionInput) -> Value {
    let verbatim: Vec<Value> = input
        .verbatim_items
        .iter()
        .map(|v| {
            json!({
                "id": v.id,
                "text": v.text,
                "duplicate_of": v.duplicate_of,
            })
        })
        .collect();
    let constraints: Vec<Value> = input
        .explicit_constraints
        .iter()
        .map(|c| json!({"id": c.id, "text": c.text}))
        .collect();
    let inferred: Vec<Value> = input
        .inferred
        .iter()
        .map(|i| {
            json!({
                "id": i.id,
                "text": i.text,
                "basis": i.basis,
                "if_wrong": i.if_wrong,
            })
        })
        .collect();
    let missing: Vec<Value> = input
        .missing
        .iter()
        .map(|m| {
            json!({
                "id": m.id,
                "text": m.text,
                "why_blocking": m.why_blocking,
                "gap_code": m.gap_code,
            })
        })
        .collect();
    let tasks: Vec<Value> = input
        .tasks
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "text": t.text,
                "acceptance": t.acceptance,
                "constraints": t.constraints,
                "from": t.from,
            })
        })
        .collect();
    let dedupe_map: Vec<Value> = input
        .dedupe_map
        .iter()
        .map(|d| json!({"from": d.from, "to": d.to}))
        .collect();
    let excluded: Vec<Value> = input
        .excluded
        .iter()
        .map(|e| json!({"id": e.id, "text": e.text, "reason": e.reason}))
        .collect();
    json!({
        "verbatim_items": verbatim,
        "explicit_constraints": constraints,
        "inferred": inferred,
        "missing": missing,
        "tasks": tasks,
        "dedupe_map": dedupe_map,
        "excluded": excluded,
    })
}

fn induction_audit_doc(
    session_id: &str,
    at: i64,
    args: &Value,
    outcome: &lh_intent::InductionOutcome,
    hash: &str,
) -> Value {
    json!({
        "tool": "record_task_induction",
        "session_id": session_id,
        "at": at,
        "input": args,
        "result": {
            "ok": outcome.ok,
            "verified": {
                "verbatim": outcome.verified_verbatim,
                "constraints": outcome.verified_constraints,
                "tasks": outcome.verified_tasks,
            },
            "errors": outcome.errors,
            "warnings": outcome.warnings,
        },
        "errors": outcome.errors,
        "warnings": outcome.warnings,
        "induction_hash": hash,
    })
}

fn induction_response(ok: bool, outcome: &lh_intent::InductionOutcome, errors: &[String]) -> Value {
    json!({
        "ok": ok,
        "verified": {
            "verbatim": outcome.verified_verbatim,
            "constraints": outcome.verified_constraints,
            "tasks": outcome.verified_tasks,
        },
        "errors": errors,
        "warnings": outcome.warnings,
    })
}

fn existing_induction(sess: &Session) -> (Option<String>, Option<String>) {
    let obj = read_induction_obj(sess);
    let hash = intent_str(obj.as_ref(), "induction_hash").map(str::to_string);
    let last_audit = intent_str(obj.as_ref(), "last_audit_file").map(str::to_string);
    (hash, last_audit)
}

/// MCP entry: `record_task_induction`.
pub fn tool_record_task_induction(paths: &Paths, args: &Value) -> Result<Value> {
    if let Some(req_v) = args.get("requirement_updates")
        && !req_v.is_null()
    {
        if req_v.as_array().is_some_and(|a| !a.is_empty()) {
            return super::boss_reqs::tool_record_requirement_updates(paths, args);
        }
        if !req_v.is_array() {
            return Ok(serde_json::json!({
                "ok": false,
                "status": "rejected",
                "rejected_reason": "requirement_updates 必须是非空数组或省略",
                "audit_file": Value::Null,
            }));
        }
    }
    let state = load_state(paths)?;
    let (session_id, sess) = resolve_target_session(&state, args.get("session_id"))?;
    let input = parse_input(args);
    let outcome = check_induction(&input);
    let structure = induction_structure_value(&input);
    let full_hash = crate::state_v4::canonical_json_sha256(&structure);
    let hash: String = full_hash.chars().take(16).collect();
    let now = crate::time_util::now_ms();
    let project_root = session_project_root(paths, &session_id, &sess);
    let (existing_hash, existing_last_audit) = existing_induction(&sess);

    let opts = UpdateOptions {
        timeout_ms: None,
        required: true,
    };

    if !outcome.ok {
        let doc = induction_audit_doc(&session_id, now, args, &outcome, &hash);
        let audit_result = match &project_root {
            Some(root) => write_audit_file(root, &session_id, now, &doc),
            None => Err("审计写入失败：无法确定项目根（会话缺少 cwd）".to_string()),
        };
        let mut errors = outcome.errors.clone();
        if let Err(audit_err) = audit_result {
            errors.push(audit_err);
        }
        update_state_try(paths, &opts, |state| -> Result<()> {
            if let Some(sess_mut) = state.sessions.get_mut(&session_id) {
                sess_mut
                    .extra
                    .insert("induction_failed".to_string(), Value::Bool(true));
            }
            Ok(())
        })?;
        return Ok(induction_response(false, &outcome, &errors));
    }

    let reused = existing_hash.as_deref() == Some(hash.as_str());
    let audit_path = if reused
        && existing_last_audit
            .as_deref()
            .map(|rel| {
                project_root
                    .as_ref()
                    .map(|root| root.join(rel).is_file())
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    {
        existing_last_audit.unwrap_or_default()
    } else {
        let doc = induction_audit_doc(&session_id, now, args, &outcome, &hash);
        let result = match &project_root {
            Some(root) => write_audit_file(root, &session_id, now, &doc),
            None => Err("审计写入失败：无法确定项目根（会话缺少 cwd）".to_string()),
        };
        match result {
            Ok(path) => path,
            Err(audit_err) => {
                let errors = vec![audit_err];
                return Ok(induction_response(false, &outcome, &errors));
            }
        }
    };

    let task_count = input.tasks.len() as i64;
    let audit_path_for_state = audit_path.clone();
    let hash_for_state = hash.clone();
    update_state_try(paths, &opts, |state| -> Result<()> {
        let Some(sess_mut) = state.sessions.get_mut(&session_id) else {
            return Err(Error::new("induction-session-missing"));
        };
        let existing_obj = read_induction_obj(sess_mut);
        let old_count = intent_u64(existing_obj.as_ref(), "count");
        let prompted = existing_obj
            .as_ref()
            .and_then(|o| o.get("prompted"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut obj = Map::new();
        obj.insert("prompted".into(), Value::Bool(prompted));
        obj.insert(
            "last_audit_file".into(),
            Value::String(audit_path_for_state.clone()),
        );
        obj.insert(
            "induction_hash".into(),
            Value::String(hash_for_state.clone()),
        );
        obj.insert("count".into(), Value::from(old_count + 1));
        obj.insert("task_count".into(), Value::from(task_count));
        obj.insert("updated_at".into(), Value::from(now));
        write_induction_obj(sess_mut, &obj);
        sess_mut.extra.remove("induction_failed");
        Ok(())
    })?;

    Ok(induction_response(true, &outcome, &[]))
}
