//! §4 MCP 工具（含错误路径） (selftest.mjs:461-601, HOST-EXISTING-031..053).

use serde_json::{Value, json};

use crate::selftest::checks::common::{obj, set_mtime_secs_ago, truncate_chars, update_locked};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{SESSION_NOGATE, SESSION_SELFTEST, SESSION_TWO, SESSION_UNIQUE};
use crate::selftest::support::wire::{
    agent_wire_path, record_defer_call, record_switch_call, record_switch_call_at,
    record_switch_call_by,
};
use crate::selftest::support::{now_ms, tool_call, tool_result};

fn json_str<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a str> {
    v.and_then(|x| x.get(key)).and_then(Value::as_str)
}

pub fn run(ctx: &mut Ctx) {
    let args6 = json!({
        "session_id": SESSION_SELFTEST,
        "handoff_prompt": "继续 B",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "changed_scope": "技能本体，项目文件零改动",
        "next_action": "汇报并问用户还有没有其他需求",
        "do_not": ["不得执行小说项目生产"],
        "dry_run": true,
    });
    let args7 = json!({
        "session_id": SESSION_NOGATE,
        "handoff_prompt": "继续",
        "dry_run": true,
    });
    let args8 = json!({
        "session_id": SESSION_NOGATE,
        "handoff_prompt": "继续",
        "allow_missing_context": true,
        "dry_run": true,
    });
    let args9 = json!({
        "session_id": SESSION_TWO,
        "minutes": 5,
        "reason": "selftest",
    });
    record_switch_call(&ctx.home, SESSION_SELFTEST, &args6);
    record_switch_call(&ctx.home, SESSION_NOGATE, &args7);
    record_switch_call(&ctx.home, SESSION_NOGATE, &args8);
    record_defer_call(&ctx.home, SESSION_TWO, &args9);

    let reqs = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "selftest", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        tool_call(
            3,
            "get_context_status",
            json!({"session_id": SESSION_SELFTEST}),
        ),
        tool_call(
            4,
            "get_context_status",
            json!({"session_id": "session_missing"}),
        ),
        tool_call(
            5,
            "get_relay_context",
            json!({"session_id": SESSION_SELFTEST}),
        ),
        tool_call(6, "request_window_switch", args6),
        tool_call(7, "request_window_switch", args7),
        tool_call(8, "request_window_switch", args8),
        tool_call(9, "defer_handoff", args9),
    ];
    let run = ctx.mcp(&reqs);
    ctx.check_n(
        31,
        run.status == Some(0),
        format!(
            "exit={} {}",
            run.status
                .map(|s| s.to_string())
                .unwrap_or_else(|| "null".to_string()),
            truncate_chars(&run.stderr, 120)
        ),
    );

    let init = run
        .resp(1)
        .and_then(|r| r.get("result"))
        .and_then(|r| r.get("serverInfo"));
    let plugin_version = crate::PLUGIN_VERSION;
    ctx.check_n(
        32,
        json_str(init, "version") == Some(plugin_version),
        init.map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    let tools = run
        .resp(2)
        .and_then(|r| r.get("result"))
        .and_then(|r| r.get("tools"))
        .and_then(Value::as_array);
    ctx.check_n(
        33,
        tools.map(|t| t.len() == 6).unwrap_or(false),
        tools
            .map(|t| {
                t.iter()
                    .filter_map(|x| x.get("name").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_else(|| "null".to_string()),
    );

    let r3 = tool_result(run.resp(3));
    let r3_pct = r3
        .json
        .as_ref()
        .and_then(|j| j.get("measured"))
        .and_then(|m| m.get("pct"))
        .and_then(Value::as_f64);
    ctx.check_n(
        34,
        !r3.is_error && r3_pct == Some(60.0),
        truncate_chars(&r3.text, 160),
    );
    ctx.check_n(
        35,
        r3.json
            .as_ref()
            .and_then(|j| j.get("status"))
            .and_then(Value::as_str)
            == Some("unhealthy"),
        json_str(r3.json.as_ref(), "status")
            .unwrap_or("null")
            .to_string(),
    );
    let r3_cwd = json_str(r3.json.as_ref(), "cwd");
    let r3_src = json_str(r3.json.as_ref(), "cwd_source");
    ctx.check_n(
        36,
        r3_cwd == Some(ctx.project.as_str()) && r3_src == Some("disk"),
        format!(
            "{} / {}",
            r3_cwd.unwrap_or("null"),
            r3_src.unwrap_or("null")
        ),
    );

    let r4 = tool_result(run.resp(4));
    ctx.check_n(
        37,
        r4.is_error && r4.text.contains("不存在"),
        truncate_chars(&r4.text, 160),
    );

    let r5 = tool_result(run.resp(5));
    let r5_ok = r5.json.as_ref().map(|j| {
        let caps = j
            .pointer("/sections/capabilities")
            .and_then(Value::as_str)
            .unwrap_or("");
        let dirs = j
            .pointer("/sections/user_directives")
            .and_then(Value::as_str)
            .unwrap_or("");
        caps.contains("test-skill") && dirs.contains("第一阶段")
    });
    ctx.check_n(
        38,
        !r5.is_error && r5_ok == Some(true),
        truncate_chars(&r5.text, 160),
    );

    let r6 = tool_result(run.resp(6));
    ctx.check_n(
        39,
        !r6.is_error
            && r6
                .json
                .as_ref()
                .and_then(|j| j.get("dry_run"))
                .and_then(Value::as_bool)
                == Some(true),
        truncate_chars(&r6.text, 160),
    );
    let r6_caps = r6
        .json
        .as_ref()
        .and_then(|j| j.pointer("/relay_package/capabilities"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let r6_dirs = r6
        .json
        .as_ref()
        .and_then(|j| j.pointer("/relay_package/user_directives"))
        .and_then(Value::as_str)
        .unwrap_or("");
    ctx.check_n(
        40,
        r6_caps.contains("test-skill") && r6_dirs.contains("第一阶段"),
        "",
    );
    let r6_wl = r6
        .json
        .as_ref()
        .and_then(|j| j.pointer("/relay_package/work_line"))
        .and_then(Value::as_str);
    let r6_hi = r6
        .json
        .as_ref()
        .and_then(|j| j.pointer("/relay_package/handoff_intent"))
        .and_then(Value::as_str);
    let r6_await = r6
        .json
        .as_ref()
        .and_then(|j| j.pointer("/relay_package/must_await_user"))
        .and_then(Value::as_bool);
    ctx.check_n(
        41,
        r6_wl == Some("toolchain") && r6_hi == Some("await_user") && r6_await == Some(true),
        r6.json
            .as_ref()
            .and_then(|j| j.get("relay_package"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    let r6_preview = r6
        .json
        .as_ref()
        .and_then(|j| j.get("handoff_preview"))
        .and_then(Value::as_str)
        .unwrap_or("");
    ctx.check_n(
        42,
        r6_preview.contains("复工判定") && r6_preview.contains("toolchain"),
        "",
    );

    let r7 = tool_result(run.resp(7));
    ctx.check_n(
        43,
        r7.is_error && r7.text.contains("缺少"),
        truncate_chars(&r7.text, 200),
    );

    let r8 = tool_result(run.resp(8));
    let r8_ok = r8.json.as_ref().map(|j| {
        let warnings = j
            .pointer("/relay_package/warnings")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let texts: Vec<String> = warnings
            .iter()
            .map(|w| w.as_str().unwrap_or("").to_string())
            .collect();
        warnings.len() >= 4
            && texts.iter().any(|w| w.contains("所需能力"))
            && texts.iter().any(|w| w.contains("用户长期指令"))
    });
    ctx.check_n(
        44,
        !r8.is_error && r8_ok == Some(true),
        truncate_chars(&r8.text, 160),
    );

    let r9 = tool_result(run.resp(9));
    let r9_skip_ok = r9
        .json
        .as_ref()
        .and_then(|j| j.get("skip_until"))
        .map(|v| match v {
            Value::String(s) => !s.is_empty(),
            Value::Null => false,
            other => lh_core::js::js_truthy(other),
        })
        .unwrap_or(false);
    ctx.check_n(
        45,
        !r9.is_error && r9_skip_ok,
        truncate_chars(&r9.text, 160),
    );

    let st = ctx.load_state();
    let status_after = st
        .sessions
        .get(SESSION_SELFTEST)
        .map(|s| s.status.as_str().to_string())
        .unwrap_or_default();
    ctx.check_n(
        46,
        status_after == "active" && st.handoffs.is_empty(),
        format!("status={status_after} handoffs={}", st.handoffs.len()),
    );
    let skip_second = st
        .sessions
        .get(SESSION_TWO)
        .and_then(|s| s.get_extra("skip_until"))
        .map(lh_core::js::js_truthy)
        .unwrap_or(false);
    ctx.check_n(47, skip_second, "");

    // ---- 2.4 subagent isolation: only the main session may switch/defer ----
    let no_proof = json!({
        "session_id": SESSION_UNIQUE,
        "handoff_prompt": "没有来源凭据",
        "dry_run": true,
    });
    let no_proof_run = ctx.mcp(&[tool_call(31, "request_window_switch", no_proof.clone())]);
    let r31 = no_proof_run.tool(31);
    ctx.check_n(
        48,
        r31.is_error && r31.text.contains("无法从会话记录确认"),
        truncate_chars(&r31.text, 200),
    );

    record_switch_call_at(
        &ctx.home,
        SESSION_UNIQUE,
        &no_proof,
        now_ms() - 20 * 60 * 1000,
    );
    let stale_run = ctx.mcp(&[tool_call(32, "request_window_switch", no_proof.clone())]);
    let r32 = stale_run.tool(32);
    ctx.check_n(
        49,
        r32.is_error && r32.text.contains("无法从会话记录确认"),
        truncate_chars(&r32.text, 200),
    );

    record_switch_call_by(&ctx.home, SESSION_UNIQUE, "agent-99", &no_proof, now_ms());
    let sub_wire = agent_wire_path(&ctx.home, SESSION_UNIQUE, "agent-99");
    set_mtime_secs_ago(&sub_wire, 300);
    let sub_run = ctx.mcp(&[tool_call(33, "request_window_switch", no_proof.clone())]);
    let r33 = sub_run.tool(33);
    ctx.check_n(
        50,
        r33.is_error && r33.text.contains("来自子代理 agent-99"),
        truncate_chars(&r33.text, 220),
    );

    let busy_args = json!({
        "session_id": SESSION_NOGATE,
        "handoff_prompt": "子代理运行中",
        "dry_run": true,
    });
    record_switch_call(&ctx.home, SESSION_NOGATE, &busy_args);
    update_locked(&ctx.paths, |s| {
        if let Some(sess) = s.sessions.get_mut(SESSION_NOGATE) {
            sess.subagents = obj(json!({"agent-77": {"started_at": now_ms()}}));
        }
    });
    let busy_run = ctx.mcp(&[tool_call(34, "request_window_switch", busy_args.clone())]);
    let r34 = busy_run.tool(34);
    ctx.check_n(
        51,
        r34.is_error && r34.text.contains("子代理正在运行"),
        truncate_chars(&r34.text, 220),
    );

    let defer_busy = json!({
        "session_id": SESSION_NOGATE,
        "minutes": 5,
        "reason": "subagent",
    });
    // 老板新拍板（2026-12-25）：子代理运行中主会话仍可 defer_handoff 暂停提醒，真实交班（051）仍拒。
    record_defer_call(&ctx.home, SESSION_NOGATE, &defer_busy);
    let defer_busy_run = ctx.mcp(&[tool_call(36, "defer_handoff", defer_busy)]);
    let r36 = defer_busy_run.tool(36);
    let defer_ok = !r36.is_error
        && r36
            .json
            .as_ref()
            .and_then(|j| j.get("ok"))
            .and_then(Value::as_bool)
            == Some(true)
        && json_str(r36.json.as_ref(), "skip_until").is_some_and(|s| !s.is_empty());
    let persisted_skip = lh_core::load_state(&ctx.paths)
        .ok()
        .and_then(|st| {
            st.sessions
                .get(SESSION_NOGATE)
                .and_then(|sess| sess.get_extra("skip_until").cloned())
                .and_then(|v| v.as_f64())
        })
        .is_some_and(|ms| ms > now_ms() as f64);
    ctx.check_n(
        52,
        defer_ok && persisted_skip,
        truncate_chars(&r36.text, 220),
    );
    update_locked(&ctx.paths, |s| {
        if let Some(sess) = s.sessions.get_mut(SESSION_NOGATE) {
            sess.subagents.clear();
            // Restore shared fixture session baseline after check 52's now-successful defer_handoff
            // (skip_until / skip_reason / alerts) so later §7 checks on SESSION_NOGATE are unaffected.
            sess.set_extra("skip_until", Value::from(0));
            sess.set_extra("skip_reason", Value::Null);
            sess.alerts = lh_core::Alerts::default();
        }
    });

    let ok_args = json!({
        "session_id": SESSION_SELFTEST,
        "handoff_prompt": "主会话交班（selftest dry-run）",
        "dry_run": true,
    });
    record_switch_call(&ctx.home, SESSION_SELFTEST, &ok_args);
    let ok_run = ctx.mcp(&[tool_call(35, "request_window_switch", ok_args)]);
    let r35 = ok_run.tool(35);
    ctx.check_n(
        53,
        !r35.is_error
            && r35
                .json
                .as_ref()
                .and_then(|j| j.get("dry_run"))
                .and_then(Value::as_bool)
                == Some(true)
            && r35
                .json
                .as_ref()
                .and_then(|j| j.get("caller_agent"))
                .and_then(Value::as_str)
                == Some("main"),
        truncate_chars(&r35.text, 220),
    );
}
