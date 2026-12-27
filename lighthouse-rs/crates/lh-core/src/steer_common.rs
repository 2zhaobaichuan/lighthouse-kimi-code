//! Shared `/steer` transport trait, response classification, precheck/post helpers and
//! state-update helpers used by both L15 context guard and governance steer.

use serde_json::Value;

use crate::api::encode_uri_component;
use crate::lock::{UpdateOptions, update_state};
use crate::paths::Paths;
use crate::state::{Session, State};

#[derive(Debug, Clone, PartialEq)]
pub enum TransportResult {
    Ok { status: u16, json: Option<Value> },
    Timeout,
    Failed(String),
}

pub trait SteerTransport {
    fn get(&self, api_path: &str, timeout_ms: u64) -> TransportResult;
    fn post_json(&self, api_path: &str, body: &Value, timeout_ms: u64) -> TransportResult;
}

pub fn session_api_path(session_id: &str) -> String {
    format!("/api/v1/sessions/{}", encode_uri_component(session_id))
}

pub fn steer_api_path(session_id: &str) -> String {
    format!(
        "/api/v1/sessions/{}/steer",
        encode_uri_component(session_id)
    )
}

pub fn envelope_code_ok(json: &Value) -> bool {
    let Some(obj) = json.as_object() else {
        return false;
    };
    match obj.get("code") {
        None | Some(Value::Null) => true,
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        _ => false,
    }
}

pub fn is_turn_activity_response(status: u16, json: Option<&Value>) -> bool {
    if !(200..300).contains(&status) {
        return false;
    }
    let Some(j) = json.filter(|v| v.is_object()) else {
        return false;
    };
    envelope_code_ok(j)
        && j.get("data")
            .and_then(|d| d.get("activity"))
            .and_then(Value::as_str)
            == Some("turn")
}

pub fn is_steer_success_response(status: u16, json: Option<&Value>) -> bool {
    if !(200..300).contains(&status) {
        return false;
    }
    let Some(j) = json.filter(|v| v.is_object()) else {
        return false;
    };
    envelope_code_ok(j)
}

pub const STEER_STATE_UPDATE_OPTS: UpdateOptions = UpdateOptions {
    timeout_ms: Some(2000),
    required: false,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerPostOutcome {
    SentOk,
    TimeoutAfterSend,
    Failed(u16),
}

pub fn classify_turn_activity_get(res: &TransportResult) -> bool {
    match res {
        TransportResult::Ok { status, json } => is_turn_activity_response(*status, json.as_ref()),
        TransportResult::Timeout | TransportResult::Failed(_) => false,
    }
}

pub fn precheck_turn_activity(
    transport: &dyn SteerTransport,
    session_id: &str,
    get_timeout_ms: u64,
) -> bool {
    let res = transport.get(&session_api_path(session_id), get_timeout_ms);
    classify_turn_activity_get(&res)
}

pub fn classify_steer_post(res: &TransportResult) -> SteerPostOutcome {
    match res {
        TransportResult::Ok { status, json } => {
            if is_steer_success_response(*status, json.as_ref()) {
                SteerPostOutcome::SentOk
            } else {
                SteerPostOutcome::Failed(*status)
            }
        }
        TransportResult::Timeout => SteerPostOutcome::TimeoutAfterSend,
        TransportResult::Failed(_) => SteerPostOutcome::Failed(0),
    }
}

pub fn post_steer(
    transport: &dyn SteerTransport,
    session_id: &str,
    body: &Value,
    post_timeout_ms: u64,
) -> SteerPostOutcome {
    let res = transport.post_json(&steer_api_path(session_id), body, post_timeout_ms);
    classify_steer_post(&res)
}

pub fn restore_extra_i64(sess: &mut Session, key: &str, prev: Option<i64>) {
    match prev {
        Some(v) => sess.set_extra(key, Value::from(v)),
        None => {
            sess.extra.remove(key);
        }
    }
}

pub fn restore_extra_string(sess: &mut Session, key: &str, prev: Option<String>) {
    match prev {
        Some(v) => sess.set_extra(key, Value::from(v)),
        None => {
            sess.extra.remove(key);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateApplyStatus {
    Applied(bool),
    Unavailable,
}

pub fn apply_session_update<F>(paths: &Paths, session_id: &str, f: F) -> StateApplyStatus
where
    F: FnOnce(&mut Session) -> bool,
{
    let sid = session_id.to_string();
    let res = update_state(paths, &STEER_STATE_UPDATE_OPTS, move |s| {
        match s.sessions.get_mut(&sid) {
            Some(sess) => f(sess),
            None => false,
        }
    });
    match res {
        Ok(Some(b)) => StateApplyStatus::Applied(b),
        Ok(None) | Err(_) => StateApplyStatus::Unavailable,
    }
}

pub fn run_steer_state_tx<T, F>(paths: &Paths, f: F) -> Option<T>
where
    F: FnOnce(&mut State) -> T,
{
    match update_state(paths, &STEER_STATE_UPDATE_OPTS, f) {
        Ok(Some(v)) => Some(v),
        Ok(None) | Err(_) => None,
    }
}

/// Read-only cross-guard check: L15 context guard already claimed/sent a `/steer` within `window_ms`.
/// Mirrors `L15_LAST_STEER_AT_KEY` in `lh-hook` (`l15_last_steer_at`) without writing any state.
pub fn l15_steer_sent_recently(
    paths: &Paths,
    session_id: &str,
    now_ms: i64,
    window_ms: i64,
) -> bool {
    let Ok(st) = crate::state::load_state(paths) else {
        return false;
    };
    let Some(sess) = st.sessions.get(session_id) else {
        return false;
    };
    let at = sess
        .extra
        .get("l15_last_steer_at")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    at > 0 && now_ms.saturating_sub(at) >= 0 && now_ms.saturating_sub(at) < window_ms
}
