//! `get_monitor_state` (mcp-server.mjs:411-468).

use serde_json::{Map, Value};

use crate::caller::reconcile_session_subagents;
use crate::config::load_config;
use crate::error::Result;
use crate::js::js_truthy;
use crate::paths::{Paths, default_goal_id, normalize_node_path};
use crate::state::{Session, load_state};
use crate::subagents::running_subagents;
use crate::time_util::now_ms;

use super::support::{active_sessions, get_current_session, truthy_or_null};

fn skip_until_or_zero(sess: &Session) -> Value {
    match sess.get_extra("skip_until") {
        Some(v) if js_truthy(v) => v.clone(),
        _ => Value::from(0),
    }
}

fn goal_id_or_default(id: &str, sess: &Session) -> Value {
    match sess.get_extra("goal_id") {
        Some(v) if js_truthy(v) => v.clone(),
        _ => Value::String(default_goal_id(id)),
    }
}

fn session_view(paths: &Paths, id: &str, sess: &Session, now: i64) -> Value {
    let mut map = Map::new();
    map.insert("cwd".into(), truthy_or_null(sess.get_extra("cwd")));
    map.insert(
        "cwd_source".into(),
        truthy_or_null(sess.get_extra("cwd_source")),
    );
    map.insert(
        "status".into(),
        Value::String(sess.status.as_str().to_string()),
    );
    map.insert("goal_id".into(), goal_id_or_default(id, sess));
    map.insert(
        "goal_title".into(),
        truthy_or_null(sess.get_extra("goal_title")),
    );
    map.insert(
        "activation_status".into(),
        truthy_or_null(sess.get_extra("activation_status")),
    );
    map.insert(
        "handoff_id".into(),
        truthy_or_null(sess.get_extra("handoff_id")),
    );
    map.insert("alerts".into(), Value::Object(sess.alerts.fields.clone()));
    map.insert("skip_until".into(), skip_until_or_zero(sess));
    if let Some(last_seen) = sess.get_extra("last_seen") {
        map.insert("last_seen".into(), last_seen.clone());
    }
    map.insert("subagents".into(), Value::Object(sess.subagents.clone()));
    let running: Vec<Value> = running_subagents(paths, id, Some(sess), now)
        .into_iter()
        .map(|marker| Value::String(marker.agent_id))
        .collect();
    map.insert("subagents_running".into(), Value::Array(running));
    map.insert(
        "measure".into(),
        match &sess.measure {
            Some(measure) => {
                let mut m = Map::new();
                if let Some(v) = measure.get("last_tokens") {
                    m.insert("tokens".into(), v.clone());
                }
                if let Some(v) = measure.get("last_limit") {
                    m.insert("limit".into(), v.clone());
                }
                if let Some(v) = measure.get("last_limit_known") {
                    m.insert("limit_known".into(), v.clone());
                }
                if let Some(v) = measure.get("updated_at") {
                    m.insert("updated_at".into(), v.clone());
                }
                Value::Object(m)
            }
            None => Value::Null,
        },
    );
    Value::Object(map)
}

fn goal_view(goal: &crate::state::Goal) -> Value {
    let mut map = Map::new();
    if let Some(id) = goal.get("id") {
        map.insert("id".into(), id.clone());
    }
    map.insert("title".into(), truthy_or_null(goal.get("title")));
    map.insert("objective".into(), truthy_or_null(goal.get("objective")));
    map.insert(
        "project_root".into(),
        truthy_or_null(goal.get("project_root")),
    );
    map.insert(
        "archive_path".into(),
        truthy_or_null(goal.get("archive_path")),
    );
    map.insert(
        "last_session_id".into(),
        truthy_or_null(goal.get("last_session_id")),
    );
    map.insert(
        "status".into(),
        match goal.get("status") {
            Some(v) if js_truthy(v) => v.clone(),
            _ => Value::String("active".into()),
        },
    );
    map.insert("updated_at".into(), truthy_or_null(goal.get("updated_at")));
    Value::Object(map)
}

fn active_session_view(id: &str, sess: &Session) -> Value {
    let mut map = Map::new();
    map.insert("id".into(), Value::String(id.to_string()));
    map.insert("cwd".into(), truthy_or_null(sess.get_extra("cwd")));
    map.insert(
        "cwd_source".into(),
        truthy_or_null(sess.get_extra("cwd_source")),
    );
    map.insert("alerts".into(), Value::Object(sess.alerts.fields.clone()));
    map.insert("skip_until".into(), skip_until_or_zero(sess));
    if let Some(last_seen) = sess.get_extra("last_seen") {
        map.insert("last_seen".into(), last_seen.clone());
    }
    Value::Object(map)
}

fn current_session_view(cur: &(String, Session)) -> Value {
    let (id, sess) = cur;
    let mut map = Map::new();
    map.insert("id".into(), Value::String(id.clone()));
    if let Some(cwd) = sess.get_extra("cwd") {
        map.insert("cwd".into(), cwd.clone());
    }
    map.insert(
        "status".into(),
        Value::String(sess.status.as_str().to_string()),
    );
    if let Some(last_seen) = sess.get_extra("last_seen") {
        map.insert("last_seen".into(), last_seen.clone());
    }
    Value::Object(map)
}

/// `toolGetMonitorState()` (mcp-server.mjs:411-468).
pub fn tool_get_monitor_state(paths: &Paths) -> Result<Value> {
    let mut state = load_state(paths)?;
    let now = now_ms();
    let session_ids: Vec<String> = state.sessions.keys().cloned().collect();
    for id in &session_ids {
        reconcile_session_subagents(paths, &mut state, id, now)?;
    }
    let cfg = load_config(paths)?;
    let cur = get_current_session(&state);
    let active = active_sessions(&state, now);
    let all_active = state
        .sessions
        .values()
        .filter(|s| s.status == crate::state::SessionStatus::Active)
        .count();
    let log_size: Value = match std::fs::metadata(&paths.log_file) {
        Ok(meta) => Value::from(meta.len()),
        Err(_) => Value::Null,
    };

    let mut sessions = Map::new();
    for (id, sess) in &state.sessions {
        sessions.insert(id.clone(), session_view(paths, id, sess, now));
    }
    let goals: Vec<Value> = state.goals.values().map(goal_view).collect();
    let handoff_start = state.handoffs.len().saturating_sub(10);
    let handoffs: Vec<Value> = state.handoffs[handoff_start..]
        .iter()
        .map(|h| serde_json::to_value(h).unwrap_or(Value::Null))
        .collect();
    let active_views: Vec<Value> = active
        .iter()
        .map(|(id, sess)| active_session_view(id, sess))
        .collect();
    let stale_active = (all_active as i64 - active.len() as i64).max(0);

    let mut map = Map::new();
    map.insert(
        "server_version".into(),
        Value::String(crate::PLUGIN_VERSION.into()),
    );
    map.insert(
        "current_session".into(),
        cur.as_ref()
            .map(current_session_view)
            .unwrap_or(Value::Null),
    );
    map.insert("active_sessions".into(), Value::Array(active_views));
    map.insert(
        "stale_active_sessions".into(),
        crate::measure::js_num_value(stale_active as f64),
    );
    map.insert(
        "threshold".into(),
        crate::measure::js_num_value(cfg.threshold),
    );
    map.insert(
        "launch".into(),
        Value::String(cfg.launch.as_str().to_string()),
    );
    map.insert(
        "enforce".into(),
        Value::String(cfg.enforce.as_str().to_string()),
    );
    map.insert(
        "reminder_step_pct".into(),
        Value::from(cfg.reminder_step_pct),
    );
    map.insert(
        "model_limit".into(),
        cfg.model_limit
            .map(crate::measure::js_num_value)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "relay_require_context".into(),
        Value::Bool(cfg.relay_require_context),
    );
    map.insert(
        "model_limit_note".into(),
        Value::String(
            "model_limit=null 时按会话 wire 的 modelAlias 从 config.toml 解析；解析不到会标记 limit unknown 并且不按百分比告警（不会猜）。"
                .into(),
        ),
    );
    map.insert("sessions".into(), Value::Object(sessions));
    map.insert("goals".into(), Value::Array(goals));
    map.insert("handoffs".into(), Value::Array(handoffs));
    map.insert(
        "state_file".into(),
        Value::String(normalize_node_path(&paths.state_file.to_string_lossy())),
    );
    map.insert(
        "log_file".into(),
        Value::String(normalize_node_path(&paths.log_file.to_string_lossy())),
    );
    map.insert("log_size".into(), log_size);
    map.insert("state_version".into(), Value::from(state.version));
    Ok(Value::Object(map))
}
