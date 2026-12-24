mod support;

use serde_json::json;
use support::*;

const STEP_SESSION: &str = "session_step";
const STOP_STEP_SESSION: &str = "session_stop_step";

#[test]
fn t_120_to_128_tiered_soft_reminders() {
    let fx = selftest_fixture("bands1");
    let home = &fx.home;
    let step_wire = mk_session(home, STEP_SESSION, &fx.project, Some(50000));

    let step1 = home.run_hook("user-prompt-submit", &json!({"session_id": STEP_SESSION}));
    assert!(
        step1.stdout.contains("【必须换窗，不要继续当前任务】")
            && step1.stdout.contains("1. 保存正在修改的文件")
            && step1.stdout.contains("5. 看到 ok:true"),
        "120 stdout={}",
        step1.stdout
    );
    assert!(
        step1.stdout.contains("get_relay_context")
            && step1.stdout.contains("request_window_switch")
            && step1.stdout.contains("defer_handoff"),
        "121 stdout={}",
        step1.stdout
    );
    assert!(
        !step1.stdout.contains("暴怒") && !step1.stdout.contains("指责"),
        "122 stdout={}",
        step1.stdout
    );
    let step2 = home.run_hook("user-prompt-submit", &json!({"session_id": STEP_SESSION}));
    assert!(
        !step2.stdout.contains("【必须换窗"),
        "123 stdout={}",
        step2.stdout
    );
    append_pct(&step_wire, 54);
    let step3 = home.run_hook("user-prompt-submit", &json!({"session_id": STEP_SESSION}));
    assert!(
        !step3.stdout.contains("【必须换窗"),
        "124 stdout={}",
        step3.stdout
    );
    append_pct(&step_wire, 55);
    let step4 = home.run_hook("user-prompt-submit", &json!({"session_id": STEP_SESSION}));
    assert!(
        step4.stdout.contains("【必须换窗，不要继续当前任务】"),
        "125 stdout={}",
        step4.stdout
    );
    let step5 = home.run_hook("user-prompt-submit", &json!({"session_id": STEP_SESSION}));
    assert!(
        !step5.stdout.contains("【必须换窗"),
        "126 stdout={}",
        step5.stdout
    );
    append_pct(&step_wire, 60);
    let step6 = home.run_hook("user-prompt-submit", &json!({"session_id": STEP_SESSION}));
    let st = home.state();
    let alerts = st
        .sessions
        .get(STEP_SESSION)
        .map(|s| s.alerts.clone())
        .expect("session");
    assert!(
        step6.stdout.contains("【必须换窗")
            && alerts.get("soft_band") == Some(&json!(2))
            && alerts.get("soft_count") == Some(&json!(3))
            && alerts.get("last_soft_pct") == Some(&json!(60)),
        "127 stdout={} alerts={:?}",
        step6.stdout,
        alerts.fields
    );
    home.update_state(|s| {
        s.sessions
            .get_mut(STEP_SESSION)
            .unwrap()
            .set_extra("skip_until", now_ms() + 600000);
    });
    let step_deferred = home.run_hook("user-prompt-submit", &json!({"session_id": STEP_SESSION}));
    assert!(
        !step_deferred.stdout.contains("【必须换窗"),
        "128 stdout={}",
        step_deferred.stdout
    );
}

#[test]
fn t_129_to_132_once_first_tier_then_escalation_and_throttle() {
    let fx = selftest_fixture("bands2");
    let home = &fx.home;
    let wire = mk_session(home, STOP_STEP_SESSION, &fx.project, Some(50000));
    let _ = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": STOP_STEP_SESSION}),
    );
    let stop_initial = home.run_hook("stop", &json!({"session_id": STOP_STEP_SESSION}));
    let stop_same = home.run_hook("stop", &json!({"session_id": STOP_STEP_SESSION}));
    assert!(
        stop_initial.status == 2 && stop_same.status == 0,
        "129 first={} second={}",
        stop_initial.status,
        stop_same.status
    );
    append_pct(&wire, 55);
    let _ = home.run_hook(
        "user-prompt-submit",
        &json!({"session_id": STOP_STEP_SESSION}),
    );
    let stop_escalated = home.run_hook("stop", &json!({"session_id": STOP_STEP_SESSION}));
    let stop_throttled = home.run_hook("stop", &json!({"session_id": STOP_STEP_SESSION}));
    assert_eq!(
        stop_escalated.status, 2,
        "130 exit={}",
        stop_escalated.status
    );
    assert_eq!(
        stop_throttled.status, 0,
        "131 exit={}",
        stop_throttled.status
    );
    home.update_state(|s| {
        s.sessions
            .get_mut(STOP_STEP_SESSION)
            .unwrap()
            .alerts
            .set("last_stop_block_at", now_ms() - 30000);
    });
    let stop_again = home.run_hook("stop", &json!({"session_id": STOP_STEP_SESSION}));
    assert!(
        stop_again.status == 2 && stop_again.stderr.contains("【必须换窗，不能直接结束】"),
        "132 exit={} stderr={}",
        stop_again.status,
        stop_again.stderr
    );
}
