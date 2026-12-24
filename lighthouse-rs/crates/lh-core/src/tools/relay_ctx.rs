//! `get_relay_context` (mcp-server.mjs:470-578).

use std::path::Path;

use serde_json::{Map, Value};

use crate::archive::measure_archive;
use crate::capabilities::list_available_capabilities;
use crate::config::load_config;
use crate::error::{Error, Result};
use crate::goal::{
    UpsertGoalOptions, can_migrate_goal_to_nested_root, goal_for_session, resolve_goal_archive,
    upsert_goal,
};
use crate::js::{js_string, js_truthy};
use crate::lock::{UpdateOptions, update_state_try};
use crate::paths::{
    ARCHIVE_FILENAME, Paths, default_goal_archive, find_project_root, join_node_path, path_within,
    project_enabled, resolve_path,
};
use crate::relay::read_relay_context;
use crate::state::{Goal, Session, load_state};
use crate::time_util::now_ms;

use super::support::{
    active_sessions, get_current_session, get_prop, prop_trimmed_or_none, require_project_dir,
    session_cwd_of, session_exists, session_matches_cwd,
};

const HINT: &str = crate::copy::RELAY_CTX_HINT;

/// `toolGetRelayContext(args)` (mcp-server.mjs:470-578).
pub fn tool_get_relay_context(paths: &Paths, args: &Value) -> Result<Value> {
    let state = load_state(paths)?;
    let cfg = load_config(paths)?;
    let mut cwd: Option<String> = None;
    let mut goal: Option<Goal> = None;
    let mut archive_path: Option<String> = None;
    let mut target_session_id: Option<String> = None;
    let wanted_goal = prop_trimmed_or_none(args, "goal_id");
    let cwd_arg = get_prop(args, "cwd").filter(|v| js_truthy(v)).cloned();

    if let Some(wanted_goal) = &wanted_goal {
        let Some(found) = state.goals.get(wanted_goal).cloned() else {
            return Err(Error::new(format!(
                "目标 {wanted_goal} 不存在。请用 get_monitor_state 核对目标清单，不要猜测 goal_id。"
            )));
        };
        cwd = found
            .get("project_root")
            .filter(|v| js_truthy(v))
            .map(js_string);
        archive_path = found
            .get("archive_path")
            .filter(|v| js_truthy(v))
            .map(js_string);
        goal = Some(found);
    } else {
        let wanted = prop_trimmed_or_none(args, "session_id");
        let target: Option<(String, Session)> = if let Some(wanted) = wanted {
            if !session_exists(&state, &wanted) {
                return Err(Error::new(format!("会话 {wanted} 不存在或已被裁剪。")));
            }
            let sess = state.sessions.get(&wanted).cloned().unwrap_or_default();
            Some((wanted, sess))
        } else {
            let mut candidates = active_sessions(&state, now_ms());
            if let Some(cwd_val) = &cwd_arg {
                let wanted_cwd = resolve_path(&js_string(cwd_val))
                    .to_string_lossy()
                    .to_string();
                candidates.retain(|(id, sess)| session_matches_cwd(paths, id, sess, &wanted_cwd));
                if candidates.is_empty() {
                    return Err(Error::new(format!(
                        "cwd 没有匹配到活动会话：{wanted_cwd}。cwd 只定位项目，不能代替目标身份；请传本窗口 session_id 或 goal_id。"
                    )));
                }
            }
            if candidates.len() > 1 {
                return Err(Error::new(format!(
                    "当前有 {} 个候选窗口，无法安全判断读哪个目标的档案。请传本窗口 session_id 或 goal_id；不会仅凭 cwd 猜读项目根或其他目标档案。",
                    candidates.len()
                )));
            }
            let cur = if cwd_arg.is_some() {
                None
            } else {
                get_current_session(&state)
            };
            candidates.into_iter().next().or(cur)
        };
        if let Some((tid, sess)) = target {
            target_session_id = Some(tid.clone());
            cwd = session_cwd_of(paths, &tid, &sess);
            let g = goal_for_session(&state, &tid);
            archive_path = g
                .get("archive_path")
                .filter(|v| js_truthy(v))
                .map(js_string);
            goal = Some(g);
        }
    }

    let Some(cwd) = cwd.filter(|c| !c.is_empty()) else {
        return Err(Error::new(
            "无法确定项目目录与目标：请传本窗口 session_id 或 goal_id。",
        ));
    };
    require_project_dir(Some(&cwd))?;
    let project_root = find_project_root(&cwd)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| cwd.clone());
    let Some(mut goal) = goal else {
        return Err(Error::new(
            "无法确定目标档案：请传本窗口 session_id 或 goal_id，不得只按目录猜测。",
        ));
    };
    let Some(goal_id) = goal.get("id").filter(|v| js_truthy(v)).map(js_string) else {
        return Err(Error::new(
            "无法确定目标档案：请传本窗口 session_id 或 goal_id，不得只按目录猜测。",
        ));
    };

    if let Some(tid) = target_session_id.clone()
        && can_migrate_goal_to_nested_root(&state, &goal_id, &project_root, &tid, true)
    {
        let local_archive = join_node_path(Path::new(&project_root), &[ARCHIVE_FILENAME])
            .to_string_lossy()
            .to_string();
        let next_archive: String = match &archive_path {
            Some(ap)
                if !ap.is_empty()
                    && path_within(&resolve_path(&project_root), &resolve_path(ap)) =>
            {
                ap.clone()
            }
            _ => {
                if Path::new(&local_archive).exists() {
                    local_archive.clone()
                } else {
                    default_goal_archive(&project_root, &goal_id)?
                        .to_string_lossy()
                        .to_string()
                }
            }
        };
        let title = goal.get("title").filter(|v| js_truthy(v)).map(js_string);
        let objective = goal
            .get("objective")
            .filter(|v| js_truthy(v))
            .map(js_string);
        update_state_try(
            paths,
            &UpdateOptions {
                timeout_ms: None,
                required: true,
            },
            |s| -> Result<Goal> {
                if !can_migrate_goal_to_nested_root(s, &goal_id, &project_root, &tid, true) {
                    return Err(Error::new("目标共享或项目根状态已变化，取消自动迁移。"));
                }
                upsert_goal(
                    s,
                    UpsertGoalOptions {
                        id: &goal_id,
                        project_root: &project_root,
                        session_id: Some(&tid),
                        title: title.as_deref(),
                        objective: objective.as_deref(),
                        archive_path: Some(&next_archive),
                        allow_nested_root_migration: true,
                        now_ms: now_ms(),
                    },
                )
            },
        )?;
        let fresh = load_state(paths)?;
        goal = goal_for_session(&fresh, &tid);
        archive_path = goal
            .get("archive_path")
            .filter(|v| js_truthy(v))
            .map(js_string);
    }
    if !goal.get("project_root").is_some_and(js_truthy) {
        goal.fields
            .insert("project_root".into(), Value::String(project_root.clone()));
    }
    let archive_path =
        resolve_goal_archive(&project_root, archive_path.as_deref(), Some(&goal_id))?;

    let relay = read_relay_context(&project_root, Some(&archive_path));
    let available = list_available_capabilities(paths, &project_root);
    let sizes = measure_archive(&project_root, "", Some(&archive_path));

    let sections = serde_json::to_value(relay.to_sections()).unwrap_or(Value::Null);
    let mut missing = Map::new();
    missing.insert(
        "capabilities".into(),
        Value::Bool(relay.capabilities_missing),
    );
    missing.insert(
        "user_directives".into(),
        Value::Bool(relay.user_directives_missing),
    );
    let mut config = Map::new();
    config.insert(
        "threshold".into(),
        crate::measure::js_num_value(cfg.threshold),
    );
    config.insert(
        "launch".into(),
        Value::String(cfg.launch.as_str().to_string()),
    );
    config.insert(
        "enforce".into(),
        Value::String(cfg.enforce.as_str().to_string()),
    );
    config.insert(
        "relay_require_context".into(),
        Value::Bool(cfg.relay_require_context),
    );
    config.insert(
        "relay_require_work_line".into(),
        Value::Bool(cfg.relay_require_work_line()),
    );

    let mut map = Map::new();
    map.insert("cwd".into(), Value::String(cwd.clone()));
    map.insert("project_root".into(), Value::String(project_root));
    map.insert(
        "goal".into(),
        serde_json::to_value(&goal).unwrap_or(Value::Null),
    );
    map.insert(
        "project_enabled".into(),
        Value::Bool(project_enabled(&cwd, &cfg)),
    );
    map.insert(
        "archive_path".into(),
        Value::String(relay.archive_path.clone()),
    );
    map.insert("archive_exists".into(), Value::Bool(relay.archive_exists));
    map.insert("sections".into(), sections);
    map.insert("missing".into(), Value::Object(missing));
    map.insert(
        "sizes".into(),
        serde_json::to_value(&sizes).unwrap_or(Value::Null),
    );
    map.insert("available".into(), available);
    map.insert("config".into(), Value::Object(config));
    map.insert("hint".into(), Value::String(HINT.into()));
    let continuation_val = if !cfg.continuation_enabled {
        Value::Null
    } else {
        let grec = state.goals.get(&goal_id);
        let goal_status = grec
            .and_then(|g| g.get("status"))
            .and_then(Value::as_str)
            .or_else(|| goal.get("status").and_then(Value::as_str));
        let wl = relay.work_line.map(|w| w.as_str().to_string());
        crate::continuation::continuation_block(
            grec.and_then(|g| g.get("continuation"))
                .or_else(|| goal.get("continuation")),
            grec.is_some(),
            &goal_id,
            goal_status,
            wl.as_deref(),
            true,
        )
    };
    map.insert("continuation".into(), continuation_val);
    Ok(Value::Object(map))
}
