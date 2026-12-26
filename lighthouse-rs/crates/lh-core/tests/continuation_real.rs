mod l06_support;
mod l07_support;
mod l14_support;

use std::path::{Path, PathBuf};

use l06_support::{add_registered_session, append_tool_call, append_user_prompt, mk_session};
use l07_support::FakeRunner;
use lh_core::continuation::tool_record_continuation_directive;
use lh_core::process::Platform;
use lh_core::state_v4::sha256_hex;
use lh_core::tools::{SwitchRuntime, tool_request_window_switch_with};
use lh_core::{Paths, load_state};
use serde_json::{Value, json};

fn fixture_archive_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("lighthouse-rs root")
        .join("crates/lh-core/tests/fixtures/archive-template.md")
}
const L14E_REAL_CHAINS: &str = "target/l14e-real-chains-evidence";

fn write_evidence(name: &str, content: &[u8]) {
    if std::env::var("L14_WRITE_EVIDENCE").as_deref() != Ok("1") {
        return;
    }
    let dir = Path::new(L14E_REAL_CHAINS);
    std::fs::create_dir_all(dir).expect("create real-chains evidence dir");
    std::fs::write(dir.join(name), content).expect("write real-chains evidence file");
}

fn write_evidence_json(name: &str, v: &Value) {
    let text = format!("{}\n", serde_json::to_string_pretty(v).unwrap());
    write_evidence(name, text.as_bytes());
}

#[test]
fn l14_real_1_real_archive_chain_and_zero_pollution() {
    let src_path = fixture_archive_path();
    let fixture_path_str = src_path.to_string_lossy().to_string();
    assert!(
        src_path.is_file(),
        "frozen fixture archive must exist: {fixture_path_str}"
    );
    let src_bytes = std::fs::read(&src_path).expect("read frozen fixture archive (read-only)");
    assert!(
        src_bytes.len() > 500,
        "source archive should be non-trivial"
    );
    let src_sha_before = sha256_hex(&src_bytes);

    // Temp home + temp project; copy real archive bytes verbatim into temp project goal archive.
    let fx = l06_support::L06Fixture::new("l14-real1");
    let temp_proj = fx.project.clone();
    let temp_archive = lh_core::default_goal_archive(&temp_proj, "goal_l14_real")
        .unwrap()
        .to_string_lossy()
        .to_string();
    let temp_archive_path = PathBuf::from(&temp_archive);
    std::fs::create_dir_all(temp_archive_path.parent().unwrap()).unwrap();
    std::fs::write(&temp_archive_path, &src_bytes).unwrap();
    let temp_archive_sha = sha256_hex(&std::fs::read(&temp_archive_path).unwrap());
    assert_eq!(
        temp_archive_sha, src_sha_before,
        "temp archive is byte-identical copy"
    );

    let sid = "session_l14_real_main";
    let gid = "goal_l14_real";
    mk_session(&fx.home, sid, &temp_proj, Some(1000));
    add_registered_session(&fx.home, sid, &temp_proj);
    fx.home.update_state_json(|s| {
        if let Some(sessions) = s["sessions"].as_object_mut()
            && let Some(sess) = sessions.get_mut(sid).and_then(Value::as_object_mut)
        {
            sess.insert("goal_id".into(), json!(gid));
            sess.insert("goal_archive".into(), json!(temp_archive));
        }
        s["goals"][gid] = json!({
            "id": gid,
            "project_root": temp_proj,
            "archive_path": temp_archive,
            "title": "L14 真实档案链测试目标",
            "objective": "验证真实目标档案副本上的持续指令续行",
            "status": "active",
            "created_at": 1_700_000_000_000i64,
            "updated_at": 1_700_000_000_000i64
        });
        s["current"] = json!(sid);
    });
    // Orthogonal R13 module B isolation: this test verifies real archive/continuation chain and zero pollution.
    fx.home
        .write_config(&json!({"launch": "none", "boss_requirement_guard": false}));
    let paths: Paths = fx.paths();

    // Step 1: grant via main caller.
    let quote =
        "一直推进直到本次额度耗尽或意外中断；中断后下一窗口直接按【下一步】继续，无需用户确认";
    let grant_args = json!({
        "session_id": sid,
        "goal_id": gid,
        "action": "grant",
        "mode": "until_done",
        "scope": ["toolchain", "maintenance"],
        "stop_conditions": ["goal_complete", "quota_exhausted", "user_revoke"],
        "source_quote": quote,
    });
    append_user_prompt(&fx.home, sid, quote);
    append_tool_call(
        &fx.home,
        sid,
        "record_continuation_directive",
        &grant_args,
        "main",
    );
    let grant_out = tool_record_continuation_directive(&paths, &grant_args).unwrap();
    assert_eq!(grant_out["ok"], json!(true), "{grant_out}");
    assert_eq!(grant_out["status"], json!("active"));
    let directive_id = grant_out["directive_id"].as_str().unwrap().to_string();

    // Step 2: formal non-dry-run switch with explicit work_line toolchain and ordinary user_directives.
    let switch_args = json!({
        "session_id": sid,
        "handoff_prompt": "当前进度：已完成真实档案隔离环境 grant 与阶段产物落盘。\n下一步：继续执行工具链验证链路的下一步检查与证据核对。",
        "work_line": "toolchain",
        "handoff_intent": "continue",
        "user_directives": "- 本轮普通交接说明：接着核对验证产物清单。",
        "required_capabilities": "- Skill: test-skill",
        "dry_run": false,
    });
    append_tool_call(&fx.home, sid, "request_window_switch", &switch_args, "main");
    // Note: CallerMatcher::Switch matches exact full name or host truncated hash segment.
    let runner = FakeRunner::new(vec![]);
    let runtime = SwitchRuntime {
        platform: Platform::current(),
        runner: &runner,
        clip_command: "clip.exe",
        clipboard_disabled: true,
    };
    let switch_out = tool_request_window_switch_with(&paths, &switch_args, &runtime).unwrap();
    assert_eq!(switch_out["ok"], json!(true), "{switch_out}");
    assert_eq!(switch_out["dry_run"], json!(false));
    assert_eq!(switch_out["resume_decision"]["proceed"], json!(true));
    assert_eq!(switch_out["resume_decision"]["basis"], json!("directive"));
    assert_eq!(
        switch_out["resume_decision"]["directive_id"],
        json!(directive_id)
    );
    assert_eq!(switch_out["resume_decision"]["source_quote"], json!(quote));
    assert_eq!(switch_out["resume_decision"]["user_quote"], Value::Null);
    assert_eq!(
        switch_out["relay_package"]["resume_decision"],
        switch_out["resume_decision"]
    );

    let handoff_file = PathBuf::from(switch_out["handoff_file"].as_str().unwrap());
    assert!(
        handoff_file.starts_with(&temp_proj),
        "handoff file inside temp project"
    );
    let handoff_text = std::fs::read_to_string(&handoff_file).unwrap();
    for token in [
        "proceed=true",
        "basis=directive",
        directive_id.as_str(),
        quote,
        "按「五、上一窗口交接」的下一步直接开工，不询问用户",
    ] {
        assert!(handoff_text.contains(token), "handoff file missing {token}");
    }
    assert!(!handoff_text.contains("不得自行开工项目生产"));
    assert!(runner.calls().is_empty());

    // Extract「〇」through「一、」prefix and item 0 for simulated new-window first message excerpt.
    let s0 = handoff_text.find("〇、本轮工作线与接管意图").unwrap_or(0);
    let s1 = handoff_text.find("一、本项目所需能力").unwrap();
    let item0_line = handoff_text
        .split('\n')
        .find(|l| l.starts_with("0. **复工判定（先做这一条）**："))
        .unwrap_or("");
    let first_message_excerpt = format!(
        "{}\n\n模拟新窗口首条确认第 0 条：\n{}\n",
        &handoff_text[s0..s1],
        item0_line
    );
    for token in [
        "proceed=true",
        "basis=directive",
        directive_id.as_str(),
        quote,
    ] {
        assert!(first_message_excerpt.contains(token));
    }

    // Step 3: revoke and run next switch (dry_run:true to avoid R06 head/unconsumed-file gate).
    let rev_args = json!({
        "session_id": sid,
        "goal_id": gid,
        "action": "revoke",
        "source_quote": "用户新指令：先问我再继续"
    });
    append_user_prompt(&fx.home, sid, "用户新指令：先问我再继续");
    append_tool_call(
        &fx.home,
        sid,
        "record_continuation_directive",
        &rev_args,
        "main",
    );
    let rev_out = tool_record_continuation_directive(&paths, &rev_args).unwrap();
    assert_eq!(rev_out["ok"], json!(true), "{rev_out}");
    assert_eq!(rev_out["status"], json!("revoked"));

    // First formal handoff marked source session handed_off; simulate user speaking again to revive
    // session to active in temp state (documented below), continuation field itself is untouched.
    fx.home.update_state_json(|s| {
        s["sessions"][sid]["status"] = json!("active");
    });
    // Move away the unconsumed temp handoff file (switch.rs checks consume_exists before dry_run).
    let consumed_archive = handoff_file.with_file_name("已消费归档-第一次交接.md");
    std::fs::rename(&handoff_file, &consumed_archive).expect("archive temp consume file");
    assert!(!handoff_file.exists());
    let mut switch_args_after_revoke = switch_args.clone();
    switch_args_after_revoke["dry_run"] = json!(true);
    switch_args_after_revoke["handoff_prompt"] =
        json!("当前进度：已完成持续指令撤销留痕。\n下一步：等待用户确认后再继续验证。");
    append_tool_call(
        &fx.home,
        sid,
        "request_window_switch",
        &switch_args_after_revoke,
        "main",
    );
    let switch_after_revoke =
        tool_request_window_switch_with(&paths, &switch_args_after_revoke, &runtime).unwrap();
    assert_eq!(
        switch_after_revoke["resume_decision"]["proceed"],
        json!(false)
    );
    assert_eq!(
        switch_after_revoke["resume_decision"]["basis"],
        json!("default_ask")
    );
    assert_eq!(
        switch_after_revoke["resume_decision"]["directive_id"],
        Value::Null
    );
    assert_eq!(
        load_state(&paths).unwrap().goals[gid]
            .get("continuation")
            .unwrap()["status"],
        json!("revoked")
    );

    // Step 4: real source archive sha unchanged (read-only throughout).
    let src_sha_after = sha256_hex(&std::fs::read(&src_path).unwrap());
    assert_eq!(
        src_sha_after, src_sha_before,
        "real source archive sha unchanged"
    );

    write_evidence_json("real1-grant-input.json", &grant_args);
    write_evidence_json("real1-grant-output.json", &grant_out);
    write_evidence_json("real1-switch-input.json", &switch_args);
    write_evidence_json("real1-switch-output.json", &switch_out);
    write_evidence("real1-handoff-file.md", handoff_text.as_bytes());
    write_evidence(
        "real1-first-message-section.txt",
        first_message_excerpt.as_bytes(),
    );
    write_evidence_json(
        "real1-revoke-and-second-switch.json",
        &json!({
            "revoke_input": rev_args,
            "revoke_output": rev_out,
            "second_switch_mode": "将 temp 项目内首次交接文件改名为 已消费归档-第一次交接.md（模拟已消费），并将 temp state 源会话 status 由 handed_off 模拟用户回话复活为 active（仅改 session.status，不改 continuation），再以 dry_run:true 调 switch（避开 R06 head 前置校验；同进程实时重读 state）",
            "second_switch_input": switch_args_after_revoke,
            "second_switch_resume_decision": switch_after_revoke["resume_decision"],
        }),
    );
    write_evidence_json(
        "real1-source-archive-sha.json",
        &json!({
            "source_archive_path": fixture_path_str,
            "sha_before": src_sha_before,
            "sha_after": src_sha_after,
            "unchanged": src_sha_before == src_sha_after,
            "temp_archive_sha256": temp_archive_sha,
            "temp_copy_byte_identical": true,
        }),
    );
    write_evidence_json(
        "real1-goal-state-mapping.json",
        &json!({
            "session_id": sid,
            "goal_id": gid,
            "temp_home_root_note": "所有 Paths 均来自测试 TempHome（系统临时目录），进程内未写真实 ~/.kimi-code 或真实项目 .lighthouse",
            "real_source_archive_readonly": fixture_path_str,
            "temp_project_root": temp_proj,
            "temp_archive_path_verbatim_copy": temp_archive,
            "archive_content_mode": "仓内冻结真实目标档案快照逐字节原样复制（测试不依赖外部活体档案）",
            "pkg_work_line_source": "request_window_switch 显式入参 work_line=\"toolchain\"（handoff_intent 显式入参 \"continue\"）",
            "user_directives_input": switch_args["user_directives"],
            "directive_id": directive_id,
        }),
    );
}
