//! `context-guard.mjs` main flow (lines 151-452): 10 channels, exact ordering.

use serde_json::{Map, Value};

use lh_core::config::{Enforce, load_config};
use lh_core::error::{Error, Result};
use lh_core::governance::{
    PreToolOutcome, hook_payload_has_write_target, hook_post_tool_use_sess, hook_pre_tool_use,
    hook_stop_governance, hook_user_prompt_governance, project_root_from_cwd,
};
use lh_core::js::{format_js_number, js_number, js_string, js_trim, js_truthy};
use lh_core::lock::{UpdateOptions, update_state};
use lh_core::log::log;
use lh_core::measure::{MeasureResult, js_num_value, measure_session};
use lh_core::paths::{Paths, project_enabled};
use lh_core::register::{record_subagent_start, record_subagent_stop, register_session};
use lh_core::sessions::resolve_session_cwd;
use lh_core::state::{Alerts, Session, SessionStatus, load_state_with_now};
use lh_core::subagents::{reconcile_subagent_markers, running_subagents, subagent_markers_all};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::HookOutcome;
use crate::messages::{
    activation_message, soft_reminder, stale_measure_message, stale_stop_block_message,
    stop_block_message, subagent_stale_ups_message, subagent_wait_ups_message,
    unknown_limit_message,
};

const HOOK_UPDATE_OPTIONS: UpdateOptions = UpdateOptions {
    timeout_ms: None,
    required: false,
};

/// `field(payload, names)` (context-guard.mjs:41-49): payload, input_data, inputData in order;
/// undefined/null skipped; non-object sources carry no string keys.
fn field<'a>(payload: &'a Value, names: &[&str]) -> Option<&'a Value> {
    let mut sources: Vec<&'a Value> = Vec::new();
    for candidate in [
        Some(payload),
        payload.get("input_data"),
        payload.get("inputData"),
    ] {
        if let Some(v) = candidate
            && js_truthy(v)
        {
            sources.push(v);
        }
    }
    for src in sources {
        if let Some(obj) = src.as_object() {
            for name in names {
                if let Some(v) = obj.get(*name)
                    && !v.is_null()
                {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn string_trimmed_or_none(v: &Value) -> Option<String> {
    let s = js_string(v);
    let trimmed = js_trim(&s);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `sidOf(p)` (context-guard.mjs:51-54).
fn sid_of(payload: &Value) -> Option<String> {
    field(payload, &["session_id", "sessionId"]).and_then(string_trimmed_or_none)
}

fn non_main_transcript_agent(payload: &Value) -> Option<String> {
    let tp =
        field(payload, &["transcript_path", "transcriptPath"]).and_then(string_trimmed_or_none)?;
    let parts: Vec<&str> = tp.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let file = parts[parts.len() - 1];
    let parent = parts[parts.len() - 2];
    if file.eq_ignore_ascii_case("wire.jsonl") && !parent.is_empty() && parent != "main" {
        Some(parent.to_string())
    } else {
        None
    }
}

/// `agentNameOf(p)` (context-guard.mjs:56-59).
fn agent_name_of(payload: &Value) -> Option<String> {
    field(payload, &["agentId", "agent_id", "agentName", "agent_name"])
        .and_then(string_trimmed_or_none)
}

/// JS `Number(x) || 0` for alert counters / timestamps: NaN and 0 both yield 0.
fn num_truthy_or_zero(v: Option<&Value>) -> f64 {
    match v {
        None => 0.0,
        Some(val) => {
            let n = js_number(val);
            if n.is_finite() && n != 0.0 { n } else { 0.0 }
        }
    }
}

fn token_log_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "?".to_string(),
        Some(Value::Number(n)) => format_js_number(n.as_f64().unwrap_or(f64::NAN)),
        Some(other) => js_string(other),
    }
}

#[derive(Default)]
struct OutFlags {
    announce: bool,
    soft: bool,
    unknown: bool,
    block: bool,
    stale_remind: bool,
    log_line: Option<String>,
    gov_block: Option<&'static str>,
    gov_lines: Vec<String>,
}

struct MutatorResult {
    out: OutFlags,
    sess: Session,
    cwd: Option<String>,
}

/// Channel outcome for the `subagent-start` / `subagent-stop` branch (162-187).
fn subagent_channel(
    channel: &str,
    payload: &Value,
    paths: &Paths,
    session_id: &str,
    now: i64,
) -> Result<HookOutcome> {
    let agent_name = agent_name_of(payload);
    let disk_cwd = resolve_session_cwd(paths, session_id);
    let cwd_source = if disk_cwd.is_some() {
        "disk"
    } else {
        "payload"
    };
    let mut registration_error: Option<String> = None;
    let recovered = update_state(paths, &HOOK_UPDATE_OPTIONS, |s| {
        if let Err(err) = register_session(
            s,
            paths,
            session_id,
            disk_cwd.as_deref(),
            channel,
            cwd_source,
            now,
        ) {
            registration_error = Some(err.message().to_string());
        }
        if channel == "subagent-start" {
            let stale = reconcile_subagent_markers(paths, s, session_id, now);
            record_subagent_start(s, session_id, agent_name.as_deref(), now);
            stale
        } else {
            record_subagent_stop(s, session_id, agent_name.as_deref(), now);
            reconcile_subagent_markers(paths, s, session_id, now)
        }
    })?;
    if let Some(recovered) = recovered
        && !recovered.is_empty()
    {
        log(
            paths,
            &format!("subagent-recovered {} {}", session_id, recovered.join(",")),
        );
    }
    if let Some(err) = &registration_error {
        log(
            paths,
            &format!(
                "guard-registration-error: {} {} {}",
                channel, session_id, err
            ),
        );
    }
    log(
        paths,
        &format!(
            "{} {} {}",
            channel,
            session_id,
            agent_name.as_deref().unwrap_or("")
        ),
    );
    Ok(HookOutcome::ok())
}

/// Unified Pre provenance tail wrapper: covers EVERY Pre `exit_code == 0` allow return path
/// (including `!project_on` early return) and never records on Pre `exit_code != 0` blocks.
/// On real proof-write failure converts Pre to `exit_code = 2` (fail-closed before tool execution).
pub(crate) fn run_hook_inner(
    channel: &str,
    payload: &Value,
    paths: &Paths,
    now: i64,
) -> Result<HookOutcome> {
    let dispatched = run_hook_dispatch(channel, payload, paths, now);
    if channel != "pre-tool-use" {
        return dispatched;
    }
    if let Ok(out) = &dispatched
        && out.exit_code != 0
    {
        return dispatched;
    }
    let Some(session_id) = sid_of(payload) else {
        return dispatched;
    };
    match lh_core::caller::record_pending_caller_tool_call(paths, &session_id, payload, now) {
        Ok(()) => dispatched,
        Err(err) => {
            log(
                paths,
                &format!(
                    "caller-provenance-record-failed {session_id} exit2 {}",
                    err.message()
                ),
            );
            Ok(HookOutcome {
                exit_code: 2,
                stdout: String::new(),
                stderr: format!(
                    "来源凭据登记写盘失败，为防冒充已阻止本次工具执行，请稍后重试（{}）。\n",
                    err.message()
                ),
            })
        }
    }
}

fn run_hook_dispatch(
    channel: &str,
    payload: &Value,
    paths: &Paths,
    now: i64,
) -> Result<HookOutcome> {
    let Some(session_id) = sid_of(payload) else {
        log(paths, &format!("guard: missing session_id {}", channel));
        return Ok(HookOutcome::ok());
    };

    if channel == "subagent-start" || channel == "subagent-stop" {
        return subagent_channel(channel, payload, paths, &session_id, now);
    }

    if channel == "user-prompt-submit"
        && let Some(owner) = lh_core::subagents::non_main_prompt_owner(paths, &session_id, now)
    {
        log(
            paths,
            &format!(
                "skip user-prompt-submit {} non-main prompt owner: {}",
                session_id, owner
            ),
        );
        return Ok(HookOutcome::ok());
    }

    if channel == "user-prompt-submit"
        && let Some(line) =
            crate::subagent_wait::subagent_wait_delivery_recheck_line(paths, &session_id, payload)
    {
        log(paths, &format!("subagent-wait-ups-recheck {session_id}"));
        return Ok(HookOutcome {
            exit_code: 0,
            stdout: format!("{line}\n"),
            stderr: String::new(),
        });
    }

    if channel == "user-prompt-submit" && lh_core::governance::hook::is_steer_payload(payload) {
        return Ok(HookOutcome::ok());
    }

    let payload_cwd: Option<String> = field(payload, &["cwd"]).and_then(string_trimmed_or_none);

    let cfg = load_config(paths)?;
    let disk_cwd = resolve_session_cwd(paths, &session_id);
    let project_on = disk_cwd
        .as_deref()
        .map(|c| project_enabled(c, &cfg))
        .unwrap_or(false);
    if !project_on
        && matches!(
            channel,
            "heartbeat"
                | "post-tool-use"
                | "pre-tool-use"
                | "stop"
                | "pre-compact"
                | "post-compact"
        )
    {
        return Ok(HookOutcome::ok());
    }

    if channel == "stop"
        && let Some(agent_dir) = non_main_transcript_agent(payload)
    {
        log(
            paths,
            &format!(
                "skip stop {} non-main transcript agent: {}",
                session_id, agent_dir
            ),
        );
        return Ok(HookOutcome::ok());
    }

    let mut snap = load_state_with_now(paths, now)?;
    let mut sess0: Option<Session> = snap.sessions.get(&session_id).cloned();
    if let Some(s0) = &sess0 {
        let has_markers = !subagent_markers_all(Some(s0)).is_empty();
        if has_markers
            && matches!(
                channel,
                "user-prompt-submit" | "heartbeat" | "stop" | "session-start" | "session-end"
            )
        {
            let recovered = update_state(paths, &HOOK_UPDATE_OPTIONS, |s| {
                reconcile_subagent_markers(paths, s, &session_id, now)
            })?;
            if let Some(recovered) = recovered
                && !recovered.is_empty()
            {
                log(
                    paths,
                    &format!("subagent-recovered {} {}", session_id, recovered.join(",")),
                );
                snap = load_state_with_now(paths, now)?;
                sess0 = snap.sessions.get(&session_id).cloned();
            }
        }
    }

    let mut post_stdout = String::new();
    if channel == "post-tool-use" {
        let l15_hook = catch_unwind(AssertUnwindSafe(|| {
            crate::l15_guard::maybe_run_l15_post_tool_use(
                paths,
                &session_id,
                sess0.as_ref(),
                &cfg,
                project_on,
                now,
            );
        }));
        if l15_hook.is_err() {
            log(
                paths,
                &format!("l15-error post-tool-use panic {}", session_id),
            );
        }
        let gov_steer_hook = catch_unwind(AssertUnwindSafe(|| {
            crate::gov_steer::maybe_run_l10_gov_post_tool_use(
                paths,
                &session_id,
                sess0.as_ref(),
                payload,
                &cfg,
                project_on,
                now,
            );
        }));
        if gov_steer_hook.is_err() {
            log(
                paths,
                &format!("l10-gov-steer post-tool-use panic {}", session_id),
            );
        }
        let boss_req_hook = catch_unwind(AssertUnwindSafe(|| {
            crate::boss_req_steer::maybe_run_boss_req_post_tool_use(
                paths,
                &session_id,
                sess0.as_ref(),
                payload,
                &cfg,
                project_on,
                now,
            );
        }));
        if boss_req_hook.is_err() {
            log(
                paths,
                &format!("boss-req-steer post-tool-use panic {}", session_id),
            );
        }
        // R8 subagent wait guard runs at PostToolUse (exact tool_call_id wire ownership) and returns
        // at most one hookSpecificOutput JSON object via stdout; L15/gov_steer Post helpers return ()
        // and only use loopback HTTP `/steer` + `state.json`, never process stdout.
        let wait_post = catch_unwind(AssertUnwindSafe(|| {
            crate::subagent_wait::post_tool_wait_intervention(
                paths,
                &session_id,
                &cfg,
                payload,
                now,
            )
        }));
        match wait_post {
            Ok(Ok(Some(outcome))) => {
                post_stdout = outcome.stdout;
            }
            Ok(Ok(None)) => {}
            Ok(Err(err)) => {
                log(
                    paths,
                    &format!("subagent-wait post error {} {}", session_id, err.message()),
                );
            }
            Err(_) => {
                log(paths, &format!("subagent-wait post panic {}", session_id));
            }
        }
    }

    // Subagent isolation skips context/stop/compaction/unknown channels as before, but NEVER skips
    // real tool-invocation PreToolUse/PostToolUse events (those carry tool_name and run deny/scope audit).
    let tool_invocation_event = matches!(channel, "pre-tool-use" | "post-tool-use")
        && field(payload, &["tool_name"])
            .map(js_truthy)
            .unwrap_or(false);
    let subagents_running = running_subagents(paths, &session_id, sess0.as_ref(), now);
    if !subagents_running.is_empty()
        && !matches!(
            channel,
            "user-prompt-submit" | "heartbeat" | "session-start" | "session-end"
        )
        && !tool_invocation_event
    {
        let ids: Vec<&str> = subagents_running
            .iter()
            .map(|marker| marker.agent_id.as_str())
            .collect();
        log(
            paths,
            &format!(
                "skip {} {} subagent running: {}",
                channel,
                session_id,
                ids.join(",")
            ),
        );
        return Ok(HookOutcome {
            exit_code: 0,
            stdout: post_stdout,
            stderr: String::new(),
        });
    }

    if channel == "pre-tool-use" {
        let outcome: PreToolOutcome = if cfg.governance_enabled
            && let Some(disk_cwd_ref) = disk_cwd.as_deref()
        {
            let project_root = project_root_from_cwd(disk_cwd_ref);
            let gov = catch_unwind(AssertUnwindSafe(|| {
                hook_pre_tool_use(paths, &snap, &session_id, &project_root, &cfg, payload, now)
            }));
            match gov {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(err)) => {
                    log(
                        paths,
                        &format!("governance error pre-tool-use: {}", err.message()),
                    );
                    PreToolOutcome::ok()
                }
                Err(_) => {
                    log(paths, "governance error pre-tool-use: panic");
                    PreToolOutcome::ok()
                }
            }
        } else {
            PreToolOutcome::ok()
        };
        if outcome.block {
            return Ok(HookOutcome {
                exit_code: 2,
                stdout: outcome.stdout,
                stderr: outcome.stderr,
            });
        }
        return Ok(HookOutcome::ok());
    }

    let last_persist = num_truthy_or_zero(snap.extra.get("last_persist"));
    let gov_post_audit = channel == "post-tool-use"
        && cfg.governance_enabled
        && project_on
        && hook_payload_has_write_target(payload);
    if channel == "post-tool-use"
        && !gov_post_audit
        && sess0.is_some()
        && (now as f64) - last_persist < 10000.0
    {
        return Ok(HookOutcome {
            exit_code: 0,
            stdout: post_stdout,
            stderr: String::new(),
        });
    }

    let need_measure = project_on && matches!(channel, "user-prompt-submit" | "stop" | "heartbeat");
    let sess0_measure: Option<Value> = sess0
        .as_ref()
        .and_then(|s| s.measure.clone())
        .map(Value::Object);
    let m: Option<MeasureResult> = if need_measure {
        measure_session(paths, &session_id, &cfg, sess0_measure.as_ref(), now)
    } else {
        None
    };

    let mut registration_error: Option<String> = None;
    let mut log_registration_error = false;
    let cwd_source = if disk_cwd.is_some() {
        "disk"
    } else {
        "payload"
    };
    let gov_project_root = if channel == "post-tool-use" && cfg.governance_enabled && project_on {
        disk_cwd.as_deref().map(project_root_from_cwd)
    } else {
        None
    };
    let mut gov_panic = false;
    let mut risk_ups_line: Option<String> = None;
    let mut boss_ups_line: Option<String> = None;
    let mut boss_compact_ups_line: Option<String> = None;
    let mut stop_unreviewed_count: usize = 0usize;
    let mut boss_stop_detail: String = String::new();
    let is_subagent_hook_payload = non_main_transcript_agent(payload).is_some()
        || agent_name_of(payload).is_some_and(|a| a != "main");
    let is_real_non_steer_prompt = !lh_core::governance::hook::is_steer_payload(payload)
        && lh_core::governance::hook::message_text_of(payload)
            .as_deref()
            .map(lh_core::governance::hook::is_real_user_text)
            .unwrap_or(false);
    let update_result = update_state(paths, &HOOK_UPDATE_OPTIONS, |s| -> Option<MutatorResult> {
        if let Err(err) = register_session(
            s,
            paths,
            &session_id,
            disk_cwd.as_deref(),
            channel,
            cwd_source,
            now,
        ) {
            registration_error = Some(err.message().to_string());
        }
        if !s.sessions.contains_key(&session_id) {
            return None;
        }
        let pre_can_prompt = project_on
            && s.sessions
                .get(&session_id)
                .map(|se| se.status == SessionStatus::Active && !skip_truthy_for(se))
                .unwrap_or(false);
        let pre_goal_id = s
            .sessions
            .get(&session_id)
            .and_then(|se| se.goal_id())
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .map(str::to_string);
        if channel == "user-prompt-submit"
            && cfg.governance_enabled
            && pre_can_prompt
            && !is_subagent_hook_payload
            && is_real_non_steer_prompt
            && let Some(gid) = &pre_goal_id
        {
            risk_ups_line = lh_core::risk_consent::risk_consent_ups_line(s, gid, now);
            if cfg.boss_requirement_guard_enabled() {
                if let Err(err) = lh_core::governance::boss_reqs::reconcile_goal_boss_reqs_in_state(
                    s,
                    paths,
                    &session_id,
                    gid,
                    now,
                ) {
                    log(
                        paths,
                        &format!(
                            "boss-req-ups-reconcile-error {session_id} {}",
                            err.message()
                        ),
                    );
                }
                let entries = lh_core::governance::boss_reqs::stored_boss_reqs_entries(s, gid);
                boss_ups_line = lh_core::governance::boss_reqs::boss_reqs_ups_line(&entries, 6);
                let compact_pending = s
                    .sessions
                    .get(&session_id)
                    .and_then(|se| se.get_extra("boss_req_compact_pending"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if compact_pending {
                    boss_compact_ups_line =
                        lh_core::governance::boss_reqs::boss_reqs_compact_ups_line(&entries);
                    if let Some(se) = s.sessions.get_mut(&session_id) {
                        se.extra.remove("boss_req_compact_pending");
                    }
                }
            }
        }
        if channel == "stop"
            && cfg.governance_enabled
            && pre_can_prompt
            && cfg.boss_requirement_guard_enabled()
            && !is_subagent_hook_payload
            && let Some(gid) = &pre_goal_id
        {
            if let Err(err) = lh_core::governance::boss_reqs::reconcile_goal_boss_reqs_in_state(
                s,
                paths,
                &session_id,
                gid,
                now,
            ) {
                log(
                    paths,
                    &format!(
                        "boss-req-stop-reconcile-error {session_id} {}",
                        err.message()
                    ),
                );
            }
            let entries = lh_core::governance::boss_reqs::stored_boss_reqs_entries(s, gid);
            let unrev = lh_core::governance::boss_reqs::unreviewed_entries(&entries);
            stop_unreviewed_count = unrev.len();
            boss_stop_detail = unrev
                .iter()
                .take(6)
                .map(|e| {
                    format!(
                        "[{}] {}",
                        e.get("req_id").and_then(Value::as_str).unwrap_or(""),
                        e.get("preview").and_then(Value::as_str).unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join("；");
        }
        let sess = s
            .sessions
            .get_mut(&session_id)
            .expect("session existence checked above");

        if let Some(reg_err) = registration_error.as_deref() {
            let previous_same = matches!(
                sess.extra.get("registration_error"),
                Some(Value::String(prev)) if prev == reg_err
            );
            let prev_log_at = num_truthy_or_zero(sess.extra.get("registration_error_logged_at"));
            let should_log = !previous_same || (now as f64) - prev_log_at > 600000.0;
            log_registration_error = should_log;
            sess.set_extra("registration_error", Value::String(reg_err.to_string()));
            if should_log {
                sess.set_extra("registration_error_logged_at", Value::from(now));
            }
        } else {
            sess.extra.remove("registration_error");
            sess.extra.remove("registration_error_logged_at");
        }

        if let Some(pc) = &payload_cwd {
            let hint_truthy = sess.extra.get("cwd_hint").map(js_truthy).unwrap_or(false);
            if !hint_truthy {
                sess.set_extra("cwd_hint", Value::String(pc.clone()));
            }
        }

        if channel == "user-prompt-submit" {
            let awaiting = matches!(
                sess.extra.get("activation_status"),
                Some(Value::String(v)) if v == "pending" || v == "delivered"
            );
            if awaiting {
                sess.set_extra("activation_status", Value::String("prompt_seen".into()));
                sess.set_extra("first_prompt_seen_at", Value::from(now));
            }
        }

        let skip_truthy = sess.extra.get("skip_until").map(js_truthy).unwrap_or(false);
        if skip_truthy {
            let skip_until = sess.extra.get("skip_until").map(js_number).unwrap_or(0.0);
            if (now as f64) >= skip_until {
                sess.set_extra("skip_until", Value::from(0));
                sess.set_extra("skip_reason", Value::Null);
                sess.alerts = Alerts::default();
            }
        }

        if let Some(mm) = &m
            && let Value::Object(cache) = mm.cache.to_value()
        {
            sess.measure = Some(cache);
        }

        if let Some(mm) = &m
            && let Some(pct) = mm.pct
            && mm.fresh
        {
            let prev = sess.alerts.get("last_pct").cloned().unwrap_or(Value::Null);
            let prev_number = match &prev {
                Value::Null => None,
                other => Some(js_number(other)),
            };
            let low_reset = prev_number.map(|p| pct < p - 15.0).unwrap_or(false)
                || pct < cfg.threshold * 100.0 * 0.8;
            if low_reset {
                sess.alerts.set("soft", Value::Bool(false));
                sess.alerts.set("stop", Value::Bool(false));
                sess.alerts.set("soft_band", Value::Null);
            }
            sess.alerts.set("last_pct", js_num_value(pct));
            if mm.limit_known {
                sess.alerts.set("unknown_limit", Value::Bool(false));
            }
            let source_val = if mm.source.is_empty() {
                Value::Null
            } else {
                Value::String(mm.source.clone())
            };
            sess.alerts.set("last_measure_source", source_val);
        }

        let mut out = OutFlags::default();

        if channel == "user-prompt-submit"
            && project_on
            && !sess
                .extra
                .get("id_announced")
                .map(js_truthy)
                .unwrap_or(false)
        {
            sess.set_extra("id_announced", Value::Bool(true));
            out.announce = true;
        }
        if channel == "session-start" {
            sess.set_extra("id_announced", Value::Bool(false));
            sess.subagents = Map::new();
            sess.set_extra("subagent_last_seen", Value::from(0));
        }

        let over = m
            .as_ref()
            .map(|mm| {
                mm.fresh
                    && mm.limit_known
                    && mm.pct.map(|p| p >= cfg.threshold * 100.0).unwrap_or(false)
            })
            .unwrap_or(false);
        let band: Option<f64> = if over {
            let pct = m.as_ref().and_then(|mm| mm.pct).unwrap_or(0.0);
            let raw = (pct - cfg.threshold * 100.0) / cfg.reminder_step_pct as f64;
            Some(raw.floor().max(0.0))
        } else {
            None
        };
        let previous_soft_band: f64 = match sess.alerts.get("soft_band") {
            Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()).unwrap_or(0.0),
            _ => 0.0,
        };
        let active = sess.status == SessionStatus::Active;
        let can_prompt = active && !skip_truthy_for(sess) && project_on;

        let measure_age: Option<f64> = m.as_ref().and_then(|mm| mm.age_ms);
        let measure_stale = m
            .as_ref()
            .map(|mm| !mm.fresh && mm.session_busy && mm.age_ms.is_some())
            .unwrap_or(false);
        let stale_warn = measure_stale
            && measure_age
                .map(|a| a >= cfg.stale_remind_ms as f64)
                .unwrap_or(false);
        let stale_block = measure_stale
            && measure_age
                .map(|a| a >= cfg.stale_block_ms as f64)
                .unwrap_or(false);

        if channel == "user-prompt-submit"
            && can_prompt
            && stale_warn
            && let Some(age) = measure_age
        {
            let last_at = num_truthy_or_zero(sess.alerts.get("measure_invalid_at"));
            if (now as f64) - last_at >= cfg.stale_remind_interval_ms as f64 {
                sess.alerts.set("measure_invalid_at", Value::from(now));
                let count = num_truthy_or_zero(sess.alerts.get("measure_invalid_count")) + 1.0;
                sess.alerts
                    .set("measure_invalid_count", js_num_value(count));
                out.stale_remind = true;
                let source = m
                    .as_ref()
                    .map(|mm| {
                        if mm.source.is_empty() {
                            "unknown".to_string()
                        } else {
                            mm.source.clone()
                        }
                    })
                    .unwrap_or_else(|| "unknown".to_string());
                let tokens = m.as_ref().map(|mm| mm.tokens).unwrap_or(0.0);
                out.log_line = Some(format!(
                    "stale-measure-reminder {} age={}s source={} tokens={} count={}",
                    session_id,
                    format_js_number((age / 1000.0 + 0.5).floor()),
                    source,
                    format_js_number(tokens),
                    format_js_number(count)
                ));
            }
        }

        if channel == "user-prompt-submit"
            && can_prompt
            && over
            && let Some(band_value) = band
        {
            let soft_flag = sess.alerts.get("soft").map(js_truthy).unwrap_or(false);
            if !soft_flag || band_value > previous_soft_band {
                sess.alerts.set("soft", Value::Bool(true));
                sess.alerts.set("soft_band", js_num_value(band_value));
                let pct = m.as_ref().and_then(|mm| mm.pct).unwrap_or(0.0);
                sess.alerts.set("last_soft_pct", js_num_value(pct));
                let count = num_truthy_or_zero(sess.alerts.get("soft_count")) + 1.0;
                sess.alerts.set("soft_count", js_num_value(count));
                if band_value > previous_soft_band {
                    sess.alerts.set("stop", Value::Bool(false));
                }
                out.soft = true;
                out.log_line = Some(format!(
                    "soft-reminder {} {}% band={} count={}",
                    session_id,
                    format_js_number(pct),
                    format_js_number(band_value),
                    format_js_number(count)
                ));
            }
        }

        if channel == "user-prompt-submit"
            && can_prompt
            && !sess
                .alerts
                .get("unknown_limit")
                .map(js_truthy)
                .unwrap_or(false)
            && let Some(mm) = &m
            && !mm.limit_known
            && mm.tokens >= cfg.unknown_limit_warn_tokens as f64
        {
            sess.alerts.set("unknown_limit", Value::Bool(true));
            out.unknown = true;
        }

        if channel == "user-prompt-submit" && cfg.governance_enabled && project_on && can_prompt {
            let gov = catch_unwind(AssertUnwindSafe(|| {
                hook_user_prompt_governance(&mut *sess, &cfg, payload, now)
            }));
            match gov {
                Ok(gov_lines) => out.gov_lines.extend(gov_lines),
                Err(_) => gov_panic = true,
            }
            if let Some(line) = risk_ups_line.take() {
                out.gov_lines.push(line);
            }
            if let Some(line) = boss_ups_line.take() {
                out.gov_lines.push(line);
            }
            if let Some(line) = boss_compact_ups_line.take() {
                out.gov_lines.push(line);
            }
        }

        if channel == "stop"
            && can_prompt
            && over
            && let Some(band_value) = band
        {
            let persistent = cfg.enforce == Enforce::EveryTurn || band_value >= 1.0;
            if persistent {
                let last_block = num_truthy_or_zero(sess.alerts.get("last_stop_block_at"));
                if (now as f64) - last_block > 20000.0 {
                    out.block = true;
                    sess.alerts.set("last_stop_block_at", Value::from(now));
                    let count = num_truthy_or_zero(sess.alerts.get("stop_blocks")) + 1.0;
                    sess.alerts.set("stop_blocks", js_num_value(count));
                    let pct = m.as_ref().and_then(|mm| mm.pct).unwrap_or(0.0);
                    out.log_line = Some(format!(
                        "stop-block {} {}% band={} count={}",
                        session_id,
                        format_js_number(pct),
                        format_js_number(band_value),
                        format_js_number(count)
                    ));
                }
            } else if !sess.alerts.get("stop").map(js_truthy).unwrap_or(false) {
                out.block = true;
                sess.alerts.set("stop", Value::Bool(true));
                let count = num_truthy_or_zero(sess.alerts.get("stop_blocks")) + 1.0;
                sess.alerts.set("stop_blocks", js_num_value(count));
                let pct = m.as_ref().and_then(|mm| mm.pct).unwrap_or(0.0);
                out.log_line = Some(format!(
                    "stop-block {} {}% band={} count={}",
                    session_id,
                    format_js_number(pct),
                    format_js_number(band_value),
                    format_js_number(count)
                ));
            }
        }
        if channel == "stop"
            && can_prompt
            && stale_block
            && !out.block
            && let Some(age) = measure_age
        {
            let last_block = num_truthy_or_zero(sess.alerts.get("last_stop_block_at"));
            if (now as f64) - last_block > 20000.0 {
                out.block = true;
                sess.alerts.set("last_stop_block_at", Value::from(now));
                let count = num_truthy_or_zero(sess.alerts.get("measure_blocks")) + 1.0;
                sess.alerts.set("measure_blocks", js_num_value(count));
                out.log_line = Some(format!(
                    "stop-block-stale {} age={}s count={}",
                    session_id,
                    format_js_number((age / 1000.0 + 0.5).floor()),
                    format_js_number(count)
                ));
            }
        }

        if channel == "stop" && cfg.governance_enabled && project_on && can_prompt {
            let core_blocked = out.block;
            let gov = catch_unwind(AssertUnwindSafe(|| {
                hook_stop_governance(&mut *sess, &cfg, now, core_blocked, stop_unreviewed_count)
            }));
            match gov {
                Ok(gov_result) => {
                    if gov_result.block_new.is_some() {
                        out.block = true;
                        out.gov_block = gov_result.block_new;
                    }
                }
                Err(_) => gov_panic = true,
            }
        }

        if channel == "pre-compact" {
            sess.set_extra("pre_compact_at", Value::from(now));
            let tc = field(payload, &["tokenCount", "token_count"])
                .map(js_number)
                .unwrap_or(f64::NAN);
            let tokens_value = if tc.is_finite() {
                js_num_value(tc)
            } else {
                match &m {
                    Some(mm) => js_num_value(mm.tokens),
                    None => Value::Null,
                }
            };
            sess.set_extra("pre_compact_tokens", tokens_value);
            sess.set_extra("compaction_pending", Value::Bool(true));
            sess.alerts.set("soft", Value::Bool(false));
            sess.alerts.set("stop", Value::Bool(false));
        }
        if channel == "post-compact" {
            sess.set_extra("last_compaction_at", Value::from(now));
            sess.set_extra("boss_req_compact_pending", Value::Bool(true));
            let after = field(payload, &["estimatedTokenCount", "estimated_token_count"])
                .map(js_number)
                .unwrap_or(f64::NAN);
            let tokens_after = if after.is_finite() {
                js_num_value(after)
            } else {
                Value::Null
            };
            sess.set_extra("tokens_after", tokens_after);
            sess.set_extra("compaction_pending", Value::Bool(false));
            sess.measure = None;
            sess.alerts = Alerts::default();
        }
        let mut clear_current = false;
        if channel == "session-end" {
            sess.set_extra("ended_at", Value::from(now));
            if sess.status != SessionStatus::HandedOff {
                sess.status = SessionStatus::Ended;
            }
            if s.current.as_deref() == Some(session_id.as_str()) {
                clear_current = true;
            }
            sess.subagents = Map::new();
            sess.set_extra("subagent_last_seen", Value::from(0));
        }

        if channel == "heartbeat"
            && project_on
            && let Some(mm) = &m
        {
            let last_val = sess.extra.get("log_last").cloned();
            let last_truthy = last_val.as_ref().map(js_truthy).unwrap_or(false);
            let last_obj = if last_truthy {
                last_val.as_ref().and_then(Value::as_object)
            } else {
                None
            };
            let last_pct = last_obj
                .and_then(|o| o.get("pct"))
                .filter(|v| !v.is_null())
                .map(js_number);
            let pct = mm.pct;
            let changed = !last_truthy
                || (last_pct.is_none() != pct.is_none())
                || match (last_pct, pct) {
                    (Some(lp), Some(p)) => (p - lp).abs() >= 1.0,
                    _ => false,
                };
            let last_at = last_obj
                .and_then(|o| o.get("at"))
                .map(js_number)
                .map(|n| if n.is_finite() && n != 0.0 { n } else { 0.0 })
                .unwrap_or(0.0);
            if changed || (now as f64) - last_at > 600000.0 {
                let mut log_last = Map::new();
                log_last.insert("pct".into(), pct.map(js_num_value).unwrap_or(Value::Null));
                log_last.insert("at".into(), Value::from(now));
                sess.set_extra("log_last", Value::Object(log_last));
                let pct_string = match pct {
                    Some(p) => format!("{}%", format_js_number(p)),
                    None => "unknown".to_string(),
                };
                let mut line = format!("heartbeat {} {}", session_id, pct_string);
                if !mm.limit_known {
                    let model = mm
                        .model
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "no alias".to_string());
                    line.push_str(&format!(" (limit unknown: {})", model));
                }
                if mm.stale {
                    line.push_str(" (stale)");
                }
                out.log_line = Some(line);
            }
        }

        if channel == "post-tool-use"
            && cfg.governance_enabled
            && project_on
            && let Some(root) = &gov_project_root
        {
            let gov = catch_unwind(AssertUnwindSafe(|| {
                hook_post_tool_use_sess(&mut *sess, root, disk_cwd.as_deref(), payload, now);
            }));
            if gov.is_err() {
                gov_panic = true;
            }
        }

        let cwd_out = match &disk_cwd {
            Some(c) => Some(c.clone()),
            None => {
                let source_is_disk = matches!(
                    sess.extra.get("cwd_source"),
                    Some(Value::String(v)) if v == "disk"
                );
                if source_is_disk {
                    match sess.extra.get("cwd") {
                        Some(Value::String(c)) if !c.is_empty() => Some(c.clone()),
                        _ => None,
                    }
                } else {
                    None
                }
            }
        };
        let sess_clone = sess.clone();
        if clear_current {
            s.current = None;
        }
        s.extra.insert("last_persist".into(), Value::from(now));
        Some(MutatorResult {
            out,
            sess: sess_clone,
            cwd: cwd_out,
        })
    })?;

    let Some(Some(result)) = update_result else {
        return Ok(HookOutcome {
            exit_code: 0,
            stdout: post_stdout,
            stderr: String::new(),
        });
    };
    let out = result.out;
    let sess = result.sess;
    let cwd = result.cwd;
    if gov_panic {
        log(paths, "governance error: hook governance branch panicked");
    }

    if let Some(line) = &out.log_line {
        log(paths, line);
    }
    if let Some(reg_err) = registration_error.as_deref()
        && log_registration_error
    {
        log(
            paths,
            &format!("guard-registration-error: {} {}", session_id, reg_err),
        );
    }

    if channel == "user-prompt-submit" {
        let mut lines: Vec<String> = Vec::new();
        if let Some(reg_err) = registration_error.as_deref() {
            lines.push(format!(
                "【灯塔目标注册异常】{reg_err}\n目标身份需修复，但上下文测量与提醒仍继续；不要因本错误停用 Stop 或改读其他目标档案。"
            ));
        }
        if out.announce && registration_error.is_none() {
            lines.push(activation_message(&session_id, cwd.as_deref(), &sess)?);
        }
        if out.unknown
            && let Some(mm) = &m
        {
            lines.push(unknown_limit_message(mm, &session_id));
        }
        if out.soft
            && let Some(mm) = &m
        {
            if !subagents_running.is_empty() {
                let ids: Vec<&str> = subagents_running
                    .iter()
                    .map(|mk| mk.agent_id.as_str())
                    .collect();
                lines.push(subagent_wait_ups_message(
                    mm.pct,
                    subagents_running.len(),
                    &ids.join("、"),
                    &session_id,
                ));
            } else {
                lines.push(soft_reminder(mm, &session_id, cwd.as_deref(), &sess)?);
            }
        }
        if out.stale_remind
            && let Some(mm) = &m
        {
            if !subagents_running.is_empty() {
                let ids: Vec<&str> = subagents_running
                    .iter()
                    .map(|mk| mk.agent_id.as_str())
                    .collect();
                lines.push(subagent_stale_ups_message(
                    subagents_running.len(),
                    &ids.join("、"),
                    &session_id,
                ));
            } else {
                lines.push(stale_measure_message(
                    mm,
                    &session_id,
                    cwd.as_deref(),
                    &sess,
                )?);
            }
        }
        for line in &out.gov_lines {
            lines.push(line.clone());
        }
        if !lines.is_empty() {
            return Ok(HookOutcome {
                exit_code: 0,
                stdout: format!("{}\n", lines.join("\n")),
                stderr: String::new(),
            });
        }
        return Ok(HookOutcome::ok());
    }

    if channel == "stop" {
        if out.block {
            if let Some(kind) = out.gov_block {
                let stderr = match kind {
                    "hard_stop" => {
                        "已判定 hard_stop，必须向用户说明并停下（本回合已拦一次；下一次用户输入后可再判）。说明时讲清问题点、你的意见与建议选项，供用户裁决。\n"
                            .to_string()
                    }
                    "boss_requirement_unreviewed" => {
                        crate::messages::boss_requirement_unreviewed_stop_message(&boss_stop_detail)
                    }
                    _ => "写集审计：strict 模式存在未处理的阻断类违规（out_of_scope / unbatched_write / task_total_exceeded）。请用 declare_write_scope（含 extend_of）纳入路径、begin_write_batch 申报并用 record_scope_evidence 结清，或按用户确认回滚越界改动；跨出声明边界属 C 级，需询问用户。\n".to_string(),
                };
                return Ok(HookOutcome {
                    exit_code: 2,
                    stdout: String::new(),
                    stderr,
                });
            }
            let measure_blocks_truthy = sess
                .alerts
                .get("measure_blocks")
                .map(js_truthy)
                .unwrap_or(false);
            let msg = match &m {
                Some(mm) if !mm.fresh && measure_blocks_truthy => {
                    stale_stop_block_message(mm, &session_id, cwd.as_deref(), &sess)?
                }
                Some(mm) => stop_block_message(mm, &session_id, cwd.as_deref(), &sess)?,
                None => return Err(Error::new("stop block without measurement")),
            };
            let mut stderr = msg;
            if let Some(reg_err) = registration_error.as_deref() {
                stderr.push_str(&format!(
                    "\n【灯塔目标注册异常】{reg_err}\n目标身份仍需修复；本次 Stop 未被该异常跳过。"
                ));
            }
            stderr.push('\n');
            return Ok(HookOutcome {
                exit_code: 2,
                stdout: String::new(),
                stderr,
            });
        }
        return Ok(HookOutcome::ok());
    }

    if channel == "pre-compact" {
        log(
            paths,
            &format!(
                "pre-compact {} tokens= {}",
                session_id,
                token_log_text(sess.get_extra("pre_compact_tokens"))
            ),
        );
        return Ok(HookOutcome::ok());
    }
    if channel == "post-compact" {
        log(
            paths,
            &format!(
                "post-compact {} tokens_after= {}",
                session_id,
                token_log_text(sess.get_extra("tokens_after"))
            ),
        );
        return Ok(HookOutcome::ok());
    }
    if channel == "session-start" {
        log(
            paths,
            &format!(
                "session-start {} {}",
                session_id,
                cwd.as_deref().unwrap_or("")
            ),
        );
        return Ok(HookOutcome::ok());
    }
    if channel == "session-end" {
        log(paths, &format!("session-end {}", session_id));
        return Ok(HookOutcome::ok());
    }
    Ok(HookOutcome {
        exit_code: 0,
        stdout: post_stdout,
        stderr: String::new(),
    })
}

fn skip_truthy_for(sess: &Session) -> bool {
    sess.extra.get("skip_until").map(js_truthy).unwrap_or(false)
}
