//! Native Rust selftest: 274 ledger-driven checks on a temporary `KIMI_CODE_HOME` fixture.
//!
//! * `run_with(&Options)` — library entry (fault injection via `Options::fault`, `temp_root`).
//! * `run_cli(&args)` — `lighthouse-tool selftest [--real] [--keep] [--json]` plus the internal
//!   `--worker-increment <n>` mode used by §8.

pub mod checks;
pub mod ctx;
pub mod fixture;
pub mod harness;
pub mod ledger;
pub mod r_ledger;
pub mod rchecks;
pub mod real;
pub mod support;

use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use lh_core::{Paths, UpdateOptions, update_state};
use serde_json::Value;

use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{Fault, FixtureWriter};
use crate::selftest::harness::{CheckOutcome, Finalized};
use crate::selftest::support::{ToolResult, mcp_run, now_ms, run_hook, tool_call, tool_result};

pub const SELFTEST_USAGE: &str = "用法：lighthouse-tool selftest [--real] [--keep] [--json]";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub real: bool,
    pub keep: bool,
    pub json: bool,
    pub fault: Fault,
    pub temp_root: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

fn temp_home_name() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("lighthouse-selftest-{}-{nanos}", std::process::id())
}

pub fn run_with(opts: &Options) -> RunOutcome {
    if opts.real {
        return real::run_real(opts);
    }
    let ledger = match ledger::ledger() {
        Ok(rows) => rows,
        Err(err) => {
            return RunOutcome {
                exit_code: 1,
                stdout: String::new(),
                stderr: format!("账表解析失败：{err}\n"),
            };
        }
    };
    let r_ledger = match r_ledger::r_ledger() {
        Ok(rows) => rows,
        Err(err) => {
            return RunOutcome {
                exit_code: 1,
                stdout: String::new(),
                stderr: format!("账表解析失败：R 账：{err}\n"),
            };
        }
    };

    let base = opts.temp_root.clone().unwrap_or_else(std::env::temp_dir);
    let tmp_home = base.join(temp_home_name());
    if let Err(err) = std::fs::create_dir_all(&tmp_home) {
        return RunOutcome {
            exit_code: 1,
            stdout: String::new(),
            stderr: format!("无法创建临时目录：{err}\n"),
        };
    }

    let mut writer = FixtureWriter::new(opts.fault);
    let fixture = match fixture::build_fixture(&mut writer, &tmp_home) {
        Ok(fixture) => fixture,
        Err(err) => {
            return RunOutcome {
                exit_code: 1,
                stdout: String::new(),
                stderr: format!("{}\n临时目录保留：{}\n", err.render(), tmp_home.display()),
            };
        }
    };

    let tool_exe = match support::resolve_tool_exe() {
        Ok(path) => path,
        Err(err) => {
            return RunOutcome {
                exit_code: 1,
                stdout: String::new(),
                stderr: format!("{err}\n临时目录保留：{}\n", tmp_home.display()),
            };
        }
    };
    let mcp_exe = match support::resolve_mcp_exe(&tool_exe) {
        Ok(path) => path,
        Err(err) => {
            return RunOutcome {
                exit_code: 1,
                stdout: String::new(),
                stderr: format!("{err}\n临时目录保留：{}\n", tmp_home.display()),
            };
        }
    };

    let mut ctx = Ctx {
        home: fixture.home.clone(),
        paths: fixture.paths.clone(),
        project: fixture.project.clone(),
        empty_project: fixture.empty_project.clone(),
        unique_project: fixture.unique_project.clone(),
        main_wire: fixture.main_wire.clone(),
        tool_exe,
        mcp_exe,
        results: Vec::new(),
    };
    checks::run_all(&mut ctx);

    let finalized = harness::finalize_two(&ctx.results, &ledger, &r_ledger);
    let ok = finalized.all_pass();
    let tmp_str = tmp_home.to_string_lossy().to_string();
    let mut stderr = String::new();

    if ok && !opts.keep {
        let cleanup = std::fs::remove_dir_all(&tmp_home);
        if let Err(err) = &cleanup {
            stderr.push_str(&format!("临时目录清理失败：{tmp_str}（{err}）\n"));
        }
        let stdout = if opts.json {
            let value = harness::json_temp(&finalized, &tmp_str, false);
            format!("{}\n", serde_json::to_string(&value).unwrap_or_default())
        } else {
            let mut text = harness::render_text(&finalized);
            match cleanup {
                Ok(()) => text.push_str("临时目录已清理。\n"),
                Err(err) => text.push_str(&format!("临时目录清理失败：{tmp_str}（{err}）\n")),
            }
            text
        };
        RunOutcome {
            exit_code: 0,
            stdout,
            stderr,
        }
    } else {
        let stdout = if opts.json {
            let value = harness::json_temp(&finalized, &tmp_str, true);
            format!("{}\n", serde_json::to_string(&value).unwrap_or_default())
        } else {
            let mut text = harness::render_text(&finalized);
            if ok {
                text.push_str(&format!("临时目录保留（--keep）：{tmp_str}\n"));
            } else {
                text.push_str(&format!("临时目录保留：{tmp_str}\n"));
            }
            text
        };
        RunOutcome {
            exit_code: if ok { 0 } else { 1 },
            stdout,
            stderr,
        }
    }
}

/// §8 worker: increment `state.test_counter` `n` times via the locked `update_state`.
///
/// A bounded retry (≤8 attempts, 5–35 ms backoff) covers the transient Windows sharing/
/// access-denied race between `create_new(lock)` and another process's `remove_file(lock)`
/// (`os error 5/32/33`; the same pre-existing lh-core Windows contention documented as
/// P2-L04R-03 / P2-L05-01). Lock timeouts and every other error still count as failures.
pub fn worker_increment(n: usize) -> i32 {
    let paths = Paths::from_env();
    let mut bad = 0usize;
    let mut last_err = String::new();
    for _ in 0..n {
        let mut attempts = 0usize;
        loop {
            attempts += 1;
            let result = update_state(
                &paths,
                &UpdateOptions {
                    timeout_ms: Some(15000),
                    required: true,
                },
                |state| {
                    let current = state
                        .extra
                        .get("test_counter")
                        .map(lh_core::js::js_number)
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.0);
                    let next = current + 1.0;
                    state
                        .extra
                        .insert("test_counter".to_string(), Value::from(next as i64));
                    next as i64
                },
            );
            match result {
                Ok(Some(_)) => break,
                Ok(None) => {
                    bad += 1;
                    last_err = "lock timeout (None)".to_string();
                    break;
                }
                Err(err) => {
                    let message = err.message().to_string();
                    let transient = message.contains("os error 5")
                        || message.contains("os error 32")
                        || message.contains("os error 33");
                    if transient && attempts < 8 {
                        std::thread::sleep(std::time::Duration::from_millis(5 * attempts as u64));
                        continue;
                    }
                    bad += 1;
                    last_err = message;
                    break;
                }
            }
        }
    }
    if bad > 0 {
        eprintln!("worker-increment: {bad} 次状态更新失败：{last_err}");
        2
    } else {
        0
    }
}

/// `lighthouse-tool selftest ...` argument handling.
pub fn run_cli(args: &[String]) -> i32 {
    let mut opts = Options::default();
    let mut worker: Option<usize> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--real" => {
                if opts.real {
                    eprintln!("{SELFTEST_USAGE}");
                    return 2;
                }
                opts.real = true;
                i += 1;
            }
            "--keep" => {
                if opts.keep {
                    eprintln!("{SELFTEST_USAGE}");
                    return 2;
                }
                opts.keep = true;
                i += 1;
            }
            "--json" => {
                if opts.json {
                    eprintln!("{SELFTEST_USAGE}");
                    return 2;
                }
                opts.json = true;
                i += 1;
            }
            "--worker-increment" => {
                let Some(raw) = args.get(i + 1) else {
                    eprintln!("{SELFTEST_USAGE}");
                    return 2;
                };
                let Ok(n) = raw.parse::<usize>() else {
                    eprintln!("{SELFTEST_USAGE}");
                    return 2;
                };
                if worker.is_some() {
                    eprintln!("{SELFTEST_USAGE}");
                    return 2;
                }
                worker = Some(n);
                i += 2;
            }
            _ => {
                eprintln!("{SELFTEST_USAGE}");
                return 2;
            }
        }
    }
    if let Some(n) = worker {
        return worker_increment(n);
    }
    let outcome = run_with(&opts);
    print!("{}", outcome.stdout);
    eprint!("{}", outcome.stderr);
    outcome.exit_code
}

/// Convenience used by check modules: summarize the finalized outcome for tests.
pub fn finalize_outcomes(outcomes: &[CheckOutcome]) -> Option<Finalized> {
    let rows = ledger::ledger().ok()?;
    let r_rows = r_ledger::r_ledger().ok()?;
    Some(harness::finalize_two(outcomes, &rows, &r_rows))
}

/// Small wrapper so check modules can run one MCP call against the shared fixture.
pub fn ctx_tool_call(ctx_tool: &Ctx, id: i64, name: &str, args: Value) -> ToolResult {
    let run = mcp_run(
        &ctx_tool.home,
        &ctx_tool.mcp_exe,
        &[tool_call(id, name, args)],
        &[],
    );
    tool_result(run.resp(id))
}

pub fn ctx_hook(ctx_hook: &Ctx, channel: &str, payload: &Value) -> support::HookRun {
    run_hook(&ctx_hook.home, &ctx_hook.tool_exe, channel, payload)
}

pub fn time_now() -> i64 {
    now_ms()
}
