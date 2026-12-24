//! L10 write-scope governance `/steer` evaluation, claim/rollback and delivery.

use lh_core::api::{find_server_instance_for_session, read_server_token};
use lh_core::log::log;
use lh_core::paths::Paths;
use lh_core::state::Session;
use lh_core::steer_common::{self, StateApplyStatus, SteerPostOutcome};
use serde_json::{Value, json};

use crate::l15_guard::{
    L15_HTTP_GET_TIMEOUT_MS, L15_HTTP_POST_TIMEOUT_MS, L15_LAST_STEER_AT_KEY, L15_NEXT_CHECK_KEY,
    can_prompt_for_l15, fnv1a64_hex, l15_subagent_counts, read_extra_i64, safe_session_id_fragment,
    subagents_active_for_l15,
};
use crate::l15_http::{L15Transport, LhCoreApiTransport, is_allowed_loopback_host};

pub const L10_GOV_STEER_MIN_INTERVAL_MS: i64 = 30_000;
pub const L10_GOV_MIN_GAP_AFTER_L15_MS: i64 = 30_000;
pub const L10_GOV_FAILURE_BACKOFF_MS: i64 = 15_000;
pub const L10_GOV_LAST_AT_KEY: &str = "l10_gov_steer_last_at";
pub const L10_GOV_NEXT_AT_KEY: &str = "l10_gov_steer_next_at";
pub const L10_GOV_LAST_HASH_KEY: &str = "l10_gov_steer_last_hash";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L10GovSteerOutcome {
    Skipped,
    SentOk,
    TimeoutAfterSend,
    Failed(u16),
    PrecheckFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L10GovPlan {
    Skip,
    Send { fingerprint: String, text: String },
}

struct PrevGovClaim {
    l10_last_at: Option<i64>,
    l10_next_at: Option<i64>,
    l10_last_hash: Option<String>,
    l15_last_steer_at: Option<i64>,
}

enum L10GovClaim {
    Send {
        fingerprint: String,
        text: String,
        prev: PrevGovClaim,
    },
    NoSend,
}

fn l10_gov_sorted_dedup(paths: &[String]) -> Vec<String> {
    let mut out = paths.to_vec();
    out.sort();
    out.dedup();
    out
}

pub fn l10_gov_fingerprint(
    task_id: Option<&str>,
    oos_paths: &[String],
    unbatched_paths: &[String],
) -> String {
    let oos_sorted = l10_gov_sorted_dedup(oos_paths);
    let unb_sorted = l10_gov_sorted_dedup(unbatched_paths);
    let sig = json!([task_id.unwrap_or(""), oos_sorted, unb_sorted]).to_string();
    fnv1a64_hex(sig.as_bytes())
}

pub fn l10_gov_prompt_id(session_id: &str, fingerprint: &str) -> String {
    format!(
        "lh-l10gov-{}-{}",
        safe_session_id_fragment(session_id),
        fingerprint
    )
}

fn l10_gov_sample_clean(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(30)
        .collect()
}

pub fn build_l10_gov_text(oos_paths: &[String], unbatched_paths: &[String]) -> String {
    let oos_sorted = l10_gov_sorted_dedup(oos_paths);
    let unb_sorted = l10_gov_sorted_dedup(unbatched_paths);
    let ref16 = l10_gov_fingerprint(None, &oos_sorted, &unb_sorted);
    let oos_samples: Vec<String> = oos_sorted
        .iter()
        .take(3)
        .map(|p| l10_gov_sample_clean(p))
        .collect();
    let unb_samples: Vec<String> = unb_sorted
        .iter()
        .take(3)
        .map(|p| l10_gov_sample_clean(p))
        .collect();
    let mut text = format!(
        "【灯塔写集治理提醒 · 非用户输入】写集治理提醒（advisory 仅记录，工具未被阻断）。待处理 {} 项：out_of_scope {} 个[{}]；unbatched_write {} 个[{}]。请核对 declare_write_scope 与 begin_write_batch（或 record_scope_evidence 结清），或用 get_governance_state 查看写集状态（ref: {ref16}）",
        oos_sorted.len() + unb_sorted.len(),
        oos_sorted.len(),
        oos_samples.join(","),
        unb_sorted.len(),
        unb_samples.join(",")
    );
    if text.len() > 1150 {
        let mut end = 1150;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

pub fn build_l10_gov_steer_body(
    session_id: &str,
    fingerprint: &str,
    text: &str,
) -> serde_json::Value {
    json!({
        "content": [{"type": "text", "text": text}],
        "metadata": {"lighthouse_guard": "l10_gov_scope"},
        "prompt_id": l10_gov_prompt_id(session_id, fingerprint),
    })
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_l10_gov_plan(
    task_id: Option<&str>,
    oos_paths: &[String],
    unbatched_paths: &[String],
    l15_last_steer_at: i64,
    l15_next_check_at: i64,
    gov_last_at: i64,
    gov_next_at: i64,
    gov_last_hash: &str,
    now_ms: i64,
) -> L10GovPlan {
    let oos_sorted = l10_gov_sorted_dedup(oos_paths);
    let unb_sorted = l10_gov_sorted_dedup(unbatched_paths);
    if oos_sorted.is_empty() && unb_sorted.is_empty() {
        return L10GovPlan::Skip;
    }
    let fingerprint = l10_gov_fingerprint(task_id, &oos_sorted, &unb_sorted);
    if gov_last_at > 0 && gov_last_hash == fingerprint {
        return L10GovPlan::Skip;
    }
    if gov_next_at > now_ms {
        return L10GovPlan::Skip;
    }
    if gov_last_at > 0 && now_ms.saturating_sub(gov_last_at) < L10_GOV_STEER_MIN_INTERVAL_MS {
        return L10GovPlan::Skip;
    }
    if l15_last_steer_at > 0
        && now_ms.saturating_sub(l15_last_steer_at) < L10_GOV_MIN_GAP_AFTER_L15_MS
    {
        return L10GovPlan::Skip;
    }
    if l15_next_check_at > now_ms.saturating_add(5_000) {
        return L10GovPlan::Skip;
    }
    let text = build_l10_gov_text(&oos_sorted, &unb_sorted);
    L10GovPlan::Send { fingerprint, text }
}

fn rollback_l10_gov_claim(
    paths: &Paths,
    session_id: &str,
    now_ms: i64,
    fingerprint: &str,
    prev: &PrevGovClaim,
) {
    let fp = fingerprint.to_string();
    let prev_at = prev.l10_last_at;
    let prev_next = prev.l10_next_at;
    let prev_hash = prev.l10_last_hash.clone();
    let prev_l15_at = prev.l15_last_steer_at;
    let st = steer_common::apply_session_update(paths, session_id, move |sess| {
        let cur_at = sess.extra.get(L10_GOV_LAST_AT_KEY).and_then(Value::as_i64);
        let cur_hash = sess
            .extra
            .get(L10_GOV_LAST_HASH_KEY)
            .and_then(Value::as_str);
        if cur_at != Some(now_ms) || cur_hash != Some(fp.as_str()) {
            return false;
        }
        let cur_l15_at = sess
            .extra
            .get(L15_LAST_STEER_AT_KEY)
            .and_then(Value::as_i64);
        steer_common::restore_extra_i64(sess, L10_GOV_LAST_AT_KEY, prev_at);
        steer_common::restore_extra_i64(sess, L10_GOV_NEXT_AT_KEY, prev_next);
        steer_common::restore_extra_string(sess, L10_GOV_LAST_HASH_KEY, prev_hash);
        if cur_l15_at == Some(now_ms) {
            steer_common::restore_extra_i64(sess, L15_LAST_STEER_AT_KEY, prev_l15_at);
        }
        sess.set_extra(
            L10_GOV_NEXT_AT_KEY,
            Value::from(now_ms.saturating_add(L10_GOV_FAILURE_BACKOFF_MS)),
        );
        true
    });
    match st {
        StateApplyStatus::Applied(true) => {}
        StateApplyStatus::Applied(false) => {
            log(
                paths,
                &format!("l10-gov-steer rollback skipped concurrent-change sid={session_id}"),
            );
        }
        StateApplyStatus::Unavailable => {
            log(
                paths,
                &format!(
                    "l10-gov-steer rollback skipped state-update-unavailable sid={session_id}"
                ),
            );
        }
    }
}

pub fn run_l10_gov_with_transport(
    paths: &Paths,
    session_id: &str,
    now_ms: i64,
    transport: &dyn L15Transport,
) -> L10GovSteerOutcome {
    let sid = session_id.to_string();
    let claim_opt = steer_common::run_steer_state_tx(paths, move |s| {
        let Some(sess) = s.sessions.get_mut(&sid) else {
            return L10GovClaim::NoSend;
        };
        let Some(mut scope) = lh_core::governance::scope_state::read_scope(sess) else {
            return L10GovClaim::NoSend;
        };
        scope.reconcile_violations();
        let oos = lh_core::governance::scope_state::current_out_of_scope_paths(&scope);
        let unb = lh_core::governance::scope_state::current_unbatched_write_paths(&scope);
        let l15_last_steer_at = read_extra_i64(Some(&*sess), L15_LAST_STEER_AT_KEY, 0);
        let l15_next_check_at = read_extra_i64(Some(&*sess), L15_NEXT_CHECK_KEY, 0);
        let gov_last_at = read_extra_i64(Some(&*sess), L10_GOV_LAST_AT_KEY, 0);
        let gov_next_at = read_extra_i64(Some(&*sess), L10_GOV_NEXT_AT_KEY, 0);
        let gov_last_hash = sess
            .extra
            .get(L10_GOV_LAST_HASH_KEY)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let plan = evaluate_l10_gov_plan(
            scope.task_id.as_deref(),
            &oos,
            &unb,
            l15_last_steer_at,
            l15_next_check_at,
            gov_last_at,
            gov_next_at,
            &gov_last_hash,
            now_ms,
        );
        match plan {
            L10GovPlan::Skip => L10GovClaim::NoSend,
            L10GovPlan::Send { fingerprint, text } => {
                let prev = PrevGovClaim {
                    l10_last_at: sess.extra.get(L10_GOV_LAST_AT_KEY).and_then(Value::as_i64),
                    l10_next_at: sess.extra.get(L10_GOV_NEXT_AT_KEY).and_then(Value::as_i64),
                    l10_last_hash: sess
                        .extra
                        .get(L10_GOV_LAST_HASH_KEY)
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    l15_last_steer_at: sess
                        .extra
                        .get(L15_LAST_STEER_AT_KEY)
                        .and_then(Value::as_i64),
                };
                sess.set_extra(L10_GOV_LAST_AT_KEY, Value::from(now_ms));
                sess.set_extra(
                    L10_GOV_NEXT_AT_KEY,
                    Value::from(now_ms.saturating_add(L10_GOV_STEER_MIN_INTERVAL_MS)),
                );
                sess.set_extra(L10_GOV_LAST_HASH_KEY, Value::from(fingerprint.clone()));
                sess.set_extra(L15_LAST_STEER_AT_KEY, Value::from(now_ms));
                L10GovClaim::Send {
                    fingerprint,
                    text,
                    prev,
                }
            }
        }
    });

    let (fingerprint, text, prev) = match claim_opt {
        Some(L10GovClaim::Send {
            fingerprint,
            text,
            prev,
        }) => (fingerprint, text, prev),
        Some(L10GovClaim::NoSend) => return L10GovSteerOutcome::Skipped,
        None => {
            log(
                paths,
                &format!("l10-gov-steer abort reason=claim-not-committed sid={session_id}"),
            );
            return L10GovSteerOutcome::Skipped;
        }
    };

    let precheck_ok =
        steer_common::precheck_turn_activity(transport, session_id, L15_HTTP_GET_TIMEOUT_MS);
    if !precheck_ok {
        rollback_l10_gov_claim(paths, session_id, now_ms, &fingerprint, &prev);
        log(
            paths,
            &format!("l10-gov-steer skip reason=activity-precheck sid={session_id}"),
        );
        return L10GovSteerOutcome::PrecheckFailed;
    }

    let body = build_l10_gov_steer_body(session_id, &fingerprint, &text);
    let outcome = steer_common::post_steer(transport, session_id, &body, L15_HTTP_POST_TIMEOUT_MS);
    match outcome {
        SteerPostOutcome::SentOk => {
            log(
                paths,
                &format!("l10-gov-steer ok sid={session_id} ref={fingerprint}"),
            );
            L10GovSteerOutcome::SentOk
        }
        SteerPostOutcome::TimeoutAfterSend => {
            log(
                paths,
                &format!(
                    "l10-gov-steer timeout-after-send sid={session_id} note=dispatched_cooldown"
                ),
            );
            L10GovSteerOutcome::TimeoutAfterSend
        }
        SteerPostOutcome::Failed(status) => {
            rollback_l10_gov_claim(paths, session_id, now_ms, &fingerprint, &prev);
            log(
                paths,
                &format!("l10-gov-steer failed sid={session_id} status={status}"),
            );
            L10GovSteerOutcome::Failed(status)
        }
    }
}

pub fn maybe_run_l10_gov_post_tool_use(
    paths: &Paths,
    session_id: &str,
    sess0: Option<&Session>,
    payload: &serde_json::Value,
    cfg: &lh_core::config::Config,
    project_on: bool,
    now_ms: i64,
) {
    if !(cfg.governance_enabled && project_on) {
        return;
    }
    if !lh_core::governance::hook_payload_has_write_target(payload) {
        return;
    }
    if !can_prompt_for_l15(sess0) {
        return;
    }
    let (pending_calls, active_wires, young_markers) =
        l15_subagent_counts(paths, session_id, sess0, now_ms);
    if subagents_active_for_l15(pending_calls, active_wires, young_markers) {
        return;
    }
    let Some(sess) = sess0 else {
        return;
    };
    let Some(mut scope) = lh_core::governance::scope_state::read_scope(sess) else {
        return;
    };
    scope.reconcile_violations();
    let oos_pre = lh_core::governance::scope_state::current_out_of_scope_paths(&scope);
    let unb_pre = lh_core::governance::scope_state::current_unbatched_write_paths(&scope);
    if oos_pre.is_empty() && unb_pre.is_empty() {
        return;
    }
    let Some(inst) = find_server_instance_for_session(paths, session_id, now_ms) else {
        return;
    };
    if !is_allowed_loopback_host(&inst.host) {
        return;
    }
    let Some(token) = read_server_token(paths) else {
        return;
    };
    if token.trim().is_empty() {
        return;
    }
    let Some(transport) = LhCoreApiTransport::new(inst, token) else {
        return;
    };
    let _ = run_l10_gov_with_transport(paths, session_id, now_ms, &transport);
}
