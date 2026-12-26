//! `request_window_switch` (mcp-server.mjs:737-1349): L04 implements the full
//! `launch=none` path (dry-run and formal); L06 wires the `launch=api` path (preflight,
//! launch, rollback chain, response); L07 wires the real clipboard decision
//! (`LIGHTHOUSE_NO_CLIPBOARD=1` or `setClipboard`) and the `launch=cli` window launch.

use std::path::Path;

use serde_json::{Map, Value};

use crate::api::{
    ApiError, DEFAULT_LAUNCH_RETRY_DELAY_MS, FetchSessionInfoOptions, LaunchOptions,
    PreflightOptions, PreflightResult, ServerInstance, fetch_session_info, find_server_instance,
    launch_kimi_session, preflight_kimi_session,
};
use crate::archive::{ArchiveMeasurement, SizeGrade, measure_archive};
use crate::caller::{
    CallerMatcher, assert_main_caller, commit_caller_proof_in_lock, release_caller_proof_in_lock,
};
use crate::cli_launch::launch_kimi_window_with;
use crate::clipboard::set_clipboard_with;
use crate::config::{Launch, load_config};
use crate::error::{Error, Result};
use crate::goal::{can_migrate_goal_to_nested_root, goal_for_session, resolve_goal_archive};
use crate::js::{js_string, js_truthy, slice_utf16, utf16_len};
use crate::lock::{UpdateOptions, update_state_try};
use crate::log::log;
use crate::paths::{
    HANDOFF_FILENAME, Paths, default_goal_id, find_project_root, join_node_path, path_within,
    project_enabled, resolve_path,
};
use crate::process::{Platform, Runner};
use crate::register::register_session;
use crate::relay::{
    ContinuationSwitchCtx, RelayPackage, RelayPackageInput, build_relay_package,
    build_relay_package_with_continuation, read_relay_context,
};
use crate::relay_record::{
    ConsumeFileOptions, RelayRecordOptions, UpdateRelayRecord, new_handoff_id, write_consume_file,
    write_relay_record,
};
use crate::sessions::resolve_session_cwd;
use crate::state::{Goal, Handoff, SessionStatus, load_state};
use crate::state_v4::{
    HeadResolution, capsule_status_view, finalized_activation_status, goal_head,
    handoff_generation, last_user_prompt_at_of, positive_int, prompt_revision_for,
    revived_same_goal, validate_state_manifest,
};
use crate::time_util::now_ms;

use super::support::{
    get_prop, prop_trimmed, prop_trimmed_or_none, prop_truthy_string, require_project_dir,
    resolve_target_session, same_path, template_string, truthy_number_or_zero, truthy_or_null,
    update_relay_record_safely, upsert_goal_for_request,
};

const MAX_HANDOFF_PROMPT: usize = 20000;
const HANDOFF_WARN_CHARS: usize = 8000;
const MAX_FINAL_PROMPT: usize = 80000;
const RELAY_BUDGET_OK: usize = 8000;
const CONFLICT_WINDOW_MS: f64 = 15.0 * 60.0 * 1000.0;

#[derive(Clone, Debug)]
struct SupersededHead {
    id: String,
    prev_superseded_by: Option<Value>,
    prev_superseded_at: Option<Value>,
}

#[derive(Clone, Debug)]
struct PrevSnapshot {
    caller_call_id: String,
    prev_status: SessionStatus,
    prev_current: Option<String>,
    prev_handoff_owner: Value,
    prev_session_goal: Map<String, Value>,
    prev_goal: Option<Goal>,
    reserved_goal: Goal,
    superseded_head: Option<SupersededHead>,
}

/// Clear a restored goal head that points at a handoff which is already `failed` (double
/// failure reverse rollback must not resurrect a failed generation as head).
fn scrub_failed_head(goal: &mut Goal, handoffs: &[Handoff]) {
    let Some(current) = goal
        .get("current_handoff_id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let is_failed = handoffs.iter().any(|h| {
        h.get("id").and_then(Value::as_str) == Some(current.as_str())
            && h.get("status").and_then(Value::as_str) == Some("failed")
    });
    if is_failed {
        goal.fields.insert("current_handoff_id".into(), Value::Null);
        goal.fields.insert("current_generation".into(), Value::Null);
        goal.fields.insert("head_revision".into(), Value::from(0));
    }
}

#[derive(Clone, Debug)]
struct RollbackOptions {
    launch_outcome: String,
    preserve_goal: bool,
    partial_session_id: Option<String>,
}

impl Default for RollbackOptions {
    fn default() -> Self {
        Self {
            launch_outcome: "not_created".to_string(),
            preserve_goal: false,
            partial_session_id: None,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
struct RollbackOutcome {
    source_goal_restored: bool,
    goal_restored: bool,
}

fn parse_restore_status(raw: &str) -> SessionStatus {
    match raw {
        "handed_off" => SessionStatus::HandedOff,
        "ended" => SessionStatus::Ended,
        _ => SessionStatus::Active,
    }
}

fn rollback(
    paths: &Paths,
    handoff_id: &str,
    cur_id: &str,
    goal_id: &str,
    prev: &PrevSnapshot,
    cause: &str,
    opts: &RollbackOptions,
) -> Result<RollbackOutcome> {
    let outcome = update_state_try(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| -> Result<RollbackOutcome> {
            let mut source_goal_restored = false;
            let mut goal_restored = false;
            let reserved_session_goal: [(&str, Value); 4] = [
                ("goal_id", Value::String(goal_id.to_string())),
                (
                    "goal_title",
                    truthy_or_null(prev.reserved_goal.get("title")),
                ),
                (
                    "goal_objective",
                    truthy_or_null(prev.reserved_goal.get("objective")),
                ),
                (
                    "goal_archive",
                    truthy_or_null(prev.reserved_goal.get("archive_path")),
                ),
            ];
            let mut restore_goal: Map<String, Value> = prev.prev_session_goal.clone();
            let mut restore_owner: Value = prev.prev_handoff_owner.clone();
            let mut restore_status: String = prev.prev_status.as_str().to_string();
            let mut previous_owner_id: Option<String> = match &prev.prev_handoff_owner {
                Value::String(v) if !v.is_empty() => Some(v.clone()),
                _ => None,
            };
            let mut chain_valid = true;
            let mut visited: Vec<String> = vec![handoff_id.to_string()];
            while let Some(owner_id) = previous_owner_id.clone() {
                if visited.contains(&owner_id) {
                    chain_valid = false;
                    break;
                }
                visited.push(owner_id.clone());
                let Some(previous) = s
                    .handoffs
                    .iter()
                    .find(|h| h.get("id").and_then(Value::as_str) == Some(owner_id.as_str()))
                else {
                    chain_valid = false;
                    break;
                };
                let previous_failed =
                    previous.get("status").and_then(Value::as_str) == Some("failed");
                let manual_adoption = previous.get("manual_adoption").is_some_and(js_truthy);
                if !previous_failed || manual_adoption {
                    break;
                }
                let Some(rollback_source) =
                    previous.get("rollback_source").filter(|v| js_truthy(v))
                else {
                    chain_valid = false;
                    break;
                };
                restore_goal = match rollback_source {
                    Value::Object(map) => map.clone(),
                    _ => Map::new(),
                };
                restore_owner = truthy_or_null(previous.get("rollback_owner"));
                if let Some(status) = previous.get("rollback_status").filter(|v| js_truthy(v)) {
                    restore_status = js_string(status);
                }
                previous_owner_id = previous
                    .get("rollback_owner")
                    .filter(|v| js_truthy(v))
                    .map(js_string);
            }
            if let Some(sess) = s.sessions.get_mut(cur_id) {
                let owns_handoff =
                    sess.get_extra("handoff_owner").and_then(Value::as_str) == Some(handoff_id);
                if owns_handoff && chain_valid && sess.status == SessionStatus::HandedOff {
                    sess.status = parse_restore_status(&restore_status);
                }
                let unchanged = owns_handoff
                    && chain_valid
                    && reserved_session_goal
                        .iter()
                        .all(|(key, value)| truthy_or_null(sess.get_extra(key)) == *value);
                if unchanged {
                    for (key, value) in &restore_goal {
                        sess.set_extra(key, value.clone());
                    }
                    source_goal_restored = true;
                }
                if owns_handoff && chain_valid {
                    if js_truthy(&restore_owner) {
                        sess.set_extra("handoff_owner", restore_owner.clone());
                    } else {
                        sess.extra.remove("handoff_owner");
                    }
                }
            }
            if let Some(rec) = s
                .handoffs
                .iter_mut()
                .find(|h| h.get("id").and_then(Value::as_str) == Some(handoff_id))
            {
                rec.fields
                    .insert("status".into(), Value::String("failed".into()));
                rec.fields
                    .insert("error".into(), Value::String(cause.to_string()));
                rec.fields.insert("failed_at".into(), Value::from(now_ms()));
                rec.fields.insert(
                    "launch_outcome".into(),
                    Value::String(opts.launch_outcome.clone()),
                );
                if let Some(partial) = &opts.partial_session_id
                    && !partial.is_empty()
                {
                    rec.fields
                        .insert("to".into(), Value::String(partial.clone()));
                }
            }
            let current_is_head = s
                .goals
                .get(goal_id)
                .and_then(|g| g.get("current_handoff_id"))
                .and_then(Value::as_str)
                == Some(handoff_id);
            let goal_fields = [
                "project_root",
                "title",
                "objective",
                "archive_path",
                "last_session_id",
                "generation",
                "current_handoff_id",
                "current_generation",
                "head_revision",
            ];
            let goal_unchanged = match s.goals.get(goal_id) {
                Some(current) => goal_fields.iter().all(|key| {
                    truthy_or_null(current.get(key)) == truthy_or_null(prev.reserved_goal.get(key))
                }),
                None => false,
            };
            if !opts.preserve_goal && current_is_head && goal_unchanged && chain_valid {
                let other_refs = s.sessions.iter().any(|(id, other)| {
                    id != cur_id
                        && other.get_extra("goal_id").and_then(Value::as_str) == Some(goal_id)
                });
                let other_receivers = s.handoffs.iter().any(|h| {
                    h.get("id").and_then(Value::as_str) != Some(handoff_id)
                        && h.get("goal_id").and_then(Value::as_str) == Some(goal_id)
                        && h.get("to").is_some_and(js_truthy)
                });
                if !other_refs && !other_receivers {
                    match &prev.prev_goal {
                        Some(previous_goal) => {
                            let mut restored = previous_goal.clone();
                            scrub_failed_head(&mut restored, &s.handoffs);
                            s.goals.insert(goal_id.to_string(), restored);
                        }
                        None => {
                            s.goals.remove(goal_id);
                        }
                    }
                    goal_restored = true;
                }
            }
            if current_is_head
                && chain_valid
                && let Some(old_head) = &prev.superseded_head
                && let Some(rec) = s
                    .handoffs
                    .iter_mut()
                    .find(|h| h.get("id").and_then(Value::as_str) == Some(old_head.id.as_str()))
                && rec.get("superseded_by").and_then(Value::as_str) == Some(handoff_id)
            {
                match &old_head.prev_superseded_by {
                    Some(v) => {
                        rec.fields.insert("superseded_by".into(), v.clone());
                    }
                    None => {
                        rec.fields.remove("superseded_by");
                    }
                }
                match &old_head.prev_superseded_at {
                    Some(v) => {
                        rec.fields.insert("superseded_at".into(), v.clone());
                    }
                    None => {
                        rec.fields.remove("superseded_at");
                    }
                }
            }
            if s.current.is_none()
                && let Some(prev_current) = prev
                    .prev_current
                    .as_deref()
                    .filter(|current| !current.is_empty())
                && let Some(sess) = s.sessions.get(prev_current)
                && sess.status == SessionStatus::Active
            {
                s.current = Some(prev_current.to_string());
            }
            release_caller_proof_in_lock(s, cur_id, &prev.caller_call_id);
            Ok(RollbackOutcome {
                source_goal_restored,
                goal_restored,
            })
        },
    )?;
    Ok(outcome.unwrap_or(RollbackOutcome {
        source_goal_restored: false,
        goal_restored: false,
    }))
}

fn rollback_safely(
    paths: &Paths,
    handoff_id: &str,
    cur_id: &str,
    goal_id: &str,
    prev: &PrevSnapshot,
    cause: &str,
    opts: &RollbackOptions,
) -> (Option<RollbackOutcome>, Option<String>) {
    match rollback(paths, handoff_id, cur_id, goal_id, prev, cause, opts) {
        Ok(result) => (Some(result), None),
        Err(err) => {
            let message = err.message().to_string();
            log(
                paths,
                &format!("window switch rollback failed: {} {}", handoff_id, message),
            );
            (None, Some(message))
        }
    }
}

fn parse_continue_authorization(args: &Value) -> Result<(bool, Option<String>)> {
    let flag = match get_prop(args, "user_message_authorizes_continue") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(Error::new(
                "user_message_authorizes_continue 必须是布尔类型（boolean）",
            ));
        }
    };
    let quote = match get_prop(args, "user_continue_quote") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if utf16_len(s) > 500 {
                return Err(Error::new("user_continue_quote 过长（>500 字）"));
            }
            Some(s.clone())
        }
        Some(_) => return Err(Error::new("user_continue_quote 必须是字符串")),
    };
    if flag {
        match quote.as_deref() {
            Some(q) if !crate::js::js_trim(q).is_empty() => {}
            _ => {
                return Err(Error::new(
                    "user_message_authorizes_continue=true 时 user_continue_quote 必填且非空（≤500 字）",
                ));
            }
        }
    }
    Ok((flag, quote))
}

fn relay_package_json(
    goal_id: &str,
    handoff_id: &str,
    pkg: &RelayPackage,
    warnings: Vec<String>,
    size_report: &ArchiveMeasurement,
    resume_decision: &Value,
) -> Value {
    let mut rp = Map::new();
    rp.insert("goal_id".into(), Value::String(goal_id.to_string()));
    rp.insert("handoff_id".into(), Value::String(handoff_id.to_string()));
    rp.insert(
        "capabilities".into(),
        if pkg.capabilities.is_empty() {
            Value::Null
        } else {
            Value::String(pkg.capabilities.clone())
        },
    );
    rp.insert(
        "user_directives".into(),
        if pkg.user_directives.is_empty() {
            Value::Null
        } else {
            Value::String(pkg.user_directives.clone())
        },
    );
    rp.insert("work_line".into(), Value::String(pkg.work_line.clone()));
    rp.insert("work_line_known".into(), Value::Bool(pkg.work_line_known));
    rp.insert(
        "handoff_intent".into(),
        Value::String(pkg.handoff_intent.clone()),
    );
    rp.insert(
        "handoff_intent_known".into(),
        Value::Bool(pkg.handoff_intent_known),
    );
    rp.insert("must_await_user".into(), Value::Bool(pkg.must_await_user));
    rp.insert(
        "warnings".into(),
        Value::Array(warnings.into_iter().map(Value::String).collect()),
    );
    rp.insert(
        "size_report".into(),
        serde_json::to_value(size_report).unwrap_or(Value::Null),
    );
    rp.insert("resume_decision".into(), resume_decision.clone());
    Value::Object(rp)
}

fn sorted_unique(warnings: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for warning in warnings {
        if !out.contains(warning) {
            out.push(warning.clone());
        }
    }
    out
}

/// `process.env.LIGHTHOUSE_NO_CLIPBOARD === '1' ? false : lib.setClipboard(finalPrompt)`.
fn clipboard_decision(paths: &Paths, runtime: &SwitchRuntime<'_>, text: &str) -> bool {
    if runtime.clipboard_disabled {
        false
    } else {
        set_clipboard_with(
            paths,
            runtime.platform,
            runtime.clip_command,
            runtime.runner,
            text,
        )
    }
}

/// `clipOk ? '提示词已写入剪贴板' : \`提示词未写入剪贴板，请读取审计记录${recordFile ? \`：${recordFile}\` : ''}\``.
fn clipboard_note(clip_ok: bool, record_file: &str) -> String {
    if clip_ok {
        "提示词已写入剪贴板".to_string()
    } else if record_file.is_empty() {
        "提示词未写入剪贴板，请读取审计记录".to_string()
    } else {
        format!("提示词未写入剪贴板，请读取审计记录：{record_file}")
    }
}

/// `recovery.error ? … : recovery.result.sourceGoalRestored ? … : …` (mcp-server.mjs:1206-1210).
fn recovery_note(recovery: &(Option<RollbackOutcome>, Option<String>)) -> String {
    match &recovery.1 {
        Some(error) => format!("来源会话回滚失败：{error}"),
        None => match &recovery.0 {
            Some(result) if result.source_goal_restored => "来源会话身份与状态已恢复".to_string(),
            _ => "来源会话状态已恢复；目标字段存在后续变更，未覆盖".to_string(),
        },
    }
}

/// Clipboard and window-launch knobs for `tool_request_window_switch_with`. Production reads
/// them from the environment (`SwitchRuntime::production`); tests inject a fake runner and a
/// disabled clipboard so nothing touches the real clipboard or opens real windows.
pub struct SwitchRuntime<'a> {
    pub platform: Platform,
    pub runner: &'a dyn Runner,
    pub clip_command: &'a str,
    pub clipboard_disabled: bool,
}

impl SwitchRuntime<'static> {
    pub fn production() -> Self {
        Self {
            platform: Platform::current(),
            runner: &crate::process::SYSTEM_RUNNER,
            clip_command: "clip.exe",
            clipboard_disabled: std::env::var("LIGHTHOUSE_NO_CLIPBOARD")
                .map(|v| v == "1")
                .unwrap_or(false),
        }
    }
}

/// `toolRequestWindowSwitch(args)` (mcp-server.mjs:737-1349) with production runtime.
pub fn tool_request_window_switch(paths: &Paths, args: &Value) -> Result<Value> {
    tool_request_window_switch_with(paths, args, &SwitchRuntime::production())
}

/// R13 boss requirement handoff gate (read-only wire view + actual goal archive text):
/// rejects `unreviewed` items, and requires every open `task` / `await_user` `[req_id]` marker in BOTH
/// the goal archive and the caller-supplied `args.handoff_prompt`. Runs identically for `dry_run`.
fn check_boss_requirements_before_switch(
    paths: &Paths,
    state: &crate::state::State,
    session_id: &str,
    goal_id: &str,
    goal_archive_path: &str,
    args: &Value,
) -> Result<()> {
    use crate::governance::boss_reqs::{
        awaiting_user_entries, boss_reqs_view, open_task_entries, unreviewed_entries,
    };
    let entries = boss_reqs_view(state, paths, session_id, goal_id, now_ms());
    let unrev = unreviewed_entries(&entries);
    if !unrev.is_empty() {
        let listed: Vec<String> = unrev
            .iter()
            .take(8)
            .map(|e| {
                format!(
                    "[{}] {}",
                    e.get("req_id").and_then(Value::as_str).unwrap_or(""),
                    e.get("preview").and_then(Value::as_str).unwrap_or("")
                )
            })
            .collect();
        let more = if unrev.len() > 8 {
            format!(" …另有 {} 条", unrev.len() - 8)
        } else {
            String::new()
        };
        return Err(Error::new(format!(
            "交接被拒绝（老板需求账本）：还有 {} 条老板真实输入尚未核实分类（unreviewed）：{}{}。请先用 record_task_induction（带 requirement_updates 与 session_id，以及 schema 必填归纳空数组）逐条核实为 task/answered/excluded/await_user 后再交班。",
            unrev.len(),
            listed.join("；"),
            more
        )));
    }
    let open_tasks = open_task_entries(&entries);
    let awaiting = awaiting_user_entries(&entries);
    if open_tasks.is_empty() && awaiting.is_empty() {
        return Ok(());
    }
    let archive_text = std::fs::read_to_string(goal_archive_path).map_err(|e| {
        Error::new(format!(
            "交接被拒绝（老板需求账本）：无法读取目标档案 {goal_archive_path}（{e}）。请先补建目标档案并写入『下一步』（或『待拍板』）后再交班，不静默跳过需求核对。"
        ))
    })?;
    let raw_prompt = args
        .get("handoff_prompt")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut missing: Vec<String> = Vec::new();
    for e in open_tasks.iter().chain(awaiting.iter()) {
        let rid = e.get("req_id").and_then(Value::as_str).unwrap_or("");
        let marker = format!("[{rid}]");
        let prev = e.get("preview").and_then(Value::as_str).unwrap_or("");
        let in_archive = archive_text.contains(&marker);
        let in_prompt = raw_prompt.contains(&marker);
        if !in_archive || !in_prompt {
            let where_missing = match (in_archive, in_prompt) {
                (false, false) => "档案与 handoff_prompt 均缺",
                (false, true) => "档案缺",
                (true, false) => "handoff_prompt 缺",
                (true, true) => "",
            };
            missing.push(format!("{marker}（{where_missing}；preview={prev}）"));
        }
    }
    if !missing.is_empty() {
        return Err(Error::new(format!(
            "交接被拒绝（老板需求账本）：以下未闭环 task/await_user 条目的 marker 必须同时出现在目标档案与 handoff_prompt 中。缺失条目：{}。目标档案绝对路径：{}。请把 marker 写入档案『下一步』（或『待拍板』）对应条目及 handoff_prompt 后重试；已完成项先用 record_task_induction(requirement_updates=...) 凭真实非空 evidence_paths 标 done。",
            missing.join("；"),
            goal_archive_path
        )));
    }
    Ok(())
}

/// `toolRequestWindowSwitch(args)` with an injected runtime (see `SwitchRuntime`).
pub fn tool_request_window_switch_with(
    paths: &Paths,
    args: &Value,
    runtime: &SwitchRuntime<'_>,
) -> Result<Value> {
    let prompt = prop_trimmed(args, "handoff_prompt");
    let dry_run = get_prop(args, "dry_run").map(js_truthy).unwrap_or(false);
    let wanted_id = prop_trimmed_or_none(args, "session_id");
    let allow_missing = get_prop(args, "allow_missing_context")
        .map(js_truthy)
        .unwrap_or(false);
    let allow_oversize = get_prop(args, "allow_oversize")
        .map(js_truthy)
        .unwrap_or(false);
    let handoff_id = new_handoff_id(now_ms());

    if prompt.is_empty() {
        return Err(Error::new(
            "handoff_prompt 不能为空：请传入要在新窗口执行的完整交接提示词。",
        ));
    }
    let prompt_len = utf16_len(&prompt);
    if prompt_len > MAX_HANDOFF_PROMPT {
        return Err(Error::new(format!(
            "handoff_prompt 过长（>{MAX_HANDOFF_PROMPT} 字符，2.3 上限），请精简；完整细节应写入接手必读.md 或单独的任务文件，接力包只留结论、路径与禁止事项。（这是防失控硬上限，allow_oversize 也不能绕过；请先拆分或瘦身。）"
        )));
    }
    let relay_size_warn: Option<String> = if prompt_len > HANDOFF_WARN_CHARS {
        Some(format!(
            "接力包 {prompt_len} 字符已超建议值 {HANDOFF_WARN_CHARS}（预算 ≤{RELAY_BUDGET_OK}）：细节请移入档案或任务文件，交接词只留结论、路径、禁止事项。"
        ))
    } else {
        None
    };
    let (um_flag, um_quote) = parse_continue_authorization(args)?;
    let cfg = load_config(paths)?;
    let launch_mode = cfg.launch;

    let mut state = load_state(paths)?;
    let wanted_value = match &wanted_id {
        Some(id) => Value::String(id.clone()),
        None => Value::Null,
    };
    let (cur_id, cur) = resolve_target_session(&state, Some(&wanted_value))?;
    if cur.status == SessionStatus::HandedOff {
        return Err(Error::new(format!(
            "会话 {cur_id} 已交班，请勿重复切换。若用户又在本窗口说话，请先发一条消息让本窗口复活。"
        )));
    }
    if cur.status == SessionStatus::Ended {
        return Err(Error::new(format!(
            "会话 {cur_id} 已结束，无法交班。请从新窗口继续。"
        )));
    }

    let caller_matcher = CallerMatcher::Switch {
        session_id: cur_id.clone(),
        prompt: prompt.clone(),
        dry_run,
    };
    let caller = assert_main_caller(paths, &mut state, &cur_id, "交班", &caller_matcher)?;

    let mut session_info: Option<Value> = None;
    let mut pinned_instance: Option<ServerInstance> = None;
    let mut api_preflight: Option<PreflightResult> = None;
    let cwd_option: Option<String> = if launch_mode == Launch::Api {
        let now = now_ms();
        pinned_instance = find_server_instance(paths, now);
        match fetch_session_info(
            paths,
            &cur_id,
            &FetchSessionInfoOptions {
                try_all: false,
                instance: pinned_instance.as_ref(),
                timeout_ms: None,
            },
            now,
        ) {
            Ok(value) => session_info = Some(value),
            Err(err) => {
                session_info = None;
                log(
                    paths,
                    &format!(
                        "window switch source-info preflight deferred: {} {}",
                        cur_id,
                        err.message()
                    ),
                );
            }
        }
        let from_info = session_info.as_ref().and_then(|info| {
            if let Some(meta_cwd) = info
                .get("metadata")
                .and_then(|metadata| metadata.get("cwd"))
                .filter(|v| js_truthy(v))
            {
                return Some(js_string(meta_cwd));
            }
            info.get("cwd").filter(|v| js_truthy(v)).map(js_string)
        });
        from_info.or_else(|| resolve_session_cwd(paths, &cur_id))
    } else {
        resolve_session_cwd(paths, &cur_id)
    };
    let Some(cwd) = cwd_option else {
        return Err(Error::new(format!(
            "拿不到会话 {cur_id} 的真实项目目录（服务端 metadata 与磁盘 state.json 均不可用），已拒绝启动（fail-closed）。不会回退到钩子事件里的 cwd（它可能是客户端安装目录）。"
        )));
    };
    require_project_dir(Some(&cwd))?;
    if !project_enabled(&cwd, &cfg) {
        return Err(Error::new(
            "拒绝交班：当前目录被 .lighthouse/disabled 或 excluded_paths 明确排除。请先由用户解除排除；无档案、无 enabled 的普通项目不需要 init，可直接交班。",
        ));
    }
    if launch_mode == Launch::Api && dry_run {
        let session_state = state
            .sessions
            .get(&cur_id)
            .and_then(|sess| serde_json::to_value(sess).ok());
        let preflight = preflight_kimi_session(
            paths,
            &PreflightOptions {
                session_id: &cur_id,
                session_info: session_info.as_ref(),
                instance: pinned_instance.as_ref(),
                session_state: session_state.as_ref(),
            },
        );
        if !preflight.ok {
            let preflight_error = preflight.error.clone().unwrap_or_default();
            return Err(Error::new(format!(
                "api 交班预检失败：{preflight_error} 未进入交班预留，未改交班状态或目标绑定，未创建新会话。"
            )));
        }
        pinned_instance = preflight.instance.clone();
        session_info = preflight.session_info.clone();
        api_preflight = Some(preflight);
    }
    let project_root = find_project_root(&cwd)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| cwd.clone());

    let session_goal = goal_for_session(&state, &cur_id);
    let requested_goal_id = prop_trimmed(args, "goal_id");
    let session_goal_id = session_goal
        .get("id")
        .filter(|v| js_truthy(v))
        .map(js_string)
        .unwrap_or_else(|| default_goal_id(&cur_id));
    let goal_id = if !requested_goal_id.is_empty() {
        requested_goal_id.clone()
    } else {
        session_goal_id.clone()
    };
    let registered_goal: Option<Goal> = state.goals.get(&goal_id).cloned();
    let switching_goal = !requested_goal_id.is_empty() && requested_goal_id != session_goal_id;
    let inherited: Map<String, Value> = if switching_goal {
        registered_goal
            .as_ref()
            .map(|g| g.fields.clone())
            .unwrap_or_default()
    } else {
        let mut merged = registered_goal
            .as_ref()
            .map(|g| g.fields.clone())
            .unwrap_or_default();
        for (key, value) in &session_goal.fields {
            merged.insert(key.clone(), value.clone());
        }
        merged
    };
    let explicit_archive_raw = prop_trimmed(args, "goal_archive");
    let explicit_archive = if !explicit_archive_raw.is_empty() {
        resolve_goal_archive(&project_root, Some(&explicit_archive_raw), Some(&goal_id))?
    } else {
        String::new()
    };
    let registered_project_root = registered_goal
        .as_ref()
        .and_then(|g| g.get("project_root"))
        .filter(|v| js_truthy(v))
        .map(js_string);
    let nested_migration = match &registered_project_root {
        Some(reg_root) => {
            !same_path(reg_root, &project_root)
                && !switching_goal
                && !explicit_archive.is_empty()
                && path_within(
                    &resolve_path(&project_root),
                    &resolve_path(&explicit_archive),
                )
                && can_migrate_goal_to_nested_root(&state, &goal_id, &project_root, &cur_id, false)
        }
        None => false,
    };
    if let Some(reg_root) = &registered_project_root
        && !same_path(reg_root, &project_root)
        && !nested_migration
    {
        return Err(Error::new(format!(
            "目标 {goal_id} 已属于 {reg_root}，当前项目是 {project_root}；拒绝跨项目串接。若是本项目后来建立了自己的档案，请由当前已绑定会话显式传子项目内的 goal_archive；无关目标与兄弟项目仍禁止迁移。"
        )));
    }

    let explicit_title = prop_trimmed(args, "goal_title");
    let title: Value = if !explicit_title.is_empty() {
        Value::String(explicit_title)
    } else {
        let inherited_title = truthy_or_null(inherited.get("title"));
        if js_truthy(&inherited_title) {
            inherited_title
        } else {
            truthy_or_null(session_info.as_ref().and_then(|info| info.get("title")))
        }
    };
    let explicit_objective = prop_trimmed(args, "goal_objective");
    let objective: Value = if !explicit_objective.is_empty() {
        Value::String(explicit_objective)
    } else {
        truthy_or_null(inherited.get("objective"))
    };
    let inherited_archive: Option<String> = inherited
        .get("archive_path")
        .filter(|v| js_truthy(v))
        .map(js_string);
    let archive_param: Option<String> = if !explicit_archive.is_empty() {
        Some(explicit_archive)
    } else {
        inherited_archive
    };
    let goal_archive =
        resolve_goal_archive(&project_root, archive_param.as_deref(), Some(&goal_id))?;
    if cfg.governance_enabled && cfg.boss_requirement_guard_enabled() {
        check_boss_requirements_before_switch(
            paths,
            &state,
            &cur_id,
            &goal_id,
            &goal_archive,
            args,
        )?;
    }
    let mut goal_fields = inherited;
    goal_fields.insert("id".into(), Value::String(goal_id.clone()));
    goal_fields.insert("project_root".into(), Value::String(project_root.clone()));
    goal_fields.insert("title".into(), title);
    goal_fields.insert("objective".into(), objective);
    goal_fields.insert("archive_path".into(), Value::String(goal_archive.clone()));
    let goal = Goal::new(goal_fields);

    let size_report = measure_archive(&project_root, &prompt, Some(&goal_archive));
    if size_report.verdict == SizeGrade::Err && !allow_oversize {
        let advice = size_report
            .advice
            .iter()
            .map(|tip| format!("- {tip}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(Error::new(format!(
            "交接被拒绝（体量闸）：以下文件超出预算上限。\n{advice}\n体量：{} {}／看板 {}／接力包 {} 字符。\n处理方式：先按上面建议瘦身，再重试；确认必须超长时传 allow_oversize=true。",
            size_report.archive.budget.label,
            size_report.archive.chars,
            size_report.board.chars,
            size_report.relay.chars
        )));
    }

    let archive = read_relay_context(&project_root, Some(&goal_archive));
    let caps_val = get_prop(args, "required_capabilities").cloned();
    let dirs_val = get_prop(args, "user_directives").cloned();
    let do_not_val = get_prop(args, "do_not").cloned();
    let work_line_str = prop_truthy_string(args, "work_line");
    let handoff_intent_str = prop_truthy_string(args, "handoff_intent");
    let changed_scope_str = prop_truthy_string(args, "changed_scope");
    let next_action_str = prop_truthy_string(args, "next_action");
    let relay_input = RelayPackageInput {
        cwd: &project_root,
        handoff_prompt: &prompt,
        session_id: &cur_id,
        capabilities: caps_val.as_ref(),
        user_directives: dirs_val.as_ref(),
        work_line: work_line_str.as_deref(),
        handoff_intent: handoff_intent_str.as_deref(),
        changed_scope: changed_scope_str.as_deref(),
        next_action: next_action_str.as_deref(),
        do_not: do_not_val.as_ref(),
        archive: Some(&archive),
        goal: Some(&goal),
        handoff_id: Some(&handoff_id),
        now_ms: now_ms(),
    };
    let (pkg, resume_json) = if cfg.continuation_enabled {
        let fresh_state = crate::state::load_state(paths).ok();
        let fresh_goal = fresh_state.as_ref().and_then(|st| st.goals.get(&goal_id));
        build_relay_package_with_continuation(
            &relay_input,
            ContinuationSwitchCtx {
                cont_enabled: true,
                goal_cont: fresh_goal.and_then(|g| g.get("continuation")),
                goal_exists: fresh_goal.is_some(),
                goal_key: &goal_id,
                goal_status: fresh_goal
                    .and_then(|g| g.get("status"))
                    .and_then(Value::as_str),
                um_flag,
                um_quote: um_quote.as_deref(),
            },
        )
    } else {
        let pkg = build_relay_package(&relay_input);
        let cont_eval = crate::continuation::evaluate_continuation(
            None,
            false,
            &goal_id,
            None,
            Some(&pkg.work_line),
        );
        let resume_json = crate::continuation::resume_decision(
            false,
            &cont_eval,
            &pkg.work_line,
            &pkg.handoff_intent,
            um_flag,
            um_quote.as_deref(),
        );
        (pkg, resume_json)
    };

    let work_line_blocks = cfg.relay_require_work_line() && pkg.work_line_missing;
    if pkg.missing && cfg.relay_require_context && !allow_missing {
        return Err(Error::new(format!(
            "交接被拒绝：接力包缺少必要内容。\n缺失项：{}\n处理方式：① 先读 {} 的对应章节并补录；② 或通过 required_capabilities / user_directives 传入（可先用 get_relay_context 取可用清单）；③ 确实没有就传 allow_missing_context=true（新窗口会看到 ⚠ 并先向用户确认）。",
            pkg.warnings.join("；"),
            archive.archive_path
        )));
    }
    if work_line_blocks {
        return Err(Error::new(
            "交接被拒绝：本机开启了 relay_require_work_line，必须明确传 work_line 与 handoff_intent。allow_missing_context 只豁免能力/用户指令，不能豁免工作线安全闸。",
        ));
    }

    let final_prompt = pkg.block.clone();
    let final_len = utf16_len(&final_prompt);
    if final_len > MAX_FINAL_PROMPT {
        return Err(Error::new(format!(
            "接力包过长（{final_len} 字符）：请精简 handoff_prompt 或档案章节（上限 80000）。"
        )));
    }

    let mut warnings: Vec<String> = pkg.warnings.clone();
    if let Some(preflight) = &api_preflight {
        warnings.extend(preflight.warnings.clone());
    }
    if let Some(size_warn) = &relay_size_warn {
        warnings.push(size_warn.clone());
    }
    if size_report.verdict != SizeGrade::Ok {
        for tip in &size_report.advice {
            if !warnings
                .iter()
                .any(|warning| warning.contains(tip.as_str()))
            {
                warnings.push(format!("体量：{tip}"));
            }
        }
    }

    let consume_path = join_node_path(Path::new(&project_root), &[HANDOFF_FILENAME])
        .to_string_lossy()
        .to_string();
    let consume_exists = std::fs::metadata(&consume_path)
        .map(|meta| meta.is_file())
        .unwrap_or(false);
    if consume_exists {
        let api_suffix = if launch_mode == Launch::Api {
            "（api 模式下这个旧文件可能被新窗口误读，因此拒绝绕过。）"
        } else {
            ""
        };
        return Err(Error::new(format!(
            "已存在未消费的交接文件：{consume_path}。请先让新窗口消费它，或手动改名归档后重试。{api_suffix}"
        )));
    }

    let goal_value = serde_json::to_value(&goal).unwrap_or(Value::Null);

    if dry_run {
        // R11/R12: dry-run validates state_manifest and reads head/prompt snapshots inside
        // one update_state_try transaction so head/generation/prompt snapshot cannot race state.
        let dry_manifest_arg: Option<Value> = get_prop(args, "state_manifest")
            .filter(|v| !v.is_null())
            .cloned();
        let (dry_rev, dry_capsule_status) = update_state_try(
            paths,
            &UpdateOptions {
                timeout_ms: None,
                required: true,
            },
            |s| -> Result<(String, Value)> {
                let head_dry = goal_head(s, &goal_id);
                let preview_generation = match &head_dry {
                    HeadResolution::Unique(id) => {
                        s.handoffs
                            .iter()
                            .find(|h| h.get_str("id") == Some(id.as_str()))
                            .map(handoff_generation)
                            .unwrap_or(1)
                            + 1
                    }
                    _ => 1,
                };
                let preview_parent: Option<String> = match &head_dry {
                    HeadResolution::Unique(id) => Some(id.clone()),
                    _ => None,
                };
                if let Some(m) = &dry_manifest_arg {
                    if let HeadResolution::Ambiguous(ids) = &head_dry {
                        return Err(Error::new(format!(
                            "目标 {goal_id} 的当前 head 存在多分支（{}），缺少唯一 head，拒绝校验 state_manifest。",
                            ids.join("、")
                        )));
                    }
                    validate_state_manifest(m, &goal_id, preview_generation, preview_parent.as_deref())?;
                }
                let dry_last_prompt_at = last_user_prompt_at_of(s.sessions.get(&cur_id));
                let dry_rev = prompt_revision_for(&prompt, dry_last_prompt_at, &cur_id);
                let dry_capsule_status = capsule_status_view(dry_manifest_arg.as_ref());
                let Some(sess) = s.sessions.get_mut(&cur_id) else {
                    return Err(Error::new(format!("会话 {cur_id} 在 dry-run 记录时被裁剪")));
                };
                let mut record = Map::new();
                record.insert("prompt_revision".into(), Value::String(dry_rev.clone()));
                record.insert(
                    "prompt_sha256".into(),
                    Value::String(crate::state_v4::sha256_hex(prompt.as_bytes())),
                );
                record.insert("at".into(), Value::from(now_ms()));
                record.insert(
                    "last_user_prompt_at".into(),
                    Value::from(dry_last_prompt_at),
                );
                sess.set_extra("dry_run", Value::Object(record));
                Ok((dry_rev, dry_capsule_status))
            },
        )?
        .ok_or_else(|| Error::new("dry-run 快照记录未提交"))?;
        let clip_ok = clipboard_decision(paths, runtime, &final_prompt);
        let mut dry_warnings = warnings.clone();
        if !clip_ok {
            dry_warnings.push(
                "剪贴板未写入；dry-run 的文件/状态/建窗检查不受影响，但不能把提示词当作已复制。"
                    .to_string(),
            );
        }
        log(
            paths,
            &format!(
                "window switch: dry-run from= {} mode= {} cwd= {} caps= {} dirs= {} clipboard= {}",
                cur_id,
                launch_mode.as_str(),
                cwd,
                !pkg.capabilities.is_empty(),
                !pkg.user_directives.is_empty(),
                clip_ok
            ),
        );
        let mut preflight = Map::new();
        preflight.insert("checked".into(), Value::Bool(true));
        if launch_mode == Launch::Api {
            preflight.insert("server".into(), Value::Bool(true));
            let pf = api_preflight.as_ref();
            preflight.insert(
                "model".into(),
                pf.and_then(|p| p.model.clone())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            preflight.insert(
                "model_source".into(),
                pf.and_then(|p| p.model_source.clone())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            let metadata_cwd = session_info
                .as_ref()
                .and_then(|info| info.get("metadata"))
                .and_then(|metadata| metadata.get("cwd"))
                .filter(|v| js_truthy(v));
            let cwd_field = if metadata_cwd.is_some() {
                "metadata.cwd"
            } else if session_info
                .as_ref()
                .and_then(|info| info.get("cwd"))
                .is_some_and(js_truthy)
            {
                "cwd"
            } else {
                "disk"
            };
            preflight.insert("cwd_field".into(), Value::String(cwd_field.to_string()));
        } else {
            preflight.insert("server".into(), Value::Bool(false));
        }
        let mut map = Map::new();
        map.insert("ok".into(), Value::Bool(true));
        map.insert("dry_run".into(), Value::Bool(true));
        map.insert(
            "mode".into(),
            Value::String(launch_mode.as_str().to_string()),
        );
        map.insert(
            "caller_agent".into(),
            Value::String(caller.agent_id.clone()),
        );
        map.insert("handoff_file".into(), Value::Null);
        map.insert("handoff_id".into(), Value::String(handoff_id.clone()));
        map.insert("goal".into(), goal_value);
        map.insert("clipboard_set".into(), Value::Bool(clip_ok));
        map.insert("preflight".into(), Value::Object(preflight));
        map.insert("resume_decision".into(), resume_json.clone());
        map.insert(
            "relay_package".into(),
            relay_package_json(
                &goal_id,
                &handoff_id,
                &pkg,
                dry_warnings,
                &size_report,
                &resume_json,
            ),
        );
        map.insert(
            "handoff_preview".into(),
            Value::String(slice_utf16(&final_prompt, 4000)),
        );
        map.insert("prompt_revision".into(), Value::String(dry_rev));
        map.insert("capsule_status".into(), dry_capsule_status);
        let dry_step = format!(
            "这是演练：未写交接文件、未进入交班预留、未改交班状态或目标绑定、未启动新会话/窗口；可能回收已终止子代理标记并写日志。{}",
            if launch_mode == Launch::Api {
                "本地服务、来源会话与有效模型的只读预检已通过；不代表后续创建请求必然成功。"
            } else {
                "目录与接力包校验已通过。"
            }
        );
        let clip_step = if clip_ok {
            "提示词已写入剪贴板，可预览。"
        } else {
            "提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。"
        };
        map.insert(
            "next_steps".into(),
            Value::Array(vec![
                Value::String(dry_step),
                Value::String(clip_step.into()),
            ]),
        );
        return Ok(Value::Object(map));
    }

    // ---- reserve the handoff under the state lock ----
    let now = now_ms();
    let requested_expected = prop_trimmed_or_none(args, "expected_current_handoff_id");
    let manifest_arg: Option<Value> = get_prop(args, "state_manifest")
        .filter(|v| !v.is_null())
        .cloned();
    let capsule_status_value = capsule_status_view(manifest_arg.as_ref());
    let view = crate::caller::provenance_view_for(paths, &cur_id, &caller_matcher, now);
    let prev_opt = update_state_try(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| -> Result<PrevSnapshot> {
            {
                let Some(sess) = s.sessions.get(&cur_id) else {
                    return Err(Error::new(format!("会话 {cur_id} 在交班过程中被裁剪")));
                };
                if sess.status == SessionStatus::HandedOff {
                    return Err(Error::new(format!("会话 {cur_id} 已交班，请勿重复切换")));
                }
            }
            if launch_mode != Launch::Api {
                let conflict = s.handoffs.iter().find(|h| {
                    if matches!(h.get("from").and_then(Value::as_str), Some(from) if from == cur_id)
                    {
                        return false;
                    }
                    let method = h.get("method").and_then(Value::as_str);
                    if !matches!(method, Some("cli") | Some("none")) {
                        return false;
                    }
                    if !h.get("cwd").is_some_and(js_truthy) {
                        return false;
                    }
                    let root_candidate = h
                        .get("project_root")
                        .filter(|v| js_truthy(v))
                        .or_else(|| h.get("cwd"))
                        .map(js_string)
                        .unwrap_or_else(|| "undefined".to_string());
                    if !same_path(&root_candidate, &project_root) {
                        return false;
                    }
                    let status = h.get("status").and_then(Value::as_str);
                    if matches!(
                        status,
                        Some("preparing") | Some("launching") | Some("created")
                    ) {
                        return (now as f64) - truthy_number_or_zero(h.get("at"))
                            < CONFLICT_WINDOW_MS;
                    }
                    if status == Some("launched")
                        && let Some(handoff_file) = h.get("handoff_file").filter(|v| js_truthy(v))
                    {
                        return Path::new(&js_string(handoff_file)).exists();
                    }
                    false
                });
                if let Some(conflict) = conflict {
                    let conflict_id = template_string(conflict.get("id"));
                    let conflict_from = template_string(conflict.get("from"));
                    return Err(Error::new(format!(
                        "项目已有进行中的交接 {conflict_id}（来源 {conflict_from}），拒绝覆盖同一消费文件。"
                    )));
                }
            }

            // R09: stale dry-run rejection. First compare the `last_user_prompt_at` snapshot taken
            // at dry-run time (text-independent: a new user message after dry-run always stales
            // the record). A snapshot of 0 is the "no user prompt yet" sentinel of
            // `last_user_prompt_at_of` and is not compared (274 ledger 044→167 dry-runs before
            // any user-prompt-submit ever reached SESSION_NOGATE). Records without the field fall
            // through to the same-text check, which only applies when the formal prompt matches
            // the dry-run prompt (a different prompt is a new handoff input; 274 ledger flows
            // 044→167 / 255→256 rely on dry-running one text and formally handing off another
            // with no new user message in between).
            // P3-L09RR-01 已按主规格 §五 274 A 合同正式关闭：`0` 为尚无用户输入哨兵，
            // 非零快照做跨文本时间戳比较；Fresh Temp 红日志、差异表与 README 已登记该正式边界。
            let cur_prompt_at = last_user_prompt_at_of(s.sessions.get(&cur_id));
            let rev_now = prompt_revision_for(&prompt, cur_prompt_at, &cur_id);
            let prompt_sha = crate::state_v4::sha256_hex(prompt.as_bytes());
            if let Some(dry) = s
                .sessions
                .get(&cur_id)
                .and_then(|sess| sess.get_extra("dry_run"))
            {
                if let Some(recorded_at) = dry.get("last_user_prompt_at").and_then(Value::as_f64)
                    && recorded_at > 0.0
                    && recorded_at != cur_prompt_at as f64
                {
                    return Err(Error::new(
                        "dry-run 后会话输入已变化（prompt revision stale）：请重新 dry-run 再正式交班。",
                    ));
                }
                if dry.get("prompt_sha256").and_then(Value::as_str) == Some(prompt_sha.as_str())
                    && let Some(recorded) = dry.get("prompt_revision").and_then(Value::as_str)
                    && recorded != rev_now
                {
                    return Err(Error::new(
                        "dry-run 后会话输入已变化（prompt revision stale）：请重新 dry-run 再正式交班。",
                    ));
                }
            }

            // R06/R07: head resolution, expected_current_handoff_id and new generation.
            let head = goal_head(s, &goal_id);
            if let HeadResolution::Ambiguous(ids) = &head {
                return Err(Error::new(format!(
                    "目标 {goal_id} 的当前 head 存在多分支（{}），拒绝正式交班；请先收敛 head。",
                    ids.join("、")
                )));
            }
            let head_id: Option<String> = match &head {
                HeadResolution::Unique(id) => Some(id.clone()),
                _ => None,
            };
            // P3-L09R-04 正式关闭规则：复活同目标强制必填且校验等于当前 head；主动传入必校验相等；
            // 非复活普通正式交班未传 expected_current_handoff_id 时按 274 A 合同不强制必填。
            let revived_same_goal = revived_same_goal(s, &cur_id, &goal_id);
            if revived_same_goal {
                match &head_id {
                    Some(h) => match &requested_expected {
                        None => {
                            return Err(Error::new(format!(
                                "会话 {cur_id} 已交班后复活，再次交班必须传 expected_current_handoff_id（当前 head：{h}）。未声明 supersede 的复活交班一律拒绝。"
                            )));
                        }
                        Some(given) if given != h => {
                            return Err(Error::new(format!(
                                "expected_current_handoff_id 不符：传入 {given}，当前 head 为 {h}。"
                            )));
                        }
                        Some(_) => {}
                    },
                    None => {
                        if requested_expected.is_some() {
                            return Err(Error::new(format!(
                                "expected_current_handoff_id 不符：目标 {goal_id} 当前没有 head。"
                            )));
                        }
                    }
                }
            } else if let Some(given) = &requested_expected {
                match &head_id {
                    Some(h) if given == h => {}
                    Some(h) => {
                        return Err(Error::new(format!(
                            "expected_current_handoff_id 不符：传入 {given}，当前 head 为 {h}。"
                        )));
                    }
                    None => {
                        return Err(Error::new(format!(
                            "expected_current_handoff_id 不符：目标 {goal_id} 当前没有 head。"
                        )));
                    }
                }
            }
            let head_rec = head_id.as_ref().and_then(|id| {
                s.handoffs
                    .iter()
                    .find(|h| h.get("id").and_then(Value::as_str) == Some(id.as_str()))
            });
            let new_generation = match head_rec {
                Some(h) => handoff_generation(h) + 1,
                None => 1,
            };
            let parent_id = head_id.clone();
            let (manifest_value, manifest_sha, legacy_unverified) = match &manifest_arg {
                Some(m) => {
                    let digest =
                        validate_state_manifest(m, &goal_id, new_generation, parent_id.as_deref())?;
                    (m.clone(), Value::String(digest), false)
                }
                None => (Value::Null, Value::Null, true),
            };

            let prev_status;
            let prev_current;
            let prev_handoff_owner;
            let mut prev_session_goal = Map::new();
            {
                let Some(sess) = s.sessions.get(&cur_id) else {
                    return Err(Error::new(format!("会话 {cur_id} 在交班过程中被裁剪")));
                };
                prev_status = sess.status;
                prev_current = s.current.clone();
                prev_handoff_owner = truthy_or_null(sess.get_extra("handoff_owner"));
                for key in ["goal_id", "goal_title", "goal_objective", "goal_archive"] {
                    prev_session_goal.insert(key.to_string(), truthy_or_null(sess.get_extra(key)));
                }
            }
            let prev_goal = s.goals.get(&goal_id).cloned();
            let superseded_head = head_rec.map(|h| SupersededHead {
                id: head_id.clone().unwrap_or_default(),
                prev_superseded_by: h.get("superseded_by").cloned(),
                prev_superseded_at: h.get("superseded_at").cloned(),
            });
            if let Some(sess) = s.sessions.get_mut(&cur_id) {
                sess.status = SessionStatus::HandedOff;
                sess.set_extra("handoff_owner", Value::String(handoff_id.clone()));
            }
            upsert_goal_for_request(s, &goal, &cur_id, nested_migration)?;
            if let Some(g) = s.goals.get_mut(&goal_id) {
                let old_gen = positive_int(g.get("generation")).unwrap_or(0);
                let old_rev =
                    crate::state_v4::int_at_least(g.get("head_revision"), 0.0).unwrap_or(0);
                g.fields.insert(
                    "generation".into(),
                    Value::from(old_gen.max(new_generation)),
                );
                g.fields.insert(
                    "current_handoff_id".into(),
                    Value::String(handoff_id.clone()),
                );
                g.fields
                    .insert("current_generation".into(), Value::from(new_generation));
                g.fields
                    .insert("head_revision".into(), Value::from(old_rev + 1));
            }
            if let Some(hid) = &head_id
                && let Some(old_head) = s
                    .handoffs
                    .iter_mut()
                    .find(|h| h.get("id").and_then(Value::as_str) == Some(hid.as_str()))
            {
                old_head
                    .fields
                    .insert("superseded_by".into(), Value::String(handoff_id.clone()));
                old_head
                    .fields
                    .insert("superseded_at".into(), Value::from(now));
            }
            let Some(reserved_goal) = s.goals.get(&goal_id).cloned() else {
                return Err(Error::new(format!("目标 {goal_id} 在交班过程中被裁剪")));
            };
            let mut rec = Map::new();
            rec.insert("id".into(), Value::String(handoff_id.clone()));
            rec.insert("from".into(), Value::String(cur_id.clone()));
            rec.insert("to".into(), Value::Null);
            rec.insert(
                "rollback_source".into(),
                Value::Object(prev_session_goal.clone()),
            );
            rec.insert("rollback_owner".into(), prev_handoff_owner.clone());
            rec.insert(
                "rollback_status".into(),
                Value::String(prev_status.as_str().to_string()),
            );
            rec.insert("cwd".into(), Value::String(cwd.clone()));
            rec.insert("project_root".into(), Value::String(project_root.clone()));
            rec.insert("goal_id".into(), Value::String(goal_id.clone()));
            rec.insert("goal_title".into(), truthy_or_null(goal.get("title")));
            rec.insert(
                "goal_objective".into(),
                truthy_or_null(goal.get("objective")),
            );
            rec.insert("goal_archive".into(), Value::String(goal_archive.clone()));
            rec.insert("at".into(), crate::measure::js_num_value(now as f64));
            rec.insert(
                "handoff_file".into(),
                if launch_mode == Launch::Api {
                    Value::Null
                } else {
                    Value::String(consume_path.clone())
                },
            );
            rec.insert("record_file".into(), Value::Null);
            rec.insert(
                "method".into(),
                Value::String(launch_mode.as_str().to_string()),
            );
            rec.insert("status".into(), Value::String("preparing".into()));
            rec.insert(
                "warnings".into(),
                Value::Array(warnings.iter().cloned().map(Value::String).collect()),
            );
            rec.insert(
                "capabilities".into(),
                Value::Bool(!pkg.capabilities.is_empty()),
            );
            rec.insert(
                "user_directives".into(),
                Value::Bool(!pkg.user_directives.is_empty()),
            );
            rec.insert("generation".into(), Value::from(new_generation));
            rec.insert(
                "parent_handoff_id".into(),
                parent_id.clone().map(Value::String).unwrap_or(Value::Null),
            );
            rec.insert(
                "supersedes".into(),
                parent_id.map(Value::String).unwrap_or(Value::Null),
            );
            rec.insert("superseded_by".into(), Value::Null);
            rec.insert("superseded_at".into(), Value::Null);
            rec.insert("prompt_revision".into(), Value::String(rev_now));
            rec.insert("state_manifest".into(), manifest_value);
            rec.insert("state_manifest_sha256".into(), manifest_sha);
            rec.insert("legacy_unverified".into(), Value::Bool(legacy_unverified));
            s.handoffs.push(Handoff::new(rec));
            if s.current.as_deref() == Some(cur_id.as_str()) {
                s.current = None;
            }
            commit_caller_proof_in_lock(
                paths,
                s,
                &cur_id,
                &caller.call_id,
                &caller_matcher,
                &view,
                now,
            )?;
            Ok(PrevSnapshot {
                caller_call_id: caller.call_id.clone(),
                prev_status,
                prev_current,
                prev_handoff_owner,
                prev_session_goal,
                prev_goal,
                reserved_goal,
                superseded_head,
            })
        },
    )?;
    let Some(prev) = prev_opt else {
        return Err(Error::new(
            "状态文件锁超时：另一个灯塔进程长时间占用 state.lock",
        ));
    };

    // ---- write audit record and consume file ----
    let mut record_file: Option<String> = None;
    let mut handoff_file: Option<String> = None;
    let prep: Result<()> = (|| -> Result<()> {
        let extra = if warnings.is_empty() {
            String::new()
        } else {
            format!(
                "⚠ 交接警告：\n{}",
                warnings
                    .iter()
                    .map(|warning| format!("- {warning}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        let rf = write_relay_record(
            &project_root,
            &RelayRecordOptions {
                source_session: &cur_id,
                target_session: None,
                handoff_id: Some(&handoff_id),
                status: "preparing",
                content: &final_prompt,
                extra: &extra,
                now_ms: now_ms(),
            },
        )?;
        record_file = Some(rf.clone());
        handoff_file = Some(rf.clone());
        if launch_mode != Launch::Api {
            let hf = write_consume_file(
                &project_root,
                &ConsumeFileOptions {
                    source_session: &cur_id,
                    content: &final_prompt,
                    handoff_id: Some(&handoff_id),
                    goal_id: Some(&goal_id),
                    now_ms: now_ms(),
                },
            )?;
            handoff_file = Some(hf);
        }
        let record_file_value = rf.clone();
        let handoff_file_value = handoff_file.clone().unwrap_or_default();
        update_state_try(
            paths,
            &UpdateOptions {
                timeout_ms: None,
                required: true,
            },
            |s| -> Result<()> {
                let Some(rec) = s
                    .handoffs
                    .iter_mut()
                    .find(|h| h.get("id").and_then(Value::as_str) == Some(handoff_id.as_str()))
                else {
                    return Err(Error::new(format!("交接 {handoff_id} 在写文件时被裁剪")));
                };
                rec.fields.insert(
                    "record_file".into(),
                    Value::String(record_file_value.clone()),
                );
                rec.fields.insert(
                    "handoff_file".into(),
                    Value::String(handoff_file_value.clone()),
                );
                rec.fields
                    .insert("status".into(), Value::String("launching".into()));
                Ok(())
            },
        )?;
        Ok(())
    })();
    if let Err(err) = prep {
        let message = err.message().to_string();
        let _ = update_relay_record_safely(
            paths,
            record_file.as_deref(),
            &UpdateRelayRecord {
                target_session: None,
                status: Some("failed".to_string()),
                error: Some(message.clone()),
            },
        );
        if let Some(hf) = &handoff_file
            && record_file.as_deref() != Some(hf.as_str())
        {
            let _ = std::fs::remove_file(hf);
        }
        let (_result, recovery_error) = rollback_safely(
            paths,
            &handoff_id,
            &cur_id,
            &goal_id,
            &prev,
            &message,
            &RollbackOptions::default(),
        );
        let suffix = match recovery_error {
            Some(error) => format!("；状态回滚也失败：{error}"),
            None => "；来源会话身份与状态已回滚".to_string(),
        };
        return Err(Error::new(format!(
            "交接文件准备失败：{message}（交接ID：{handoff_id}）{suffix}"
        )));
    }
    let record_file = record_file.unwrap_or_default();
    let handoff_file = handoff_file.unwrap_or_default();

    let clip_ok = clipboard_decision(paths, runtime, &final_prompt);

    if launch_mode == Launch::Api {
        let mut audit_update_error: Option<String> = None;
        let mut on_created = |new_id: &str,
                              _callback_cwd: &str,
                              workspace_id: Option<&Value>|
         -> std::result::Result<(), ApiError> {
            let workspace_json = workspace_id
                .filter(|v| js_truthy(v))
                .cloned()
                .unwrap_or(Value::Null);
            let state_result = update_state_try(
                paths,
                &UpdateOptions {
                    timeout_ms: None,
                    required: true,
                },
                |s| -> Result<()> {
                    let Some(rec) = s
                        .handoffs
                        .iter_mut()
                        .find(|h| h.get("id").and_then(Value::as_str) == Some(handoff_id.as_str()))
                    else {
                        return Err(Error::new(format!("交接 {handoff_id} 在创建目标后被裁剪")));
                    };
                    rec.fields
                        .insert("to".into(), Value::String(new_id.to_string()));
                    rec.fields
                        .insert("status".into(), Value::String("created".into()));
                    rec.fields
                        .insert("workspace_id".into(), workspace_json.clone());
                    register_session(s, paths, new_id, Some(&cwd), "server", "server", now_ms())?;
                    upsert_goal_for_request(s, &goal, new_id, false)?;
                    if let Some(sess) = s.sessions.get_mut(new_id) {
                        sess.set_extra("handoff_id", Value::String(handoff_id.clone()));
                        if !sess.get_extra("activation_status").is_some_and(js_truthy) {
                            sess.set_extra("activation_status", Value::String("pending".into()));
                        }
                    }
                    Ok(())
                },
            );
            match state_result {
                Ok(_) => {
                    let audit = update_relay_record_safely(
                        paths,
                        Some(record_file.as_str()),
                        &UpdateRelayRecord {
                            target_session: Some(Some(new_id.to_string())),
                            status: Some("created".to_string()),
                            error: None,
                        },
                    );
                    if !audit.ok {
                        audit_update_error = audit.error;
                    }
                    Ok(())
                }
                Err(err) => Err(ApiError::new(err.message().to_string())),
            }
        };
        let goal_title_value: Option<&Value> = goal.get("title").filter(|v| js_truthy(v));
        let launch = launch_kimi_session(
            paths,
            &LaunchOptions {
                session_id: &cur_id,
                cwd: &cwd,
                handoff_prompt: &final_prompt,
                session_info: session_info.as_ref(),
                instance: pinned_instance.as_ref(),
                goal_title: goal_title_value,
                handoff_id: Some(handoff_id.as_str()),
                preflight: api_preflight.as_ref(),
                retry_delay_ms: DEFAULT_LAUNCH_RETRY_DELAY_MS,
            },
            Some(&mut on_created),
        )?;

        if !launch.ok {
            let launch_error_text = launch.error.clone().unwrap_or_default();
            update_relay_record_safely(
                paths,
                Some(record_file.as_str()),
                &UpdateRelayRecord {
                    target_session: Some(launch.partial_session_id.clone()),
                    status: Some("failed".to_string()),
                    error: launch.error.clone(),
                },
            );
            let rollback_options = RollbackOptions {
                launch_outcome: launch
                    .outcome
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string()),
                preserve_goal: launch.partial_session_id.is_some(),
                partial_session_id: launch.partial_session_id.clone(),
            };
            let cause = launch
                .error
                .as_deref()
                .filter(|message| !message.is_empty())
                .unwrap_or("unknown");
            let recovery = rollback_safely(
                paths,
                &handoff_id,
                &cur_id,
                &goal_id,
                &prev,
                cause,
                &rollback_options,
            );
            let preserved = match &launch.partial_session_id {
                Some(partial) => preserve_partial_session(
                    paths,
                    &handoff_id,
                    partial,
                    &cwd,
                    &goal,
                    nested_migration,
                ),
                None => (false, None),
            };
            let orphan = match &launch.partial_session_id {
                Some(partial) => {
                    let error_part = match &preserved.1 {
                        Some(error) => format!("，登记错误：{error}"),
                        None => String::new(),
                    };
                    format!(
                        "（目标会话 {partial} 已创建或结果不明；registration_preserved={}{error_part}；请核实后恢复，勿盲目重试）",
                        preserved.0
                    )
                }
                None => {
                    if launch.outcome.as_deref() == Some("not_created") {
                        "（明确未创建目标会话；人工兜底可使用本条正式交接ID，勿使用 dry-run ID）"
                            .to_string()
                    } else {
                        "（创建结果不明；请先查看会话列表，勿盲目重试）".to_string()
                    }
                }
            };
            let clipboard_note = clipboard_note(clip_ok, &record_file);
            let recovery_note = recovery_note(&recovery);
            return Err(Error::new(format!(
                "新会话/窗口启动失败：{launch_error_text}。{recovery_note}（交接ID：{handoff_id}；审计记录：{record_file}；{clipboard_note}）{orphan}"
            )));
        }

        let launch_session_id = launch.session_id.clone().unwrap_or_default();
        let launch_warnings = launch.warnings.clone();
        update_state_try(
            paths,
            &UpdateOptions {
                timeout_ms: None,
                required: true,
            },
            |s| -> Result<()> {
                let Some(rec) = s
                    .handoffs
                    .iter_mut()
                    .find(|h| h.get("id").and_then(Value::as_str) == Some(handoff_id.as_str()))
                else {
                    return Err(Error::new(format!("交接 {handoff_id} 在启动成功后被裁剪")));
                };
                rec.fields
                    .insert("status".into(), Value::String("launched".into()));
                rec.fields.insert(
                    "to".into(),
                    if launch_session_id.is_empty() {
                        Value::Null
                    } else {
                        Value::String(launch_session_id.clone())
                    },
                );
                rec.fields
                    .insert("record_file".into(), Value::String(record_file.clone()));
                rec.fields
                    .insert("handoff_file".into(), Value::String(handoff_file.clone()));
                rec.fields
                    .insert("launched_at".into(), Value::from(now_ms()));
                let mut rec_warnings = warnings.clone();
                rec_warnings.extend(launch_warnings.clone());
                rec.fields.insert(
                    "warnings".into(),
                    Value::Array(rec_warnings.into_iter().map(Value::String).collect()),
                );
                if !launch_session_id.is_empty()
                    && let Some(sess) = s.sessions.get_mut(&launch_session_id)
                {
                    // R14: never downgrade prompt_seen (or an existing delivered) back to delivered.
                    let current = sess.get_extra("activation_status").and_then(Value::as_str);
                    if let Some(next) = finalized_activation_status(current) {
                        sess.set_extra("activation_status", Value::String(next.into()));
                    }
                }
                Ok(())
            },
        )?;
        let delivered_audit = update_relay_record_safely(
            paths,
            Some(record_file.as_str()),
            &UpdateRelayRecord {
                target_session: Some(if launch_session_id.is_empty() {
                    None
                } else {
                    Some(launch_session_id.clone())
                }),
                status: Some("delivered".to_string()),
                error: None,
            },
        );
        if !delivered_audit.ok {
            audit_update_error = delivered_audit.error;
        }
        let mut combined_warnings = warnings.clone();
        combined_warnings.extend(launch.warnings.clone());
        let mut all_warnings = sorted_unique(&combined_warnings);
        if let Some(error) = audit_update_error.take() {
            all_warnings.push(format!(
                "审计记录更新失败：{error}；会话状态已保存，请以 state 为准核对。"
            ));
        }
        log(
            paths,
            &format!(
                "window switch: api from= {} to= {} cwd= {} caps= {} dirs= {} warnings= {}",
                cur_id,
                if launch_session_id.is_empty() {
                    "(manual)"
                } else {
                    launch_session_id.as_str()
                },
                cwd,
                !pkg.capabilities.is_empty(),
                !pkg.user_directives.is_empty(),
                all_warnings.len()
            ),
        );
        let relay_note = if all_warnings.is_empty() {
            "接力包已包含所需能力与用户长期指令。".to_string()
        } else {
            format!(
                "注意：接力包有警告（{}），新窗口会先向你确认缺失项。",
                all_warnings.join("；")
            )
        };
        let session_title = launch.title.clone().unwrap_or_default();
        let mut new_session = Map::new();
        new_session.insert("id".into(), Value::String(launch_session_id.clone()));
        new_session.insert("title".into(), Value::String(session_title.clone()));
        new_session.insert("workspace_id".into(), launch.workspace_id.clone());
        new_session.insert(
            "ws_note".into(),
            Value::String(launch.ws_note.clone().unwrap_or_default()),
        );
        new_session.insert(
            "model".into(),
            Value::String(launch.model.clone().unwrap_or_default()),
        );
        new_session.insert(
            "model_source".into(),
            Value::String(launch.model_source.clone().unwrap_or_default()),
        );
        let mut map = Map::new();
        map.insert("ok".into(), Value::Bool(true));
        map.insert("dry_run".into(), Value::Bool(false));
        map.insert("mode".into(), Value::String("api".into()));
        map.insert("handoff_id".into(), Value::String(handoff_id.clone()));
        map.insert("goal".into(), goal_value.clone());
        map.insert(
            "caller_agent".into(),
            Value::String(caller.agent_id.clone()),
        );
        map.insert("handoff_file".into(), Value::String(record_file.clone()));
        map.insert("record_file".into(), Value::String(record_file.clone()));
        map.insert("clipboard_set".into(), Value::Bool(clip_ok));
        map.insert("resume_decision".into(), resume_json.clone());
        map.insert(
            "relay_package".into(),
            relay_package_json(
                &goal_id,
                &handoff_id,
                &pkg,
                all_warnings,
                &size_report,
                &resume_json,
            ),
        );
        map.insert("new_session".into(), Value::Object(new_session));
        map.insert("capsule_status".into(), capsule_status_value.clone());
        map.insert(
            "next_steps".into(),
            Value::Array(vec![
                Value::String(format!(
                    "新会话「{session_title}」已自动创建并注入接力包（id={launch_session_id}），无需 Ctrl+V。"
                )),
                Value::String(relay_note),
                Value::String(
                    "新会话首条回复应逐项确认：所需能力是否齐全、用户长期指令是否复述；缺项它会先问用户。"
                        .into(),
                ),
                Value::String(
                    "监视目标会在新会话首次非心跳事件时自动切过去（交接状态已提前登记）。".into(),
                ),
                Value::String("旧窗口现在可以收工：把收尾做完，然后结束回合。".into()),
            ]),
        );
        return Ok(Value::Object(map));
    }

    // ---- launch (cli): PowerShell Start-Process opens an independent console window ----
    let mut cli_window_json: Option<Value> = None;
    if launch_mode == Launch::Cli {
        let window = launch_kimi_window_with(paths, runtime.platform, runtime.runner, &cwd);
        if !window.ok {
            let launch_error = window.error.clone().unwrap_or_default();
            update_relay_record_safely(
                paths,
                Some(record_file.as_str()),
                &UpdateRelayRecord {
                    target_session: Some(None),
                    status: Some("failed".to_string()),
                    error: window.error.clone(),
                },
            );
            let rollback_options = RollbackOptions {
                launch_outcome: "unknown".to_string(),
                preserve_goal: false,
                partial_session_id: None,
            };
            let cause = window
                .error
                .as_deref()
                .filter(|message| !message.is_empty())
                .unwrap_or("unknown");
            let recovery = rollback_safely(
                paths,
                &handoff_id,
                &cur_id,
                &goal_id,
                &prev,
                cause,
                &rollback_options,
            );
            if !handoff_file.is_empty() {
                let _ = std::fs::remove_file(&handoff_file);
            }
            let orphan = "（创建结果不明；请先查看会话列表，勿盲目重试）";
            let clipboard_note = clipboard_note(clip_ok, &record_file);
            let recovery_note = recovery_note(&recovery);
            return Err(Error::new(format!(
                "新会话/窗口启动失败：{launch_error}。{recovery_note}，消费文件已清理（交接ID：{handoff_id}；审计记录：{record_file}；{clipboard_note}）{orphan}"
            )));
        }
        cli_window_json = Some(window.to_json());
    }

    update_state_try(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| -> Result<()> {
            let Some(rec) = s
                .handoffs
                .iter_mut()
                .find(|h| h.get("id").and_then(Value::as_str) == Some(handoff_id.as_str()))
            else {
                return Err(Error::new(format!("交接 {handoff_id} 在启动成功后被裁剪")));
            };
            rec.fields
                .insert("status".into(), Value::String("launched".into()));
            rec.fields.insert("to".into(), Value::Null);
            rec.fields
                .insert("record_file".into(), Value::String(record_file.clone()));
            rec.fields
                .insert("handoff_file".into(), Value::String(handoff_file.clone()));
            rec.fields
                .insert("launched_at".into(), Value::from(now_ms()));
            rec.fields.insert(
                "warnings".into(),
                Value::Array(warnings.iter().cloned().map(Value::String).collect()),
            );
            Ok(())
        },
    )?;

    let delivered_audit = update_relay_record_safely(
        paths,
        Some(record_file.as_str()),
        &UpdateRelayRecord {
            target_session: Some(None),
            status: Some("launched".to_string()),
            error: None,
        },
    );
    let mut audit_update_error: Option<String> = if delivered_audit.ok {
        None
    } else {
        delivered_audit.error.clone()
    };
    let mut all_warnings = sorted_unique(&warnings);
    if let Some(error) = audit_update_error.take() {
        all_warnings.push(format!(
            "审计记录更新失败：{error}；会话状态已保存，请以 state 为准核对。"
        ));
    }
    if !clip_ok && launch_mode != Launch::Api {
        all_warnings.push("剪贴板未写入；请使用交接文件，不要要求用户 Ctrl+V。".to_string());
    }
    log(
        paths,
        &format!(
            "window switch: {} from= {} to= (manual) cwd= {} caps= {} dirs= {} warnings= {}",
            launch_mode.as_str(),
            cur_id,
            cwd,
            !pkg.capabilities.is_empty(),
            !pkg.user_directives.is_empty(),
            all_warnings.len()
        ),
    );
    let relay_note = if all_warnings.is_empty() {
        "接力包已包含所需能力与用户长期指令。".to_string()
    } else {
        format!(
            "注意：接力包有警告（{}），新窗口会先向你确认缺失项。",
            all_warnings.join("；")
        )
    };

    let mut map = Map::new();
    map.insert("ok".into(), Value::Bool(true));
    map.insert("dry_run".into(), Value::Bool(false));
    map.insert(
        "mode".into(),
        Value::String(launch_mode.as_str().to_string()),
    );
    map.insert("handoff_id".into(), Value::String(handoff_id.clone()));
    map.insert("goal".into(), goal_value);
    map.insert(
        "caller_agent".into(),
        Value::String(caller.agent_id.clone()),
    );
    map.insert("handoff_file".into(), Value::String(handoff_file.clone()));
    map.insert("record_file".into(), Value::String(record_file));
    map.insert("clipboard_set".into(), Value::Bool(clip_ok));
    map.insert("capsule_status".into(), capsule_status_value);
    map.insert("resume_decision".into(), resume_json.clone());
    map.insert(
        "relay_package".into(),
        relay_package_json(
            &goal_id,
            &handoff_id,
            &pkg,
            all_warnings,
            &size_report,
            &resume_json,
        ),
    );
    let next_steps = if launch_mode == Launch::Cli {
        if let Some(window) = cli_window_json {
            map.insert("new_window".into(), window);
        }
        let first = if clip_ok {
            "请提醒用户：到新窗口按 Ctrl+V 粘贴接力包并回车（提示词已在剪贴板；项目根也有交接文件）。"
                .to_string()
        } else {
            format!("剪贴板未写入；请提醒用户直接打开交接文件：{handoff_file}，不要按 Ctrl+V。")
        };
        vec![
            Value::String(first),
            Value::String(relay_note),
            Value::String("旧窗口现在可以收工：把收尾做完，然后结束回合。".into()),
            Value::String(
                "监视目标会在用户于新窗口发消息时自动切过去（也可用 session_id 精确指定）。".into(),
            ),
        ]
    } else {
        let first = if clip_ok {
            "launch=\"none\"：已写交接文件与接力记录、复制到剪贴板，但没有自动创建会话/窗口。"
                .to_string()
        } else {
            "launch=\"none\"：已写交接文件与接力记录，但剪贴板未写入；没有自动创建会话/窗口。"
                .to_string()
        };
        let second = if clip_ok {
            "请提示用户：新建/打开窗口后按 Ctrl+V＋回车，或让新窗口读取项目根的【灯塔协议】交接提示词.md。"
                .to_string()
        } else {
            format!("请让新窗口读取交接文件：{handoff_file}；不要使用空剪贴板粘贴。")
        };
        vec![
            Value::String(first),
            Value::String(second),
            Value::String(relay_note),
            Value::String("旧窗口现在可以收工。".into()),
        ]
    };
    map.insert("next_steps".into(), Value::Array(next_steps));
    Ok(Value::Object(map))
}

/// `preservePartialSession(targetId)` (mcp-server.mjs:1092-1114): keep the target session
/// registration after a partially created session failed, restoring the goal binding.
fn preserve_partial_session(
    paths: &Paths,
    handoff_id: &str,
    target_id: &str,
    cwd: &str,
    goal: &Goal,
    nested_migration: bool,
) -> (bool, Option<String>) {
    let result = update_state_try(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| -> Result<()> {
            let Some(rec) = s
                .handoffs
                .iter_mut()
                .find(|h| h.get("id").and_then(Value::as_str) == Some(handoff_id))
            else {
                return Err(Error::new(format!(
                    "交接 {handoff_id} 在恢复目标注册时被裁剪"
                )));
            };
            rec.fields
                .insert("to".into(), Value::String(target_id.to_string()));
            if !s.sessions.contains_key(target_id) {
                register_session(s, paths, target_id, Some(cwd), "server", "server", now_ms())?;
            }
            let goal_id = goal
                .get("id")
                .filter(|v| js_truthy(v))
                .map(js_string)
                .unwrap_or_default();
            if let Some(target) = s.sessions.get(target_id)
                && let Some(target_goal) = target.get_extra("goal_id").filter(|v| js_truthy(v))
            {
                let same_as_goal = matches!(target_goal, Value::String(s) if *s == goal_id);
                let same_as_default = matches!(
                    target_goal,
                    Value::String(s) if *s == default_goal_id(target_id)
                );
                if !same_as_goal && !same_as_default {
                    return Err(Error::new(format!(
                        "目标会话 {target_id} 已绑定其他目标 {}，拒绝覆盖",
                        js_string(target_goal)
                    )));
                }
            }
            upsert_goal_for_request(s, goal, target_id, nested_migration)?;
            if let Some(target) = s.sessions.get_mut(target_id) {
                target.set_extra("handoff_id", Value::String(handoff_id.to_string()));
                let has_status = target.get_extra("activation_status").is_some_and(js_truthy);
                if !has_status {
                    target.set_extra("activation_status", Value::String("pending".into()));
                }
            }
            Ok(())
        },
    );
    match result {
        Ok(_) => (true, None),
        Err(err) => {
            let message = err.message().to_string();
            log(
                paths,
                &format!(
                    "partial session registration failed: {} {} {}",
                    handoff_id, target_id, message
                ),
            );
            (false, Some(message))
        }
    }
}
