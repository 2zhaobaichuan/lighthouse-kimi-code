//! F2 packaged copy & template contract (B0-2, B0-safe pre-existing public APIs only).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_cli::audit_no_node::audit_no_node;
use lh_cli::init::TEMPLATE;
use lh_cli::package::{PACKAGE_FILES, SECTION_BUDGETS, SECTION_TITLES, build_windows_package};

const L15_LINE: &str = "- **L15 自动换窗与压缩后提醒识别**：长单回合中若收到以 `【灯塔自动提醒 · 非用户输入】` 开头、经 steer 注入的提醒消息，它是灯塔插件自动守卫提示而非用户新需求——换窗类请完成当前原子落盘并在无运行子代理安全点尽快调 `request_window_switch`，压缩后复核类请先以原 wire/磁盘核验摘要偏差；均不覆盖用户待拍板与禁止事项。";

const C9_BANNED: [&str; 4] = [
    "禁止让新窗口顺推项目生产",
    "若本窗口改的是技能/插件/脚本",
    "只有确实在做项目生产",
    "工作线不是 `production`",
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("lh-f2-copy-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Self(p)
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
        .unwrap()
        .join("tests/fixtures/lighthouse")
}

fn locate_bin_dir() -> PathBuf {
    let cur = std::env::current_exe().unwrap();
    for anc in cur.ancestors() {
        if anc.join("lighthouse-mcp.exe").is_file() && anc.join("lighthouse-tool.exe").is_file() {
            return anc.to_path_buf();
        }
    }
    panic!(
        "lighthouse-mcp.exe / lighthouse-tool.exe not found near {}",
        cur.display()
    );
}

fn build_once(tag: &str) -> (TempDir, PathBuf) {
    let tmp = TempDir::new(tag);
    let out = tmp.0.join("pkg");
    let rep = build_windows_package(&formal_dir(), &locate_bin_dir(), &out)
        .expect("build_windows_package must succeed");
    assert_eq!(rep.audit_pass, 7, "{rep:?}");
    assert_eq!(rep.audit_fail, 0, "{rep:?}");
    (tmp, out)
}

fn read_text(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

fn assert_no_c9(label: &str, text: &str) {
    for bad in C9_BANNED {
        assert!(!text.contains(bad), "{label} contains banned {bad:?}");
    }
    assert!(
        !text.contains("工作线不是 production，或接管意图"),
        "{label} old unquoted rule"
    );
    assert!(
        !text.contains("intent_prompted"),
        "{label} internal field leaked"
    );
    assert!(
        !text.contains(concat!("extend_", "write_scope")),
        "{label} fake tool name"
    );
}

#[test]
fn package_structure_hygiene_and_template_placeholders_baseline() {
    let (_tmp, out) = build_once("baseline");
    for rel in PACKAGE_FILES {
        assert!(out.join(rel).is_file(), "missing package file {rel}");
    }
    assert_eq!(PACKAGE_FILES.len(), 10);
    let rep = audit_no_node(&out);
    assert_eq!((rep.pass, rep.fail), (7, 0), "audit_no_node must be 7/7");
    assert!(!out.join("assistant").exists());
    assert!(!out.join("hooks").exists());
    let mut stack = vec![out.clone()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let name = p.to_string_lossy().to_string();
                assert!(!name.ends_with(".mjs") && !name.ends_with(".cjs"), "{name}");
            }
        }
    }
    let assets = fs::read(out.join("assets/接手必读模板.md")).unwrap();
    assert_eq!(
        assets,
        TEMPLATE.as_bytes(),
        "packaged template equals init TEMPLATE"
    );
    assert!(TEMPLATE.starts_with("# 【灯塔协议】接手必读.md —— 目标档案模板（九段骨架）"));
    assert!(TEMPLATE.contains("⚠ 待确认"));
    assert_eq!(rep.items.len(), 7, "audit_no_node must report 7 items");
}

#[test]
fn copy_contract_system_sections_and_single_source_reminder() {
    let (_tmp, out) = build_once("system");
    let sys = read_text(&out.join("SYSTEM.md"));
    assert!(
        sys.len() < 32_000,
        "SYSTEM.md {} bytes must be < 32000",
        sys.len()
    );
    assert!(sys.len() < 32_768);
    assert!(!sys.contains('\r'));
    assert!(sys.ends_with('\n') && !sys.ends_with("\n\n"));
    assert!(
        sys.matches(L15_LINE).count() == 1,
        "L15 line must appear once"
    );
    assert!(sys.matches("**交班时声明工作线与意图**").count() == 1);
    assert!(!sys.contains("**交班时必须判定工作线**"));
    assert!(
        sys.contains(lh_core::copy::INTENT_GATE_REMINDER),
        "section 6 must embed INTENT_GATE_REMINDER verbatim"
    );
    assert!(sys.contains("意图闸提醒：用户表达可能不完整/有省略"));

    for (idx, title) in SECTION_TITLES.iter().enumerate() {
        assert_eq!(sys.matches(title).count(), 1, "title {title} count");
        if idx > 0 {
            assert!(sys.find(SECTION_TITLES[idx - 1]).unwrap() < sys.find(title).unwrap());
        }
    }
    // Count nonblank lines per appended section independently.
    let first_pos = sys.find(SECTION_TITLES[0]).unwrap();
    let mut nonblank = [0usize; 5];
    let mut cur = None;
    for line in sys[first_pos..].lines() {
        if let Some(idx) = SECTION_TITLES.iter().position(|t| *t == line.trim()) {
            cur = Some(idx);
        }
        if !line.trim().is_empty()
            && let Some(idx) = cur
        {
            nonblank[idx] += 1;
        }
    }
    for k in 0..5 {
        assert!(
            nonblank[k] >= 1 && nonblank[k] <= SECTION_BUDGETS[k],
            "section {k} nonblank {} > {}",
            nonblank[k],
            SECTION_BUDGETS[k]
        );
    }
    assert!(nonblank.iter().sum::<usize>() <= 64);

    for token in [
        "G-CONFIRM",
        "mode_action",
        "intent_gate_scope_default",
        "G-IRREV",
        "普通源码",
        "不占",
        "self_fill",
        "preserved_verbatim",
        "硬闸",
        "declare_write_scope",
        "delete_non_temp",
        "6 类",
        "restore_enforcement",
        "purpose",
        "task_product",
        "budget_used",
        "不可直接照填",
        "quote_verify",
        "原话核验",
        "自动清理",
        "自动重构",
        "本轮用户消息 > 持续指令",
        "resume_decision",
        "trace_enabled=false",
        "post_compact_verify",
        "context_switch",
        "12,000",
        "16,000",
    ] {
        assert!(sys.contains(token), "SYSTEM.md missing token {token}");
    }
    assert!(
        sys.contains("破坏性")
            && sys.contains("外部副作用")
            && sys.contains("用户决策物")
            && sys.contains("任务本身授权")
            && sys.contains("仍走 C 级")
    );
    for bad in [
        "五个封闭缺口码",
        "默认 5 类",
        "本片无自动重开入口",
        "quote 只审计不判语义",
        "未过闸/缺 `intent` 只非阻断提醒一次",
        "只做结构校验",
        "node ",
        "node.js",
        ".mjs",
    ] {
        assert!(
            !sys.contains(bad),
            "SYSTEM.md contains stale/banned {bad:?}"
        );
    }
    assert_no_c9("SYSTEM.md", &sys);
}

#[test]
fn copy_contract_readme_skill_init_and_template_contracts() {
    let (_tmp, out) = build_once("docs");
    let readme = read_text(&out.join("README.md"));
    let skill = read_text(&out.join("skills/lighthouse-protocol/SKILL.md"));
    let init_md = read_text(&out.join("commands/init.md"));
    let selftest_md = read_text(&out.join("commands/selftest.md"));
    let tpl = read_text(&out.join("assets/接手必读模板.md"));

    for (label, text) in [
        ("README", &readme),
        ("SKILL", &skill),
        ("init.md", &init_md),
        ("TEMPLATE", &tpl),
    ] {
        assert_no_c9(label, text);
        assert!(
            !text.contains("node ") && !text.contains("node.js") && !text.contains(".mjs"),
            "{label} hygiene"
        );
    }

    assert!(readme.contains("共 **17** 个工具：基础 6＋治理 6＋过程真相 4＋持续指令 1"));
    assert!(readme.contains("L14 兼容面"));
    let tool_rows = readme.lines().filter(|l| l.starts_with("| `")).count();
    assert_eq!(
        tool_rows, 17,
        "README must have exactly 17 tool rows, got {tool_rows}"
    );
    for token in [
        "G-CONFIRM",
        "restore_enforcement",
        "12,000",
        "16,000",
        "delete_non_temp",
        "mode_action",
        "intent_gate_scope_default",
        "resume_decision",
        "安全黑名单与写集治理",
    ] {
        assert!(readme.contains(token), "README missing {token}");
    }
    assert!(
        readme.contains("quote_verify") || readme.contains("原话核验"),
        "README missing quote verification boundary"
    );
    assert!(
        !readme.contains("PostToolUse 跳过") && !readme.contains("PostToolUse` 跳过"),
        "README old PostToolUse skip remains"
    );
    assert!(
        !readme.contains("改的是技能/插件/脚本时填 `toolchain` + `await_user`"),
        "README line 17 old rule remains"
    );

    for token in [
        "12,000",
        "16,000",
        "安全黑名单与写集治理",
        "resume_decision",
        "允许域",
    ] {
        assert!(skill.contains(token), "SKILL missing {token}");
    }
    assert!(
        !skill.contains("PostToolUse` 跳过"),
        "SKILL old PostToolUse skip remains"
    );
    assert!(!skill.contains("改技能/插件时声明 `toolchain + await_user`；"));
    assert!(skill.contains("改技能/插件时 `work_line` 填 `toolchain`"));
    assert!(skill.contains("bin/lighthouse-tool.exe\" selftest"));

    assert!(init_md.contains("**工作线只定允许域**") && init_md.contains("resume_decision"));
    assert!(!init_md.contains("**工具链改进线一律"));

    assert!(tpl.starts_with("# 【灯塔协议】接手必读.md —— 目标档案模板（九段骨架）"));
    for token in [
        "- **本轮工作线**：⚠ 待确认",
        "- **接管意图**：⚠ 待确认",
        "## 七 本项目所需能力",
        "## 八 用户长期指令与阶段目标",
        "## 九 当前工作线",
        "12,000",
        "16,000",
        "8,000",
        "14,000",
        "resume_decision",
    ] {
        assert!(tpl.contains(token), "TEMPLATE missing {token}");
    }
    assert!(!tpl.contains("不得**开工项目生产") && !tpl.contains("**不得**开工项目生产"));

    let readme_first_line = readme.lines().next().expect("README non-empty");
    assert_eq!(
        readme_first_line, "# Lighthouse 协议（灯塔协议）3.0 · 超长工程解决方案",
        "README first line must be exact 3.0 package title"
    );
    assert!(
        readme_first_line.contains("3.0") && !readme_first_line.contains("2.8.0"),
        "README first line must contain 3.0 and not 2.8.0"
    );
    let real_inspect_phrase =
        "`--real` 对真实环境做独立少量只读体检，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归";
    assert!(
        readme.contains(real_inspect_phrase),
        "README --real contract mismatch"
    );
    assert!(
        skill.contains(real_inspect_phrase),
        "SKILL --real contract mismatch"
    );
    assert!(
        selftest_md.contains("独立少量真实环境检查项，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归")
            && selftest_md.contains(
                "`--real` 不跑上述全量账本，改为对真实环境做独立少量只读检查（常规 4 项、范围 2–6 项）"
            ),
        "commands/selftest.md --real contract mismatch"
    );
    for (label, text) in [
        ("README.md", &readme),
        ("commands/selftest.md", &selftest_md),
        ("SKILL.md", &skill),
    ] {
        for stale in ["仅跑账 A", "仅 A 账", "只读跑账 A"] {
            assert!(!text.contains(stale), "{label} contains stale {stale}");
        }
    }
    assert!(
        !lh_cli::USAGE.contains("仅跑账 A")
            && !lh_cli::USAGE.contains("只读跑账 A")
            && !lh_cli::USAGE.contains("仅 A 账"),
        "cli USAGE contains stale --real ledger A copy"
    );
}
