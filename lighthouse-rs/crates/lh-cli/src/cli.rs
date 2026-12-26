//! Argv dispatch for `lighthouse-tool` (except `hook`, which `lh-tool` routes to `lh-hook`).

pub const USAGE: &str = "\
lighthouse-tool — 灯塔协议原生命令行

用法：
  lighthouse-tool hook <channel>                               钩子通道（11 通道，含 pre-tool-use 写集/黑名单通道）
  lighthouse-tool selftest [--real] [--keep] [--json]          302 项原生自检（账 A 274 项＋R 账 28 项；临时夹具）；--real 真实环境只读体检（常规 4 项、2–6 项，不跑账 A/R）
  lighthouse-tool status [--session <id>] [--json]             当前会话与监视状态（复用 MCP 工具）
  lighthouse-tool init [--goal <id>]                           按需补建当前目标档案（嵌入模板，从不覆盖）
  lighthouse-tool diagnose [--json]                            只读环境诊断
  lighthouse-tool audit-no-node <plugin-root> [--json]         七项否决式无 Node 审计
  lighthouse-tool audit-intent-purity <crate-path> [--json]    意图纯净红线审计（<crate-path> 传纯逻辑 crate，如 lighthouse-rs/crates/lh-intent；其它 crate 含非纯逻辑导出前缀会按设计非 0）
  lighthouse-tool deploy --from <artifact-dir> --backup-to <dir> [--target <plugin-dir>] [--json]
  lighthouse-tool rollback --from <backup-dir> [--target <plugin-dir>] [--export-dir <dir>] [--json]
";

/// Runs one CLI invocation (arguments after the program name). Returns the process exit code.
pub fn run(args: &[String]) -> i32 {
    let Some(first) = args.first().map(String::as_str) else {
        print!("{USAGE}");
        return 0;
    };
    if first == "--help" || first == "-h" {
        print!("{USAGE}");
        return 0;
    }
    let rest = &args[1..];
    match first {
        "selftest" => crate::selftest::run_cli(rest),
        "status" => crate::status::run(rest),
        "init" => crate::init::run(rest),
        "diagnose" => crate::diagnose::run(rest),
        "audit-no-node" => crate::audit_no_node::run(rest),
        "audit-intent-purity" => crate::audit_intent_purity::run(rest),
        "deploy" => crate::deploy::run_deploy_cli(rest),
        "rollback" => crate::deploy::run_rollback_cli(rest),
        _ => {
            eprint!("{USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_selftest_real_help_matches_real_read_only_inspection() {
        assert!(USAGE.contains("302") && USAGE.contains("274"));
        assert!(USAGE.contains("--real 真实环境只读体检（常规 4 项、2–6 项，不跑账 A/R）"));
        assert!(!USAGE.contains("仅跑账 A"));
        assert!(!USAGE.contains("只读跑账 A"));
        assert!(!USAGE.contains("仅 A 账"));
    }
}
