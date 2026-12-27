//! R13 boss-requirement PostToolUse `/steer` reminder + compact-replay delivery.
//! Reuses `lh_core::steer_common` transport trait/precheck/post helpers and mirrors the proven
//! `subagent_wait` sidecar `<state_dir>/boss_req_steer/<stem>.json` + `<stem>.lock` (`create_new`,
//! 超过 30s stale lock self-clean, RAII release) pattern. Never touches process stdout, never spawns
//! background threads, never changes Pre/Post exit codes on transport failure.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use lh_core::api::{find_server_instance_for_session, read_server_token};
use lh_core::config::Config;
use lh_core::governance::boss_reqs::{
    BossReqSteerPlan, boss_reqs_view, build_boss_req_steer_body, clear_compact_pending_in_state,
    compact_pending_of, evaluate_boss_req_steer_plan, reconcile_goal_boss_reqs_in_state,
    stored_boss_reqs_entries,
};
use lh_core::lock::update_state;
use lh_core::log::log;
use lh_core::paths::Paths;
use lh_core::state::{Session, load_state};
use lh_core::steer_common::{self, SteerPostOutcome, SteerTransport};
use serde_json::{Value, json};

use crate::l15_guard::{fnv1a64_hex, safe_session_id_fragment};
use crate::l15_http::{LhCoreApiTransport, is_allowed_loopback_host};

const SIDE_LOCK_BUDGET_MS: u64 = 200;
const STEER_GET_TIMEOUT_MS: u64 = 2_000;
const STEER_POST_TIMEOUT_MS: u64 = 2_500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BossReqSteerOutcome {
    Skipped,
    SentOk,
    TimeoutAfterSend,
    Failed(u16),
    NoTransport,
    PrecheckFailed,
}

struct SidecarLockGuard {
    path: PathBuf,
}

impl Drop for SidecarLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn acquire_sidecar_lock(lock_path: &Path, budget_ms: u64) -> Option<SidecarLockGuard> {
    let start = Instant::now();
    loop {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)
        {
            Ok(_) => {
                return Some(SidecarLockGuard {
                    path: lock_path.to_path_buf(),
                });
            }
            Err(_) => {
                let removed_stale = std::fs::metadata(lock_path)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|mt| std::time::SystemTime::now().duration_since(mt).ok())
                    .map(|age| age > Duration::from_secs(30))
                    .unwrap_or(false)
                    && std::fs::remove_file(lock_path).is_ok();
                if removed_stale {
                    continue;
                }
                if start.elapsed() >= Duration::from_millis(budget_ms) {
                    return None;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
struct SidecarState {
    last_batch_hash: String,
    last_sent_at: i64,
    last_attempt_at: i64,
    claim_id: String,
    unconfirmed_batch_hash: String,
}

static CLAIM_NONCE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_claim_id(now_ms: i64) -> String {
    let seq = CLAIM_NONCE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let digest = fnv1a64_hex(format!("{nanos}:{seq}:{now_ms}").as_bytes());
    format!("{digest}-{:x}", std::process::id())
}

fn read_sidecar(path: &Path) -> SidecarState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| SidecarState {
            last_batch_hash: v
                .get("last_batch_hash")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            last_sent_at: v.get("last_sent_at").and_then(Value::as_i64).unwrap_or(0),
            last_attempt_at: v
                .get("last_attempt_at")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            claim_id: v
                .get("claim_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            unconfirmed_batch_hash: v
                .get("unconfirmed_batch_hash")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
        .unwrap_or_default()
}

fn write_sidecar(path: &Path, st: &SidecarState) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = dir.join(format!(
        ".boss-req-{}.{}.tmp",
        std::process::id(),
        fnv1a64_hex(
            format!(
                "{}|{:?}|{}",
                path.display(),
                st.last_attempt_at,
                st.claim_id
            )
            .as_bytes()
        )
    ));
    let bytes = serde_json::to_vec(&json!({
        "last_batch_hash": st.last_batch_hash,
        "last_sent_at": st.last_sent_at,
        "last_attempt_at": st.last_attempt_at,
        "claim_id": st.claim_id,
        "unconfirmed_batch_hash": st.unconfirmed_batch_hash,
    }))
    .map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Err(e) = std::fs::write(&tmp, &bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Canonical fingerprint of the current open boss-requirement item ID set (independent of whether
/// the steer plan renders as a normal batch or a compact `c...` replay batch). Prefixed with `u` so a
/// non-empty fingerprint never collides with compact hash strings.
fn open_items_fingerprint(entries: &[Value]) -> String {
    let mut ids: Vec<&str> = entries
        .iter()
        .filter(|e| {
            lh_core::governance::boss_reqs::is_unreviewed(e)
                || lh_core::governance::boss_reqs::is_open_task(e)
                || lh_core::governance::boss_reqs::is_awaiting_user(e)
        })
        .map(|e| e.get("req_id").and_then(Value::as_str).unwrap_or(""))
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    format!("u{}", fnv1a64_hex(ids.join("|").as_bytes()))
}

fn sidecar_paths(paths: &Paths, session_id: &str) -> (PathBuf, PathBuf) {
    let dir = paths.state_dir.join("boss_req_steer");
    let stem = format!(
        "{}-{}",
        safe_session_id_fragment(session_id)
            .chars()
            .take(32)
            .collect::<String>(),
        fnv1a64_hex(session_id.as_bytes())
    );
    (
        dir.join(format!("{stem}.lock")),
        dir.join(format!("{stem}.json")),
    )
}

/// Restores `prev` occupancy only while `claim_id` is still the persisted owner; otherwise leaves the
/// newer claim untouched. `unconfirmed_hash = Some(h)` records an unknown-delivery (timeout) batch
/// fingerprint while keeping the 30s `last_attempt_at` backoff; `None` is a definite-failure rollback.
fn settle_claim_restore(
    lock_path: &Path,
    sidecar_path: &Path,
    claim_id: &str,
    now_ms: i64,
    prev: &SidecarState,
    unconfirmed_hash: Option<&str>,
) {
    if claim_id.is_empty() {
        return;
    }
    if let Some(_guard) = acquire_sidecar_lock(lock_path, SIDE_LOCK_BUDGET_MS) {
        let cur = read_sidecar(sidecar_path);
        if cur.claim_id != claim_id {
            return;
        }
        let next = SidecarState {
            last_batch_hash: prev.last_batch_hash.clone(),
            last_sent_at: prev.last_sent_at,
            last_attempt_at: now_ms,
            claim_id: prev.claim_id.clone(),
            unconfirmed_batch_hash: match unconfirmed_hash {
                Some(h) => h.to_string(),
                None => prev.unconfirmed_batch_hash.clone(),
            },
        };
        let _ = write_sidecar(sidecar_path, &next);
    }
}

/// Executes reconcile-on-new-items (persisted once when new entries exist), pure throttle plan and
/// one `/steer` attempt via injected `transport` (`None` = no local server reachable). Returns the
/// outcome for tests/observability; all failures are non-fatal and never propagate hook errors.
pub fn run_boss_req_steer_with_transport(
    paths: &Paths,
    session_id: &str,
    now_ms: i64,
    transport: Option<&dyn SteerTransport>,
) -> BossReqSteerOutcome {
    let Ok(state) = load_state(paths) else {
        return BossReqSteerOutcome::Skipped;
    };
    if !state.sessions.contains_key(session_id) {
        return BossReqSteerOutcome::Skipped;
    }
    let goal_id = lh_core::goal_for_session(&state, session_id)
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if goal_id.trim().is_empty() {
        return BossReqSteerOutcome::Skipped;
    }

    let mut entries = boss_reqs_view(&state, paths, session_id, &goal_id, now_ms);
    let stored_len = stored_boss_reqs_entries(&state, &goal_id).len();
    if entries.len() != stored_len
        && let Ok(Some(merged)) = update_state(paths, &steer_common::STEER_STATE_UPDATE_OPTS, |s| {
            let _ = reconcile_goal_boss_reqs_in_state(s, paths, session_id, &goal_id, now_ms);
            stored_boss_reqs_entries(s, &goal_id)
        })
    {
        entries = merged;
    }

    let fresh_state = load_state(paths).unwrap_or(state);
    let compact_pending = compact_pending_of(&fresh_state, session_id);
    let (lock_path, sidecar_path) = sidecar_paths(paths, session_id);
    let sc = read_sidecar(&sidecar_path);
    let plan = evaluate_boss_req_steer_plan(
        &entries,
        compact_pending,
        &sc.last_batch_hash,
        sc.last_sent_at,
        sc.last_attempt_at,
        now_ms,
    );

    let (batch_hash, text, compact) = match plan {
        BossReqSteerPlan::Skip => {
            let any_open = entries.iter().any(|e| {
                lh_core::governance::boss_reqs::is_unreviewed(e)
                    || lh_core::governance::boss_reqs::is_open_task(e)
                    || lh_core::governance::boss_reqs::is_awaiting_user(e)
            });
            if compact_pending && !any_open {
                let _ = update_state(paths, &steer_common::STEER_STATE_UPDATE_OPTS, |s| {
                    clear_compact_pending_in_state(s, session_id);
                });
            }
            return BossReqSteerOutcome::Skipped;
        }
        BossReqSteerPlan::Send {
            batch_hash,
            text,
            compact,
        } => (batch_hash, text, compact),
    };

    let items_fp = open_items_fingerprint(&entries);

    // Lock-side claim: persist occupancy BEFORE releasing lock so a concurrent Post cannot pass recheck.
    if std::fs::create_dir_all(sidecar_path.parent().unwrap_or(&paths.state_dir)).is_err() {
        return BossReqSteerOutcome::Skipped;
    }
    let (claim_prev, claim_id): (SidecarState, String) = {
        let Some(_guard) = acquire_sidecar_lock(&lock_path, SIDE_LOCK_BUDGET_MS) else {
            return BossReqSteerOutcome::Skipped;
        };
        let cur = read_sidecar(&sidecar_path);
        match evaluate_boss_req_steer_plan(
            &entries,
            compact_pending,
            &cur.last_batch_hash,
            cur.last_sent_at,
            cur.last_attempt_at,
            now_ms,
        ) {
            BossReqSteerPlan::Skip => return BossReqSteerOutcome::Skipped,
            BossReqSteerPlan::Send { .. } => {}
        }
        if !cur.unconfirmed_batch_hash.is_empty() && cur.unconfirmed_batch_hash == items_fp {
            return BossReqSteerOutcome::Skipped;
        }
        if transport.is_none() {
            let next = SidecarState {
                last_batch_hash: cur.last_batch_hash.clone(),
                last_sent_at: cur.last_sent_at,
                last_attempt_at: now_ms,
                claim_id: cur.claim_id.clone(),
                unconfirmed_batch_hash: cur.unconfirmed_batch_hash.clone(),
            };
            let _ = write_sidecar(&sidecar_path, &next);
            log(
                paths,
                &format!("req_steer_skipped_no_transport sid={session_id} reason=no_local_server"),
            );
            return BossReqSteerOutcome::NoTransport;
        }
        let claim_id = next_claim_id(now_ms);
        let claim = SidecarState {
            last_batch_hash: batch_hash.clone(),
            last_sent_at: now_ms,
            last_attempt_at: now_ms,
            claim_id: claim_id.clone(),
            unconfirmed_batch_hash: cur.unconfirmed_batch_hash.clone(),
        };
        if write_sidecar(&sidecar_path, &claim).is_err() {
            return BossReqSteerOutcome::Skipped;
        }
        (cur, claim_id)
    };

    let Some(transport) = transport else {
        settle_claim_restore(
            &lock_path,
            &sidecar_path,
            &claim_id,
            now_ms,
            &claim_prev,
            None,
        );
        return BossReqSteerOutcome::NoTransport;
    };

    if !steer_common::precheck_turn_activity(transport, session_id, STEER_GET_TIMEOUT_MS) {
        settle_claim_restore(
            &lock_path,
            &sidecar_path,
            &claim_id,
            now_ms,
            &claim_prev,
            None,
        );
        log(
            paths,
            &format!("req_steer_skipped_no_transport sid={session_id} reason=activity_precheck"),
        );
        return BossReqSteerOutcome::PrecheckFailed;
    }

    if steer_common::l15_steer_sent_recently(
        paths,
        session_id,
        now_ms,
        crate::gov_steer::L10_GOV_MIN_GAP_AFTER_L15_MS,
    ) {
        settle_claim_restore(
            &lock_path,
            &sidecar_path,
            &claim_id,
            now_ms,
            &claim_prev,
            None,
        );
        log(
            paths,
            &format!("req_steer_skipped reason=l15_recent_steer sid={session_id}"),
        );
        return BossReqSteerOutcome::PrecheckFailed;
    }

    let body = build_boss_req_steer_body(session_id, &text, &format!("{batch_hash}|{now_ms}"));
    match steer_common::post_steer(transport, session_id, &body, STEER_POST_TIMEOUT_MS) {
        SteerPostOutcome::SentOk => {
            if compact_pending || compact {
                let _ = update_state(paths, &steer_common::STEER_STATE_UPDATE_OPTS, |s| {
                    clear_compact_pending_in_state(s, session_id);
                });
            }
            log(
                paths,
                &format!("boss-req-steer ok sid={session_id} compact={compact}"),
            );
            BossReqSteerOutcome::SentOk
        }
        SteerPostOutcome::TimeoutAfterSend => {
            settle_claim_restore(
                &lock_path,
                &sidecar_path,
                &claim_id,
                now_ms,
                &claim_prev,
                Some(&items_fp),
            );
            log(
                paths,
                &format!(
                    "boss-req-steer timeout-after-send sid={session_id} note=unconfirmed_suppressed"
                ),
            );
            BossReqSteerOutcome::TimeoutAfterSend
        }
        SteerPostOutcome::Failed(status) => {
            settle_claim_restore(
                &lock_path,
                &sidecar_path,
                &claim_id,
                now_ms,
                &claim_prev,
                None,
            );
            log(
                paths,
                &format!("req_steer_skipped_no_transport sid={session_id} status={status}"),
            );
            BossReqSteerOutcome::Failed(status)
        }
    }
}

fn payload_field_str(payload: &Value, names: &[&str]) -> Option<String> {
    for src in [
        Some(payload),
        payload.get("input_data"),
        payload.get("inputData"),
    ]
    .into_iter()
    .flatten()
    {
        for name in names {
            if let Some(s) = src.get(*name).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                return Some(s.trim().to_string());
            }
        }
    }
    None
}

/// PostToolUse hook entry called from `guard.rs` (never writes stdout). Only main-session Posts
/// (owner resolved via production `resolve_tool_call_owner` from `tool_call_id` -> wire `tool.call`)
/// reconcile and steer; subagent/unknown Posts do zero `state.json` writes and send zero steers.
pub fn maybe_run_boss_req_post_tool_use(
    paths: &Paths,
    session_id: &str,
    sess0: Option<&Session>,
    payload: &Value,
    cfg: &Config,
    project_on: bool,
    now_ms: i64,
) {
    if !(cfg.governance_enabled && cfg.boss_requirement_guard_enabled() && project_on) {
        return;
    }
    if sess0.is_none() {
        return;
    }
    let Some(tc) = payload_field_str(payload, &["tool_call_id", "toolCallId"]) else {
        return;
    };
    let tool_name = payload_field_str(payload, &["tool_name", "toolName"]);
    let owner =
        lh_core::caller::resolve_tool_call_owner(paths, session_id, &tc, tool_name.as_deref());
    if owner.as_deref() != Some("main") {
        return;
    }

    let transport_holder: Option<LhCoreApiTransport> = (|| {
        let inst = find_server_instance_for_session(paths, session_id, now_ms)?;
        if !is_allowed_loopback_host(&inst.host) {
            return None;
        }
        let token = read_server_token(paths)?;
        LhCoreApiTransport::new(inst, token)
    })();
    let _ = run_boss_req_steer_with_transport(
        paths,
        session_id,
        now_ms,
        transport_holder.as_ref().map(|t| t as &dyn SteerTransport),
    );
}
