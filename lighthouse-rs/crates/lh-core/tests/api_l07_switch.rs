//! L07 `request_window_switch` tests: real clipboard decision (`clipboard_disabled` /
//! `LIGHTHOUSE_NO_CLIPBOARD=1`), dry-run / none / cli / api branches, HOST-EXISTING-247.
//! Every subprocess goes through `FakeRunner`; the real clipboard and real windows are never
//! touched.

mod l06_support;
mod l07_support;

use l06_support::{
    L06Fixture, add_registered_session, api_args, err_text, mk_session, now_ms, record_switch_call,
    start_section18_server, with_extra,
};
use l07_support::{FakeRunner, decode_utf16le, ok_status, runtime, with_stderr, with_stdout};
use lh_core::paths::join_node_path;
use lh_core::process::Platform;
use lh_core::tools::switch::tool_request_window_switch_with;
use serde_json::{Value, json};

const SESSION: &str = "session_l07_clipboard";
const WIRE_WARNING: &str =
    "来源会话未暴露 agent_config.model；已按主 wire 最新模型证据 test/model（modelAlias）建窗。";
const DRY_CLIP_WARNING: &str =
    "剪贴板未写入；dry-run 的文件/状态/建窗检查不受影响，但不能把提示词当作已复制。";
const SUCCESS_CLIP_WARNING: &str = "剪贴板未写入；请使用交接文件，不要要求用户 Ctrl+V。";

fn keys_of(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().expect("object").keys().cloned().collect();
    k.sort();
    k
}

fn sorted_keys(names: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

/// State view that ignores v4 lazy migration defaults (`version`, `goals[].generation`,
/// `handoffs[].generation`, `handoffs[].legacy_unverified`) and the R09 `sessions[sid].dry_run`
/// record, so a dry-run can be asserted to change nothing else. Head fields
/// (`current_handoff_id` / `current_generation` / `head_revision`) and `superseded_by` /
/// `superseded_at` stay in the view so a dry-run that moved them would be caught.
fn dry_run_view(paths: &lh_core::Paths, sid: &str) -> Value {
    let loaded = lh_core::load_state(paths).unwrap();
    let mut v = serde_json::to_value(&loaded).unwrap();
    v["version"] = json!(0);
    if let Some(sess) = v
        .get_mut("sessions")
        .and_then(|s| s.get_mut(sid))
        .and_then(Value::as_object_mut)
    {
        sess.remove("dry_run");
    }
    if let Some(goals) = v.get_mut("goals").and_then(Value::as_object_mut) {
        for goal in goals.values_mut() {
            if let Some(o) = goal.as_object_mut() {
                o.remove("generation");
            }
        }
    }
    if let Some(handoffs) = v.get_mut("handoffs").and_then(Value::as_array_mut) {
        for h in handoffs.iter_mut() {
            if let Some(o) = h.as_object_mut() {
                o.remove("generation");
                o.remove("legacy_unverified");
            }
        }
    }
    v
}

fn fixture(tag: &str, launch: &str) -> L06Fixture {
    let fx = L06Fixture::new(tag);
    fx.home.write_config(&json!({ "launch": launch }));
    mk_session(&fx.home, SESSION, &fx.project, Some(1000));
    add_registered_session(&fx.home, SESSION, &fx.project);
    fx
}

/// selftest.mjs:1969-1973 fixture (`HOST-EXISTING-247`).
fn selftest_247_args() -> Value {
    json!({
        "session_id": SESSION,
        "handoff_prompt": "剪贴板真实回执",
        "dry_run": true,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    })
}

fn formal_args(prompt: &str) -> Value {
    json!({
        "session_id": SESSION,
        "handoff_prompt": prompt,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    })
}

fn install_local_kimi(fx: &L06Fixture) -> String {
    let bin = fx.home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    std::fs::write(bin.join("kimi.exe"), b"MZ").expect("kimi.exe");
    join_node_path(&fx.paths().home, &["bin", "kimi.exe"])
        .to_string_lossy()
        .to_string()
}

fn steps_of(out: &Value) -> Vec<String> {
    out["next_steps"]
        .as_array()
        .expect("next_steps array")
        .iter()
        .map(|step| step.as_str().expect("string step").to_string())
        .collect()
}

// ---------- HOST-EXISTING-247 ----------

#[test]
fn l07_host_existing_247_clipboard_unavailable_dry_run_receipt() {
    let fx = fixture("247", "none");
    let args = selftest_247_args();
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![]);
    let rt = runtime(Platform::Windows, &fake, true);
    let state_before = dry_run_view(&fx.paths(), SESSION);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt)
        .expect("clipboard unavailable dry-run must not be an error");

    // selftest.mjs:1977-1981: !isError && clipboard_set === false &&
    // !next_steps.some(/已放入剪贴板|已复制到剪贴板/) && next_steps.some(/未写入剪贴板/).
    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["dry_run"], json!(true));
    assert_eq!(out["mode"], json!("none"));
    assert_eq!(out["clipboard_set"], json!(false));
    let steps = steps_of(&out);
    assert_eq!(steps.len(), 2);
    assert!(
        !steps
            .iter()
            .any(|step| step.contains("已放入剪贴板") || step.contains("已复制到剪贴板")),
        "{steps:?}"
    );
    assert!(
        steps.iter().any(|step| step.contains("未写入剪贴板")),
        "{steps:?}"
    );
    assert_eq!(
        steps[1],
        "提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。"
    );
    assert_eq!(
        steps[0],
        "这是演练：未写交接文件、未进入交班预留、未改交班状态或目标绑定、未启动新会话/窗口；可能回收已终止子代理标记并写日志。目录与接力包校验已通过。"
    );
    let warnings = out["relay_package"]["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| w == DRY_CLIP_WARNING),
        "{warnings:?}"
    );
    assert!(
        fake.calls().is_empty(),
        "disabled clipboard must not call the runner"
    );
    assert_eq!(dry_run_view(&fx.paths(), SESSION), state_before);
    assert!(!fx.relay_dir().exists());
    assert!(!fx.consume_path().exists());
    let log = fx.home.monitor_log();
    assert!(
        log.contains(&format!(
            "window switch: dry-run from= {SESSION} mode= none cwd= {} caps= true dirs= true clipboard= false",
            fx.project
        )),
        "{log}"
    );
}

// ---------- dry-run ----------

#[test]
fn l07_dry_run_clip_ok_true_and_disabled_runtime_zero_calls() {
    let fx = fixture("dry-ok", "none");
    let args = selftest_247_args();
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![ok_status()]);
    let rt = runtime(Platform::Windows, &fake, false);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt).expect("dry-run ok");
    assert_eq!(out["clipboard_set"], json!(true));
    let steps = steps_of(&out);
    assert_eq!(steps[1], "提示词已写入剪贴板，可预览。");
    assert!(
        !steps.iter().any(|step| step.contains("未写入剪贴板")),
        "{steps:?}"
    );
    let warnings = out["relay_package"]["warnings"].as_array().unwrap();
    assert!(
        !warnings.iter().any(|w| w == DRY_CLIP_WARNING),
        "{warnings:?}"
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].program, "clip.exe");
    assert!(calls[0].windows_hide);
    assert_eq!(calls[0].timeout_ms, 5000);
    let copied = decode_utf16le(calls[0].stdin.as_ref().unwrap());
    let handoff_id = out["handoff_id"].as_str().unwrap();
    assert!(copied.contains("剪贴板真实回执"), "final prompt copied");
    assert!(
        copied.contains(handoff_id),
        "final prompt carries handoff id"
    );
    let log = fx.home.monitor_log();
    assert!(log.contains("clipboard= true"), "{log}");

    // Same fixture with clipboard_disabled: runner is never called, receipt is honest.
    let fake_disabled = FakeRunner::new(vec![]);
    let rt_disabled = runtime(Platform::Windows, &fake_disabled, true);
    let out2 =
        tool_request_window_switch_with(&fx.paths(), &args, &rt_disabled).expect("dry-run ok");
    assert_eq!(out2["clipboard_set"], json!(false));
    assert_eq!(
        steps_of(&out2)[1],
        "提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。"
    );
    assert!(fake_disabled.calls().is_empty());
}

#[test]
fn l07_f1_switch_receipt_clipboard_set_true_after_powershell_fallback() {
    let fx = fixture("clip-fallback", "none");
    let args = selftest_247_args();
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![with_stderr(Some(1), "boom"), ok_status()]);
    let rt = runtime(Platform::Windows, &fake, false);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt).expect("dry-run ok");
    assert_eq!(out["clipboard_set"], json!(true));
    let steps = steps_of(&out);
    assert_eq!(steps[1], "提示词已写入剪贴板，可预览。");
    assert!(
        !steps.iter().any(|step| step.contains("未写入剪贴板")),
        "{steps:?}"
    );
    let warnings = out["relay_package"]["warnings"].as_array().unwrap();
    assert!(
        !warnings.iter().any(|w| w == DRY_CLIP_WARNING),
        "{warnings:?}"
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].program, "clip.exe");
    assert_eq!(calls[1].program, "powershell.exe");
    assert!(
        calls[1]
            .args
            .contains(&lh_core::PS_CLIPBOARD_SCRIPT.to_string())
    );
    assert!(calls[1].args.contains(&"-STA".to_string()));
    assert!(calls[1].windows_hide);
    let log = fx.home.monitor_log();
    assert!(
        log.contains("setClipboard clip.exe failed: exit 1 boom"),
        "{log}"
    );
    assert!(
        log.contains("setClipboard: PowerShell fallback succeeded"),
        "{log}"
    );
    assert!(log.contains("clipboard= true"), "{log}");
}

// ---------- launch=none formal ----------

#[test]
fn l07_t1_none_formal_clip_ok_true_next_steps_and_state() {
    let fx = fixture("none-ok", "none");
    let args = formal_args("剪贴板成功正式 none");
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![ok_status()]);
    let rt = runtime(Platform::Windows, &fake, false);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt).expect("none switch ok");

    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["dry_run"], json!(false));
    assert_eq!(out["mode"], json!("none"));
    assert_eq!(out["caller_agent"], json!("main"));
    assert_eq!(out["clipboard_set"], json!(true));
    assert_eq!(
        keys_of(&out),
        sorted_keys(&[
            "ok",
            "dry_run",
            "mode",
            "handoff_id",
            "goal",
            "caller_agent",
            "handoff_file",
            "record_file",
            "clipboard_set",
            "relay_package",
            "next_steps",
            "capsule_status",
            "resume_decision",
        ])
    );
    let handoff_id = out["handoff_id"].as_str().unwrap().to_string();
    let handoff_file = out["handoff_file"].as_str().unwrap().to_string();
    let record_file = out["record_file"].as_str().unwrap().to_string();
    assert_eq!(
        handoff_file,
        fx.consume_path().to_string_lossy().to_string()
    );
    assert_ne!(handoff_file, record_file);
    assert!(std::path::Path::new(&handoff_file).is_file());
    assert!(std::path::Path::new(&record_file).is_file());
    assert_eq!(
        out["relay_package"]["warnings"],
        json!([]),
        "clipboard success must not add warnings"
    );
    assert_eq!(
        keys_of(&out["relay_package"]),
        sorted_keys(&[
            "goal_id",
            "handoff_id",
            "capabilities",
            "user_directives",
            "work_line",
            "work_line_known",
            "handoff_intent",
            "handoff_intent_known",
            "must_await_user",
            "warnings",
            "size_report",
            "resume_decision",
        ])
    );
    assert_eq!(
        steps_of(&out),
        vec![
            "launch=\"none\"：已写交接文件与接力记录、复制到剪贴板，但没有自动创建会话/窗口。".to_string(),
            "请提示用户：新建/打开窗口后按 Ctrl+V＋回车，或让新窗口读取项目根的【灯塔协议】交接提示词.md。".to_string(),
            "接力包已包含所需能力与用户长期指令。".to_string(),
            "旧窗口现在可以收工。".to_string(),
        ]
    );

    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].program, "clip.exe");
    assert!(calls[0].windows_hide);
    assert_eq!(calls[0].timeout_ms, 5000);
    let copied = decode_utf16le(calls[0].stdin.as_ref().unwrap());
    assert!(copied.contains("剪贴板成功正式 none"));
    assert!(copied.contains(&handoff_id));

    let consume_text = std::fs::read_to_string(&handoff_file).unwrap();
    assert!(consume_text.contains("剪贴板成功正式 none"));
    assert!(consume_text.contains(&handoff_id));
    let record_text = std::fs::read_to_string(&record_file).unwrap();
    assert!(
        record_text.contains("<!-- 交接状态：launched -->"),
        "{record_text}"
    );

    let state = fx.home.state();
    assert_eq!(state.handoffs.len(), 1);
    let h = &state.handoffs[0];
    assert_eq!(h.get("id"), Some(&json!(handoff_id)));
    assert_eq!(h.get("method"), Some(&json!("none")));
    assert_eq!(h.get("status"), Some(&json!("launched")));
    assert_eq!(h.get("to"), Some(&Value::Null));
    assert_eq!(h.get("handoff_file"), Some(&json!(handoff_file)));
    assert_eq!(h.get("record_file"), Some(&json!(record_file)));
    assert!(
        h.get("launched_at")
            .and_then(Value::as_i64)
            .is_some_and(|t| t > 0)
    );
    assert_eq!(h.get("warnings"), Some(&json!([])));
    assert_eq!(state.sessions[SESSION].status.as_str(), "handed_off");
    let log = fx.home.monitor_log();
    assert!(
        log.contains(&format!(
            "window switch: none from= {SESSION} to= (manual) cwd= {} caps= true dirs= true warnings= 0",
            fx.project
        )),
        "{log}"
    );
}

#[test]
fn l07_t3_none_formal_clip_false_branch_and_both_fail_logs() {
    let fx = fixture("none-fail", "none");
    // T3 dry-run: both clip.exe and PowerShell fail → clipboard_set=false and the receipt
    // carries the 未写入剪贴板 text without any "已复制到剪贴板" claim (HOST-EXISTING-247 form).
    let dry_args = with_extra(formal_args("剪贴板失败正式 none"), json!({"dry_run": true}));
    record_switch_call(&fx.home, SESSION, &dry_args);
    let dry_fake = FakeRunner::new(vec![
        with_stderr(Some(1), "boom"),
        with_stderr(Some(2), "bad"),
    ]);
    let dry_rt = runtime(Platform::Windows, &dry_fake, false);
    let dry_out =
        tool_request_window_switch_with(&fx.paths(), &dry_args, &dry_rt).expect("dry-run ok");
    assert_eq!(dry_out["clipboard_set"], json!(false));
    let dry_steps = steps_of(&dry_out);
    assert!(
        !dry_steps
            .iter()
            .any(|step| step.contains("已放入剪贴板") || step.contains("已复制到剪贴板")),
        "{dry_steps:?}"
    );
    assert!(
        dry_steps.iter().any(|step| step.contains("未写入剪贴板")),
        "{dry_steps:?}"
    );
    assert_eq!(
        dry_steps[1],
        "提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。"
    );
    assert_eq!(dry_fake.calls().len(), 2);
    assert!(!fx.relay_dir().exists());

    let args = formal_args("剪贴板失败正式 none");
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![
        with_stderr(Some(1), "boom"),
        with_stderr(Some(2), "bad"),
    ]);
    let rt = runtime(Platform::Windows, &fake, false);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt).expect("none switch ok");

    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["mode"], json!("none"));
    assert_eq!(out["clipboard_set"], json!(false));
    let handoff_file = out["handoff_file"].as_str().unwrap().to_string();
    let steps = steps_of(&out);
    assert!(
        !steps
            .iter()
            .any(|step| step.contains("已放入剪贴板") || step.contains("已复制到剪贴板")),
        "{steps:?}"
    );
    assert!(steps[0].contains("剪贴板未写入"), "{steps:?}");
    assert_eq!(
        steps,
        vec![
            "launch=\"none\"：已写交接文件与接力记录，但剪贴板未写入；没有自动创建会话/窗口。"
                .to_string(),
            format!("请让新窗口读取交接文件：{handoff_file}；不要使用空剪贴板粘贴。"),
            format!("注意：接力包有警告（{SUCCESS_CLIP_WARNING}），新窗口会先向你确认缺失项。"),
            "旧窗口现在可以收工。".to_string(),
        ]
    );
    assert_eq!(
        out["relay_package"]["warnings"],
        json!([SUCCESS_CLIP_WARNING])
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].program, "clip.exe");
    assert_eq!(calls[1].program, "powershell.exe");
    let log = fx.home.monitor_log();
    assert!(
        log.contains("setClipboard clip.exe failed: exit 1 boom"),
        "{log}"
    );
    assert!(
        log.contains("setClipboard PowerShell failed: exit 2 bad"),
        "{log}"
    );
    assert!(
        log.contains(&format!(
            "window switch: none from= {SESSION} to= (manual) cwd= {} caps= true dirs= true warnings= 1",
            fx.project
        )),
        "{log}"
    );
    let state = fx.home.state();
    let h = &state.handoffs[0];
    assert_eq!(h.get("status"), Some(&json!("launched")));
    // Node stores the reserved `warnings` on the record; the clipboard warning is appended
    // only to the response/log `allWarnings` (mcp-server.mjs:1223-1234).
    assert_eq!(h.get("warnings"), Some(&json!([])));
    assert!(std::path::Path::new(&handoff_file).is_file());
}

#[test]
fn l07_clipboard_disabled_never_calls_runner_on_formal_none() {
    let fx = fixture("none-disabled", "none");
    let args = formal_args("禁用剪贴板正式 none");
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![]);
    let rt = runtime(Platform::Windows, &fake, true);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt).expect("none switch ok");
    assert_eq!(out["mode"], json!("none"));
    assert_eq!(out["clipboard_set"], json!(false));
    assert!(fake.calls().is_empty());
    let steps = steps_of(&out);
    assert!(
        steps[0].contains("但剪贴板未写入；没有自动创建会话/窗口。"),
        "{steps:?}"
    );
    assert_eq!(
        out["relay_package"]["warnings"],
        json!([SUCCESS_CLIP_WARNING])
    );
}

// ---------- launch=cli ----------

#[test]
fn l07_cli_success_with_fake_runner_switch() {
    let fx = fixture("cli-ok", "cli");
    let kimi = install_local_kimi(&fx);
    let args = formal_args("CLI 正式启动 L07");
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![ok_status(), ok_status()]);
    let rt = runtime(Platform::Windows, &fake, false);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt).expect("cli switch ok");

    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["dry_run"], json!(false));
    assert_eq!(out["mode"], json!("cli"));
    assert_eq!(out["caller_agent"], json!("main"));
    assert_eq!(out["clipboard_set"], json!(true));
    assert_eq!(
        keys_of(&out),
        sorted_keys(&[
            "ok",
            "dry_run",
            "mode",
            "handoff_id",
            "goal",
            "caller_agent",
            "handoff_file",
            "record_file",
            "clipboard_set",
            "relay_package",
            "new_window",
            "next_steps",
            "capsule_status",
            "resume_decision",
        ])
    );
    let handoff_id = out["handoff_id"].as_str().unwrap().to_string();
    let handoff_file = out["handoff_file"].as_str().unwrap().to_string();
    let record_file = out["record_file"].as_str().unwrap().to_string();
    assert_eq!(
        handoff_file,
        fx.consume_path().to_string_lossy().to_string()
    );
    assert_ne!(handoff_file, record_file);
    assert!(std::path::Path::new(&handoff_file).is_file());
    assert!(std::path::Path::new(&record_file).is_file());
    assert_eq!(
        out["new_window"],
        json!({"ok": true, "kimi": kimi, "cwd": fx.project})
    );
    assert_eq!(
        keys_of(&out["new_window"]),
        sorted_keys(&["ok", "kimi", "cwd"])
    );
    assert_eq!(out["relay_package"]["warnings"], json!([]));
    assert_eq!(
        keys_of(&out["relay_package"]),
        sorted_keys(&[
            "goal_id",
            "handoff_id",
            "capabilities",
            "user_directives",
            "work_line",
            "work_line_known",
            "handoff_intent",
            "handoff_intent_known",
            "must_await_user",
            "warnings",
            "size_report",
            "resume_decision",
        ])
    );
    assert_eq!(
        steps_of(&out),
        vec![
            "请提醒用户：到新窗口按 Ctrl+V 粘贴接力包并回车（提示词已在剪贴板；项目根也有交接文件）。".to_string(),
            "接力包已包含所需能力与用户长期指令。".to_string(),
            "旧窗口现在可以收工：把收尾做完，然后结束回合。".to_string(),
            "监视目标会在用户于新窗口发消息时自动切过去（也可用 session_id 精确指定）。".to_string(),
        ]
    );

    let expected_ps = format!(
        "Start-Process -FilePath cmd.exe -ArgumentList '/k',{} -WorkingDirectory {}",
        lh_core::ps_quote(&format!("\"{kimi}\"")),
        lh_core::ps_quote(&fx.project)
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].program, "clip.exe");
    assert!(calls[0].windows_hide);
    assert_eq!(calls[0].timeout_ms, 5000);
    let copied = decode_utf16le(calls[0].stdin.as_ref().unwrap());
    assert!(copied.contains("CLI 正式启动 L07"));
    assert!(copied.contains(&handoff_id));
    assert_eq!(
        calls[1],
        lh_core::CommandSpec {
            program: "powershell.exe".to_string(),
            args: vec![
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-Command".to_string(),
                expected_ps,
            ],
            stdin: None,
            timeout_ms: 15000,
            windows_hide: false,
        }
    );

    let consume_text = std::fs::read_to_string(&handoff_file).unwrap();
    assert!(consume_text.contains("CLI 正式启动 L07"));
    let record_text = std::fs::read_to_string(&record_file).unwrap();
    assert!(
        record_text.contains("<!-- 交接状态：launched -->"),
        "{record_text}"
    );

    let state = fx.home.state();
    assert_eq!(state.handoffs.len(), 1);
    let h = &state.handoffs[0];
    assert_eq!(h.get("id"), Some(&json!(handoff_id)));
    assert_eq!(h.get("method"), Some(&json!("cli")));
    assert_eq!(h.get("status"), Some(&json!("launched")));
    assert_eq!(h.get("to"), Some(&Value::Null));
    assert_eq!(h.get("handoff_file"), Some(&json!(handoff_file)));
    assert_eq!(h.get("record_file"), Some(&json!(record_file)));
    assert!(
        h.get("launched_at")
            .and_then(Value::as_i64)
            .is_some_and(|t| t > 0)
    );
    assert_eq!(h.get("warnings"), Some(&json!([])));
    assert_eq!(h.get("cwd"), Some(&json!(fx.project)));
    assert_eq!(state.sessions[SESSION].status.as_str(), "handed_off");
    let goal_id = format!("goal_{SESSION}");
    assert_eq!(
        state.goals[&goal_id].get("last_session_id"),
        Some(&json!(SESSION))
    );
    let log = fx.home.monitor_log();
    assert!(
        log.contains(&format!("launchKimiWindow ok: {kimi} cwd= {}", fx.project)),
        "{log}"
    );
    assert!(
        log.contains(&format!(
            "window switch: cli from= {SESSION} to= (manual) cwd= {} caps= true dirs= true warnings= 0",
            fx.project
        )),
        "{log}"
    );
}

fn assert_cli_failure(tag: &str, clip_enabled: bool) {
    let fx = fixture(tag, "cli");
    let kimi = install_local_kimi(&fx);
    let args = formal_args("CLI 失败 L07");
    record_switch_call(&fx.home, SESSION, &args);
    let script = if clip_enabled {
        vec![ok_status(), with_stderr(Some(1), "boom\r\n")]
    } else {
        vec![with_stderr(Some(1), "boom\r\n")]
    };
    let fake = FakeRunner::new(script);
    let rt = runtime(Platform::Windows, &fake, !clip_enabled);
    let err = err_text(tool_request_window_switch_with(&fx.paths(), &args, &rt));

    let state = fx.home.state();
    assert_eq!(state.handoffs.len(), 1);
    let h = &state.handoffs[0];
    let handoff_id = h.get("id").and_then(Value::as_str).unwrap().to_string();
    let record_file = h
        .get("record_file")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    let clip_note = if clip_enabled {
        "提示词已写入剪贴板".to_string()
    } else {
        format!("提示词未写入剪贴板，请读取审计记录：{record_file}")
    };
    let expected = format!(
        "新会话/窗口启动失败：boom。来源会话身份与状态已恢复，消费文件已清理（交接ID：{handoff_id}；审计记录：{record_file}；{clip_note}）（创建结果不明；请先查看会话列表，勿盲目重试）"
    );
    assert_eq!(err, expected);
    assert!(!fx.consume_path().exists(), "consume file must be removed");
    let record_text = std::fs::read_to_string(&record_file).unwrap();
    assert!(
        record_text.contains("<!-- 交接状态：failed；错误：boom -->"),
        "{record_text}"
    );
    assert_eq!(h.get("status"), Some(&json!("failed")));
    assert_eq!(h.get("method"), Some(&json!("cli")));
    assert_eq!(h.get("launch_outcome"), Some(&json!("unknown")));
    assert_eq!(h.get("error"), Some(&json!("boom")));
    assert_eq!(h.get("to"), Some(&Value::Null));
    assert_eq!(state.sessions[SESSION].status.as_str(), "active");
    assert_eq!(state.current.as_deref(), Some(SESSION));
    assert!(state.sessions[SESSION].get_extra("handoff_owner").is_none());
    let goal_id = format!("goal_{SESSION}");
    assert_eq!(
        state.goals[&goal_id].get("last_session_id"),
        Some(&json!(SESSION))
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), if clip_enabled { 2 } else { 1 });
    let launch_call = calls.last().unwrap();
    assert_eq!(launch_call.program, "powershell.exe");
    assert_eq!(
        launch_call.args[3],
        format!(
            "Start-Process -FilePath cmd.exe -ArgumentList '/k',{} -WorkingDirectory {}",
            lh_core::ps_quote(&format!("\"{kimi}\"")),
            lh_core::ps_quote(&fx.project)
        )
    );
    let log = fx.home.monitor_log();
    assert!(log.contains("launchKimiWindow failed: boom"), "{log}");
    if clip_enabled {
        assert!(!log.contains("setClipboard clip.exe failed"), "{log}");
    } else {
        assert!(!log.contains("setClipboard"), "{log}");
    }
}

#[test]
fn l07_cli_failure_clip_unavailable_message_and_rollback() {
    assert_cli_failure("cli-fail-unavail", false);
}

#[test]
fn l07_cli_failure_clip_ok_message_and_rollback() {
    assert_cli_failure("cli-fail-ok", true);
}

#[test]
fn l07_t4_cli_non_windows_runtime_fails_explicitly_in_switch() {
    let fx = fixture("cli-nonwin", "cli");
    let _kimi = install_local_kimi(&fx);
    let args = formal_args("CLI 非 Windows L07");
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![]);
    let rt = runtime(Platform::Linux, &fake, true);
    let err = err_text(tool_request_window_switch_with(&fx.paths(), &args, &rt));

    let state = fx.home.state();
    assert_eq!(state.handoffs.len(), 1);
    let h = &state.handoffs[0];
    let handoff_id = h.get("id").and_then(Value::as_str).unwrap().to_string();
    let record_file = h
        .get("record_file")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    let launch_error = "cli 模式目前仅支持 Windows；请改用 launch=\"api\" 或 launch=\"none\"。";
    let expected = format!(
        "新会话/窗口启动失败：{launch_error}。来源会话身份与状态已恢复，消费文件已清理（交接ID：{handoff_id}；审计记录：{record_file}；提示词未写入剪贴板，请读取审计记录：{record_file}）（创建结果不明；请先查看会话列表，勿盲目重试）"
    );
    assert_eq!(err, expected);
    assert!(err.contains("cli 模式目前仅支持 Windows"));
    assert_eq!(h.get("error"), Some(&json!(launch_error)));
    assert_eq!(h.get("status"), Some(&json!("failed")));
    assert_eq!(h.get("launch_outcome"), Some(&json!("unknown")));
    assert!(!fx.consume_path().exists());
    assert!(
        fake.calls().is_empty(),
        "non-Windows launch must not call the runner"
    );
    assert_eq!(state.sessions[SESSION].status.as_str(), "active");
}

#[test]
fn l07_cli_success_from_powershell_resolved_kimi_and_clip_false_branch() {
    // kimi resolved from PowerShell stdout (not HOME/bin), clipboard disabled → cli success
    // still works and next_steps uses the honest "剪贴板未写入" branch.
    let fx = fixture("cli-ps-kimi", "cli");
    let found_dir = fx.home.path().join("found dir");
    std::fs::create_dir_all(&found_dir).unwrap();
    let found_exe = found_dir.join("kimi.exe");
    std::fs::write(&found_exe, b"MZ").unwrap();
    let found_s = found_exe.to_string_lossy().to_string();
    let args = formal_args("CLI 另一路径 L07");
    record_switch_call(&fx.home, SESSION, &args);
    let fake = FakeRunner::new(vec![
        with_stdout(Some(0), &format!("{found_s}\r\n")),
        ok_status(),
    ]);
    let rt = runtime(Platform::Windows, &fake, true);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt).expect("cli switch ok");
    assert_eq!(out["mode"], json!("cli"));
    assert_eq!(out["clipboard_set"], json!(false));
    assert_eq!(
        out["new_window"],
        json!({"ok": true, "kimi": found_s, "cwd": fx.project})
    );
    let handoff_file = out["handoff_file"].as_str().unwrap().to_string();
    let steps = steps_of(&out);
    assert!(
        !steps
            .iter()
            .any(|step| step.contains("已放入剪贴板") || step.contains("已复制到剪贴板")),
        "{steps:?}"
    );
    assert!(steps[0].contains("剪贴板未写入"), "{steps:?}");
    assert_eq!(
        steps,
        vec![
            format!("剪贴板未写入；请提醒用户直接打开交接文件：{handoff_file}，不要按 Ctrl+V。"),
            format!("注意：接力包有警告（{SUCCESS_CLIP_WARNING}），新窗口会先向你确认缺失项。"),
            "旧窗口现在可以收工：把收尾做完，然后结束回合。".to_string(),
            "监视目标会在用户于新窗口发消息时自动切过去（也可用 session_id 精确指定）。"
                .to_string(),
        ]
    );
    assert_eq!(
        out["relay_package"]["warnings"],
        json!([SUCCESS_CLIP_WARNING])
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 2, "clipboard disabled adds no runner call");
    assert_eq!(calls[0].program, "powershell.exe");
    assert_eq!(calls[0].timeout_ms, 8000);
    assert_eq!(calls[1].program, "powershell.exe");
    assert_eq!(calls[1].timeout_ms, 15000);
    assert!(std::path::Path::new(&handoff_file).is_file());
    let log = fx.home.monitor_log();
    assert!(
        log.contains(&format!(
            "window switch: cli from= {SESSION} to= (manual) cwd= {} caps= true dirs= true warnings= 1",
            fx.project
        )),
        "{log}"
    );
}

// ---------- launch=api follows the clipboard decision ----------

#[test]
fn l07_api_dry_run_clip_ok_true_sets_clipboard_set_and_no_cli_warning() {
    let fx = L06Fixture::new("l07-api-clip");
    fx.enable_api(1);
    let (server, created) = start_section18_server(&fx.paths(), &fx.project);
    fx.home.add_instance("l07-fake.json", server.port, now_ms());
    let session = "session_api_l07";
    mk_session(&fx.home, session, &fx.project, Some(1000));
    add_registered_session(&fx.home, session, &fx.project);
    let args = with_extra(
        api_args(session, "api 剪贴板成功 dry-run"),
        json!({"dry_run": true}),
    );
    record_switch_call(&fx.home, session, &args);
    let state_before = dry_run_view(&fx.paths(), session);
    let fake = FakeRunner::new(vec![ok_status()]);
    let rt = runtime(Platform::Windows, &fake, false);
    let out = tool_request_window_switch_with(&fx.paths(), &args, &rt).expect("api dry-run ok");
    assert_eq!(out["mode"], json!("api"));
    assert_eq!(out["dry_run"], json!(true));
    assert_eq!(out["clipboard_set"], json!(true));
    let steps = steps_of(&out);
    assert_eq!(steps[1], "提示词已写入剪贴板，可预览。");
    let warnings = out["relay_package"]["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w == WIRE_WARNING), "{warnings:?}");
    assert!(
        !warnings.iter().any(|w| w == DRY_CLIP_WARNING),
        "{warnings:?}"
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].program, "clip.exe");
    let copied = decode_utf16le(calls[0].stdin.as_ref().unwrap());
    assert!(copied.contains("api 剪贴板成功 dry-run"));
    assert_eq!(dry_run_view(&fx.paths(), session), state_before);
    assert_eq!(created.lock().unwrap().created_count, 0);
}
