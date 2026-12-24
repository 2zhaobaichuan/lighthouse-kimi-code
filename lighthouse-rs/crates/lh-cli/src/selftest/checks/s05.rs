//! §5 多窗口歧义与显式 id (selftest.mjs:604-630, HOST-EXISTING-054..060).

use serde_json::{Value, json};

use crate::selftest::checks::common::truncate_chars;
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::SESSION_UNIQUE;
use crate::selftest::support::{tool_call, tool_result};

fn get<'a>(json: &'a Option<Value>, key: &str) -> Option<&'a Value> {
    json.as_ref().and_then(|j| j.get(key))
}

pub fn run(ctx: &mut Ctx) {
    let unique_project = ctx.unique_project.clone();
    let empty_project = ctx.empty_project.clone();
    let run = ctx.mcp(&[
        tool_call(11, "get_context_status", json!({})),
        tool_call(
            12,
            "request_window_switch",
            json!({"handoff_prompt": "继续"}),
        ),
        tool_call(13, "get_context_status", json!({"cwd": unique_project})),
        tool_call(14, "get_context_status", json!({"cwd": empty_project})),
    ]);
    let r11 = tool_result(run.resp(11));
    ctx.check_n(
        54,
        !r11.is_error && get(&r11.json, "ambiguous").and_then(Value::as_bool) == Some(true),
        r11.json
            .as_ref()
            .and_then(|j| j.get("ambiguous"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| truncate_chars(&r11.text, 120)),
    );
    let candidates = get(&r11.json, "candidates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    ctx.check_n(55, candidates.len() >= 2, format!("{}", candidates.len()));
    ctx.check_n(
        56,
        get(&r11.json, "session_id") == Some(&Value::Null)
            && get(&r11.json, "status").and_then(Value::as_str) == Some("ambiguous")
            && get(&r11.json, "measured") == Some(&Value::Null),
        "",
    );
    let r12 = tool_result(run.resp(12));
    ctx.check_n(
        57,
        r12.is_error && r12.text.contains("必须传 session_id"),
        truncate_chars(&r12.text, 200),
    );
    let r13 = tool_result(run.resp(13));
    ctx.check_n(
        58,
        !r13.is_error
            && get(&r13.json, "session_id").and_then(Value::as_str) == Some(SESSION_UNIQUE)
            && get(&r13.json, "ambiguous").and_then(Value::as_bool) == Some(false),
        match &r13.json {
            Some(j) => format!(
                "{} ambiguous={}",
                j.get("session_id")
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
                j.get("ambiguous")
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            ),
            None => truncate_chars(&r13.text, 160),
        },
    );
    let r14 = tool_result(run.resp(14));
    ctx.check_n(
        59,
        !r14.is_error && get(&r14.json, "ambiguous").and_then(Value::as_bool) == Some(true),
        get(&r14.json, "ambiguous")
            .map(|v| v.to_string())
            .unwrap_or_else(|| truncate_chars(&r14.text, 160)),
    );
    ctx.check_n(
        60,
        get(&r14.json, "session_id") == Some(&Value::Null)
            && get(&r14.json, "status").and_then(Value::as_str) == Some("ambiguous")
            && get(&r14.json, "measured") == Some(&Value::Null),
        "",
    );
}
