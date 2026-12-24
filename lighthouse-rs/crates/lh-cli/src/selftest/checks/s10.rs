//! §10 日志轮转与状态备份 (selftest.mjs:1119-1128, HOST-EXISTING-142..143).

use crate::selftest::checks::common::write_text;
use crate::selftest::ctx::Ctx;

pub fn run(ctx: &mut Ctx) {
    let log_file = ctx.home_rel("lighthouse").join("monitor.log");
    write_text(&log_file, &"x".repeat(3 * 1024 * 1024));
    lh_core::log::log(&ctx.paths, "rotation-test");
    let rotated_path = lh_core::with_suffix(&log_file, ".1");
    let rotated = std::fs::metadata(&rotated_path)
        .map(|meta| meta.len() >= 2 * 1024 * 1024)
        .unwrap_or(false);
    ctx.check_n(142, rotated, "");
    ctx.check_n(
        143,
        ctx.home_rel("lighthouse").join("state.json.bak").exists(),
        "",
    );
}
