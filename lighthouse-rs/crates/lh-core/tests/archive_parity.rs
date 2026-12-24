mod l03_support;

use std::path::{Path, PathBuf};

use l03_support::*;
use lh_core::{
    ARCHIVE_FILENAME, BOARD_FILENAME, HISTORY_LOG_FILENAME, SIZE_BUDGETS, SizeGrade,
    find_board_file, grade_size, join_node_path, measure_archive, measure_file, resolve_path,
    rotate_history_log,
};

fn setup_project(tag: &str) -> (TempDir, PathBuf, String) {
    let tmp = TempDir::new(tag);
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let project_str = project.to_string_lossy().to_string();
    (tmp, project, project_str)
}

fn set_archive(project: &Path, content: &str) {
    write_text(&project.join(ARCHIVE_FILENAME), content);
}

fn set_board(project: &Path, content: &str) {
    write_text(&project.join("00_项目状态").join(BOARD_FILENAME), content);
}

fn log_doc() -> String {
    let mut lines: Vec<String> = vec![
        "# 档案".to_string(),
        String::new(),
        "## 七 进度日志（新在上）".to_string(),
        String::new(),
    ];
    for i in 0..9 {
        lines.push(format!("- 2026-10-{:02} 第 {} 条日志", 18 - i, i + 1));
    }
    lines.extend([
        String::new(),
        "## 八 结尾".to_string(),
        String::new(),
        "尾部内容".to_string(),
    ]);
    lines.join("\n")
}

const ROTATED_LOG_DOC: &str = r#"# 档案

## 七 进度日志（新在上）

- 2026-10-18 第 1 条日志
- 2026-10-17 第 2 条日志
- 2026-10-16 第 3 条日志
- 2026-10-15 第 4 条日志
- 2026-10-14 第 5 条日志
- 2026-10-13 第 6 条日志
## 八 结尾

尾部内容"#;

// ---------------------------------------------------------------- measureArchive

#[test]
fn host_existing_144_small_archive_all_ok() {
    let (_tmp, project, project_str) = setup_project("144");
    set_archive(
        &project,
        "# 档案\n\n## 七 所需能力\n- Skill: x\n\n## 八 用户长期指令\n- 目标：y\n",
    );
    set_board(&project, "# 看板\n一小段。\n");
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.verdict.as_str(), "ok", "HOST-EXISTING-144");
    assert_eq!(m.archive.grade, SizeGrade::Ok);
    assert_eq!(m.board.grade, SizeGrade::Ok);
    assert_eq!(m.relay.grade, SizeGrade::Ok);
    assert!(m.archive.exists);
    assert!(m.board.exists);
    assert_eq!(m.relay.chars, 0);
    assert!(m.advice.is_empty());
    assert_eq!(m.total_chars, m.archive.chars + m.board.chars);
    assert_eq!(m.board.budget, SIZE_BUDGETS.board);
    assert_eq!(m.archive.budget, SIZE_BUDGETS.archive);
    assert_eq!(m.relay.budget, SIZE_BUDGETS.relay);
    assert_eq!(m.archive.budget.label, "接手必读");
    assert_eq!(m.board.budget.label, "进度看板");
    assert_eq!(m.relay.budget.label, "接力包");
    println!(
        "PASS HOST-EXISTING-144 verdict=ok archive={} board={}",
        m.archive.chars, m.board.chars
    );
}

#[test]
fn host_existing_145_board_over_ok_warn() {
    let (_tmp, project, project_str) = setup_project("145");
    set_archive(&project, "# 档案\n");
    set_board(&project, &"x".repeat(6010));
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.board.chars, 6010);
    assert_eq!(m.board.grade, SizeGrade::Warn, "HOST-EXISTING-145");
    assert_eq!(m.verdict, SizeGrade::Warn, "HOST-EXISTING-145");
    assert_eq!(m.archive.grade, SizeGrade::Ok);
    assert_eq!(m.relay.grade, SizeGrade::Ok);
    assert_eq!(m.advice.len(), 1);
    assert_eq!(
        m.advice[0],
        "进度看板 6010 字符（预算 ≤6000）：状态行不再复述技能/插件版本与工作线，改为\"见接手必读\"；日志同样只留最近几条。"
    );
    println!("PASS HOST-EXISTING-145 board 6010 -> warn / verdict warn");
}

#[test]
fn host_existing_146_archive_over_limit_err() {
    let (_tmp, project, project_str) = setup_project("146");
    set_archive(&project, &"x".repeat(14010));
    let m = measure_archive(&project_str, &"y".repeat(10), None);
    assert_eq!(m.archive.chars, 14010);
    assert_eq!(m.archive.grade, SizeGrade::Err, "HOST-EXISTING-146");
    assert_eq!(m.verdict, SizeGrade::Err, "HOST-EXISTING-146");
    assert_eq!(m.board.path, None);
    assert!(!m.board.exists);
    assert_eq!(m.board.chars, 0);
    assert_eq!(m.board.bytes, 0);
    assert_eq!(m.board.grade, SizeGrade::Ok);
    assert_eq!(m.relay.chars, 10);
    assert_eq!(m.relay.grade, SizeGrade::Ok);
    assert_eq!(m.total_chars, 14010 + 10);
    assert_eq!(
        m.advice[0],
        "接手必读 14010 字符（预算 ≤8000）：把「进度日志」较老的条目移入 【灯塔协议】历史日志.md，正文只留最近 5–6 条；并删掉与看板重复的版本号/工作线（单一事实源）。"
    );
    println!("PASS HOST-EXISTING-146 archive 14010 -> err / verdict err");
}

#[test]
fn host_existing_147_err_advice_mentions_history_log() {
    let (_tmp, project, project_str) = setup_project("147");
    set_archive(&project, &"x".repeat(14010));
    let m = measure_archive(&project_str, &"y".repeat(10), None);
    assert!(!m.advice.is_empty(), "HOST-EXISTING-147");
    assert!(
        m.advice.iter().any(|a| a.contains("历史日志")),
        "HOST-EXISTING-147"
    );
    assert!(m.advice[0].contains(HISTORY_LOG_FILENAME));
    assert!(m.advice[0].contains("5–6"));
    println!("PASS HOST-EXISTING-147 advice mentions 历史日志");
}

#[test]
fn host_existing_148_relay_over_ok_warn() {
    let (_tmp, project, project_str) = setup_project("148");
    set_archive(&project, "# 档案\n");
    let prompt = "z".repeat(8001);
    let m = measure_archive(&project_str, &prompt, None);
    assert_eq!(m.relay.chars, 8001);
    assert_eq!(m.relay.grade, SizeGrade::Warn, "HOST-EXISTING-148");
    assert_eq!(m.verdict, SizeGrade::Warn);
    assert_eq!(m.archive.grade, SizeGrade::Ok);
    assert_eq!(m.board.grade, SizeGrade::Ok);
    assert_eq!(
        m.advice[0],
        "接力包 8001 字符（预算 ≤8000）：细节写进档案或单独的任务文件，交接词只留结论、路径、禁止事项。"
    );
    println!("PASS HOST-EXISTING-148 relay prompt 8001 -> warn");
}

#[test]
fn t5_grade_boundaries_and_verdict() {
    let (_tmp, project, project_str) = setup_project("t5-boundaries");
    // archive boundaries
    for (chars, expect) in [
        (8000usize, SizeGrade::Ok),
        (8001, SizeGrade::Warn),
        (14000, SizeGrade::Warn),
        (14001, SizeGrade::Err),
    ] {
        set_archive(&project, &"x".repeat(chars));
        let m = measure_archive(&project_str, "", None);
        assert_eq!(m.archive.chars, chars);
        assert_eq!(m.archive.grade, expect, "archive boundary {chars}");
        assert_eq!(m.verdict, expect, "archive verdict {chars}");
        println!(
            "BOUNDARY archive chars={chars} grade={}",
            m.archive.grade.as_str()
        );
    }
    // board boundaries
    set_archive(&project, "# 档案\n");
    for (chars, expect) in [
        (6000usize, SizeGrade::Ok),
        (6001, SizeGrade::Warn),
        (10000, SizeGrade::Warn),
        (10001, SizeGrade::Err),
    ] {
        set_board(&project, &"x".repeat(chars));
        let m = measure_archive(&project_str, "", None);
        assert_eq!(m.board.chars, chars);
        assert_eq!(m.board.grade, expect, "board boundary {chars}");
        assert_eq!(m.verdict, expect, "board verdict {chars}");
        println!(
            "BOUNDARY board chars={chars} grade={}",
            m.board.grade.as_str()
        );
    }
    // relay boundaries (reset board to a small size so only relay drives the verdict)
    write_text(
        &project.join("00_项目状态").join(BOARD_FILENAME),
        "# 看板\n",
    );
    for (chars, expect) in [
        (8000usize, SizeGrade::Ok),
        (8001, SizeGrade::Warn),
        (16000, SizeGrade::Warn),
        (16001, SizeGrade::Err),
    ] {
        let prompt = "p".repeat(chars);
        let m = measure_archive(&project_str, &prompt, None);
        assert_eq!(m.relay.chars, chars);
        assert_eq!(m.relay.grade, expect, "relay boundary {chars}");
        assert_eq!(m.verdict, expect, "relay verdict {chars}");
        println!(
            "BOUNDARY relay chars={chars} grade={}",
            m.relay.grade.as_str()
        );
    }
    // grade_size direct
    assert_eq!(grade_size(0, &SIZE_BUDGETS.archive), SizeGrade::Ok);
    assert_eq!(grade_size(8000, &SIZE_BUDGETS.archive), SizeGrade::Ok);
    assert_eq!(grade_size(8001, &SIZE_BUDGETS.archive), SizeGrade::Warn);
    assert_eq!(grade_size(14000, &SIZE_BUDGETS.archive), SizeGrade::Warn);
    assert_eq!(grade_size(14001, &SIZE_BUDGETS.archive), SizeGrade::Err);
}

#[test]
fn measure_archive_advice_order_and_text() {
    let (_tmp, project, project_str) = setup_project("advice");
    // all three over budget -> three advice lines in fixed order
    set_archive(&project, &"a".repeat(14001));
    set_board(&project, &"b".repeat(10001));
    let prompt = "c".repeat(16001);
    let m = measure_archive(&project_str, &prompt, None);
    assert_eq!(m.verdict, SizeGrade::Err);
    assert_eq!(m.archive.grade, SizeGrade::Err);
    assert_eq!(m.board.grade, SizeGrade::Err);
    assert_eq!(m.relay.grade, SizeGrade::Err);
    assert_eq!(m.total_chars, 14001 + 10001 + 16001);
    assert_eq!(
        m.advice,
        vec![
            "接手必读 14001 字符（预算 ≤8000）：把「进度日志」较老的条目移入 【灯塔协议】历史日志.md，正文只留最近 5–6 条；并删掉与看板重复的版本号/工作线（单一事实源）。".to_string(),
            "进度看板 10001 字符（预算 ≤6000）：状态行不再复述技能/插件版本与工作线，改为\"见接手必读\"；日志同样只留最近几条。".to_string(),
            "接力包 16001 字符（预算 ≤8000）：细节写进档案或单独的任务文件，交接词只留结论、路径、禁止事项。".to_string(),
        ]
    );

    // archive warn only
    set_archive(&project, &"a".repeat(8001));
    set_board(&project, &"b".repeat(10));
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.verdict, SizeGrade::Warn);
    assert_eq!(m.advice.len(), 1);
    assert!(m.advice[0].starts_with("接手必读 8001 字符（预算 ≤8000）"));

    // board + relay warn (archive ok)
    set_archive(&project, &"a".repeat(10));
    set_board(&project, &"b".repeat(6001));
    let m = measure_archive(&project_str, &"c".repeat(8001), None);
    assert_eq!(m.verdict, SizeGrade::Warn);
    assert_eq!(m.advice.len(), 2);
    assert!(m.advice[0].starts_with("进度看板 6001 字符（预算 ≤6000）"));
    assert!(m.advice[1].starts_with("接力包 8001 字符（预算 ≤8000）"));
    assert!(m.advice[0].contains("改为\"见接手必读\""));
    assert!(!m.advice[0].contains("5–6"));
    println!("PASS measureArchive advice order/text");
}

#[test]
fn measure_file_chars_utf16_and_bytes() {
    let tmp = TempDir::new("measure-file");
    let emoji_file = tmp.path().join("emoji.md");
    write_text(&emoji_file, "😀");
    let mf = measure_file(Some(&emoji_file));
    assert_eq!(mf.chars, 2);
    assert_eq!(mf.bytes, 4);
    assert!(mf.exists);
    assert_eq!(
        mf.path.as_deref(),
        Some(emoji_file.to_string_lossy().as_ref())
    );

    let mixed = tmp.path().join("mixed.md");
    write_text(&mixed, "a😀中");
    let mf = measure_file(Some(&mixed));
    assert_eq!(mf.chars, 4);
    assert_eq!(mf.bytes, 8);

    let mf = measure_file(None);
    assert_eq!(mf.path, None);
    assert!(!mf.exists);
    assert_eq!((mf.chars, mf.bytes), (0, 0));

    let missing = tmp.path().join("missing.md");
    let mf = measure_file(Some(&missing));
    assert_eq!(mf.path.as_deref(), Some(missing.to_string_lossy().as_ref()));
    assert!(!mf.exists);
    assert_eq!((mf.chars, mf.bytes), (0, 0));

    let dir = tmp.path().join("adir");
    std::fs::create_dir_all(&dir).unwrap();
    let mf = measure_file(Some(&dir));
    assert_eq!(mf.path.as_deref(), Some(dir.to_string_lossy().as_ref()));
    assert!(!mf.exists);
    assert_eq!((mf.chars, mf.bytes), (0, 0));

    // invalid UTF-8: exists, computed on the lossy-decoded text
    let bad = tmp.path().join("bad.md");
    std::fs::write(&bad, b"a\xffb").unwrap();
    let mf = measure_file(Some(&bad));
    assert!(mf.exists);
    assert_eq!(mf.chars, 3);
    assert_eq!(mf.bytes, 5);

    // measure_archive uses the same UTF-16 counting for total_chars
    let (_t2, project, project_str) = setup_project("measure-emoji");
    set_archive(&project, "😀");
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.archive.chars, 2);
    assert_eq!(m.archive.bytes, 4);
    assert_eq!(m.total_chars, 2);
    println!("PASS measure_file UTF-16 chars vs UTF-8 bytes");
}

#[test]
fn measure_archive_board_lookup_and_archive_override() {
    let tmp = TempDir::new("measure-board");
    let project = tmp.path().join("project");
    let project_str = project.to_string_lossy().to_string();
    set_archive(&project, "# 档案\n");

    // no board at all
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.board.path, None);
    assert!(!m.board.exists);
    assert_eq!(m.board.grade, SizeGrade::Ok);
    assert!(find_board_file(&project_str).is_none());

    // root board only
    write_text(&project.join(BOARD_FILENAME), "根看板");
    let found = find_board_file(&project_str).unwrap();
    assert_eq!(found, project.join(BOARD_FILENAME));
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.board.chars, 3);
    assert_eq!(
        m.board.path,
        Some(project.join(BOARD_FILENAME).to_string_lossy().to_string())
    );

    // 00_项目状态/进度看板.md wins over root board
    write_text(
        &project.join("00_项目状态").join(BOARD_FILENAME),
        "状态看板",
    );
    let found = find_board_file(&project_str).unwrap();
    assert_eq!(found, project.join("00_项目状态").join(BOARD_FILENAME));
    let m = measure_archive(&project_str, "", None);
    assert_eq!(m.board.chars, 4);
    let expected_suffix = join_node_path(Path::new("00_项目状态"), &[BOARD_FILENAME])
        .to_string_lossy()
        .to_string();
    assert!(m.board.path.as_deref().unwrap().ends_with(&expected_suffix));

    // nested cwd resolves the project root for both archive and board
    let sub = project.join("nested").join("work");
    std::fs::create_dir_all(&sub).unwrap();
    let m = measure_archive(&sub.to_string_lossy(), "", None);
    assert_eq!(
        m.archive.path.as_deref(),
        Some(
            join_node_path(&resolve_path(&project_str), &[ARCHIVE_FILENAME])
                .to_string_lossy()
                .as_ref()
        )
    );
    assert_eq!(m.board.chars, 4);

    // explicit archive_path overrides the project-root archive
    let explicit = tmp.path().join("explicit.md");
    write_text(&explicit, &"e".repeat(25));
    let explicit_str = explicit.to_string_lossy().to_string();
    let m = measure_archive(&project_str, "", Some(&explicit_str));
    assert_eq!(m.archive.path.as_deref(), Some(explicit_str.as_str()));
    assert_eq!(m.archive.chars, 25);
    assert!(m.archive.exists);
    // empty archive_path string falls back to the project archive
    let m = measure_archive(&project_str, "", Some(""));
    assert_eq!(
        m.archive.path.as_deref(),
        Some(
            join_node_path(&resolve_path(&project_str), &[ARCHIVE_FILENAME])
                .to_string_lossy()
                .as_ref()
        )
    );
    println!("PASS measureArchive board lookup / nested cwd / archive_path override");
}

// ---------------------------------------------------------------- rotateHistoryLog

#[test]
fn host_existing_149_rotation_keeps_six() {
    let doc = log_doc();
    let rot = rotate_history_log(&doc);
    let kept_entries = rot
        .text
        .split('\n')
        .filter(|l| l.starts_with("- 2026-10-"))
        .count();
    assert_eq!(kept_entries, 6, "HOST-EXISTING-149");
    assert_eq!(rot.text, ROTATED_LOG_DOC);
    println!("PASS HOST-EXISTING-149 rotation keeps 6 entries");
}

#[test]
fn host_existing_150_rotation_archives_three() {
    let rot = rotate_history_log(&log_doc());
    assert_eq!(rot.archived.len(), 3, "HOST-EXISTING-150");
    assert_eq!(
        rot.archived,
        vec![
            "- 2026-10-12 第 7 条日志".to_string(),
            "- 2026-10-11 第 8 条日志".to_string(),
            "- 2026-10-10 第 9 条日志".to_string(),
        ]
    );
    println!("PASS HOST-EXISTING-150 rotation returns 3 archived entries");
}

#[test]
fn host_existing_151_rotation_keeps_following_section() {
    let rot = rotate_history_log(&log_doc());
    assert!(
        rot.text.contains("## 八 结尾") && rot.text.contains("尾部内容"),
        "HOST-EXISTING-151"
    );
    assert!(!rot.text.contains("第 7 条日志"));
    assert!(!rot.text.contains("第 9 条日志"));
    println!("PASS HOST-EXISTING-151 rotation preserves following section");
}

#[test]
fn host_existing_152_no_rotation_under_six() {
    let input = "# 档案\n\n## 进度日志\n- 只有一条\n";
    let rot = rotate_history_log(input);
    assert_eq!(rot.archived.len(), 0, "HOST-EXISTING-152");
    assert!(rot.text.contains("只有一条"));
    assert_eq!(rot.text, input);
    // exactly six entries is not rotated either
    let six = format!(
        "# 档案\n\n## 进度日志\n{}\n",
        (1..=6)
            .map(|i| format!("- 第 {i} 条"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let rot = rotate_history_log(&six);
    assert!(rot.archived.is_empty());
    assert_eq!(rot.text, six);
    println!("PASS HOST-EXISTING-152 no rotation when entries <= 6");
}

#[test]
fn rotation_additional_rules() {
    // empty input
    let rot = rotate_history_log("");
    assert_eq!(rot.text, "");
    assert!(rot.archived.is_empty());

    // no 进度日志 heading -> original text returned unchanged (CRLF preserved)
    let no_heading = "# 档案\r\n\r\n## 其他\r\n- 条目\r\n";
    let rot = rotate_history_log(no_heading);
    assert_eq!(rot.text, no_heading);
    assert!(rot.archived.is_empty());

    // CRLF input rotates to LF-normalized output
    let crlf = log_doc().replace('\n', "\r\n");
    let rot = rotate_history_log(&crlf);
    assert!(!rot.text.contains('\r'));
    assert_eq!(rot.text, ROTATED_LOG_DOC);
    assert_eq!(rot.archived.len(), 3);

    // indented "- " lines are not entries; after cut they still land in archived when non-empty
    let indented = "# 档案\n\n## 进度日志\n- 一\n- 二\n- 三\n- 四\n- 五\n- 六\n  - 缩进行\n- 七\n";
    let rot = rotate_history_log(indented);
    assert_eq!(rot.archived, vec!["- 七".to_string()]);
    assert!(rot.text.contains("  - 缩进行"));
    assert!(!rot.text.contains("- 七"));
    // the indented line does not count toward the six-entry threshold
    let six_plus_indented = "# 档案\n\n## 进度日志\n- 一\n- 二\n- 三\n- 四\n- 五\n- 六\n  - 缩进\n";
    let rot = rotate_history_log(six_plus_indented);
    assert!(rot.archived.is_empty());
    assert_eq!(rot.text, six_plus_indented);

    // "* " lines are entries too
    let star = "# 档案\n\n## 进度日志\n- 一\n- 二\n- 三\n- 四\n- 五\n* 星号条目\n- 七\n";
    let rot = rotate_history_log(star);
    assert_eq!(rot.archived, vec!["- 七".to_string()]);
    assert!(rot.text.contains("* 星号条目"));

    // "-" without following whitespace is not an entry
    let no_space = "# 档案\n\n## 进度日志\n-nospace\n- 一\n- 二\n- 三\n- 四\n- 五\n- 六\n- 七\n";
    let rot = rotate_history_log(no_space);
    assert_eq!(rot.archived, vec!["- 七".to_string()]);
    assert!(rot.text.contains("-nospace"));

    // non-entry non-empty lines after the cut also move into archived
    let trailing =
        "# 档案\n\n## 进度日志\n- 一\n- 二\n- 三\n- 四\n- 五\n- 六\n- 七\n- 八\n- 九\n说明文字\n\n";
    let rot = rotate_history_log(trailing);
    assert_eq!(
        rot.archived,
        vec![
            "- 七".to_string(),
            "- 八".to_string(),
            "- 九".to_string(),
            "说明文字".to_string(),
        ]
    );

    // level-1 进度日志 section spans level-2 subsections until the next level-1 heading
    let level1 = "# 进度日志\n- 一\n- 二\n- 三\n- 四\n- 五\n- 六\n- 七\n- 八\n- 九\n## 子节\n内容\n\n# 下一章\n尾\n";
    let rot = rotate_history_log(level1);
    assert_eq!(
        rot.archived,
        vec![
            "- 七".to_string(),
            "- 八".to_string(),
            "- 九".to_string(),
            "## 子节".to_string(),
            "内容".to_string(),
        ]
    );
    assert!(rot.text.starts_with("# 进度日志\n- 一\n"));
    assert!(rot.text.contains("# 下一章\n尾"));
    assert!(!rot.text.contains("- 七"));
    assert!(!rot.text.contains("## 子节"));
    println!("PASS rotateHistoryLog additional rules (CRLF/indent/star/level1/trailing)");
}
