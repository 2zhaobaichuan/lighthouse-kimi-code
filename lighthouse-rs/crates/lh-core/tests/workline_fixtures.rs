use lh_core::{WorkLine, extract_work_line, is_placeholder};

fn show(value: Option<WorkLine>) -> &'static str {
    match value {
        Some(WorkLine::Production) => "production",
        Some(WorkLine::Toolchain) => "toolchain",
        Some(WorkLine::Maintenance) => "maintenance",
        Some(WorkLine::Research) => "research",
        Some(WorkLine::Mixed) => "mixed",
        None => "null",
    }
}

/// 21 fixtures: 9 from 09 §3.3 (F1 F2 F3 N1 N2 N3 P1 F4 N4) + 12 adversarial X1-X12.
const CASES: [(&str, &str, Option<WorkLine>); 21] = [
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
    ("N1 负向·占位", "## 当前工作线\n- 工作线：待确认", None),
    (
        "N2 负向·缺失",
        "# 目标档案\n## 进度快照\n无工作线声明",
        None,
    ),
    ("N3 负向·非枚举（整词边界）", "- 工作线：reproduction", None),
    (
        "P1 优先级①节内标签＞②全文标签",
        "## 当前工作线\n- 工作线：maintenance\n\n## 其他\n- 工作线：production",
        Some(WorkLine::Maintenance),
    ),
    (
        "F4 正向·英文键别名",
        "## 当前工作线\n- work_line：maintenance（全局规则维护）",
        Some(WorkLine::Maintenance),
    ),
    (
        "N4 负向·词边界（work_line_source 不命中）",
        "- work_line_source：maintenance",
        None,
    ),
    ("X1 production_x 不命中", "- 工作线：production_x", None),
    (
        "X2 真实形态B裸值变体",
        "## 九、当前工作线\nproduction · A2-S0 待拍板（await_decision）",
        Some(WorkLine::Production),
    ),
    ("X3 裸值占位", "## 当前工作线\n- 待确认", None),
    (
        "X4 四级标题节",
        "#### 当前工作线\n\nresearch",
        Some(WorkLine::Research),
    ),
    (
        "X5 反引号包裹值",
        "- 工作线：`mixed`",
        Some(WorkLine::Mixed),
    ),
    (
        "X6 CRLF 行尾",
        "## 当前工作线\r\n- 工作线：maintenance\r\n",
        Some(WorkLine::Maintenance),
    ),
    (
        "X7 五级标题不当标题",
        "##### 当前工作线\n- 工作线：production",
        Some(WorkLine::Production),
    ),
    ("X8 占位值=未知", "- 工作线：未知", None),
    (
        "X9 workline 不命中（无下划线）",
        "- workline：maintenance",
        None,
    ),
    (
        "X10 WORK_LINE 大写别名命中",
        "- WORK_LINE：research",
        Some(WorkLine::Research),
    ),
    (
        "X11 节内 work_line_source 不命中且非裸值行",
        "## 当前工作线\n- work_line_source：maintenance",
        None,
    ),
    (
        "X12 真实形态-英文键带全角括号说明",
        "## 当前工作线\n- work_line：maintenance（全局 AGENTS.md 维护，含源码只读验证）",
        Some(WorkLine::Maintenance),
    ),
];

fn check(case: (&str, &str, Option<WorkLine>)) {
    let (label, input, expect) = case;
    let got = extract_work_line(input);
    let ok = got == expect;
    println!(
        "{} {} expect={} got={}",
        if ok { "PASS" } else { "FAIL" },
        label,
        show(expect),
        show(got)
    );
    assert_eq!(got, expect, "{label}");
}

macro_rules! workline_fixture_tests {
    ($(($name:ident, $idx:expr)),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                check(CASES[$idx]);
            }
        )*
    };
}

workline_fixture_tests! {
    (f1_full_label_line_toolchain, 0),
    (f2_section_bare_value_maintenance, 1),
    (f3_blockquote_label_production, 2),
    (n1_placeholder_null, 3),
    (n2_missing_null, 4),
    (n3_non_enum_word_boundary_null, 5),
    (p1_priority_section_label_wins, 6),
    (f4_english_key_alias_maintenance, 7),
    (n4_work_line_source_boundary_null, 8),
    (x1_production_x_null, 9),
    (x2_bare_value_variant_production, 10),
    (x3_bare_placeholder_null, 11),
    (x4_level4_heading_research, 12),
    (x5_backtick_wrapped_mixed, 13),
    (x6_crlf_maintenance, 14),
    (x7_level5_heading_not_heading, 15),
    (x8_unknown_placeholder_null, 16),
    (x9_workline_no_underscore_null, 17),
    (x10_upper_case_work_line_research, 18),
    (x11_section_work_line_source_null, 19),
    (x12_english_key_with_fullwidth_note, 20),
}

#[test]
fn workline_fixture_summary_21_of_21() {
    let mut pass = 0usize;
    let mut fail = 0usize;
    for case in CASES {
        let got = extract_work_line(case.1);
        if got == case.2 {
            pass += 1;
        } else {
            fail += 1;
            println!("FAIL {} expect={} got={}", case.0, show(case.2), show(got));
        }
    }
    println!(
        "WORKLINE FIXTURES total={} pass={} fail={}",
        CASES.len(),
        pass,
        fail
    );
    assert_eq!(CASES.len(), 21);
    assert_eq!(pass, 21);
    assert_eq!(fail, 0);
}

#[test]
fn host_existing_156_is_placeholder_long_text_with_warning() {
    let text = format!("- 已填内容\n{}\n- ⚠ 待确认", "x".repeat(300));
    assert!(is_placeholder(&text));
}

#[test]
fn is_placeholder_rules() {
    assert!(is_placeholder(""));
    assert!(is_placeholder("   \n  "));
    for word in [
        "待填",
        "待补",
        "待确认",
        "待用户确认",
        "TBD",
        "todo",
        "ToDo",
        "⚠ 注意",
    ] {
        assert!(is_placeholder(word), "{word}");
    }
    for value in [
        "- 工作线：未确认",
        "- 工作线：未知。",
        "工作线: 暂无!",
        "**待定**",
        "`未填写`",
        "* 未确认",
        "未知",
    ] {
        assert!(is_placeholder(value), "{value}");
    }
    assert!(!is_placeholder("- 工作线：production"));
    assert!(!is_placeholder("- 工作线：reproduction"));
    assert!(!is_placeholder("待定事项说明"));
    assert!(!is_placeholder("未知事项"));
    assert!(!is_placeholder("hello world"));
    assert!(is_placeholder("第一行\n- 未知"));
}
