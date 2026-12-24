//! §1 配置与模型上限 (selftest.mjs:340-360, HOST-EXISTING-001..007).

use lh_core::config::Launch;
use lh_core::model_limit::resolve_model_limit;

use crate::selftest::checks::common::{load_cfg, num_str, opt_num_str, write_text};
use crate::selftest::ctx::Ctx;

pub fn run(ctx: &mut Ctx) {
    let cfg = load_cfg(&ctx.paths);
    ctx.check_n(1, cfg.threshold == 0.5, num_str(cfg.threshold));
    ctx.check_n(2, cfg.model_limit.is_none(), opt_num_str(cfg.model_limit));
    ctx.check_n(3, cfg.launch == Launch::None, cfg.launch.as_str());
    ctx.check_n(
        4,
        cfg.reminder_step_pct == 5,
        format!("{}", cfg.reminder_step_pct),
    );

    let r = resolve_model_limit(Some("test/model"), &cfg, &ctx.paths);
    ctx.check_n(
        5,
        r.known && r.limit == Some(100000.0),
        format!("known={} limit={}", r.known, opt_num_str(r.limit)),
    );
    let unknown = resolve_model_limit(Some("no/such-model"), &cfg, &ctx.paths);
    ctx.check_n(
        6,
        !unknown.known && unknown.limit.is_none(),
        format!(
            "known={} limit={}",
            unknown.known,
            opt_num_str(unknown.limit)
        ),
    );

    let config_path = ctx.config_path();
    write_text(
        &config_path,
        "{\"launch\":\"none\",\"threshold\":50,\"governance_enabled\":false,\"trace_enabled\":false,\"continuation_enabled\":false}",
    );
    let c2 = load_cfg(&ctx.paths);
    write_text(
        &config_path,
        "{\"launch\":\"none\",\"governance_enabled\":false,\"trace_enabled\":false,\"continuation_enabled\":false}",
    );
    ctx.check_n(7, c2.threshold == 0.5, num_str(c2.threshold));
}
