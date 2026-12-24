//! `audit-no-node` tests: real 2.8.0 package (read-only), synthetic compliant package,
//! seven single-item negative samples, manifest missing/broken, usage exit 2.
//!
//! The 2.8.0 negative package test materializes the in-repo Node reference fixture into an isolated
//! temp dir (with `.mjs` names restored at test runtime), or uses `LIGHTHOUSE_REAL_PACKAGE` when set.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

#[allow(dead_code)]
#[path = "../../../tests/fixtures/node280_ref.rs"]
mod node280_ref;

use lh_cli::audit_no_node::{AuditItem, AuditReport, audit_no_node};
use serde_json::{Value, json};

fn real_package() -> PathBuf {
    PathBuf::from(std::env::var("LIGHTHOUSE_REAL_PACKAGE").unwrap_or_default())
}

fn exe_magic() -> &'static [u8] {
    #[cfg(windows)]
    {
        b"MZ"
    }
    #[cfg(target_os = "linux")]
    {
        b"\x7fELF"
    }
    #[cfg(target_os = "macos")]
    {
        &[0xCF, 0xFA, 0xED, 0xFE]
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        b"MZ"
    }
}

fn fake_exe_bytes() -> Vec<u8> {
    let mut bytes = exe_magic().to_vec();
    bytes.extend_from_slice(&[0u8; 62]);
    bytes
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

fn write_file(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    std::fs::write(&path, bytes).expect("write file");
}

fn item(report: &AuditReport, n: u32) -> &AuditItem {
    report
        .items
        .iter()
        .find(|i| i.n == n)
        .unwrap_or_else(|| panic!("missing item {n}"))
}

fn manifest(command: &str, hook: &str, long_description: &str) -> Value {
    json!({
        "name": "lighthouse",
        "version": "2.8.0",
        "mcpServers": {"lighthouse-assistant": {"command": command, "args": []}},
        "hooks": [{"event": "Stop", "command": hook, "timeout": 10}],
        "interface": {"longDescription": long_description},
    })
}

const CLEAN_MANIFEST_COMMAND: &str = "./bin/lighthouse-mcp.exe";
const CLEAN_HOOK_COMMAND: &str = ".\\bin\\lighthouse-tool.exe hook stop";
const CLEAN_LONG_DESCRIPTION: &str = "灯塔协议纯 Rust 实现，无外部运行时依赖。";

struct Package {
    root: PathBuf,
    outside: PathBuf,
}

impl Package {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base =
            std::env::temp_dir().join(format!("lh-l08-audit-{tag}-{}-{nanos}", std::process::id()));
        let root = base.join("pkg");
        std::fs::create_dir_all(&root).expect("create package root");
        let outside = base.join("outside.exe");
        std::fs::write(&outside, fake_exe_bytes()).expect("write outside exe");
        let pkg = Self { root, outside };
        pkg.write(
            "kimi.plugin.json",
            serde_json::to_string_pretty(&manifest(
                CLEAN_MANIFEST_COMMAND,
                CLEAN_HOOK_COMMAND,
                CLEAN_LONG_DESCRIPTION,
            ))
            .unwrap()
            .as_bytes(),
        );
        pkg.write("bin/lighthouse-mcp.exe", &fake_exe_bytes());
        pkg.write("bin/lighthouse-tool.exe", &fake_exe_bytes());
        pkg.write(
            "README.md",
            b"# Lighthouse (Rust)\n\nAll helpers live in ./bin.\n",
        );
        pkg.write(
            "SKILL.md",
            b"# Skill\n\nRun .\\bin\\lighthouse-tool.exe selftest.\n",
        );
        pkg.write(
            "commands/selftest.md",
            b"# selftest\n\n```bash\nlighthouse-tool selftest --json\n```\n",
        );
        pkg
    }

    fn write(&self, rel: &str, bytes: &[u8]) {
        write_file(&self.root, rel, bytes);
    }

    fn write_manifest(&self, value: &Value) {
        self.write(
            "kimi.plugin.json",
            serde_json::to_string_pretty(value).unwrap().as_bytes(),
        );
    }

    fn audit(&self) -> AuditReport {
        audit_no_node(&self.root)
    }

    fn cli_json(&self) -> (i32, Value) {
        let (code, stdout, stderr) =
            run_cli(&["audit-no-node", &self.root.to_string_lossy(), "--json"]);
        let json: Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|e| panic!("json parse failed: {e}; stdout={stdout} stderr={stderr}"));
        (code, json)
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        if let Some(base) = self.root.parent() {
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

fn snapshot(root: &Path) -> Vec<(String, u64, u128)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                let meta = entry.metadata().ok();
                let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let mtime = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let rel = path
                    .strip_prefix(root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                out.push((rel, size, mtime));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn real_280_package_fails_with_expected_items_read_only() {
    let _mf_guard = node280_ref::materialize_node280_fixture(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("tests/fixtures/lighthouse"),
    );
    let external = std::env::var("LIGHTHOUSE_REAL_PACKAGE").unwrap_or_default();
    let root_buf = if !external.trim().is_empty() {
        PathBuf::from(external)
    } else {
        _mf_guard.path()
    };
    let root = root_buf.as_path();
    assert!(root.is_dir(), "node fixture root must exist");
    let real = root.to_string_lossy().into_owned();
    let before = snapshot(root);
    let (code, json) = {
        let (code, stdout, stderr) = run_cli(&["audit-no-node", &real, "--json"]);
        let json: Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|e| panic!("json parse failed: {e}; stdout={stdout} stderr={stderr}"));
        (code, json)
    };
    let after = snapshot(root);
    assert_eq!(before, after, "real package must remain unmodified");

    assert_eq!(code, 1);
    assert_eq!(json["pass"], 1);
    assert_eq!(json["fail"], 6);
    assert_eq!(json["run_blocked"], 5);
    assert_eq!(json["decl_blocked"], 1);
    let items = json["items"].as_array().expect("items array");
    assert_eq!(items.len(), 7);
    let ok_of = |n: u32| -> bool {
        items
            .iter()
            .find(|i| i["n"] == n)
            .and_then(|i| i["ok"].as_bool())
            .unwrap_or_else(|| panic!("item {n}"))
    };
    assert!(!ok_of(1) && !ok_of(2) && !ok_of(3) && !ok_of(4) && !ok_of(5) && ok_of(6) && !ok_of(7));
    let detail_of = |n: u32| -> String {
        items
            .iter()
            .find(|i| i["n"] == n)
            .and_then(|i| i["detail"].as_str())
            .unwrap_or("")
            .to_string()
    };
    let d1 = detail_of(1);
    assert!(d1.contains("assistant/lib.mjs"), "d1={d1}");
    assert!(d1.contains("hooks/context-guard.mjs"), "d1={d1}");
    assert!(d1.contains("assistant/selftest.mjs"), "d1={d1}");
    assert!(d1.contains("assistant/mcp-server.mjs"), "d1={d1}");
    assert!(detail_of(2).contains("node"));
    assert!(detail_of(3).contains("README.md"), "d3={}", detail_of(3));
    assert!(detail_of(4).contains("bin/"), "d4={}", detail_of(4));
    assert!(detail_of(5).contains("./") || detail_of(5).contains(".\\bin\\"));
    assert!(
        detail_of(7).contains("commands/selftest.md"),
        "d7={}",
        detail_of(7)
    );

    // text mode also exits 1 and reports the summary line
    let (code, stdout, _) = run_cli(&["audit-no-node", &real]);
    assert_eq!(code, 1);
    assert!(
        stdout.contains("结果：1/7 通过；运行面阻断 5；声明面阻断 1"),
        "stdout={stdout}"
    );
    assert!(stdout.contains("[PASS] 6 (运行面) no_node_wrappers"));
    assert!(stdout.contains("[FAIL] 1 (运行面) no_js_runtime_files"));
}

#[test]
fn compliant_synthetic_package_passes_7_of_7() {
    let pkg = Package::new("clean");
    let report = pkg.audit();
    assert_eq!(report.pass, 7, "{:?}", report.items);
    assert_eq!(report.fail, 0);
    assert_eq!(report.run_blocked, 0);
    assert_eq!(report.decl_blocked, 0);
    let (code, json) = pkg.cli_json();
    assert_eq!(code, 0);
    assert_eq!(json["pass"], 7);
    assert_eq!(json["fail"], 0);
    let (code, stdout, _) = run_cli(&["audit-no-node", &pkg.root.to_string_lossy()]);
    assert_eq!(code, 0);
    assert!(
        stdout.contains("结果：7/7 通过；运行面阻断 0；声明面阻断 0"),
        "{stdout}"
    );
}

#[test]
fn item1_no_js_runtime_files_negative_samples() {
    for (rel, needle) in [
        ("x.js", "x.js"),
        ("pkg/package.json", "pkg/package.json"),
        ("node_modules/a.txt", "node_modules/a.txt"),
    ] {
        let pkg = Package::new("item1");
        pkg.write(rel, b"{}");
        let report = pkg.audit();
        let it = item(&report, 1);
        assert!(!it.ok, "{rel}");
        assert!(it.detail.contains(needle), "{rel}: {}", it.detail);
        assert_eq!(report.fail, 1, "{rel}: {:?}", report.items);
    }
}

#[test]
fn item2_manifest_no_node_and_word_boundary() {
    let pkg = Package::new("item2a");
    let mut m = manifest(
        "node ./bin/x.mjs",
        CLEAN_HOOK_COMMAND,
        CLEAN_LONG_DESCRIPTION,
    );
    m["mcpServers"]["lighthouse-assistant"]["args"] = json!([]);
    pkg.write_manifest(&m);
    pkg.write("bin/x.mjs", b"// js");
    let report = pkg.audit();
    let it = item(&report, 2);
    assert!(!it.ok);
    assert!(it.detail.contains("node"), "{}", it.detail);
    assert!(it.detail.contains(".mjs"), "{}", it.detail);

    // word boundary: nodejs-helper / my-node-runner must NOT match `node`
    let pkg2 = Package::new("item2b");
    pkg2.write("bin/nodejs-helper.exe", &fake_exe_bytes());
    pkg2.write_manifest(&manifest(
        "./bin/nodejs-helper.exe",
        CLEAN_HOOK_COMMAND,
        CLEAN_LONG_DESCRIPTION,
    ));
    let report2 = pkg2.audit();
    assert!(item(&report2, 2).ok, "{}", item(&report2, 2).detail);
    assert_eq!(report2.fail, 0, "{:?}", report2.items);

    let pkg2c = Package::new("item2c-hyphen");
    pkg2c.write("bin/my-node-runner.exe", &fake_exe_bytes());
    pkg2c.write_manifest(&manifest(
        "./bin/my-node-runner.exe",
        CLEAN_HOOK_COMMAND,
        CLEAN_LONG_DESCRIPTION,
    ));
    let report2c = pkg2c.audit();
    assert!(item(&report2c, 2).ok, "{}", item(&report2c, 2).detail);
    assert_eq!(report2c.fail, 0, "{:?}", report2c.items);

    let pkg3 = Package::new("item2c");
    let mut m3 = manifest(
        CLEAN_MANIFEST_COMMAND,
        CLEAN_HOOK_COMMAND,
        CLEAN_LONG_DESCRIPTION,
    );
    m3["mcpServers"]["lighthouse-assistant"]["command"] = json!(123);
    pkg3.write_manifest(&m3);
    let report3 = pkg3.audit();
    assert!(!item(&report3, 2).ok, "non-string command must fail");
    assert!(item(&report3, 2).detail.contains("不是字符串"));
}

#[test]
fn item3_markdown_no_node_negative_samples() {
    let pkg = Package::new("item3a");
    pkg.write("README.md", "需要 Node.js 才能运行。\n".as_bytes());
    let report = pkg.audit();
    let it = item(&report, 3);
    assert!(!it.ok);
    assert!(it.detail.contains("README.md"), "{}", it.detail);

    let pkg = Package::new("item3b");
    pkg.write(
        "commands/x.md",
        "脚本在 assistant/selftest.mjs 里\n".as_bytes(),
    );
    let report = pkg.audit();
    let it = item(&report, 3);
    assert!(!it.ok);
    assert!(it.detail.contains("commands/x.md"), "{}", it.detail);

    let pkg = Package::new("item3c");
    let m = manifest(
        CLEAN_MANIFEST_COMMAND,
        CLEAN_HOOK_COMMAND,
        "run node --version to check",
    );
    pkg.write_manifest(&m);
    let report = pkg.audit();
    let it = item(&report, 3);
    assert!(!it.ok);
    assert!(it.detail.contains("longDescription"), "{}", it.detail);
}

#[test]
fn item4_bin_executables_negative_samples() {
    let pkg = Package::new("item4a");
    pkg.write("bin/foo.exe", b"XXnot-an-executable");
    let report = pkg.audit();
    let it = item(&report, 4);
    assert!(!it.ok);
    assert!(it.detail.contains("bin/foo.exe"), "{}", it.detail);

    let pkg = Package::new("item4b");
    std::fs::remove_dir_all(pkg.root.join("bin")).expect("remove bin");
    let report = pkg.audit();
    let it = item(&report, 4);
    assert!(!it.ok);
    assert!(it.detail.contains("bin/"), "{}", it.detail);
}

#[test]
fn item5_path_rules_negative_samples() {
    let pkg = Package::new("item5a");
    pkg.write_manifest(&manifest(
        "bin/lighthouse-mcp.exe",
        CLEAN_HOOK_COMMAND,
        CLEAN_LONG_DESCRIPTION,
    ));
    let report = pkg.audit();
    let it = item(&report, 5);
    assert!(!it.ok);
    assert!(it.detail.contains("./"), "{}", it.detail);
    assert!(item(&report, 2).ok, "no node in this command");

    let pkg = Package::new("item5b");
    let escaped = format!(
        "./../{}",
        pkg.outside.file_name().unwrap().to_string_lossy()
    );
    pkg.write_manifest(&manifest(
        &escaped,
        CLEAN_HOOK_COMMAND,
        CLEAN_LONG_DESCRIPTION,
    ));
    let report = pkg.audit();
    let it = item(&report, 5);
    assert!(!it.ok, "target outside package must fail");
    assert!(
        it.detail.contains("越出") || it.detail.contains("不以"),
        "{}",
        it.detail
    );

    let pkg = Package::new("item5c");
    pkg.write_manifest(&manifest(
        CLEAN_MANIFEST_COMMAND,
        "node ./hooks/x.mjs",
        CLEAN_LONG_DESCRIPTION,
    ));
    let report = pkg.audit();
    assert!(!item(&report, 5).ok);

    let pkg = Package::new("item5d");
    pkg.write_manifest(&manifest(
        CLEAN_MANIFEST_COMMAND,
        "bin\\lighthouse-tool.exe hook stop",
        CLEAN_LONG_DESCRIPTION,
    ));
    let report = pkg.audit();
    assert!(!item(&report, 5).ok);
    // %KIMI_PLUGIN_ROOT% form is allowed
    let pkg = Package::new("item5e");
    pkg.write_manifest(&manifest(
        CLEAN_MANIFEST_COMMAND,
        "%KIMI_PLUGIN_ROOT%\\bin\\lighthouse-tool.exe hook stop",
        CLEAN_LONG_DESCRIPTION,
    ));
    let report = pkg.audit();
    assert!(item(&report, 5).ok, "{}", item(&report, 5).detail);
    assert_eq!(report.fail, 0, "{:?}", report.items);
}

#[test]
fn item6_no_node_wrappers_negative_samples() {
    for (rel, needle) in [
        ("tools/node", "tools/node"),
        ("npm.cmd", "npm.cmd"),
        ("tools/helper.bat", "tools/helper.bat"),
    ] {
        let pkg = Package::new("item6");
        pkg.write(rel, b"@echo off\n");
        let report = pkg.audit();
        let it = item(&report, 6);
        assert!(!it.ok, "{rel}");
        assert!(it.detail.contains(needle), "{rel}: {}", it.detail);
    }
}

#[test]
fn item7_command_bodies_fences_and_boundaries() {
    for (tag, block) in [
        ("node", "```bash\nnode ./x.mjs\n```\n"),
        ("npx", "```bash\n$ npx something\n```\n"),
        ("mjs", "```\ndeno run x.mjs\n```\n"),
        ("tilde", "~~~sh\nnode ./y.mjs\n~~~\n"),
    ] {
        let pkg = Package::new(&format!("item7-{tag}"));
        pkg.write(
            "commands/selftest.md",
            format!("# selftest\n\n{block}").as_bytes(),
        );
        let report = pkg.audit();
        let it = item(&report, 7);
        assert!(!it.ok, "{tag}");
        assert!(
            it.detail.contains("commands/selftest.md:"),
            "{tag}: {}",
            it.detail
        );
    }

    // comment lines inside fences are skipped; lines outside fences are ignored
    let pkg = Package::new("item7-boundary");
    pkg.write(
        "commands/selftest.md",
        b"node ./outside.mjs\n\n```bash\n# node ./commented.mjs\nlighthouse-tool selftest\n```\n\nnode ./after-fence.mjs\n",
    );
    let report = pkg.audit();
    assert!(item(&report, 7).ok, "{}", item(&report, 7).detail);
    // item 3 (markdown declaration) still sees the out-of-fence text; only item 7 must ignore it.
    assert!(!item(&report, 3).ok);

    // missing commands dir → PASS
    let pkg = Package::new("item7-nodir");
    std::fs::remove_dir_all(pkg.root.join("commands")).expect("remove commands");
    let report = pkg.audit();
    assert!(item(&report, 7).ok);
    assert_eq!(report.fail, 0, "{:?}", report.items);
}

#[test]
fn manifest_missing_or_broken_and_usage_errors() {
    let pkg = Package::new("nomanifest");
    std::fs::remove_file(pkg.root.join("kimi.plugin.json")).expect("remove manifest");
    let (code, json) = pkg.cli_json();
    assert_eq!(code, 1);
    assert_eq!(json["items"][1]["ok"], false, "item 2 must fail");
    assert_eq!(json["items"][4]["ok"], false, "item 5 must fail");
    assert!(
        json["items"][1]["detail"]
            .as_str()
            .unwrap()
            .contains("缺失")
    );

    let pkg = Package::new("badjson");
    pkg.write("kimi.plugin.json", b"{ broken json");
    let report = pkg.audit();
    assert!(!item(&report, 2).ok);
    assert!(!item(&report, 5).ok);
    let (code, _) = pkg.cli_json();
    assert_eq!(code, 1);

    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let missing = std::env::temp_dir().join(format!("lh-l08-audit-missing-{nanos}"));
    let (code, stdout, stderr) = run_cli(&["audit-no-node", &missing.to_string_lossy()]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(
        stderr.contains("用法：lighthouse-tool audit-no-node"),
        "stderr={stderr}"
    );
    let (code, _, _) = run_cli(&["audit-no-node"]);
    assert_eq!(code, 2);
    let real = real_package().to_string_lossy().into_owned();
    let (code, _, _) = run_cli(&["audit-no-node", &real, "--bogus"]);
    assert_eq!(code, 2);
}
