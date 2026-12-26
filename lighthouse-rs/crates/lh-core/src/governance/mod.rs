//! L10 governance: ICG intent gate, authorized write scope and task induction.
//!
//! All state writes go through `update_state_try`; full audit JSON goes to
//! `<project_root>/.lighthouse/governance/<sid>-<ts>.json`; `state.sessions[<sid>].extra`
//! carries only the small whitelisted `intent` / `induction` / `scope` sub-objects.

pub mod boss_reqs;
pub mod hook;
pub mod induction;
pub mod intent;
pub mod scope;
pub mod scope_backup;
pub mod scope_state;

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::{Config, WriteScopeEnforce};
use crate::paths::{Paths, find_project_root, resolve_path};
use crate::state::Session;
use crate::tools::support::session_cwd_of;

pub use hook::{
    PreToolOutcome, StopGovResult, hook_payload_has_write_target, hook_post_tool_use_sess,
    hook_pre_tool_use, hook_stop_governance, hook_user_prompt_governance,
};
pub use induction::tool_record_task_induction;
pub use intent::tool_record_intent_review;
pub use scope::{tool_begin_write_batch, tool_declare_write_scope, tool_record_scope_evidence};

/// M00-E passed on this host (PreToolUse/PostToolUse payloads carry `tool_name` + path).
pub const STRICT_UNAVAILABLE: bool = false;

pub const GOVERNANCE_TOOL_NAMES: [&str; 6] = [
    "record_intent_review",
    "declare_write_scope",
    "begin_write_batch",
    "record_scope_evidence",
    "record_task_induction",
    "get_governance_state",
];

pub fn is_governance_tool(name: &str) -> bool {
    GOVERNANCE_TOOL_NAMES.contains(&name)
}

/// Single source of truth for active strict enforcement (configured strict, not downgraded, and
/// host strict pre-tool enforcement available).
pub fn strict_enforcement_active(cfg: &Config, scope: Option<&scope_state::ScopeState>) -> bool {
    let downgraded = scope.map(|s| s.downgraded_advisory).unwrap_or(false);
    cfg.write_scope_enforce == WriteScopeEnforce::Strict && !downgraded && !STRICT_UNAVAILABLE
}

/// Effective enforcement helper shared by begin_write_batch, get_governance_state and hooks.
pub fn effective_enforcement(
    cfg: &Config,
    scope: Option<&scope_state::ScopeState>,
) -> &'static str {
    if strict_enforcement_active(cfg, scope) {
        "strict"
    } else {
        "advisory"
    }
}

pub fn project_root_from_cwd(cwd: &str) -> PathBuf {
    find_project_root(cwd).unwrap_or_else(|| resolve_path(cwd))
}

pub fn session_project_root(paths: &Paths, session_id: &str, sess: &Session) -> Option<PathBuf> {
    let cwd = session_cwd_of(paths, session_id, sess)?;
    Some(project_root_from_cwd(&cwd))
}

pub fn new_task_id() -> String {
    format!("task_{}", uuid::Uuid::new_v4().simple())
}

pub fn new_scope_id() -> String {
    format!("ws_{}", uuid::Uuid::new_v4().simple())
}

pub fn new_batch_id() -> String {
    format!("batch_{}", uuid::Uuid::new_v4().simple())
}

/// Writes one unique audit file under `<project_root>/.lighthouse/governance/`; returns the
/// project-relative path with forward slashes. Same-millisecond collisions get `-2`, `-3`...
pub fn write_audit_file(
    project_root: &Path,
    session_id: &str,
    at_ms: i64,
    content: &Value,
) -> Result<String, String> {
    let dir = crate::paths::governance_dir(project_root);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("审计写入失败：无法创建目录 {}（{e}）", dir.display()))?;
    let text = serde_json::to_string_pretty(content)
        .map_err(|e| format!("审计写入失败：序列化失败（{e}）"))?;
    let mut conflict = 0u32;
    loop {
        let name = if conflict == 0 {
            format!("{session_id}-{at_ms}.json")
        } else {
            format!("{session_id}-{at_ms}-{}.json", conflict + 1)
        };
        let path = dir.join(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut handle) => {
                use std::io::Write as _;
                if let Err(e) = handle.write_all(text.as_bytes()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(format!("审计写入失败：{}（{e}）", path.display()));
                }
                let _ = handle.sync_all();
                return Ok(format!(".lighthouse/governance/{name}"));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                conflict += 1;
                if conflict > 10_000 {
                    return Err("审计写入失败：同名审计文件冲突过多".to_string());
                }
            }
            Err(e) => return Err(format!("审计写入失败：{}（{e}）", path.display())),
        }
    }
}

/// Read-only config load for `get_governance_state` (never creates directories or files).
pub fn read_config_readonly(paths: &Paths) -> Config {
    let text = match std::fs::read_to_string(&paths.config_file) {
        Ok(t) => t,
        Err(_) => return Config::default(),
    };
    let parsed: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Config::default(),
    };
    match parsed {
        Value::Object(map) => crate::config::build_config(Some(map)).unwrap_or_default(),
        _ => Config::default(),
    }
}

pub fn zero_budget_used() -> scope_state::BudgetUsed {
    scope_state::BudgetUsed::default()
}

/// Read-only state load for `get_governance_state`: when neither the state file nor its `.bak`
/// exists, returns an empty state without creating the state directory.
pub fn read_state_readonly(paths: &Paths) -> crate::error::Result<crate::state::State> {
    let bak = crate::atomic::with_suffix(&paths.state_file, ".bak");
    if !paths.state_file.exists() && !bak.exists() {
        return Ok(crate::state::State::empty());
    }
    crate::state::load_state(paths)
}

/// `get_governance_state` (read-only): returns whitelisted intent/scope/induction views,
/// enforcement label and the governance file index (never audit full text).
pub fn tool_get_governance_state(paths: &Paths, args: &Value) -> crate::error::Result<Value> {
    use crate::error::Error;
    use serde_json::{Map, json};

    let state = read_state_readonly(paths)?;
    let provided = args.get("session_id");
    let provided_str = match provided {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(s.trim().to_string()),
        Some(_) => {
            return Err(Error::new(
                "session_id 必须是字符串（可选；不传时用当前会话）",
            ));
        }
    };
    let session_id = match provided_str {
        Some(id) => {
            if !state.sessions.contains_key(&id) {
                return Err(Error::new(format!(
                    "会话 {id} 不在助手状态里（可能已被裁剪或 id 有误）。请使用本窗口提醒里的 session_id；助手不会再用 current 兜底，以免交班到别的窗口。"
                )));
            }
            id
        }
        None => match state.current.as_deref() {
            Some(cur) => cur.to_string(),
            None => {
                return Err(Error::new(
                    "当前没有活动会话（current 为空或不存在）；请传 session_id 指定会话。",
                ));
            }
        },
    };
    let Some(sess) = state.sessions.get(&session_id) else {
        return Err(Error::new(format!(
            "会话 {session_id} 不在助手状态里（可能已被裁剪或 id 有误）。请使用本窗口提醒里的 session_id；助手不会再用 current 兜底，以免交班到别的窗口。"
        )));
    };

    let cfg = read_config_readonly(paths);
    let intent_raw = sess
        .extra
        .get("intent")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(Value::Null);
    let scope_state = scope_state::read_scope(sess);
    let scope_view = match &scope_state {
        Some(sc) => {
            let mut map = Map::new();
            map.insert(
                "task_id".into(),
                sc.task_id.clone().map(Value::String).unwrap_or(Value::Null),
            );
            map.insert("budget_used".into(), sc.budget_used.to_value());
            map.insert(
                "violations".into(),
                Value::Array(sc.violations.iter().map(|v| v.to_value()).collect()),
            );
            map.insert(
                "scope_id".into(),
                sc.scope_id
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            map.insert(
                "paths".into(),
                Value::Array(sc.paths.iter().map(|p| Value::String(p.clone())).collect()),
            );
            map.insert("effective_limits".into(), sc.effective_limits.to_value());
            map.insert(
                "vcs_state".into(),
                sc.vcs_state
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            Value::Object(map)
        }
        None => {
            let mut map = Map::new();
            map.insert("task_id".into(), Value::Null);
            map.insert("budget_used".into(), zero_budget_used().to_value());
            map.insert("violations".into(), Value::Array(Vec::new()));
            map.insert("scope_id".into(), Value::Null);
            map.insert("paths".into(), Value::Array(Vec::new()));
            map.insert(
                "effective_limits".into(),
                scope_state::LimitsJson::from_autonomy(&cfg.autonomy).to_value(),
            );
            map.insert("vcs_state".into(), Value::Null);
            Value::Object(map)
        }
    };

    let induction_obj = scope_state::read_induction_obj(sess);
    let last_audit = scope_state::intent_str(induction_obj.as_ref(), "last_audit_file")
        .map(|s| Value::String(s.to_string()))
        .unwrap_or(Value::Null);
    let induction_view = {
        let mut map = Map::new();
        map.insert(
            "prompted".into(),
            Value::Bool(scope_state::intent_bool(induction_obj.as_ref(), "prompted")),
        );
        map.insert("audit_file".into(), last_audit.clone());
        map.insert("last_audit_file".into(), last_audit);
        map.insert(
            "induction_hash".into(),
            scope_state::intent_str(induction_obj.as_ref(), "induction_hash")
                .map(|s| Value::String(s.to_string()))
                .unwrap_or(Value::Null),
        );
        map.insert(
            "count".into(),
            Value::from(scope_state::intent_u64(induction_obj.as_ref(), "count")),
        );
        map.insert(
            "task_count".into(),
            Value::from(scope_state::intent_u64(
                induction_obj.as_ref(),
                "task_count",
            )),
        );
        map.insert(
            "updated_at".into(),
            Value::from(scope_state::intent_u64(
                induction_obj.as_ref(),
                "updated_at",
            )),
        );
        Value::Object(map)
    };

    let audit_file = intent_raw.get("audit_file").cloned().unwrap_or(Value::Null);

    let governance_files = match session_project_root(paths, &session_id, sess) {
        Some(root) => {
            let dir = crate::paths::governance_dir(&root);
            let mut names: Vec<String> = Vec::new();
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                        names.push(entry.file_name().to_string_lossy().to_string());
                    }
                }
            }
            names.sort();
            names.truncate(200);
            Value::Array(names.into_iter().map(Value::String).collect())
        }
        None => Value::Array(Vec::new()),
    };

    let continuation_val = if !cfg.continuation_enabled {
        Value::Null
    } else {
        let bound = sess
            .goal_id()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let fallback_goal = if bound.is_none() {
            Some(crate::goal::goal_for_session(&state, &session_id))
        } else {
            None
        };
        let gid = bound.or_else(|| {
            fallback_goal
                .as_ref()
                .and_then(|g| g.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        match gid {
            Some(k) => {
                let grec = state.goals.get(&k);
                let ap = grec
                    .and_then(|g| g.get("archive_path"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        fallback_goal
                            .as_ref()
                            .and_then(|g| g.get("archive_path"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    });
                let root = session_project_root(paths, &session_id, sess);
                let wl = crate::continuation::goal_work_line_from_archive(
                    root.as_deref(),
                    ap.as_deref(),
                );
                crate::continuation::continuation_block(
                    grec.and_then(|g| g.get("continuation")),
                    grec.is_some(),
                    &k,
                    grec.and_then(|g| g.get("status")).and_then(Value::as_str),
                    wl.as_deref(),
                    true,
                )
            }
            None => Value::Null,
        }
    };

    Ok(json!({
        "session_id": session_id,
        "intent": intent_raw,
        "scope": scope_view,
        "induction": induction_view,
        "enforcement": effective_enforcement(&cfg, scope_state.as_ref()),
        "strict_unavailable": STRICT_UNAVAILABLE,
        "audit_file": audit_file,
        "governance_files": governance_files,
        "continuation": continuation_val,
    }))
}
