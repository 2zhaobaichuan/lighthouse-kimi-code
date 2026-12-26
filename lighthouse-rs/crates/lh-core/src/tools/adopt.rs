//! `adopt_handoff` (mcp-server.mjs:580-701).

use std::path::Path;

use serde_json::{Map, Value};

use crate::caller::{CallerMatcher, assert_main_caller};
use crate::error::{Error, Result};
use crate::goal::{UpsertGoalOptions, goal_for_session, upsert_goal};
use crate::js::{js_string, js_trim, js_truthy};
use crate::lock::{UpdateOptions, update_state_try};
use crate::log::log;
use crate::paths::{Paths, default_goal_id, find_project_root};
use crate::relay_record::UpdateRelayRecord;
use crate::state::{Goal, Handoff, SessionStatus, load_state};
use crate::state_v4::{HeadResolution, capsule_status_view, goal_head, handoff_legacy_unverified};
use crate::time_util::now_ms;

use super::support::{
    get_prop, prop_trimmed, require_project_dir, resolve_target_session, same_path, session_cwd_of,
    template_string, truthy_number_or_zero, update_relay_record_safely,
};

const SAFE_STATUSES: [&str; 3] = ["failed", "launched", "delivered"];

/// `checkFailureSafety(record)` (mcp-server.mjs:595-601).
fn check_failure_safety(record: &Handoff, handoff_id: &str) -> Result<()> {
    if record.get("status").and_then(Value::as_str) != Some("failed") {
        return Ok(());
    }
    let error_text = match record.get("error").filter(|v| js_truthy(v)) {
        Some(v) => js_string(v),
        None => String::new(),
    };
    let legacy_preflight_failure = legacy_preflight_failure(&error_text);
    if record.get("launch_outcome").and_then(Value::as_str) != Some("not_created")
        && !legacy_preflight_failure
    {
        return Err(Error::new(format!(
            "交接 {handoff_id} 的自动创建结果不明或已有部分会话，禁止人工绑定覆盖；请先核实原目标会话。"
        )));
    }
    Ok(())
}

/// Regex `/agent_config\.model.*为空|未配置模型/` over the plugin-produced `error` field.
fn legacy_preflight_failure(error: &str) -> bool {
    if error.contains("未配置模型") {
        return true;
    }
    let mut rest = error;
    while let Some(idx) = rest.find("agent_config.model") {
        let after = &rest[idx + "agent_config.model".len()..];
        let line_end = after
            .find(['\n', '\r', '\u{2028}', '\u{2029}'])
            .unwrap_or(after.len());
        if after[..line_end].contains("为空") {
            return true;
        }
        rest = after;
    }
    false
}

fn safe_status(record: &Handoff) -> bool {
    matches!(
        record.get("status").and_then(Value::as_str),
        Some(s) if SAFE_STATUSES.contains(&s)
    )
}

fn record_root_string(record: &Handoff) -> String {
    record
        .get("project_root")
        .filter(|v| js_truthy(v))
        .or_else(|| record.get("cwd").filter(|v| js_truthy(v)))
        .map(js_string)
        .unwrap_or_else(|| "undefined".to_string())
}

fn record_to_is_target(record: &Handoff, target_id: &str) -> bool {
    record.get("to").and_then(Value::as_str) == Some(target_id)
}

/// `toolAdoptHandoff(args)` (mcp-server.mjs:580-701).
pub fn tool_adopt_handoff(paths: &Paths, args: &Value) -> Result<Value> {
    let mut state = load_state(paths)?;
    let (target_id, target) = resolve_target_session(&state, get_prop(args, "session_id"))?;
    let handoff_id = prop_trimmed(args, "handoff_id");
    if handoff_id.is_empty() {
        return Err(Error::new(
            "人工接力绑定必须传 handoff_id；不要凭目标名或时间猜交接身份。",
        ));
    }
    let rec = state
        .handoffs
        .iter()
        .find(|h| h.get("id").and_then(Value::as_str) == Some(handoff_id.as_str()))
        .cloned();
    let Some(rec) = rec else {
        return Err(Error::new(format!(
            "交接 {handoff_id} 不在助手状态里；静态签名或手写文件不能代替真实交接记录。"
        )));
    };
    let requested_goal = prop_trimmed(args, "goal_id");
    if !requested_goal.is_empty()
        && rec.get("goal_id").and_then(Value::as_str) != Some(requested_goal.as_str())
    {
        let rec_goal = match rec.get("goal_id").filter(|v| js_truthy(v)) {
            Some(v) => js_string(v),
            None => "未分配".to_string(),
        };
        return Err(Error::new(format!(
            "交接 {handoff_id} 属于目标 {rec_goal}，与传入 goal_id={requested_goal} 不符。"
        )));
    }
    if !rec.get("goal_id").is_some_and(js_truthy) {
        return Err(Error::new(format!(
            "交接 {handoff_id} 没有目标身份，不能用于人工接力绑定。"
        )));
    }
    if let Some(to) = rec.get("to").filter(|v| js_truthy(v))
        && to.as_str() != Some(target_id.as_str())
    {
        return Err(Error::new(format!(
            "交接 {handoff_id} 已由会话 {} 接收，不能再绑定到 {target_id}。",
            js_string(to)
        )));
    }
    check_failure_safety(&rec, &handoff_id)?;
    if !safe_status(&rec) && !record_to_is_target(&rec, &target_id) {
        return Err(Error::new(format!(
            "交接 {handoff_id} 当前状态为 {}，尚未达到可人工接手的安全点。",
            template_string(rec.get("status"))
        )));
    }

    let cwd = session_cwd_of(paths, &target_id, &target);
    require_project_dir(cwd.as_deref())?;
    let cwd = cwd.unwrap_or_default();
    let project_root = find_project_root(&cwd)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| cwd.clone());
    let rec_root = record_root_string(&rec);
    if !same_path(&rec_root, &project_root) {
        return Err(Error::new(format!(
            "交接 {handoff_id} 属于 {rec_root}，当前会话项目是 {project_root}；拒绝跨项目绑定。"
        )));
    }
    let matcher = CallerMatcher::Adopt {
        session_id: target_id.clone(),
        handoff_id: handoff_id.clone(),
    };
    let caller = assert_main_caller(paths, &mut state, &target_id, "人工接力目标绑定", &matcher)?;

    let rec_previous_to = rec.get("to").filter(|v| js_truthy(v)).cloned();
    let view = crate::caller::provenance_view_for(paths, &target_id, &matcher, now_ms());

    let adopted_opt = update_state_try(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| -> Result<Goal> {
            let latest_idx = s
                .handoffs
                .iter()
                .position(|h| h.get("id").and_then(Value::as_str) == Some(handoff_id.as_str()));
            let Some(latest_idx) = latest_idx else {
                return Err(Error::new(format!(
                    "交接 {handoff_id} 或目标会话在绑定过程中被裁剪"
                )));
            };
            if !s.sessions.contains_key(&target_id) {
                return Err(Error::new(format!(
                    "交接 {handoff_id} 或目标会话在绑定过程中被裁剪"
                )));
            }
            // R07/R13: adopt only accepts the unique current head; superseded generations and
            // multi-branch legacy chains are rejected fail-closed.
            {
                let record = &s.handoffs[latest_idx];
                if let Some(sup) = record.get("superseded_by").filter(|v| js_truthy(v)) {
                    return Err(Error::new(format!(
                        "交接 {handoff_id} 已取代（superseded_by={}），不是当前 head，拒绝人工绑定旧代次。",
                        js_string(sup)
                    )));
                }
                let head_goal = record
                    .get("goal_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                match goal_head(s, &head_goal) {
                    HeadResolution::Unique(head_id) if head_id != handoff_id => {
                        return Err(Error::new(format!(
                            "交接 {handoff_id} 不是当前 head（当前 head：{head_id}，旧代次已取代）；拒绝人工绑定。"
                        )));
                    }
                    HeadResolution::Ambiguous(ids) => {
                        return Err(Error::new(format!(
                            "目标 {head_goal} 的当前 head 存在多分支（{}），没有唯一 head，拒绝人工绑定。",
                            ids.join("、")
                        )));
                    }
                    _ => {}
                }
            }
            let latest_goal_value = s.handoffs[latest_idx].get("goal_id").cloned();
            if !latest_goal_value.as_ref().is_some_and(js_truthy)
                || (!requested_goal.is_empty()
                    && latest_goal_value.as_ref().and_then(Value::as_str)
                        != Some(requested_goal.as_str()))
            {
                return Err(Error::new(format!(
                    "交接 {handoff_id} 的目标身份已变化，拒绝绑定。"
                )));
            }
            if let Some(to) = s.handoffs[latest_idx].get("to").filter(|v| js_truthy(v))
                && to.as_str() != Some(target_id.as_str())
            {
                return Err(Error::new(format!(
                    "交接 {handoff_id} 已由 {} 接收",
                    js_string(to)
                )));
            }
            check_failure_safety(&s.handoffs[latest_idx], &handoff_id)?;
            if !safe_status(&s.handoffs[latest_idx])
                && !record_to_is_target(&s.handoffs[latest_idx], &target_id)
            {
                return Err(Error::new(format!(
                    "交接 {handoff_id} 当前状态为 {}，不能人工接手。",
                    template_string(s.handoffs[latest_idx].get("status"))
                )));
            }
            let latest_root = record_root_string(&s.handoffs[latest_idx]);
            if !same_path(&latest_root, &project_root) {
                return Err(Error::new(format!(
                    "交接 {handoff_id} 的项目根已变化，拒绝绑定。"
                )));
            }
            let other_adoption = s
                .handoffs
                .iter()
                .find(|h| {
                    h.get("id").and_then(Value::as_str) != Some(handoff_id.as_str())
                        && h.get("to").and_then(Value::as_str) == Some(target_id.as_str())
                })
                .map(|h| template_string(h.get("id")));
            if let Some(other_id) = other_adoption {
                return Err(Error::new(format!(
                    "当前会话已接收另一交接 {other_id}，拒绝并发改绑。"
                )));
            }
            if let Some(bound) = s
                .sessions
                .get(&target_id)
                .and_then(|sess| sess.get_extra("handoff_id"))
                .filter(|v| js_truthy(v))
                && bound.as_str() != Some(handoff_id.as_str())
            {
                return Err(Error::new(format!(
                    "当前会话已绑定另一交接 {}，拒绝覆盖。",
                    js_string(bound)
                )));
            }
            let current_goal = goal_for_session(s, &target_id);
            let current_goal_id = current_goal
                .get("id")
                .filter(|v| js_truthy(v))
                .map(js_string)
                .unwrap_or_default();
            let latest_goal_id_str = latest_goal_value
                .as_ref()
                .and_then(Value::as_str)
                .map(str::to_string);
            let default_gid = default_goal_id(&target_id);
            if current_goal_id != default_gid
                && Some(current_goal_id.as_str()) != latest_goal_id_str.as_deref()
            {
                return Err(Error::new(format!(
                    "当前会话已绑定另一目标 {current_goal_id}，不能用手工交接覆盖。"
                )));
            }
            if Some(current_goal_id.as_str()) != latest_goal_id_str.as_deref()
                && let Some(archive_val) = current_goal.get("archive_path").filter(|v| js_truthy(v))
            {
                let path_str = js_string(archive_val);
                match std::fs::read(Path::new(&path_str)) {
                    Ok(bytes) => {
                        let existing = String::from_utf8_lossy(&bytes);
                        if !js_trim(&existing).is_empty() {
                            return Err(Error::new(format!(
                                "当前默认目标已有实质档案 {path_str}，拒绝自动覆盖；请先由用户裁决保留或合并。"
                            )));
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        return Err(Error::new(format!(
                            "当前默认目标档案存在但无法读取：{path_str}（{err}）；拒绝将其当作不存在。"
                        )));
                    }
                }
            }
            let latest_from = s.handoffs[latest_idx].get("from").cloned();
            let latest_at = truthy_number_or_zero(s.handoffs[latest_idx].get("at"));
            let newer = s
                .handoffs
                .iter()
                .find(|h| {
                    h.get("from") == latest_from.as_ref()
                        && h.get("id").and_then(Value::as_str) != Some(handoff_id.as_str())
                        && truthy_number_or_zero(h.get("at")) > latest_at
                })
                .map(|h| template_string(h.get("id")));
            if let Some(newer_id) = newer {
                return Err(Error::new(format!(
                    "来源会话已有更新的交接 {newer_id}，请使用最新正式交接ID。"
                )));
            }
            if let Some(from) = latest_from.as_ref().and_then(Value::as_str)
                && let Some(source) = s.sessions.get(from)
                && source.status == SessionStatus::Active
                && let Some(source_goal) = source.get_extra("goal_id").filter(|v| js_truthy(v))
            {
                let source_goal_str = js_string(source_goal);
                if source_goal.as_str() != latest_goal_id_str.as_deref()
                    && source_goal_str != default_goal_id(from)
                {
                    return Err(Error::new(format!(
                        "来源会话已转入另一目标 {source_goal_str}，本次旧交接不得收拢它。"
                    )));
                }
            }

            let latest_goal_id = latest_goal_value
                .as_ref()
                .map(js_string)
                .unwrap_or_default();
            let latest_title = s.handoffs[latest_idx]
                .get("goal_title")
                .filter(|v| js_truthy(v))
                .map(js_string);
            let latest_objective = s.handoffs[latest_idx]
                .get("goal_objective")
                .filter(|v| js_truthy(v))
                .map(js_string);
            let latest_archive = s.handoffs[latest_idx]
                .get("goal_archive")
                .filter(|v| js_truthy(v))
                .map(js_string);
            let adopted = upsert_goal(
                s,
                UpsertGoalOptions {
                    id: &latest_goal_id,
                    project_root: &project_root,
                    session_id: Some(&target_id),
                    title: latest_title.as_deref(),
                    objective: latest_objective.as_deref(),
                    archive_path: latest_archive.as_deref(),
                    allow_nested_root_migration: false,
                    now_ms: now_ms(),
                },
            )?;
            let from_status = s.handoffs[latest_idx].get("status").cloned();
            s.handoffs[latest_idx]
                .fields
                .insert("to".into(), Value::String(target_id.clone()));
            let mut manual = Map::new();
            manual.insert("at".into(), Value::from(now_ms()));
            if let Some(status) = from_status {
                manual.insert("from_status".into(), status);
            }
            manual.insert(
                "previous_to".into(),
                match &rec_previous_to {
                    Some(v) if js_truthy(v) => v.clone(),
                    _ => Value::Null,
                },
            );
            s.handoffs[latest_idx]
                .fields
                .insert("manual_adoption".into(), Value::Object(manual));
            if let Some(target) = s.sessions.get_mut(&target_id) {
                target.set_extra("handoff_id", Value::String(handoff_id.clone()));
                target.set_extra("activation_status", Value::String("prompt_seen".into()));
            }
            if let Some(from) = latest_from.as_ref().and_then(Value::as_str) {
                if let Some(source) = s.sessions.get_mut(from)
                    && source.status == SessionStatus::Active
                {
                    source.status = SessionStatus::HandedOff;
                    source.set_extra("handoff_owner", Value::String(handoff_id.clone()));
                }
                if s.current.as_deref() == Some(from) {
                    s.current = Some(target_id.clone());
                }
            }
            crate::caller::commit_caller_proof_in_lock(
                paths,
                s,
                &target_id,
                &caller.call_id,
                &matcher,
                &view,
                now_ms(),
            )?;
            Ok(adopted)
        },
    )?;
    let Some(adopted) = adopted_opt else {
        return Err(Error::new(format!(
            "交接 {handoff_id} 或目标会话在绑定过程中被裁剪"
        )));
    };

    let record_file = rec
        .get("record_file")
        .filter(|v| js_truthy(v))
        .map(js_string);
    let audit = update_relay_record_safely(
        paths,
        record_file.as_deref(),
        &UpdateRelayRecord {
            target_session: Some(Some(target_id.clone())),
            status: None,
            error: None,
        },
    );
    let warnings: Vec<String> = if audit.ok {
        Vec::new()
    } else {
        vec![format!(
            "审计记录未更新：{}；目标绑定已写入 state，请以 state 为准。",
            audit.error.clone().unwrap_or_default()
        )]
    };
    let adopted_goal_id = adopted
        .get("id")
        .map(template_string_value)
        .unwrap_or_else(|| "undefined".to_string());
    log(
        paths,
        &format!(
            "adopt_handoff: {} target= {} goal= {} record_updated= {}",
            handoff_id, target_id, adopted_goal_id, audit.ok
        ),
    );
    let fresh = load_state(paths)?;
    let source_status: Value = match rec
        .get("from")
        .and_then(Value::as_str)
        .and_then(|from| fresh.sessions.get(from))
    {
        Some(sess) => Value::String(sess.status.as_str().to_string()),
        None => Value::Null,
    };

    let mut next_steps: Vec<Value> = vec![
        Value::String(
            "目标身份已与真实交接记录对齐；现在读取返回的 archive_path 并按现实验签。".into(),
        ),
        Value::String(
            "若自动交班曾失败，本工具只绑定人工新窗口，不会重放创建请求或执行审计记录。".into(),
        ),
    ];
    for warning in &warnings {
        next_steps.push(Value::String(warning.clone()));
    }
    let mut map = Map::new();
    map.insert("ok".into(), Value::Bool(true));
    map.insert("session_id".into(), Value::String(target_id.clone()));
    map.insert("handoff_id".into(), Value::String(handoff_id.clone()));
    if let Some(from) = rec.get("from") {
        map.insert("source_session".into(), from.clone());
    }
    map.insert("source_status".into(), source_status);
    map.insert("project_root".into(), Value::String(project_root));
    map.insert(
        "goal".into(),
        serde_json::to_value(&adopted).unwrap_or(Value::Null),
    );
    if let Some(archive) = adopted.get("archive_path") {
        map.insert("archive_path".into(), archive.clone());
    }
    map.insert("record_updated".into(), Value::Bool(audit.ok));
    map.insert(
        "legacy_unverified".into(),
        Value::Bool(handoff_legacy_unverified(&rec)),
    );
    map.insert(
        "capsule_status".into(),
        capsule_status_view(rec.get("state_manifest")),
    );
    map.insert(
        "warnings".into(),
        Value::Array(warnings.into_iter().map(Value::String).collect()),
    );
    map.insert("next_steps".into(), Value::Array(next_steps));
    Ok(Value::Object(map))
}

fn template_string_value(v: &Value) -> String {
    js_string(v)
}
