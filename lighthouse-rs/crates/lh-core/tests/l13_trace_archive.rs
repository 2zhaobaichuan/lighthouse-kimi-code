mod l13_support;

use std::path::Path;

use l13_support::*;
use serde_json::{Value, json};

use lh_core::goal::resolve_goal_archive;
use lh_core::js::js_trim;
use lh_core::relay::{
    ARCHIVE_SECTION_KEYS, extract_section, extract_section_span, read_archive_four_sections,
};
use lh_core::{Paths, default_goal_archive, read_relay_context};

fn split_lines_like_relay(md: &str) -> Vec<&str> {
    md.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

fn setup_goal_archive(
    tmp: &TempDir,
    proj_rel: &str,
    goal_id: &str,
    archive_rel: &str,
    content: &[u8],
) -> (String, String) {
    let proj_dir = tmp.path().join(proj_rel);
    write_text(&proj_dir.join(".lighthouse/enabled"), "");
    let archive_path = proj_dir.join(archive_rel);
    write_bytes(&archive_path, content);
    let project_root = project_root_str(&proj_dir);
    let archive_path_str = archive_path.to_string_lossy().to_string();
    let goal = json!({
        "id": goal_id,
        "project_root": project_root,
        "archive_path": archive_rel,
        "title": format!("title {goal_id}")
    });
    make_state_with_goals(&tmp.paths(), json!({ goal_id: goal }));
    let resolved = resolve_goal_archive(&project_root, Some(archive_rel), Some(goal_id)).unwrap();
    assert_eq!(
        Path::new(&resolved),
        Path::new(&archive_path_str),
        "resolve_goal_archive path check"
    );
    (project_root, resolved)
}

fn project_root_str(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

fn collect_archive_pages(paths: &Paths, goal_id: &str, base_args: &Value) -> Vec<Value> {
    let mut pages = Vec::new();
    let mut cursor: Option<Value> = None;
    loop {
        let mut args = base_args.clone();
        args["goal_id"] = json!(goal_id);
        if let Some(c) = &cursor {
            args["cursor"] = c.clone();
        } else {
            args.as_object_mut().unwrap().remove("cursor");
        }
        let v = call_dispatch(paths, "trace_archive", &args);
        assert_eq!(v["ok"], json!(true));
        let next = v["next_cursor"].clone();
        pages.push(v);
        match next {
            Value::String(s) if pages.len() < 10_000 => {
                cursor = Some(Value::String(s));
            }
            _ => break,
        }
    }
    assert!(pages.len() < 10_000, "pagination terminated");
    pages
}

fn concat_by_key(pages: &[Value]) -> [String; 4] {
    let mut out = [String::new(), String::new(), String::new(), String::new()];
    for p in pages {
        for s in p["sections"].as_array().unwrap() {
            let key = s["key"].as_str().unwrap();
            let idx = ARCHIVE_SECTION_KEYS.iter().position(|k| *k == key).unwrap();
            out[idx].push_str(s["text"].as_str().unwrap());
        }
    }
    out
}

#[test]
fn l13_arc_section_span_properties_match_extract_section() {
    let cases = [
        "## 标题\n\n\n  第一行  \n第二行\n\n## 下一节\n- x\n",
        "## 标题\r\n\r\n- 甲\r\n\r\n### 子标题\r\n- 子乙\r\n\r\n## 同级\r\n- 丙\r\n",
        "## 标题\n\u{FEFF}\n\u{00a0}\n内容 A\n\u{3000}\n",
        "## 标题\n## 同级空节\n",
        "## 标题",
        "",
        "###### 六级标题\n正文\n####### 七级不算\n尾\n",
        "# 一级标题\n正文1\n## 二级子标题\n正文2\n# 下一一级\n正文3\n",
    ];
    let keywords = ["标题", "六级标题", "一级标题"];
    for md in cases {
        let span = extract_section_span(md, &keywords);
        let plain = extract_section(md, &keywords);
        match span {
            Some(sp) => {
                assert_eq!(plain, sp.text);
                assert_eq!(sp.text, js_trim(&sp.text));
                if !sp.text.is_empty() {
                    let lines = split_lines_like_relay(md);
                    assert!(sp.body_start_line >= 1 && sp.body_end_line <= lines.len());
                    assert!(sp.body_start_line <= sp.body_end_line);
                    assert!(sp.heading_line < sp.body_start_line);
                    let first_line = sp.text.split('\n').next().unwrap();
                    assert!(lines[sp.body_start_line - 1].contains(first_line));
                    let joined = lines[sp.body_start_line - 1..sp.body_end_line].join("\n");
                    assert_eq!(js_trim(&joined), sp.text);
                    assert!(lines[sp.heading_line - 1].starts_with('#'));
                } else {
                    assert_eq!(sp.body_start_line, sp.heading_line);
                    assert_eq!(sp.body_end_line, sp.heading_line);
                }
            }
            None => assert_eq!(plain, ""),
        }
    }
}

#[test]
fn l13_arc_01_three_structures_lossless_and_same_parser() {
    let md1 = "# 目标档案 Alpha\n\n## 一 能力清单\n\n- Skill: A\n\n### 插件细节\n- MCP: fs\n\n## 其他备注\n- 不应收入能力节\n\n## 阶段目标与长期指令\n- 目标一：🚀 完成迁移\n\n## 五 进度快照\n- 步骤 1\n- 步骤 2\n### 下一步细节\n- 子步骤\n\n## 待拍板事项\n- 问题 ①\n- 问题 ②\n";
    let md2 = "# 档案 B\r\n\r\n## 七 本项目所需能力（插件 / Skill / MCP）\r\n\r\n  - Skill: 测试🦀  \r\n\r\n## 八 用户长期指令与阶段目标\r\n- 质量唯一优先\r\n\r\n## 四 进度快照\r\n- 继续推进\r\n\r\n## 等待用户拍板\r\n\r\n## 九 附注\r\n- 尾部\r\n";
    let md3 = "## 插件、Skill 支持清单\n- 别名3 能力\n\n## MCP 清单\n- 第二个能力标题不取\n\n## 交付节奏\n- 每步暂停\n\n## 下一步\n- 直接下一步\n\n## 进度快照\n- 快照不应替代先出现的下一步？按文档顺序先匹配者\n\n## 等待用户拍板\n- 拍板事项\n";

    let tmp1 = TempDir::new("arc01-s1");
    let (pr1, ap1) = setup_goal_archive(
        &tmp1,
        "p1",
        "goal_arc_1",
        ".lighthouse/goals/g1.md",
        md1.as_bytes(),
    );
    let tmp2 = TempDir::new("arc01-s2");
    let (pr2, ap2) = setup_goal_archive(
        &tmp2,
        "p2",
        "goal_arc_2",
        ".lighthouse/goals/g2.md",
        md2.as_bytes(),
    );

    let tmp = TempDir::new("arc01-s3");
    let proj3 = tmp.path().join("p3");
    write_text(&proj3.join(".lighthouse/enabled"), "");
    let pr3 = project_root_str(&proj3);
    let default_ap3 = default_goal_archive(&pr3, "goal_arc_3").unwrap();
    write_bytes(&default_ap3, md3.as_bytes());
    make_state_with_goals(
        &tmp.paths(),
        json!({ "goal_arc_3": {"id": "goal_arc_3", "project_root": pr3} }),
    );
    let expected_ap3 = resolve_goal_archive(&pr3, None, Some("goal_arc_3")).unwrap();
    assert_eq!(
        Path::new(&expected_ap3),
        Path::new(&default_ap3.to_string_lossy().to_string())
    );

    let cases = [
        (tmp1.paths(), pr1, ap1, "goal_arc_1"),
        (tmp2.paths(), pr2, ap2, "goal_arc_2"),
        (tmp.paths(), pr3, expected_ap3, "goal_arc_3"),
    ];

    for (paths, pr, ap_expected, goal_id) in cases {
        let rc = read_relay_context(&pr, Some(&ap_expected));
        let expected = [
            rc.capabilities,
            rc.user_directives,
            rc.next_steps,
            rc.pending_decisions,
        ];
        let mut ok_budgets = 0usize;
        for mc in [2000u64, 2500, 3000, 4000, 8000, 20000] {
            let probe = call_dispatch(
                &paths,
                "trace_archive",
                &json!({"goal_id": goal_id, "max_chars": mc}),
            );
            assert_eq!(probe["ok"], json!(true), "mc={mc} must be ok:true");
            assert_eq!(probe["applied_max_chars"], json!(mc));
            assert_eq!(probe["max_chars_clamped"], json!(false));
            assert!(pretty_len(&probe) <= 20000);
            ok_budgets += 1;
            let pages = collect_archive_pages(&paths, goal_id, &json!({"max_chars": mc}));
            assert!(!pages.is_empty());
            let first_keys = keys_set(&pages[0]);
            for (pi, p) in pages.iter().enumerate() {
                assert_eq!(keys_set(p), first_keys);
                assert_eq!(p["found"], json!(true), "found = archive_exists");
                assert_eq!(p["archive_exists"], json!(true));
                assert_eq!(
                    Path::new(p["archive_path"].as_str().unwrap()),
                    Path::new(&ap_expected)
                );
                assert_eq!(
                    Path::new(p["project_root"].as_str().unwrap()),
                    Path::new(&pr)
                );
                assert_eq!(p["goal_id"], json!(goal_id));
                assert_eq!(p["available_sections"].as_array().unwrap().len(), 4);
                assert_eq!(p["covers"], json!(["archive"]));
                assert_eq!(
                    p["suggested_order"],
                    json!(["archive", "relay", "wire", "artifacts"])
                );
                assert_eq!(
                    p["suggested_order_labels"],
                    json!(["档案", "交接/接力", "轨迹", "产物"])
                );
                assert_eq!(p["truncated"].as_bool(), Some(p["next_cursor"].is_string()));
                assert!(pretty_len(p) <= 20000);
                let text_sum: usize = p["sections"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s["text"].as_str().unwrap().chars().count())
                    .sum();
                assert!(text_sum <= mc as usize, "sum(text) {text_sum} <= {mc}");
                if pi + 1 == pages.len() {
                    assert!(p["next_cursor"].is_null());
                    assert_eq!(p["truncated"], json!(false));
                } else {
                    assert!(p["next_cursor"].is_string());
                }
            }
            let got = concat_by_key(&pages);
            for i in 0..4 {
                assert_eq!(
                    got[i], expected[i],
                    "goal {goal_id} section idx {i} mc {mc} verbatim"
                );
            }
            let spans = read_archive_four_sections(Path::new(&ap_expected)).unwrap();
            for (i, entry) in spans.iter().enumerate() {
                let expected_text = entry.span.as_ref().map(|s| s.text.as_str()).unwrap_or("");
                assert_eq!(
                    expected[i], expected_text,
                    "span helper text equals read_relay_context"
                );
            }
        }
        assert_eq!(ok_budgets, 6, "all 6 budgets paginate ok:true losslessly");
    }
}

#[test]
fn l13_arc_02_line_evidence_and_covers_order() {
    let tmp = TempDir::new("arc02");
    let mut md = String::from("# 档案行号测试\n\n");
    md.push_str(
        "## 七 本项目所需能力\n\n- 能力甲：测试 Skill 与 MCP\n- 能力乙：\n  - 子项 🦀🦀🦀\n",
    );
    for i in 0..90 {
        md.push_str(&format!(
            "  - 补充能力行 {i}：包含中文与 ASCII 混合内容填充字符数\n"
        ));
    }
    md.push_str("\n## 八 用户长期指令\n- 指令一：质量优先\n");
    for i in 0..80 {
        md.push_str(&format!("- 指令补充 {i}\n"));
    }
    md.push_str("\n## 下一步\n- 下一步 A\n- 下一步 B\n\n## 待拍板\n- 待拍板 A\n");
    let md_crlf = md.replace('\n', "\r\n");
    let (pr, ap) = setup_goal_archive(
        &tmp,
        "p",
        "goal_lines",
        ".lighthouse/goals/gl.md",
        md_crlf.as_bytes(),
    );
    let _ = pr;
    let paths = tmp.paths();

    let raw_file_text = String::from_utf8_lossy(&std::fs::read(&ap).unwrap()).into_owned();
    let raw_lines: Vec<&str> = raw_file_text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();

    let pages = collect_archive_pages(&paths, "goal_lines", &json!({"max_chars": 1500}));
    assert!(
        pages.len() > 2,
        "expected multi-page slicing, got {}",
        pages.len()
    );
    assert!(
        pages.iter().any(|p| p["sections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["char_offset"].as_u64().unwrap() > 0)),
        "fixture produces slices with non-zero char_offset"
    );
    let spans = read_archive_four_sections(Path::new(&ap)).unwrap();

    for p in &pages {
        assert_eq!(p["covers"], json!(["archive"]));
        assert_eq!(
            p["suggested_order"],
            json!(["archive", "relay", "wire", "artifacts"])
        );
        assert_eq!(
            p["suggested_order_labels"],
            json!(["档案", "交接/接力", "轨迹", "产物"])
        );
        assert_eq!(
            p["evidence"].as_array().unwrap().len(),
            p["sections"].as_array().unwrap().len()
        );
        for (si, s) in p["sections"].as_array().unwrap().iter().enumerate() {
            let key = s["key"].as_str().unwrap();
            let entry = spans.iter().find(|e| e.key == key).unwrap();
            let sp = entry.span.as_ref().unwrap();
            assert_eq!(s["heading_line"], json!(sp.heading_line));
            assert_eq!(s["section_start_line"], json!(sp.body_start_line));
            assert_eq!(s["section_end_line"], json!(sp.body_end_line));
            assert_eq!(s["section_chars"], json!(sp.text.chars().count()));
            let text = s["text"].as_str().unwrap();
            let chars = s["chars"].as_u64().unwrap() as usize;
            let char_offset = s["char_offset"].as_u64().unwrap() as usize;
            assert_eq!(text.chars().count(), chars);
            let slice_start_line = s["slice_start_line"].as_u64().unwrap() as usize;
            assert_eq!(s["evidence"], json!(format!("{ap}:{slice_start_line}")));
            assert_eq!(p["evidence"][si], json!(format!("{ap}:{slice_start_line}")));
            assert!(slice_start_line >= sp.body_start_line && slice_start_line <= raw_lines.len());

            let span_chars: Vec<char> = sp.text.chars().collect();
            let expected_slice: String = span_chars.iter().skip(char_offset).take(chars).collect();
            assert_eq!(
                text, expected_slice,
                "slice equals span.text[char_offset..+chars]"
            );
            if !text.is_empty() {
                let first_line = text.split('\n').next().unwrap();
                assert!(
                    raw_lines[slice_start_line - 1].contains(first_line),
                    "line {} {:?} should contain slice first line {:?}",
                    slice_start_line,
                    raw_lines[slice_start_line - 1],
                    first_line
                );
            }
            let hl = s["heading_line"].as_u64().unwrap() as usize;
            assert!(raw_lines[hl - 1].starts_with('#'));
        }
    }
}

#[test]
fn l13_arc_03_default_budget_and_large_lossless_pages() {
    let tmp = TempDir::new("arc03");
    let unit = "质量唯一优先🚀中文段落填充内容用于无损拼接测试与游标续读；";
    let sec1 = format!("- 能力段\n{}\n", unit.repeat(1900)).replace('\n', "\r\n");
    let sec2 = format!("- 指令段\n{}\n", unit.repeat(1900)).replace('\n', "\r\n");
    let sec3 = format!("- 下一步段\n{}\n", unit.repeat(1900)).replace('\n', "\r\n");
    let sec4 = format!("- 拍板段\n{}\n", unit.repeat(1900)).replace('\n', "\r\n");
    let md = format!(
        "# 大档案\r\n\r\n## 七 所需能力\r\n{sec1}\r\n## 八 用户长期指令\r\n{sec2}\r\n## 九 下一步\r\n{sec3}\r\n## 十 待拍板\r\n{sec4}\r\n## 尾\r\n- 结束\r\n"
    );
    assert!(md.chars().count() > 100_000);
    let (pr, ap) = setup_goal_archive(
        &tmp,
        "p",
        "goal_big",
        ".lighthouse/goals/big.md",
        md.as_bytes(),
    );
    let paths = tmp.paths();
    let rc = read_relay_context(&pr, Some(&ap));
    let expected = [
        rc.capabilities,
        rc.user_directives,
        rc.next_steps,
        rc.pending_decisions,
    ];
    for e in &expected {
        assert!(e.chars().count() > 25_000);
    }

    let mut lossless_budgets = 0usize;
    for mc_opt in [
        None,
        Some(8000u64),
        Some(2000),
        Some(3000),
        Some(20000),
        Some(2500),
        Some(3200),
    ] {
        let mut base = json!({});
        let expected_applied = mc_opt.unwrap_or(8000);
        if let Some(mc) = mc_opt {
            base["max_chars"] = json!(mc);
        }
        let mut probe_args = base.clone();
        probe_args["goal_id"] = json!("goal_big");
        let probe = call_dispatch(&paths, "trace_archive", &probe_args);
        assert_eq!(probe["ok"], json!(true), "probe mc={mc_opt:?} ok:true");
        assert_eq!(probe["applied_max_chars"], json!(expected_applied));
        assert_eq!(probe["max_chars_clamped"], json!(false));
        lossless_budgets += 1;
        let pages = collect_archive_pages(&paths, "goal_big", &base);
        assert!(pages.len() > 1, "multi-page required");
        let mut prev_cursor: Option<String> = None;
        for (idx, p) in pages.iter().enumerate() {
            assert_eq!(p["applied_max_chars"], json!(expected_applied));
            assert_eq!(p["max_chars_clamped"], json!(false));
            assert!(pretty_len(p) <= 20000);
            let text_sum: usize = p["sections"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["text"].as_str().unwrap().chars().count())
                .sum();
            assert!(text_sum <= expected_applied as usize);
            assert_eq!(p["truncated"].as_bool(), Some(p["next_cursor"].is_string()));
            if idx + 1 < pages.len() {
                assert!(p["next_cursor"].is_string());
                let cs = p["next_cursor"].as_str().unwrap();
                assert!(!cs.starts_with('{'));
                assert!(cs.chars().all(|c| c.is_ascii_hexdigit()));
                assert!(!cs.contains("goal_big"));
                if let Some(prev) = &prev_cursor {
                    assert_ne!(cs, prev);
                }
                prev_cursor = Some(cs.to_string());
            }
            for s in p["sections"].as_array().unwrap() {
                assert!(
                    !s["text"].as_str().unwrap().is_empty(),
                    "non-empty slice pages"
                );
            }
        }
        let got = concat_by_key(&pages);
        for i in 0..4 {
            assert_eq!(got[i], expected[i], "lossless concat mc={mc_opt:?} key={i}");
        }
    }
    assert_eq!(
        lossless_budgets, 7,
        "all 7 budgets lossless ok:true, got {lossless_budgets}"
    );

    // Mid-flight page size change must not invalidate cursor.
    let mut cursor: Option<Value> = None;
    let mut sizes = [3600u64, 20000, 4000, 3600, 8000, 20000]
        .into_iter()
        .cycle();
    let mut pages_alt: Vec<Value> = Vec::new();
    loop {
        let mc_now = sizes.next().unwrap();
        let mut args = json!({"goal_id": "goal_big", "max_chars": mc_now});
        if let Some(c) = &cursor {
            args["cursor"] = c.clone();
        }
        let p = call_dispatch(&paths, "trace_archive", &args);
        assert_eq!(p["ok"], json!(true));
        cursor = if p["next_cursor"].is_string() {
            Some(p["next_cursor"].clone())
        } else {
            None
        };
        pages_alt.push(p);
        if cursor.is_none() {
            break;
        }
        assert!(pages_alt.len() < 500);
    }
    assert!(pages_alt.len() > 3);
    let got_alt = concat_by_key(&pages_alt);
    for i in 0..4 {
        assert_eq!(got_alt[i], expected[i]);
    }
}

#[test]
fn l13_arc_04_not_found_scenarios_and_zero_write_and_no_migration() {
    let tmp = TempDir::new("arc04");
    let paths = tmp.paths();
    let md = format!(
        "## 所需能力\n- A\n## 用户长期指令\n- B\n## 下一步\n{}\n## 待拍板\n- C\n",
        "内容行\n".repeat(4000)
    );
    let (pr, ap) = setup_goal_archive(
        &tmp,
        "p",
        "goal_present",
        ".lighthouse/goals/present.md",
        md.as_bytes(),
    );
    let other_archive = Path::new(&ap).parent().unwrap().join("second.md");
    write_text(&other_archive, "## 下一步\n- other\n");
    let mut goals = serde_json::Map::new();
    goals.insert(
        "goal_present".into(),
        json!({"id": "goal_present", "project_root": pr, "archive_path": ap}),
    );
    goals.insert(
        "goal_second".into(),
        json!({"id": "goal_second", "project_root": pr, "archive_path": other_archive.to_string_lossy().to_string()}),
    );
    make_state_with_goals(&paths, Value::Object(goals));

    // Key set consistency across normal / found:false / ok:false.
    let normal_page = call_dispatch(
        &paths,
        "trace_archive",
        &json!({"goal_id": "goal_present", "max_chars": 4000}),
    );
    assert_eq!(normal_page["found"], json!(true));

    // 1. goal_id not in state.goals
    let before_snap = snapshot_tree(tmp.path());
    let not_in_state = call_dispatch(
        &paths,
        "trace_archive",
        &json!({"goal_id": "goal_unknown_x"}),
    );
    assert_eq!(not_in_state["ok"], json!(true));
    assert_eq!(not_in_state["found"], json!(false));
    assert_eq!(not_in_state["archive_exists"], json!(false));
    assert_eq!(not_in_state["archive_path"], Value::Null);
    assert_eq!(not_in_state["sections"], json!([]));
    assert_eq!(
        not_in_state["available_sections"].as_array().unwrap().len(),
        4
    );
    assert!(
        not_in_state["available_sections"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["present"] == json!(false))
    );
    assert_eq!(not_in_state["truncated"], json!(false));
    assert_eq!(not_in_state["next_cursor"], Value::Null);
    assert_eq!(not_in_state["evidence"], json!([]));
    assert_eq!(
        not_in_state["note"],
        json!(lh_core::trace::TRACE_NOT_FOUND_NOTE)
    );
    assert_same_keys(&normal_page, &not_in_state);
    assert_eq!(snapshot_tree(tmp.path()), before_snap);

    // 2. state main & bak both absent, state_dir not pre-created.
    let tmp_absent = TempDir::new("arc04-nostate");
    let absent_paths = Paths::new(tmp_absent.path().join("home_not_created"));
    assert!(!absent_paths.state_dir.exists());
    let top_children_before: Vec<String> = std::fs::read_dir(tmp_absent.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    let no_state_res = call_dispatch(
        &absent_paths,
        "trace_archive",
        &json!({"goal_id": "goal_any"}),
    );
    assert_eq!(no_state_res["ok"], json!(true));
    assert_eq!(no_state_res["found"], json!(false));
    assert_eq!(no_state_res["archive_exists"], json!(false));
    assert_eq!(no_state_res["archive_path"], Value::Null);
    assert_eq!(no_state_res["sections"], json!([]));
    assert!(
        !absent_paths.state_dir.exists(),
        "state_dir must not be created"
    );
    let top_children_after: Vec<String> = std::fs::read_dir(tmp_absent.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(top_children_before, top_children_after);

    // 3. goal in state but archive file absent.
    let missing_arc = Path::new(&pr).join(".lighthouse/goals/missing_file.md");
    assert!(!missing_arc.exists());
    make_state_with_goals(
        &paths,
        json!({
            "goal_missing_arc": {"id": "goal_missing_arc", "project_root": pr, "archive_path": missing_arc.to_string_lossy().to_string()}
        }),
    );
    let before_missing_snap = snapshot_tree(tmp.path());
    let missing_arc_res = call_dispatch(
        &paths,
        "trace_archive",
        &json!({"goal_id": "goal_missing_arc"}),
    );
    assert_eq!(missing_arc_res["ok"], json!(true));
    assert_eq!(missing_arc_res["archive_exists"], json!(false));
    assert_eq!(missing_arc_res["found"], json!(false));
    assert_eq!(missing_arc_res["sections"], json!([]));
    assert!(
        missing_arc_res["available_sections"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["present"] == json!(false)
                && s["chars"] == json!(0)
                && s["heading_line"].is_null())
    );
    assert_eq!(missing_arc_res["next_cursor"], Value::Null);
    assert_eq!(missing_arc_res["evidence"], json!([]));
    assert_eq!(
        missing_arc_res["note"],
        json!(lh_core::trace::TRACE_NOT_FOUND_NOTE)
    );
    assert_same_keys(&normal_page, &missing_arc_res);
    assert_eq!(snapshot_tree(tmp.path()), before_missing_snap);

    // Cursor obtained then archive file deleted -> ok:false cursor rejection without partial data.
    make_state_with_goals(
        &paths,
        json!({
            "goal_present": {"id": "goal_present", "project_root": pr, "archive_path": ap},
            "goal_missing_arc": {"id": "goal_missing_arc", "project_root": pr, "archive_path": missing_arc.to_string_lossy().to_string()}
        }),
    );
    let p1_args = json!({"goal_id": "goal_present", "max_chars": 4000});
    let p1 = call_dispatch(&paths, "trace_archive", &p1_args);
    let cursor_s = p1["next_cursor"].as_str().unwrap().to_string();
    std::fs::remove_file(&ap).unwrap();
    let after_delete = call_dispatch(
        &paths,
        "trace_archive",
        &json!({"goal_id": "goal_present", "max_chars": 4000, "cursor": cursor_s}),
    );
    assert_eq!(after_delete["ok"], json!(false));
    assert_eq!(after_delete["sections"], json!([]));
    assert_eq!(after_delete["found"], json!(false));
    let reason = after_delete["rejected_reason"].as_str().unwrap();
    assert!(reason.contains("cursor"));
    assert!(reason.contains("失效") || reason.contains("无效"));
    assert_no_partial_data_anywhere(&after_delete);

    // Restore archive; 4. empty/invalid goal_id -> ok:false, found:false, no forbidden phrase.
    write_text(Path::new(&ap), &md);
    for bad in [
        json!(""),
        json!("   "),
        json!(123),
        Value::Null,
        json!(true),
    ] {
        let v = call_dispatch(&paths, "trace_archive", &json!({"goal_id": bad}));
        assert_eq!(v["ok"], json!(false));
        assert_eq!(v["found"], json!(false));
        assert_eq!(v["sections"], json!([]));
        assert!(v["rejected_reason"].as_str().unwrap().contains("goal_id"));
        assert_eq!(v["archive_exists"], json!(false));
        assert_eq!(v["archive_path"], Value::Null);
        assert_same_keys(&normal_page, &v);
    }
    let v_missing = call_dispatch(&paths, "trace_archive", &json!({}));
    assert_eq!(v_missing["ok"], json!(false));
    assert!(
        v_missing["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("goal_id")
    );

    let too_long = "g".repeat(181);
    let v_long = call_dispatch(&paths, "trace_archive", &json!({"goal_id": too_long}));
    assert_eq!(v_long["ok"], json!(false));

    // Corrupt state main + corrupt bak -> ok:false containing state; valid bak fallback works.
    std::fs::write(&paths.state_file, b"{ broken state").unwrap();
    let bak = lh_core::with_suffix(&paths.state_file, ".bak");
    std::fs::write(&bak, b"also broken [").unwrap();
    let before_corrupt_snap = snapshot_tree(tmp.path());
    let v_corrupt = call_dispatch(&paths, "trace_archive", &json!({"goal_id": "goal_present"}));
    assert_eq!(v_corrupt["ok"], json!(false));
    assert!(
        v_corrupt["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("state")
    );
    assert_eq!(snapshot_tree(tmp.path()), before_corrupt_snap);

    let mut good_goals = serde_json::Map::new();
    good_goals.insert(
        "goal_present".into(),
        json!({"id": "goal_present", "project_root": pr, "archive_path": ap}),
    );
    write_json(
        &bak,
        &json!({"version": 4, "goals": Value::Object(good_goals.clone())}),
    );
    let before_bak_snap = snapshot_tree(tmp.path());
    let v_bak_ok = call_dispatch(
        &paths,
        "trace_archive",
        &json!({"goal_id": "goal_present", "max_chars": 4000}),
    );
    assert_eq!(v_bak_ok["ok"], json!(true));
    assert_eq!(v_bak_ok["found"], json!(true));
    assert_eq!(snapshot_tree(tmp.path()), before_bak_snap);

    // 5. Goal satisfying nested-migration trigger condition (with nested session cwd) is never written.
    let nested_root = Path::new(&pr).join("sub");
    write_text(&nested_root.join(".lighthouse/enabled"), "");
    let nested_str = nested_root.to_string_lossy().to_string();
    let parent_pr = pr.clone();
    let session_id = "session_nested_mig_l13";
    let mut goals_nm = serde_json::Map::new();
    goals_nm.insert(
        "goal_nm".into(),
        json!({"id": "goal_nm", "project_root": parent_pr, "archive_path": ap}),
    );
    make_state_with_goals(&paths, Value::Object(goals_nm));
    let mut state_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.state_file).unwrap()).unwrap();
    state_json["sessions"] = json!({
        session_id: {"id": session_id, "status": "active", "goal_id": "goal_nm", "cwd": nested_str, "last_seen": 9999999999999i64}
    });
    std::fs::write(
        &paths.state_file,
        serde_json::to_string_pretty(&state_json).unwrap(),
    )
    .unwrap();
    // Verify predicate is genuinely true for nested session cwd.
    let loaded = lh_core::load_state(&paths).unwrap();
    assert!(lh_core::can_migrate_goal_to_nested_root(
        &loaded,
        "goal_nm",
        &nested_str,
        session_id,
        false
    ));

    let state_bytes_before = std::fs::read(&paths.state_file).unwrap();
    let state_mtime_before = std::fs::metadata(&paths.state_file)
        .unwrap()
        .modified()
        .unwrap();
    let tree_before_nm = snapshot_tree(tmp.path());
    let v_nm = call_dispatch(&paths, "trace_archive", &json!({"goal_id": "goal_nm"}));
    assert_eq!(v_nm["ok"], json!(true));
    assert_eq!(v_nm["archive_exists"], json!(true));
    assert_eq!(
        std::fs::read(&paths.state_file).unwrap(),
        state_bytes_before
    );
    assert_eq!(
        std::fs::metadata(&paths.state_file)
            .unwrap()
            .modified()
            .unwrap(),
        state_mtime_before
    );
    assert_eq!(snapshot_tree(tmp.path()), tree_before_nm);
    assert!(!paths.lock_file.exists());

    // Verify 0-byte archive behavior: archive_exists=true, found=true, present=false, sections empty, next_cursor null.
    let empty_arc = Path::new(&pr).join(".lighthouse/goals/empty0.md");
    write_bytes(&empty_arc, b"");
    make_state_with_goals(
        &paths,
        json!({"goal_empty0": {"id": "goal_empty0", "project_root": pr, "archive_path": empty_arc.to_string_lossy().to_string()}}),
    );
    let v_empty0 = call_dispatch(&paths, "trace_archive", &json!({"goal_id": "goal_empty0"}));
    assert_eq!(v_empty0["ok"], json!(true));
    assert_eq!(v_empty0["archive_exists"], json!(true));
    assert_eq!(v_empty0["found"], json!(true));
    assert_eq!(v_empty0["sections"], json!([]));
    assert_eq!(v_empty0["next_cursor"], Value::Null);
    assert_eq!(v_empty0["section_count"], json!(0));
}

#[test]
fn l13_arc_03_explicit_2000_and_small_37_lossless() {
    let tmp = TempDir::new("arc03-2000-37");
    let unit = "档案无损拼接🦀与CJK混合段落ABCDEFG0123456789";
    let md = format!(
        "# 小预算档案\r\n\r\n## 所需能力\r\n{}\r\n## 用户长期指令\r\n{}\r\n## 下一步\r\n{}\r\n## 待拍板\r\n{}\r\n",
        unit.repeat(60).replace('\n', "\r\n"),
        unit.repeat(45).replace('\n', "\r\n"),
        unit.repeat(80).replace('\n', "\r\n"),
        unit.repeat(35).replace('\n', "\r\n")
    );
    let (pr, ap) = setup_goal_archive(
        &tmp,
        "p",
        "goal_mc_2000_37",
        ".lighthouse/goals/mc.md",
        md.as_bytes(),
    );
    let paths = tmp.paths();
    let rc = read_relay_context(&pr, Some(&ap));
    let expected = [
        rc.capabilities,
        rc.user_directives,
        rc.next_steps,
        rc.pending_decisions,
    ];

    for mc in [2000u64, 37] {
        let pages = collect_archive_pages(&paths, "goal_mc_2000_37", &json!({"max_chars": mc}));
        assert!(
            pages.len() > 1,
            "max_chars={mc} must produce multi-page (>1), got {}",
            pages.len()
        );
        for (pi, p) in pages.iter().enumerate() {
            assert_eq!(p["ok"], json!(true));
            assert_eq!(p["applied_max_chars"], json!(mc));
            assert_eq!(p["max_chars_clamped"], json!(false));
            assert!(pretty_len(p) <= 20000);
            let text_sum: usize = p["sections"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| {
                    let t = s["text"].as_str().unwrap();
                    assert!(!t.is_empty(), "slice text non-empty at page {pi}");
                    t.chars().count()
                })
                .sum();
            assert!(text_sum <= mc as usize, "mc={mc} sum(text)={text_sum}");
            assert_eq!(p["truncated"].as_bool(), Some(p["next_cursor"].is_string()));
        }
        let got = concat_by_key(&pages);
        for i in 0..4 {
            assert_eq!(got[i], expected[i], "byte-exact concat mc={mc} section {i}");
        }
    }
}
