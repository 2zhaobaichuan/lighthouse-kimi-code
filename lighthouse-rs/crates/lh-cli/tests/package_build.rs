use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lh_cli::audit_no_node::audit_no_node;
use lh_cli::deploy::{StdinMode, run_child_bounded};
use lh_cli::package::{
    INIT_EDITS, PACKAGE_FILES, PackageBuildReport, README_EDITS, SEC_CONTINUATION, SEC_INDUCTION,
    SEC_INTENT, SEC_SCOPE, SEC_TRACE, SECTION_BUDGETS, SECTION_TITLES, SELFTEST_MD_EDITS,
    SKILL_EDITS, SYSTEM_BASE_TEMPLATE, build_candidate_system, build_candidate_system_from_base,
    build_windows_package, ensure_single_trailing_lf, normalize_lf, validate_system_budget,
};
use lh_cli::serde_json::{Value, json};
use lh_cli::sha256::sha256_hex;

const BASE_6_TOOLS: [&str; 6] = [
    "get_context_status",
    "get_monitor_state",
    "get_relay_context",
    "adopt_handoff",
    "defer_handoff",
    "request_window_switch",
];

const GOV_6_TOOLS: [&str; 6] = [
    "record_intent_review",
    "declare_write_scope",
    "begin_write_batch",
    "record_scope_evidence",
    "record_task_induction",
    "get_governance_state",
];

const TRACE_4_TOOLS: [&str; 4] = [
    "trace_archive",
    "trace_relay",
    "trace_wire",
    "trace_artifacts",
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("lh-l11a-pkg-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&p).expect("create temp root");
        Self(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[allow(dead_code)]
#[path = "../../../tests/fixtures/node280_ref.rs"]
mod node280_ref;

fn formal_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("lighthouse-rs root")
        .join("tests/fixtures/lighthouse")
}

fn copy_dir_all(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create dst dir");
    for entry in fs::read_dir(src).expect("read src dir") {
        let entry = entry.expect("entry");
        let ft = entry.file_type().expect("file type");
        let target = dst.join(entry.file_name());
        if ft.is_dir() {
            copy_dir_all(&entry.path(), &target);
        } else if ft.is_file() {
            fs::copy(entry.path(), &target).expect("copy file");
        }
    }
}

fn rel_string(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn tree_files_sha(root: &Path) -> Vec<(String, u64, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read_dir").flatten() {
            let meta = fs::symlink_metadata(entry.path()).expect("meta");
            assert!(
                !meta.file_type().is_symlink(),
                "unexpected symlink: {}",
                entry.path().display()
            );
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                let b = fs::read(entry.path()).expect("read file");
                out.push((
                    rel_string(&entry.path(), root),
                    b.len() as u64,
                    sha256_hex(&b),
                ));
            }
        }
    }
    out.sort();
    out
}

fn all_paths_under(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read_dir").flatten() {
            let p = entry.path();
            let meta = fs::symlink_metadata(&p).expect("meta");
            assert!(
                !meta.file_type().is_symlink(),
                "symlink found: {}",
                p.display()
            );
            if meta.is_dir() {
                out.push(format!("dir:{}", rel_string(&p, root)));
                stack.push(p);
            } else {
                out.push(rel_string(&p, root));
            }
        }
    }
    out.sort();
    out
}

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

fn build_pkg(tag: &str) -> (TempDir, PathBuf, PackageBuildReport) {
    let tmp = TempDir::new(tag);
    let out = tmp.path().join("artifact-out");
    let rep = build_windows_package(&formal_dir(), &locate_bin_dir(), &out)
        .expect("build_windows_package should succeed");
    (tmp, out, rep)
}

fn run_tool(args: &[&str], home: &Path) -> (i32, String, String) {
    let tool_bin = locate_bin_dir().join("lighthouse-tool.exe");
    let mut cmd = Command::new(tool_bin);
    cmd.args(args)
        .current_dir(home)
        .env("KIMI_CODE_HOME", home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1");
    for k in [
        "L14_WRITE_EVIDENCE",
        "L13_REAL_EVIDENCE_DIR",
        "L13_CROSSCHECK_TSV_OUT",
        "L13_FI01_JSON_OUT",
    ] {
        cmd.env_remove(k);
    }
    let out = run_child_bounded(&mut cmd, StdinMode::Null, Duration::from_secs(120))
        .expect("spawn lighthouse-tool");
    (
        if out.timed_out {
            -999
        } else {
            out.exit_code.unwrap_or(-1)
        },
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn l11a_pkg01_package_structure_and_manifest() {
    let (_t, out, rep) = build_pkg("pkg01");
    assert_eq!(rep.audit_pass, 7);
    assert_eq!(rep.audit_fail, 0);
    assert_eq!(rep.files.len(), 10);
    assert_eq!(rep.kimi_plugin_json_sha256.len(), 64);

    let files: Vec<String> = tree_files_sha(&out).into_iter().map(|x| x.0).collect();
    let mut expected: Vec<String> = PACKAGE_FILES.iter().map(|s| s.to_string()).collect();
    let mut sorted_files = files.clone();
    sorted_files.sort();
    expected.sort();
    assert_eq!(
        sorted_files, expected,
        "包文件集合必须精确等于 10 个相对路径"
    );

    let mut bin_entries: Vec<String> = fs::read_dir(out.join("bin"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    bin_entries.sort();
    assert_eq!(
        bin_entries,
        vec!["lighthouse-mcp.exe", "lighthouse-tool.exe"]
    );
    assert!(!out.join("assistant").exists(), "不得含 assistant/ 目录");
    assert!(!out.join("hooks").exists(), "不得含 hooks/ 目录");
    assert_eq!(
        all_paths_under(&out)
            .iter()
            .filter(|s| s.starts_with("dir:"))
            .count(),
        5
    );

    let m: Value =
        serde_json::from_str(&fs::read_to_string(out.join("kimi.plugin.json")).unwrap()).unwrap();
    let base_m: Value =
        serde_json::from_str(&fs::read_to_string(formal_dir().join("kimi.plugin.json")).unwrap())
            .unwrap();

    assert_eq!(m["name"], "lighthouse");
    assert_eq!(m["version"], "3.0");
    assert_eq!(m["skills"], "./skills/");
    assert_eq!(m["systemPromptPath"], "./SYSTEM.md");
    assert_eq!(m["commands"], "./commands/");
    assert_eq!(m["$schema"], base_m["$schema"]);
    assert_eq!(m["keywords"], base_m["keywords"]);
    assert_eq!(m["author"], base_m["author"]);
    assert_eq!(m["license"], base_m["license"]);
    assert_eq!(m["interface"]["platforms"], json!(["windows"]));
    assert_eq!(
        m["interface"]["displayName"],
        base_m["interface"]["displayName"]
    );
    assert_eq!(m["interface"]["displayName"], "灯塔协议 · 超长工程解决方案");
    assert_eq!(
        m["interface"]["shortDescription"],
        "灯塔协议 3.0（Rust 原生版）：超长工程解决方案——意图原话核验、需求账本、写集与风险治理"
    );
    assert_eq!(
        m["interface"]["longDescription"],
        base_m["interface"]["longDescription"]
    );
    assert!(
        m["interface"]["longDescription"]
            .as_str()
            .unwrap()
            .starts_with("灯塔协议 3.0（Rust 原生版）：超长工程解决方案（不只是自动换窗）：")
    );
    assert!(
        m["interface"]["longDescription"]
            .as_str()
            .unwrap()
            .contains("2 个可执行文件、默认 17 个 MCP 工具、11 个钩子通道")
    );
    assert_eq!(
        m["interface"]["developerName"],
        base_m["interface"]["developerName"]
    );
    assert!(m["description"].as_str().unwrap().len() > 20);
    assert!(m["interface"]["longDescription"].as_str().unwrap().len() > 50);
    assert!(
        m["interface"]["shortDescription"]
            .as_str()
            .unwrap()
            .contains("Rust 原生版")
    );

    let servers = m["mcpServers"].as_object().unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(
        servers["lighthouse-assistant"]["command"],
        "./bin/lighthouse-mcp.exe"
    );
    assert_eq!(servers["lighthouse-assistant"]["args"], json!([]));

    let expected_hooks = [
        ("PostToolUse", "post-tool-use"),
        ("UserPromptSubmit", "user-prompt-submit"),
        ("SessionHeartbeat", "heartbeat"),
        ("Stop", "stop"),
        ("SessionStart", "session-start"),
        ("SessionEnd", "session-end"),
        ("SubagentStart", "subagent-start"),
        ("SubagentStop", "subagent-stop"),
        ("PreCompact", "pre-compact"),
        ("PostCompact", "post-compact"),
        ("PreToolUse", "pre-tool-use"),
    ];
    let hooks = m["hooks"].as_array().unwrap();
    assert_eq!(hooks.len(), 11);
    for (i, (ev, ch)) in expected_hooks.iter().enumerate() {
        let h = hooks[i].as_object().unwrap();
        assert_eq!(h.len(), 3, "hook 对象只能有 3 个键：{h:?}");
        assert_eq!(h["event"], *ev, "hooks[{i}] event");
        assert_eq!(
            h["command"],
            format!(".\\bin\\lighthouse-tool.exe hook {ch}"),
            "hooks[{i}] command"
        );
        assert_eq!(h["timeout"], 10, "hooks[{i}] timeout");
    }
    assert_eq!(
        hooks[10]["command"],
        r".\bin\lighthouse-tool.exe hook pre-tool-use"
    );
}

#[test]
fn l11a_pkg02_out_dir_safety_bin_precheck_and_determinism() {
    let tmp = TempDir::new("pkg02");
    let bin = locate_bin_dir();

    let nonempty = tmp.path().join("nonempty");
    fs::create_dir_all(&nonempty).unwrap();
    let sentinel = b"DO NOT OVERWRITE SENTINEL";
    fs::write(nonempty.join("sentinel.bin"), sentinel).unwrap();
    let err =
        build_windows_package(&formal_dir(), &bin, &nonempty).expect_err("nonempty out must fail");
    assert!(
        err.contains("非空"),
        "error should mention non-empty: {err}"
    );
    assert_eq!(fs::read(nonempty.join("sentinel.bin")).unwrap(), sentinel);
    assert_eq!(fs::read_dir(&nonempty).unwrap().count(), 1);

    let file_out = tmp.path().join("is-a-file");
    fs::write(&file_out, b"plain file").unwrap();
    assert!(build_windows_package(&formal_dir(), &bin, &file_out).is_err());
    assert_eq!(fs::read(&file_out).unwrap(), b"plain file");

    let bin_missing = tmp.path().join("bin-missing");
    fs::create_dir_all(&bin_missing).unwrap();
    fs::copy(
        bin.join("lighthouse-tool.exe"),
        bin_missing.join("lighthouse-tool.exe"),
    )
    .unwrap();
    assert!(build_windows_package(&formal_dir(), &bin_missing, &tmp.path().join("o1")).is_err());

    let bin_bad_magic = tmp.path().join("bin-bad-magic");
    fs::create_dir_all(&bin_bad_magic).unwrap();
    fs::copy(
        bin.join("lighthouse-mcp.exe"),
        bin_bad_magic.join("lighthouse-mcp.exe"),
    )
    .unwrap();
    fs::write(bin_bad_magic.join("lighthouse-tool.exe"), b"NOT_MZ_CONTENT").unwrap();
    assert!(build_windows_package(&formal_dir(), &bin_bad_magic, &tmp.path().join("o2")).is_err());

    let src_incomplete = tmp.path().join("from-node-incomplete");
    copy_dir_all(&formal_dir(), &src_incomplete);
    fs::remove_file(src_incomplete.join("commands/status.md")).unwrap();
    assert!(build_windows_package(&src_incomplete, &bin, &tmp.path().join("o3")).is_err());

    let out1 = tmp.path().join("det1");
    let out2 = tmp.path().join("det2");
    fs::create_dir_all(&out2).unwrap();
    let r1 = build_windows_package(&formal_dir(), &bin, &out1).expect("build 1");
    let r2 = build_windows_package(&formal_dir(), &bin, &out2)
        .expect("build 2 into pre-existing empty dir");
    assert_eq!(
        r1.files, r2.files,
        "两次构建 10 文件 bytes/sha256 必须完全相同"
    );
    assert_eq!(tree_files_sha(&out1), tree_files_sha(&out2));
    assert_eq!(
        fs::read(out1.join("kimi.plugin.json")).unwrap(),
        fs::read(out2.join("kimi.plugin.json")).unwrap()
    );
}

#[test]
fn l11a_pkg03_formal_280_readonly_unchanged() {
    let _mf_guard = node280_ref::materialize_node280_fixture(&formal_dir());
    let formal = _mf_guard.path();
    assert!(
        formal.is_dir(),
        "正式 2.8.0 目录必须存在：{}",
        formal.display()
    );
    let before = tree_files_sha(&formal);
    assert_eq!(before.len(), 12, "正式目录应有 12 个文件");
    let mjs_count = before
        .iter()
        .filter(|(p, _, _)| p.ends_with(".mjs"))
        .count();
    assert_eq!(mjs_count, 4, "正式目录 4 个 .mjs 必须原样在");

    let tmp = TempDir::new("pkg03");
    let _rep = build_windows_package(&formal, &locate_bin_dir(), &tmp.path().join("out")).unwrap();

    let after = tree_files_sha(&formal);
    assert_eq!(
        before, after,
        "打包前后正式目录所有文件路径/bytes/sha256 必须完全一致"
    );
}

#[test]
fn l11a_pkg04_example_process_cli_and_errors() {
    let tmp = TempDir::new("pkg04");
    let out = tmp.path().join("out");

    let run_ex = |args: &[&str]| -> (i32, String, String) {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        lh_cli::package::run_build_package_cli(&owned)
    };

    let out_s = out.to_string_lossy().to_string();
    let from_s = formal_dir().to_string_lossy().to_string();
    let bin_s = locate_bin_dir().to_string_lossy().to_string();
    let (rc, stdout, stderr) =
        run_ex(&["--from-node", &from_s, "--bin-dir", &bin_s, "--out", &out_s]);
    assert_eq!(rc, 0, "stderr={stderr} stdout={stdout}");
    assert!(stderr.is_empty(), "stderr should be empty: {stderr}");
    let v: Value = serde_json::from_str(&stdout).expect("example stdout json");
    assert_eq!(v["audit_pass"], 7);
    assert_eq!(v["audit_fail"], 0);
    assert_eq!(v["files_count"], 10);
    assert!(v["system_md_bytes"].as_u64().unwrap() < 32768);
    assert_eq!(v["added_section_lines"], 51);
    let files_arr = v["files"].as_array().unwrap();
    assert_eq!(files_arr.len(), 10);
    for f in files_arr {
        let p = f["path"].as_str().unwrap();
        assert!(out.join(p).is_file(), "文件应在磁盘存在：{p}");
        let b = fs::read(out.join(p)).unwrap();
        assert_eq!(f["bytes"], b.len() as u64);
        assert_eq!(f["sha256"], sha256_hex(&b));
    }

    let (rc2, out2, err2) = run_ex(&["--from-node", &from_s, "--bin-dir", &bin_s]);
    assert_eq!(rc2, 2);
    assert!(out2.is_empty());
    assert!(!err2.is_empty());

    let (rc3, out3, _err3) = run_ex(&[
        "--from-node",
        &from_s,
        "--from-node",
        &from_s,
        "--bin-dir",
        &bin_s,
        "--out",
        &out_s,
    ]);
    assert_eq!(rc3, 2, "重复 --from-node 必须 exit 2");
    assert!(out3.is_empty());

    let (rc3b, out3b, _err3b) = run_ex(&["--from", &from_s, "--bin-dir", &bin_s, "--out", &out_s]);
    assert_eq!(rc3b, 2, "未知 --from 必须 exit 2");
    assert!(out3b.is_empty());

    let (rc4, out4, err4) = run_ex(&["--from-node", &from_s, "--bin-dir", &bin_s, "--out", &out_s]);
    assert_eq!(rc4, 1, "非空 --out 必须 exit 1");
    assert!(out4.is_empty());
    assert!(err4.contains("build_package 失败"), "stderr={err4}");
    let after_files = tree_files_sha(&out);
    assert_eq!(after_files.len(), 10, "非空 --out 失败后原 10 文件一个未动");

    let (rch, outh, errh) = run_ex(&["--help"]);
    assert_eq!(rch, 0);
    assert!(outh.contains("--from-node"));
    assert!(errh.is_empty());
    assert_eq!(run_ex(&["--bogus", "--help"]).0, 0, "--help 优先于未知参数");
    let (rc_missing_val, out_missing_val, _err_missing_val) = run_ex(&["--from-node"]);
    assert_eq!(rc_missing_val, 2);
    assert!(out_missing_val.is_empty());
}

#[test]
fn l11a_pkg05_tampered_base_anchor_fail_closed_and_selftest_cmd() {
    let bin = locate_bin_dir();
    let tmp = TempDir::new("pkg05");

    // (a) clean base template validation is fail-closed on dirty/legacy markers or missing sections,
    //     and accepts the shipped clean base template.
    let base_clean = ensure_single_trailing_lf(&normalize_lf(SYSTEM_BASE_TEMPLATE));
    assert!(build_candidate_system_from_base(SYSTEM_BASE_TEMPLATE).is_ok());
    for dirty_marker in [
        "**交班时必须判定工作线** 改的是技能/插件/脚本 → await_user",
        "工作线不是 `production`",
        "禁止让新窗口顺推项目生产",
        "只有「工作线＝production 且接管意图＝continue」",
    ] {
        let dirty = format!("{}\n{}\n", base_clean.trim_end_matches('\n'), dirty_marker);
        assert!(
            build_candidate_system_from_base(&dirty).is_err(),
            "dirty marker must fail: {dirty_marker}"
        );
    }
    assert!(build_candidate_system_from_base("abc\n").is_err());

    // (b) from_node missing a required non-template input fails closed without partial output.
    let src1 = tmp.path().join("src1");
    copy_dir_all(&formal_dir(), &src1);
    fs::remove_file(src1.join("kimi.plugin.json")).unwrap();
    let out1 = tmp.path().join("out1");
    let e1 = build_windows_package(&src1, &bin, &out1)
        .expect_err("missing required from_node kimi.plugin.json must fail");
    assert!(e1.contains("from_node 缺必需文件"), "error={e1}");
    assert!(!out1.exists(), "预检失败不得留下半成品假成功目录");

    let src2 = tmp.path().join("src2");
    copy_dir_all(&formal_dir(), &src2);
    let rd_path = src2.join("README.md");
    let rd = fs::read_to_string(&rd_path).unwrap();
    let r1_old = "三层功能，一个插件，助手代码**完全内置**（不需要用户额外安装任何程序，只需要本机有 Node.js ≥ 18）。";
    assert_eq!(rd.matches(r1_old).count(), 1);
    let tampered_rd = rd.replacen(r1_old, &format!("{r1_old}\n{r1_old}"), 1);
    fs::write(&rd_path, tampered_rd).unwrap();
    let out2 = tmp.path().join("out2");
    let e2 =
        build_windows_package(&src2, &bin, &out2).expect_err("duplicate README anchor must fail");
    assert!(
        e2.contains("实测 2") && e2.contains("README.md"),
        "error={e2}"
    );
    assert!(!out2.exists());

    let src3 = tmp.path().join("src3");
    copy_dir_all(&formal_dir(), &src3);
    let m_path = src3.join("kimi.plugin.json");
    let mut m: Value = serde_json::from_str(&fs::read_to_string(&m_path).unwrap()).unwrap();
    m["hooks"][0]["command"] = json!("node ./hooks/context-guard.mjs wrong-channel");
    fs::write(&m_path, serde_json::to_string_pretty(&m).unwrap()).unwrap();
    assert!(build_windows_package(&src3, &bin, &tmp.path().join("out3")).is_err());

    let src3b = tmp.path().join("src3b");
    copy_dir_all(&formal_dir(), &src3b);
    let m_path_b = src3b.join("kimi.plugin.json");
    let mut mb: Value = serde_json::from_str(&fs::read_to_string(&m_path_b).unwrap()).unwrap();
    mb["hooks"][0]["timeout"] = json!(11);
    fs::write(&m_path_b, serde_json::to_string_pretty(&mb).unwrap()).unwrap();
    assert!(build_windows_package(&src3b, &bin, &tmp.path().join("out3b")).is_err());

    let src3c = tmp.path().join("src3c");
    copy_dir_all(&formal_dir(), &src3c);
    let m_path_c = src3c.join("kimi.plugin.json");
    let mut mc: Value = serde_json::from_str(&fs::read_to_string(&m_path_c).unwrap()).unwrap();
    mc["hooks"][0]["cwd"] = json!("/tmp");
    fs::write(&m_path_c, serde_json::to_string_pretty(&mc).unwrap()).unwrap();
    assert!(build_windows_package(&src3c, &bin, &tmp.path().join("out3c")).is_err());

    let (_t_keep, out_ok, _r_keep) = build_pkg("pkg05-ok");
    let selftest_md = fs::read_to_string(out_ok.join("commands/selftest.md")).unwrap();
    let code_lines: Vec<&str> = selftest_md
        .lines()
        .filter(|l| l.contains("lighthouse-tool.exe"))
        .collect();
    assert!(code_lines.iter().any(|l| l.starts_with(
        "\"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe\" selftest"
    )));
    for l in &code_lines {
        assert!(!l.contains("cargo"), "自检命令体不得含 cargo：{l}");
    }
    let fence_first = selftest_md
        .split("```bash\n")
        .nth(1)
        .and_then(|s| s.lines().next())
        .unwrap_or("");
    let first_tok = fence_first
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches('"');
    assert!(
        first_tok.ends_with("/bin/lighthouse-tool.exe")
            || first_tok.ends_with("bin/lighthouse-tool.exe")
    );
    assert!(fence_first.ends_with(" selftest"));
}

#[test]
fn l11a_mft01_audit_no_node_candidate_7_of_7_and_formal_1_of_6() {
    let tmp = TempDir::new("mft01");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let (_t, pkg, _rep) = build_pkg("mft01-pkg");

    let lib_rep = audit_no_node(&pkg);
    assert_eq!(lib_rep.pass, 7);
    assert_eq!(lib_rep.fail, 0);
    assert_eq!(lib_rep.run_blocked, 0);
    assert_eq!(lib_rep.decl_blocked, 0);

    let pkg_s = pkg.to_string_lossy().to_string();
    let (rc, stdout, stderr) = run_tool(&["audit-no-node", &pkg_s, "--json"], &home);
    assert_eq!(rc, 0, "stderr={stderr}");
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["pass"], 7);
    assert_eq!(v["fail"], 0);
    assert_eq!(v["run_blocked"], 0);
    assert_eq!(v["decl_blocked"], 0);

    let (rct, text_out, _) = run_tool(&["audit-no-node", &pkg_s], &home);
    assert_eq!(rct, 0);
    assert_eq!(
        text_out.trim_end().lines().last().unwrap_or(""),
        "结果：7/7 通过；运行面阻断 0；声明面阻断 0"
    );
    assert!(text_out.contains("结果：7/7 通过"));

    let _mf_guard = node280_ref::materialize_node280_fixture(&formal_dir());
    let formal = _mf_guard.path();
    let before = tree_files_sha(&formal);
    let fs_s = formal.to_string_lossy().to_string();
    let (rcf, jout, ferr) = run_tool(&["audit-no-node", &fs_s, "--json"], &home);
    assert_eq!(rcf, 1, "正式 2.8.0 包审计必须失败 exit 1；stderr={ferr}");
    let fv: Value = serde_json::from_str(&jout).unwrap();
    assert_eq!(fv["pass"], 1, "正式包应只有第 6 项 PASS：{fv}");
    assert_eq!(fv["fail"], 6);
    let (rcft, ft_out, _) = run_tool(&["audit-no-node", &fs_s], &home);
    assert_eq!(rcft, 1);
    assert!(
        ft_out.contains("结果：1/7 通过；运行面阻断 5；声明面阻断 1"),
        "text={ft_out}"
    );
    assert_eq!(before, tree_files_sha(&formal), "正式包审计全程只读未改");
}

#[test]
fn l11a_mft02_seven_audit_items_negative_matrix() {
    let tmp = TempDir::new("mft02");
    let base_pkg = tmp.path().join("base-pkg");
    build_windows_package(&formal_dir(), &locate_bin_dir(), &base_pkg).unwrap();

    let case_dir = |name: &str| -> PathBuf {
        let d = tmp.path().join(name);
        copy_dir_all(&base_pkg, &d);
        d
    };
    let item_ok = |root: &Path, n: u32| -> bool {
        let r = audit_no_node(root);
        r.items
            .iter()
            .find(|i| i.n == n)
            .map(|i| i.ok)
            .unwrap_or(false)
    };
    let assert_item_fails_and = |root: &Path, expected_n: u32, also_allowed_failing: &[u32]| {
        let r = audit_no_node(root);
        let target_item = r.items.iter().find(|i| i.n == expected_n).unwrap();
        assert!(
            !target_item.ok,
            "样本期望第 {expected_n} 项红，实测 PASS（{root:?}）"
        );
        assert!(r.fail >= 1 && r.pass + r.fail == 7);
        for i in &r.items {
            if i.n == expected_n || also_allowed_failing.contains(&i.n) {
                continue;
            }
            assert!(
                i.ok,
                "第 {expected_n} 项负样本意外污染第 {} 项（detail={}）",
                i.n, i.detail
            );
        }
    };

    // 1: .mjs and .js runtime files
    let c1 = case_dir("n1");
    fs::write(c1.join("evil.mjs"), b"// evil").unwrap();
    assert_item_fails_and(&c1, 1, &[]);
    let c1b = case_dir("n1b");
    fs::write(c1b.join("evil.js"), b"// evil js").unwrap();
    assert_item_fails_and(&c1b, 1, &[]);

    // 2: manifest command contains word node / .mjs (item 5 also red for node / missing target)
    let c2 = case_dir("n2");
    let mpath = c2.join("kimi.plugin.json");
    let mut mv: Value = serde_json::from_str(&fs::read_to_string(&mpath).unwrap()).unwrap();
    mv["mcpServers"]["lighthouse-assistant"]["command"] = json!("node");
    fs::write(&mpath, serde_json::to_string_pretty(&mv).unwrap()).unwrap();
    assert!(!item_ok(&c2, 2), "mcp command=node 第 2 项必须红");
    assert!(
        item_ok(&c2, 1) && item_ok(&c2, 3) && item_ok(&c2, 4) && item_ok(&c2, 6) && item_ok(&c2, 7)
    );

    let c2b = case_dir("n2b");
    let mpath_b = c2b.join("kimi.plugin.json");
    let mut mvb: Value = serde_json::from_str(&fs::read_to_string(&mpath_b).unwrap()).unwrap();
    mvb["hooks"][0]["command"] = json!(r".\bin\fake.mjs hook x");
    fs::write(&mpath_b, serde_json::to_string_pretty(&mvb).unwrap()).unwrap();
    assert!(!item_ok(&c2b, 2), "hook command 含 .mjs 第 2 项必须红");

    // 3: markdown declaration forbidden strings ("node " with space, "Node.js")
    let c3 = case_dir("n3");
    let mut rm = fs::read_to_string(c3.join("README.md")).unwrap();
    rm.push_str("\n需要 node 运行\n");
    fs::write(c3.join("README.md"), rm).unwrap();
    assert_item_fails_and(&c3, 3, &[]);
    assert!(audit_no_node(&c3).decl_blocked >= 1);
    assert_eq!(audit_no_node(&c3).run_blocked, 0);

    let c3b = case_dir("n3b");
    let mut sys_t = fs::read_to_string(c3b.join("SYSTEM.md")).unwrap();
    sys_t.push_str("\n依赖 Node.js 环境\n");
    fs::write(c3b.join("SYSTEM.md"), sys_t).unwrap();
    assert!(!item_ok(&c3b, 3), "Node.js 必须触发第 3 项红");
    assert!(audit_no_node(&c3b).decl_blocked >= 1);

    // 4: non-MZ file in bin/
    let c4 = case_dir("n4");
    fs::write(c4.join("bin/readme.txt"), b"not an exe").unwrap();
    assert_item_fails_and(&c4, 4, &[]);

    // 5: hook command path rule (./bin/... or leading quote before %KIMI_PLUGIN_ROOT%)
    let c5 = case_dir("n5");
    let mpath5 = c5.join("kimi.plugin.json");
    let mut m5: Value = serde_json::from_str(&fs::read_to_string(&mpath5).unwrap()).unwrap();
    m5["hooks"][0]["command"] = json!("./bin/lighthouse-tool.exe hook stop");
    fs::write(&mpath5, serde_json::to_string_pretty(&m5).unwrap()).unwrap();
    assert_item_fails_and(&c5, 5, &[]);

    let c5b = case_dir("n5b");
    let mpath5b = c5b.join("kimi.plugin.json");
    let mut m5b: Value = serde_json::from_str(&fs::read_to_string(&mpath5b).unwrap()).unwrap();
    m5b["hooks"][0]["command"] =
        json!("\"%KIMI_PLUGIN_ROOT%\\bin\\lighthouse-tool.exe\" hook stop");
    fs::write(&mpath5b, serde_json::to_string_pretty(&m5b).unwrap()).unwrap();
    assert_item_fails_and(&c5b, 5, &[]);

    // 6: npm.cmd / node.bat wrappers
    let c6 = case_dir("n6");
    fs::write(c6.join("npm.cmd"), b"@echo off").unwrap();
    assert_item_fails_and(&c6, 6, &[]);
    let c6b = case_dir("n6b");
    fs::write(c6b.join("node.bat"), b"@echo off").unwrap();
    assert_item_fails_and(&c6b, 6, &[]);

    // 7: command body line inside fence (`node foo.js`; also isolated `npm foo` which avoids item 3)
    let c7 = case_dir("n7");
    let mut s7 = fs::read_to_string(c7.join("commands/selftest.md")).unwrap();
    s7.push_str("\n```bash\nnode foo.js\n```\n");
    fs::write(c7.join("commands/selftest.md"), s7).unwrap();
    assert!(!item_ok(&c7, 7), "node foo.js 第 7 项必须红");
    assert!(audit_no_node(&c7).run_blocked >= 1);
    for other_n in [1, 2, 4, 5, 6] {
        assert!(item_ok(&c7, other_n), "第 {other_n} 项不应受命令体污染");
    }

    let c7b = case_dir("n7b");
    let mut s7b = fs::read_to_string(c7b.join("commands/selftest.md")).unwrap();
    s7b.push_str("\n```bash\nnpm foo\n```\n");
    fs::write(c7b.join("commands/selftest.md"), s7b).unwrap();
    assert_item_fails_and(&c7b, 7, &[]);
}

#[test]
fn l11a_sys01_system_prefix_fidelity_and_titles() {
    let (_t, out, _r) = build_pkg("sys01");
    let bytes = fs::read(out.join("SYSTEM.md")).unwrap();
    assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    let cand = String::from_utf8(bytes).unwrap();
    assert!(!cand.contains('\r'), "SYSTEM.md 不得含 CR");
    assert!(
        cand.len() < 32_768 && cand.len() < 32_000,
        "SYSTEM.md 字节数 {} 必须 < 32000",
        cand.len()
    );

    let base_clean = ensure_single_trailing_lf(&normalize_lf(SYSTEM_BASE_TEMPLATE));
    assert!(
        cand.starts_with(&base_clean),
        "candidate 必须以 base_clean 开头"
    );
    assert_eq!(&cand[..base_clean.len()], base_clean.as_str());
    assert!(!base_clean.contains(concat!("OLD", "_46")));
    let pkg_src =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/package.rs")).unwrap();
    assert!(
        !pkg_src.contains(concat!("OLD", "_46")),
        "src/package.rs 不得残留旧补丁常量名"
    );
    assert!(pkg_src.contains("SYSTEM_BASE_TEMPLATE"));
    assert!(!base_clean.contains("**交班时必须判定工作线**"));

    let mut last_pos = 0usize;
    for title in SECTION_TITLES {
        assert_eq!(
            cand.matches(title).count(),
            1,
            "标题 {title} 必须恰好出现一次"
        );
        let pos = cand.find(title).unwrap();
        assert!(pos >= last_pos, "五段标题顺序必须递增");
        assert!(pos >= base_clean.len());
        last_pos = pos;
    }
    assert!(cand.lines().count() > base_clean.lines().count());
    assert!(validate_system_budget(&base_clean, &cand).is_ok());
    assert_eq!(cand.matches("**交班时声明工作线与意图**").count(), 1);
    assert!(!cand.contains("**交班时必须判定工作线**"));
    assert!(cand.contains("【灯塔自动提醒 · 非用户输入】"));
    assert!(
        cand.lines()
            .any(|l| l.starts_with("- **L15 自动换窗与压缩后提醒识别**")),
        "候选须含 L15_SYSTEM_LINE 行"
    );
}

#[test]
fn l11a_sys02_system_line_budget_dual_and_negative() {
    let (_t, out, _r) = build_pkg("sys02");
    let cand = fs::read_to_string(out.join("SYSTEM.md")).unwrap();
    let base_clean = ensure_single_trailing_lf(&normalize_lf(SYSTEM_BASE_TEMPLATE));
    let suffix = cand
        .strip_prefix(&base_clean)
        .expect("suffix after base_clean");

    let mut counts = Vec::new();
    for (k, title) in SECTION_TITLES.iter().enumerate() {
        let start = suffix.find(title).expect("section title in suffix");
        let end = if k + 1 < SECTION_TITLES.len() {
            suffix.find(SECTION_TITLES[k + 1]).expect("next title")
        } else {
            suffix.len()
        };
        let sec = suffix[start..end].trim_end_matches('\n');
        let n = sec.lines().filter(|l| !l.trim().is_empty()).count();
        assert!(
            n >= 1 && n <= SECTION_BUDGETS[k],
            "段 {k} 非空行 {n} 超预算"
        );
        counts.push(n);
    }
    let nonblank_sum: usize = counts.iter().sum();
    assert!(nonblank_sum <= 64);

    let suffix_no_last_lf = suffix.strip_suffix('\n').unwrap();
    let physical = suffix_no_last_lf.split('\n').count();
    assert!(physical <= 64, "suffix 物理行 {physical} 超 64");
    assert_eq!(
        suffix.lines().filter(|l| !l.trim().is_empty()).count(),
        nonblank_sum
    );
    let (ret_nb, ret_ph) =
        validate_system_budget(&base_clean, &cand).expect("validate_system_budget Ok");
    assert_eq!(ret_nb, nonblank_sum);
    assert_eq!(ret_ph, physical);
    assert_eq!(
        counts[0],
        SEC_INTENT.lines().filter(|l| !l.trim().is_empty()).count() + 1,
        "段 6 非空行＝SEC_INTENT 行数＋运行时提醒常量行"
    );

    let mk_candidate = |s1: &str, s2: &str, extra_blanks: usize, tail_pad: &str| -> String {
        let mut s = String::new();
        s.push_str(&base_clean);
        s.push('\n');
        s.push_str(s1);
        for _ in 0..extra_blanks {
            s.push_str("\n\n");
        }
        s.push_str("\n\n");
        s.push_str(s2);
        s.push_str("\n\n");
        s.push_str(SEC_INDUCTION);
        s.push_str("\n\n");
        s.push_str(SEC_CONTINUATION);
        s.push_str("\n\n");
        s.push_str(SEC_TRACE);
        if !tail_pad.is_empty() {
            s.push('\n');
            s.push_str(tail_pad);
        }
        s.push('\n');
        s
    };

    let nonblank_of = |t: &str| t.lines().filter(|l| !l.trim().is_empty()).count();
    let cur1 = nonblank_of(SEC_INTENT);
    assert!(cur1 <= SECTION_BUDGETS[0]);
    let mut s1_over = SEC_INTENT.to_string();
    for _ in 0..(SECTION_BUDGETS[0] + 1 - cur1) {
        s1_over.push_str("\n- over");
    }
    let e1 = validate_system_budget(&base_clean, &mk_candidate(&s1_over, SEC_SCOPE, 0, ""))
        .expect_err("s1 over budget must fail");
    assert!(
        e1.contains("非空行数") && e1.contains(&format!("非空行数 {}", SECTION_BUDGETS[0] + 1)),
        "err={e1}"
    );

    let cur2 = nonblank_of(SEC_SCOPE);
    assert!(cur2 <= SECTION_BUDGETS[1]);
    let mut s2_over = SEC_SCOPE.to_string();
    for _ in 0..(SECTION_BUDGETS[1] + 1 - cur2) {
        s2_over.push_str("\n- over");
    }
    let e2 = validate_system_budget(&base_clean, &mk_candidate(SEC_INTENT, &s2_over, 0, ""))
        .expect_err("s2 over budget must fail");
    assert!(
        e2.contains("非空行数") && e2.contains(&format!("非空行数 {}", SECTION_BUDGETS[1] + 1)),
        "err={e2}"
    );

    let ep_cand = mk_candidate(SEC_INTENT, SEC_SCOPE, 40, "");
    let ep_phys = ep_cand
        .strip_prefix(&base_clean)
        .unwrap()
        .strip_suffix('\n')
        .unwrap()
        .split('\n')
        .count();
    assert!(ep_phys > 64, "前置非恒真：构造物理行 {ep_phys} > 64");
    let ep = validate_system_budget(&base_clean, &ep_cand).expect_err("physical > 64 must fail");
    assert!(ep.contains("物理行数"), "err={ep}");

    let huge_line = "字".repeat(40_000);
    let eb = validate_system_budget(
        &base_clean,
        &mk_candidate(SEC_INTENT, SEC_SCOPE, 0, &huge_line),
    )
    .expect_err("bytes >= 32768 must fail");
    assert!(eb.contains("字节数"), "err={eb}");
}

#[test]
fn l11a_sys03_system_five_sections_required_tokens() {
    let cand = build_candidate_system().unwrap();
    let section = |idx: usize| -> &str {
        let start = cand.find(SECTION_TITLES[idx]).unwrap();
        let end = if idx + 1 < SECTION_TITLES.len() {
            cand.find(SECTION_TITLES[idx + 1]).unwrap()
        } else {
            cand.len()
        };
        &cand[start..end]
    };

    let s1 = section(0);
    for tok in [
        "`complete`",
        "`material_gap`",
        "`hard_stop`",
        "G-TARGET",
        "G-SCOPE",
        "G-IRREV",
        "G-CONFLICT",
        "G-PERM",
        "intent_gate",
        "`ask`",
        "`self_fill`",
        "`off`",
        "预算",
        "Stop",
        "record_intent_review",
        "G-CONFIRM",
        "mode_action",
        "intent_gate_scope_default",
        "原话",
        "self_fill",
        "不占",
        lh_core::copy::INTENT_GATE_REMINDER,
    ] {
        assert!(s1.contains(tok), "段1缺 token: {tok}");
    }

    let s2 = section(1);
    for tok in [
        "A 局部",
        "B 直接相关",
        "C 跨出",
        "破坏性",
        "外部副作用",
        "正式接入",
        "凭据",
        "用户决策物",
        "依赖变更",
        "任务本身授权",
        "仍走 C 级",
        "max_files",
        "task_total_files",
        "max_scope_extensions",
        "begin_write_batch",
        "vcs_clean",
        "backup_verified",
        "unavailable",
        "write_scope",
        "extend_of",
        "deny_actions",
        "downgraded_advisory",
        "6 类",
        "delete_non_temp",
        "restore_enforcement",
        "purpose",
        "task_product",
        "budget_used",
        "不可直接照填",
        "quote_verify",
        "原话核验",
    ] {
        assert!(s2.contains(tok), "段2缺 token: {tok}");
    }

    let s3 = section(2);
    for tok in [
        "N1",
        "N2",
        "N3",
        "N4",
        "N5",
        "N6",
        "结构不漏",
        "不是语义正确",
        "verbatim_items",
        "inferred",
        "missing",
        "explicit_constraints",
        "duplicate_of",
        "why_blocking",
        "record_task_induction",
        "excluded",
        "dedupe_map",
    ] {
        assert!(s3.contains(tok), "段3缺 token: {tok}");
    }

    let s4 = section(3);
    for tok in [
        "record_continuation_directive",
        "user_message_authorizes_continue",
        "user_continue_quote",
        "优先级",
        "本轮用户消息 > 持续指令",
        "待用户拍板",
        "不覆盖",
        "source_quote",
        "continuation_enabled=false",
        "原话",
        "机械",
        "resume_decision",
    ] {
        assert!(s4.contains(tok), "段4缺 token: {tok}");
    }

    let s5 = section(4);
    for tok in [
        "trace_archive",
        "trace_relay",
        "trace_wire",
        "trace_artifacts",
        ".lighthouse/goals/",
        ".lighthouse/relay/",
        "wire.jsonl",
        "落盘产物",
        "先查再答",
        "先定位再精读",
        "压缩后先复核",
        "suggested_order",
        "cursor",
        "found=false",
        "interrupted",
        "prompt.completed.reason",
        "trace_enabled=false",
        "context_switch",
    ] {
        assert!(s5.contains(tok), "段5缺 token: {tok}");
    }

    for stale in [
        "五个封闭缺口码",
        "默认 5 类",
        "本片无自动重开入口",
        "quote 只审计不判语义",
        "未过闸/缺 `intent` 只非阻断提醒一次",
        "intent_prompted",
        "extend_write_scope",
        "禁止让新窗口顺推项目生产",
        "若本窗口改的是技能/插件/脚本",
        "只有确实在做项目生产",
        "工作线不是 `production`",
    ] {
        assert!(!cand.contains(stale), "候选含旧口径/禁句 {stale:?}");
    }
}

#[test]
fn l11a_doc01_docs_content_contracts() {
    let (_t, out, _r) = build_pkg("doc01");

    let all_files = tree_files_sha(&out);
    assert_eq!(all_files.len(), 10);
    for (rel, size, _) in &all_files {
        assert!(*size > 0, "10 个包文件均须非空：{rel}");
        if !rel.ends_with(".exe") {
            let b = fs::read(out.join(rel)).unwrap();
            assert!(!b.starts_with(&[0xEF, 0xBB, 0xBF]), "{rel} 含 BOM");
            assert!(!b.contains(&b'\r'), "{rel} 含 CR");
            assert!(
                b.ends_with(b"\n") && !b.ends_with(b"\n\n"),
                "{rel} 末尾非恰一个 LF"
            );
            let t = String::from_utf8(b).unwrap();
            let low = t.to_ascii_lowercase();
            assert!(
                !low.contains("node ") && !low.contains("node.js") && !low.contains(".mjs"),
                "{rel} 含禁词"
            );
        }
    }

    let c9_bans = [
        "禁止让新窗口顺推项目生产",
        "若本窗口改的是技能/插件/脚本",
        "只有确实在做项目生产",
        "工作线不是 `production`",
    ];
    let readme = fs::read_to_string(out.join("README.md")).unwrap();
    assert!(!readme.contains("只需要本机有 Node.js"));
    assert!(!readme.contains("- **复工判定**：工作线不是 production"));
    assert!(!readme.contains("确认 Node ≥18 在 PATH"));
    assert!(!readme.contains("2.5 实测 MCP 冷启动"));
    assert!(!readme.contains("selftest.mjs"));
    assert!(readme.contains("共 **17** 个工具：基础 6＋治理 6＋过程真相 4＋持续指令 1"));
    assert!(
        readme.contains("## 版本兼容")
            && readme.contains("自包含口径边界")
            && readme.contains("`kimi.exe`")
    );
    assert!(readme.contains("deploy --from") && readme.contains("rollback --from"));
    assert!(readme.contains("`resume_decision`") && readme.contains("L14 兼容面"));
    for tok in ["G-CONFIRM", "restore_enforcement", "12,000", "16,000"] {
        assert!(readme.contains(tok), "README 缺新合同 token {tok}");
    }
    for bad in c9_bans {
        assert!(!readme.contains(bad), "README 含 C-9 禁句 {bad}");
    }
    let tool_section = readme
        .split_once("## MCP 工具一览")
        .unwrap()
        .1
        .split("\n## ")
        .next()
        .unwrap();
    for name in BASE_6_TOOLS
        .into_iter()
        .chain(GOV_6_TOOLS)
        .chain(TRACE_4_TOOLS)
        .chain(["record_continuation_directive"])
    {
        assert!(
            tool_section.contains(&format!("| `{name}` |")),
            "README 工具表缺 {name}"
        );
    }
    let rows_count = tool_section
        .lines()
        .filter(|l| l.starts_with("| `"))
        .count();
    assert_eq!(rows_count, 17, "README MCP 工具表必须恰有 17 行工具");

    let skill = fs::read_to_string(out.join("skills/lighthouse-protocol/SKILL.md")).unwrap();
    assert!(
        skill.starts_with("---\n"),
        "SKILL frontmatter 起始 --- 保留"
    );
    let fm_end = skill[4..].find("\n---").unwrap() + 4;
    let fm = &skill[..fm_end];
    assert!(
        fm.contains("name: lighthouse-protocol") && fm.contains("description:"),
        "frontmatter 键保留"
    );
    assert!(!skill.contains("改技能/插件时声明 `toolchain + await_user`；"));
    assert!(skill.contains("改技能/插件时 `work_line` 填 `toolchain`"));
    assert!(!skill.contains("**复工判定（2.2 增，先做）**"));
    assert!(skill.contains("0. **复工判定**：优先看接力包「〇」里插件生成的 `resume_decision`"));
    assert!(!skill.contains("**工具链改进线默认 `await_user`**"));
    assert!(skill.contains("非 production 线按 `default_ask` 保守停问"));
    assert!(!skill.contains("assistant/selftest.mjs"));
    assert!(skill.contains("bin/lighthouse-tool.exe\" selftest"));
    assert!(!skill.contains("需要 Node.js ≥ 18"));
    assert!(skill.contains("本包为 Windows 原生可执行自包含包"));
    for tok in [
        "12,000",
        "16,000",
        "安全黑名单与写集治理",
        "resume_decision",
    ] {
        assert!(skill.contains(tok), "SKILL 缺新合同 token {tok}");
    }
    assert!(!skill.contains("PostToolUse` 跳过") && !skill.contains("PostToolUse 跳过"));
    for bad in c9_bans {
        assert!(!skill.contains(bad), "SKILL 含 C-9 禁句 {bad}");
    }

    let init_md = fs::read_to_string(out.join("commands/init.md")).unwrap();
    assert!(!init_md.contains("**工具链改进线一律 `await_user`**"));
    assert!(init_md.contains("**工作线只定允许域**") && init_md.contains("`resume_decision`"));
    assert!(init_md.contains("resume_decision"));
    for bad in c9_bans {
        assert!(!init_md.contains(bad), "init.md 含 C-9 禁句 {bad}");
    }

    let selftest_md = fs::read_to_string(out.join("commands/selftest.md")).unwrap();
    let expected_cmd =
        "\"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe\" selftest";
    assert!(
        selftest_md
            .lines()
            .any(|l| l == expected_cmd || l.starts_with(expected_cmd))
    );
    assert!(
        selftest_md.contains("selftest --real`") && selftest_md.contains("Rust 原生自检共 302 项")
    );
    assert!(!selftest_md.contains("selftest.mjs"));
    let audit = audit_no_node(&out);
    assert!(
        audit.items.iter().find(|i| i.n == 7).unwrap().ok,
        "第 7 项命令体审计须 PASS"
    );

    let status_cand = fs::read(out.join("commands/status.md")).unwrap();
    let status_base = fs::read(formal_dir().join("commands/status.md")).unwrap();
    assert_eq!(
        status_cand, status_base,
        "commands/status.md 必须与 base 原字节相等"
    );

    let assets_b = fs::read(out.join("assets/接手必读模板.md")).unwrap();
    assert_eq!(assets_b, lh_cli::init::TEMPLATE.as_bytes());
    let tpl_text = String::from_utf8(assets_b).unwrap();
    for tok in ["12,000", "16,000", "- **本轮工作线**：⚠ 待确认", "⚠ 待确认"] {
        assert!(tpl_text.contains(tok), "包内模板缺 {tok}");
    }
    assert!(!tpl_text.contains("工作线不是 `production`"));
    assert!(!tpl_text.contains("**判定规则**：工作线不是"));
}

fn assert_untouched_lines_preserved(
    base: &str,
    candidate: &str,
    old_blocks: &[&str],
    min_checked: usize,
) -> usize {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for old in old_blocks {
        let count = base.matches(old).count();
        assert_eq!(count, 1, "base 中锚点出现次数应为 1，实测 {count}: {old}");
        let start = base.find(old).unwrap();
        ranges.push((start, start + old.len()));
    }
    let mut line_starts: Vec<(usize, &str)> = Vec::new();
    let mut off = 0usize;
    for part in base.split_inclusive('\n') {
        let line = part.strip_suffix('\n').unwrap_or(part);
        line_starts.push((off, line));
        off += part.len();
    }
    let cand_wrapped = format!("\n{candidate}");
    let mut cursor = 0usize;
    let mut checked = 0usize;
    for (lstart, line) in line_starts {
        let lend = lstart + line.len();
        let is_anchored = ranges.iter().any(|(rs, re)| lstart < *re && lend > *rs);
        if is_anchored || line.trim().is_empty() {
            continue;
        }
        let needle = format!("\n{line}\n");
        let pos = cand_wrapped[cursor..]
            .find(&needle)
            .unwrap_or_else(|| panic!("未改 base 行未按原顺序在新文档保留：{line}"));
        cursor += pos + 1;
        checked += 1;
    }
    assert!(
        checked >= min_checked,
        "非空未改行断言数过少（{checked} < {min_checked}），疑似测试退化"
    );
    checked
}

#[test]
fn l11a_doc02_docs_minimal_diff_preservation() {
    let (_t, out, _r) = build_pkg("doc02");
    let base_dir = formal_dir();

    let expected_untouched = |base: &str, olds: &[&str]| -> usize {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for old in olds {
            assert_eq!(base.matches(old).count(), 1, "base anchor count != 1");
            let s = base.find(old).unwrap();
            ranges.push((s, s + old.len()));
        }
        let mut off = 0usize;
        let mut n = 0usize;
        for part in base.split_inclusive('\n') {
            let line = part.strip_suffix('\n').unwrap_or(part);
            let lend = off + line.len();
            let anchored = ranges.iter().any(|(rs, re)| off < *re && lend > *rs);
            if !anchored && !line.trim().is_empty() {
                n += 1;
            }
            off += part.len();
        }
        n
    };

    let r_blocks: Vec<&str> = README_EDITS.iter().map(|(o, _)| *o).collect();
    let s_blocks: Vec<&str> = SKILL_EDITS.iter().map(|(o, _)| *o).collect();
    let i_blocks: Vec<&str> = INIT_EDITS.iter().map(|(o, _)| *o).collect();
    let st_blocks: Vec<&str> = SELFTEST_MD_EDITS.iter().map(|(o, _)| *o).collect();

    let base_readme = fs::read_to_string(base_dir.join("README.md")).unwrap();
    let new_readme = fs::read_to_string(out.join("README.md")).unwrap();
    let readme_expected = expected_untouched(&base_readme, &r_blocks);
    let readme_checked = assert_untouched_lines_preserved(&base_readme, &new_readme, &r_blocks, 45);
    assert_eq!(readme_checked, readme_expected);
    assert!(
        readme_expected >= 45,
        "README untouched nonblank {readme_expected} >= 45"
    );

    let r_old_4 = README_EDITS[3].0;
    for gone in [
        README_EDITS[0].0,
        README_EDITS[5].0,
        README_EDITS[6].0,
        README_EDITS[7].0,
        README_EDITS[9].0,
        README_EDITS[11].0,
    ] {
        assert!(
            !new_readme.contains(gone),
            "被整段替换的旧块不应残留：{gone}"
        );
    }
    assert!(
        new_readme.contains(r_old_4),
        "R4 插入型保留原 request_window_switch 行"
    );

    let base_skill =
        fs::read_to_string(base_dir.join("skills/lighthouse-protocol/SKILL.md")).unwrap();
    let new_skill = fs::read_to_string(out.join("skills/lighthouse-protocol/SKILL.md")).unwrap();
    let skill_expected = expected_untouched(&base_skill, &s_blocks);
    let skill_checked = assert_untouched_lines_preserved(&base_skill, &new_skill, &s_blocks, 85);
    assert_eq!(skill_checked, skill_expected);
    assert!(
        skill_expected >= 85,
        "SKILL untouched nonblank {skill_expected} >= 85"
    );

    let base_init = fs::read_to_string(base_dir.join("commands/init.md")).unwrap();
    let new_init = fs::read_to_string(out.join("commands/init.md")).unwrap();
    let init_expected = expected_untouched(&base_init, &i_blocks);
    let init_checked = assert_untouched_lines_preserved(&base_init, &new_init, &i_blocks, 14);
    assert_eq!(init_checked, init_expected);
    assert!(init_expected >= 14);

    let base_selftest = fs::read_to_string(base_dir.join("commands/selftest.md")).unwrap();
    let new_selftest = fs::read_to_string(out.join("commands/selftest.md")).unwrap();
    let st_expected = expected_untouched(&base_selftest, &st_blocks);
    let st_checked = assert_untouched_lines_preserved(&base_selftest, &new_selftest, &st_blocks, 5);
    assert_eq!(st_checked, st_expected);
    assert!(st_expected >= 5);

    let all_expected_kept = readme_checked + skill_checked + init_checked + st_checked;
    assert!(
        all_expected_kept > 150,
        "untouched total {all_expected_kept}"
    );
}
