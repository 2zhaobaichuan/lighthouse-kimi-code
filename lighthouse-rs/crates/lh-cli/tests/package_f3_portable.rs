use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_cli::package::{PACKAGE_FILES, build_windows_package, run_build_package_cli};
use lh_cli::sha256::sha256_hex;

fn locate_bin_dir() -> PathBuf {
    let cur = std::env::current_exe().expect("current_exe");
    for anc in cur.ancestors() {
        let mcp = anc.join("lighthouse-mcp.exe");
        let tool = anc.join("lighthouse-tool.exe");
        if mcp.is_file() && tool.is_file() {
            return anc.to_path_buf();
        }
    }
    panic!(
        "未在 {} 的祖先目录找到 lighthouse-mcp.exe 与 lighthouse-tool.exe；请先运行 cargo build --workspace 或 cargo test --all-targets",
        cur.display()
    );
}

fn formal_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("tests/fixtures/lighthouse")
}

struct TempRoot(PathBuf);

impl TempRoot {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p =
            std::env::temp_dir().join(format!("lh-f3-pkgport-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn pkg_manifest_self_consistent_and_two_builds_byte_identical() {
    let tmp = TempRoot::new("two");
    let out1 = tmp.0.join("out1");
    let out2 = tmp.0.join("out2");
    let formal = formal_dir();
    let bin_dir = locate_bin_dir();
    let rep1 = build_windows_package(&formal, &bin_dir, &out1).expect("build 1");
    let rep2 = build_windows_package(&formal, &bin_dir, &out2).expect("build 2");

    assert_eq!(rep1.audit_pass, 7);
    assert_eq!(rep1.audit_fail, 0);
    assert_eq!(rep1.files.len(), 10);
    let got_paths: BTreeSet<String> = rep1.files.iter().map(|(p, _, _)| p.clone()).collect();
    let exp_paths: BTreeSet<String> = PACKAGE_FILES.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        got_paths, exp_paths,
        "manifest paths must equal PACKAGE_FILES set"
    );

    let kimi_disk = fs::read(out1.join("kimi.plugin.json")).unwrap();
    assert_eq!(rep1.kimi_plugin_json_sha256, sha256_hex(&kimi_disk));

    for (rel, bytes, sha) in &rep1.files {
        let p = out1.join(rel);
        assert!(p.is_file(), "file must exist on disk: {rel}");
        let meta = fs::metadata(&p).unwrap();
        assert_eq!(&meta.len(), bytes, "bytes field mismatch for {rel}");
        let disk_bytes = fs::read(&p).unwrap();
        assert_eq!(
            sha,
            &sha256_hex(&disk_bytes),
            "sha256 field mismatch for {rel}"
        );
    }

    assert_eq!(
        rep2.files, rep1.files,
        "two builds must produce identical file tuples"
    );
    for rel in &exp_paths {
        let b1 = fs::read(out1.join(rel)).unwrap();
        let b2 = fs::read(out2.join(rel)).unwrap();
        assert_eq!(b1, b2, "two builds byte-identical for {rel}");
        if !rel.ends_with(".exe") {
            assert!(!b1.starts_with(&[0xEF, 0xBB, 0xBF]), "{rel} has BOM");
            assert!(!b1.contains(&b'\r'), "{rel} has CR");
            assert!(
                b1.ends_with(b"\n") && !b1.ends_with(b"\n\n"),
                "{rel} trailing LF"
            );
        }
    }

    let sys_bytes = fs::read(out1.join("SYSTEM.md")).unwrap();
    assert_eq!(sys_bytes.len(), 31403, "candidate SYSTEM.md bytes");
    assert!(sys_bytes.len() < 32_000 && sys_bytes.len() < 32_768);
    assert_eq!(rep1.system_md_bytes, 31403);
    assert_eq!(rep1.added_section_lines, 47);

    let readme = fs::read_to_string(out1.join("README.md")).unwrap();
    assert!(
        readme.contains("0 哨兵边界"),
        "README must document 0 sentinel closure"
    );
    assert!(
        readme.contains("非复活普通正式交班未传时不强制必填"),
        "README must document non-revival expected boundary"
    );
    assert!(readme.contains("expected_current_handoff_id"));
    for bad in [
        "禁止让新窗口顺推项目生产",
        "若本窗口改的是技能/插件/脚本",
        "只有确实在做项目生产",
        "工作线不是 `production`",
    ] {
        assert!(!readme.contains(bad), "README contains C-9 ban {bad}");
    }
}

#[test]
fn pkg_cli_pure_help_and_error_branches() {
    let s = |items: &[&str]| -> Vec<String> { items.iter().map(|x| x.to_string()).collect() };
    let (rc_empty, out_empty, err_empty) = run_build_package_cli(&[]);
    assert_eq!(rc_empty, 2);
    assert!(out_empty.is_empty());
    assert!(
        err_empty.starts_with("缺少必填选项 --from-node\n"),
        "{err_empty}"
    );
    assert!(err_empty.contains("-h, --help") && err_empty.ends_with('\n'));

    for help_arg in ["-h", "--help"] {
        let (rc, out, err) = run_build_package_cli(&s(&[help_arg]));
        assert_eq!(rc, 0);
        assert!(out.contains("--from-node") && out.ends_with('\n'));
        assert!(err.is_empty());
    }
    let (rc_bh, out_bh, err_bh) = run_build_package_cli(&s(&["--bogus", "--help"]));
    assert_eq!(rc_bh, 0);
    assert!(out_bh.contains("--from-node"));
    assert!(err_bh.is_empty());

    let (rc_miss, out_miss, err_miss) = run_build_package_cli(&s(&["--from-node"]));
    assert_eq!(rc_miss, 2);
    assert!(out_miss.is_empty());
    assert!(err_miss.contains("缺少值"), "{err_miss}");
}
