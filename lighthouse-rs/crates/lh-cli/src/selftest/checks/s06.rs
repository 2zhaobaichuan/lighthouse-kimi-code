//! §6 launch=none 真实交班与消费文件 (selftest.mjs:633-665, HOST-EXISTING-061..067).

use std::path::PathBuf;

use lh_core::HANDOFF_FILENAME;
use serde_json::{Value, json};

use crate::selftest::checks::common::{exists, handoff_in, truncate_chars};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{SESSION_HOOK, SESSION_SELFTEST};
use crate::selftest::support::wire::record_switch_call;
use crate::selftest::support::{tool_call, tool_result};

pub fn run(ctx: &mut Ctx) {
    let project = ctx.project.clone();
    let real_args = json!({
        "session_id": SESSION_SELFTEST,
        "handoff_prompt": "继续 B（selftest 真实交班）",
    });
    record_switch_call(&ctx.home, SESSION_SELFTEST, &real_args);
    let run = ctx.mcp(&[tool_call(21, "request_window_switch", real_args)]);
    let r21 = tool_result(run.resp(21));
    ctx.check_n(
        61,
        !r21.is_error
            && r21
                .json
                .as_ref()
                .and_then(|j| j.get("mode"))
                .and_then(Value::as_str)
                == Some("none"),
        truncate_chars(&r21.text, 300),
    );
    let handoff_file = r21
        .json
        .as_ref()
        .and_then(|j| j.get("handoff_file"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        62,
        handoff_file
            .as_deref()
            .map(|f| f.ends_with(HANDOFF_FILENAME))
            .unwrap_or(false),
        handoff_file.clone().unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(63, PathBuf::from(handoff_in(&project)).exists(), "");
    let record_file = r21
        .json
        .as_ref()
        .and_then(|j| j.get("record_file"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        64,
        record_file
            .as_deref()
            .map(|f| PathBuf::from(f).exists())
            .unwrap_or(false),
        record_file.clone().unwrap_or_else(|| "null".to_string()),
    );

    let st = ctx.load_state();
    let status = st
        .sessions
        .get(SESSION_SELFTEST)
        .map(|s| s.status.as_str().to_string())
        .unwrap_or_default();
    ctx.check_n(65, status == "handed_off", status);
    let handoff_ok = st.handoffs.len() == 1
        && st.handoffs[0].get("method").and_then(Value::as_str) == Some("none")
        && st.handoffs[0].get("to").is_some();
    ctx.check_n(
        66,
        handoff_ok,
        st.handoffs
            .first()
            .map(|h| Value::Object(h.fields.clone()).to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    let second_args = json!({
        "session_id": SESSION_HOOK,
        "handoff_prompt": "第二个交班",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    record_switch_call(&ctx.home, SESSION_HOOK, &second_args);
    let run2 = ctx.mcp(&[tool_call(22, "request_window_switch", second_args)]);
    let r22 = tool_result(run2.resp(22));
    ctx.check_n(
        67,
        r22.is_error && r22.text.contains("已存在未消费"),
        truncate_chars(&r22.text, 200),
    );
    let _ = std::fs::remove_file(handoff_in(&project));
    let _ = exists;
}
