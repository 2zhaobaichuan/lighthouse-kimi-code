//! §12 生效、模板与门禁负样本 (selftest.mjs:1177-1308, HOST-EXISTING-153..176;
//! 169/170/171/175 are L08 new coverage).

use std::path::PathBuf;

use lh_core::paths::{
    ARCHIVE_FILENAME, HANDOFF_FILENAME, find_project_root, project_enabled, project_excluded,
};
use lh_core::relay::{RelayPackageInput, build_relay_package, read_relay_context};
use lh_core::workline::is_placeholder;
use lh_core::{acquire_state_lock, load_config, normalize_root, release_state_lock};
use serde_json::{Value, json};

use crate::selftest::checks::common::{
    exists, load_cfg, mk_session, read_text, same_path, set_mtime_secs_ago, write_json, write_text,
};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{
    SESSION_NOGATE, SESSION_SELFTEST, SESSION_UNIQUE, default_goal_archive, default_goal_id,
};
use crate::selftest::support::now_ms;
use crate::selftest::support::wire::{record_switch_call, record_switch_call_at};

pub fn run(ctx: &mut Ctx) {
    let project = ctx.project.clone();
    let empty_project = ctx.empty_project.clone();
    let cfg = load_cfg(&ctx.paths);

    let relay = read_relay_context(&project, None);
    let missing_intent = build_relay_package(&RelayPackageInput {
        cwd: &project,
        handoff_prompt: "继续",
        session_id: SESSION_SELFTEST,
        archive: Some(&relay),
        work_line: Some("production"),
        now_ms: now_ms(),
        ..Default::default()
    });
    ctx.check_n(
        153,
        missing_intent.must_await_user && !missing_intent.handoff_intent_known,
        "",
    );

    let template_project: PathBuf = ctx.home_rel("template-project");
    let _ = std::fs::create_dir_all(&template_project);
    write_text(
        &template_project.join(ARCHIVE_FILENAME),
        crate::init::TEMPLATE,
    );
    let template_project_s = template_project.to_string_lossy().to_string();
    let template_relay = read_relay_context(&template_project_s, None);
    let template_pkg = build_relay_package(&RelayPackageInput {
        cwd: &template_project_s,
        handoff_prompt: "继续",
        session_id: "session_template",
        archive: Some(&template_relay),
        now_ms: now_ms(),
        ..Default::default()
    });
    ctx.check_n(
        154,
        template_relay.work_line.is_none()
            && template_relay.handoff_intent.is_none()
            && template_pkg.must_await_user,
        format!(
            "work_line={:?} intent={:?}",
            template_relay.work_line, template_relay.handoff_intent
        ),
    );
    ctx.check_n(
        155,
        template_relay.capabilities_missing
            && template_relay.user_directives_missing
            && template_pkg.missing,
        "",
    );
    ctx.check_n(
        156,
        is_placeholder(&format!("- 已填内容\n{}\n- ⚠ 待确认", "x".repeat(300))),
        "",
    );

    let nested: PathBuf = PathBuf::from(&project).join("nested").join("work");
    let _ = std::fs::create_dir_all(&nested);
    let nested_s = nested.to_string_lossy().to_string();
    let nested_root = find_project_root(&nested_s);
    let nested_root_ok = nested_root
        .as_ref()
        .map(|r| normalize_root(&r.to_string_lossy()) == normalize_root(&project))
        .unwrap_or(false);
    ctx.check_n(
        157,
        nested_root_ok && project_enabled(&nested_s, &cfg),
        nested_root
            .as_ref()
            .map(|r| r.to_string_lossy().to_string())
            .unwrap_or_else(|| "null".to_string()),
    );

    let empty_root = find_project_root(&empty_project);
    let empty_root_ok = empty_root
        .as_ref()
        .map(|r| normalize_root(&r.to_string_lossy()) == normalize_root(&empty_project))
        .unwrap_or(false);
    ctx.check_n(
        158,
        empty_root_ok && project_enabled(&empty_project, &cfg),
        "",
    );

    let cfg_path = ctx.config_path();
    let cfg_before = read_text(&cfg_path);
    write_text(&cfg_path, "{ broken");
    let config_failed = match load_config(&ctx.paths) {
        Ok(_) => false,
        Err(err) => err.message().contains("配置不可读"),
    };
    write_text(&cfg_path, &cfg_before);
    ctx.check_n(159, config_failed, "");

    let state_path = ctx.state_path();
    let state_before = read_text(&state_path);
    let bak_path = lh_core::with_suffix(&state_path, ".bak");
    let backup_before = if bak_path.exists() {
        Some(std::fs::read(&bak_path).unwrap_or_default())
    } else {
        None
    };
    write_text(&bak_path, &state_before);
    write_text(&state_path, "{ broken");
    let recovered = ctx.load_state();
    ctx.check_n(160, recovered.sessions.contains_key(SESSION_SELFTEST), "");
    write_text(&state_path, &state_before);
    match backup_before {
        None => {
            let _ = std::fs::remove_file(&bak_path);
        }
        Some(bytes) => {
            let _ = std::fs::write(&bak_path, bytes);
        }
    }

    let lock_file = ctx.paths.lock_file.clone();
    write_text(
        &lock_file,
        &json!({"pid": std::process::id(), "owner": "someone-else"}).to_string(),
    );
    set_mtime_secs_ago(&lock_file, 20);
    let stolen = acquire_state_lock(&ctx.paths, 80);
    ctx.check_n(
        161,
        matches!(stolen, Ok(None)) && lock_file.exists(),
        format!("stolen={stolen:?}"),
    );
    release_state_lock(&ctx.paths, "not-the-owner");
    ctx.check_n(162, lock_file.exists(), "");
    let _ = std::fs::remove_file(&lock_file);
    write_text(
        &lock_file,
        &json!({"pid": 99999999, "owner": "dead"}).to_string(),
    );
    set_mtime_secs_ago(&lock_file, 20);
    let owned = acquire_state_lock(&ctx.paths, 200);
    let owned_ok = matches!(&owned, Ok(Some(_)));
    ctx.check_n(163, owned_ok, format!("owned={owned:?}"));
    if let Ok(Some(owner)) = &owned {
        release_state_lock(&ctx.paths, owner);
    }
    ctx.check_n(164, !lock_file.exists(), "");

    write_json(
        &cfg_path,
        &json!({"launch": "none", "relay_require_context": false, "relay_require_work_line": true}),
        false,
    );
    let gate_args = json!({
        "session_id": SESSION_UNIQUE,
        "handoff_prompt": "工作线门禁",
        "dry_run": true,
        "allow_missing_context": true,
    });
    record_switch_call(&ctx.home, SESSION_UNIQUE, &gate_args);
    let gate_run = ctx.mcp(&[crate::selftest::support::tool_call(
        1201,
        "request_window_switch",
        gate_args,
    )]);
    let gate_result = gate_run.tool(1201);
    ctx.check_n(
        165,
        gate_result.is_error && gate_result.text.contains("relay_require_work_line"),
        crate::selftest::checks::common::truncate_chars(&gate_result.text, 200),
    );
    write_text(&cfg_path, &cfg_before);

    let proof_args = json!({
        "session_id": SESSION_UNIQUE,
        "handoff_prompt": "凭据隔离",
        "dry_run": true,
        "allow_missing_context": true,
    });
    record_switch_call(&ctx.home, SESSION_UNIQUE, &proof_args);
    let real_proof_args = json!({
        "session_id": SESSION_UNIQUE,
        "handoff_prompt": "凭据隔离",
        "allow_missing_context": true,
    });
    let proof_run = ctx.mcp(&[crate::selftest::support::tool_call(
        1202,
        "request_window_switch",
        real_proof_args,
    )]);
    let proof_result = proof_run.tool(1202);
    ctx.check_n(
        166,
        proof_result.is_error && proof_result.text.contains("无法从会话记录确认"),
        crate::selftest::checks::common::truncate_chars(&proof_result.text, 180),
    );

    let global_args = json!({
        "session_id": SESSION_NOGATE,
        "handoff_prompt": "无标记项目真实交班",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
        "work_line": "production",
        "handoff_intent": "continue",
        "allow_missing_context": true,
    });
    record_switch_call(&ctx.home, SESSION_NOGATE, &global_args);
    let global_run = ctx.mcp(&[crate::selftest::support::tool_call(
        1203,
        "request_window_switch",
        global_args,
    )]);
    let global_result = global_run.tool(1203);
    let expected_archive = default_goal_archive(&empty_project, &default_goal_id(SESSION_NOGATE));
    let got_archive = global_result
        .json
        .as_ref()
        .and_then(|j| j.get("goal"))
        .and_then(|g| g.get("archive_path"))
        .and_then(Value::as_str)
        .map(str::to_string);
    ctx.check_n(
        167,
        !global_result.is_error
            && got_archive
                .as_deref()
                .map(|a| same_path(a, &expected_archive))
                .unwrap_or(false),
        crate::selftest::checks::common::truncate_chars(&global_result.text, 220),
    );
    ctx.check_n(
        168,
        PathBuf::from(&empty_project)
            .join(".lighthouse")
            .join("relay")
            .exists(),
        "",
    );

    // ---- new coverage: disabled marker ----
    let disabled_project = ctx.home_rel("disabled-project");
    let disabled_nested = disabled_project.join("nested");
    let disabled_session = "session_disabled";
    let _ = std::fs::create_dir_all(disabled_project.join(".lighthouse"));
    let _ = std::fs::create_dir_all(&disabled_nested);
    write_text(&disabled_project.join(".lighthouse").join("disabled"), "");
    let disabled_nested_s = disabled_nested.to_string_lossy().to_string();
    mk_session(&ctx.home, disabled_session, &disabled_nested_s, 60000);
    let (ok, detail) = host_existing_169(ctx);
    ctx.check_n(169, ok, detail);
    let (ok, detail) = host_existing_170(ctx);
    ctx.check_n(170, ok, detail);
    let (ok, detail) = host_existing_171(ctx);
    ctx.check_n(171, ok, detail);
    let disabled_args = json!({
        "session_id": disabled_session,
        "handoff_prompt": "显式停用项目交班",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
        "work_line": "production",
        "handoff_intent": "continue",
        "allow_missing_context": true,
    });
    record_switch_call(&ctx.home, disabled_session, &disabled_args);
    let disabled_run = ctx.mcp(&[crate::selftest::support::tool_call(
        1204,
        "request_window_switch",
        disabled_args,
    )]);
    let disabled_result = disabled_run.tool(1204);
    ctx.check_n(
        172,
        disabled_result.is_error && disabled_result.text.contains("明确排除"),
        crate::selftest::checks::common::truncate_chars(&disabled_result.text, 180),
    );
    ctx.check_n(
        173,
        !disabled_project.join(".lighthouse").join("relay").exists()
            && !disabled_project.join(HANDOFF_FILENAME).exists(),
        "",
    );

    // ---- excluded_paths ----
    let excluded_project = ctx.home_rel("excluded-project");
    let excluded_session = "session_excluded";
    let _ = std::fs::create_dir_all(&excluded_project);
    let excluded_s = excluded_project.to_string_lossy().to_string();
    mk_session(&ctx.home, excluded_session, &excluded_s, 60000);
    write_json(
        &cfg_path,
        &json!({"launch": "none", "excluded_paths": [excluded_s]}),
        false,
    );
    let cfg_ex = load_cfg(&ctx.paths);
    let excluded_hit = project_excluded(&excluded_s, &cfg_ex)
        .map(|p| normalize_root(&p.to_string_lossy()) == normalize_root(&excluded_s))
        .unwrap_or(false);
    ctx.check_n(
        174,
        !project_enabled(&excluded_s, &cfg_ex)
            && excluded_hit
            && project_enabled(&project, &cfg_ex),
        "",
    );
    let (ok, detail) = host_existing_175(ctx);
    ctx.check_n(175, ok, detail);
    write_json(
        &cfg_path,
        &json!({"launch": "none", "excluded_paths": ["relative/path"]}),
        false,
    );
    let invalid_excluded_path = match load_config(&ctx.paths) {
        Ok(_) => false,
        Err(err) => err.message().contains("excluded_paths"),
    };
    ctx.check_n(176, invalid_excluded_path, "");
    write_text(&cfg_path, &cfg_before);
    let _ = (exists, record_switch_call_at);
}

/// HOST-EXISTING-169: `.lighthouse/disabled` overrides the global default and is inherited by
/// subdirectories (`find_project_root` returns None).
pub fn host_existing_169(ctx: &mut Ctx) -> (bool, String) {
    let disabled_project = ctx.home_rel("disabled-project");
    let disabled_nested = disabled_project.join("nested");
    let dp_s = disabled_project.to_string_lossy().to_string();
    let dn_s = disabled_nested.to_string_lossy().to_string();
    let cfg = load_cfg(&ctx.paths);
    let ok = !project_enabled(&dp_s, &cfg)
        && !project_enabled(&dn_s, &cfg)
        && find_project_root(&dn_s).is_none();
    (ok, String::new())
}

/// HOST-EXISTING-170: a disabled project's hook emits no auto-enable injection.
pub fn host_existing_170(ctx: &mut Ctx) -> (bool, String) {
    let hook = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": "session_disabled"}),
    );
    (hook.stdout.trim().is_empty(), hook.stdout.clone())
}

/// HOST-EXISTING-171: a disabled project's Stop hook does not block.
pub fn host_existing_171(ctx: &mut Ctx) -> (bool, String) {
    let stop = ctx.hook("stop", &json!({"session_id": "session_disabled"}));
    (
        stop.status == Some(0),
        format!(
            "exit={}",
            stop.status
                .map(|c| c.to_string())
                .unwrap_or_else(|| "null".into())
        ),
    )
}

/// HOST-EXISTING-175: an `excluded_paths` project's hook emits no auto-enable injection.
pub fn host_existing_175(ctx: &mut Ctx) -> (bool, String) {
    let hook = ctx.hook(
        "user-prompt-submit",
        &json!({"session_id": "session_excluded"}),
    );
    (hook.stdout.trim().is_empty(), hook.stdout.clone())
}
