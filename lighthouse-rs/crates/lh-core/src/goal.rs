//! Goal identity and archive binding (lib.mjs:1205-1311).
//!
//! `goal_for_session`, `resolve_goal_archive`, `can_migrate_goal_to_nested_root`, `upsert_goal`.

use std::path::Path;

use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::js::{js_string, js_trim, js_truthy};
use crate::paths::{
    ARCHIVE_FILENAME, RELAY_ENABLED_MARKER, default_goal_archive, default_goal_id,
    is_absolute_path, normalize_root, path_within, resolve_from, resolve_path,
};
use crate::state::{Goal, SessionStatus, State};

fn first_truthy_value(candidates: &[Option<&Value>]) -> Option<Value> {
    candidates
        .iter()
        .flatten()
        .find(|v| js_truthy(v))
        .map(|v| (*v).clone())
}

fn truthy_string(value: Option<&Value>) -> Option<String> {
    value.filter(|v| js_truthy(v)).map(js_string)
}

/// `goalForSession(state, sessionId)` (lib.mjs:1224-1237).
///
/// Unknown fields stored on the goal record are preserved as-is.
pub fn goal_for_session(state: &State, session_id: &str) -> Goal {
    let sess = state.sessions.get(session_id);
    let id = sess
        .and_then(|s| truthy_string(s.get_extra("goal_id")))
        .unwrap_or_else(|| default_goal_id(session_id));
    let stored = state.goals.get(&id).cloned().unwrap_or_default();
    let root = truthy_string(stored.get("project_root"))
        .or_else(|| sess.and_then(|s| truthy_string(s.get_extra("cwd"))));

    let mut fields: Map<String, Value> = stored.fields.clone();
    fields.insert("id".into(), Value::String(id.clone()));

    let title = first_truthy_value(&[
        sess.and_then(|s| s.get_extra("goal_title")),
        stored.get("title"),
    ])
    .unwrap_or(Value::Null);
    fields.insert("title".into(), title);

    let objective = first_truthy_value(&[
        sess.and_then(|s| s.get_extra("goal_objective")),
        stored.get("objective"),
    ])
    .unwrap_or(Value::Null);
    fields.insert("objective".into(), objective);

    let archive = first_truthy_value(&[
        sess.and_then(|s| s.get_extra("goal_archive")),
        stored.get("archive_path"),
    ])
    .unwrap_or_else(|| match root {
        Some(root) => match default_goal_archive(&root, &id) {
            Ok(p) => Value::String(p.to_string_lossy().to_string()),
            Err(_) => Value::Null,
        },
        None => Value::Null,
    });
    fields.insert("archive_path".into(), archive);
    Goal::new(fields)
}

fn archive_inside_root(root: &Path, resolved: &Path) -> bool {
    let root_n = normalize_root(&root.to_string_lossy());
    let res_n = normalize_root(&resolved.to_string_lossy());
    if root_n == res_n {
        return false;
    }
    let prefix = format!("{root_n}/");
    let Some(rel) = res_n.strip_prefix(&prefix) else {
        return false;
    };
    if rel.is_empty() || rel.starts_with("..") {
        return false;
    }
    path_within(root, resolved)
}

fn basename_after_last_sep(path: &str) -> &str {
    #[cfg(windows)]
    let idx = path.rfind(['/', '\\']);
    #[cfg(not(windows))]
    let idx = path.rfind('/');
    match idx {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// Node `path.extname` semantics: last `.` in the basename; index <= 0 yields `""`.
fn node_extname(path: &str) -> &str {
    let base = basename_after_last_sep(path);
    match base.rfind('.') {
        Some(i) if i > 0 => &base[i..],
        _ => "",
    }
}

fn is_markdown_path(path: &str) -> bool {
    node_extname(path).to_lowercase() == ".md"
}

/// `resolveGoalArchive(projectRoot, value, goalId)` (lib.mjs:1239-1251).
pub fn resolve_goal_archive(
    project_root: &str,
    value: Option<&str>,
    goal_id: Option<&str>,
) -> Result<String> {
    let root = resolve_path(project_root);
    let root_str = root.to_string_lossy().to_string();
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return match goal_id.filter(|g| !g.is_empty()) {
            Some(gid) => {
                default_goal_archive(&root_str, gid).map(|p| p.to_string_lossy().to_string())
            }
            None => Ok(root.join(ARCHIVE_FILENAME).to_string_lossy().to_string()),
        };
    };
    let resolved = if is_absolute_path(value) {
        resolve_path(value)
    } else {
        resolve_from(value, &root)
    };
    let resolved_str = resolved.to_string_lossy().to_string();
    if !archive_inside_root(&root, &resolved) {
        return Err(Error::new(format!(
            "目标档案必须位于项目目录内且不能等于项目根：{resolved_str}"
        )));
    }
    if !is_markdown_path(&resolved_str) {
        return Err(Error::new(format!(
            "目标档案必须是 Markdown 文件：{resolved_str}"
        )));
    }
    Ok(resolved_str)
}

/// `canMigrateGoalToNestedRoot(state, { id, projectRoot, sessionId, automatic })` (lib.mjs:1253-1270).
pub fn can_migrate_goal_to_nested_root(
    state: &State,
    id: &str,
    project_root: &str,
    session_id: &str,
    automatic: bool,
) -> bool {
    let goal_id = js_trim(id);
    let Some(prev) = state.goals.get(goal_id) else {
        return false;
    };
    let Some(prev_root) = truthy_string(prev.get("project_root")) else {
        return false;
    };
    if project_root.is_empty() {
        return false;
    }
    let Some(sess) = state.sessions.get(session_id) else {
        return false;
    };
    let from = resolve_path(&prev_root);
    let to = resolve_path(project_root);
    if normalize_root(&from.to_string_lossy()) == normalize_root(&to.to_string_lossy())
        || !path_within(&from, &to)
    {
        return false;
    }
    let has_project_marker =
        to.join(ARCHIVE_FILENAME).exists() || to.join(RELAY_ENABLED_MARKER).exists();
    if !has_project_marker {
        return false;
    }
    let sess_goal = sess.get_extra("goal_id");
    let bound = matches!(sess_goal, Some(Value::String(s)) if s == goal_id)
        || (!sess_goal.is_some_and(js_truthy) && goal_id == default_goal_id(session_id));
    if !bound {
        return false;
    }
    if !automatic {
        return true;
    }
    if goal_id != default_goal_id(session_id) {
        return false;
    }
    !state.sessions.iter().any(|(other_id, other)| {
        other_id != session_id
            && matches!(other.get_extra("goal_id"), Some(Value::String(s)) if s == goal_id)
            && other.status == SessionStatus::Active
    })
}

/// Options for [`upsert_goal`] (`now_ms` is injectable for tests).
#[derive(Debug, Clone, Copy)]
pub struct UpsertGoalOptions<'a> {
    pub id: &'a str,
    pub project_root: &'a str,
    pub session_id: Option<&'a str>,
    pub title: Option<&'a str>,
    pub objective: Option<&'a str>,
    pub archive_path: Option<&'a str>,
    pub allow_nested_root_migration: bool,
    pub now_ms: i64,
}

fn normalized_title_or_objective(param: Option<&str>, stored: Option<&Value>) -> Value {
    let chosen = if let Some(p) = param.filter(|s| !s.is_empty()) {
        Some(p.to_string())
    } else {
        stored.filter(|v| js_truthy(v)).map(js_string)
    };
    match chosen {
        Some(raw) => {
            let trimmed = js_trim(&raw);
            if trimmed.is_empty() {
                Value::Null
            } else {
                Value::String(trimmed.to_string())
            }
        }
        None => Value::Null,
    }
}

/// `upsertGoal(state, { id, projectRoot, sessionId, title, objective, archivePath, allowNestedRootMigration })`
/// (lib.mjs:1272-1311). All validation and archive resolution happen before any write, so an
/// `Err` leaves `state` untouched.
pub fn upsert_goal(state: &mut State, opts: UpsertGoalOptions<'_>) -> Result<Goal> {
    let goal_id = js_trim(opts.id);
    if goal_id.is_empty() || goal_id.encode_utf16().count() > 180 || goal_id.contains(['\r', '\n'])
    {
        return Err(Error::new("goal_id 不能为空、换行或超过 180 字符。"));
    }
    let root = resolve_path(opts.project_root);
    let root_str = root.to_string_lossy().to_string();
    let prev = state.goals.get(goal_id).cloned().unwrap_or_default();
    if let Some(prev_root_val) = prev.get("project_root").filter(|v| js_truthy(v)) {
        let prev_root = js_string(prev_root_val);
        if normalize_root(&prev_root) != normalize_root(&root_str) {
            let nested = opts.allow_nested_root_migration
                && can_migrate_goal_to_nested_root(
                    state,
                    goal_id,
                    &root_str,
                    opts.session_id.unwrap_or(""),
                    false,
                );
            if !nested {
                return Err(Error::new(format!(
                    "目标 {goal_id} 已属于另一个项目目录（{prev_root}），拒绝跨项目串接。"
                )));
            }
        }
    }

    let now = opts.now_ms;
    let title = normalized_title_or_objective(opts.title, prev.get("title"));
    let objective = normalized_title_or_objective(opts.objective, prev.get("objective"));
    let archive_param = opts
        .archive_path
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            prev.get("archive_path")
                .filter(|v| js_truthy(v))
                .map(js_string)
        });
    let archive = resolve_goal_archive(&root_str, archive_param.as_deref(), Some(goal_id))?;
    let created_at = prev
        .get("created_at")
        .filter(|v| js_truthy(v))
        .cloned()
        .unwrap_or_else(|| Value::from(now));
    let last_session_id = opts
        .session_id
        .filter(|s| !s.is_empty())
        .map(|s| Value::String(s.to_string()))
        .or_else(|| {
            prev.get("last_session_id")
                .filter(|v| js_truthy(v))
                .cloned()
        })
        .unwrap_or(Value::Null);
    let status = match prev.get("status") {
        Some(Value::String(s)) if s == "closed" => "closed",
        _ => "active",
    };

    let mut fields = prev.fields.clone();
    fields.insert("id".into(), Value::String(goal_id.to_string()));
    fields.insert("project_root".into(), Value::String(root_str));
    fields.insert("title".into(), title.clone());
    fields.insert("objective".into(), objective.clone());
    fields.insert("archive_path".into(), Value::String(archive.clone()));
    fields.insert("created_at".into(), created_at);
    fields.insert("updated_at".into(), Value::from(now));
    fields.insert("last_session_id".into(), last_session_id);
    fields.insert("status".into(), Value::String(status.to_string()));
    let goal = Goal::new(fields);

    state.goals.insert(goal_id.to_string(), goal.clone());
    if let Some(sid) = opts.session_id.filter(|s| !s.is_empty())
        && let Some(sess) = state.sessions.get_mut(sid)
    {
        sess.set_extra("goal_id", Value::String(goal_id.to_string()));
        sess.set_extra("goal_title", title);
        sess.set_extra("goal_objective", objective);
        sess.set_extra("goal_archive", Value::String(archive));
    }
    Ok(goal)
}
