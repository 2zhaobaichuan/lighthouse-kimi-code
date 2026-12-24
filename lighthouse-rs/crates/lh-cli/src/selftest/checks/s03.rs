//! §3 接力包与能力清单 (selftest.mjs:398-458, HOST-EXISTING-014..030).

use lh_core::capabilities::list_available_capabilities;
use lh_core::goal::goal_for_session;
use lh_core::relay::{RelayPackageInput, build_relay_package, read_relay_context};
use serde_json::{Value, json};

use crate::selftest::checks::common::{archive_in, load_cfg, truncate_chars};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{SESSION_NOGATE, SESSION_SELFTEST};
use crate::selftest::support::now_ms;

pub fn run(ctx: &mut Ctx) {
    let _cfg = load_cfg(&ctx.paths);
    let relay = read_relay_context(&ctx.project, None);
    ctx.check_n(14, relay.archive_exists, "");
    ctx.check_n(
        15,
        relay.capabilities.contains("test-skill") && !relay.capabilities_missing,
        relay
            .capabilities
            .split('\n')
            .next()
            .unwrap_or("")
            .to_string(),
    );
    ctx.check_n(
        16,
        relay.user_directives.contains("第一阶段") && !relay.user_directives_missing,
        "",
    );
    ctx.check_n(17, relay.next_steps.contains("完成 B"), "");

    let state = ctx.load_state();
    let goal = goal_for_session(&state, SESSION_SELFTEST);
    let expected_archive = archive_in(&ctx.project);
    ctx.check_n(
        18,
        goal.archive_path() == Some(expected_archive.as_str()),
        goal.archive_path().unwrap_or("null").to_string(),
    );

    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &ctx.project,
        handoff_prompt: "继续 B",
        session_id: SESSION_SELFTEST,
        archive: Some(&relay),
        now_ms: now_ms(),
        ..Default::default()
    });
    ctx.check_n(
        19,
        pkg.block.contains("test-skill") && pkg.block.contains("test-mcp"),
        "",
    );
    ctx.check_n(
        20,
        pkg.block.contains("第一阶段") && pkg.block.contains("每卷写完暂停"),
        "",
    );
    ctx.check_n(21, !pkg.missing, pkg.warnings.join("；"));

    let empty = read_relay_context(&ctx.empty_project, None);
    let pkg2 = build_relay_package(&RelayPackageInput {
        cwd: &ctx.empty_project,
        handoff_prompt: "继续",
        session_id: SESSION_NOGATE,
        archive: Some(&empty),
        now_ms: now_ms(),
        ..Default::default()
    });
    ctx.check_n(
        22,
        pkg2.missing && pkg2.work_line_missing && pkg2.warnings.len() == 4,
        pkg2.warnings.join("；"),
    );

    let pkg_tool = build_relay_package(&RelayPackageInput {
        cwd: &ctx.project,
        handoff_prompt: "技能改完了，等用户下一步",
        session_id: SESSION_SELFTEST,
        archive: Some(&relay),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        changed_scope: Some("技能本体，项目文件零改动"),
        next_action: Some("向用户汇报技能改进情况，并问还有没有其他需求"),
        do_not: Some(&json!(["不得执行小说项目生产", "不得按档案下一步顺推"])),
        now_ms: now_ms(),
        ..Default::default()
    });
    ctx.check_n(
        23,
        pkg_tool.block.contains("工作线：toolchain"),
        truncate_chars(&pkg_tool.block, 300),
    );
    ctx.check_n(
        24,
        pkg_tool.must_await_user && pkg_tool.block.contains("不得自行开工项目生产"),
        "",
    );
    ctx.check_n(
        25,
        pkg_tool.block.contains("项目文件零改动")
            && pkg_tool.block.contains("还有没有其他需求")
            && pkg_tool.block.contains("不得执行小说项目生产"),
        "",
    );

    let pkg_prod = build_relay_package(&RelayPackageInput {
        cwd: &ctx.project,
        handoff_prompt: "继续写第 5 章",
        session_id: SESSION_SELFTEST,
        archive: Some(&relay),
        work_line: Some("production"),
        handoff_intent: Some("continue"),
        now_ms: now_ms(),
        ..Default::default()
    });
    ctx.check_n(
        26,
        !pkg_prod.must_await_user
            && pkg_prod
                .block
                .contains("可按交接词的「下一步」继续项目生产"),
        "",
    );

    let pkg_unknown = build_relay_package(&RelayPackageInput {
        cwd: &ctx.project,
        handoff_prompt: "继续",
        session_id: SESSION_SELFTEST,
        archive: Some(&relay),
        now_ms: now_ms(),
        ..Default::default()
    });
    ctx.check_n(
        27,
        pkg_unknown.work_line_missing
            && pkg_unknown.must_await_user
            && pkg_unknown.block.contains("未声明"),
        "",
    );

    let avail: Value = list_available_capabilities(&ctx.paths, &ctx.project);
    let mcp_servers = avail
        .get("mcp_servers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_test_mcp = mcp_servers
        .iter()
        .any(|x| x.get("name").and_then(Value::as_str) == Some("test-mcp"));
    let has_lighthouse = mcp_servers.iter().any(|x| {
        x.get("name")
            .and_then(Value::as_str)
            .map(|name| name.to_lowercase().contains("lighthouse"))
            .unwrap_or(false)
    });
    ctx.check_n(
        28,
        has_test_mcp && !has_lighthouse,
        Value::Array(mcp_servers.clone()).to_string(),
    );

    let skills = avail
        .get("skills")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let skill_names: Vec<String> = skills
        .iter()
        .filter_map(|x| x.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    ctx.check_n(
        29,
        skill_names.iter().any(|n| n == "test-skill")
            && skill_names.iter().any(|n| n == "test-skill2"),
        format!("{skill_names:?}"),
    );

    let plugins = avail
        .get("plugins")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    ctx.check_n(
        30,
        plugins
            .iter()
            .any(|x| x.get("name").and_then(Value::as_str) == Some("test-plugin")),
        "",
    );
}
