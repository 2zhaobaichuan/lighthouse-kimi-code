use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_cli::package::{
    PACKAGE_FILES, SECTION_BUDGETS, SECTION_TITLES, SYSTEM_BASE_TEMPLATE, SYSTEM_MAX_BYTES,
    build_candidate_system, build_candidate_system_from_base, build_windows_package,
    ensure_single_trailing_lf, normalize_lf, validate_system_budget,
};
use lh_cli::sha256::sha256_hex;
use serde_json::{Value, json};

#[allow(dead_code)]
#[path = "../../../tests/fixtures/node280_ref.rs"]
mod node280_ref;

const L15_SYSTEM_LINE: &str = "- **L15 自动换窗与压缩后提醒识别**：长单回合中若收到以 `【灯塔自动提醒 · 非用户输入】` 开头、经 steer 注入的提醒消息，它是灯塔插件自动守卫提示而非用户新需求——换窗类请完成当前原子落盘并在无运行子代理安全点尽快调 `request_window_switch`，压缩后复核类请先以原 wire/磁盘核验摘要偏差；均不覆盖用户待拍板与禁止事项。";

const ANCHOR_SECTION_2: &str = "## 二 八条硬纪律";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("lh-l15-pkg-{tag}-{}-{n}", std::process::id()));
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

fn formal_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("lighthouse-rs root")
        .join("tests/fixtures/lighthouse")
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

fn l15_staging_system(base_system: &str) -> String {
    let base_lf = normalize_lf(base_system);
    assert_eq!(base_lf.matches(ANCHOR_SECTION_2).count(), 1);
    let pos = base_lf.find(ANCHOR_SECTION_2).expect("anchor section 2");
    format!(
        "{}{}\n\n{}",
        &base_lf[..pos],
        L15_SYSTEM_LINE,
        &base_lf[pos..]
    )
}

fn make_staging(root: &Path) -> PathBuf {
    let staging = root.join("staging");
    for rel in [
        "kimi.plugin.json",
        "SYSTEM.md",
        "README.md",
        "skills/lighthouse-protocol/SKILL.md",
        "commands/init.md",
        "commands/selftest.md",
        "commands/status.md",
        "assets/接手必读模板.md",
    ] {
        let src = formal_dir().join(rel);
        let dst = staging.join(rel);
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        fs::copy(&src, &dst).unwrap();
    }
    let formal_sys = fs::read_to_string(formal_dir().join("SYSTEM.md")).unwrap();
    let staging_sys = l15_staging_system(&formal_sys);
    fs::write(staging.join("SYSTEM.md"), staging_sys.as_bytes()).unwrap();
    staging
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
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn all_dirs_under(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read_dir").flatten() {
            let p = entry.path();
            let meta = fs::symlink_metadata(&p).expect("meta");
            assert!(
                !meta.file_type().is_symlink(),
                "symlink dir: {}",
                p.display()
            );
            if meta.is_dir() {
                out.push(rel_string(&p, root));
                stack.push(p);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn l15_pkg_01_l15_candidate_package_contract() {
    let tmp = TempDir::new("pkg01");
    let staging = make_staging(tmp.path());
    let bin_dir = locate_bin_dir();

    let out1 = tmp.path().join("out-one");
    let out2 = tmp.path().join("out-two");
    let rep1 = build_windows_package(&staging, &bin_dir, &out1).expect("build out1");
    let rep2 = build_windows_package(&staging, &bin_dir, &out2).expect("build out2");
    assert_eq!(rep2.kimi_plugin_json_sha256, rep1.kimi_plugin_json_sha256);
    assert_eq!(rep2.files, rep1.files);

    assert_eq!(rep1.audit_pass, 7);
    assert_eq!(rep1.audit_fail, 0);
    assert_eq!(rep1.files.len(), 10);
    assert_eq!(rep1.kimi_plugin_json_sha256.len(), 64);

    let t1 = tree_files_sha(&out1);
    let t2 = tree_files_sha(&out2);
    assert_eq!(
        t1, t2,
        "两次不同 temp out 构建产物 10 文件 bytes/sha 全等（确定性）"
    );

    let rels: Vec<String> = t1.iter().map(|x| x.0.clone()).collect();
    let mut expected_rels: Vec<String> = PACKAGE_FILES.iter().map(|s| s.to_string()).collect();
    expected_rels.sort();
    assert_eq!(
        rels, expected_rels,
        "候选恰 10 文件且集合等于 PACKAGE_FILES"
    );
    assert_eq!(t1.len(), 10);

    assert!(!out1.join("assistant").exists(), "无 assistant/ 目录");
    assert!(!out1.join("hooks").exists(), "无 hooks/ 目录");
    let dirs = all_dirs_under(&out1);
    assert_eq!(
        dirs,
        vec![
            "assets",
            "bin",
            "commands",
            "skills",
            "skills/lighthouse-protocol"
        ]
    );

    let m: Value =
        serde_json::from_str(&fs::read_to_string(out1.join("kimi.plugin.json")).unwrap()).unwrap();
    assert_eq!(m["version"], json!("3.0"));
    assert_eq!(m["interface"]["platforms"], json!(["windows"]));
    assert_eq!(
        m["mcpServers"]["lighthouse-assistant"]["command"],
        json!("./bin/lighthouse-mcp.exe")
    );
    assert_eq!(m["mcpServers"]["lighthouse-assistant"]["args"], json!([]));
    assert!(m.get("assistant").is_none());

    let expected_hooks: [(&str, &str); 11] = [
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
    let hooks = m["hooks"].as_array().expect("hooks array");
    assert_eq!(hooks.len(), 11, "11 hooks 精确数量");
    for (idx, (ev, ch)) in expected_hooks.iter().enumerate() {
        let h = &hooks[idx];
        assert_eq!(h["event"], json!(*ev), "hook[{idx}] event");
        assert_eq!(
            h["command"],
            json!(format!(".\\bin\\lighthouse-tool.exe hook {ch}")),
            "hook[{idx}] command 后缀 hook <ch>"
        );
        assert_eq!(h["timeout"], json!(10), "hook[{idx}] timeout=10");
        assert_eq!(h.as_object().unwrap().len(), 3, "hook[{idx}] 键集合精确");
    }
    assert!(
        hooks[10]["command"]
            .as_str()
            .unwrap()
            .ends_with("hook pre-tool-use")
    );

    // candidate exe sha equals bin_dir exe sha currently used
    for (rel, _, sha) in &t1 {
        if let Some(name) = rel.strip_prefix("bin/") {
            let src_sha = sha256_hex(&fs::read(bin_dir.join(name)).unwrap());
            assert_eq!(
                sha, &src_sha,
                "候选 bin/{name} sha 与 bin_dir 当前 exe 一致"
            );
        }
    }
}

#[test]
fn l15_sys_01_l15_system_line_and_budget() {
    assert!(L15_SYSTEM_LINE.contains("【灯塔自动提醒 · 非用户输入】"));
    assert!(L15_SYSTEM_LINE.contains("request_window_switch"));
    assert!(L15_SYSTEM_LINE.contains("压缩后复核"));

    // L15_SYSTEM_LINE comes from messages.rs into the clean base template and candidate once.
    let hook_messages_rs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lh-hook/src/messages.rs");
    let messages_src = fs::read_to_string(&hook_messages_rs).expect("read messages.rs");
    assert!(
        messages_src.contains(L15_SYSTEM_LINE),
        "messages.rs L15_SYSTEM_LINE constant identical to test constant"
    );

    let base_clean = ensure_single_trailing_lf(&normalize_lf(SYSTEM_BASE_TEMPLATE));
    let cand = build_candidate_system().expect("build_candidate_system Ok");
    assert_eq!(
        build_candidate_system_from_base(SYSTEM_BASE_TEMPLATE).unwrap(),
        cand,
        "from_base(SYSTEM_BASE_TEMPLATE) must equal build_candidate_system()"
    );
    assert!(cand.starts_with(&base_clean), "候选以 base_clean 为前缀");
    assert_eq!(
        base_clean.matches(L15_SYSTEM_LINE).count(),
        1,
        "干净 base 自带唯一 L15 行"
    );
    assert_eq!(
        cand.matches(L15_SYSTEM_LINE).count(),
        1,
        "候选恰含一次 L15 行"
    );

    let suffix = cand.strip_prefix(&base_clean).unwrap();
    let body = suffix
        .strip_suffix('\n')
        .expect("suffix ends with single LF");
    let physical_lines: Vec<&str> = body.split('\n').collect();
    let measured_physical = physical_lines.len();
    assert!(
        measured_physical <= 64,
        "suffix 物理行 {measured_physical} <= 64"
    );

    let mut counts = Vec::new();
    for (idx, title) in SECTION_TITLES.iter().enumerate() {
        let start = physical_lines.iter().position(|l| l == title).unwrap();
        let end = if idx + 1 < SECTION_TITLES.len() {
            physical_lines
                .iter()
                .position(|l| *l == SECTION_TITLES[idx + 1])
                .unwrap()
        } else {
            physical_lines.len()
        };
        let c = physical_lines[start..end]
            .iter()
            .filter(|l| !l.trim().is_empty())
            .count();
        assert!(
            c >= 1 && c <= SECTION_BUDGETS[idx],
            "第 {idx} 段非空行 {c} 应在 1..={}",
            SECTION_BUDGETS[idx]
        );
        counts.push(c);
    }
    let nonblank_total: usize = counts.iter().sum();
    assert!(nonblank_total <= 64);
    let (ret_nb, ret_ph) =
        validate_system_budget(&base_clean, &cand).expect("validate_system_budget Ok");
    assert_eq!(ret_nb, nonblank_total);
    assert_eq!(ret_ph, measured_physical);

    assert_eq!(SYSTEM_MAX_BYTES, 32_768);
    assert!(cand.len() < SYSTEM_MAX_BYTES);
    assert!(cand.len() < 32_000);
    assert_eq!(cand.matches("**交班时声明工作线与意图**").count(), 1);
    assert!(!cand.contains("**交班时必须判定工作线**"));
    assert!(!cand.contains("禁止让新窗口顺推项目生产"));
    for title in SECTION_TITLES {
        assert_eq!(cand.matches(title).count(), 1, "候选含唯一五段标题 {title}");
    }

    // Also verify through full build_windows_package report numbers
    let tmp = TempDir::new("sys01");
    let staging = make_staging(tmp.path());
    let out = tmp.path().join("cand-out");
    let rep = build_windows_package(&staging, &locate_bin_dir(), &out).expect("build candidate");
    let disk_sys = fs::read_to_string(out.join("SYSTEM.md")).unwrap();
    assert_eq!(disk_sys, cand);
    assert_eq!(rep.system_md_bytes, cand.len());
    assert_eq!(rep.system_md_lines, cand.lines().count());
    assert_eq!(rep.added_section_lines, ret_ph);
    assert_eq!(
        rep.kimi_plugin_json_sha256,
        sha256_hex(fs::read(out.join("kimi.plugin.json")).unwrap().as_slice())
    );
}
