//! `extractWorkLine` (09 §3.3, v1.7 rules) and `isPlaceholder` (lib.mjs:1995-2006).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkLine {
    Production,
    Toolchain,
    Maintenance,
    Research,
    Mixed,
}

impl WorkLine {
    pub const ALL: [WorkLine; 5] = [
        WorkLine::Production,
        WorkLine::Toolchain,
        WorkLine::Maintenance,
        WorkLine::Research,
        WorkLine::Mixed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WorkLine::Production => "production",
            WorkLine::Toolchain => "toolchain",
            WorkLine::Maintenance => "maintenance",
            WorkLine::Research => "research",
            WorkLine::Mixed => "mixed",
        }
    }

    fn from_word(word: &str) -> Option<WorkLine> {
        if word.eq_ignore_ascii_case("production") {
            Some(WorkLine::Production)
        } else if word.eq_ignore_ascii_case("toolchain") {
            Some(WorkLine::Toolchain)
        } else if word.eq_ignore_ascii_case("maintenance") {
            Some(WorkLine::Maintenance)
        } else if word.eq_ignore_ascii_case("research") {
            Some(WorkLine::Research)
        } else if word.eq_ignore_ascii_case("mixed") {
            Some(WorkLine::Mixed)
        } else {
            None
        }
    }
}

impl fmt::Display for WorkLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WorkLine {
    type Err = crate::error::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        WorkLine::from_word(s.trim())
            .ok_or_else(|| crate::error::Error::new(format!("未知工作线枚举：{s}")))
    }
}

fn first_colon(line: &str) -> Option<(usize, usize)> {
    let ascii = line.find(':').map(|i| (i, 1usize));
    let full = line.find('：').map(|i| (i, '：'.len_utf8()));
    match (ascii, full) {
        (Some(a), Some(b)) => {
            if a.0 <= b.0 {
                Some(a)
            } else {
                Some(b)
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// First ASCII word (bounded by `[A-Za-z0-9_]`) equal to one of the five enum values.
fn find_enum(s: &str) -> Option<WorkLine> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if is_word_byte(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_word_byte(bytes[i]) {
                i += 1;
            }
            let word = std::str::from_utf8(&bytes[start..i]).unwrap_or("");
            if let Some(wl) = WorkLine::from_word(word) {
                return Some(wl);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn has_work_line_word(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if is_word_byte(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_word_byte(bytes[i]) {
                i += 1;
            }
            let word = std::str::from_utf8(&bytes[start..i]).unwrap_or("");
            if word.eq_ignore_ascii_case("work_line") {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

/// `^(#{1,4})\s+(.*)$`: only levels 1..=4 are headings; title is the remainder after whitespace.
fn heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0 || hashes > 4 {
        return None;
    }
    let rest = &line[hashes..];
    match rest.chars().next() {
        Some(c) if c.is_whitespace() => {}
        _ => return None,
    }
    let title = rest.trim_start_matches(char::is_whitespace);
    Some((hashes, title))
}

/// Strip key decoration: trim → repeatedly drop leading `>` and `- `/`* `/`+ ` → strip `**`/backticks/space.
fn strip_key_deco(s: &str) -> String {
    let mut t = s.trim().to_string();
    loop {
        let before = t.clone();
        if let Some(rest) = t.strip_prefix('>') {
            t = rest.trim_start().to_string();
        }
        let chars: Vec<char> = t.chars().collect();
        if chars.len() >= 2 && matches!(chars[0], '-' | '*' | '+') && chars[1].is_whitespace() {
            t = chars[2..]
                .iter()
                .collect::<String>()
                .trim_start()
                .to_string();
        }
        loop {
            let before_inner = t.clone();
            t = t.trim().to_string();
            if let Some(rest) = t.strip_prefix("**") {
                t = rest.to_string();
            } else if let Some(rest) = t.strip_prefix('`') {
                t = rest.to_string();
            }
            if t.len() >= 2 && t.ends_with("**") {
                t.truncate(t.len() - 2);
            } else if !t.is_empty() && t.ends_with('`') {
                t.pop();
            }
            if t == before_inner {
                break;
            }
        }
        if t == before {
            break;
        }
    }
    t.trim().to_string()
}

fn label_key_matches(key: &str) -> bool {
    let k = strip_key_deco(key);
    k.contains("工作线") || has_work_line_word(&k)
}

/// Label line: has a colon, and the text before the first colon (after decoration) names the work line.
fn label_value(line: &str) -> Option<&str> {
    let (idx, clen) = first_colon(line)?;
    let key = &line[..idx];
    if !label_key_matches(key) {
        return None;
    }
    Some(&line[idx + clen..])
}

/// `isPlaceholder` (lib.mjs:1995-2006).
pub fn is_placeholder(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_lowercase();
    for kw in ["待填", "待补", "待确认", "待用户确认", "tbd", "todo", "⚠"] {
        if lower.contains(kw) {
            return true;
        }
    }
    t.split('\n').any(|raw_line| {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let value = match first_colon(line) {
            Some((idx, clen)) => &line[idx + clen..],
            None => line,
        };
        let trimmed_start = value.trim_start();
        let after_marker = match trimmed_start.strip_prefix('-') {
            Some(rest) => rest.trim_start(),
            None => match trimmed_start.strip_prefix('*') {
                Some(rest) => rest.trim_start(),
                None => trimmed_start,
            },
        };
        let cleaned: String = after_marker
            .chars()
            .filter(|c| !matches!(c, '`' | '*' | '_'))
            .collect();
        let v = cleaned.trim();
        for tail in ["未确认", "未知", "暂无", "待定", "未填写"] {
            if let Some(rest) = v.strip_prefix(tail)
                && rest
                    .chars()
                    .all(|c| c == '。' || c == '！' || c == '!' || c.is_whitespace())
            {
                return true;
            }
        }
        false
    })
}

/// `extractWorkLine(archive_text)` (09 §3.3). Priority: ① section label lines > ② any label lines
/// > ③ bare-value lines inside a work-line heading section. Placeholder lines are always skipped.
pub fn extract_work_line(text: &str) -> Option<WorkLine> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();

    let mut in_section = vec![false; lines.len()];
    let mut idx = 0usize;
    while idx < lines.len() {
        if let Some((lvl, title)) = heading(lines[idx])
            && title.contains("工作线")
        {
            let mut j = idx + 1;
            while j < lines.len() {
                if let Some((l2, _)) = heading(lines[j])
                    && l2 <= lvl
                {
                    break;
                }
                in_section[j] = true;
                j += 1;
            }
            idx = j;
            continue;
        }
        idx += 1;
    }

    // Priority ①: label lines inside a work-line section.
    for (i, line) in lines.iter().enumerate() {
        if in_section[i]
            && !is_placeholder(line)
            && heading(line).is_none()
            && let Some(value) = label_value(line)
            && let Some(wl) = find_enum(value)
        {
            return Some(wl);
        }
    }

    // Priority ②: label lines anywhere in the document.
    for line in lines.iter() {
        if !is_placeholder(line)
            && heading(line).is_none()
            && let Some(value) = label_value(line)
            && let Some(wl) = find_enum(value)
        {
            return Some(wl);
        }
    }

    // Priority ③: bare-value lines inside a work-line section (non-empty, no colon).
    for (i, line) in lines.iter().enumerate() {
        if in_section[i] && !is_placeholder(line) && heading(line).is_none() {
            if line.trim().is_empty() {
                continue;
            }
            if line.contains(':') || line.contains('：') {
                continue;
            }
            if let Some(wl) = find_enum(line) {
                return Some(wl);
            }
        }
    }

    None
}
