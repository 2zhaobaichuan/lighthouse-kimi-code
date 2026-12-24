//! Size gate and history-log rotation (lib.mjs:1890-1973).
//!
//! `measure_archive` (three budgets, verdict, advice) and `rotate_history_log` (keep 6 entries).

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::js::{is_js_space, js_trim};
use crate::paths::{ARCHIVE_FILENAME, find_project_root, join_node_path};
use crate::relay::{heading_line, heading_start, split_js_lines};

pub const BOARD_FILENAME: &str = "进度看板.md";
pub const HISTORY_LOG_FILENAME: &str = "【灯塔协议】历史日志.md";
pub const MAX_LIVE_ENTRIES: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SizeGrade {
    Ok,
    Warn,
    Err,
}

impl SizeGrade {
    pub fn as_str(self) -> &'static str {
        match self {
            SizeGrade::Ok => "ok",
            SizeGrade::Warn => "warn",
            SizeGrade::Err => "err",
        }
    }
}

/// `{ ok, warn, label }` budget descriptor (lib.mjs:78-82).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SizeBudget {
    pub ok: usize,
    pub warn: usize,
    pub label: &'static str,
}

/// `SIZE_BUDGETS` (lib.mjs:78-82).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SizeBudgets {
    pub archive: SizeBudget,
    pub board: SizeBudget,
    pub relay: SizeBudget,
}

pub const SIZE_BUDGETS: SizeBudgets = SizeBudgets {
    archive: SizeBudget {
        ok: 8000,
        warn: 14000,
        label: "接手必读",
    },
    board: SizeBudget {
        ok: 6000,
        warn: 10000,
        label: "进度看板",
    },
    relay: SizeBudget {
        ok: 8000,
        warn: 16000,
        label: "接力包",
    },
};

pub const GOAL_ARCHIVE_SIZE_BUDGET: SizeBudget = SizeBudget {
    ok: 12_000,
    warn: 16_000,
    label: "目标档案",
};

/// Pure path classification: true iff the parent directory components (excluding the
/// final file component) contain an adjacent `".lighthouse"`, `"goals"` pair.
pub fn is_goal_archive_path(path: &Path) -> bool {
    let normals: Vec<std::borrow::Cow<'_, str>> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy()),
            _ => None,
        })
        .collect();
    if normals.len() < 3 {
        return false;
    }
    let parents = &normals[..normals.len() - 1];
    parents
        .windows(2)
        .any(|w| w[0] == ".lighthouse" && w[1] == "goals")
}

pub fn budget_for_archive_path(path: &Path) -> SizeBudget {
    if is_goal_archive_path(path) {
        GOAL_ARCHIVE_SIZE_BUDGET
    } else {
        SIZE_BUDGETS.archive
    }
}

/// Goal-archive advice builder (pure). Section sizes are UTF-16 code units of
/// `lines[s..e].join("\n")` (heading included, no trailing newline), bounded by the same
/// `heading_start` rules as `extract_section_span`/`rotate_history_log`. Log entry count
/// uses the same `is_entry_line` bullets plus Markdown table data rows (excluding the
/// first header row and separator rows).
pub fn build_goal_archive_advice_from_text(
    text: &str,
    chars: usize,
    budget: &SizeBudget,
    grade: SizeGrade,
) -> Option<String> {
    if grade == SizeGrade::Ok {
        return None;
    }
    let lines = split_js_lines(text);
    let d_ok = chars.saturating_sub(budget.ok);
    let first = match grade {
        SizeGrade::Warn => format!(
            "{} {chars} 字符（ok 上限 {}，warn 上限 {}，当前 warn）：距离回到 ok（≤{}）还差 {d_ok} 字符。",
            budget.label, budget.ok, budget.warn, budget.ok
        ),
        SizeGrade::Err => {
            let d_warn = chars.saturating_sub(budget.warn);
            format!(
                "{} {chars} 字符（ok 上限 {}，warn 上限 {}，当前 err）：距离脱离 err（warn 上限 {}，降至 ≤{}）还差 {d_warn} 字符，距离回到 ok（≤{}）还差 {d_ok} 字符。",
                budget.label, budget.ok, budget.warn, budget.warn, budget.warn, budget.ok
            )
        }
        SizeGrade::Ok => return None,
    };

    let mut headings: Vec<(usize, usize, &str)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some((level, title)) = heading_line(line) {
            headings.push((i, level, title));
        }
    }
    let mut sections: Vec<(String, usize)> = Vec::new();
    for (s, level, title) in &headings {
        if *level != 2 {
            continue;
        }
        let mut e = lines.len();
        for (j, line) in lines.iter().enumerate().skip(s + 1) {
            if let Some(h) = heading_start(line)
                && h <= 2
            {
                e = j;
                break;
            }
        }
        let sec_chars = lines[*s..e].join("\n").encode_utf16().count();
        let t = title.trim();
        let label = if t.is_empty() { "（无标题）" } else { t };
        sections.push((label.to_string(), sec_chars));
    }
    sections.sort_by_key(|a| std::cmp::Reverse(a.1));
    let second = if sections.is_empty() {
        "未检出 ## 二级章节，请直接精简正文中与报告/证据重复的细节。".to_string()
    } else {
        let k = sections.len().min(3);
        let items: Vec<String> = sections[..k]
            .iter()
            .map(|(t, c)| format!("「{t}」 {c} 字符"))
            .collect();
        format!(
            "字符数最大的 {k} 个 ## 章节：{}；优先到最大章节删减与审查报告/证据文件重复的明细和原始日志摘录（细节写证据文件路径，不整段搬进档案）。",
            items.join("、")
        )
    };

    let mut log_entries = 0usize;
    if let Some((start, level)) = headings
        .iter()
        .find(|(_, _, title)| title.contains("进度日志"))
        .map(|(s, l, _)| (*s, *l))
    {
        let mut end = lines.len();
        for (i, line) in lines.iter().enumerate().skip(start + 1) {
            if let Some(h) = heading_start(line)
                && h <= level
            {
                end = i;
                break;
            }
        }
        let mut bullet_count = 0usize;
        let mut table_row_count = 0usize;
        let mut table_header_seen = false;
        for line in &lines[start + 1..end] {
            if is_entry_line(line) {
                bullet_count += 1;
            }
            let t = line.trim();
            if !t.starts_with('|') {
                table_header_seen = false;
            } else if t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t')) {
                // separator row: skip without touching table_header_seen
            } else if !table_header_seen {
                table_header_seen = true;
            } else {
                table_row_count += 1;
            }
        }
        log_entries = bullet_count + table_row_count;
    }
    let third = if log_entries > MAX_LIVE_ENTRIES {
        format!(
            "「进度日志」现有 {log_entries} 条记录（>6）：可把最老 {} 条移入 {HISTORY_LOG_FILENAME}，正文只留最近 6 条。",
            log_entries - MAX_LIVE_ENTRIES
        )
    } else {
        format!("进度日志记录 {log_entries} 条（≤6），无需日志轮转，直接精简上述最大章节即可。")
    };

    Some(format!("{first}{second}{third}"))
}

/// `gradeSize(chars, budget)` (lib.mjs:1899-1903).
pub fn grade_size(chars: usize, budget: &SizeBudget) -> SizeGrade {
    if chars <= budget.ok {
        SizeGrade::Ok
    } else if chars <= budget.warn {
        SizeGrade::Warn
    } else {
        SizeGrade::Err
    }
}

/// `findBoardFile(cwd)` (lib.mjs:1891-1897): `00_项目状态/进度看板.md` first, then
/// `进度看板.md`, joined onto `cwd`.
pub fn find_board_file(cwd: &str) -> Option<PathBuf> {
    for rel in ["00_项目状态/进度看板.md", BOARD_FILENAME] {
        let p = join_node_path(Path::new(cwd), &[rel]);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Output of `measureFile` (lib.mjs:1905-1913).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasuredFile {
    pub path: Option<String>,
    pub exists: bool,
    pub chars: usize,
    pub bytes: usize,
}

/// `measureFile(p)` (lib.mjs:1905-1913). `chars` is the UTF-16 code-unit length (JS
/// `String.length`); `bytes` is the UTF-8 byte length of the decoded text.
pub fn measure_file(p: Option<&Path>) -> MeasuredFile {
    let Some(path) = p else {
        return MeasuredFile {
            path: None,
            exists: false,
            chars: 0,
            bytes: 0,
        };
    };
    let path_str = path.to_string_lossy().to_string();
    match std::fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            MeasuredFile {
                path: Some(path_str),
                exists: true,
                chars: text.encode_utf16().count(),
                bytes: text.len(),
            }
        }
        Err(_) => MeasuredFile {
            path: Some(path_str),
            exists: false,
            chars: 0,
            bytes: 0,
        },
    }
}

/// A measured archive or board with its budget and grade (lib.mjs:1936-1937).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchiveEntry {
    pub path: Option<String>,
    pub exists: bool,
    pub chars: usize,
    pub bytes: usize,
    pub budget: SizeBudget,
    pub grade: SizeGrade,
}

/// Relay prompt size (lib.mjs:1938).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelaySize {
    pub chars: usize,
    pub budget: SizeBudget,
    pub grade: SizeGrade,
}

/// Result of `measureArchive` (lib.mjs:1935-1944).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchiveMeasurement {
    pub archive: ArchiveEntry,
    pub board: ArchiveEntry,
    pub relay: RelaySize,
    pub total_chars: usize,
    pub verdict: SizeGrade,
    pub advice: Vec<String>,
}

/// `measureArchive(cwd, handoffPrompt, archivePath)` (lib.mjs:1931-1945).
pub fn measure_archive(
    cwd: &str,
    handoff_prompt: &str,
    archive_path: Option<&str>,
) -> ArchiveMeasurement {
    let root_or_cwd = match find_project_root(cwd) {
        Some(root) => root.to_string_lossy().to_string(),
        None => cwd.to_string(),
    };
    let archive_file: PathBuf = match archive_path.filter(|s| !s.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => join_node_path(Path::new(&root_or_cwd), &[ARCHIVE_FILENAME]),
    };
    let archive_measured = measure_file(Some(&archive_file));
    let board_file = find_board_file(&root_or_cwd);
    let board_measured = measure_file(board_file.as_deref());
    let relay_chars = handoff_prompt.encode_utf16().count();

    let archive_budget = budget_for_archive_path(&archive_file);
    let archive = ArchiveEntry {
        path: archive_measured.path,
        exists: archive_measured.exists,
        chars: archive_measured.chars,
        bytes: archive_measured.bytes,
        budget: archive_budget,
        grade: grade_size(archive_measured.chars, &archive_budget),
    };
    let board = ArchiveEntry {
        path: board_measured.path,
        exists: board_measured.exists,
        chars: board_measured.chars,
        bytes: board_measured.bytes,
        budget: SIZE_BUDGETS.board,
        grade: grade_size(board_measured.chars, &SIZE_BUDGETS.board),
    };
    let relay = RelaySize {
        chars: relay_chars,
        budget: SIZE_BUDGETS.relay,
        grade: grade_size(relay_chars, &SIZE_BUDGETS.relay),
    };
    let total_chars = archive.chars + board.chars + relay_chars;
    let verdict = if [archive.grade, board.grade, relay.grade].contains(&SizeGrade::Err) {
        SizeGrade::Err
    } else if [archive.grade, board.grade, relay.grade].contains(&SizeGrade::Warn) {
        SizeGrade::Warn
    } else {
        SizeGrade::Ok
    };

    let mut advice: Vec<String> = Vec::new();
    if archive.grade != SizeGrade::Ok {
        if is_goal_archive_path(&archive_file) {
            let text = std::fs::read_to_string(&archive_file).unwrap_or_default();
            if let Some(tip) = build_goal_archive_advice_from_text(
                &text,
                archive.chars,
                &archive_budget,
                archive.grade,
            ) {
                advice.push(tip);
            }
        } else {
            advice.push(format!(
                "接手必读 {} 字符（预算 ≤{}）：把「进度日志」较老的条目移入 {}，正文只留最近 5–6 条；并删掉与看板重复的版本号/工作线（单一事实源）。",
                archive.chars, archive.budget.ok, HISTORY_LOG_FILENAME
            ));
        }
    }
    if board.grade != SizeGrade::Ok {
        advice.push(format!(
            "进度看板 {} 字符（预算 ≤{}）：状态行不再复述技能/插件版本与工作线，改为\"见接手必读\"；日志同样只留最近几条。",
            board.chars, board.budget.ok
        ));
    }
    if relay.grade != SizeGrade::Ok {
        advice.push(format!(
            "接力包 {} 字符（预算 ≤{}）：细节写进档案或单独的任务文件，交接词只留结论、路径、禁止事项。",
            relay.chars, relay.budget.ok
        ));
    }

    ArchiveMeasurement {
        archive,
        board,
        relay,
        total_chars,
        verdict,
        advice,
    }
}

/// Result of `rotateHistoryLog` (lib.mjs:1947-1973).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationResult {
    pub text: String,
    pub archived: Vec<String>,
}

fn is_entry_line(line: &str) -> bool {
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first != '-' && first != '*' {
        return false;
    }
    if !chars.next().is_some_and(is_js_space) {
        return false;
    }
    let mut leading = line.chars();
    let c1 = leading.next();
    let c2 = leading.next();
    !matches!((c1, c2), (Some(a), Some(b)) if is_js_space(a) && is_js_space(b))
}

/// `rotateHistoryLog(archiveText)` (lib.mjs:1947-1973). Keeps at most the first 6 entry lines
/// of the first `进度日志` heading section; older entries move to `archived`.
pub fn rotate_history_log(archive_text: &str) -> RotationResult {
    if archive_text.is_empty() {
        return RotationResult {
            text: archive_text.to_string(),
            archived: Vec::new(),
        };
    }
    let lines = split_js_lines(archive_text);
    let mut start: Option<(usize, usize)> = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some((level, title)) = heading_line(line)
            && title.contains("进度日志")
        {
            start = Some((i, level));
            break;
        }
    }
    let Some((start, level)) = start else {
        return RotationResult {
            text: archive_text.to_string(),
            archived: Vec::new(),
        };
    };
    let mut end = lines.len();
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        if let Some(h) = heading_start(line)
            && h <= level
        {
            end = i;
            break;
        }
    }
    let body = &lines[start + 1..end];
    let idx: Vec<usize> = body
        .iter()
        .enumerate()
        .filter(|(_, line)| is_entry_line(line))
        .map(|(i, _)| i)
        .collect();
    if idx.len() <= MAX_LIVE_ENTRIES {
        return RotationResult {
            text: archive_text.to_string(),
            archived: Vec::new(),
        };
    }
    let cut_from = idx[MAX_LIVE_ENTRIES];
    let kept = &body[..cut_from];
    let moved = &body[cut_from..];
    let mut next: Vec<&str> = Vec::new();
    next.extend_from_slice(&lines[..start + 1]);
    next.extend_from_slice(kept);
    next.extend_from_slice(&lines[end..]);
    let archived: Vec<String> = moved
        .iter()
        .filter(|line| !js_trim(line).is_empty())
        .map(|line| (*line).to_string())
        .collect();
    RotationResult {
        text: next.join("\n"),
        archived,
    }
}
