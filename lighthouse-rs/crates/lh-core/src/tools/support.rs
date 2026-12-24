//! Shared helpers for the MCP tool implementations (mcp-server.mjs:28-108, 86-108).

use std::path::Path;

use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::goal::{UpsertGoalOptions, upsert_goal};
use crate::js::{js_number, js_string, js_trim, js_truthy, utf16_len};
use crate::log::log;
use crate::measure::MeasureResult;
use crate::paths::{Paths, is_absolute_path, normalize_root};
use crate::relay_record::{UpdateRelayRecord, update_relay_record};
use crate::sessions::resolve_session_cwd;
use crate::state::{Goal, Session, SessionStatus, State};
use crate::subagents::LIVE_SESSION_MS;
use crate::time_util::now_ms;

/// JS truthiness of a number (NaN and 0 are falsy).
pub fn truthy_number(n: f64) -> bool {
    n != 0.0 && !n.is_nan()
}

pub fn get_prop<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
    args.as_object()?.get(key)
}

/// `String(args[key] || '')`.
pub fn prop_or_empty_string(args: &Value, key: &str) -> String {
    match get_prop(args, key) {
        Some(v) if js_truthy(v) => js_string(v),
        _ => String::new(),
    }
}

/// `(args[key] || '').toString().trim()`.
pub fn prop_trimmed(args: &Value, key: &str) -> String {
    js_trim(&prop_or_empty_string(args, key)).to_string()
}

/// `(args[key] || '').toString().trim() || null`.
pub fn prop_trimmed_or_none(args: &Value, key: &str) -> Option<String> {
    let trimmed = prop_trimmed(args, key);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// `args[key]` when truthy, converted with `String(value)`.
pub fn prop_truthy_string(args: &Value, key: &str) -> Option<String> {
    get_prop(args, key).filter(|v| js_truthy(v)).map(js_string)
}

/// `value || null`: truthy value kept, everything else becomes `null`.
pub fn truthy_or_null(v: Option<&Value>) -> Value {
    match v {
        Some(x) if js_truthy(x) => x.clone(),
        _ => Value::Null,
    }
}

pub fn truthy_string(v: Option<&Value>) -> Option<String> {
    v.filter(|x| js_truthy(x)).map(js_string)
}

/// JS template-literal interpolation of a property read: missing is `undefined`, otherwise
/// `String(value)` (so `null` renders as `null`).
pub fn template_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".to_string(),
        Some(x) => js_string(x),
    }
}

/// `String(value)` for `value !== undefined` (null renders as `null`).
pub fn string_of(v: &Value) -> String {
    js_string(v)
}

/// `activeSessions(state)` (mcp-server.mjs:30-35).
pub fn active_sessions(state: &State, now: i64) -> Vec<(String, Session)> {
    let now_f = now as f64;
    state
        .sessions
        .iter()
        .filter(|(_, s)| {
            s.status == SessionStatus::Active && now_f - s.last_seen() < LIVE_SESSION_MS as f64
        })
        .map(|(id, s)| (id.clone(), s.clone()))
        .collect()
}

/// `sessionExists(state, id)` (mcp-server.mjs:37-39).
pub fn session_exists(state: &State, id: &str) -> bool {
    !id.is_empty() && state.sessions.contains_key(id)
}

/// `resolveTargetSession(state, wantedId)` (mcp-server.mjs:43-54). Never falls back to current.
pub fn resolve_target_session(
    state: &State,
    wanted_id: Option<&Value>,
) -> Result<(String, Session)> {
    let raw = match wanted_id {
        Some(v) if js_truthy(v) => js_string(v),
        _ => String::new(),
    };
    let wanted = js_trim(&raw);
    if wanted.is_empty() {
        return Err(Error::new(
            "必须传 session_id（本窗口会话ID）。助手不会再用 current 兜底，以免交班到别的窗口。不知道 id 时，先用 get_context_status(cwd=项目目录) 反查，或从首条用户消息/提醒里取。",
        ));
    }
    if !session_exists(state, wanted) {
        return Err(Error::new(format!(
            "会话 {wanted} 不在助手状态里（可能已被裁剪或 id 有误）。请使用本窗口提醒里的 session_id；助手不会再用 current 兜底，以免交班到别的窗口。"
        )));
    }
    let sess = state
        .sessions
        .get(wanted)
        .cloned()
        .ok_or_else(|| Error::new(format!("会话 {wanted} 不在助手状态里（可能已被裁剪或 id 有误）。请使用本窗口提醒里的 session_id；助手不会再用 current 兜底，以免交班到别的窗口。")))?;
    Ok((wanted.to_string(), sess))
}

/// `stripMeasure(m)` (mcp-server.mjs:56-60): all keys except `cache`.
pub fn strip_measure(m: &MeasureResult) -> Value {
    match m.to_value() {
        Value::Object(mut map) => {
            map.remove("cache");
            Value::Object(map)
        }
        other => other,
    }
}

/// `samePath(a, b)` (mcp-server.mjs:62-69).
pub fn same_path(a: &str, b: &str) -> bool {
    normalize_root(a) == normalize_root(b)
}

/// `sessionCwdOf(s)` (mcp-server.mjs:71-74).
pub fn session_cwd_of(paths: &Paths, session_id: &str, sess: &Session) -> Option<String> {
    if let Some(disk) = resolve_session_cwd(paths, session_id)
        && !disk.is_empty()
    {
        return Some(disk);
    }
    let source = sess.get_extra("cwd_source").and_then(Value::as_str);
    if matches!(source, Some("disk") | Some("server")) {
        return truthy_string(sess.get_extra("cwd"));
    }
    None
}

/// The `active.filter` predicate shared by `get_context_status` and `get_relay_context`
/// (mcp-server.mjs:249-252, 494-497).
pub fn session_matches_cwd(
    paths: &Paths,
    session_id: &str,
    sess: &Session,
    wanted_cwd: &str,
) -> bool {
    let Some(c) = session_cwd_of(paths, session_id, sess) else {
        return false;
    };
    if same_path(&c, wanted_cwd) {
        return true;
    }
    let root_c = crate::paths::find_project_root(&c)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| c.clone());
    let root_w = crate::paths::find_project_root(wanted_cwd)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| wanted_cwd.to_string());
    same_path(&root_c, &root_w)
}

/// `requireProjectDir(cwd)` (mcp-server.mjs:76-84).
pub fn require_project_dir(cwd: Option<&str>) -> Result<String> {
    let cwd = cwd.filter(|s| !s.is_empty());
    let Some(cwd) = cwd else {
        return Err(Error::new("拒绝交班：项目目录不是绝对路径（空）。"));
    };
    if !is_absolute_path(cwd) {
        return Err(Error::new(format!(
            "拒绝交班：项目目录不是绝对路径（{cwd}）。"
        )));
    }
    let is_dir = std::fs::metadata(cwd)
        .map(|meta| meta.is_dir())
        .unwrap_or(false);
    if !is_dir {
        return Err(Error::new(format!("拒绝交班：项目目录不存在（{cwd}）。")));
    }
    Ok(cwd.to_string())
}

#[derive(Debug, Clone)]
pub struct AuditResult {
    pub ok: bool,
    pub error: Option<String>,
}

/// `updateRelayRecordSafely(file, updates)` (mcp-server.mjs:86-96).
pub fn update_relay_record_safely(
    paths: &Paths,
    file: Option<&str>,
    updates: &UpdateRelayRecord,
) -> AuditResult {
    let Some(file) = file.filter(|f| !f.is_empty()) else {
        return AuditResult {
            ok: false,
            error: Some("无审计记录路径".to_string()),
        };
    };
    match update_relay_record(Path::new(file), updates) {
        Ok(()) => AuditResult {
            ok: true,
            error: None,
        },
        Err(err) => {
            let message = err.message().to_string();
            log(
                paths,
                &format!("relay record update failed: {} {}", file, message),
            );
            AuditResult {
                ok: false,
                error: Some(message),
            }
        }
    }
}

/// `upsertGoalForRequest(state, goal, sessionId, allowNestedRootMigration)` (mcp-server.mjs:98-108).
pub fn upsert_goal_for_request(
    state: &mut State,
    goal: &Goal,
    session_id: &str,
    allow_nested_root_migration: bool,
) -> Result<Goal> {
    let id = goal
        .get("id")
        .filter(|v| js_truthy(v))
        .map(js_string)
        .unwrap_or_default();
    let project_root = goal
        .get("project_root")
        .filter(|v| js_truthy(v))
        .map(js_string)
        .unwrap_or_default();
    let title = goal.get("title").filter(|v| js_truthy(v)).map(js_string);
    let objective = goal
        .get("objective")
        .filter(|v| js_truthy(v))
        .map(js_string);
    let archive_path = goal
        .get("archive_path")
        .filter(|v| js_truthy(v))
        .map(js_string);
    upsert_goal(
        state,
        UpsertGoalOptions {
            id: &id,
            project_root: &project_root,
            session_id: Some(session_id),
            title: title.as_deref(),
            objective: objective.as_deref(),
            archive_path: archive_path.as_deref(),
            allow_nested_root_migration,
            now_ms: now_ms(),
        },
    )
}

/// `getCurrentSession(state)` (lib.mjs:1405-1408).
pub fn get_current_session(state: &State) -> Option<(String, Session)> {
    let cur = state.current.as_deref()?;
    state
        .sessions
        .get(cur)
        .map(|sess| (cur.to_string(), sess.clone()))
}

pub fn empty_object() -> Value {
    Value::Object(Map::new())
}

pub fn js_string_opt(v: Option<&Value>) -> Option<String> {
    v.filter(|x| js_truthy(x)).map(js_string)
}

/// `Number(x)` for an optional property: missing is `NaN` (JS `Number(undefined)`).
pub fn opt_js_number(v: Option<&Value>) -> f64 {
    match v {
        Some(x) => js_number(x),
        None => f64::NAN,
    }
}

/// `(x || 0)` then `Number()`.
pub fn truthy_number_or_zero(v: Option<&Value>) -> f64 {
    match v {
        Some(x) if js_truthy(x) => js_number(x),
        _ => 0.0,
    }
}

/// JSON number string used in template literals: integers without `.0`.
pub fn num_template(n: f64) -> String {
    crate::js::format_js_number(n)
}

/// `String.length` (UTF-16 units).
pub fn js_length(s: &str) -> usize {
    utf16_len(s)
}
