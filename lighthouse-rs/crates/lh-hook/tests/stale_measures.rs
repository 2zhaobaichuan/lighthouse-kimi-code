mod support;

use serde_json::json;
use support::*;

const STALE_TITLE: &str = "【上下文测量失效，建议收拢并交班】";
const STALE_STOP_TITLE: &str = "【上下文测量持续失效，不能直接结束】";

fn append_turn_ended(wire: &std::path::Path, time: i64) {
    append_text(
        wire,
        &(json!({"type": "turn.ended", "agentId": "main", "reason": "completed", "time": time})
            .to_string()
            + "\n"),
    );
}

#[test]
fn t14_stale_measure_reminds_throttles_and_blocks_on_stop() {
    let fx = selftest_fixture("stale14");
    let home = &fx.home;
    let sid = "session_stale_busy";
    let base = now_ms();
    let wire = mk_stale_session(home, sid, &fx.project, 10000, base - 660000, "test/model");
    append_turn_ended(&wire, now_ms());

    let p1 = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert_eq!(p1.status, 0, "p1 stderr={}", p1.stderr);
    assert!(p1.stdout.contains(STALE_TITLE), "t14 stdout={}", p1.stdout);
    assert!(
        p1.stdout.contains("约 10%（过期值，不可当健康）"),
        "t14 pct stdout={}",
        p1.stdout
    );
    let log = home.monitor_log();
    assert!(
        log.contains(&format!("stale-measure-reminder {sid} age="))
            && log.contains("source=measured tokens=10000 count=1"),
        "t14 log={log}"
    );
    let st = home.state();
    let alerts = st.sessions.get(sid).unwrap().alerts.clone();
    assert_eq!(
        alerts.get("measure_invalid_count"),
        Some(&json!(1)),
        "t14 alerts={:?}",
        alerts.fields
    );
    assert!(
        matches!(
            alerts.get("measure_invalid_at"),
            Some(serde_json::Value::Number(_))
        ),
        "t14 measure_invalid_at missing"
    );

    // Throttled within stale_remind_interval_ms (300000).
    let p2 = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        !p2.stdout.contains(STALE_TITLE),
        "t14 throttle stdout={}",
        p2.stdout
    );
    let st2 = home.state();
    assert_eq!(
        st2.sessions
            .get(sid)
            .unwrap()
            .alerts
            .get("measure_invalid_count"),
        Some(&json!(1)),
        "t14 throttle count"
    );

    // After the interval, remind again.
    home.update_state(|s| {
        s.sessions
            .get_mut(sid)
            .unwrap()
            .alerts
            .set("measure_invalid_at", now_ms() - 400000);
    });
    let p3 = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert!(
        p3.stdout.contains(STALE_TITLE),
        "t14 again stdout={}",
        p3.stdout
    );
    let st3 = home.state();
    assert_eq!(
        st3.sessions
            .get(sid)
            .unwrap()
            .alerts
            .get("measure_invalid_count"),
        Some(&json!(2)),
        "t14 again count"
    );

    // age 660s < stale_block_ms 1200s: Stop is not blocked by stale.
    let s_short = home.run_hook("stop", &json!({"session_id": sid}));
    assert_eq!(s_short.status, 0, "t14 short stop exit={}", s_short.status);

    // Age >= stale_block_ms: Stop blocks with the stale message.
    let sid2 = "session_stale_block";
    let wire2 = mk_stale_session(
        home,
        sid2,
        &fx.project,
        10000,
        now_ms() - 1260000,
        "test/model",
    );
    append_turn_ended(&wire2, now_ms());
    let sb = home.run_hook("stop", &json!({"session_id": sid2}));
    assert_eq!(sb.status, 2, "t14 stale stop exit={}", sb.status);
    assert!(
        sb.stderr.contains(STALE_STOP_TITLE),
        "t14 stale stop stderr={}",
        sb.stderr
    );
    assert!(
        sb.stderr.contains("上次 tokens=10000") && sb.stderr.contains("约 10% 是过期值"),
        "t14 stale stop body={}",
        sb.stderr
    );
    assert!(
        home.monitor_log()
            .contains(&format!("stop-block-stale {sid2} age=")),
        "t14 stale stop log={}",
        home.monitor_log()
    );
    let stb = home.state();
    assert_eq!(
        stb.sessions.get(sid2).unwrap().alerts.get("measure_blocks"),
        Some(&json!(1)),
        "t14 measure_blocks"
    );
    let sb2 = home.run_hook("stop", &json!({"session_id": sid2}));
    assert_eq!(
        sb2.status, 0,
        "t14 stale stop throttled exit={}",
        sb2.status
    );
}

#[test]
fn t15_idle_stale_session_is_not_disturbed() {
    let fx = selftest_fixture("stale15");
    let home = &fx.home;
    let sid = "session_stale_idle";
    let base = now_ms();
    mk_stale_session(home, sid, &fx.project, 10000, base - 900000, "test/model");

    let cfg = lh_core::load_config(&home.paths()).expect("config");
    let m = lh_core::measure_session(&home.paths(), sid, &cfg, None, now_ms()).expect("measure");
    assert!(
        !m.fresh && m.stale,
        "t15 fresh={} stale={}",
        m.fresh,
        m.stale
    );
    assert!(!m.session_busy, "t15 session_busy unexpectedly true");

    let p = home.run_hook("user-prompt-submit", &json!({"session_id": sid}));
    assert_eq!(p.status, 0);
    assert!(!p.stdout.contains(STALE_TITLE), "t15 stdout={}", p.stdout);
    assert!(
        !home.monitor_log().contains("stale-measure-reminder"),
        "t15 log={}",
        home.monitor_log()
    );
    let s = home.run_hook("stop", &json!({"session_id": sid}));
    assert_eq!(
        s.status, 0,
        "t15 stop exit={} stderr={}",
        s.status, s.stderr
    );
    let st = home.state();
    let alerts = st.sessions.get(sid).unwrap().alerts.clone();
    assert_eq!(
        alerts.get("measure_invalid_count"),
        Some(&json!(0)),
        "t15 invalid_count"
    );
    assert_eq!(
        alerts.get("measure_blocks"),
        Some(&json!(0)),
        "t15 measure_blocks"
    );
}

#[test]
fn t14_exact_stale_log_lines_with_injected_clock() {
    let home = basic_home("stalelib");
    let project = project_dir(&home);
    let paths = home.paths();
    let now = now_ms();

    let sid = "session_stale_exact";
    let wire = mk_stale_session(&home, sid, &project, 10000, now - 660000, "test/model");
    append_turn_ended(&wire, now);
    let outcome = lh_hook::run_hook(
        "user-prompt-submit",
        &json!({"session_id": sid}),
        &paths,
        now,
    );
    assert_eq!(outcome.exit_code, 0);
    assert!(
        outcome
            .stdout
            .contains("这个窗口的测量已经 660s 没有更新（上次测量 "),
        "stdout={}",
        outcome.stdout
    );
    assert!(
        outcome
            .stdout
            .contains("tokens=10000，约 10%（过期值，不可当健康））。"),
        "stdout={}",
        outcome.stdout
    );
    let messages = log_messages(&home);
    let expected =
        format!("stale-measure-reminder {sid} age=660s source=measured tokens=10000 count=1");
    assert!(messages.iter().any(|m| m == &expected), "log={messages:?}");

    let sid2 = "session_stale_exact_block";
    let wire2 = mk_stale_session(&home, sid2, &project, 10000, now - 1260000, "test/model");
    append_turn_ended(&wire2, now);
    let outcome2 = lh_hook::run_hook("stop", &json!({"session_id": sid2}), &paths, now);
    assert_eq!(outcome2.exit_code, 2);
    assert!(
        outcome2
            .stderr
            .starts_with("【上下文测量持续失效，不能直接结束】\n这个窗口的测量已经 1260s 没有更新（上次 tokens=10000，约 10% 是过期值），而会话仍在推进。继续跑等于在没有仪表的情况下加长窗口。\n按顺序执行：\n"),
        "stderr={}",
        outcome2.stderr
    );
    let messages2 = log_messages(&home);
    let expected2 = format!("stop-block-stale {sid2} age=1260s count=1");
    assert!(
        messages2.iter().any(|m| m == &expected2),
        "log={messages2:?}"
    );
}
