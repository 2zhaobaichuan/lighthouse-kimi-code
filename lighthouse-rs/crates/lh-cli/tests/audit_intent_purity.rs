//! `audit-intent-purity` tests: compliant fixture, each violation kind, allowed prefixes,
//! non-false-positives, raw-text comment scan, missing crate path exit 2.

use std::path::{Path, PathBuf};
use std::process::Command;

use lh_cli::audit_intent_purity::audit_intent_purity;

struct TempCrate {
    root: PathBuf,
}

impl TempCrate {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "lh-l08-intent-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("src")).expect("create temp crate");
        Self { root }
    }

    fn with(tag: &str, files: &[(&str, &str)]) -> Self {
        let tc = Self::new(tag);
        for (rel, content) in files {
            let path = tc.root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parent");
            }
            std::fs::write(path, content).expect("write source");
        }
        tc
    }
}

impl Drop for TempCrate {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn tool_exe() -> PathBuf {
    lh_cli::selftest::support::resolve_tool_exe().expect("lighthouse-tool binary must be built")
}

fn run_cli(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(tool_exe())
        .args(args)
        .output()
        .expect("run lighthouse-tool");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn kinds_of(root: &Path) -> Vec<&'static str> {
    let report = audit_intent_purity(root);
    report.violations.iter().map(|v| v.kind).collect()
}

const CLEAN: &str = r#"
pub fn normalize_path() {}
pub fn check_gate() {}
pub fn count_x() {}
pub fn detect_cycle() {}
pub fn path_prefix_a() {}
pub fn validate_b() {}
fn helper() {}
pub(crate) fn crate_visible() {}
"#;

#[test]
fn compliant_crate_passes_and_counts() {
    let tc = TempCrate::with(
        "clean",
        &[
            ("src/lib.rs", CLEAN),
            (
                "src/sub/mod.rs",
                "pub fn normalize_more() {}\nfn my_score(x: i32) -> i32 { x }\nfn reclassify() {}\n",
            ),
        ],
    );
    let report = audit_intent_purity(&tc.root);
    assert!(report.ok, "violations={:?}", report.violations);
    assert_eq!(report.files_scanned, 2);
    assert_eq!(report.pub_fns, 7);
    let (code, stdout, stderr) = run_cli(&["audit-intent-purity", &tc.root.to_string_lossy()]);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("通过（扫描 2 个文件，7 个 pub fn）"),
        "stdout={stdout}"
    );
    let (code, stdout, _) = run_cli(&["audit-intent-purity", &tc.root.to_string_lossy(), "--json"]);
    assert_eq!(code, 0);
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(json["ok"], true);
    assert_eq!(json["files_scanned"], 2);
    assert_eq!(json["pub_fns"], 7);
    assert_eq!(json["violations"].as_array().map(Vec::len), Some(0));
}

#[test]
fn cn_contains_violations() {
    for (tag, src) in [
        ("dq", "fn a(s: &str) -> bool { s.contains(\"不要\") }\n"),
        ("sq", "fn a(s: &str) -> bool { s.contains('别') }\n"),
        (
            "other",
            "fn a() -> bool { text.contains(&String::from(\"不要\")) }\n",
        ),
    ] {
        let tc = TempCrate::with(tag, &[("src/lib.rs", src)]);
        let report = audit_intent_purity(&tc.root);
        assert!(!report.ok, "{tag}");
        assert!(
            report.violations.iter().any(|v| v.kind == "cn_contains"),
            "{tag}: {:?}",
            report.violations
        );
        let (code, stdout, _) =
            run_cli(&["audit-intent-purity", &tc.root.to_string_lossy(), "--json"]);
        assert_eq!(code, 1, "{tag}");
        let json: serde_json::Value = serde_json::from_str(&stdout).expect("json");
        assert_eq!(json["ok"], false);
        assert!(
            json["violations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["kind"] == "cn_contains")
        );
    }
    // contains("可以") is not a violation
    let tc = TempCrate::with(
        "ok",
        &[(
            "src/lib.rs",
            "fn a(s: &str) -> bool { s.contains(\"可以\") }\n",
        )],
    );
    assert!(audit_intent_purity(&tc.root).ok);
}

#[test]
fn nl_regex_violations() {
    for (tag, src) in [
        ("regex", "fn a() { let r = Regex::new(\"x\"); }\n"),
        ("builder", "fn a() { let r = RegexBuilder::new(); }\n"),
        ("path", "fn a() { let r = regex::Regex::new(\"x\"); }\n"),
        ("is_match", "fn a() { r.is_match(\"x\"); }\n"),
    ] {
        let tc = TempCrate::with(tag, &[("src/lib.rs", src)]);
        let report = audit_intent_purity(&tc.root);
        assert!(!report.ok, "{tag}");
        assert!(
            report.violations.iter().any(|v| v.kind == "nl_regex"),
            "{tag}: {:?}",
            report.violations
        );
    }
}

#[test]
fn forbidden_call_violations_and_boundaries() {
    for (tag, src) in [
        ("score", "fn a() { let x = score(input); }\n"),
        ("classify", "fn a() { classify(input); }\n"),
        ("intent_of", "fn a() { let y = intent_of(input); }\n"),
    ] {
        let tc = TempCrate::with(tag, &[("src/lib.rs", src)]);
        let report = audit_intent_purity(&tc.root);
        assert!(!report.ok, "{tag}");
        assert!(
            report.violations.iter().any(|v| v.kind == "forbidden_call"),
            "{tag}: {:?}",
            report.violations
        );
    }
    let tc = TempCrate::with(
        "boundary",
        &[(
            "src/lib.rs",
            "fn my_score(x: i32) -> i32 { x }\nfn reclassify() {}\nfn un_score() {}\n",
        )],
    );
    let report = audit_intent_purity(&tc.root);
    assert!(report.ok, "violations={:?}", report.violations);
}

#[test]
fn pub_fn_prefix_violations() {
    for (tag, src, expect_fn) in [
        ("helper", "pub fn helper() {}\n", true),
        ("async", "pub async fn run_it() {}\n", true),
        ("unsafe", "pub unsafe fn raw() {}\n", true),
        ("indented", "    pub fn indented() {}\n", true),
        ("crate_ok", "pub(crate) fn helper() {}\n", false),
    ] {
        let tc = TempCrate::with(tag, &[("src/lib.rs", src)]);
        let report = audit_intent_purity(&tc.root);
        let has = report.violations.iter().any(|v| v.kind == "pub_fn_prefix");
        assert_eq!(has, expect_fn, "{tag}: {:?}", report.violations);
        if expect_fn {
            assert_eq!(report.pub_fns, 1, "{tag}");
        } else {
            assert_eq!(report.pub_fns, 0, "{tag}");
        }
    }
    // allowed prefixes all pass
    let tc = TempCrate::with("prefixes", &[("src/lib.rs", CLEAN)]);
    assert_eq!(kinds_of(&tc.root), Vec::<&str>::new());
}

#[test]
fn raw_text_scan_includes_comments() {
    let tc = TempCrate::with(
        "comments",
        &[(
            "src/lib.rs",
            "// 注释：不要用 contains(\"不要\") 或 Regex\n// score( 也不行\npub fn normalize_ok() {}\n",
        )],
    );
    let report = audit_intent_purity(&tc.root);
    let kinds = report.violations.iter().map(|v| v.kind).collect::<Vec<_>>();
    assert!(kinds.contains(&"cn_contains"), "{kinds:?}");
    assert!(kinds.contains(&"nl_regex"), "{kinds:?}");
    assert!(kinds.contains(&"forbidden_call"), "{kinds:?}");
    assert!(
        report
            .violations
            .iter()
            .all(|v| v.file == "src/lib.rs" && v.line <= 2)
    );
    assert!(!report.ok);
}

#[test]
fn missing_crate_path_or_src_is_usage_exit_2() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let missing = std::env::temp_dir().join(format!("lh-l08-intent-missing-{nanos}"));
    let (code, stdout, stderr) = run_cli(&["audit-intent-purity", &missing.to_string_lossy()]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(stderr.contains("用法"), "stderr={stderr}");
    let no_src = TempCrate::new("nosrc");
    std::fs::remove_dir_all(no_src.root.join("src")).expect("remove src");
    let (code, _, _) = run_cli(&["audit-intent-purity", &no_src.root.to_string_lossy()]);
    assert_eq!(code, 2);
    let (code, _, _) = run_cli(&["audit-intent-purity"]);
    assert_eq!(code, 2);
}
