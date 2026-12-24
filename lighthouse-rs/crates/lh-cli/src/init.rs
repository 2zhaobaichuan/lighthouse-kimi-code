//! `init [--goal <id>]` — create the current goal's archive on demand from the embedded
//! template; never overwrites an existing archive and never creates extra files.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use lh_core::{Paths, default_goal_archive, goal_for_session, load_config, load_state};
use serde_json::Value;

pub const USAGE: &str = "用法：lighthouse-tool init [--goal <id>]";

/// Embedded goal-archive template from this crate's `assets/接手必读模板.md` (single source).
pub const TEMPLATE: &str = include_str!("../assets/接手必读模板.md");

pub const REQUIRED_SECTIONS: [&str; 3] = ["本项目所需能力", "用户长期指令与阶段目标", "当前工作线"];

pub fn run(args: &[String]) -> i32 {
    let mut goal_arg: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--goal" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("{USAGE}");
                    return 2;
                };
                if value.starts_with("--") {
                    eprintln!("{USAGE}");
                    return 2;
                }
                goal_arg = Some(value.clone());
                i += 2;
            }
            _ => {
                eprintln!("{USAGE}");
                return 2;
            }
        }
    }
    let paths = Paths::from_env();
    if !paths.state_dir.is_dir() || !paths.state_file.is_file() {
        eprintln!(
            "init 错误：未找到状态文件：{}（请确认 KIMI_CODE_HOME；需要先有状态才能确定目标）",
            paths.state_file.display()
        );
        return 1;
    }
    if let Err(err) = load_config(&paths) {
        eprintln!("init 错误：{}", err.message());
        return 1;
    }
    let state = match load_state(&paths) {
        Ok(state) => state,
        Err(err) => {
            eprintln!("init 错误：{}", err.message());
            return 1;
        }
    };
    let archive_path: String = if let Some(goal_id) = &goal_arg {
        let Some(goal) = state.goals.get(goal_id) else {
            eprintln!("目标不存在：{goal_id}");
            return 1;
        };
        match goal.get("archive_path").and_then(Value::as_str) {
            Some(p) if !p.trim().is_empty() => p.to_string(),
            _ => {
                eprintln!("init 错误：目标 {goal_id} 没有档案路径");
                return 1;
            }
        }
    } else {
        let Some(current) = state.current.clone() else {
            eprintln!("init 错误：当前没有活动会话，无法确定目标；请用 --goal <id>。");
            return 1;
        };
        if !state.sessions.contains_key(&current) {
            eprintln!("init 错误：当前会话 {current} 不在状态中");
            return 1;
        }
        let goal = goal_for_session(&state, &current);
        match goal.get("archive_path").and_then(Value::as_str) {
            Some(p) if !p.trim().is_empty() => p.to_string(),
            _ => {
                eprintln!("init 错误：当前会话没有可用档案路径");
                return 1;
            }
        }
    };
    let archive = PathBuf::from(&archive_path);
    if archive.is_file() {
        return report_existing(&archive);
    }
    if let Some(parent) = archive.parent()
        && !parent.as_os_str().is_empty()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        eprintln!("init 错误：无法创建档案目录：{err}");
        return 1;
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&archive)
    {
        Ok(mut handle) => {
            if let Err(err) = handle
                .write_all(TEMPLATE.as_bytes())
                .and_then(|_| handle.flush())
            {
                eprintln!("init 错误：写入档案失败：{err}");
                return 1;
            }
            println!("已创建档案：{}", archive.display());
            println!("请补齐「七 本项目所需能力」「八 用户长期指令与阶段目标」「九 当前工作线」。");
            0
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => report_existing(&archive),
        Err(err) => {
            eprintln!("init 错误：无法创建档案：{err}");
            1
        }
    }
}

fn report_existing(archive: &Path) -> i32 {
    println!("档案已存在，不覆盖：{}", archive.display());
    let text = match std::fs::read(archive) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(err) => {
            eprintln!("init 错误：无法读取既有档案：{err}");
            return 1;
        }
    };
    let mut missing = 0usize;
    for section in REQUIRED_SECTIONS {
        if !text.contains(section) {
            println!("缺口：{section}");
            missing += 1;
        }
    }
    if missing == 0 {
        println!("三节齐备");
    }
    0
}

/// Exposed for tests: expected default archive path in `project_root` for a goal id.
pub fn default_archive_for(project_root: &str, goal_id: &str) -> Option<PathBuf> {
    default_goal_archive(project_root, goal_id).ok()
}
