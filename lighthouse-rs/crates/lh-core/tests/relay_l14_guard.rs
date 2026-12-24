//! F2 C-9 zero-residue matrix guard and fallback `resume_decision` consistency guard.

use lh_core::continuation::{evaluate_continuation, resume_decision};
use lh_core::relay::{
    ContinuationSwitchCtx, RelayPackageInput, build_relay_package,
    build_relay_package_with_continuation,
};
use serde_json::{Value, json};

fn make_input<'a>(
    wl: Option<&'a str>,
    hi: Option<&'a str>,
    prompt: &'a str,
    caps: &'a Value,
    dirs: &'a Value,
) -> RelayPackageInput<'a> {
    RelayPackageInput {
        cwd: "/tmp/lh-f2-relay-guard",
        handoff_prompt: prompt,
        session_id: "session_relay_guard",
        capabilities: Some(caps),
        user_directives: Some(dirs),
        archive: None,
        work_line: wl,
        handoff_intent: hi,
        changed_scope: Some("源码改动"),
        next_action: Some("继续执行"),
        do_not: None,
        goal: None,
        handoff_id: None,
        now_ms: 1_780_000_000_000,
    }
}

fn directive_fixture(kind: &str) -> Option<Value> {
    if kind == "none" {
        return None;
    }
    let scope = if kind == "other_scope" {
        json!(["research"])
    } else {
        json!([
            "production",
            "toolchain",
            "maintenance",
            "research",
            "mixed"
        ])
    };
    Some(json!({
        "status": if kind == "revoked" { "revoked" } else { "active" },
        "directive_id": format!("dir-{kind}"),
        "source_quote": "既然你都找全了问题，那我就授权你全部解决",
        "goal_id": "goal_test",
        "scope": scope,
        "stop_conditions": ["goal_complete", "quota_exhausted"],
        "mode": "until_done",
        "issued_at": 1_779_999_000_000i64,
        "source_session_id": "session_relay_guard"
    }))
}

#[test]
fn l14_enabled_relay_never_contains_c9_absolute_lines_matrix() {
    let wls = [
        "production",
        "toolchain",
        "maintenance",
        "research",
        "mixed",
        "unknown",
    ];
    let his: [Option<&str>; 5] = [
        Some("continue"),
        Some("await_user"),
        Some("await_decision"),
        Some("closed"),
        None,
    ];
    let kinds = ["none", "active", "revoked", "other_scope"];
    let prompt = "继续工具链收口";
    let caps = json!("- Skill: test-skill");
    let dirs = json!("- 继续按目标推进");

    let mut total = 0usize;
    let mut true_cnt = 0usize;
    let mut false_cnt = 0usize;
    for wl in wls {
        for hi in his {
            for um_flag in [false, true] {
                for kind in kinds {
                    let goal_cont = directive_fixture(kind);
                    let input = make_input(Some(wl), hi, prompt, &caps, &dirs);
                    let ctx = ContinuationSwitchCtx {
                        cont_enabled: true,
                        goal_cont: goal_cont.as_ref(),
                        goal_exists: true,
                        goal_key: "goal_test",
                        goal_status: Some("active"),
                        um_flag,
                        um_quote: if um_flag {
                            Some("本轮明确继续")
                        } else {
                            None
                        },
                    };
                    let (pkg, resume) = build_relay_package_with_continuation(&input, ctx);
                    let b = &pkg.block;
                    assert!(
                        b.contains("resume_decision"),
                        "missing resume_decision in block"
                    );
                    for bad in [
                        "工作线不是 production，或接管意图",
                        "- 工作线不是 `production`",
                        "禁止执行项目生产",
                        "禁止让新窗口顺推项目生产",
                        "只有「工作线＝production 且 接管意图＝continue」才允许按下一节",
                        "不得自行开工项目生产",
                        "**不得**开工项目生产",
                    ] {
                        assert!(!b.contains(bad), "C-9 residue {bad:?} in block: {b}");
                    }
                    let proceed = resume["proceed"].as_bool().expect("proceed bool");
                    if proceed {
                        assert!(
                            b.contains("直接开工，不询问用户")
                                || b.contains("不询问「还有没有其他需求」"),
                            "proceed=true block must state direct start: {b}"
                        );
                        assert!(
                            !pkg.must_await_user,
                            "proceed=true implies !must_await_user"
                        );
                        true_cnt += 1;
                    } else {
                        assert!(pkg.must_await_user, "proceed=false implies must_await_user");
                        assert!(
                            b.contains("先验签"),
                            "proceed=false block must say 先验签: {b}"
                        );
                        false_cnt += 1;
                    }
                    total += 1;
                }
            }
        }
    }
    assert_eq!(total, 240);
    assert!(
        true_cnt > 0 && false_cnt > 0,
        "both branches exercised: {true_cnt}/{false_cnt}"
    );
    assert_eq!(true_cnt + false_cnt, total);
}

#[test]
fn disabled_continuation_fallback_matches_resume_decision_proceed() {
    let wls = [
        Some("production"),
        Some("toolchain"),
        Some("maintenance"),
        None,
    ];
    let his = [Some("continue"), Some("await_user"), None];
    let prompt = "交接正文";
    let caps = json!("- Skill: cap");
    let dirs = json!("- dir");
    let mut checked = 0usize;
    for wl in wls {
        for hi in his {
            for um_flag in [false, true] {
                let goal_cont = directive_fixture("active");
                let input = make_input(wl, hi, prompt, &caps, &dirs);
                let ctx = ContinuationSwitchCtx {
                    cont_enabled: false,
                    goal_cont: goal_cont.as_ref(),
                    goal_exists: true,
                    goal_key: "goal_test",
                    goal_status: Some("active"),
                    um_flag,
                    um_quote: None,
                };
                let (pkg, resume) = build_relay_package_with_continuation(&input, ctx);
                let wl_norm = wl.unwrap_or("unknown");
                let hi_norm = hi.unwrap_or("unknown");
                let eval = evaluate_continuation(
                    goal_cont.as_ref(),
                    true,
                    "goal_test",
                    Some("active"),
                    Some(wl_norm),
                );
                let direct = resume_decision(false, &eval, wl_norm, hi_norm, um_flag, None);
                assert_eq!(
                    resume, direct,
                    "fallback resume must equal resume_decision(false, ...)"
                );
                let expected_proceed = wl == Some("production") && hi == Some("continue");
                assert_eq!(resume["proceed"], json!(expected_proceed));
                assert_eq!(pkg.must_await_user, !expected_proceed);

                let plain_pkg = build_relay_package(&input);
                assert_eq!(plain_pkg.must_await_user, !expected_proceed);
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 24);
}
