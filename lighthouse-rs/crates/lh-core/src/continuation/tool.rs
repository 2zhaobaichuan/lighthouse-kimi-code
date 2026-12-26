//! `record_continuation_directive` tool implementation (09 §6.7.4).

use std::cell::RefCell;

use serde_json::{Map, Value, json};

use super::{
    CONTINUATION_TOOL_NAME, evaluate_continuation, goal_work_line_from_archive, valid_source_quote,
    validate_action_fields,
};
use crate::caller::{CallerMatcher, assert_main_caller_allow_subagents};
use crate::error::{Error, Result};
use crate::goal::goal_for_session;
use crate::governance::{read_config_readonly, session_project_root, write_audit_file};
use crate::js::js_trim;
use crate::lock::{UpdateOptions, update_state_try};
use crate::paths::Paths;
use crate::state::{State, load_state};
use crate::state_v4::sha256_hex;
use crate::time_util::{iso8601_utc_ms, now_ms};
use crate::tools::defer::normalize_defer_minutes;

pub const RULE2_REJECTED_REASON: &str =
    "跨目标持续指令写入被拒绝：goal_id 与当前会话绑定目标不一致";

struct CommittedCont {
    continuation: Value,
    audit_file: String,
    effective: bool,
}

fn rejected(reason: &str, directive_id: Option<String>) -> Value {
    json!({
        "ok": false,
        "status": "rejected",
        "directive_id": directive_id.map(Value::String).unwrap_or(Value::Null),
        "effective": false,
        "rejected_reason": reason,
        "audit_file": Value::Null,
    })
}

fn bound_goal_of(state: &State, session_id: &str) -> Option<String> {
    state
        .sessions
        .get(session_id)
        .and_then(|s| s.goal_id())
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn current_cont_of<'a>(state: &'a State, goal_id: &str) -> Option<&'a Value> {
    state.goals.get(goal_id).and_then(|g| g.get("continuation"))
}

fn recheck_in_lock(
    state: &State,
    session_id: &str,
    goal_id: &str,
    action: &str,
    source_quote: &str,
    args: &Value,
) -> std::result::Result<(), String> {
    if !state.goals.contains_key(goal_id)
        || bound_goal_of(state, session_id).as_deref() != Some(goal_id)
    {
        return Err(RULE2_REJECTED_REASON.to_string());
    }
    if !matches!(action, "grant" | "revoke") {
        return Err("action 必须是 grant 或 revoke".to_string());
    }
    if !valid_source_quote(args.get("source_quote")) || source_quote.is_empty() {
        return Err("source_quote 必填、非空白且 ≤500 字".to_string());
    }
    validate_action_fields(action, args, current_cont_of(state, goal_id))
}

struct CommittedParallel {
    audit_file: String,
    until_ms: f64,
}

/// Boss-specific subagent-parallel authorization (`allow_subagent_parallel: true`): writes session
/// `subagent_parallel_until` rather than a general continuation directive; never touches
/// `goals[gid].continuation` and never makes general task directives exempt the wait guard.
fn tool_subagent_parallel_directive(
    paths: &Paths,
    mut state: State,
    args: &Value,
    session_id: String,
    goal_id: String,
    action: String,
    source_quote: String,
) -> Result<Value> {
    let sess_ref = state.sessions.get(&session_id).cloned();
    let project_root = sess_ref
        .as_ref()
        .and_then(|sess| session_project_root(paths, &session_id, sess));
    let Some(root) = project_root else {
        return Ok(rejected(
            "审计写入失败：无法确定项目根（会话缺少 cwd）",
            None,
        ));
    };
    let minutes = normalize_defer_minutes(args.get("minutes"));
    let matcher = CallerMatcher::Continuation {
        session_id: session_id.clone(),
        goal_id: goal_id.clone(),
        action: action.clone(),
        source_quote: source_quote.clone(),
        mode: args.get("mode").cloned(),
        scope: args.get("scope").cloned(),
        stop_conditions: args.get("stop_conditions").cloned(),
        allow_subagent_parallel: true,
    };
    let caller = match assert_main_caller_allow_subagents(
        paths,
        &mut state,
        &session_id,
        "登记/撤销子代理并行授权",
        &matcher,
    ) {
        Ok(hit) => hit,
        Err(err) => return Ok(rejected(err.message(), None)),
    };

    let captured_reason: RefCell<Option<String>> = RefCell::new(None);
    let committed: RefCell<Option<CommittedParallel>> = RefCell::new(None);
    let opts = UpdateOptions {
        timeout_ms: None,
        required: true,
    };
    let view = crate::caller::provenance_view_for(paths, &session_id, &matcher, now_ms());
    let update_result = update_state_try(paths, &opts, |s: &mut State| -> Result<()> {
        if !s.goals.contains_key(&goal_id)
            || bound_goal_of(s, &session_id).as_deref() != Some(goal_id.as_str())
        {
            *captured_reason.borrow_mut() = Some(RULE2_REJECTED_REASON.to_string());
            return Err(Error::new("subagent-parallel-rejected"));
        }
        if action == "grant" {
            let low = source_quote.to_lowercase();
            if !source_quote.contains("子代理") && !low.contains("subagent") {
                *captured_reason.borrow_mut() = Some(
                        "专项并行授权 source_quote 必须包含「子代理」或 subagent（老板明确批准子代理并行的原话）"
                            .to_string(),
                    );
                return Err(Error::new("subagent-parallel-rejected"));
            }
        }
        if let Err(reason) =
            crate::quote_verify::verify_verbatim_quote(paths, s, &session_id, &source_quote)
        {
            *captured_reason.borrow_mut() = Some(format!(
                "专项并行授权原话核验未通过（须为同一真实用户消息连续子串）：{reason}"
            ));
            return Err(Error::new("subagent-parallel-rejected"));
        }

        let now = now_ms();
        let is_grant = action == "grant";
        let until_ms = if is_grant {
            now as f64 + minutes * 60_000.0
        } else {
            0.0
        };
        let Some(sess) = s.sessions.get_mut(&session_id) else {
            *captured_reason.borrow_mut() = Some(format!("会话 {session_id} 在写入过程中被裁剪"));
            return Err(Error::new("subagent-parallel-session-missing"));
        };
        sess.set_extra(
            "subagent_parallel_until",
            crate::measure::js_num_value(until_ms),
        );
        sess.set_extra(
            "subagent_parallel_quote",
            if is_grant {
                Value::String(source_quote.clone())
            } else {
                Value::Null
            },
        );

        let audit_doc = json!({
            "kind": CONTINUATION_TOOL_NAME,
            "at": now,
            "session_id": session_id.as_str(),
            "goal_id": goal_id.as_str(),
            "action": action.as_str(),
            "allow_subagent_parallel": true,
            "caller_agent": caller.agent_id.as_str(),
            "args": args.clone(),
            "source_quote": source_quote.as_str(),
            "subagent_parallel_until": until_ms,
            "rejected": false,
        });
        let audit_file = match write_audit_file(&root, &session_id, now, &audit_doc) {
            Ok(p) => p,
            Err(msg) => {
                *captured_reason.borrow_mut() = Some(msg);
                return Err(Error::new("subagent-parallel-audit-failed"));
            }
        };
        if let Err(e) = crate::caller::commit_caller_proof_in_lock(
            paths,
            s,
            &session_id,
            &caller.call_id,
            &matcher,
            &view,
            now,
        ) {
            *captured_reason.borrow_mut() = Some(e.message().to_string());
            return Err(Error::new("subagent-parallel-caller-consumed"));
        }
        *committed.borrow_mut() = Some(CommittedParallel {
            audit_file,
            until_ms,
        });
        Ok(())
    });

    match update_result {
        Ok(Some(())) => {
            let done = committed.borrow_mut().take();
            match done {
                Some(done) => {
                    let is_grant = action == "grant";
                    Ok(json!({
                        "ok": true,
                        "status": if is_grant { "subagent_parallel_active" } else { "subagent_parallel_revoked" },
                        "directive_id": Value::Null,
                        "effective": is_grant,
                        "rejected_reason": Value::Null,
                        "audit_file": done.audit_file,
                        "subagent_parallel_until": if is_grant {
                            Value::String(iso8601_utc_ms(done.until_ms as i64))
                        } else {
                            Value::Null
                        },
                        "minutes": if is_grant { crate::measure::js_num_value(minutes) } else { json!(0) },
                    }))
                }
                None => Err(Error::new("专项并行授权提交结果缺失")),
            }
        }
        Ok(None) => Err(Error::new("状态更新失败：未获得状态锁")),
        Err(err) => {
            if let Some(reason) = captured_reason.borrow_mut().take() {
                Ok(rejected(&reason, None))
            } else {
                Err(err)
            }
        }
    }
}

pub fn tool_record_continuation_directive(paths: &Paths, args: &Value) -> Result<Value> {
    if !read_config_readonly(paths).continuation_enabled {
        return Err(Error::new(format!("未知工具：{CONTINUATION_TOOL_NAME}")));
    }

    let Some(session_id_raw) = args.get("session_id").and_then(Value::as_str) else {
        return Err(Error::new("session_id 必传且必须是非空字符串"));
    };
    if js_trim(session_id_raw).is_empty() {
        return Err(Error::new("session_id 必传且必须是非空字符串"));
    }
    let session_id = session_id_raw.to_string();
    let mut state = load_state(paths)?;
    let Some(sess) = state.sessions.get(&session_id).cloned() else {
        return Err(Error::new(format!(
            "会话 {session_id} 不在助手状态里（可能已被裁剪或 id 有误）。请使用本窗口提醒里的 session_id；助手不会再用 current 兜底，以免操作别的窗口。"
        )));
    };

    let arg_goal_id = args
        .get("goal_id")
        .and_then(Value::as_str)
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let bound_goal_id = bound_goal_of(&state, &session_id);
    let Some(gid) = arg_goal_id.as_deref() else {
        return Ok(rejected(RULE2_REJECTED_REASON, None));
    };
    if !state.goals.contains_key(gid) || bound_goal_id.as_deref() != Some(gid) {
        return Ok(rejected(RULE2_REJECTED_REASON, None));
    }
    let goal_id = gid.to_string();

    let Some(action_str) = args.get("action").and_then(Value::as_str) else {
        return Ok(rejected("action 必须是 grant 或 revoke", None));
    };
    if !matches!(action_str, "grant" | "revoke") {
        return Ok(rejected("action 必须是 grant 或 revoke", None));
    }
    let action = action_str.to_string();

    if !valid_source_quote(args.get("source_quote")) {
        return Ok(rejected("source_quote 必填、非空白且 ≤500 字", None));
    }
    let source_quote = args
        .get("source_quote")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    if args.get("allow_subagent_parallel") == Some(&Value::Bool(true)) {
        return tool_subagent_parallel_directive(
            paths,
            state,
            args,
            session_id,
            goal_id,
            action,
            source_quote,
        );
    }

    let project_root = session_project_root(paths, &session_id, &sess);
    let matcher = CallerMatcher::Continuation {
        session_id: session_id.clone(),
        goal_id: goal_id.clone(),
        action: action.clone(),
        source_quote: source_quote.clone(),
        mode: args.get("mode").cloned(),
        scope: args.get("scope").cloned(),
        stop_conditions: args.get("stop_conditions").cloned(),
        allow_subagent_parallel: false,
    };
    let caller = match assert_main_caller_allow_subagents(
        paths,
        &mut state,
        &session_id,
        "登记/撤销持续指令",
        &matcher,
    ) {
        Ok(hit) => hit,
        Err(err) => return Ok(rejected(err.message(), None)),
    };

    if let Err(reason) = validate_action_fields(&action, args, current_cont_of(&state, &goal_id)) {
        return Ok(rejected(&reason, None));
    }
    if let Err(reason) =
        crate::quote_verify::verify_authorization_quote(paths, &state, &session_id, &source_quote)
    {
        return Ok(rejected(&reason, None));
    }

    let archive_path = state
        .goals
        .get(&goal_id)
        .and_then(|g| g.get("archive_path"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            goal_for_session(&state, &session_id)
                .get("archive_path")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let goal_work_line =
        goal_work_line_from_archive(project_root.as_deref(), archive_path.as_deref());
    let now = now_ms();
    let view = crate::caller::provenance_view_for(paths, &session_id, &matcher, now);
    let caller_agent = caller.agent_id.clone();

    let captured_reason: RefCell<Option<String>> = RefCell::new(None);
    let committed: RefCell<Option<CommittedCont>> = RefCell::new(None);

    let update_result = update_state_try(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s: &mut State| -> Result<()> {
            if !s.sessions.contains_key(&session_id) {
                *captured_reason.borrow_mut() = Some(format!("会话 {session_id} 不在助手状态里"));
                return Err(Error::new("continuation-session-missing"));
            }
            if let Err(reason) =
                recheck_in_lock(s, &session_id, &goal_id, &action, &source_quote, args)
            {
                *captured_reason.borrow_mut() = Some(reason);
                return Err(Error::new("continuation-rejected"));
            }

            let prev_cont = current_cont_of(s, &goal_id).cloned();
            let previous_directive_id = prev_cont
                .as_ref()
                .and_then(|c| c.get("directive_id"))
                .cloned()
                .unwrap_or(Value::Null);

            let cont_json: Value = if action == "grant" {
                let hex = sha256_hex(format!("{goal_id}{now}{source_quote}").as_bytes());
                json!({
                    "directive_id": &hex[..16],
                    "goal_id": goal_id.as_str(),
                    "status": "active",
                    "mode": "until_done",
                    "scope": args.get("scope").cloned().unwrap_or(Value::Array(Vec::new())),
                    "stop_conditions": args.get("stop_conditions").cloned().unwrap_or(Value::Array(Vec::new())),
                    "source_quote": source_quote.as_str(),
                    "source_session_id": session_id.as_str(),
                    "issued_at": now,
                })
            } else {
                let mut obj: Map<String, Value> = prev_cont
                    .as_ref()
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                obj.insert("status".into(), Value::String("revoked".to_string()));
                Value::Object(obj)
            };

            let audit_doc = json!({
                "kind": CONTINUATION_TOOL_NAME,
                "at": now,
                "session_id": session_id.as_str(),
                "goal_id": goal_id.as_str(),
                "action": action.as_str(),
                "caller_agent": caller_agent.as_str(),
                "args": args.clone(),
                "source_quote": source_quote.as_str(),
                "continuation": cont_json.clone(),
                "previous_directive_id": previous_directive_id,
                "rejected": false,
            });

            let Some(root) = project_root.clone() else {
                *captured_reason.borrow_mut() =
                    Some("审计写入失败：无法确定项目根（会话缺少 cwd）".to_string());
                return Err(Error::new("continuation-audit-failed"));
            };
            let audit_file = match write_audit_file(&root, &session_id, now, &audit_doc) {
                Ok(p) => p,
                Err(msg) => {
                    *captured_reason.borrow_mut() = Some(msg);
                    return Err(Error::new("continuation-audit-failed"));
                }
            };

            let goal_status: Option<String> = s
                .goals
                .get(&goal_id)
                .and_then(|g| g.get("status"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let eval = evaluate_continuation(
                Some(&cont_json),
                true,
                &goal_id,
                goal_status.as_deref(),
                goal_work_line.as_deref(),
            );

            if let Some(goal) = s.goals.get_mut(&goal_id) {
                goal.fields
                    .insert("continuation".to_string(), cont_json.clone());
            }

            if let Err(e) = crate::caller::commit_caller_proof_in_lock(
                paths,
                s,
                &session_id,
                &caller.call_id,
                &matcher,
                &view,
                now,
            ) {
                *captured_reason.borrow_mut() = Some(e.message().to_string());
                return Err(Error::new("continuation-caller-consumed"));
            }

            *committed.borrow_mut() = Some(CommittedCont {
                continuation: cont_json,
                audit_file,
                effective: eval.effective,
            });
            Ok(())
        },
    );

    match update_result {
        Ok(Some(())) => {
            let done_opt = committed.borrow_mut().take();
            if let Some(done) = done_opt {
                Ok(json!({
                    "ok": true,
                    "status": done.continuation.get("status").cloned().unwrap_or(Value::Null),
                    "directive_id": done.continuation.get("directive_id").cloned().unwrap_or(Value::Null),
                    "effective": done.effective,
                    "rejected_reason": Value::Null,
                    "audit_file": done.audit_file,
                }))
            } else {
                Err(Error::new("持续指令提交结果缺失"))
            }
        }
        Ok(None) => Err(Error::new("状态更新失败：未获得状态锁")),
        Err(err) => {
            if let Some(reason) = captured_reason.borrow_mut().take() {
                Ok(rejected(&reason, None))
            } else {
                Err(err)
            }
        }
    }
}
