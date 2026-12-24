//! Session registration and subagent marker write side (lib.mjs:827-849, 1322-1403).

use std::path::Path;

use serde_json::{Map, Value};

use crate::error::Result;
use crate::goal::{UpsertGoalOptions, can_migrate_goal_to_nested_root, upsert_goal};
use crate::js::{js_number, js_string, js_truthy, slice_utf16};
use crate::measure::js_num_value;
use crate::paths::{
    ARCHIVE_FILENAME, Paths, default_goal_archive, default_goal_id, find_project_root,
    join_node_path, path_within,
};
use crate::state::{Alerts, Session, SessionStatus, State};

/// `CURRENT_STALE_MS` (lib.mjs:59): a monitor target with no event for 5 minutes is stale.
pub const CURRENT_STALE_MS: f64 = 5.0 * 60.0 * 1000.0;

fn truthy_string(value: Option<&Value>) -> Option<String> {
    value.filter(|v| js_truthy(v)).map(js_string)
}

fn extra_truthy(sess: &Session, key: &str) -> bool {
    sess.extra.get(key).map(js_truthy).unwrap_or(false)
}

fn set_nullable(extra: &mut Map<String, Value>, key: &str, value: Option<String>) {
    match value {
        Some(s) => {
            extra.insert(key.to_string(), Value::String(s));
        }
        None => {
            extra.insert(key.to_string(), Value::Null);
        }
    }
}

fn subagent_marker_name(agent_name: Option<&str>) -> String {
    let raw = match agent_name {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "subagent".to_string(),
    };
    slice_utf16(&raw, 120)
}

/// `registerSession(state, sessionId, cwd, channel, cwdSource)` (lib.mjs:1322-1403).
///
/// `now` stands in for `Date.now()`. An `Err` is returned only for the failures that throw
/// inside Node's `registerSession` (currently `defaultGoalArchive` / `upsertGoal`); every side
/// effect performed before the failure is kept, exactly as in the JS `try/catch` caller.
pub fn register_session(
    state: &mut State,
    _paths: &Paths,
    session_id: &str,
    cwd: Option<&str>,
    channel: &str,
    cwd_source: &str,
    now: i64,
) -> Result<()> {
    if session_id.is_empty() {
        return Ok(());
    }
    let is_new = !state.sessions.contains_key(session_id);
    if is_new {
        let mut extra = Map::new();
        extra.insert("cwd".into(), Value::Null);
        extra.insert("cwd_source".into(), Value::Null);
        extra.insert("cwd_hint".into(), Value::Null);
        extra.insert("first_seen".into(), Value::from(now));
        extra.insert("last_seen".into(), Value::from(now));
        extra.insert("id_announced".into(), Value::Bool(false));
        extra.insert("skip_until".into(), Value::from(0));
        extra.insert("skip_reason".into(), Value::Null);
        extra.insert("ended_at".into(), Value::Null);
        extra.insert("subagent_last_seen".into(), Value::from(0));
        state.sessions.insert(
            session_id.to_string(),
            Session {
                status: SessionStatus::Active,
                alerts: Alerts::default(),
                measure: None,
                subagents: Map::new(),
                extra,
            },
        );
    }

    let cwd_nonempty = cwd.filter(|c| !c.is_empty());
    {
        let sess = state
            .sessions
            .get_mut(session_id)
            .expect("session was inserted above");
        sess.set_extra("last_seen", Value::from(now));
        if channel == "user-prompt-submit" {
            sess.set_extra("last_user_prompt_at", Value::from(now));
        }

        if let Some(c) = cwd_nonempty {
            if cwd_source == "disk" || cwd_source == "server" {
                sess.set_extra("cwd", Value::String(c.to_string()));
                sess.set_extra("cwd_source", Value::String(cwd_source.to_string()));
            } else if !extra_truthy(sess, "cwd_hint") {
                sess.set_extra("cwd_hint", Value::String(c.to_string()));
            }
        }

        if channel == "user-prompt-submit"
            && matches!(sess.status, SessionStatus::HandedOff | SessionStatus::Ended)
        {
            sess.status = SessionStatus::Active;
            sess.alerts = Alerts::default();
            sess.set_extra("id_announced", Value::Bool(false));
            sess.set_extra("skip_until", Value::from(0));
            sess.set_extra("skip_reason", Value::Null);
            sess.set_extra("ended_at", Value::Null);
        }
    }

    let linked = state.handoffs.iter().rev().find(|h| {
        h.get("to").and_then(Value::as_str) == Some(session_id)
            && h.get("goal_id").map(js_truthy).unwrap_or(false)
    });
    let linked_present = linked.is_some();
    let linked_goal_id = linked.and_then(|h| truthy_string(h.get("goal_id")));
    let linked_title = linked.and_then(|h| truthy_string(h.get("goal_title")));
    let linked_objective = linked.and_then(|h| truthy_string(h.get("goal_objective")));
    let linked_archive = linked.and_then(|h| truthy_string(h.get("goal_archive")));

    let sess_ref = state
        .sessions
        .get(session_id)
        .expect("session was inserted above");
    let sess_goal_id_truthy = extra_truthy(sess_ref, "goal_id");
    let goal_id = truthy_string(sess_ref.get_extra("goal_id"))
        .or(linked_goal_id)
        .unwrap_or_else(|| default_goal_id(session_id));
    let goal_title = truthy_string(sess_ref.get_extra("goal_title")).or(linked_title);
    let goal_objective = truthy_string(sess_ref.get_extra("goal_objective")).or(linked_objective);
    let sess_cwd = truthy_string(sess_ref.get_extra("cwd"));
    let sess_cwd_source = truthy_string(sess_ref.get_extra("cwd_source"));
    let project_root: Option<String> = sess_cwd.as_ref().map(|c| {
        find_project_root(c)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| c.clone())
    });

    let legacy_archive: Option<String> = if !is_new
        && !sess_goal_id_truthy
        && !linked_present
        && let Some(root) = &project_root
    {
        let candidate = join_node_path(Path::new(root), &[ARCHIVE_FILENAME]);
        if candidate.exists() {
            Some(candidate.to_string_lossy().to_string())
        } else {
            None
        }
    } else {
        None
    };

    let mut goal_archive = truthy_string(sess_ref.get_extra("goal_archive"))
        .or(linked_archive)
        .or(legacy_archive);

    let nested_migration = match &project_root {
        Some(root) => can_migrate_goal_to_nested_root(state, &goal_id, root, session_id, true),
        None => false,
    };
    if nested_migration && let Some(root) = &project_root {
        let needs_local = match &goal_archive {
            None => true,
            Some(archive) => !path_within(Path::new(root), Path::new(archive)),
        };
        if needs_local {
            let local = join_node_path(Path::new(root), &[ARCHIVE_FILENAME]);
            goal_archive = Some(if local.exists() {
                local.to_string_lossy().to_string()
            } else {
                default_goal_archive(root, &goal_id)?
                    .to_string_lossy()
                    .to_string()
            });
        }
    }

    let cwd_trusted_source = matches!(sess_cwd_source.as_deref(), Some("disk") | Some("server"));
    if sess_cwd.is_some() && cwd_trusted_source {
        let root = project_root.as_deref().unwrap_or("");
        upsert_goal(
            state,
            UpsertGoalOptions {
                id: &goal_id,
                project_root: root,
                session_id: Some(session_id),
                title: goal_title.as_deref(),
                objective: goal_objective.as_deref(),
                archive_path: goal_archive.as_deref(),
                allow_nested_root_migration: nested_migration,
                now_ms: now,
            },
        )?;
    } else {
        let sess = state
            .sessions
            .get_mut(session_id)
            .expect("session was inserted above");
        sess.set_extra("goal_id", Value::String(goal_id));
        set_nullable(&mut sess.extra, "goal_title", goal_title);
        set_nullable(&mut sess.extra, "goal_objective", goal_objective);
        set_nullable(&mut sess.extra, "goal_archive", goal_archive);
    }

    let passive_channel = matches!(channel, "heartbeat" | "subagent-start" | "subagent-stop");
    let sess = state
        .sessions
        .get(session_id)
        .expect("session was inserted above");
    if sess.status == SessionStatus::Active
        && state.current.as_deref() != Some(session_id)
        && !passive_channel
    {
        let cur_gone = match &state.current {
            None => true,
            Some(cur_id) => match state.sessions.get(cur_id) {
                None => true,
                Some(cur) => {
                    cur.status != SessionStatus::Active
                        || (now as f64) - cur.last_seen() > CURRENT_STALE_MS
                }
            },
        };
        if cur_gone || channel == "user-prompt-submit" {
            state.current = Some(session_id.to_string());
        }
    }
    Ok(())
}

/// `recordSubagentStart(state, sessionId, agentName)` (lib.mjs:827-836).
pub fn record_subagent_start(
    state: &mut State,
    session_id: &str,
    agent_name: Option<&str>,
    now: i64,
) {
    if session_id.is_empty() {
        return;
    }
    let Some(sess) = state.sessions.get_mut(session_id) else {
        return;
    };
    let name = subagent_marker_name(agent_name);
    let prev_count = sess
        .subagents
        .get(&name)
        .and_then(|v| v.get("count"))
        .map(js_number);
    let base = match prev_count {
        Some(n) if n > 0.0 => n,
        _ => 0.0,
    };
    let count = base + 1.0;
    let mut entry = Map::new();
    entry.insert("started_at".into(), Value::from(now));
    entry.insert("count".into(), js_num_value(count));
    sess.subagents.insert(name, Value::Object(entry));
    sess.set_extra("subagent_last_seen", Value::from(now));
}

/// `recordSubagentStop(state, sessionId, agentName)` (lib.mjs:838-849).
pub fn record_subagent_stop(
    state: &mut State,
    session_id: &str,
    agent_name: Option<&str>,
    now: i64,
) {
    if session_id.is_empty() {
        return;
    }
    let Some(sess) = state.sessions.get_mut(session_id) else {
        return;
    };
    let name = subagent_marker_name(agent_name);
    let Some(prev) = sess.subagents.get(&name).filter(|v| js_truthy(v)).cloned() else {
        return;
    };
    let prev_count = prev.get("count").map(js_number);
    let base = match prev_count {
        Some(n) if n > 0.0 => n,
        _ => 1.0,
    };
    let count = base - 1.0;
    if count > 0.0 {
        let mut entry = prev.as_object().cloned().unwrap_or_default();
        entry.insert("count".into(), js_num_value(count));
        sess.subagents.insert(name, Value::Object(entry));
    } else {
        sess.subagents.remove(&name);
    }
    sess.set_extra("subagent_last_seen", Value::from(now));
}
