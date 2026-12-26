//! Process-level selftest e2e tests (S2–S9, S12, F1–F3).

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use lh_cli::selftest::ledger::ledger;
use lh_cli::selftest::r_ledger::r_ledger;
use lh_cli::serde_json::Value;
use support::{TOOL_BIN, TestHome, file_list, healthy_home, write_text};

fn run_tool(args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
    let mut command = Command::new(TOOL_BIN);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    let out = command.output().expect("run lighthouse-tool");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn ledger_ids() -> Vec<String> {
    ledger()
        .expect("ledger")
        .into_iter()
        .map(|r| r.id)
        .collect()
}

fn r_ledger_ids() -> Vec<String> {
    r_ledger()
        .expect("r ledger")
        .into_iter()
        .map(|r| r.id)
        .collect()
}

fn all_pass_ids(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|line| line.strip_prefix("PASS "))
        .map(|rest| rest.split_whitespace().next().unwrap_or("").to_string())
        .collect()
}

fn pass_ids(stdout: &str) -> Vec<String> {
    all_pass_ids(stdout)
        .into_iter()
        .filter(|id| id.starts_with("HOST-EXISTING-"))
        .collect()
}

fn r_pass_ids(stdout: &str) -> Vec<String> {
    all_pass_ids(stdout)
        .into_iter()
        .filter(|id| !id.starts_with("HOST-EXISTING-"))
        .collect()
}

fn tail(text: &str, n: usize) -> String {
    let len = text.chars().count();
    text.chars().skip(len.saturating_sub(n)).collect()
}

fn fail_detail_summary(stdout: &str) -> String {
    if let Ok(value) = lh_cli::serde_json::from_str::<Value>(stdout)
        && let Some(checks) = value.get("checks").and_then(Value::as_array)
    {
        let failed: Vec<String> = checks
            .iter()
            .filter(|c| c.get("ok").and_then(Value::as_bool) != Some(true))
            .map(|c| {
                format!(
                    "{}: {}",
                    c.get("id").and_then(Value::as_str).unwrap_or("?"),
                    c.get("detail").and_then(Value::as_str).unwrap_or("")
                )
            })
            .collect();
        if !failed.is_empty() {
            return failed.join("\n");
        }
    }
    let fails: Vec<&str> = stdout.lines().filter(|l| l.starts_with("FAIL ")).collect();
    if fails.is_empty() {
        format!("no FAIL lines; stdout tail={}", tail(stdout, 2000))
    } else {
        fails.join("\n")
    }
}

#[test]
fn s2_full_selftest_text() {
    let (code, stdout, stderr) = run_tool(&["selftest"], &[]);
    assert_eq!(code, 0, "stderr={stderr}\n{}", fail_detail_summary(&stdout));
    let ids = pass_ids(&stdout);
    assert_eq!(ids.len(), 274, "PASS lines: {}", ids.len());
    assert_eq!(ids, ledger_ids(), "PASS order must equal ledger order");
    let r_ids = r_pass_ids(&stdout);
    assert_eq!(r_ids.len(), 28, "R PASS lines: {}", r_ids.len());
    assert_eq!(
        r_ids,
        r_ledger_ids(),
        "R PASS order must equal R ledger order"
    );
    assert_eq!(all_pass_ids(&stdout).len(), 302);
    assert_eq!(stdout.lines().filter(|l| l.starts_with("FAIL ")).count(), 0);
    assert!(
        stdout.contains("账 A：PASS 274 / FAIL 0"),
        "tail={}",
        tail(&stdout, 300)
    );
    assert!(
        stdout.contains("R 账：PASS 28 / FAIL 0"),
        "tail={}",
        tail(&stdout, 300)
    );
    assert!(
        stdout.contains("结果：PASS 302 / FAIL 0"),
        "tail={}",
        tail(&stdout, 200)
    );
    assert!(stdout.contains("临时目录已清理。"));
    assert!(stdout.contains("== 1. 配置与模型上限 =="));
    assert!(stdout.contains("== 2.4b 子代理终止证据与残留回收 =="));
    assert!(stdout.contains("== 18. API 有效模型、dry-run 预检与失败身份回滚 =="));
    assert!(stdout.contains("== R03 子代理对账加固 =="));
    assert!(stdout.contains("== R09 prompt revision =="));
    assert!(stdout.contains("== STATE-v4 迁移与导出 =="));
}

#[test]
fn s3_full_selftest_json() {
    let (code, stdout, stderr) = run_tool(&["selftest", "--json"], &[]);
    assert_eq!(code, 0, "stderr={stderr}\n{}", fail_detail_summary(&stdout));
    let json: Value =
        lh_cli::serde_json::from_str(&stdout).expect("stdout must be one JSON object");
    assert_eq!(json["mode"], "temp");
    assert_eq!(json["pass"], 302);
    assert_eq!(json["fail"], 0);
    assert_eq!(json["kept"], false);
    assert_eq!(json["ledger_a"]["pass"], 274);
    assert_eq!(json["ledger_a"]["fail"], 0);
    assert_eq!(json["r_ledger"]["pass"], 28);
    assert_eq!(json["r_ledger"]["fail"], 0);
    let checks = json["checks"].as_array().expect("checks array");
    assert_eq!(checks.len(), 302);
    let ids: Vec<String> = checks
        .iter()
        .map(|c| c["id"].as_str().unwrap_or("").to_string())
        .collect();
    let mut expected_ids = ledger_ids();
    expected_ids.extend(r_ledger_ids());
    assert_eq!(ids, expected_ids);
    let a_count = checks.iter().filter(|c| c["ledger"] == "A").count();
    let r_count = checks.iter().filter(|c| c["ledger"] == "R").count();
    assert_eq!((a_count, r_count), (274, 28));
    assert!(checks.iter().all(|c| c["ok"] == true), "some check not ok");
    let tmp_home = json["tmp_home"].as_str().expect("tmp_home path");
    assert!(
        !Path::new(tmp_home).exists(),
        "tmp_home must be cleaned: {tmp_home}"
    );
}

#[test]
fn s4_keep_preserves_directory_text_and_json() {
    let (code, stdout, stderr) = run_tool(&["selftest", "--keep"], &[]);
    assert_eq!(code, 0, "stderr={stderr}\n{}", fail_detail_summary(&stdout));
    let marker = "临时目录保留（--keep）：";
    let kept = stdout
        .lines()
        .find_map(|line| line.strip_prefix(marker))
        .map(str::trim)
        .map(str::to_string)
        .expect("keep line");
    let kept_path = PathBuf::from(&kept);
    assert!(kept_path.exists(), "kept dir missing: {kept}");
    assert!(kept_path.join("lighthouse").join("state.json").is_file());
    let _ = std::fs::remove_dir_all(&kept_path);

    let (code, stdout, stderr) = run_tool(&["selftest", "--keep", "--json"], &[]);
    assert_eq!(code, 0, "stderr={stderr}\n{}", fail_detail_summary(&stdout));
    let json: Value = lh_cli::serde_json::from_str(&stdout).expect("json");
    assert_eq!(json["kept"], true);
    assert_eq!(json["pass"], 302);
    let tmp_home = json["tmp_home"].as_str().expect("tmp_home").to_string();
    assert!(PathBuf::from(&tmp_home).exists(), "kept tmp_home missing");
    assert!(
        PathBuf::from(&tmp_home)
            .join("lighthouse")
            .join("state.json")
            .is_file()
    );
    let _ = std::fs::remove_dir_all(&tmp_home);
}

#[test]
fn s5_concurrent_two_selftests_are_isolated() {
    let spawn = || {
        Command::new(TOOL_BIN)
            .args(["selftest", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn selftest")
    };
    let child_a = spawn();
    let child_b = spawn();
    let out_a = child_a.wait_with_output().expect("wait a");
    let out_b = child_b.wait_with_output().expect("wait b");
    let stdout_a = String::from_utf8_lossy(&out_a.stdout);
    let stdout_b = String::from_utf8_lossy(&out_b.stdout);
    assert_eq!(
        out_a.status.code(),
        Some(0),
        "stderr={}\n{}",
        String::from_utf8_lossy(&out_a.stderr),
        fail_detail_summary(&stdout_a)
    );
    assert_eq!(
        out_b.status.code(),
        Some(0),
        "stderr={}\n{}",
        String::from_utf8_lossy(&out_b.stderr),
        fail_detail_summary(&stdout_b)
    );
    let json_a: Value = lh_cli::serde_json::from_slice(&out_a.stdout).expect("json a");
    let json_b: Value = lh_cli::serde_json::from_slice(&out_b.stdout).expect("json b");
    assert_eq!(json_a["pass"], 302);
    assert_eq!(json_a["fail"], 0);
    assert_eq!(json_a["ledger_a"]["pass"], 274);
    assert_eq!(json_a["r_ledger"]["pass"], 28);
    assert_eq!(json_b["pass"], 302);
    assert_eq!(json_b["fail"], 0);
    assert_eq!(json_b["ledger_a"]["pass"], 274);
    assert_eq!(json_b["r_ledger"]["pass"], 28);
    let tmp_a = json_a["tmp_home"].as_str().expect("tmp_a").to_string();
    let tmp_b = json_b["tmp_home"].as_str().expect("tmp_b").to_string();
    assert_ne!(tmp_a, tmp_b, "tmp_home must differ");
    assert!(!PathBuf::from(&tmp_a).exists(), "tmp_a should be cleaned");
    assert!(!PathBuf::from(&tmp_b).exists(), "tmp_b should be cleaned");
}

#[test]
fn s6_f1_unusable_temp_dir_fails_without_panic() {
    let home = TestHome::new("f1");
    let blocker = home.path().join("temp-blocker-file");
    write_text(&blocker, "not a directory");
    let blocker_s = blocker.to_string_lossy().to_string();
    let home_s = home.s();
    let (code, stdout, stderr) = run_tool(
        &["selftest"],
        &[
            ("KIMI_CODE_HOME", home_s.as_str()),
            ("TEMP", blocker_s.as_str()),
            ("TMP", blocker_s.as_str()),
        ],
    );
    let combined = format!("{stdout}{stderr}");
    assert_eq!(code, 1, "combined={combined}");
    assert!(combined.contains("无法创建临时目录"), "combined={combined}");
    assert!(!combined.contains("panicked at"), "combined={combined}");
}

#[test]
fn s7_temp_mode_never_touches_caller_kimi_code_home() {
    let home = TestHome::new("s7");
    let caller_home = home.path().join("caller-kimi-code-home-must-stay-absent");
    assert!(!caller_home.exists());
    let caller_s = caller_home.to_string_lossy().to_string();
    let (code, stdout, stderr) = run_tool(&["selftest"], &[("KIMI_CODE_HOME", caller_s.as_str())]);
    assert_eq!(code, 0, "stderr={stderr}\n{}", fail_detail_summary(&stdout));
    assert_eq!(pass_ids(&stdout).len(), 274);
    assert_eq!(r_pass_ids(&stdout).len(), 28);
    assert_eq!(all_pass_ids(&stdout).len(), 302);
    assert!(stdout.contains("结果：PASS 302 / FAIL 0"));
    assert!(
        !caller_home.exists(),
        "caller KIMI_CODE_HOME must stay absent"
    );
}

#[test]
fn s8_real_empty_home_fails_and_creates_nothing() {
    let home = TestHome::new("s8");
    let empty_home = home.path().join("empty-real-home-must-not-be-created");
    assert!(!empty_home.exists());
    let empty_s = empty_home.to_string_lossy().to_string();
    let (code, stdout, stderr) = run_tool(
        &["selftest", "--real"],
        &[("KIMI_CODE_HOME", empty_s.as_str())],
    );
    assert_ne!(code, 0, "empty real home must fail");
    assert!(
        !empty_home.exists(),
        "real mode must not create the home dir"
    );
    let combined = format!("{stdout}{stderr}");
    assert!(combined.contains("结果：PASS"), "combined={combined}");
    assert!(combined.contains("FAIL"), "combined={combined}");
    assert!(
        stdout.contains("FAIL  KIMI_CODE_HOME 可读"),
        "stdout={stdout}"
    );
    assert!(stdout.contains("FAIL  config.toml 可读"), "stdout={stdout}");
}

#[test]
fn s9_real_healthy_fixture_pass_and_read_only() {
    let (home, _project, _project_s) = healthy_home("s9");
    // real mode also checks config.toml exists; healthy_home wrote it.
    let before_files = file_list(home.path());
    let state_before =
        std::fs::read(home.path().join("lighthouse").join("state.json")).expect("state bytes");
    let home_s = home.s();
    let (code, stdout, stderr) = run_tool(
        &["selftest", "--real", "--json"],
        &[("KIMI_CODE_HOME", home_s.as_str())],
    );
    assert_eq!(code, 0, "stderr={stderr} stdout={stdout}");
    let json: Value = lh_cli::serde_json::from_str(&stdout).expect("json");
    assert_eq!(json["mode"], "real");
    assert_eq!(json["fail"], 0);
    assert!(
        json["pass"].as_u64().unwrap_or(0) >= 4,
        "pass={}",
        json["pass"]
    );
    let names: Vec<&str> = json["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .map(|c| c["name"].as_str().unwrap_or(""))
        .collect();
    for expected in [
        "KIMI_CODE_HOME 可读",
        "config.toml 可读",
        "当前会话可测量",
        "当前会话 cwd 可解析",
    ] {
        assert!(
            names.contains(&expected),
            "missing check {expected}: {names:?}"
        );
    }
    let after_files = file_list(home.path());
    let state_after =
        std::fs::read(home.path().join("lighthouse").join("state.json")).expect("state bytes");
    assert_eq!(before_files, after_files, "real mode must not change files");
    assert_eq!(
        state_before, state_after,
        "state.json bytes must be unchanged"
    );

    // text mode prints human lines and exits 0 on the same fixture
    let (code, stdout, _) = run_tool(
        &["selftest", "--real"],
        &[("KIMI_CODE_HOME", home_s.as_str())],
    );
    assert_eq!(code, 0);
    assert!(stdout.contains("== 真实环境只读检查 =="), "{stdout}");
    assert!(stdout.contains("PASS  当前会话可测量"), "{stdout}");
    assert!(stdout.contains("结果：PASS 4 / FAIL 0"), "{stdout}");
    assert!(stdout.contains("config = "), "{stdout}");
    assert!(stdout.contains("state  = "), "{stdout}");
    assert!(stdout.contains("measured= "), "{stdout}");
    assert!(stdout.contains("relay  = "), "{stdout}");
    assert!(stdout.contains("fresh server instances = 0"), "{stdout}");
    assert!(stdout.contains("monitor.log size = "), "{stdout}");
}

#[test]
fn s12_worker_increment_via_cli() {
    let home = TestHome::new("s12");
    home.write(
        "lighthouse/state.json",
        "{\"version\":3,\"current\":null,\"sessions\":{},\"goals\":{},\"handoffs\":[]}",
    );
    let home_s = home.s();
    let (code, stdout, stderr) = run_tool(
        &["selftest", "--worker-increment", "5"],
        &[("KIMI_CODE_HOME", home_s.as_str())],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    let state: Value =
        lh_cli::serde_json::from_str(&home.read("lighthouse/state.json")).expect("state json");
    assert_eq!(state["test_counter"], 5, "state={state}");
    let (code, _, _) = run_tool(
        &["selftest", "--worker-increment", "2"],
        &[("KIMI_CODE_HOME", home_s.as_str())],
    );
    assert_eq!(code, 0);
    let state: Value =
        lh_cli::serde_json::from_str(&home.read("lighthouse/state.json")).expect("state json");
    assert_eq!(state["test_counter"], 7, "state={state}");
}

#[test]
fn f1_temp_blocker_child_via_tmp_only() {
    // Also verify with only TMP/TEMP pointing at a file while KIMI_CODE_HOME is a normal home.
    let home = TestHome::new("f1b");
    let blocker = home.path().join("blocker");
    write_text(&blocker, "file");
    let blocker_s = blocker.to_string_lossy().to_string();
    let (code, stdout, stderr) = run_tool(
        &["selftest"],
        &[("TMP", blocker_s.as_str()), ("TEMP", blocker_s.as_str())],
    );
    let combined = format!("{stdout}{stderr}");
    assert_eq!(code, 1, "combined={combined}");
    assert!(combined.contains("无法创建临时目录"), "combined={combined}");
}
