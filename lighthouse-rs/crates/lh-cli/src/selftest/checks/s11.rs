//! §11 体量闸（2.3.0） (selftest.mjs:1131-1174, HOST-EXISTING-144..152).

use lh_core::archive::{
    ArchiveMeasurement, BOARD_FILENAME, SIZE_BUDGETS, SizeGrade, measure_archive,
    rotate_history_log,
};

use crate::selftest::checks::common::write_text;
use crate::selftest::ctx::Ctx;

pub fn run(ctx: &mut Ctx) {
    let size_project = ctx.home_rel("size-project");
    let _ = std::fs::create_dir_all(size_project.join("00_项目状态"));
    let archive_path = size_project.join(lh_core::ARCHIVE_FILENAME);
    let board_path = size_project.join("00_项目状态").join(BOARD_FILENAME);
    let sp = size_project.to_string_lossy().to_string();

    write_text(
        &archive_path,
        "# 档案\n\n## 七 所需能力\n- Skill: x\n\n## 八 用户长期指令\n- 目标：y\n",
    );
    write_text(&board_path, "# 看板\n一小段。\n");
    let small: ArchiveMeasurement = measure_archive(&sp, "", None);
    ctx.check_n(
        144,
        small.verdict == SizeGrade::Ok
            && small.archive.grade == SizeGrade::Ok
            && small.board.grade == SizeGrade::Ok
            && small.relay.grade == SizeGrade::Ok,
        format!(
            "verdict={:?} archive={:?} board={:?} relay={:?}",
            small.verdict, small.archive.grade, small.board.grade, small.relay.grade
        ),
    );

    write_text(&board_path, &"x".repeat(SIZE_BUDGETS.board.ok + 10));
    let warn_board = measure_archive(&sp, "", None);
    ctx.check_n(
        145,
        warn_board.board.grade == SizeGrade::Warn && warn_board.verdict == SizeGrade::Warn,
        format!(
            "board={:?} verdict={:?}",
            warn_board.board.grade, warn_board.verdict
        ),
    );

    write_text(&archive_path, &"x".repeat(SIZE_BUDGETS.archive.warn + 10));
    let err_all = measure_archive(&sp, &"y".repeat(10), None);
    ctx.check_n(
        146,
        err_all.archive.grade == SizeGrade::Err && err_all.verdict == SizeGrade::Err,
        format!(
            "archive={:?} verdict={:?}",
            err_all.archive.grade, err_all.verdict
        ),
    );
    ctx.check_n(
        147,
        !err_all.advice.is_empty() && err_all.advice.iter().any(|a| a.contains("历史日志")),
        err_all.advice.join("；"),
    );

    let relay_warn = measure_archive(&sp, &"z".repeat(SIZE_BUDGETS.relay.ok + 1), None);
    ctx.check_n(
        148,
        relay_warn.relay.grade == SizeGrade::Warn,
        format!("{:?}", relay_warn.relay.grade),
    );

    let mut log_doc_parts: Vec<String> = vec![
        "# 档案".to_string(),
        String::new(),
        "## 七 进度日志（新在上）".to_string(),
        String::new(),
    ];
    for i in 0..9 {
        let day = 18 - i;
        log_doc_parts.push(format!("- 2026-10-{day:02} 第 {} 条日志", i + 1));
    }
    log_doc_parts.push(String::new());
    log_doc_parts.push("## 八 结尾".to_string());
    log_doc_parts.push(String::new());
    log_doc_parts.push("尾部内容".to_string());
    let log_doc = log_doc_parts.join("\n");
    let rot = rotate_history_log(&log_doc);
    let kept_entries = rot
        .text
        .split('\n')
        .filter(|line| line.starts_with("- 2026-10-"))
        .count();
    ctx.check_n(149, kept_entries == 6, format!("kept={kept_entries}"));
    ctx.check_n(
        150,
        rot.archived.len() == 3,
        format!("archived={}", rot.archived.len()),
    );
    ctx.check_n(
        151,
        rot.text.contains("## 八 结尾") && rot.text.contains("尾部内容"),
        "",
    );

    let no_rot = rotate_history_log("# 档案\n\n## 进度日志\n- 只有一条\n");
    ctx.check_n(
        152,
        no_rot.archived.is_empty() && no_rot.text.contains("只有一条"),
        format!("archived={}", no_rot.archived.len()),
    );
}
