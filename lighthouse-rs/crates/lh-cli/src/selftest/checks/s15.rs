//! §15 真实环境检查的文件系统只读性 (selftest.mjs:1618-1628, HOST-EXISTING-208; L08 new).

use std::path::PathBuf;

use crate::selftest::ctx::Ctx;
use crate::selftest::support::run_command;

/// HOST-EXISTING-208: spawning `lighthouse-tool selftest --real` with a nonexistent
/// `KIMI_CODE_HOME` must leave that directory uncreated (real mode never writes anything).
pub fn host_existing_208(ctx: &mut Ctx) -> (bool, String) {
    let empty_real_home: PathBuf = ctx.home_rel("empty-real-home-must-not-be-created");
    let home_s = empty_real_home.to_string_lossy().to_string();
    let out = run_command(
        &ctx.tool_exe,
        &["selftest", "--real"],
        None,
        &[
            ("KIMI_CODE_HOME", home_s.as_str()),
            ("LIGHTHOUSE_NO_CLIPBOARD", "1"),
        ],
        20_000,
    );
    let status = out
        .as_ref()
        .ok()
        .and_then(|o| o.status)
        .map(|c| c.to_string())
        .unwrap_or_else(|| "null".to_string());
    let err_text = out
        .as_ref()
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    let exists = empty_real_home.exists();
    (!exists, format!("exit={status} exists={exists} {err_text}"))
}

pub fn run(ctx: &mut Ctx) {
    let (ok, detail) = host_existing_208(ctx);
    ctx.check_n(208, ok, detail);
}
