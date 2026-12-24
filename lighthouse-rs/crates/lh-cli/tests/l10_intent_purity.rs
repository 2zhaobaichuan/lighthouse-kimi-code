//! L10: `audit-intent-purity` over the real `lh-intent` crate plus a negative self-check that
//! the auditor is not always green.

use std::path::PathBuf;
use std::process::Command;

use lh_cli::audit_intent_purity::audit_intent_purity;

fn lh_intent_root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().expect("crates dir").join("lh-intent")
}

fn tool_exe() -> PathBuf {
    lh_cli::selftest::support::resolve_tool_exe().expect("lighthouse-tool binary must be built")
}

fn run_cli(args: &[&str]) -> (i32, String, String) {
    let home = std::env::temp_dir().join(format!(
        "lh-l10-cli-home-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&home);
    let out = Command::new(tool_exe())
        .args(args)
        .env("KIMI_CODE_HOME", &home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .output()
        .expect("run lighthouse-tool");
    let _ = std::fs::remove_dir_all(&home);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn lh_intent_passes_audit_intent_purity() {
    let root = lh_intent_root();
    assert!(
        root.join("src").is_dir(),
        "lh-intent crate must exist at {root:?}"
    );
    let report = audit_intent_purity(&root);
    assert!(report.ok, "violations={:?}", report.violations);
    assert!(report.files_scanned >= 1);
    assert!(report.pub_fns > 0, "pub_fns={}", report.pub_fns);
    assert!(report.violations.is_empty());

    let root_s = root.to_string_lossy().to_string();
    let (code, stdout, stderr) = run_cli(&["audit-intent-purity", &root_s]);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("通过（扫描"), "stdout={stdout}");
    assert!(stdout.contains("个 pub fn"), "stdout={stdout}");
    let (code, json_stdout, _) = run_cli(&["audit-intent-purity", &root_s, "--json"]);
    assert_eq!(code, 0);
    let json: serde_json::Value = serde_json::from_str(&json_stdout).expect("json");
    assert_eq!(json["ok"], true);
    assert_eq!(json["files_scanned"], report.files_scanned as u64);
    assert_eq!(json["pub_fns"], report.pub_fns as u64);
    assert_eq!(json["violations"].as_array().map(Vec::len), Some(0));
}

#[test]
fn audit_intent_purity_negative_sample_is_not_always_green() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root =
        std::env::temp_dir().join(format!("lh-l10-intent-bad-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src").join("lib.rs"),
        "pub fn helper() {}\nfn bad(s: &str) -> bool { s.contains(\"不要\") }\nfn x() { let _ = score(input); }\n",
    )
    .unwrap();
    let report = audit_intent_purity(&root);
    assert!(!report.ok, "bad sample must fail the audit");
    let kinds: Vec<&str> = report.violations.iter().map(|v| v.kind).collect();
    assert!(kinds.contains(&"pub_fn_prefix"), "{kinds:?}");
    assert!(kinds.contains(&"cn_contains"), "{kinds:?}");
    assert!(kinds.contains(&"forbidden_call"), "{kinds:?}");
    let (code, stdout, _) = run_cli(&["audit-intent-purity", &root.to_string_lossy()]);
    assert_eq!(code, 1);
    assert!(stdout.contains("命中"), "stdout={stdout}");
    let _ = std::fs::remove_dir_all(&root);
}
