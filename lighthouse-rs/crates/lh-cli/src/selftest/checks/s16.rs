//! §16 测量过期/失效不得判健康 (selftest.mjs:1630-1812, HOST-EXISTING-209..230).

use std::path::{Path, PathBuf};

use lh_core::measure::measure_session;
use lh_core::{UpdateOptions, register_session, update_state_try};
use serde_json::{Value, json};

use crate::selftest::checks::common::{
    load_cfg, mk_session, num_str, opt_num_str, write_json, write_text,
};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{SESSION_MEASURE, append_json_line, write_text_direct};
use crate::selftest::support::now_ms;
use crate::selftest::support::wire::agent_wire_path;
use crate::selftest::support::{tool_call, tool_result};

fn write_session_state(home: &Path, id: &str, cwd: &str, created: i64, updated: i64) {
    let path = home
        .join("sessions")
        .join("wd_test")
        .join(id)
        .join("state.json");
    let text =
        json!({"id": id, "cwd": cwd, "createdAt": created, "updatedAt": updated}).to_string();
    let _ = write_text_direct(&path, &text);
}

fn register_and_clear_measure(ctx: &Ctx, id: &str, cwd: &str, id_announced: Option<bool>) {
    let paths = ctx.paths.clone();
    let _ = update_state_try(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(3000),
            required: true,
        },
        |s| -> lh_core::Result<()> {
            register_session(s, &paths, id, Some(cwd), "session-start", "disk", now_ms())?;
            if let Some(sess) = s.sessions.get_mut(id) {
                sess.measure = None;
                if let Some(v) = id_announced {
                    sess.set_extra("id_announced", Value::Bool(v));
                }
            }
            Ok(())
        },
    );
}

fn measure_input(ctx: &Ctx, id: &str) -> Option<Value> {
    ctx.load_state()
        .sessions
        .get(id)
        .and_then(|s| s.measure.as_ref())
        .map(|m| Value::Object(m.clone()))
}

fn write_wire(home: &Path, session: &str, lines: &[Value]) -> PathBuf {
    let wire = agent_wire_path(home, session, "main");
    if let Some(parent) = wire.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
    let _ = write_text_direct(&wire, &format!("{}\n", body.join("\n")));
    wire
}

pub fn run(ctx: &mut Ctx) {
    let project = ctx.project.clone();
    let home = ctx.home.clone();
    let cfg0 = load_cfg(&ctx.paths);
    let old = now_ms() - cfg0.freshness_ms as i64 - 60_000;

    let stale_session = "session_stale_measure";
    write_session_state(&home, stale_session, &project, old, old);
    let stale_wire = write_wire(
        &home,
        stale_session,
        &[
            json!({"type": "llm.request", "modelAlias": "test/model"}),
            json!({"type": "token_counting.measured", "tokens": 10000, "time": old}),
        ],
    );
    register_and_clear_measure(ctx, stale_session, &project, None);

    let input = measure_input(ctx, stale_session);
    let ma = measure_session(&ctx.paths, stale_session, &cfg0, input.as_ref(), now_ms());
    ctx.check_n(
        209,
        ma.as_ref().map(|m| !m.fresh && m.stale).unwrap_or(false),
        ma.as_ref()
            .map(|m| {
                format!(
                    "fresh={} stale={} age={}",
                    m.fresh,
                    m.stale,
                    opt_num_str(m.age_ms)
                )
            })
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(
        210,
        ma.as_ref()
            .map(|m| m.pct == Some(10.0) && !m.fresh)
            .unwrap_or(false),
        ma.as_ref()
            .map(|m| format!("pct={} fresh={}", opt_num_str(m.pct), m.fresh))
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(
        211,
        ma.as_ref().map(|m| !m.session_busy).unwrap_or(false),
        ma.as_ref()
            .map(|m| format!("busy={} wire_active={}", m.session_busy, m.wire_active))
            .unwrap_or_else(|| "null".to_string()),
    );

    let gate_a = ctx.mcp(&[tool_call(
        1,
        "get_context_status",
        json!({"session_id": stale_session}),
    )]);
    let json_a = gate_a.tool(1).json.unwrap_or_else(|| json!({}));
    ctx.check_n(
        212,
        json_a.get("healthy") != Some(&Value::Bool(true)),
        format!(
            "status={} healthy={}",
            json_a
                .get("status")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            json_a
                .get("healthy")
                .map(|v| v.to_string())
                .unwrap_or_default()
        ),
    );
    let status_a = json_a
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    ctx.check_n(
        213,
        status_a.starts_with("stale"),
        format!("status={status_a}"),
    );
    let hint_a = json_a
        .get("hint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    ctx.check_n(
        214,
        !hint_a.contains("上下文健康"),
        hint_a.chars().take(60).collect::<String>(),
    );
    let measurement_ok = json_a.get("measurement").map(|m| {
        let age_ok = m.get("age_ms").map(|v| !v.is_null()).unwrap_or(false);
        let source_ok = m
            .get("source")
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        let reason_ok = m
            .get("reason")
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        age_ok && source_ok && reason_ok
    });
    ctx.check_n(
        215,
        measurement_ok == Some(true),
        json_a
            .get("measurement")
            .map(|m| m.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // (b) new LLM progress events without a new measurement
    let _ = append_json_line(
        &stale_wire,
        &json!({"type": "turn.prompt", "agentId": "main", "turnId": 1, "time": now_ms()}),
    );
    let _ = append_json_line(
        &stale_wire,
        &json!({"type": "context.append_loop_event", "agentId": "main", "time": now_ms()}),
    );
    let input_b = measure_input(ctx, stale_session);
    let mb = measure_session(&ctx.paths, stale_session, &cfg0, input_b.as_ref(), now_ms());
    ctx.check_n(
        216,
        mb.as_ref()
            .map(|m| {
                m.miss_reason
                    .as_deref()
                    .map(|r| !r.is_empty())
                    .unwrap_or(false)
            })
            .unwrap_or(false),
        mb.as_ref()
            .and_then(|m| m.miss_reason.clone())
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(
        217,
        mb.as_ref().map(|m| m.from_cache).unwrap_or(false),
        mb.as_ref()
            .map(|m| m.from_cache.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(
        218,
        mb.as_ref().map(|m| !m.fresh).unwrap_or(false),
        mb.as_ref()
            .map(|m| m.fresh.to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    // (c) fresh measurement restores healthy
    let _ = append_json_line(
        &stale_wire,
        &json!({"type": "token_counting.turn_recorded", "agentId": "main", "turnId": 1, "tokens": 40000, "time": now_ms()}),
    );
    let input_c = measure_input(ctx, stale_session);
    let mc = measure_session(&ctx.paths, stale_session, &cfg0, input_c.as_ref(), now_ms());
    ctx.check_n(
        219,
        mc.as_ref()
            .map(|m| m.fresh && m.tokens == 40000.0 && !m.stale)
            .unwrap_or(false),
        mc.as_ref()
            .map(|m| {
                format!(
                    "fresh={} tokens={} stale={} src={}",
                    m.fresh,
                    num_str(m.tokens),
                    m.stale,
                    m.source
                )
            })
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(
        220,
        mc.as_ref()
            .map(|m| m.source == "turn_recorded")
            .unwrap_or(false),
        mc.as_ref()
            .map(|m| m.source.clone())
            .unwrap_or_else(|| "null".to_string()),
    );
    let gate_c = ctx.mcp(&[tool_call(
        1,
        "get_context_status",
        json!({"session_id": stale_session}),
    )]);
    let json_c = gate_c.tool(1).json.unwrap_or_else(|| json!({}));
    ctx.check_n(
        221,
        json_c.get("status").and_then(Value::as_str) == Some("healthy")
            && json_c.get("healthy") == Some(&Value::Bool(true)),
        format!(
            "status={} healthy={} pct={}",
            json_c
                .get("status")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            json_c
                .get("healthy")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            json_c
                .pointer("/measured/pct")
                .map(|v| v.to_string())
                .unwrap_or_default()
        ),
    );

    // (d) alternating sessions keep their own cache; cross-session reuse invalidated
    let cfg_d = load_cfg(&ctx.paths);
    let state_d = ctx.load_state();
    let s_a_input = state_d
        .sessions
        .get(SESSION_MEASURE)
        .and_then(|s| s.measure.as_ref())
        .map(|m| Value::Object(m.clone()));
    let ma1 = measure_session(
        &ctx.paths,
        SESSION_MEASURE,
        &cfg_d,
        s_a_input.as_ref(),
        now_ms(),
    );
    let b_input = measure_input(ctx, stale_session);
    let mb1 = measure_session(
        &ctx.paths,
        stale_session,
        &cfg_d,
        b_input.as_ref(),
        now_ms(),
    );
    let ma2 = measure_session(
        &ctx.paths,
        SESSION_MEASURE,
        &cfg_d,
        s_a_input.as_ref(),
        now_ms(),
    );
    let alt_ok = match (&ma1, &mb1, &ma2) {
        (Some(a1), Some(b1), Some(a2)) => a1.tokens != b1.tokens && a1.tokens == a2.tokens,
        _ => false,
    };
    ctx.check_n(
        222,
        alt_ok,
        format!(
            "A={} B={} A2={}",
            ma1.as_ref()
                .map(|m| num_str(m.tokens))
                .unwrap_or_else(|| "null".into()),
            mb1.as_ref()
                .map(|m| num_str(m.tokens))
                .unwrap_or_else(|| "null".into()),
            ma2.as_ref()
                .map(|m| num_str(m.tokens))
                .unwrap_or_else(|| "null".into()),
        ),
    );
    let cache_session = ma1.as_ref().map(|m| m.cache.session_id.clone());
    ctx.check_n(
        223,
        cache_session.as_deref() == Some(SESSION_MEASURE),
        cache_session.clone().unwrap_or_else(|| "null".to_string()),
    );
    let stale_wire_str = stale_wire.to_string_lossy().to_string();
    let foreign = ma1.as_ref().map(|m| {
        let mut v = m.cache.to_value();
        if let Value::Object(map) = &mut v {
            map.insert("session_id".into(), json!("session_someone_else"));
            map.insert("file".into(), json!(stale_wire_str));
        }
        v
    });
    let m_cross = measure_session(
        &ctx.paths,
        stale_session,
        &cfg_d,
        foreign.as_ref(),
        now_ms(),
    );
    ctx.check_n(
        224,
        m_cross
            .as_ref()
            .map(|m| m.cache_invalid_reason.as_deref() == Some("session-mismatch"))
            .unwrap_or(false),
        m_cross
            .as_ref()
            .and_then(|m| m.cache_invalid_reason.clone())
            .unwrap_or_else(|| "null".to_string()),
    );

    // (e) unknown limit does not fake pct; usage.record yields tokens
    let unknown_session = "session_unknown_limit_stale";
    write_session_state(&home, unknown_session, &project, old, old);
    let _ = write_wire(
        &home,
        unknown_session,
        &[
            json!({"type": "token_counting.measured", "agentId": "main", "tokens": 90000, "time": old}),
            json!({"type": "usage.record", "agentId": "main", "model": "no/such-model", "usage": {"inputOther": 5000, "output": 100, "inputCacheRead": 0, "inputCacheCreation": 0}, "time": now_ms()}),
        ],
    );
    register_and_clear_measure(ctx, unknown_session, &project, None);
    let input_e = measure_input(ctx, unknown_session);
    let me = measure_session(
        &ctx.paths,
        unknown_session,
        &cfg_d,
        input_e.as_ref(),
        now_ms(),
    );
    ctx.check_n(
        225,
        me.as_ref()
            .map(|m| !m.limit_known && m.pct.is_none())
            .unwrap_or(false),
        me.as_ref()
            .map(|m| {
                format!(
                    "limit_known={} pct={} model={}",
                    m.limit_known,
                    opt_num_str(m.pct),
                    m.model.clone().unwrap_or_else(|| "null".into())
                )
            })
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(
        226,
        me.as_ref()
            .map(|m| m.tokens == 5100.0 && m.source == "usage")
            .unwrap_or(false),
        me.as_ref()
            .map(|m| format!("tokens={} src={}", num_str(m.tokens), m.source))
            .unwrap_or_else(|| "null".to_string()),
    );

    // (f) hook: stale measure + session progressing → remind; block on Stop
    let hook_stale = "session_hook_stale";
    write_session_state(&home, hook_stale, &project, old, now_ms());
    let hs_wire = write_wire(
        &home,
        hook_stale,
        &[
            json!({"type": "token_counting.measured", "agentId": "main", "tokens": 20000, "time": old}),
            json!({"type": "turn.recorded", "agentId": "main", "turnId": 1, "time": now_ms()}),
        ],
    );
    register_and_clear_measure(ctx, hook_stale, &project, Some(true));
    write_json(
        &ctx.config_path(),
        &json!({"launch": "none", "stale_remind_ms": 1000, "stale_block_ms": 2000, "wire_active_ms": 600000}),
        false,
    );
    let _ = write_wire(
        &home,
        hook_stale,
        &[
            json!({"type": "token_counting.measured", "agentId": "main", "tokens": 20000, "time": old}),
            json!({"type": "turn.ended", "agentId": "main", "turnId": 1, "time": now_ms()}),
        ],
    );
    let _ = &hs_wire;
    let hs_run = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": hook_stale, "cwd": project}),
    );
    ctx.check_n(
        227,
        hs_run.stdout.contains("上下文测量失效"),
        hs_run
            .stdout
            .replace('\n', " | ")
            .chars()
            .take(120)
            .collect::<String>(),
    );
    let hs_stop = ctx.hook("stop", &json!({"session_id": hook_stale, "cwd": project}));
    ctx.check_n(
        228,
        hs_stop.status == Some(2),
        format!(
            "exit={:?} err={}",
            hs_stop.status,
            hs_stop
                .stderr
                .replace('\n', " ")
                .chars()
                .take(80)
                .collect::<String>()
        ),
    );

    // (g) idle stale session is not disturbed
    let idle_session = "session_idle_stale";
    write_session_state(&home, idle_session, &project, old, old);
    let i_wire = write_wire(
        &home,
        idle_session,
        &[
            json!({"type": "token_counting.measured", "agentId": "main", "tokens": 20000, "time": old}),
        ],
    );
    crate::selftest::checks::common::set_mtime_ms_ago(&i_wire, now_ms() - old);
    register_and_clear_measure(ctx, idle_session, &project, Some(true));
    let idle_run = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": idle_session, "cwd": project}),
    );
    ctx.check_n(229, !idle_run.stdout.contains("上下文测量失效"), {
        let s = idle_run.stdout.replace('\n', " | ");
        if s.is_empty() {
            "(无输出)".to_string()
        } else {
            s.chars().take(100).collect()
        }
    });
    let idle_stop = ctx.hook("stop", &json!({"session_id": idle_session, "cwd": project}));
    ctx.check_n(
        230,
        idle_stop.status == Some(0),
        format!("exit={:?}", idle_stop.status),
    );

    write_json(&ctx.config_path(), &json!({"launch": "none"}), true);
    let _ = (write_text, mk_session, tool_result);
}
