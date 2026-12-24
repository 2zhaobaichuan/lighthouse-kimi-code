//! `defer_handoff` (mcp-server.mjs:703-735).

use serde_json::{Map, Value};

use crate::caller::{CallerMatcher, assert_main_caller};
use crate::error::{Error, Result};
use crate::js::{format_js_number, js_number, js_string, js_truthy, slice_utf16};
use crate::lock::{UpdateOptions, update_state_try};
use crate::log::log;
use crate::paths::Paths;
use crate::state::{SessionStatus, load_state};
use crate::time_util::{iso8601_utc_ms, now_ms};

use super::support::{get_prop, resolve_target_session};

const DEFAULT_REASON: &str = "用户叫停换窗";

/// `toolDeferHandoff(args)` (mcp-server.mjs:703-735).
pub fn tool_defer_handoff(paths: &Paths, args: &Value) -> Result<Value> {
    let mut state = load_state(paths)?;
    let (target_id, target) = resolve_target_session(&state, get_prop(args, "session_id"))?;
    if target.status == SessionStatus::HandedOff {
        let mut map = Map::new();
        map.insert("ok".into(), Value::Bool(true));
        map.insert("session_id".into(), Value::String(target_id));
        map.insert(
            "note".into(),
            Value::String("该会话已交班，无需再暂停提醒。".into()),
        );
        return Ok(Value::Object(map));
    }
    let raw_minutes = match get_prop(args, "minutes") {
        Some(v) => js_number(v),
        None => f64::NAN,
    };
    let minutes_or_default = if raw_minutes != 0.0 && !raw_minutes.is_nan() {
        raw_minutes
    } else {
        60.0
    };
    let minutes = minutes_or_default.clamp(1.0, 24.0 * 60.0);
    let until = now_ms() as f64 + minutes * 60000.0;
    let reason_raw = match get_prop(args, "reason") {
        Some(v) if js_truthy(v) => js_string(v),
        _ => String::new(),
    };
    let reason = slice_utf16(&reason_raw, 500);
    let reason_matcher = match get_prop(args, "reason") {
        None | Some(Value::Null) => None,
        Some(v) => Some(js_string(v)),
    };
    assert_main_caller(
        paths,
        &mut state,
        &target_id,
        "暂停换窗提醒",
        &CallerMatcher::Defer {
            session_id: target_id.clone(),
            reason_raw: reason_matcher,
        },
    )?;
    let effective_reason = if reason.is_empty() {
        DEFAULT_REASON.to_string()
    } else {
        reason.clone()
    };
    update_state_try(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| -> Result<()> {
            let Some(sess) = s.sessions.get_mut(&target_id) else {
                return Err(Error::new(format!("会话 {target_id} 在暂停过程中被裁剪")));
            };
            sess.set_extra("skip_until", crate::measure::js_num_value(until));
            sess.set_extra("skip_reason", Value::String(effective_reason.clone()));
            sess.alerts.set("soft", true);
            sess.alerts.set("stop", true);
            Ok(())
        },
    )?;
    log(
        paths,
        &format!(
            "defer_handoff: {} minutes= {} reason= {}",
            target_id,
            format_js_number(minutes),
            reason
        ),
    );
    let mut map = Map::new();
    map.insert("ok".into(), Value::Bool(true));
    map.insert("session_id".into(), Value::String(target_id));
    map.insert(
        "skip_until".into(),
        Value::String(iso8601_utc_ms(until as i64)),
    );
    map.insert("minutes".into(), crate::measure::js_num_value(minutes));
    map.insert("reason".into(), Value::String(effective_reason));
    map.insert(
        "note".into(),
        Value::String("已暂停本窗口的换窗提醒；到期后自动恢复。用户再次叫停可再次调用。".into()),
    );
    Ok(Value::Object(map))
}
