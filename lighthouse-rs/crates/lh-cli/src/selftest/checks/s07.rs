//! §7 钩子：id 注入 / 提醒 / Stop / 压缩 (selftest.mjs:668-812, HOST-EXISTING-068..098).

use lh_core::paths::ARCHIVE_FILENAME;
use lh_core::state::{Alerts, SessionStatus};
use serde_json::{Value, json};

use crate::selftest::checks::common::{load_cfg, write_json};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{
    CWD_HINT, SESSION_HOOK, SESSION_NOGATE, default_goal_archive, default_goal_id,
};
use crate::selftest::support::now_ms;

fn count_of(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.get("count")).and_then(Value::as_f64)
}

pub fn run(ctx: &mut Ctx) {
    let project = ctx.project.clone();
    let empty_project = ctx.empty_project.clone();
    let no_gate = SESSION_NOGATE;
    let hook_session = SESSION_HOOK;

    let g1 = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": no_gate, "cwd": CWD_HINT}),
    );
    let no_gate_archive = default_goal_archive(&empty_project, &default_goal_id(no_gate));
    ctx.check_n(
        68,
        g1.stdout.contains(&format!("本窗口 session_id={no_gate}"))
            && g1.stdout.contains("无需 init")
            && g1.stdout.contains(&no_gate_archive),
        g1.stdout.chars().take(240).collect::<String>(),
    );
    let g2 = ctx.hook("stop", &json!({"session_id": no_gate}));
    ctx.check_n(69, g2.status == Some(2), format!("exit={:?}", g2.status));

    // reset session_hook to active defaults
    crate::selftest::checks::common::update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(hook_session) {
            x.status = SessionStatus::Active;
            x.alerts = Alerts::default();
            x.set_extra("id_announced", Value::Bool(false));
            x.set_extra("skip_until", Value::from(0));
            x.measure = None;
        }
    });
    crate::selftest::checks::common::update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(hook_session) {
            x.set_extra("id_announced", Value::Bool(true));
        }
    });
    let _h0 = ctx.hook("session-start", &json!({"session_id": hook_session}));
    let announced = ctx
        .load_state()
        .sessions
        .get(hook_session)
        .and_then(|s| s.get_extra("id_announced"))
        .and_then(Value::as_bool);
    ctx.check_n(
        70,
        announced == Some(false),
        format!("id_announced={announced:?}"),
    );

    let h1 = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": hook_session, "cwd": CWD_HINT}),
    );
    ctx.check_n(
        71,
        h1.stdout
            .contains(&format!("本窗口 session_id={hook_session}")),
        h1.stdout.chars().take(200).collect::<String>(),
    );
    ctx.check_n(
        72,
        h1.stdout.contains("【灯塔自动生效】")
            && h1.stdout.contains("灯塔已亮：当前进度")
            && h1.stdout.contains(ARCHIVE_FILENAME),
        "",
    );
    ctx.check_n(
        73,
        h1.stdout.contains("内容已经太多（60%）") && h1.stdout.contains("request_window_switch"),
        h1.stdout.chars().take(300).collect::<String>(),
    );

    let st1 = ctx.load_state();
    let sess1 = st1.sessions.get(hook_session).cloned().unwrap_or_default();
    ctx.check_n(
        74,
        sess1.get_extra("cwd").and_then(Value::as_str) == Some(project.as_str())
            && sess1.get_extra("cwd_source").and_then(Value::as_str) == Some("disk"),
        format!(
            "{} / {}",
            sess1
                .get_extra("cwd")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            sess1
                .get_extra("cwd_source")
                .map(|v| v.to_string())
                .unwrap_or_default()
        ),
    );
    let hint = sess1
        .get_extra("cwd_hint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    ctx.check_n(75, hint.contains("Program Files"), hint);
    ctx.check_n(76, sess1.alerts.get_bool("soft") == Some(true), "");

    let h2 = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": hook_session, "cwd": CWD_HINT}),
    );
    ctx.check_n(
        77,
        !h2.stdout.contains("内容已经太多（60%）"),
        h2.stdout.chars().take(200).collect::<String>(),
    );

    crate::selftest::checks::common::update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(hook_session) {
            x.set_extra("skip_until", Value::from(now_ms() - 1000));
            x.alerts.set("soft", true);
        }
    });
    let h2b = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": hook_session, "cwd": CWD_HINT}),
    );
    ctx.check_n(
        78,
        h2b.stdout.contains("内容已经太多（60%）"),
        h2b.stdout.chars().take(200).collect::<String>(),
    );
    let skip_until = ctx
        .load_state()
        .sessions
        .get(hook_session)
        .and_then(|s| s.get_extra("skip_until"))
        .cloned()
        .unwrap_or(Value::Null);
    ctx.check_n(79, skip_until.as_f64() == Some(0.0), skip_until.to_string());

    let h3 = ctx.hook("stop", &json!({"session_id": hook_session}));
    ctx.check_n(80, h3.status == Some(2), format!("exit={:?}", h3.status));
    ctx.check_n(
        81,
        h3.stderr.contains("defer_handoff") && h3.stderr.contains("request_window_switch"),
        h3.stderr.chars().take(240).collect::<String>(),
    );
    let h4 = ctx.hook("stop", &json!({"session_id": hook_session}));
    ctx.check_n(82, h4.status == Some(0), format!("exit={:?}", h4.status));

    let cfg_path = ctx.config_path();
    write_json(
        &cfg_path,
        &json!({"launch": "none", "enforce": "every-turn"}),
        true,
    );
    crate::selftest::checks::common::update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(hook_session) {
            x.alerts.set("last_stop_block_at", 0);
            x.alerts.set("stop", false);
        }
    });
    let e1 = ctx.hook("stop", &json!({"session_id": hook_session}));
    let e2 = ctx.hook("stop", &json!({"session_id": hook_session}));
    crate::selftest::checks::common::update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(hook_session) {
            x.alerts.set("last_stop_block_at", now_ms() - 30000);
        }
    });
    let e3 = ctx.hook("stop", &json!({"session_id": hook_session}));
    ctx.check_n(83, e1.status == Some(2), format!("exit={:?}", e1.status));
    ctx.check_n(84, e2.status == Some(0), format!("exit={:?}", e2.status));
    ctx.check_n(85, e3.status == Some(2), format!("exit={:?}", e3.status));
    write_json(&cfg_path, &json!({"launch": "none"}), true);
    crate::selftest::checks::common::update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(hook_session) {
            x.alerts = Alerts::default();
        }
    });

    let _h5 = ctx.hook(
        "post-compact",
        &json!({"session_id": hook_session, "estimatedTokenCount": 5000}),
    );
    let st5 = ctx.load_state();
    let s5 = st5.sessions.get(hook_session).cloned().unwrap_or_default();
    let tokens_after = s5.get_extra("tokens_after").and_then(Value::as_f64);
    ctx.check_n(
        86,
        s5.alerts.get_bool("soft") == Some(false)
            && s5.alerts.get_bool("stop") == Some(false)
            && s5.measure.is_none()
            && tokens_after == Some(5000.0),
        format!("{:?}", s5.alerts.fields),
    );

    let _h6 = ctx.hook(
        "pre-compact",
        &json!({"session_id": hook_session, "tokenCount": 60000}),
    );
    let st6 = ctx.load_state();
    let s6 = st6.sessions.get(hook_session).cloned().unwrap_or_default();
    ctx.check_n(
        87,
        s6.get_extra("compaction_pending").and_then(Value::as_bool) == Some(true)
            && s6.alerts.get_bool("soft") == Some(false),
        format!("{:?}", s6.get_extra("compaction_pending")),
    );

    let _h7 = ctx.hook(
        "session-end",
        &json!({"session_id": hook_session, "reason": "exit"}),
    );
    let st7 = ctx.load_state();
    let status7 = st7
        .sessions
        .get(hook_session)
        .map(|s| s.status.as_str().to_string())
        .unwrap_or_default();
    ctx.check_n(88, status7 == "ended", status7);

    let h8 = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": hook_session, "cwd": CWD_HINT}),
    );
    let st8 = ctx.load_state();
    let s8 = st8.sessions.get(hook_session).cloned().unwrap_or_default();
    ctx.check_n(
        89,
        s8.status == SessionStatus::Active && s8.alerts.get_bool("soft") == Some(true),
        s8.status.as_str().to_string(),
    );
    ctx.check_n(
        90,
        h8.stdout
            .contains(&format!("本窗口 session_id={hook_session}")),
        h8.stdout.chars().take(160).collect::<String>(),
    );

    // ---- 2.4 subagent isolation ----
    crate::selftest::checks::common::update_locked(&ctx.paths, |s| {
        if let Some(x) = s.sessions.get_mut(hook_session) {
            x.alerts = Alerts::default();
            x.set_extra("id_announced", Value::Bool(false));
        }
    });
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": hook_session, "agentName": "agent-99"}),
    );
    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": hook_session, "agentName": "agent-99"}),
    );
    let st_dup = ctx.load_state();
    let dup_marker = st_dup
        .sessions
        .get(hook_session)
        .and_then(|s| s.subagents.get("agent-99"));
    ctx.check_n(
        91,
        dup_marker.is_some() && count_of(dup_marker) == Some(2.0),
        st_dup
            .sessions
            .get(hook_session)
            .map(|s| Value::Object(s.subagents.clone()).to_string())
            .unwrap_or_default(),
    );
    let _ = ctx.hook(
        "subagent-stop",
        &json!({"session_id": hook_session, "agentName": "agent-99"}),
    );
    let st_dup1 = ctx.load_state();
    let dup1_marker = st_dup1
        .sessions
        .get(hook_session)
        .and_then(|s| s.subagents.get("agent-99"));
    ctx.check_n(
        92,
        dup1_marker.is_some() && count_of(dup1_marker) == Some(1.0),
        st_dup1
            .sessions
            .get(hook_session)
            .map(|s| Value::Object(s.subagents.clone()).to_string())
            .unwrap_or_default(),
    );
    let _ = ctx.hook(
        "subagent-stop",
        &json!({"session_id": hook_session, "agentName": "agent-99"}),
    );
    let st_dup0 = ctx.load_state();
    ctx.check_n(
        93,
        st_dup0
            .sessions
            .get(hook_session)
            .and_then(|s| s.subagents.get("agent-99"))
            .is_none(),
        st_dup0
            .sessions
            .get(hook_session)
            .map(|s| Value::Object(s.subagents.clone()).to_string())
            .unwrap_or_default(),
    );

    let _ = ctx.hook(
        "subagent-start",
        &json!({"session_id": hook_session, "agentName": "agent-99"}),
    );
    let st_sa1 = ctx.load_state();
    let sa1_marker = st_sa1
        .sessions
        .get(hook_session)
        .and_then(|s| s.subagents.get("agent-99"));
    ctx.check_n(
        94,
        sa1_marker.is_some(),
        st_sa1
            .sessions
            .get(hook_session)
            .map(|s| Value::Object(s.subagents.clone()).to_string())
            .unwrap_or_default(),
    );
    let sa2 = ctx.hook("stop", &json!({"session_id": hook_session}));
    ctx.check_n(95, sa2.status == Some(0), format!("exit={:?}", sa2.status));
    let sa3 = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": hook_session, "cwd": CWD_HINT}),
    );
    ctx.check_n(
        96,
        sa3.stdout
            .contains(&format!("本窗口 session_id={hook_session}")),
        sa3.stdout.chars().take(160).collect::<String>(),
    );
    let _ = ctx.hook(
        "subagent-stop",
        &json!({"session_id": hook_session, "agentName": "agent-99"}),
    );
    let st_sa4 = ctx.load_state();
    ctx.check_n(
        97,
        st_sa4
            .sessions
            .get(hook_session)
            .and_then(|s| s.subagents.get("agent-99"))
            .is_none(),
        st_sa4
            .sessions
            .get(hook_session)
            .map(|s| Value::Object(s.subagents.clone()).to_string())
            .unwrap_or_default(),
    );
    let sa5 = ctx.hook("stop", &json!({"session_id": hook_session}));
    ctx.check_n(98, sa5.status == Some(2), format!("exit={:?}", sa5.status));
    let _ = load_cfg;
}
