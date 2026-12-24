//! §8 状态锁并发（2 进程 × 50 次） (selftest.mjs:1010-1038, HOST-EXISTING-133..134).

use std::thread;

use serde_json::Value;

use crate::selftest::ctx::Ctx;
use crate::selftest::support::{CmdOutput, run_command};

fn run_worker(tool_exe: &std::path::Path, home: &str) -> CmdOutput {
    run_command(
        tool_exe,
        &["selftest", "--worker-increment", "50"],
        None,
        &[("KIMI_CODE_HOME", home), ("LIGHTHOUSE_NO_CLIPBOARD", "1")],
        60_000,
    )
    .unwrap_or_else(|err| CmdOutput {
        status: None,
        stdout: String::new(),
        stderr: err.to_string(),
        timed_out: false,
    })
}

pub fn run(ctx: &mut Ctx) {
    let tool_exe = ctx.tool_exe.clone();
    let home_s = ctx.home_s();
    let handle_a = thread::spawn({
        let exe = tool_exe.clone();
        let home = home_s.clone();
        move || run_worker(&exe, &home)
    });
    let handle_b = thread::spawn({
        let exe = tool_exe.clone();
        let home = home_s.clone();
        move || run_worker(&exe, &home)
    });
    let a = handle_a.join().unwrap_or_else(|_| CmdOutput {
        status: None,
        stdout: String::new(),
        stderr: "worker a join error".to_string(),
        timed_out: false,
    });
    let b = handle_b.join().unwrap_or_else(|_| CmdOutput {
        status: None,
        stdout: String::new(),
        stderr: "worker b join error".to_string(),
        timed_out: false,
    });
    ctx.check_n(
        133,
        a.status == Some(0) && b.status == Some(0),
        format!("a={:?} b={:?} {}{}", a.status, b.status, a.stderr, b.stderr),
    );
    let counter = ctx
        .load_state()
        .extra
        .get("test_counter")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    ctx.check_n(
        134,
        counter == 100.0,
        lh_core::js::format_js_number(counter),
    );
}
