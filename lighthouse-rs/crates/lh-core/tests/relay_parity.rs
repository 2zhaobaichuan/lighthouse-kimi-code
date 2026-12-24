mod l03_support;

use std::path::Path;

use l03_support::*;
use lh_core::{
    ARCHIVE_FILENAME, Goal, HANDOFF_INTENTS, RelayContext, RelayPackageInput, WORK_LINES, WorkLine,
    build_relay_package, default_goal_archive, extract_section, extract_work_line, is_placeholder,
    join_node_path, normalize_enum, normalize_relay_list, pick_labeled_enum, read_relay_context,
    resolve_path,
};
use serde_json::{Value, json};

const WL_NAMES: [&str; 5] = [
    "production",
    "toolchain",
    "maintenance",
    "research",
    "mixed",
];
const HI_NAMES: [&str; 4] = ["continue", "await_user", "await_decision", "closed"];
const WL_LABELS: [&str; 3] = ["本轮工作线", "当前工作线", "工作线"];
const HI_LABELS: [&str; 2] = ["接管意图", "复工意图"];

const WORK_LINE_LABELS: [(&str, &str); 6] = [
    ("production", "项目生产（写正文/炼句/设计/建库）"),
    ("toolchain", "工具链改进（技能本体/插件本体/脚本）"),
    ("maintenance", "档案维护/整理/迁移"),
    ("research", "调研/审计（只读）"),
    ("mixed", "同一窗口内两类以上都做了"),
    ("unknown", "未声明（按 await_user 保守处理）"),
];
const INTENT_LABELS: [(&str, &str); 5] = [
    ("continue", "继续上一窗口的生产动作"),
    ("await_user", "等用户指令：只汇报，不得自行开工"),
    ("await_decision", "等用户拍板具体事项"),
    ("closed", "本轮结束，无后续动作"),
    ("unknown", "未声明（按 await_user 保守处理）"),
];

fn write_project_archive(dir: &Path, text: &str) -> String {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(ARCHIVE_FILENAME);
    write_text(&path, text);
    path.to_string_lossy().to_string()
}

fn fixture_project(tag: &str) -> (TempDir, String) {
    let tmp = TempDir::new(tag);
    let project = tmp.path().join("project");
    write_project_archive(&project, SELFTEST_SECTION3_ARCHIVE);
    let project_str = project.to_string_lossy().to_string();
    (tmp, project_str)
}

// ---------------------------------------------------------------- constants / enum / list

#[test]
fn label_tables_verbatim() {
    assert_eq!(WORK_LINES, WORK_LINE_LABELS);
    assert_eq!(HANDOFF_INTENTS, INTENT_LABELS);
    assert_eq!(WORK_LINES.len(), 6);
    assert_eq!(HANDOFF_INTENTS.len(), 5);
}

#[test]
fn normalize_enum_rules() {
    let n = normalize_enum("ToolChain", &WORK_LINES);
    assert_eq!(n.value, "toolchain");
    assert!(n.known);
    let n = normalize_enum("foo", &WORK_LINES);
    assert_eq!(n.value, "foo");
    assert!(!n.known);
    let n = normalize_enum("", &WORK_LINES);
    assert_eq!(n.value, "unknown");
    assert!(!n.known);
    let n = normalize_enum("   ", &WORK_LINES);
    assert_eq!(n.value, "unknown");
    assert!(!n.known);
    // table contains the `unknown` key, so the literal is known (Node semantics)
    let n = normalize_enum("unknown", &WORK_LINES);
    assert_eq!(n.value, "unknown");
    assert!(n.known);
    let n = normalize_enum("UNKNOWN", &HANDOFF_INTENTS);
    assert_eq!(n.value, "unknown");
    assert!(n.known);
    let n = normalize_enum("  PRODUCTION ", &WORK_LINES);
    assert_eq!(n.value, "production");
    assert!(n.known);
    let n = normalize_enum("Await_User", &HANDOFF_INTENTS);
    assert_eq!(n.value, "await_user");
    assert!(n.known);
    let n = normalize_enum("await_user", &WORK_LINES);
    assert_eq!(n.value, "await_user");
    assert!(!n.known);
    let n = normalize_enum("", &HANDOFF_INTENTS);
    assert_eq!(n.value, "unknown");
    assert!(!n.known);
}

#[test]
fn normalize_relay_list_rules() {
    assert_eq!(normalize_relay_list(None), "");
    assert_eq!(normalize_relay_list(Some(&Value::Null)), "");
    assert_eq!(normalize_relay_list(Some(&json!(""))), "");
    assert_eq!(normalize_relay_list(Some(&json!("   "))), "");
    assert_eq!(normalize_relay_list(Some(&json!(0))), "");
    assert_eq!(normalize_relay_list(Some(&json!(false))), "");
    assert_eq!(normalize_relay_list(Some(&json!([]))), "");
    assert_eq!(normalize_relay_list(Some(&json!("  abc  "))), "abc");
    assert_eq!(
        normalize_relay_list(Some(&json!("  - abc \n* def "))),
        "- abc \n* def"
    );
    assert_eq!(
        normalize_relay_list(Some(&json!([
            " a ",
            "",
            null,
            "-b",
            "*c",
            "**bold**",
            42,
            true,
            ["x", "y"],
            {"k": 1}
        ]))),
        "- a\n-b\n*c\n**bold**\n- 42\n- true\n- x,y\n- [object Object]"
    );
    assert_eq!(normalize_relay_list(Some(&json!([null, "  ", ""]))), "");
}

// ---------------------------------------------------------------- extract_section

#[test]
fn extract_section_rules() {
    let md = "# 文档\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill\n\n### 子节\n- 子内容\n\n## 八 其他\n- 别处\n";
    let got = extract_section(md, &["所需能力"]);
    assert_eq!(got, "- Skill: test-skill\n\n### 子节\n- 子内容");
    assert_eq!(extract_section("", &["所需能力"]), "");
    assert_eq!(extract_section(md, &["不存在的关键词"]), "");
    // trim both ends
    assert_eq!(
        extract_section("## 标题\n\n\n  内容  \n\n", &["标题"]),
        "内容"
    );
    // CRLF lines
    assert_eq!(
        extract_section("## 标题\r\n- 甲\r\n\r\n## 下一节\r\n- 乙\r\n", &["标题"]),
        "- 甲"
    );
    // level 1 heading stops at any next heading
    assert_eq!(
        extract_section("# 标题\n- 甲\n## 子节\n- 乙\n# 尾\n", &["标题"]),
        "- 甲\n## 子节\n- 乙"
    );
    // deeper headings are kept
    assert_eq!(
        extract_section(
            "### 三级\n- 甲\n#### 四级\n- 乙\n### 同级\n- 丙\n",
            &["三级"]
        ),
        "- 甲\n#### 四级\n- 乙"
    );
    // six hashes are headings; seven are not
    assert_eq!(
        extract_section("###### 六级\n- 甲\n####### 不是\n- 乙\n", &["六级"]),
        "- 甲\n####### 不是\n- 乙"
    );
    assert_eq!(extract_section("####### 不是\n- 甲\n", &["不是"]), "");
    // '#' without following whitespace is not a heading
    assert_eq!(extract_section("#标题\n- 甲\n", &["标题"]), "");
    // title is matched by substring
    assert_eq!(
        extract_section("## 一、本轮工作线\n- 工作线：production\n", &["工作线"]),
        "- 工作线：production"
    );
    // document order picks the first matching heading among all keywords
    let order_a = "## 下一步\n- 直接下一步\n\n## 进度快照\n- 快照\n";
    assert_eq!(
        extract_section(order_a, &["下一步", "进度快照"]),
        "- 直接下一步"
    );
    let order_b = "## 进度快照\n- 快照\n\n## 下一步\n- 直接下一步\n";
    assert_eq!(extract_section(order_b, &["下一步", "进度快照"]), "- 快照");
    // heading-only section yields empty
    assert_eq!(extract_section("## 标题\n## 下一节\n- 乙\n", &["标题"]), "");
}

// ---------------------------------------------------------------- pick_labeled_enum

#[test]
fn pick_labeled_enum_rules() {
    assert_eq!(pick_labeled_enum("", &WL_LABELS, &WL_NAMES), None);
    // backtick single enum
    assert_eq!(
        pick_labeled_enum(
            "- 工作线：`toolchain`；接管意图：`continue`",
            &WL_LABELS,
            &WL_NAMES
        ),
        Some("toolchain".to_string())
    );
    // backtick returns before whole-word fallback
    assert_eq!(
        pick_labeled_enum(
            "- 接管意图：`continue` 「await_user」",
            &HI_LABELS,
            &HI_NAMES
        ),
        Some("continue".to_string())
    );
    // multiple valid backticks -> skip line, continue to next line
    assert_eq!(
        pick_labeled_enum(
            "- 接管意图：`continue` / `await_user`\n- 接管意图：`closed`",
            &HI_LABELS,
            &HI_NAMES
        ),
        Some("closed".to_string())
    );
    assert_eq!(
        pick_labeled_enum(
            "- 接管意图：`continue` / `await_user`",
            &HI_LABELS,
            &HI_NAMES
        ),
        None
    );
    // backticks are deduped and lowercased
    assert_eq!(
        pick_labeled_enum(
            "- 接管意图：`continue` and `continue`",
            &HI_LABELS,
            &HI_NAMES
        ),
        Some("continue".to_string())
    );
    assert_eq!(
        pick_labeled_enum("- 接管意图：`CONTINUE`", &HI_LABELS, &HI_NAMES),
        Some("continue".to_string())
    );
    // backtick capture only allows ASCII letters and underscore (no digits)
    assert_eq!(
        pick_labeled_enum("- 接管意图：`continue2`", &HI_LABELS, &HI_NAMES),
        None
    );
    // non-name backtick ignored, whole-word fallback used
    assert_eq!(
        pick_labeled_enum("- 接管意图：`foo` continue", &HI_LABELS, &HI_NAMES),
        Some("continue".to_string())
    );
    // no-backtick whole word, case-insensitive
    assert_eq!(
        pick_labeled_enum("- 接管意图：Continue now", &HI_LABELS, &HI_NAMES),
        Some("continue".to_string())
    );
    assert_eq!(
        pick_labeled_enum("- 接管意图：please await_user", &HI_LABELS, &HI_NAMES),
        Some("await_user".to_string())
    );
    assert_eq!(
        pick_labeled_enum("- 接管意图：CLOSED", &HI_LABELS, &HI_NAMES),
        Some("closed".to_string())
    );
    assert_eq!(
        pick_labeled_enum("- 接管意图：（await_decision）", &HI_LABELS, &HI_NAMES),
        Some("await_decision".to_string())
    );
    // word boundary negatives
    for line in [
        "- 接管意图：continuing",
        "- 接管意图：closed2",
        "- 接管意图：await_user_x",
        "- 接管意图：xawait_user",
        "- 接管意图：await_user2",
    ] {
        assert_eq!(
            pick_labeled_enum(line, &HI_LABELS, &HI_NAMES),
            None,
            "{line}"
        );
    }
    // multiple different names -> skip line
    assert_eq!(
        pick_labeled_enum("- 接管意图：continue or await_user", &HI_LABELS, &HI_NAMES),
        None
    );
    // placeholder lines are skipped (only these four, case-sensitive markers)
    for line in [
        "- 接管意图：待确认 `closed`",
        "- 接管意图：待填 `closed`",
        "- 接管意图：未确认 `closed`",
        "- 接管意图：⚠ `closed`",
        "- 接管意图：`continue`（待确认）",
    ] {
        assert_eq!(
            pick_labeled_enum(line, &HI_LABELS, &HI_NAMES),
            None,
            "{line}"
        );
    }
    for line in [
        "- 接管意图：`closed` 待补",
        "- 接管意图：`closed` TBD",
        "- 接管意图：`closed` TODO",
    ] {
        assert_eq!(
            pick_labeled_enum(line, &HI_LABELS, &HI_NAMES),
            Some("closed".to_string()),
            "{line}"
        );
    }
    // key decoration: list bullet, bold, blockquote
    assert_eq!(
        pick_labeled_enum("- **接管意图**：`closed`", &HI_LABELS, &HI_NAMES),
        Some("closed".to_string())
    );
    assert_eq!(
        pick_labeled_enum("* 接管意图: continue", &HI_LABELS, &HI_NAMES),
        Some("continue".to_string())
    );
    assert_eq!(
        pick_labeled_enum("  -   接管意图：`await_user`", &HI_LABELS, &HI_NAMES),
        Some("await_user".to_string())
    );
    assert_eq!(
        pick_labeled_enum("> **接管意图**：`await_user`", &HI_LABELS, &HI_NAMES),
        Some("await_user".to_string())
    );
    assert_eq!(
        pick_labeled_enum("> 接管意图：closed", &HI_LABELS, &HI_NAMES),
        Some("closed".to_string())
    );
    // key lacks the label -> skip
    assert_eq!(
        pick_labeled_enum("- 说明：`continue`", &HI_LABELS, &HI_NAMES),
        None
    );
    assert_eq!(
        pick_labeled_enum("- 工作线：`continue`", &HI_LABELS, &HI_NAMES),
        None
    );
    assert_eq!(
        pick_labeled_enum("- 接管意图：`continue`", &WL_LABELS, &WL_NAMES),
        None
    );
    // key contains label as a substring
    assert_eq!(
        pick_labeled_enum("- 本轮工作线的说明：`research`", &WL_LABELS, &WL_NAMES),
        Some("research".to_string())
    );
    // no colon -> skip
    assert_eq!(
        pick_labeled_enum("- 接管意图 `closed`", &HI_LABELS, &HI_NAMES),
        None
    );
    // first valid line wins
    assert_eq!(
        pick_labeled_enum(
            "没有冒号的行\n- 接管意图：`await_user`\n- 接管意图：`closed`",
            &HI_LABELS,
            &HI_NAMES
        ),
        Some("await_user".to_string())
    );
    // five work-line names via whole word
    for name in WL_NAMES {
        let line = format!("- 工作线：{name}");
        assert_eq!(
            pick_labeled_enum(&line, &WL_LABELS, &WL_NAMES),
            Some(name.to_string()),
            "{line}"
        );
    }
}

// ---------------------------------------------------------------- read_relay_context

#[test]
fn host_existing_014_017_read_relay_context_fields() {
    let tmp = TempDir::new("relay-014");
    let project = tmp.path().join("project");
    write_project_archive(&project, SELFTEST_SECTION3_ARCHIVE);
    let project_str = project.to_string_lossy().to_string();
    let expected_top = join_node_path(&resolve_path(&project_str), &[ARCHIVE_FILENAME])
        .to_string_lossy()
        .to_string();
    let rc = read_relay_context(&project_str, None);
    assert_eq!(rc.archive_path, expected_top);
    assert!(rc.archive_exists, "HOST-EXISTING-014");
    assert!(
        rc.capabilities.contains("test-skill") && !rc.capabilities_missing,
        "HOST-EXISTING-015: {}",
        rc.capabilities
    );
    assert!(
        rc.capabilities.contains("test-mcp"),
        "capabilities keep both lines"
    );
    assert!(
        rc.user_directives.contains("第一阶段") && !rc.user_directives_missing,
        "HOST-EXISTING-016"
    );
    assert!(
        rc.next_steps.contains("完成 B"),
        "HOST-EXISTING-017: {}",
        rc.next_steps
    );
    assert!(rc.pending_decisions.contains("是否继续 C"));
    assert_eq!(rc.work_line, None);
    assert_eq!(rc.handoff_intent, None);
    assert_eq!(
        rc.next_steps,
        "### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C"
    );
    assert_eq!(rc.pending_decisions, "- 是否继续 C");
    println!("PASS HOST-EXISTING-014/015/016/017 readRelayContext fields on selftest §3 fixture");
}

#[test]
fn read_relay_context_archive_path_and_empty_file() {
    let tmp = TempDir::new("relay-paths");
    // explicit archive_path is used verbatim
    let custom = tmp.path().join("custom.md");
    write_text(&custom, "# 档案\n\n## 下一步\n- 做甲\n");
    let custom_str = custom.to_string_lossy().to_string();
    let rc = read_relay_context("ignored-cwd", Some(&custom_str));
    assert_eq!(rc.archive_path, custom_str);
    assert!(rc.archive_exists);
    assert_eq!(rc.next_steps, "- 做甲");

    // explicit nonexistent path
    let missing = tmp.path().join("missing.md").to_string_lossy().to_string();
    let rc = read_relay_context("ignored", Some(&missing));
    assert_eq!(rc.archive_path, missing);
    assert!(!rc.archive_exists);
    assert!(rc.capabilities_missing);
    assert!(rc.user_directives_missing);

    // empty file -> archive_exists false
    let empty_file = tmp.path().join("empty.md");
    write_text(&empty_file, "");
    let empty_str = empty_file.to_string_lossy().to_string();
    let rc = read_relay_context("ignored", Some(&empty_str));
    assert_eq!(rc.archive_path, empty_str);
    assert!(!rc.archive_exists);
    assert_eq!(rc.capabilities, "");
    assert!(rc.capabilities_missing);
    assert!(rc.user_directives_missing);
    assert_eq!(rc.work_line, None);

    // directory as archive -> read fails -> exists false
    let rc = read_relay_context("ignored", Some(&tmp.str()));
    assert!(!rc.archive_exists);

    // no archive in cwd -> join(cwd, ARCHIVE_FILENAME)
    let plain = tmp.path().join("plain-cwd");
    std::fs::create_dir_all(&plain).unwrap();
    let plain_str = plain.to_string_lossy().to_string();
    let rc = read_relay_context(&plain_str, None);
    assert_eq!(rc.archive_path, archive_path_in(&plain_str));
    assert!(!rc.archive_exists);

    // nested cwd finds the project root archive
    let root = tmp.path().join("root");
    let root_archive = write_project_archive(&root, "# 根档案\n\n## 下一步\n- 根步骤\n");
    let sub = root.join("a").join("b");
    std::fs::create_dir_all(&sub).unwrap();
    let rc = read_relay_context(&sub.to_string_lossy(), None);
    assert_eq!(rc.archive_path, root_archive);
    assert_eq!(rc.next_steps, "- 根步骤");

    // .lighthouse/enabled marks the root when no archive exists there
    let enabled_root = tmp.path().join("enabled-root");
    write_text(&enabled_root.join(".lighthouse").join("enabled"), "");
    let sub2 = enabled_root.join("sub");
    std::fs::create_dir_all(&sub2).unwrap();
    let rc = read_relay_context(&sub2.to_string_lossy(), None);
    assert_eq!(
        rc.archive_path,
        join_node_path(
            &resolve_path(&enabled_root.to_string_lossy()),
            &[ARCHIVE_FILENAME]
        )
        .to_string_lossy()
        .to_string()
    );
    assert!(!rc.archive_exists);
}

#[test]
fn read_relay_context_handoff_intent_fallback() {
    let tmp = TempDir::new("relay-hi");
    let file = tmp.path().join("a.md");
    let path = file.to_string_lossy().to_string();

    // no explicit handoff-intent section: pick from the work-line section
    write_text(&file, "## 当前工作线\n- 接管意图：`closed`\n");
    let rc = read_relay_context("ignored", Some(&path));
    assert_eq!(rc.work_line, None);
    assert_eq!(rc.handoff_intent, Some("closed".to_string()));

    // explicit handoff-intent section wins
    write_text(&file, "## 接管意图\n- **接管意图**：`await_decision`\n");
    let rc = read_relay_context("ignored", Some(&path));
    assert_eq!(rc.handoff_intent, Some("await_decision".to_string()));

    write_text(&file, "## 复工意图\n- 复工意图：continue\n");
    let rc = read_relay_context("ignored", Some(&path));
    assert_eq!(rc.handoff_intent, Some("continue".to_string()));

    // a non-empty handoff-intent section suppresses the work-line fallback (JS `||` semantics)
    write_text(
        &file,
        "## 接管意图\n- 说明文字\n\n## 当前工作线\n- 接管意图：`closed`\n",
    );
    let rc = read_relay_context("ignored", Some(&path));
    assert_eq!(rc.handoff_intent, None);

    // work line via D13 on the same fixture, intent via pickLabeledEnum on the work-line section
    write_text(
        &file,
        "## 当前工作线\n- maintenance（用户级规则维护）；完成后 `await_user`。\n",
    );
    let rc = read_relay_context("ignored", Some(&path));
    assert_eq!(rc.work_line, Some(WorkLine::Maintenance));
    assert_eq!(rc.handoff_intent, None);

    // F1 style inline labels: work_line uses D13; handoff_intent only reads the key before
    // the first colon (lib.mjs pickLabeledEnum), so the inline 接管意图 label is not picked.
    write_text(
        &file,
        "## 当前工作线\n- 工作线：`toolchain`；接管意图：`continue`\n",
    );
    let rc = read_relay_context("ignored", Some(&path));
    assert_eq!(rc.work_line, Some(WorkLine::Toolchain));
    assert_eq!(rc.handoff_intent, None);
}

// ---------------------------------------------------------------- workline fixtures via readRelayContext

fn show_wl(value: Option<WorkLine>) -> &'static str {
    match value {
        Some(WorkLine::Production) => "production",
        Some(WorkLine::Toolchain) => "toolchain",
        Some(WorkLine::Maintenance) => "maintenance",
        Some(WorkLine::Research) => "research",
        Some(WorkLine::Mixed) => "mixed",
        None => "null",
    }
}

const RELAY_WORKLINE_CASES: [(&str, &str, Option<WorkLine>); 10] = [
    (
        "F1 形态1 全文标签行",
        "## 一、目标身份\n- 工作线：`toolchain`；接管意图：`continue`",
        Some(WorkLine::Toolchain),
    ),
    (
        "F2 形态2 标题节内裸值行",
        "## 当前工作线\n\n- maintenance（用户级规则维护）；完成后 `await_user`。",
        Some(WorkLine::Maintenance),
    ),
    (
        "F3 形态3 引用块标签行",
        "> **工作线**：production\n> **接管意图**：await_decision",
        Some(WorkLine::Production),
    ),
    ("N1 占位", "## 当前工作线\n- 工作线：待确认", None),
    ("N2 缺失", "# 目标档案\n## 进度快照\n无工作线声明", None),
    ("N3 非枚举整词", "- 工作线：reproduction", None),
    (
        "P1 优先级①节内标签＞②全文标签",
        "## 当前工作线\n- 工作线：maintenance\n\n## 其他\n- 工作线：production",
        Some(WorkLine::Maintenance),
    ),
    (
        "F4 英文键别名",
        "## 当前工作线\n- work_line：maintenance（全局规则维护）",
        Some(WorkLine::Maintenance),
    ),
    (
        "N4 work_line_source 词边界",
        "- work_line_source：maintenance",
        None,
    ),
    (
        "X7 五级标题不界定节但全文标签行命中",
        "##### 当前工作线\n- 工作线：production",
        Some(WorkLine::Production),
    ),
];

#[test]
fn read_relay_context_workline_fixtures_via_archive() {
    let tmp = TempDir::new("relay-workline");
    let file = tmp.path().join("fixture.md");
    let path = file.to_string_lossy().to_string();
    let mut pass = 0usize;
    for (label, input, expect) in RELAY_WORKLINE_CASES {
        write_text(&file, input);
        let rc = read_relay_context("ignored-cwd", Some(&path));
        let direct = extract_work_line(input);
        assert_eq!(direct, expect, "direct extract_work_line {label}");
        assert_eq!(rc.work_line, expect, "read_relay_context {label}");
        assert_eq!(rc.work_line, direct, "D13 wiring {label}");
        pass += 1;
        println!(
            "PASS extractWorkLine-via-readRelayContext [{label}] expect={} got={}",
            show_wl(expect),
            show_wl(rc.work_line)
        );
    }
    assert_eq!(pass, RELAY_WORKLINE_CASES.len());
    println!(
        "EXTRACT-WORKLINE FIXTURES total={} pass={} fail=0",
        RELAY_WORKLINE_CASES.len(),
        pass
    );
}

#[test]
fn t3_long_section_placeholder_marks_capabilities_missing() {
    let text = format!("- 已填内容\n{}\n- ⚠ 待确认", "x".repeat(300));
    assert!(is_placeholder(&text));
    let tmp = TempDir::new("t3");
    let project = tmp.path().join("project");
    let archive = format!(
        "# 档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n{text}\n\n## 八 用户长期指令与阶段目标\n- 阶段目标：完成 X 后暂停\n"
    );
    write_project_archive(&project, &archive);
    let rc = read_relay_context(&project.to_string_lossy(), None);
    assert!(rc.capabilities.contains("已填内容"));
    assert!(rc.capabilities.contains(&"x".repeat(300)));
    assert!(rc.capabilities_missing);
    assert!(!rc.user_directives_missing);
    assert!(rc.user_directives.contains("阶段目标：完成 X 后暂停"));
    println!("PASS T3 long section with placeholder -> capabilities_missing=true");
}

// ---------------------------------------------------------------- template (T2 / F3)

#[test]
fn host_existing_154_155_template_fixture() {
    assert!(TEMPLATE.starts_with("# 【灯塔协议】接手必读.md —— 目标档案模板（九段骨架）"));
    assert!(
        TEMPLATE.contains("- **本轮工作线**：⚠ 待确认")
            && TEMPLATE.contains("## 七 本项目所需能力")
            && TEMPLATE.contains("## 八 用户长期指令与阶段目标")
    );
    assert!(
        TEMPLATE.contains("12,000")
            && TEMPLATE.contains("16,000")
            && !TEMPLATE.contains("工作线不是 `production`")
    );
    assert!(TEMPLATE.starts_with("# 【灯塔协议】接手必读.md —— 目标档案模板（九段骨架）"));
    let tmp = TempDir::new("relay-template");
    let template_project = tmp.path().join("template-project");
    write_project_archive(&template_project, TEMPLATE);
    let project_str = template_project.to_string_lossy().to_string();
    let rc = read_relay_context(&project_str, None);
    assert!(rc.archive_exists);
    assert_eq!(rc.work_line, None);
    assert_eq!(rc.handoff_intent, None);
    assert!(rc.capabilities_missing, "HOST-EXISTING-155");
    assert!(rc.user_directives_missing, "HOST-EXISTING-155");
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "session_template",
        archive: Some(&rc),
        now_ms: T0,
        ..Default::default()
    });
    assert!(pkg.must_await_user, "HOST-EXISTING-154");
    assert!(!pkg.handoff_intent_known);
    assert!(!pkg.work_line_known);
    assert!(pkg.missing, "HOST-EXISTING-155");
    assert_eq!(pkg.warnings.len(), 4);
    assert!(pkg.block.contains("不得自行开工项目生产"));
    assert!(pkg.block.contains("未声明"));
    println!(
        "PASS HOST-EXISTING-154/155 template work_line={:?} handoff_intent={:?} must_await_user={} missing={}",
        rc.work_line, rc.handoff_intent, pkg.must_await_user, pkg.missing
    );
}

// ---------------------------------------------------------------- build_relay_package

#[test]
fn host_existing_019_021_build_relay_package_full_archive() {
    let (_tmp, project_str) = fixture_project("relay-019");
    let rc = read_relay_context(&project_str, None);
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续 B",
        session_id: "session_relay",
        archive: Some(&rc),
        now_ms: T0,
        ..Default::default()
    });
    assert!(
        pkg.block.contains("test-skill") && pkg.block.contains("test-mcp"),
        "HOST-EXISTING-019"
    );
    assert!(
        pkg.block.contains("第一阶段") && pkg.block.contains("每卷写完暂停"),
        "HOST-EXISTING-020"
    );
    assert!(
        !pkg.missing,
        "HOST-EXISTING-021: {}",
        pkg.warnings.join("；")
    );
    assert_eq!(pkg.capabilities, rc.capabilities);
    assert_eq!(pkg.user_directives, rc.user_directives);
    // without work_line/handoff_intent params there are exactly the two work-line warnings
    assert_eq!(pkg.warnings.len(), 2);
    assert!(pkg.warnings[0].starts_with("未声明「工作线」"));
    assert!(pkg.warnings[1].starts_with("未声明「接管意图」"));
    assert!(
        pkg.block
            .contains("三、档案中的下一步（供核对；与「〇」冲突时以「〇」为准）")
    );
    assert!(pkg.block.contains("四、等待用户拍板的事项"));
    assert!(pkg.block.contains("- 完成 B"));
    assert!(pkg.block.contains("- 是否继续 C"));

    // complete archive + explicit work_line/intent -> no warnings at all
    let pkg_full = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续 B",
        session_id: "session_relay",
        archive: Some(&rc),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        now_ms: T0,
        ..Default::default()
    });
    assert!(!pkg_full.missing);
    assert!(pkg_full.warnings.is_empty(), "{:?}", pkg_full.warnings);
    assert_eq!(pkg_full.capabilities, rc.capabilities);
    println!("PASS HOST-EXISTING-019/020/021 full archive relay package");
}

#[test]
fn host_existing_022_empty_archive_warnings() {
    let tmp = TempDir::new("relay-022");
    let empty_project = tmp.path().join("empty-project");
    std::fs::create_dir_all(&empty_project).unwrap();
    let empty_str = empty_project.to_string_lossy().to_string();
    let empty = read_relay_context(&empty_str, None);
    assert!(!empty.archive_exists);
    assert!(empty.capabilities_missing);
    assert!(empty.user_directives_missing);
    assert_eq!(empty.work_line, None);
    assert_eq!(empty.handoff_intent, None);
    assert_eq!(empty.archive_path, archive_path_in(&empty_str));

    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &empty_str,
        handoff_prompt: "继续",
        session_id: "noGateSession",
        archive: Some(&empty),
        now_ms: T0,
        ..Default::default()
    });
    assert!(pkg.missing, "HOST-EXISTING-022");
    assert!(pkg.work_line_missing);
    assert_eq!(pkg.warnings.len(), 4, "HOST-EXISTING-022");
    assert_eq!(
        pkg.warnings,
        vec![
            "缺少「本项目所需能力（插件 / Skill / MCP）」".to_string(),
            "缺少「用户长期指令与阶段目标（含暂停/交付条件）」".to_string(),
            "未声明「工作线」（work_line：production/toolchain/maintenance/research/mixed），新窗口将按 await_user 保守处理".to_string(),
            "未声明「接管意图」（handoff_intent：continue/await_user/await_decision/closed），新窗口将按 await_user 保守处理".to_string(),
        ]
    );
    assert_eq!(pkg.work_line, "unknown");
    assert!(!pkg.work_line_known);
    assert_eq!(pkg.handoff_intent, "unknown");
    assert!(!pkg.handoff_intent_known);
    assert!(pkg.must_await_user);
    assert_eq!(pkg.capabilities, "");
    assert_eq!(pkg.user_directives, "");
    assert!(pkg.block.contains(
        "⚠ 未记录：请先向用户确认本项目需要哪些插件 / Skill / MCP，并补录到【灯塔协议】接手必读.md 的「本项目所需能力」一节。"
    ));
    assert!(pkg.block.contains(
        "⚠ 未记录：请先向用户确认阶段性目标、完成标准、暂停/交付条件、禁止事项，并补录到【灯塔协议】接手必读.md 的「用户长期指令与阶段目标」一节。"
    ));
    assert!(
        pkg.block
            .contains("工作线：⚠ unknown（未声明（按 await_user 保守处理））")
    );
    assert!(
        pkg.block
            .contains("接管意图：⚠ unknown（未声明（按 await_user 保守处理））")
    );
    assert!(
        !pkg.block
            .contains("三、档案中的下一步（供核对；与「〇」冲突时以「〇」为准）")
    );
    assert!(!pkg.block.contains("四、等待用户拍板的事项"));
    println!("PASS HOST-EXISTING-022 empty archive -> 4 warnings / missing / work_line_missing");
}

#[test]
fn host_existing_023_025_toolchain_await_user_render() {
    let (_tmp, project_str) = fixture_project("relay-023");
    let rc = read_relay_context(&project_str, None);
    let do_not = json!(["不得执行小说项目生产", "不得按档案下一步顺推"]);
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "技能改完了，等用户下一步",
        session_id: "session_023",
        archive: Some(&rc),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        changed_scope: Some("技能本体，项目文件零改动"),
        next_action: Some("向用户汇报技能改进情况，并问还有没有其他需求"),
        do_not: Some(&do_not),
        now_ms: T0,
        ..Default::default()
    });
    assert!(
        pkg.block
            .contains("工作线：toolchain（工具链改进（技能本体/插件本体/脚本））"),
        "HOST-EXISTING-023"
    );
    assert!(pkg.block.contains("工作线：toolchain"));
    assert!(
        pkg.block
            .contains("接管意图：await_user（等用户指令：只汇报，不得自行开工）")
    );
    assert!(pkg.must_await_user, "HOST-EXISTING-024");
    assert!(
        pkg.block.contains("不得自行开工项目生产"),
        "HOST-EXISTING-024"
    );
    assert!(pkg.block.contains("- 本包判定＝**不得自行开工项目生产**。"));
    assert!(!pkg.block.contains("可按交接词的「下一步」继续项目生产"));
    assert!(
        pkg.block
            .contains("上一窗口改动的对象：技能本体，项目文件零改动"),
        "HOST-EXISTING-025"
    );
    assert!(
        pkg.block
            .contains("新窗口第一动作：向用户汇报技能改进情况，并问还有没有其他需求")
    );
    assert!(
        pkg.block
            .contains("禁止事项：\n- 不得执行小说项目生产\n- 不得按档案下一步顺推")
    );
    assert_eq!(pkg.work_line, "toolchain");
    assert!(pkg.work_line_known);
    assert_eq!(pkg.handoff_intent, "await_user");
    assert!(pkg.handoff_intent_known);
    assert!(!pkg.work_line_missing);
    assert!(pkg.warnings.is_empty());

    // do_not items already prefixed with - or * are kept as-is; non-array strings are trimmed
    let prefixed = json!(["- 已有前缀", "  * 星号前缀  ", "待加前缀"]);
    let pkg2 = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "s",
        archive: Some(&rc),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        do_not: Some(&prefixed),
        now_ms: T0,
        ..Default::default()
    });
    assert!(
        pkg2.block
            .contains("禁止事项：\n- 已有前缀\n* 星号前缀\n- 待加前缀")
    );
    let pkg3 = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "s",
        archive: Some(&rc),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        do_not: Some(&json!("  - 单条禁止  ")),
        now_ms: T0,
        ..Default::default()
    });
    assert!(pkg3.block.contains("禁止事项：\n- 单条禁止\n"));
    println!("PASS HOST-EXISTING-023/024/025 toolchain+await_user rendering");
}

#[test]
fn host_existing_026_production_continue_can_start() {
    let (_tmp, project_str) = fixture_project("relay-026");
    let rc = read_relay_context(&project_str, None);
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续写第 5 章",
        session_id: "session_026",
        archive: Some(&rc),
        work_line: Some("production"),
        handoff_intent: Some("continue"),
        now_ms: T0,
        ..Default::default()
    });
    assert!(!pkg.must_await_user, "HOST-EXISTING-026");
    assert!(
        pkg.block
            .contains("- 本包判定＝可按交接词的「下一步」继续项目生产。")
    );
    assert!(!pkg.block.contains("不得自行开工项目生产"));
    assert_eq!(pkg.work_line, "production");
    assert!(pkg.work_line_known);
    assert_eq!(pkg.handoff_intent, "continue");
    assert!(pkg.handoff_intent_known);
    assert!(!pkg.work_line_missing);
    assert!(!pkg.missing);
    assert!(pkg.warnings.is_empty());
    assert!(
        pkg.block
            .contains("工作线：production（项目生产（写正文/炼句/设计/建库））")
    );
    assert!(
        pkg.block
            .contains("接管意图：continue（继续上一窗口的生产动作）")
    );
    println!("PASS HOST-EXISTING-026 production+continue -> must_await_user=false");
}

#[test]
fn host_existing_027_missing_work_line_conservative() {
    let (_tmp, project_str) = fixture_project("relay-027");
    let rc = read_relay_context(&project_str, None);
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "session_027",
        archive: Some(&rc),
        now_ms: T0,
        ..Default::default()
    });
    assert!(pkg.work_line_missing, "HOST-EXISTING-027");
    assert!(pkg.must_await_user);
    assert!(pkg.block.contains("未声明"));
    assert!(
        pkg.block
            .contains("工作线：⚠ unknown（未声明（按 await_user 保守处理））")
    );
    assert!(
        pkg.block
            .contains("接管意图：⚠ unknown（未声明（按 await_user 保守处理））")
    );
    assert_eq!(pkg.work_line, "unknown");
    assert!(!pkg.work_line_known);
    assert_eq!(pkg.handoff_intent, "unknown");
    assert!(!pkg.handoff_intent_known);
    assert!(!pkg.missing);
    assert_eq!(pkg.warnings.len(), 2);
    println!("PASS HOST-EXISTING-027 missing work_line/handoff_intent -> conservative await_user");
}

#[test]
fn host_existing_153_production_missing_intent_must_await() {
    let (_tmp, project_str) = fixture_project("relay-153");
    let rc = read_relay_context(&project_str, None);
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "session_153",
        archive: Some(&rc),
        work_line: Some("production"),
        now_ms: T0,
        ..Default::default()
    });
    assert!(pkg.must_await_user, "HOST-EXISTING-153 / T4");
    assert!(!pkg.handoff_intent_known);
    assert_eq!(pkg.handoff_intent, "unknown");
    assert!(pkg.work_line_known);
    assert_eq!(pkg.work_line, "production");
    assert!(
        pkg.block
            .contains("工作线：production（项目生产（写正文/炼句/设计/建库））")
    );
    assert!(
        pkg.block
            .contains("接管意图：⚠ unknown（未声明（按 await_user 保守处理））")
    );
    assert!(pkg.block.contains("不得自行开工项目生产"));
    assert!(pkg.work_line_missing);
    // capabilities/directives still present -> only the intent warning
    assert_eq!(pkg.warnings.len(), 1);
    assert!(pkg.warnings[0].starts_with("未声明「接管意图」"));
    println!("PASS HOST-EXISTING-153 / T4 production without intent -> must_await_user=true");
}

#[test]
fn build_relay_package_variants_and_goal_rendering() {
    let tmp = TempDir::new("relay-variants");
    let project = tmp.path().join("project");
    let archive_text = "# 项目档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill\n- MCP: test-mcp\n\n## 八 用户长期指令与阶段目标\n- 阶段目标：完成 A 后暂停\n- 交付节奏：每卷写完暂停\n\n## 四 进度快照\n### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C\n\n## 九 当前工作线\n- 工作线：`toolchain`\n- 接管意图：`await_user`\n";
    write_project_archive(&project, archive_text);
    let project_str = project.to_string_lossy().to_string();
    let rc = read_relay_context(&project_str, None);
    assert_eq!(rc.work_line, Some(WorkLine::Toolchain));
    assert_eq!(rc.handoff_intent, Some("await_user".to_string()));

    // archive fallback for work_line and handoff_intent
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "s_arch",
        archive: Some(&rc),
        now_ms: 1_700_000_000_123,
        ..Default::default()
    });
    assert_eq!(pkg.work_line, "toolchain");
    assert!(pkg.work_line_known);
    assert_eq!(pkg.handoff_intent, "await_user");
    assert!(pkg.handoff_intent_known);
    assert!(pkg.warnings.is_empty());
    assert!(!pkg.missing);
    assert!(!pkg.work_line_missing);
    assert!(pkg.block.contains("生成时间：2023-11-14T22:13:20.123Z"));
    assert!(
        pkg.block
            .contains("三、档案中的下一步（供核对；与「〇」冲突时以「〇」为准）")
    );
    assert!(pkg.block.contains("四、等待用户拍板的事项"));

    // explicit params override archive; whitespace-only params fall back
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "s_override",
        archive: Some(&rc),
        work_line: Some("production"),
        handoff_intent: Some("continue"),
        now_ms: 1_700_000_000_123,
        ..Default::default()
    });
    assert_eq!(pkg.work_line, "production");
    assert_eq!(pkg.handoff_intent, "continue");
    assert!(!pkg.must_await_user);
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "s_ws",
        archive: Some(&rc),
        work_line: Some("   "),
        handoff_intent: Some("  "),
        now_ms: T0,
        ..Default::default()
    });
    assert_eq!(pkg.work_line, "toolchain");
    assert_eq!(pkg.handoff_intent, "await_user");

    // truth table for must_await_user
    for (wl, hi, expect_await) in [
        ("production", "continue", false),
        ("production", "await_user", true),
        ("production", "await_decision", true),
        ("production", "closed", true),
        ("toolchain", "continue", true),
        ("maintenance", "continue", true),
        ("unknown", "unknown", true),
    ] {
        let p = build_relay_package(&RelayPackageInput {
            cwd: &project_str,
            handoff_prompt: "继续",
            session_id: "s",
            archive: Some(&rc),
            work_line: Some(wl),
            handoff_intent: Some(hi),
            now_ms: T0,
            ..Default::default()
        });
        assert_eq!(p.must_await_user, expect_await, "wl={wl} hi={hi}");
    }

    // unknown literal is known=true per table semantics
    let p = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "s",
        archive: Some(&rc),
        work_line: Some("unknown"),
        handoff_intent: Some("unknown"),
        now_ms: T0,
        ..Default::default()
    });
    assert!(p.work_line_known);
    assert!(p.handoff_intent_known);
    assert!(p.warnings.is_empty());
    assert!(
        p.block
            .contains("工作线：unknown（未声明（按 await_user 保守处理））")
    );
    assert!(
        p.block
            .contains("接管意图：unknown（未声明（按 await_user 保守处理））")
    );
    assert!(!p.block.contains("工作线：⚠ unknown"));

    // capabilities / user_directives params override archive; empty array falls back
    let p = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "s",
        capabilities: Some(&json!(["参数能力一", "参数能力二"])),
        user_directives: Some(&json!(" - 参数指令 ")),
        archive: Some(&rc),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        now_ms: T0,
        ..Default::default()
    });
    assert_eq!(p.capabilities, "- 参数能力一\n- 参数能力二");
    assert_eq!(p.user_directives, "- 参数指令");
    assert!(p.block.contains("- 参数能力一\n- 参数能力二"));
    assert!(p.block.contains("- 参数指令"));
    let p = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续",
        session_id: "s",
        capabilities: Some(&json!([])),
        user_directives: Some(&json!("")),
        archive: Some(&rc),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        now_ms: T0,
        ..Default::default()
    });
    assert_eq!(p.capabilities, rc.capabilities);
    assert_eq!(p.user_directives, rc.user_directives);

    // archive with no capabilities/directives and no params -> long ⚠ sentences verbatim
    let empty_rc = RelayContext {
        archive_path: "x".into(),
        archive_exists: false,
        capabilities: String::new(),
        user_directives: String::new(),
        next_steps: String::new(),
        pending_decisions: String::new(),
        work_line: None,
        handoff_intent: None,
        capabilities_missing: true,
        user_directives_missing: true,
    };
    let p = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "交接词",
        session_id: "s",
        archive: Some(&empty_rc),
        now_ms: 0,
        ..Default::default()
    });
    assert!(p.block.contains("生成时间：1970-01-01T00:00:00.000Z"));
    assert!(p.block.contains(
        "一、本项目所需能力（插件 / Skill / MCP；灯塔插件本身强制加载，不列）\n⚠ 未记录：请先向用户确认本项目需要哪些插件 / Skill / MCP，并补录到【灯塔协议】接手必读.md 的「本项目所需能力」一节。\n"
    ));
    assert!(p.block.contains(
        "二、用户长期指令与阶段目标（含完成到什么程度暂停、交付节奏、禁止事项）\n⚠ 未记录：请先向用户确认阶段性目标、完成标准、暂停/交付条件、禁止事项，并补录到【灯塔协议】接手必读.md 的「用户长期指令与阶段目标」一节。\n"
    ));
    assert!(
        !p.block
            .contains("三、档案中的下一步（供核对；与「〇」冲突时以「〇」为准）")
    );
    assert!(!p.block.contains("四、等待用户拍板的事项"));
    assert!(
        p.block
            .contains("上一窗口改动的对象：⚠ 未声明（先看「五、上一窗口交接」再判断）")
    );
    assert!(!p.block.contains("新窗口第一动作："));
    assert!(!p.block.contains("禁止事项："));

    // goal rendering: full fields + handoff_id
    let goal: Goal = serde_json::from_value(json!({
        "id": "goal_X",
        "title": "目标名",
        "objective": "目标说明",
        "archive_path": "C:/proj/goal.md"
    }))
    .unwrap();
    let p = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "交接词",
        session_id: "s",
        archive: Some(&rc),
        goal: Some(&goal),
        handoff_id: Some("h_123_456"),
        changed_scope: Some("  范围  "),
        next_action: Some("  动作  "),
        now_ms: T0,
        ..Default::default()
    });
    assert!(p.block.contains("交接ID：h_123_456"));
    assert!(p.block.contains("目标ID：goal_X\n目标名称：目标名\n目标说明：目标说明\n目标档案：C:/proj/goal.md\n目标规则：同一目标的后续窗口必须沿用目标ID；同项目其他目标不得读取/改写本目标档案，除非用户明确授权。\n生成时间："));
    assert!(p.block.contains("上一窗口改动的对象：范围\n"));
    assert!(p.block.contains("新窗口第一动作：动作\n"));

    // goal with missing title/objective/archive uses defaults; archive derives from cwd + id
    let bare_goal: Goal = serde_json::from_value(json!({"id": "goal_bare"})).unwrap();
    let p = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "交接词",
        session_id: "s",
        archive: Some(&rc),
        goal: Some(&bare_goal),
        now_ms: T0,
        ..Default::default()
    });
    let derived = default_goal_archive(&project_str, "goal_bare")
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert!(p.block.contains(
        "目标名称：⚠ 未命名（以来源会话标题为准）\n目标说明：⚠ 未单独声明；以用户最新指令与交接词为准"
    ));
    assert!(p.block.contains(&format!("目标档案：{derived}\n")));
    assert!(!p.block.contains("交接ID："));

    // handoff_prompt is inserted verbatim (no trim)
    let p = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "  交接词\n第二行  ",
        session_id: "s",
        archive: Some(&rc),
        now_ms: T0,
        ..Default::default()
    });
    assert!(p.block.contains(
        "五、上一窗口交接（模型撰写）\n  交接词\n第二行  \n\n【新窗口开工前必须在回复里逐项确认】"
    ));
    println!("PASS build_relay_package variants / goal rendering / defaults");
}

#[test]
fn build_relay_package_exact_block() {
    let tmp = TempDir::new("relay-exact");
    let project = tmp.path().join("project");
    let archive_text = "# 项目档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill\n- MCP: test-mcp\n\n## 八 用户长期指令与阶段目标\n- 阶段目标：完成 A 后暂停\n\n## 四 进度快照\n### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C\n";
    write_project_archive(&project, archive_text);
    let project_str = project.to_string_lossy().to_string();
    let rc = read_relay_context(&project_str, None);
    let goal: Goal = serde_json::from_value(json!({
        "id": "goal_exact",
        "title": "目标名",
        "objective": "目标说明",
        "archive_path": "C:/proj/goal.md"
    }))
    .unwrap();
    let do_not = json!(["不得执行小说项目生产", "不得按档案下一步顺推"]);
    let pkg = build_relay_package(&RelayPackageInput {
        cwd: &project_str,
        handoff_prompt: "继续 B",
        session_id: "session_exact",
        capabilities: None,
        user_directives: None,
        archive: Some(&rc),
        work_line: Some("toolchain"),
        handoff_intent: Some("await_user"),
        changed_scope: Some("技能本体，项目文件零改动"),
        next_action: Some("向用户汇报技能改进情况，并问还有没有其他需求"),
        do_not: Some(&do_not),
        goal: Some(&goal),
        handoff_id: Some("h_exact"),
        now_ms: 1_700_000_000_123,
    });
    let expected = format!(
        r#"【灯塔接力包 · 自动附加 · 新窗口必须逐项确认】
项目目录：{project_str}
来源会话：session_exact
交接ID：h_exact
目标ID：goal_exact
目标名称：目标名
目标说明：目标说明
目标档案：C:/proj/goal.md
目标规则：同一目标的后续窗口必须沿用目标ID；同项目其他目标不得读取/改写本目标档案，除非用户明确授权。
生成时间：2023-11-14T22:13:20.123Z

〇、本轮工作线与接管意图（最高优先，先读这一节再做任何事）
工作线：toolchain（工具链改进（技能本体/插件本体/脚本））
接管意图：await_user（等用户指令：只汇报，不得自行开工）
上一窗口改动的对象：技能本体，项目文件零改动
新窗口第一动作：向用户汇报技能改进情况，并问还有没有其他需求
禁止事项：
- 不得执行小说项目生产
- 不得按档案下一步顺推

复工判定（硬规则，与下文冲突时以本节为准）：
- 本包判定＝**不得自行开工项目生产**。
- 工作线不是 production，或接管意图是 await_user / await_decision / closed → 新窗口只允许：①验签 ②汇报上一窗口改了什么 ③问用户「还有没有其他需求」；**禁止**写正文、炼句、建库、派写手、按「档案下一步」顺推。
- 只有「工作线＝production 且 接管意图＝continue」才允许按下一节「五、上一窗口交接」的下一步开工。
- 接管意图与档案「三、档案中的下一步」冲突时，以接管意图为准（档案是长期事实源，不是本次指令）。
- 缺工作线/接管意图 = 按 await_user 处理（只汇报、不开工）。

一、本项目所需能力（插件 / Skill / MCP；灯塔插件本身强制加载，不列）
- Skill: test-skill
- MCP: test-mcp

二、用户长期指令与阶段目标（含完成到什么程度暂停、交付节奏、禁止事项）
- 阶段目标：完成 A 后暂停

三、档案中的下一步（供核对；与「〇」冲突时以「〇」为准）
### 下一步
- 完成 B

### 等待用户拍板
- 是否继续 C

四、等待用户拍板的事项
- 是否继续 C

五、上一窗口交接（模型撰写）
继续 B

【新窗口开工前必须在回复里逐项确认】
0. **复工判定（先做这一条）**：读「〇、本轮工作线与接管意图」。若工作线不是 production，或接管意图是 await_user / await_decision / closed —— 只允许 ①验签 ②汇报上一窗口改了什么 ③问用户「还有没有其他需求」，**禁止执行项目生产**。缺这两项＝按 await_user 处理。
1. 所需能力核对：逐项列出上述插件 / Skill / MCP，并确认已加载/可用；缺一项立即报告用户，不得默认。
2. 用户长期指令复述：逐项复述阶段目标、完成到什么程度暂停、交付节奏、禁止事项；缺一项立即问用户，不得开工。
3. 若以上各节标有「⚠ 未记录」，先向用户确认并补录档案，再继续。"#
    );
    assert_eq!(pkg.block, expected);
    println!(
        "PASS build_relay_package exact block ({} chars)",
        pkg.block.encode_utf16().count()
    );
}
