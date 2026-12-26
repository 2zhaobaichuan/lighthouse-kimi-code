//! `get_context_status` (mcp-server.mjs:216-409).

use serde_json::{Map, Value};

use crate::caller::reconcile_session_subagents;
use crate::config::load_config;
use crate::error::{Error, Result};
use crate::goal::goal_for_session;
use crate::js::{format_js_number, js_truthy};
use crate::lock::{UpdateOptions, update_state};
use crate::measure::{MeasureResult, measure_session};
use crate::paths::{Paths, find_project_root, project_enabled, project_excluded, resolve_path};
use crate::sessions::resolve_session_cwd;
use crate::state::{Session, State, load_state};
use crate::subagents::running_subagents;
use crate::time_util::{iso8601_utc_ms, now_ms};

use super::support::{
    active_sessions, get_current_session, get_prop, prop_trimmed_or_none, session_cwd_of,
    session_exists, session_matches_cwd, strip_measure, truthy_or_null,
};

fn candidate_of(state: &State, paths: &Paths, id: &str, sess: &Session) -> Value {
    let goal = goal_for_session(state, id);
    let mut map = Map::new();
    map.insert("session_id".into(), Value::String(id.to_string()));
    map.insert(
        "cwd".into(),
        session_cwd_of(paths, id, sess)
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "status".into(),
        Value::String(sess.status.as_str().to_string()),
    );
    map.insert(
        "last_seen".into(),
        truthy_or_null(sess.get_extra("last_seen")),
    );
    map.insert(
        "goal_id".into(),
        goal.get("id").cloned().unwrap_or(Value::Null),
    );
    map.insert("goal_title".into(), truthy_or_null(goal.get("title")));
    Value::Object(map)
}

fn measurement_view(m: &MeasureResult) -> Value {
    let mut map = Map::new();
    map.insert(
        "source".into(),
        if m.source.is_empty() {
            Value::Null
        } else {
            Value::String(m.source.clone())
        },
    );
    map.insert(
        "age_ms".into(),
        m.age_ms
            .map(crate::measure::js_num_value)
            .unwrap_or(Value::Null),
    );
    map.insert("fresh".into(), Value::Bool(m.fresh));
    map.insert(
        "fresh_window_ms".into(),
        crate::measure::js_num_value(m.fresh_window_ms),
    );
    map.insert(
        "measurement_behind".into(),
        Value::Bool(m.measurement_behind),
    );
    map.insert("session_busy".into(), Value::Bool(m.session_busy));
    map.insert("wire_active".into(), Value::Bool(m.wire_active));
    map.insert("wire_size".into(), Value::from(m.wire_size));
    map.insert(
        "latest_event_at".into(),
        m.latest_event_at
            .map(crate::measure::js_num_value)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "latest_event_type".into(),
        m.latest_event_type
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "latest_llm_at".into(),
        m.latest_llm_at
            .map(crate::measure::js_num_value)
            .unwrap_or(Value::Null),
    );
    map.insert("cache_hit".into(), Value::Bool(m.cache_hit));
    map.insert(
        "cache_invalid_reason".into(),
        m.cache_invalid_reason
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "miss_reason".into(),
        m.miss_reason
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    let windows: Vec<Value> = m
        .read_windows
        .iter()
        .map(|w| Value::Array(vec![Value::from(w[0]), Value::from(w[1])]))
        .collect();
    map.insert("read_windows".into(), Value::Array(windows));
    map.insert("reason".into(), Value::String(m.reason.clone()));
    Value::Object(map)
}

fn source_or_unknown(m: &MeasureResult) -> String {
    if m.source.is_empty() {
        "未知".to_string()
    } else {
        m.source.clone()
    }
}

/// `toolGetContextStatus(args)` (mcp-server.mjs:216-409).
pub fn tool_get_context_status(paths: &Paths, args: &Value) -> Result<Value> {
    let mut state = load_state(paths)?;
    let cfg = load_config(paths)?;
    let wanted = prop_trimmed_or_none(args, "session_id");
    let wanted_goal = prop_trimmed_or_none(args, "goal_id");
    let now = now_ms();

    let mut target: Option<(String, Session)> = None;
    let mut ambiguous = false;
    let mut candidates: Vec<Value> = Vec::new();

    if let Some(wanted) = &wanted {
        if !session_exists(&state, wanted) {
            return Err(Error::new(format!(
                "会话 {wanted} 不存在或已被裁剪。请使用本窗口提醒里的 session_id；不要凭猜测传 id，助手不会回退到其他窗口。"
            )));
        }
        let sess = state.sessions.get(wanted).cloned().unwrap_or_default();
        target = Some((wanted.clone(), sess));
    } else if let Some(wanted_goal) = &wanted_goal {
        let matches: Vec<(String, Session)> = active_sessions(&state, now)
            .into_iter()
            .filter(|(id, _)| {
                goal_for_session(&state, id)
                    .get("id")
                    .and_then(Value::as_str)
                    .map(|gid| gid == wanted_goal)
                    .unwrap_or(false)
            })
            .collect();
        if matches.is_empty() {
            return Err(Error::new(format!(
                "目标 {wanted_goal} 没有活动会话；请改用明确 session_id，或核对 goal_id。"
            )));
        }
        if matches.len() > 1 {
            ambiguous = true;
            candidates = matches
                .iter()
                .map(|(id, sess)| candidate_of(&state, paths, id, sess))
                .collect();
        } else {
            target = matches.into_iter().next();
        }
    } else if let Some(cwd_val) = get_prop(args, "cwd").filter(|v| js_truthy(v)) {
        let wanted_cwd = resolve_path(&crate::js::js_string(cwd_val))
            .to_string_lossy()
            .to_string();
        let matches: Vec<(String, Session)> = active_sessions(&state, now)
            .into_iter()
            .filter(|(id, sess)| session_matches_cwd(paths, id, sess, &wanted_cwd))
            .collect();
        if matches.is_empty() {
            return Err(Error::new(format!(
                "cwd 没有匹配到活动会话：{wanted_cwd}。请传本窗口 session_id 或 goal_id，或确认项目目录正确。"
            )));
        }
        if matches.len() > 1 {
            ambiguous = true;
            candidates = matches
                .iter()
                .map(|(id, sess)| candidate_of(&state, paths, id, sess))
                .collect();
        } else {
            target = matches.into_iter().next();
        }
    } else {
        let active = active_sessions(&state, now);
        if active.len() > 1 {
            ambiguous = true;
            candidates = active
                .iter()
                .map(|(id, sess)| candidate_of(&state, paths, id, sess))
                .collect();
        } else if active.len() == 1 {
            target = active.into_iter().next();
        } else {
            target = get_current_session(&state);
        }
    }

    if ambiguous {
        let mut map = Map::new();
        map.insert("healthy".into(), Value::Null);
        map.insert("status".into(), Value::String("ambiguous".into()));
        map.insert("session_id".into(), Value::Null);
        map.insert(
            "goal_id".into(),
            wanted_goal
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert("measured".into(), Value::Null);
        map.insert("ambiguous".into(), Value::Bool(true));
        map.insert("candidates".into(), Value::Array(candidates));
        map.insert(
            "threshold".into(),
            crate::measure::js_num_value(cfg.threshold),
        );
        map.insert(
            "enforce".into(),
            Value::String(cfg.enforce.as_str().to_string()),
        );
        map.insert(
            "hint".into(),
            Value::String("有多个候选会话；为避免串目标，本次不在顶层选中会话，也不读取任何候选的测量值。候选列表只用于识别；请按 goal_id/goal_title 判断，再用本窗口 session_id 或唯一 goal_id 重新查询。".into()),
        );
        map.insert("continuation".into(), Value::Null);
        map.insert("risk_consent".into(), Value::Null);
        map.insert("boss_requirements".into(), Value::Null);
        return Ok(Value::Object(map));
    }

    let Some((target_id, target_sess)) = target else {
        let mut map = Map::new();
        map.insert("healthy".into(), Value::Null);
        map.insert("status".into(), Value::String("no_session".into()));
        map.insert("risk_consent".into(), Value::Null);
        map.insert(
            "threshold".into(),
            crate::measure::js_num_value(cfg.threshold),
        );
        map.insert(
            "enforce".into(),
            Value::String(cfg.enforce.as_str().to_string()),
        );
        map.insert(
            "note".into(),
            Value::String("暂无已注册的活动会话（钩子尚未上报）。".into()),
        );
        map.insert("continuation".into(), Value::Null);
        map.insert("boss_requirements".into(), Value::Null);
        return Ok(Value::Object(map));
    };

    let disk_cwd = resolve_session_cwd(paths, &target_id);
    let cwd = session_cwd_of(paths, &target_id, &target_sess);
    let measure_input = target_sess
        .measure
        .as_ref()
        .map(|m| Value::Object(m.clone()));
    let m = measure_session(paths, &target_id, &cfg, measure_input.as_ref(), now_ms());
    if let Some(m) = &m
        && let Value::Object(cache_map) = m.cache.to_value()
    {
        update_state(
            paths,
            &UpdateOptions {
                timeout_ms: None,
                required: false,
            },
            |s| {
                if let Some(sess) = s.sessions.get_mut(&target_id) {
                    sess.measure = Some(cache_map.clone());
                }
            },
        )?;
    }

    reconcile_session_subagents(paths, &mut state, &target_id, now_ms())?;
    let sess = state
        .sessions
        .get(&target_id)
        .cloned()
        .unwrap_or(target_sess.clone());
    let project_on = match &cwd {
        Some(c) => project_enabled(c, &cfg),
        None => false,
    };
    let subagents_running: Vec<String> =
        running_subagents(paths, &target_id, Some(&sess), now_ms())
            .into_iter()
            .map(|marker| marker.agent_id)
            .collect();

    let measure_invalid = matches!(&m, Some(mm) if !mm.fresh);
    let stale_age_human = match &m {
        Some(mm) => match mm.age_ms {
            Some(age) => format!("{}s", (age / 1000.0).round() as i64),
            None => "未知".to_string(),
        },
        None => "未知".to_string(),
    };

    let mut status = "healthy".to_string();
    let mut healthy: Option<bool> = None;
    let mut hint = "上下文健康。".to_string();

    if sess.status == crate::state::SessionStatus::HandedOff {
        status = "handed_off".to_string();
        hint = "本窗口已交班，请勿重复交班；继续任务请在新窗口操作。若用户又在本窗口说话，本窗口会被复活为 active。".to_string();
    } else if sess.status == crate::state::SessionStatus::Ended {
        status = "ended".to_string();
        hint = "本会话已结束；如需继续，请新建/恢复会话。".to_string();
    } else if let Some(mm) = &m
        && measure_invalid
    {
        status = if mm.session_busy {
            "stale_busy".to_string()
        } else {
            "stale".to_string()
        };
        healthy = None;
        let tokens = format_js_number(mm.tokens);
        let pct_part = match mm.pct {
            Some(p) => format!("，约 {}%", format_js_number(p)),
            None => String::new(),
        };
        let limit_secs = ((mm.fresh_window_ms.max(0.0)) / 1000.0).round() as i64;
        let tail = if mm.session_busy {
            let llm_iso = match mm.latest_llm_at {
                Some(t) => iso8601_utc_ms(t as i64),
                None => "未知".to_string(),
            };
            format!(
                "会话仍在推进（wire 最新 LLM 事件 {llm_iso}，来源 {}），说明测量链路没有跟上：请先收拢产物并按灯塔协议交班，不要继续加长本窗口。",
                source_or_unknown(mm)
            )
        } else {
            "当前没有检测到新的 LLM 推进（会话可能只是空闲）；下次模型响应后会自动重新测量。"
                .to_string()
        };
        hint = format!(
            "测量已过期：上次测量于 {stale_age_human} 前（tokens={tokens}{pct_part}；时限 {limit_secs}s）。这个数字只能当“上次已知值”，不能当作当前健康状态。{tail}"
        );
    } else if m.is_none() {
        status = "unknown".to_string();
        hint = "无法测量（wire.jsonl 不存在或没有 token 计数事件）。请确认会话已产生 LLM 调用；不要把它当作“健康”。".to_string();
    } else if let Some(mm) = m.as_ref().filter(|mm| !mm.limit_known) {
        status = "unknown_limit".to_string();
        let model = match &mm.model {
            Some(s) if !s.is_empty() => s.clone(),
            _ => "未知".to_string(),
        };
        hint = format!(
            "无法确认模型上限（modelAlias={model}），已测 tokens={}。为避免误报，不按百分比告警。请设置 config.json 的 model_limit，或检查 config.toml 是否包含该模型。",
            format_js_number(mm.tokens)
        );
    } else if let Some(mm) = m.as_ref() {
        let unhealthy = mm
            .pct
            .map(|pct| pct >= cfg.threshold * 100.0)
            .unwrap_or(false);
        if unhealthy {
            status = "unhealthy".to_string();
            healthy = Some(false);
            hint = "上下文不健康：请按灯塔协议执行主动交班（先更新接手必读.md，再调用 request_window_switch 并带上本窗口 session_id）。".to_string();
        } else {
            healthy = Some(true);
            hint = format!(
                "上下文健康（测量来源 {}，年龄 {stale_age_human}）。",
                source_or_unknown(mm)
            );
        }
    }

    let skip_until_val = sess.get_extra("skip_until");
    if let Some(v) = skip_until_val
        && js_truthy(v)
    {
        let skip_ms = crate::js::js_number(v);
        if skip_ms.is_finite() && skip_ms > now_ms() as f64 {
            hint.push_str(&format!(
                " 用户已叫停换窗，提醒暂停至 {}。",
                iso8601_utc_ms(skip_ms as i64)
            ));
        }
    }
    if !subagents_running.is_empty() {
        hint.push_str(&format!(
            " 注意：本会话有子代理正在运行或刚刚活跃（{}），子代理回合不会触发换窗提醒；真正交班（request_window_switch）仍会被拒绝，暂停提醒（defer_handoff）与登记老板原话持续指令（record_continuation_directive）仍可调用；默认主窗口应结束本回合或用 TaskOutput 等子代理完成（老板批准并行除外），已完成的回合会按终止证据自动回收，证据不足或仍在运行时保持阻断。",
            subagents_running.join("、")
        ));
    }
    if !project_on {
        let excluded = match &cwd {
            Some(c) => project_excluded(c, &cfg),
            None => None,
        };
        match excluded {
            Some(path) => hint.push_str(&format!(
                " 当前目录已被 excluded_paths（{}）明确排除，助手不会主动提醒或拦截；普通项目无需档案、enabled 或 init。",
                path.to_string_lossy()
            )),
            None => hint.push_str(
                " 当前目录已被 .lighthouse/disabled明确排除，助手不会主动提醒或拦截；普通项目无需档案、enabled 或 init。",
            ),
        }
    }

    let goal = goal_for_session(&state, &target_id);
    let goal_value = serde_json::to_value(&goal).unwrap_or(Value::Null);

    let mut map = Map::new();
    map.insert("session_id".into(), Value::String(target_id.clone()));
    map.insert(
        "cwd".into(),
        cwd.clone().map(Value::String).unwrap_or(Value::Null),
    );
    map.insert(
        "cwd_source".into(),
        if disk_cwd.is_some() {
            Value::String("disk".into())
        } else {
            truthy_or_null(target_sess.get_extra("cwd_source"))
        },
    );
    map.insert("cwd_trusted".into(), Value::Bool(disk_cwd.is_some()));
    map.insert(
        "cwd_hint".into(),
        truthy_or_null(target_sess.get_extra("cwd_hint")),
    );
    map.insert("project_enabled".into(), Value::Bool(project_on));
    map.insert(
        "project_root".into(),
        match &cwd {
            Some(c) => find_project_root(c)
                .map(|root| Value::String(root.to_string_lossy().to_string()))
                .unwrap_or(Value::Null),
            None => Value::Null,
        },
    );
    map.insert("goal".into(), goal_value);
    map.insert("status".into(), Value::String(status));
    map.insert(
        "measured".into(),
        m.as_ref().map(strip_measure).unwrap_or(Value::Null),
    );
    map.insert(
        "measurement".into(),
        m.as_ref().map(measurement_view).unwrap_or(Value::Null),
    );
    map.insert(
        "threshold".into(),
        crate::measure::js_num_value(cfg.threshold),
    );
    map.insert(
        "healthy".into(),
        healthy.map(Value::Bool).unwrap_or(Value::Null),
    );
    map.insert("ambiguous".into(), Value::Bool(false));
    map.insert("candidates".into(), Value::Array(Vec::new()));
    map.insert(
        "subagents_running".into(),
        Value::Array(subagents_running.into_iter().map(Value::String).collect()),
    );
    map.insert("alerts".into(), Value::Object(sess.alerts.fields.clone()));
    map.insert(
        "skip_until".into(),
        match sess.get_extra("skip_until") {
            Some(v) if js_truthy(v) => v.clone(),
            _ => Value::from(0),
        },
    );
    map.insert(
        "skip_reason".into(),
        truthy_or_null(sess.get_extra("skip_reason")),
    );
    map.insert(
        "enforce".into(),
        Value::String(cfg.enforce.as_str().to_string()),
    );
    map.insert("hint".into(), Value::String(hint));
    let continuation_val = if !cfg.continuation_enabled {
        Value::Null
    } else {
        let gid = sess
            .goal_id()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| goal.get("id").and_then(Value::as_str).map(str::to_string));
        match gid {
            Some(k) => {
                let grec = state.goals.get(&k);
                let goal_status = grec.and_then(|g| g.get("status")).and_then(Value::as_str);
                let root = cwd.as_deref().and_then(find_project_root);
                let ap = grec
                    .and_then(|g| g.get("archive_path"))
                    .and_then(Value::as_str)
                    .or_else(|| goal.get("archive_path").and_then(Value::as_str));
                let wl = crate::continuation::goal_work_line_from_archive(root.as_deref(), ap);
                crate::continuation::continuation_block(
                    grec.and_then(|g| g.get("continuation")),
                    grec.is_some(),
                    &k,
                    goal_status,
                    wl.as_deref(),
                    true,
                )
            }
            None => Value::Null,
        }
    };
    map.insert("continuation".into(), continuation_val);
    let rc_goal_id = goal
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let rc_summary = crate::risk_consent::risk_consent_summary(
        state
            .goals
            .get(&rc_goal_id)
            .and_then(|g| g.get("risk_consent")),
        &rc_goal_id,
        now_ms(),
        crate::risk_consent::goal_is_completed(&state, &rc_goal_id),
    );
    map.insert("risk_consent".into(), rc_summary);
    let boss_req_json = crate::governance::boss_reqs::boss_requirements_status_json(
        &state,
        paths,
        &target_id,
        &rc_goal_id,
        now_ms(),
        cfg.governance_enabled && cfg.boss_requirement_guard_enabled(),
    );
    map.insert("boss_requirements".into(), boss_req_json);
    Ok(Value::Object(map))
}
