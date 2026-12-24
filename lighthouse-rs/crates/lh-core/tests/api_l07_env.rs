//! L07 process-level `LIGHTHOUSE_NO_CLIPBOARD=1` end-to-end check (HOST-EXISTING-247).
//!
//! The parent test re-executes itself as a child process with `LIGHTHOUSE_NO_CLIPBOARD=1`
//! (and `L07_ENV_CHILD=1`) so the environment variable is observed by a fresh process, exactly
//! like the MCP server subprocess. The child first asserts `SwitchRuntime::production()` is
//! disabled (so the real clipboard is never touched even if the variable were ignored), then
//! calls the production `tool_request_window_switch` signature.

mod l06_support;

use l06_support::{L06Fixture, add_registered_session, mk_session, record_switch_call};
use lh_core::tools::switch::SwitchRuntime;
use lh_core::tools::tool_request_window_switch;
use serde_json::{Value, json};

const TEST_NAME: &str = "l07_env_no_clipboard_end_to_end";
const SESSION: &str = "session_l07_env_clipboard";

#[test]
fn l07_env_no_clipboard_end_to_end() {
    if std::env::var("L07_ENV_CHILD").as_deref() == Ok("1") {
        child_body();
        return;
    }
    let exe = std::env::current_exe().expect("current_exe");
    // Capture the child's test-harness output so the parent binary's `test result:` summary
    // is not duplicated in `cargo test` output; surface it only on failure.
    let output = std::process::Command::new(exe)
        .args(["--exact", TEST_NAME, "--nocapture", "--test-threads=1"])
        .env("L07_ENV_CHILD", "1")
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .output()
        .expect("spawn child test process");
    assert!(
        output.status.success(),
        "child env test failed: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn child_body() {
    assert_eq!(
        std::env::var("LIGHTHOUSE_NO_CLIPBOARD").as_deref(),
        Ok("1"),
        "child must inherit LIGHTHOUSE_NO_CLIPBOARD=1"
    );
    // Production runtime must honour the env var; assert before any switch call so a broken
    // implementation can never reach the real clipboard in this test.
    let production = SwitchRuntime::production();
    assert!(production.clipboard_disabled);
    assert_eq!(production.clip_command, "clip.exe");

    let fx = L06Fixture::new("l07-env");
    fx.home.write_config(&json!({"launch": "none"}));
    mk_session(&fx.home, SESSION, &fx.project, Some(1000));
    add_registered_session(&fx.home, SESSION, &fx.project);
    let args = json!({
        "session_id": SESSION,
        "handoff_prompt": "剪贴板真实回执",
        "dry_run": true,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    record_switch_call(&fx.home, SESSION, &args);
    let out = tool_request_window_switch(&fx.paths(), &args)
        .expect("dry-run with env-disabled clipboard must succeed");
    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["dry_run"], json!(true));
    assert_eq!(out["clipboard_set"], json!(false));
    let steps: Vec<String> = out["next_steps"]
        .as_array()
        .expect("next_steps")
        .iter()
        .map(|step| step.as_str().expect("string").to_string())
        .collect();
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
    let warnings: &Vec<Value> = out["relay_package"]["warnings"]
        .as_array()
        .expect("warnings");
    assert!(
        warnings.iter().any(|w| w
            == "剪贴板未写入；dry-run 的文件/状态/建窗检查不受影响，但不能把提示词当作已复制。")
    );
    let log = fx.home.monitor_log();
    assert!(log.contains("clipboard= false"), "{log}");
}
