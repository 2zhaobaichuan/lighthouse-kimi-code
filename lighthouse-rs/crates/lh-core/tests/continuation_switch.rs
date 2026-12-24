mod l06_support;
mod l07_support;
mod l14_support;

use std::collections::BTreeMap;
use std::path::Path;

use l07_support::FakeRunner;
use l14_support::L14Fixture;
use lh_core::relay::{RelayPackageInput, build_relay_package, read_relay_context};
use lh_core::state::Goal;
use lh_core::tools::dispatch_tool;
use lh_core::{UpdateOptions, load_state, update_state};
use serde_json::{Value, json};

fn norm_no_time(block: &str) -> String {
    block
        .split('\n')
        .filter(|l| !l.starts_with("生成时间："))
        .collect::<Vec<_>>()
        .join("\n")
}

fn tree_files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, cur: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        if let Ok(rd) = std::fs::read_dir(cur) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else if p.is_file() {
                    let rel = p
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.insert(rel, std::fs::read(&p).unwrap());
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn l14_cfg_02_rollback_switch_and_get_and_dispatch() {
    let fx = L14Fixture::new("cfg02");
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("开关关闭后不得读取的持续指令");
        fx.grant_args("开关关闭后不得读取的持续指令")
    });
    assert_eq!(g["ok"], json!(true));
    assert_eq!(fx.cont_in_state().unwrap()["status"], json!("active"));

    fx.set_config(&json!({
        "launch": "none", "governance_enabled": true, "trace_enabled": true,
        "continuation_enabled": false
    }));
    let state_bytes = fx.state_json_bytes();
    let cont_before = fx.cont_in_state().unwrap();

    // Tool dispatch off -> Err exact unknown tool text; direct tool call also Err; no state/audit write.
    let tool_name = Value::String("record_continuation_directive".into());
    let e1 =
        dispatch_tool(&fx.paths(), Some(&tool_name), &fx.grant_args("关闭时不写")).unwrap_err();
    assert_eq!(e1.message(), "未知工具：record_continuation_directive");
    let e2 = lh_core::continuation::tool_record_continuation_directive(
        &fx.paths(),
        &fx.grant_args("关闭时不写直接调用"),
    )
    .unwrap_err();
    assert_eq!(e2.message(), "未知工具：record_continuation_directive");
    assert_eq!(fx.state_json_bytes(), state_bytes);
    let audits_seeded = fx.audit_files().len();
    assert_eq!(audits_seeded, 1, "1 audit from pre-seed grant only");
    assert_eq!(fx.audit_files().len(), audits_seeded);

    // Three get_* continuation blocks null.
    assert_eq!(fx.get_relay_ctx()["continuation"], Value::Null);
    assert_eq!(fx.get_status(&json!({}))["continuation"], Value::Null);
    assert_eq!(fx.get_gov_state()["continuation"], Value::Null);

    // Switch dry-run for toolchain: verbatim 2.8.0 block (modulo timestamp line), old must_await_user, 2.8.0 resume_decision.
    let sargs_tc = fx.switch_args("toolchain", "await_user", true);
    let dry_tc = fx.switch(&sargs_tc);
    let expected_resume = json!({
        "proceed": false, "basis": "default_ask",
        "directive_id": Value::Null, "source_quote": Value::Null, "user_quote": Value::Null
    });
    assert_eq!(dry_tc["resume_decision"], expected_resume);
    assert_eq!(dry_tc["relay_package"]["resume_decision"], expected_resume);
    assert_eq!(dry_tc["relay_package"]["must_await_user"], json!(true));
    let preview_tc = dry_tc["handoff_preview"].as_str().unwrap();
    assert!(preview_tc.contains("不得自行开工项目生产"));
    assert!(!preview_tc.contains("resume_decision："));

    let archive_ctx = read_relay_context(&fx.fx.project, Some(&fx.archive_str));
    let goal_for_pkg: Goal = serde_json::from_value(json!({
        "id": fx.gid, "project_root": fx.fx.project, "title": Value::Null,
        "objective": Value::Null, "archive_path": fx.archive_str
    }))
    .unwrap();
    let orig_block_pkg = build_relay_package(&RelayPackageInput {
        cwd: &fx.fx.project,
        handoff_prompt: sargs_tc["handoff_prompt"].as_str().unwrap(),
        session_id: &fx.sid,
        capabilities: Some(&sargs_tc["required_capabilities"]),
        user_directives: Some(&sargs_tc["user_directives"]),
        archive: Some(&archive_ctx),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        goal: Some(&goal_for_pkg),
        handoff_id: Some(dry_tc["handoff_id"].as_str().unwrap()),
        now_ms: now_ms_approx(),
        ..Default::default()
    });
    assert_eq!(
        norm_no_time(preview_tc),
        norm_no_time(&orig_block_pkg.block)
    );

    // Switch non-dry-run formal with cont off on production+continue and toolchain.
    let fx_prod_off = L14Fixture::new("cfg02-prod-off");
    let seed_cont = json!({
        "directive_id": "bbbbbbbbbbbbbbbb", "goal_id": fx_prod_off.gid, "status": "active", "mode": "until_done",
        "scope": ["production"], "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "预置活跃指令", "source_session_id": fx_prod_off.sid, "issued_at": 1
    });
    fx_prod_off.fx.home.update_state_json(|s| {
        s["goals"][&fx_prod_off.gid]["continuation"] = seed_cont.clone();
    });
    fx_prod_off.set_config(&json!({"launch": "none", "continuation_enabled": false}));
    let out_prod_off =
        fx_prod_off.switch(&fx_prod_off.switch_args("production", "continue", false));
    assert_eq!(out_prod_off["resume_decision"]["proceed"], json!(true));
    assert_eq!(
        out_prod_off["resume_decision"]["basis"],
        json!("handoff_intent_production_continue")
    );
    assert_eq!(out_prod_off["resume_decision"]["directive_id"], Value::Null);
    assert_eq!(out_prod_off["resume_decision"]["source_quote"], Value::Null);
    assert_eq!(out_prod_off["resume_decision"]["user_quote"], Value::Null);
    assert_eq!(
        out_prod_off["relay_package"]["must_await_user"],
        json!(false)
    );
    let consume_text = std::fs::read_to_string(fx_prod_off.consume_path()).unwrap();
    assert!(!consume_text.contains("resume_decision："));
    assert_eq!(
        fx_prod_off.fx.home.read_state_json()["goals"][&fx_prod_off.gid]["continuation"],
        seed_cont
    );

    // Stored continuation preserved while off; flipping back to true reactivates same directive.
    assert_eq!(fx.cont_in_state().unwrap(), cont_before);
    assert_eq!(
        fx.audit_files().len(),
        1,
        "no new audit written during rollback off"
    );
    fx.set_config(&json!({"launch": "none", "continuation_enabled": true}));
    let back_on = fx.switch(&fx.switch_args("toolchain", "await_user", true));
    assert_eq!(back_on["resume_decision"]["proceed"], json!(true));
    assert_eq!(back_on["resume_decision"]["basis"], json!("directive"));
    assert_eq!(
        back_on["resume_decision"]["directive_id"],
        cont_before["directive_id"]
    );
}

fn now_ms_approx() -> i64 {
    l06_support::now_ms()
}

#[test]
fn l14_res_02_switch_runtime_samples() {
    let fx = L14Fixture::new("res02-samples");
    let samples: [(&str, &str); 8] = [
        ("production", "continue"),
        ("production", "await_user"),
        ("production", "closed"),
        ("toolchain", "continue"),
        ("maintenance", "continue"),
        ("research", "continue"),
        ("mixed", "await_user"),
        ("maintenance", "await_decision"),
    ];
    for (wl, hi) in samples {
        let out = fx.switch(&fx.switch_args(wl, hi, true));
        let expected_proceed = wl == "production" && hi == "continue";
        assert_eq!(
            out["resume_decision"]["proceed"],
            json!(expected_proceed),
            "{wl}+{hi}"
        );
        assert_eq!(
            out["relay_package"]["must_await_user"],
            json!(!expected_proceed)
        );
        assert_eq!(
            out["resume_decision"],
            out["relay_package"]["resume_decision"]
        );
        if !expected_proceed {
            assert_eq!(out["resume_decision"]["basis"], json!("default_ask"));
            let block = out["handoff_preview"].as_str().unwrap();
            let rs = block.find("复工判定（硬规则").unwrap();
            let re = block.find("一、本项目所需能力").unwrap();
            let sec = &block[rs..re];
            let item0 = block
                .split('\n')
                .find(|l| l.starts_with("0. **复工判定（先做这一条）**："))
                .unwrap();
            for bad in ["不得开工", "不得自行开工项目生产", "禁止执行项目生产"]
            {
                assert!(
                    !sec.contains(bad) && !item0.contains(bad),
                    "must not contain {bad}"
                );
            }
            assert!(sec.contains("验签") && sec.contains("汇报") && sec.contains("询问用户"));
        }
        // Ensure 8 distinct previews reflect independent calls without collision errors.
        assert_eq!(out["dry_run"], json!(true));
    }
}

#[test]
fn l14_res_03_active_directive_scope_lines_and_first_message_tokens() {
    let fx = L14Fixture::new("res03");
    let quote = "一直推进直到本次额度耗尽或意外中断；中断后下一窗口直接继续";
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt(quote);
        fx.grant_args(quote)
    });
    assert_eq!(g["ok"], json!(true));
    let did = g["directive_id"].as_str().unwrap().to_string();

    // 4 non-production lines x {continue, await_user}: dry-run checks via real switch_with.
    for wl in ["toolchain", "maintenance", "research", "mixed"] {
        for hi in ["continue", "await_user"] {
            let out = fx.switch(&fx.switch_args(wl, hi, true));
            assert_eq!(out["resume_decision"]["proceed"], json!(true), "{wl}/{hi}");
            assert_eq!(out["resume_decision"]["basis"], json!("directive"));
            assert_eq!(out["resume_decision"]["directive_id"], json!(did));
            assert_eq!(out["resume_decision"]["source_quote"], json!(quote));
            assert_eq!(out["resume_decision"]["user_quote"], Value::Null);
            assert_eq!(
                out["relay_package"]["resume_decision"],
                out["resume_decision"]
            );
            assert_eq!(out["relay_package"]["must_await_user"], json!(false));
            let preview = out["handoff_preview"].as_str().unwrap();
            for token in [
                "proceed=true",
                "basis=directive",
                did.as_str(),
                quote,
                "按「五、上一窗口交接」的下一步直接开工，不询问用户",
            ] {
                assert!(preview.contains(token), "preview missing {token}");
            }
            assert!(!preview.contains("不得自行开工项目生产"));
        }
    }

    // Formal non-dry-run path: consume file content IS final_prompt written to temp project.
    for (wl, hi) in [("toolchain", "await_user"), ("maintenance", "continue")] {
        let fxf = L14Fixture::new(&format!("res03-formal-{wl}-{hi}"));
        let gf = fxf.grant_tool(&{
            fxf.seed_quote_as_user_prompt(quote);
            fxf.grant_args(quote)
        });
        assert_eq!(gf["ok"], json!(true));
        let did_f = gf["directive_id"].as_str().unwrap().to_string();
        let args = fxf.switch_args(wl, hi, false);
        let out = fxf.switch(&args);
        assert_eq!(out["ok"], json!(true), "{out}");
        assert_eq!(out["dry_run"], json!(false));
        assert_eq!(out["resume_decision"]["basis"], json!("directive"));
        assert_eq!(
            out["relay_package"]["resume_decision"],
            out["resume_decision"]
        );

        let consume_file = fxf.consume_path();
        assert!(consume_file.is_file(), "consume file written");
        let file_text = std::fs::read_to_string(&consume_file).unwrap();
        assert!(
            out["handoff_file"]
                .as_str()
                .unwrap()
                .ends_with("【灯塔协议】交接提示词.md")
        );
        for token in [
            "proceed=true",
            "basis=directive",
            did_f.as_str(),
            quote,
            "按「五、上一窗口交接」的下一步直接开工，不询问用户",
            "0. **复工判定（先做这一条）**：本包 resume_decision 为 proceed=true",
        ] {
            assert!(file_text.contains(token), "consume file missing {token}");
        }
        assert!(!file_text.contains("不得自行开工项目生产"));
        assert_eq!(out["relay_package"]["goal_id"], json!(fxf.gid));
    }
}

#[test]
fn l14_res_04_non_effective_matrix() {
    // 1. scope excludes current work_line.
    let fx1 = L14Fixture::new("res04-1");
    let mut a1 = {
        fx1.seed_quote_as_user_prompt("仅 production 工作线授权的原话");
        fx1.grant_args("仅 production 工作线授权的原话")
    };
    a1["scope"] = json!(["production"]);
    fx1.grant_tool(&a1);
    let s1 = fx1.switch(&fx1.switch_args("toolchain", "continue", true));
    assert_eq!(s1["resume_decision"]["proceed"], json!(false));
    assert_eq!(s1["resume_decision"]["basis"], json!("default_ask"));
    assert_eq!(s1["relay_package"]["must_await_user"], json!(true));
    assert_eq!(
        fx1.get_status(&json!({}))["continuation"]["effective_reason"],
        json!("work_line_not_in_scope")
    );
    assert_eq!(
        fx1.get_status(&json!({}))["continuation"]["effective"],
        json!(false)
    );

    // 2. work_line undeclared/unknown even though scope contains multiple valid lines.
    let s2 = fx1.switch(&fx1.switch_args("unknown", "continue", true));
    assert_eq!(s2["resume_decision"]["proceed"], json!(false));
    assert_eq!(s2["resume_decision"]["basis"], json!("default_ask"));
    // Also pure evaluator check with work_line=None.
    let stored1 = fx1.cont_in_state().unwrap();
    let ev_none = lh_core::continuation::evaluate_continuation(
        Some(&stored1),
        true,
        &fx1.gid,
        Some("active"),
        None,
    );
    assert!(!ev_none.effective);
    assert_eq!(ev_none.reason, "work_line_not_in_scope");

    // 3. continuation.goal_id differs from map key.
    let fx3 = L14Fixture::new("res04-3");
    fx3.grant_tool(&{
        fx3.seed_quote_as_user_prompt("目标键不匹配测试原话");
        fx3.grant_args("目标键不匹配测试原话")
    });
    fx3.fx.home.update_state_json(|s| {
        s["goals"][&fx3.gid]["continuation"]["goal_id"] = json!("goal_wrong_key");
    });
    let s3 = fx3.switch(&fx3.switch_args("toolchain", "continue", true));
    assert_eq!(s3["resume_decision"]["proceed"], json!(false));
    assert_eq!(s3["resume_decision"]["basis"], json!("default_ask"));
    assert_eq!(
        fx3.get_relay_ctx()["continuation"]["effective_reason"],
        json!("goal_id_mismatch")
    );
    assert_eq!(
        fx3.get_relay_ctx()["continuation"]["effective"],
        json!(false)
    );

    // 4. goal status closed / archived (directly mutate state.json goal status).
    for gs in ["closed", "archived"] {
        let fxg = L14Fixture::new(&format!("res04-{gs}"));
        fxg.grant_tool(&{
            fxg.seed_quote_as_user_prompt("目标关闭后不生效测试原话");
            fxg.grant_args("目标关闭后不生效测试原话")
        });
        fxg.fx.home.update_state_json(|s| {
            s["goals"][&fxg.gid]["status"] = json!(gs);
        });
        let out = fxg.switch(&fxg.switch_args("toolchain", "continue", true));
        assert_eq!(out["resume_decision"]["proceed"], json!(false), "goal {gs}");
        assert_eq!(out["resume_decision"]["basis"], json!("default_ask"));
        let cb = fxg.get_status(&json!({}))["continuation"].clone();
        assert_eq!(cb["effective"], json!(false));
        assert_eq!(cb["effective_reason"], json!("goal_closed"));

        // Also priority: closed beats revoked.
        fxg.fx.home.update_state_json(|s| {
            s["goals"][&fxg.gid]["continuation"]["status"] = json!("revoked");
        });
        assert_eq!(
            fxg.get_status(&json!({}))["continuation"]["effective_reason"],
            json!("goal_closed")
        );
    }

    // 5. status revoked.
    let fx5 = L14Fixture::new("res04-5");
    fx5.grant_tool(&{
        fx5.seed_quote_as_user_prompt("撤销后不再生效原话");
        fx5.grant_args("撤销后不再生效原话")
    });
    let mut r5 = {
        fx5.seed_quote_as_user_prompt("撤销操作原话");
        fx5.grant_args("撤销操作原话")
    };
    r5["action"] = json!("revoke");
    fx5.grant_tool(&r5);
    let s5 = fx5.switch(&fx5.switch_args("toolchain", "continue", true));
    assert_eq!(s5["resume_decision"]["proceed"], json!(false));
    assert_eq!(s5["resume_decision"]["basis"], json!("default_ask"));
    assert_eq!(
        fx5.get_relay_ctx()["continuation"]["effective_reason"],
        json!("status_revoked")
    );
}

#[test]
fn l14_um_01_user_message_authorization_paths() {
    // Without directive.
    let fx = L14Fixture::new("um01");
    let uq = "用户本轮原话：这一棒继续往下做，别停下来";
    let mut sargs = fx.switch_args("toolchain", "await_user", true);
    sargs["user_message_authorizes_continue"] = json!(true);
    sargs["user_continue_quote"] = json!(uq);
    let out = fx.switch(&sargs);
    assert_eq!(
        out["resume_decision"],
        json!({
            "proceed": true, "basis": "user_message",
            "directive_id": Value::Null, "source_quote": Value::Null, "user_quote": uq
        })
    );
    let preview = out["handoff_preview"].as_str().unwrap();
    assert!(preview.contains("按「五、上一窗口交接」的下一步直接开工，不询问用户"));
    assert!(preview.contains(uq));
    assert!(preview.contains("basis=user_message"));

    // With active matching directive simultaneously -> still user_message.
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("已存在的持续指令原话");
        fx.grant_args("已存在的持续指令原话")
    });
    assert_eq!(g["ok"], json!(true));
    let out_both = fx.switch(&sargs);
    assert_eq!(out_both["resume_decision"]["basis"], json!("user_message"));
    assert_eq!(out_both["resume_decision"]["user_quote"], json!(uq));
    assert_eq!(out_both["resume_decision"]["directive_id"], Value::Null);
    assert_eq!(out_both["resume_decision"]["source_quote"], Value::Null);

    // flag omitted or false with quote present -> pure function never triggers user_message.
    let pure_eval = lh_core::continuation::evaluate_continuation(
        None,
        true,
        "g",
        Some("active"),
        Some("research"),
    );
    for flag in [false, true] {
        // Even when true it goes to user_message (caller validated quote); false with quote only -> default_ask.
        let pure = lh_core::continuation::resume_decision(
            true,
            &pure_eval,
            "research",
            "await_user",
            flag,
            Some(uq),
        );
        if flag {
            assert_eq!(pure["basis"], json!("user_message"));
        } else {
            assert_eq!(pure["basis"], json!("default_ask"));
            assert_eq!(pure["proceed"], json!(false));
            assert_eq!(pure["user_quote"], Value::Null);
        }
    }

    // Real switch check without active directive and flag omitted / false:
    let fx_clean = L14Fixture::new("um01-clean");
    let mut c1 = fx_clean.switch_args("toolchain", "continue", true);
    c1["user_continue_quote"] = json!(uq);
    assert_eq!(
        fx_clean.switch(&c1)["resume_decision"]["basis"],
        json!("default_ask")
    );
    c1["user_message_authorizes_continue"] = json!(false);
    assert_eq!(
        fx_clean.switch(&c1)["resume_decision"]["basis"],
        json!("default_ask")
    );
}

#[test]
fn l14_um_02_invalid_user_message_params_rejected_before_package() {
    let fx = L14Fixture::new("um02");
    let cases = [
        json!({"user_message_authorizes_continue": true}),
        json!({"user_message_authorizes_continue": true, "user_continue_quote": Value::Null}),
        json!({"user_message_authorizes_continue": true, "user_continue_quote": ""}),
        json!({"user_message_authorizes_continue": true, "user_continue_quote": "   \n "}),
        json!({"user_message_authorizes_continue": true, "user_continue_quote": "字".repeat(501)}),
        json!({"user_message_authorizes_continue": true, "user_continue_quote": 123}),
        json!({"user_message_authorizes_continue": "true", "user_continue_quote": "有效引用"}),
        json!({"user_message_authorizes_continue": 1, "user_continue_quote": "有效引用"}),
        json!({"user_message_authorizes_continue": false, "user_continue_quote": "a".repeat(501)}),
        json!({"user_message_authorizes_continue": true, "user_continue_quote": Value::Null}),
    ];
    let runner = FakeRunner::new(vec![]);
    for extra in cases {
        let mut sargs = fx.switch_args("toolchain", "continue", false);
        for (k, v) in extra.as_object().unwrap() {
            sargs[k] = v.clone();
        }
        l06_support::record_switch_call(&fx.fx.home, &fx.sid, &sargs);
        let before_tree = tree_files(&fx.project_root());
        let before_state = fx.state_json_bytes();
        let before_handoffs = load_state(&fx.paths()).unwrap().handoffs.len();
        assert!(!fx.consume_path().exists());
        let res = lh_core::tools::tool_request_window_switch_with(
            &fx.paths(),
            &sargs,
            &lh_core::tools::SwitchRuntime {
                platform: lh_core::process::Platform::current(),
                runner: &runner,
                clip_command: "clip.exe",
                clipboard_disabled: true,
            },
        );
        assert!(res.is_err(), "expected structural error for {extra}");
        assert!(!fx.consume_path().exists(), "no consume file generated");
        assert_eq!(
            tree_files(&fx.project_root()),
            before_tree,
            "project tree unchanged"
        );
        assert_eq!(
            fx.state_json_bytes(),
            before_state,
            "state.json bytes unchanged"
        );
        assert_eq!(
            load_state(&fx.paths()).unwrap().handoffs.len(),
            before_handoffs
        );
        assert!(runner.calls().is_empty());
    }
    // Also dry_run=true rejects identically without writing dry_run record to state.
    let mut dry_bad = fx.switch_args("toolchain", "continue", true);
    dry_bad["user_message_authorizes_continue"] = json!(true);
    let r = fx.switch_with_runtime(&dry_bad, &runner);
    assert!(r.is_err());
    assert!(
        load_state(&fx.paths()).unwrap().sessions[&fx.sid]
            .get_extra("dry_run")
            .is_none()
    );
}

#[test]
fn l14_rev_01_lifecycle_and_uncached_reread() {
    let fx = L14Fixture::new("rev01");
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("完整生命周期 grant 原话");
        fx.grant_args("完整生命周期 grant 原话")
    });
    assert_eq!(g["ok"], json!(true));

    let s1 = fx.switch(&fx.switch_args("toolchain", "await_user", true));
    assert_eq!(s1["resume_decision"]["proceed"], json!(true));
    assert_eq!(s1["resume_decision"]["basis"], json!("directive"));

    let mut rev = {
        fx.seed_quote_as_user_prompt("用户新指令：先问我再继续（生命周期撤销）");
        fx.grant_args("用户新指令：先问我再继续（生命周期撤销）")
    };
    rev["action"] = json!("revoke");
    assert_eq!(fx.grant_tool(&rev)["status"], json!("revoked"));

    let s2 = fx.switch(&fx.switch_args("toolchain", "await_user", true));
    assert_eq!(s2["resume_decision"]["proceed"], json!(false));
    assert_eq!(s2["resume_decision"]["basis"], json!("default_ask"));
    assert_eq!(fx.cont_in_state().unwrap()["status"], json!("revoked"));

    // Uncached reread: external update_state mutates status back to active -> immediate switch sees directive;
    // external update_state sets revoked again -> immediate next switch (same process) sees revoked.
    let fx2 = L14Fixture::new("rev01-nocache");
    fx2.grant_tool(&{
        fx2.seed_quote_as_user_prompt("外部落盘变更需实时生效的原话");
        fx2.grant_args("外部落盘变更需实时生效的原话")
    });
    let before_ext = fx2.switch(&fx2.switch_args("toolchain", "await_user", true));
    assert_eq!(before_ext["resume_decision"]["proceed"], json!(true));

    update_state(
        &fx2.paths(),
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| {
            if let Some(g) = s.goals.get_mut(&fx2.gid) {
                g.fields.get_mut("continuation").unwrap()["status"] = json!("revoked");
            }
        },
    )
    .unwrap();
    let after_ext = fx2.switch(&fx2.switch_args("toolchain", "await_user", true));
    assert_eq!(after_ext["resume_decision"]["proceed"], json!(false));
    assert_eq!(after_ext["resume_decision"]["basis"], json!("default_ask"));

    // Also compare formal non-dry-run resume_decision with dry-run result consistency.
    let fx3 = L14Fixture::new("rev01-formal-vs-dry");
    fx3.grant_tool(&{
        fx3.seed_quote_as_user_prompt("正式与 dry-run 一致性原话");
        fx3.grant_args("正式与 dry-run 一致性原话")
    });
    let dry = fx3.switch(&fx3.switch_args("toolchain", "await_user", true));
    let fx3b = L14Fixture::new("rev01-formal-vs-dry-b");
    let mut args3b = {
        fx3b.seed_quote_as_user_prompt("正式与 dry-run 一致性原话");
        fx3b.grant_args("正式与 dry-run 一致性原话")
    };
    args3b["scope"] = fx3.cont_in_state().unwrap()["scope"].clone();
    // Same source_quote & scope so both have active directive (directive_id differs by issued_at, compare basis/proceed/status).
    fx3b.grant_tool(&args3b);
    let formal = fx3b.switch(&fx3b.switch_args("toolchain", "await_user", false));
    assert_eq!(
        formal["resume_decision"]["proceed"],
        dry["resume_decision"]["proceed"]
    );
    assert_eq!(
        formal["resume_decision"]["basis"],
        dry["resume_decision"]["basis"]
    );
}

fn block_from_consume(consume_text: &str) -> &str {
    let start = consume_text
        .find("【灯塔接力包 · 自动附加")
        .expect("consume file contains relay package header");
    consume_text[start..].trim_end_matches('\n')
}

#[test]
fn l14_precheck_fix_quote_containing_forbidden_phrases_never_panics() {
    let quotes = [
        "别再说什么不得开工，一直推进到完成",
        "不得自行开工项目生产 这几个字只是用户原话引用，继续干",
        "禁止执行项目生产 这句话出现在原话里也要原样记录",
    ];
    for (i, quote) in quotes.iter().enumerate() {
        let fx = L14Fixture::new(&format!("precheck-f1-q{i}"));
        let g = fx.grant_tool(&{
            fx.seed_quote_as_user_prompt(quote);
            fx.grant_args(quote)
        });
        assert_eq!(
            g["ok"],
            json!(true),
            "grant must succeed for quote: {quote}"
        );

        let mut args = fx.switch_args("toolchain", "await_user", false);
        args["user_directives"] = json!("- 本轮临时指令：按交接下一步推进。");
        let out = fx.switch(&args);
        assert_eq!(
            out["ok"],
            json!(true),
            "switch must return Ok(ok:true) without panic"
        );
        assert_eq!(out["resume_decision"]["proceed"], json!(true));
        assert_eq!(out["resume_decision"]["basis"], json!("directive"));
        assert_eq!(out["resume_decision"]["source_quote"], json!(quote));
        assert_eq!(
            out["relay_package"]["resume_decision"],
            out["resume_decision"]
        );
        assert_eq!(
            fx.cont_in_state().unwrap()["source_quote"],
            json!(quote),
            "state continuation.source_quote verbatim"
        );

        let consume_text = std::fs::read_to_string(fx.consume_path()).unwrap();
        let preview = block_from_consume(&consume_text);
        assert!(
            preview.contains("3. 若以上各节标有"),
            "block holds full content"
        );
        let verdict_line = preview
            .split('\n')
            .find(|l| l.starts_with("- 本包判定＝"))
            .expect("verdict line");
        let basis_line = preview
            .split('\n')
            .find(|l| l.starts_with("- 续行依据（basis=directive）："))
            .expect("basis line");
        let boundary_line = preview
            .split('\n')
            .find(|l| l.starts_with("- 允许域与硬边界："))
            .expect("boundary line");
        let item0_line = preview
            .split('\n')
            .find(|l| l.starts_with("0. **复工判定（先做这一条）**："))
            .expect("item 0 line");
        assert!(
            verdict_line.contains("按「五、上一窗口交接」的下一步直接开工，不询问用户"),
            "proceed=true verdict template: {verdict_line}"
        );
        assert!(basis_line.contains(quote), "quote verbatim in basis line");
        for line in [verdict_line, boundary_line, item0_line] {
            assert!(
                !line.contains("不得自行开工项目生产"),
                "fixed template line must not carry forbidden phrase: {line}"
            );
        }
        assert!(
            consume_text.contains(quote),
            "consume file records quote verbatim"
        );
    }

    let fx_um = L14Fixture::new("precheck-f1-um");
    let um_quote = "用户原话：别再说什么不得开工，一直推进到完成";
    let mut um_args = fx_um.switch_args("toolchain", "await_user", false);
    um_args["user_message_authorizes_continue"] = json!(true);
    um_args["user_continue_quote"] = json!(um_quote);
    let um_out = fx_um.switch(&um_args);
    assert_eq!(
        um_out["ok"],
        json!(true),
        "UM switch must succeed without panic"
    );
    assert_eq!(um_out["resume_decision"]["proceed"], json!(true));
    assert_eq!(um_out["resume_decision"]["basis"], json!("user_message"));
    assert_eq!(um_out["resume_decision"]["user_quote"], json!(um_quote));
    assert_eq!(um_out["resume_decision"]["directive_id"], Value::Null);
    assert_eq!(um_out["resume_decision"]["source_quote"], Value::Null);
    let um_consume = std::fs::read_to_string(fx_um.consume_path()).unwrap();
    let um_block = block_from_consume(&um_consume);
    assert!(um_block.contains(um_quote), "user_quote verbatim in block");
}

#[test]
fn l14_precheck_fix_prompt_and_archive_quote_relay_anchors_byte_preserved() {
    let original_prompt = concat!(
        "## 当前进度\n",
        "上一窗口交接里粘贴了旧接力包片段（仅供对照，一字不改）：\n",
        "复工判定（硬规则，与下文冲突时以本节为准）：\n",
        "- 本包判定＝**不得自行开工项目生产**。\n",
        "一、本项目所需能力（插件 / Skill / MCP；灯塔插件本身强制加载，不列）\n",
        "0. **复工判定（先做这一条）**：用户粘贴的旧文本不应被改写\n",
        "【新窗口开工前必须在回复里逐项确认】\n",
        "## 下一步\n",
        "按原计划继续推进工具链改造。\n"
    );
    let user_dirs = "- 用户临时指令第一条\n0. **复工判定（先做这一条）**：用户长期指令里的行不应被改写\n- 用户临时指令结尾";

    let fx1 = L14Fixture::new("precheck-f2-proceed");
    let g = fx1.grant_tool(&{
        fx1.seed_quote_as_user_prompt("用户说：一直推进直到额度耗尽");
        fx1.grant_args("用户说：一直推进直到额度耗尽")
    });
    assert_eq!(g["ok"], json!(true));
    let archive_orig = std::fs::read_to_string(&fx1.archive).unwrap();
    let archive_mod = archive_orig.replace(
        "### 下一步\n",
        "### 下一步\n0. **复工判定（先做这一条）**：档案下一步里的旧行不应被改写\n复工判定（硬规则，与下文冲突时以本节为准）：\n",
    );
    std::fs::write(&fx1.archive, &archive_mod).unwrap();

    let mut args1 = fx1.switch_args("toolchain", "await_user", false);
    args1["handoff_prompt"] = json!(original_prompt);
    args1["user_directives"] = json!(user_dirs);
    let out1 = fx1.switch(&args1);
    assert_eq!(out1["ok"], json!(true), "proceed=true switch ok: {out1}");
    assert_eq!(out1["resume_decision"]["proceed"], json!(true));
    assert_eq!(out1["resume_decision"]["basis"], json!("directive"));
    let consume1 = std::fs::read_to_string(fx1.consume_path()).unwrap();
    let block1 = block_from_consume(&consume1);
    assert!(block1.contains("3. 若以上各节标有"), "block1 full length");
    assert!(
        block1.contains(original_prompt),
        "handoff_prompt byte-preserved in block1"
    );
    assert!(
        block1.contains(user_dirs),
        "user_directives preserved in block1"
    );
    assert!(
        consume1.contains(original_prompt),
        "consume file preserves original prompt byte-for-byte"
    );
    assert!(
        consume1.contains(user_dirs),
        "consume file preserves user_directives"
    );
    assert_eq!(
        block1
            .matches("本包判定＝**按「五、上一窗口交接」的下一步直接开工，不询问用户**")
            .count(),
        1,
        "plugin new resume verdict exactly once"
    );
    assert_eq!(
        block1
            .matches("0. **复工判定（先做这一条）**：本包 resume_decision 为 proceed=true")
            .count(),
        1
    );
    assert_eq!(
        block1
            .matches("0. **复工判定（先做这一条）**：用户粘贴的旧文本不应被改写")
            .count(),
        1
    );
    assert_eq!(
        block1
            .matches("0. **复工判定（先做这一条）**：用户长期指令里的行不应被改写")
            .count(),
        1
    );
    assert_eq!(
        block1
            .matches("0. **复工判定（先做这一条）**：档案下一步里的旧行不应被改写")
            .count(),
        1
    );

    let fx0 = L14Fixture::new("precheck-f2-ask");
    let archive0_orig = std::fs::read_to_string(&fx0.archive).unwrap();
    let archive0_mod = archive0_orig.replace(
        "### 下一步\n",
        "### 下一步\n0. **复工判定（先做这一条）**：档案下一步里的旧行不应被改写\n",
    );
    std::fs::write(&fx0.archive, &archive0_mod).unwrap();

    let mut args0 = fx0.switch_args("toolchain", "await_user", false);
    args0["handoff_prompt"] = json!(original_prompt);
    args0["user_directives"] = json!(user_dirs);
    let out0 = fx0.switch(&args0);
    assert_eq!(out0["ok"], json!(true), "proceed=false switch ok: {out0}");
    assert_eq!(out0["resume_decision"]["proceed"], json!(false));
    assert_eq!(out0["resume_decision"]["basis"], json!("default_ask"));
    let consume0 = std::fs::read_to_string(fx0.consume_path()).unwrap();
    let block0 = block_from_consume(&consume0);
    assert!(block0.contains("3. 若以上各节标有"), "block0 full length");
    assert!(
        block0.contains(original_prompt),
        "proceed=false handoff_prompt byte-preserved"
    );
    assert!(
        block0.contains(user_dirs),
        "proceed=false user_directives preserved"
    );
    assert!(
        consume0.contains(original_prompt),
        "proceed=false consume file preserves original prompt"
    );
    assert_eq!(
        block0
            .matches("0. **复工判定（先做这一条）**：本包 resume_decision 为 proceed=false")
            .count(),
        1
    );
    assert_eq!(
        block0
            .matches("0. **复工判定（先做这一条）**：用户粘贴的旧文本不应被改写")
            .count(),
        1
    );
    assert_eq!(
        block0
            .matches("0. **复工判定（先做这一条）**：用户长期指令里的行不应被改写")
            .count(),
        1
    );
    assert_eq!(
        block0
            .matches("0. **复工判定（先做这一条）**：档案下一步里的旧行不应被改写")
            .count(),
        1
    );
}
