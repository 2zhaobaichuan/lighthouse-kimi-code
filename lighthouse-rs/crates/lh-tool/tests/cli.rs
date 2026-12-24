//! CLI subcommand tests for `lighthouse-tool` (taskbook §4.2).

mod support;

use std::path::{Path, PathBuf};

use lh_cli::init::TEMPLATE;
use lh_cli::serde_json::Value;
use support::{TestHome, archive_text, file_list, healthy_home, snapshot, write_text};

fn state_json(home: &TestHome) -> Value {
    lh_cli::serde_json::from_str(&home.read("lighthouse/state.json")).expect("state.json json")
}

#[test]
fn dispatch_usage_and_exit_codes() {
    let home = TestHome::new("usage");
    let expected_names = [
        "hook",
        "selftest",
        "status",
        "init",
        "diagnose",
        "audit-no-node",
        "audit-intent-purity",
        "deploy",
        "rollback",
    ];
    for args in [vec![], vec!["--help"], vec!["-h"]] {
        let run = home.run(&args);
        assert_eq!(run.status, 0, "args={args:?} stderr={}", run.stderr);
        for name in expected_names {
            assert!(
                run.stdout.contains(name),
                "usage missing {name}: {}",
                run.stdout
            );
        }
    }
    let run = home.run(&["frobnicate"]);
    assert_eq!(run.status, 2);
    assert!(run.stdout.is_empty());
    assert!(run.stderr.contains("用法"));
    assert!(run.stderr.contains("selftest"));
    assert!(run.stderr.contains("audit-intent-purity"));

    for bad in [
        vec!["status", "--session"],
        vec!["status", "--bogus"],
        vec!["status", "extra"],
        vec!["init", "--goal"],
        vec!["init", "--bogus"],
        vec!["diagnose", "--bogus"],
        vec!["selftest", "--bogus"],
        vec!["selftest", "--worker-increment"],
        vec!["selftest", "--worker-increment", "abc"],
        vec!["audit-no-node"],
        vec!["audit-intent-purity"],
    ] {
        let run = home.run(&bad);
        assert_eq!(
            run.status, 2,
            "args={bad:?} stdout={} stderr={}",
            run.stdout, run.stderr
        );
    }
}

#[test]
fn hook_channel_reaches_lh_hook() {
    let (home, _project, project_s) = healthy_home("hook");
    let payload = lh_cli::serde_json::json!({"session_id": "s1", "cwd": project_s}).to_string();
    let run = home.run_stdin(&["hook", "session-start"], &payload);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let unknown = home.run_stdin(&["hook", "unknown-channel"], "{}");
    assert_eq!(unknown.status, 0, "stderr={}", unknown.stderr);
    assert!(unknown.stdout.is_empty(), "stdout={}", unknown.stdout);
}

#[test]
fn status_json_text_and_errors() {
    let (home, _project, _project_s) = healthy_home("status");
    let run = home.run(&["status", "--json"]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let json: Value = lh_cli::serde_json::from_str(&run.stdout).expect("status json");
    assert_eq!(json["context"]["session_id"], "s1");
    assert!(json["context"]["status"].is_string());
    assert!(json["monitor"].is_object(), "monitor={}", json["monitor"]);
    assert!(json["monitor"].get("log_size").is_some());

    let text = home.run(&["status"]);
    assert_eq!(text.status, 0, "stderr={}", text.stderr);
    for key in ["session_id=s1", "status=", "goal_id=", "log_size="] {
        assert!(
            text.stdout.lines().any(|line| line.starts_with(key)),
            "missing {key} in {}",
            text.stdout
        );
    }

    let explicit = home.run(&["status", "--session", "s1"]);
    assert_eq!(explicit.status, 0);
    assert!(
        explicit.stdout.contains("session_id=s1"),
        "{}",
        explicit.stdout
    );

    let missing = home.run(&["status", "--session", "session_unknown"]);
    assert_eq!(missing.status, 1);
    assert!(
        missing.stderr.contains("不存在"),
        "stderr={}",
        missing.stderr
    );
}

#[test]
fn init_creates_embedded_template_and_never_overwrites() {
    assert!(TEMPLATE.starts_with("# 【灯塔协议】接手必读.md"));
    assert!(
        TEMPLATE.contains("12,000")
            && TEMPLATE.contains("16,000")
            && !TEMPLATE.contains("工作线不是 `production`")
    );
    let (home, project, _project_s) = healthy_home("init");
    let state = state_json(&home);
    let archive_path = state["sessions"]["s1"]["goal_archive"]
        .as_str()
        .expect("goal_archive")
        .to_string();
    let archive = PathBuf::from(&archive_path);
    assert!(!archive.exists(), "archive should not exist before init");

    let first = home.run(&["init"]);
    assert_eq!(first.status, 0, "stderr={}", first.stderr);
    assert!(
        first.stdout.contains("已创建档案："),
        "stdout={}",
        first.stdout
    );
    assert!(
        first.stdout.contains(
            "请补齐「七 本项目所需能力」「八 用户长期指令与阶段目标」「九 当前工作线」。"
        )
    );
    let created = std::fs::read(&archive).expect("archive bytes");
    assert_eq!(
        created,
        TEMPLATE.as_bytes(),
        "archive bytes must equal template"
    );

    let second = home.run(&["init"]);
    assert_eq!(second.status, 0);
    assert!(
        second.stdout.contains("档案已存在，不覆盖："),
        "stdout={}",
        second.stdout
    );
    assert!(
        second.stdout.contains("三节齐备"),
        "stdout={}",
        second.stdout
    );
    assert_eq!(
        std::fs::read(&archive).expect("archive bytes"),
        TEMPLATE.as_bytes()
    );

    // partial archive reports missing sections, never overwrites
    let partial = "# 只有两节\n\n## 七 本项目所需能力\n- Skill: x\n";
    write_text(&archive, partial);
    let third = home.run(&["init"]);
    assert_eq!(third.status, 0);
    assert!(third.stdout.contains("档案已存在"), "{}", third.stdout);
    assert!(
        third.stdout.contains("缺口：用户长期指令与阶段目标"),
        "{}",
        third.stdout
    );
    assert!(
        third.stdout.contains("缺口：当前工作线"),
        "{}",
        third.stdout
    );
    assert_eq!(std::fs::read_to_string(&archive).unwrap(), partial);

    let bad_goal = home.run(&["init", "--goal", "goal_missing"]);
    assert_eq!(bad_goal.status, 1);
    assert!(
        bad_goal.stderr.contains("目标不存在：goal_missing"),
        "stderr={}",
        bad_goal.stderr
    );

    // init must not create .lighthouse/enabled or any extra file outside the archive/parents
    let before_extra = project
        .join(".lighthouse")
        .join("relay")
        .to_string_lossy()
        .to_string();
    assert!(!Path::new(&before_extra).exists());
    let enabled = project.join(".lighthouse").join("enabled");
    assert!(
        !enabled.exists()
            || std::fs::read_to_string(&enabled)
                .unwrap_or_default()
                .is_empty()
    );
}

#[test]
fn init_on_missing_home_creates_nothing() {
    let home = TestHome::new("initmissing");
    let missing = home.path().join("nested").join("home");
    let missing_s = missing.to_string_lossy().to_string();
    assert!(!missing.exists(), "fixture path must not exist before init");
    let run = home.run_env(&["init"], &[("KIMI_CODE_HOME", &missing_s)]);
    assert_eq!(run.status, 1, "stdout={} stderr={}", run.stdout, run.stderr);
    assert!(
        run.stderr.contains("未找到状态文件"),
        "stderr={}",
        run.stderr
    );
    assert!(
        !missing.exists(),
        "init must not create the missing KIMI_CODE_HOME or any directory under it"
    );
    let run_goal = home.run_env(
        &["init", "--goal", "goal_missing"],
        &[("KIMI_CODE_HOME", &missing_s)],
    );
    assert_eq!(run_goal.status, 1);
    assert!(
        run_goal.stderr.contains("未找到状态文件"),
        "stderr={}",
        run_goal.stderr
    );
    assert!(
        !missing.exists(),
        "init --goal must not create anything either"
    );
}

#[test]
fn init_by_goal_flag_uses_goal_archive() {
    let (home, _project, _project_s) = healthy_home("initgoal");
    let state = state_json(&home);
    let archive_path = state["sessions"]["s1"]["goal_archive"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = std::fs::remove_file(&archive_path);
    let run = home.run(&["init", "--goal", "goal_s1"]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    assert!(run.stdout.contains("已创建档案："), "{}", run.stdout);
    assert!(PathBuf::from(&archive_path).is_file());
}

#[test]
fn diagnose_healthy_corrupt_and_read_only() {
    let (home, _project, _project_s) = healthy_home("diag");
    let before = snapshot(home.path());
    let run = home.run(&["diagnose"]);
    assert_eq!(run.status, 0, "stdout={} stderr={}", run.stdout, run.stderr);
    let names = [
        "home",
        "config_toml",
        "config",
        "state",
        "log",
        "lock",
        "server_instances",
    ];
    let mut seen = Vec::new();
    for line in run.stdout.lines() {
        if let Some(rest) = line.strip_prefix("[OK] ") {
            let name = rest.split_whitespace().next().unwrap_or("").to_string();
            seen.push(name);
        }
    }
    assert_eq!(seen, names);
    assert!(
        run.stdout.trim_end().ends_with("diagnose：ok"),
        "{}",
        run.stdout
    );

    let json_run = home.run(&["diagnose", "--json"]);
    assert_eq!(json_run.status, 0);
    let json: Value = lh_cli::serde_json::from_str(&json_run.stdout).expect("diagnose json");
    assert_eq!(json["ok"], true);
    assert_eq!(json["version"], "3.0");
    let checks = json["checks"].as_array().expect("checks");
    assert_eq!(checks.len(), 7);
    let json_names: Vec<&str> = checks
        .iter()
        .map(|c| c["name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(json_names, names);
    assert!(checks.iter().all(|c| c["ok"] == true));
    let state_detail = checks[3]["detail"].as_str().unwrap_or("");
    assert!(state_detail.contains("sessions="), "{state_detail}");
    assert!(state_detail.contains("handoffs="), "{state_detail}");
    assert!(state_detail.contains("version="), "{state_detail}");
    assert_eq!(checks[5]["detail"], "absent");
    assert_eq!(checks[6]["detail"], "0");

    let after = snapshot(home.path());
    assert_eq!(before, after, "diagnose must not create or modify any file");

    // corrupt config.json → exit 1 and config item FAIL
    let bad_cfg_home = TestHome::new("diagbadcfg");
    let (bad_cfg_home, _, _) = {
        drop(bad_cfg_home);
        healthy_home("diagbadcfg")
    };
    bad_cfg_home.write("lighthouse/config.json", "{ broken");
    let run = bad_cfg_home.run(&["diagnose"]);
    assert_eq!(run.status, 1);
    assert!(run.stdout.contains("[OK] state"), "{}", run.stdout);
    assert!(run.stdout.contains("[FAIL] config"), "{}", run.stdout);
    assert!(run.stdout.trim_end().ends_with("diagnose：fail"));
    let json_run = bad_cfg_home.run(&["diagnose", "--json"]);
    assert_eq!(json_run.status, 1);
    let json: Value = lh_cli::serde_json::from_str(&json_run.stdout).expect("json");
    assert_eq!(json["ok"], false);
    let cfg = json["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "config")
        .unwrap();
    assert_eq!(cfg["ok"], false);
    assert!(cfg["detail"].as_str().unwrap().contains("配置不可读"));

    // corrupt state.json and state.json.bak → exit 1 and state item FAIL
    let (bad_state_home, _, _) = healthy_home("diagbadstate");
    bad_state_home.write("lighthouse/state.json", "{ broken");
    write_text(
        &bad_state_home.rel("lighthouse").join("state.json.bak"),
        "{ broken",
    );
    let run = bad_state_home.run(&["diagnose"]);
    assert_eq!(run.status, 1, "stdout={}", run.stdout);
    assert!(run.stdout.contains("[OK] config"), "{}", run.stdout);
    assert!(run.stdout.contains("[FAIL] state"), "{}", run.stdout);
    let json_run = bad_state_home.run(&["diagnose", "--json"]);
    let json: Value = lh_cli::serde_json::from_str(&json_run.stdout).expect("json");
    let st = json["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "state")
        .unwrap();
    assert_eq!(st["ok"], false);
}

#[test]
fn deploy_and_rollback_invalid_args_fail_closed() {
    let home = TestHome::new("deploy");
    let cwd = home.path().join("cwd-sentinel");
    std::fs::create_dir_all(&cwd).expect("cwd");
    write_text(&cwd.join("sentinel.txt"), "do not touch\n");
    let cwd_before = snapshot(&cwd);
    let home_before = file_list(home.path());

    let bad_cases: [&[&str]; 8] = [
        &["deploy"],
        &["deploy", "--from", "a"],
        &["deploy", "--from", "a", "--backup-to", "b", "--bogus", "x"],
        &["deploy", "--from", "--backup-to", "b"],
        &["rollback"],
        &["rollback", "--from"],
        &["rollback", "--from", "a", "--export-dir", "--json"],
        &["rollback", "--from", "a", "extra-pos"],
    ];
    for args in bad_cases {
        let run = home.run_in(&cwd, args);
        assert_eq!(run.status, 2, "args={args:?} stderr={}", run.stderr);
        assert!(run.stdout.is_empty(), "args={args:?} stdout={}", run.stdout);
        assert!(
            !run.stderr.is_empty(),
            "args={args:?} stderr must be non-empty"
        );
        assert!(
            run.stderr.contains("deploy")
                || run.stderr.contains("rollback")
                || run.stderr.contains("用法")
                || run.stderr.contains("usage"),
            "args={args:?} stderr={}",
            run.stderr
        );
    }
    assert_eq!(
        cwd_before,
        snapshot(&cwd),
        "cwd must be untouched by usage errors"
    );
    assert_eq!(
        home_before,
        file_list(home.path()),
        "home must be untouched by usage errors"
    );

    for args in [vec!["deploy", "--help"], vec!["rollback", "--help"]] {
        let run = home.run_in(&cwd, &args);
        assert_eq!(run.status, 0, "args={args:?} stderr={}", run.stderr);
        assert!(run.stderr.is_empty(), "stderr={}", run.stderr);
        assert!(
            run.stdout.contains("deploy") && run.stdout.contains("rollback"),
            "stdout={}",
            run.stdout
        );
        assert!(
            run.stdout.contains("--from") && run.stdout.contains("用法"),
            "stdout={}",
            run.stdout
        );
        assert!(!run.stdout.contains("尚未实现"), "stdout={}", run.stdout);
    }
    assert_eq!(
        cwd_before,
        snapshot(&cwd),
        "cwd must be untouched by --help"
    );
    assert_eq!(
        home_before,
        file_list(home.path()),
        "home must be untouched by --help"
    );

    let missing_from = home.path().join("definitely-missing-from-dir");
    let missing_backup = home.path().join("definitely-missing-backup-dir");
    let mf_s = missing_from.to_string_lossy().to_string();
    let mb_s = missing_backup.to_string_lossy().to_string();
    let preflight_run = home.run_in(
        &cwd,
        &["deploy", "--from", &mf_s, "--backup-to", &mb_s, "--json"],
    );
    assert_eq!(
        preflight_run.status, 1,
        "stdout={} stderr={}",
        preflight_run.stdout, preflight_run.stderr
    );
    let v: Value = lh_cli::serde_json::from_str(&preflight_run.stdout).expect("preflight json");
    assert_eq!(v["ok"], false);
    assert_eq!(v["stage"], "preflight");
    assert_eq!(v["rolled_back"], false);
    assert!(!missing_from.exists());
    assert!(
        !missing_backup.exists(),
        "backup_to must not be created on preflight failure"
    );
    assert!(
        !home.path().join("plugins").exists(),
        "default target must not be created on preflight failure"
    );
    assert_eq!(
        cwd_before,
        snapshot(&cwd),
        "cwd untouched after preflight failure"
    );
    assert_eq!(
        home_before,
        file_list(home.path()),
        "home untouched after preflight failure"
    );
    let _ = archive_text;
}
