//! `audit-intent-purity <crate-path> [--json]` — forbidden natural-language intent symbols and
//! public-function prefix whitelist (taskbook §12.4 red line).
//!
//! The scan reads raw source text (comments are NOT stripped), so L10 comments must also avoid
//! the forbidden literals.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub const USAGE: &str = "用法：lighthouse-tool audit-intent-purity <crate-path> [--json]";

pub const ALLOWED_PUB_FN_PREFIXES: [&str; 6] = [
    "normalize_",
    "check_",
    "count_",
    "detect_cycle",
    "path_prefix_",
    "validate_",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub file: String,
    pub line: usize,
    pub kind: &'static str,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurityReport {
    pub crate_path: String,
    pub ok: bool,
    pub files_scanned: usize,
    pub pub_fns: usize,
    pub violations: Vec<Violation>,
}

impl PurityReport {
    pub fn to_json(&self) -> Value {
        let violations: Vec<Value> = self
            .violations
            .iter()
            .map(|v| {
                json!({
                    "file": v.file,
                    "line": v.line,
                    "kind": v.kind,
                    "excerpt": v.excerpt,
                })
            })
            .collect();
        json!({
            "crate": self.crate_path,
            "ok": self.ok,
            "files_scanned": self.files_scanned,
            "pub_fns": self.pub_fns,
            "violations": violations,
        })
    }

    pub fn render_text(&self) -> String {
        let mut out = String::new();
        if self.ok {
            out.push_str(&format!(
                "audit-intent-purity: {} 通过（扫描 {} 个文件，{} 个 pub fn）\n",
                self.crate_path, self.files_scanned, self.pub_fns
            ));
        } else {
            for v in &self.violations {
                out.push_str(&format!(
                    "{}:{}: {} — {}\n",
                    v.file, v.line, v.kind, v.excerpt
                ));
            }
            out.push_str(&format!("结果：命中 {} 项红线\n", self.violations.len()));
        }
        out
    }
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Byte indices where `token` occurs as a complete identifier (prev and next are not ident
/// chars).
fn ident_occurrences(line: &str, token: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut from = 0usize;
    while let Some(pos) = line[from..].find(token) {
        let idx = from + pos;
        let end = idx + token.len();
        let prev_ok = line[..idx]
            .chars()
            .next_back()
            .map(|c| !is_ident_char(c))
            .unwrap_or(true);
        let next_ok = line[end..]
            .chars()
            .next()
            .map(|c| !is_ident_char(c))
            .unwrap_or(true);
        if prev_ok && next_ok {
            out.push(idx);
        }
        from = idx + 1;
        if from >= bytes.len() {
            break;
        }
    }
    out
}

/// Like [`ident_occurrences`] but the token already ends with `(`; only the leading boundary is
/// checked.
fn call_occurrences(line: &str, token: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(pos) = line[from..].find(token) {
        let idx = from + pos;
        let prev_ok = line[..idx]
            .chars()
            .next_back()
            .map(|c| !is_ident_char(c))
            .unwrap_or(true);
        if prev_ok {
            out.push(idx);
        }
        from = idx + 1;
        if from >= line.len() {
            break;
        }
    }
    out
}

fn contains_call_chinese_arg(line: &str) -> bool {
    for idx in call_occurrences(line, "contains(") {
        let start = idx + "contains(".len();
        let rest = &line[start..];
        // Scan to the matching ')' (nested parens counted) or the end of the line.
        let mut depth = 1usize;
        let mut arg = String::new();
        let mut closed = false;
        for ch in rest.chars() {
            match ch {
                '(' => {
                    depth += 1;
                    arg.push(ch);
                }
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        closed = true;
                        break;
                    }
                    arg.push(ch);
                }
                _ => arg.push(ch),
            }
        }
        let _ = closed;
        if arg.contains("不要") || arg.contains('别') {
            return true;
        }
    }
    false
}

fn has_nl_regex(line: &str) -> bool {
    !ident_occurrences(line, "Regex").is_empty()
        || !ident_occurrences(line, "RegexBuilder").is_empty()
        || line.contains("regex::")
        || !call_occurrences(line, "is_match(").is_empty()
}

fn has_forbidden_call(line: &str) -> bool {
    ["score(", "classify(", "intent_of("]
        .iter()
        .any(|tok| !call_occurrences(line, tok).is_empty())
}

/// Extracts `pub fn` / `pub async fn` / `pub unsafe fn` names on one line. `pub(crate)` and
/// other restricted visibilities are skipped.
fn pub_fn_names(line: &str) -> Vec<String> {
    let mut names = Vec::new();
    let bytes = line.as_bytes();
    let mut from = 0usize;
    while let Some(pos) = line[from..].find("pub") {
        let idx = from + pos;
        from = idx + 3;
        let prev_ok = line[..idx]
            .chars()
            .next_back()
            .map(|c| !is_ident_char(c))
            .unwrap_or(true);
        if !prev_ok {
            continue;
        }
        // What follows `pub`?
        let after = &line[idx + 3..];
        let Some(first) = after.chars().next() else {
            continue;
        };
        if first == '(' || is_ident_char(first) {
            continue;
        }
        let mut rest = after.trim_start();
        // Optional `async` / `unsafe` (either order, at most two modifiers).
        for _ in 0..2 {
            if let Some(stripped) = rest.strip_prefix("async")
                && stripped.chars().next().is_some_and(|c| c.is_whitespace())
            {
                rest = stripped.trim_start();
                continue;
            }
            if let Some(stripped) = rest.strip_prefix("unsafe")
                && stripped.chars().next().is_some_and(|c| c.is_whitespace())
            {
                rest = stripped.trim_start();
                continue;
            }
            break;
        }
        let Some(after_fn) = rest.strip_prefix("fn") else {
            continue;
        };
        if !after_fn.chars().next().is_some_and(|c| c.is_whitespace()) {
            continue;
        }
        let name_start = after_fn.trim_start();
        let name: String = name_start
            .chars()
            .take_while(|c| is_ident_char(*c))
            .collect();
        if !name.is_empty() {
            names.push(name);
        }
        let _ = bytes;
    }
    names
}

fn excerpt_of(line: &str) -> String {
    let trimmed = line.trim();
    trimmed.chars().take(160).collect()
}

pub fn check_rs_text(file: &str, text: &str) -> (usize, Vec<Violation>) {
    let mut pub_fns = 0usize;
    let mut violations: Vec<Violation> = Vec::new();
    for (idx, raw) in text.split('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let excerpt = excerpt_of(line);
        let mut push = |kind: &'static str| {
            if !violations
                .iter()
                .any(|v| v.line == line_no && v.kind == kind)
            {
                violations.push(Violation {
                    file: file.to_string(),
                    line: line_no,
                    kind,
                    excerpt: excerpt.clone(),
                });
            }
        };
        if contains_call_chinese_arg(line) {
            push("cn_contains");
        }
        if has_nl_regex(line) {
            push("nl_regex");
        }
        if has_forbidden_call(line) {
            push("forbidden_call");
        }
        for name in pub_fn_names(line) {
            pub_fns += 1;
            if !ALLOWED_PUB_FN_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                push("pub_fn_prefix");
            }
        }
    }
    (pub_fns, violations)
}

fn collect_rs_files(src: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![src.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("rs"))
                    .unwrap_or(false)
            {
                let rel = path
                    .strip_prefix(src)
                    .map(|p| {
                        let parts: Vec<String> = p
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy().to_string())
                            .collect();
                        format!("src/{}", parts.join("/"))
                    })
                    .unwrap_or_else(|_| path.to_string_lossy().to_string());
                out.push((rel, path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn audit_intent_purity(crate_path: &Path) -> PurityReport {
    let src = crate_path.join("src");
    let files = collect_rs_files(&src);
    let mut pub_fns = 0usize;
    let mut violations: Vec<Violation> = Vec::new();
    for (rel, path) in &files {
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let (n, mut found) = check_rs_text(rel, &text);
        pub_fns += n;
        violations.append(&mut found);
    }
    violations.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
    let ok = violations.is_empty();
    PurityReport {
        crate_path: crate_path.to_string_lossy().to_string(),
        ok,
        files_scanned: files.len(),
        pub_fns,
        violations,
    }
}

/// CLI entry for `audit-intent-purity <crate-path> [--json]`.
pub fn run(args: &[String]) -> i32 {
    let mut json_flag = false;
    let mut crate_path: Option<String> = None;
    for arg in args {
        if arg == "--json" {
            if json_flag {
                eprintln!("{USAGE}");
                return 2;
            }
            json_flag = true;
        } else if arg.starts_with('-') {
            eprintln!("{USAGE}");
            return 2;
        } else if crate_path.is_none() {
            crate_path = Some(arg.clone());
        } else {
            eprintln!("{USAGE}");
            return 2;
        }
    }
    let Some(crate_path) = crate_path else {
        eprintln!("{USAGE}");
        return 2;
    };
    let root = PathBuf::from(&crate_path);
    if !root.is_dir() || !root.join("src").is_dir() {
        eprintln!("{USAGE}");
        return 2;
    }
    let report = audit_intent_purity(&root);
    if json_flag {
        println!(
            "{}",
            serde_json::to_string_pretty(&report.to_json()).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        print!("{}", report.render_text());
    }
    if report.ok { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundary_helpers() {
        assert!(call_occurrences("let x = my_score(1);", "score(").is_empty());
        assert!(call_occurrences("let x = reclassify(1);", "classify(").is_empty());
        assert!(!call_occurrences("let x = score(1);", "score(").is_empty());
        assert!(!call_occurrences("let x = classify(1);", "classify(").is_empty());
        assert!(!call_occurrences("let x = intent_of(1);", "intent_of(").is_empty());
        assert!(try_pub_fn("pub fn helper() {}"));
        assert!(try_pub_fn("    pub async fn x() {}"));
        assert!(try_pub_fn("pub unsafe fn y() {}"));
        assert!(!try_pub_fn("pub(crate) fn ok() {}"));
        assert!(!try_pub_fn("pub fn normalize_a() {}"));
    }

    fn try_pub_fn(line: &str) -> bool {
        let names = pub_fn_names(line);
        names
            .iter()
            .any(|n| !ALLOWED_PUB_FN_PREFIXES.iter().any(|p| n.starts_with(p)))
    }
}
