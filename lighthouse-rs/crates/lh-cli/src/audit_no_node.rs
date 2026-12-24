//! `audit-no-node <plugin-root> [--json]` — seven-item veto audit (09 §4.6 / taskbook §13.2).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub const USAGE: &str = "用法：lighthouse-tool audit-no-node <plugin-root> [--json]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditItem {
    pub n: u32,
    pub surface: &'static str,
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditReport {
    pub root: String,
    pub pass: usize,
    pub fail: usize,
    pub run_blocked: usize,
    pub decl_blocked: usize,
    pub items: Vec<AuditItem>,
}

impl AuditReport {
    pub fn to_json(&self) -> Value {
        let items: Vec<Value> = self
            .items
            .iter()
            .map(|item| {
                json!({
                    "n": item.n,
                    "surface": item.surface,
                    "name": item.name,
                    "ok": item.ok,
                    "detail": item.detail,
                })
            })
            .collect();
        json!({
            "root": self.root,
            "pass": self.pass,
            "fail": self.fail,
            "run_blocked": self.run_blocked,
            "decl_blocked": self.decl_blocked,
            "items": items,
        })
    }

    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("audit-no-node: {}\n", self.root));
        for item in &self.items {
            let status = if item.ok { "PASS" } else { "FAIL" };
            if item.detail.is_empty() {
                out.push_str(&format!(
                    "[{status}] {} ({}) {}\n",
                    item.n, item.surface, item.name
                ));
            } else {
                let detail = single_line(&item.detail);
                out.push_str(&format!(
                    "[{status}] {} ({}) {} — {}\n",
                    item.n, item.surface, item.name, detail
                ));
            }
        }
        out.push_str(&format!(
            "结果：{}/7 通过；运行面阻断 {}；声明面阻断 {}\n",
            self.pass, self.run_blocked, self.decl_blocked
        ));
        out
    }
}

fn single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn normalize_rel(path: &Path, root: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

/// Every regular file below `root`, not following symlinks, sorted by normalized relative path.
fn walk_files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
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
            } else if ft.is_file() {
                out.push((normalize_rel(&path, root), path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn extension_lower(name: &str) -> String {
    match name.rfind('.') {
        Some(idx) if idx > 0 => name[idx + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn file_name_str(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_ascii_lowercase().contains(needle)
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Case-insensitive word-boundary `node`: the char before and after `node` must not be an
/// ASCII letter/digit/underscore. `-` is also treated as a name character so hyphenated
/// helper names such as `my-node-runner.exe` are not flagged (taskbook §4.3 negative case).
pub fn contains_word_node_ci(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut from = 0usize;
    while let Some(pos) = lower[from..].find("node") {
        let idx = from + pos;
        let prev_ok = if idx == 0 {
            true
        } else {
            lower[..idx]
                .chars()
                .next_back()
                .map(|c| !is_word_char(c))
                .unwrap_or(true)
        };
        let end = idx + 4;
        let next_ok = if end >= bytes.len() {
            true
        } else {
            lower[end..]
                .chars()
                .next()
                .map(|c| !is_word_char(c))
                .unwrap_or(true)
        };
        if prev_ok && next_ok {
            return true;
        }
        from = idx + 1;
        if from >= lower.len() {
            break;
        }
    }
    false
}

fn manifest_danger(text: &str) -> bool {
    contains_word_node_ci(text) || contains_ci(text, ".mjs")
}

fn read_manifest(root: &Path) -> Result<Value, String> {
    let path = root.join("kimi.plugin.json");
    if !path.is_file() {
        return Err("kimi.plugin.json 缺失".to_string());
    }
    let text =
        fs::read_to_string(&path).map_err(|err| format!("kimi.plugin.json 读取失败：{err}"))?;
    serde_json::from_str::<Value>(&text)
        .map_err(|err| format!("kimi.plugin.json JSON 解析失败：{err}"))
}

fn join_detail(items: &[String], limit: usize) -> String {
    if items.len() <= limit {
        items.join("；")
    } else {
        format!("{}；…（共 {} 项）", items[..limit].join("；"), items.len())
    }
}

fn check_no_js_runtime_files(files: &[(String, PathBuf)]) -> AuditItem {
    let mut hits: Vec<String> = Vec::new();
    for (rel, path) in files {
        let name = file_name_str(path);
        let name_lower = name.to_ascii_lowercase();
        let ext = extension_lower(&name);
        let segment_hit = rel
            .split('/')
            .any(|seg| seg.eq_ignore_ascii_case("node_modules"));
        if matches!(ext.as_str(), "js" | "mjs" | "cjs")
            || name_lower == "package.json"
            || segment_hit
        {
            hits.push(rel.clone());
        }
    }
    AuditItem {
        n: 1,
        surface: "运行面",
        name: "no_js_runtime_files",
        ok: hits.is_empty(),
        detail: join_detail(&hits, 10),
    }
}

fn check_manifest_no_node(manifest: &Result<Value, String>) -> AuditItem {
    let mut hits: Vec<String> = Vec::new();
    match manifest {
        Err(err) => hits.push(err.clone()),
        Ok(value) => {
            if let Some(Value::Object(servers)) = value.get("mcpServers") {
                for (name, server) in servers {
                    match server.get("command") {
                        Some(Value::String(cmd)) => {
                            if manifest_danger(cmd) {
                                hits.push(format!("mcpServers.{name}.command={cmd}"));
                            }
                        }
                        Some(other) => {
                            hits.push(format!("mcpServers.{name}.command 不是字符串（{other}）"));
                        }
                        None => {
                            hits.push(format!("mcpServers.{name}.command 缺失"));
                        }
                    }
                }
            }
            if let Some(Value::Array(hooks)) = value.get("hooks") {
                for (idx, hook) in hooks.iter().enumerate() {
                    match hook.get("command") {
                        Some(Value::String(cmd)) => {
                            if manifest_danger(cmd) {
                                hits.push(format!("hooks[{idx}].command={cmd}"));
                            }
                        }
                        Some(other) => {
                            hits.push(format!("hooks[{idx}].command 不是字符串（{other}）"));
                        }
                        None => {
                            hits.push(format!("hooks[{idx}].command 缺失"));
                        }
                    }
                }
            }
        }
    }
    AuditItem {
        n: 2,
        surface: "运行面",
        name: "manifest_no_node",
        ok: hits.is_empty(),
        detail: join_detail(&hits, 10),
    }
}

fn first_decl_hit(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    ["node ", "node.js", ".mjs"]
        .into_iter()
        .find(|term| lower.contains(term))
}

fn check_markdown_no_node(
    files: &[(String, PathBuf)],
    manifest: &Result<Value, String>,
) -> AuditItem {
    let mut hits: Vec<String> = Vec::new();
    for (rel, path) in files {
        if extension_lower(&file_name_str(path)) != "md" {
            continue;
        }
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if let Some(term) = first_decl_hit(&text) {
            hits.push(format!("{rel}: {}", term.trim_end()));
        }
    }
    if let Ok(value) = manifest {
        let long_desc = value
            .get("interface")
            .and_then(|iface| iface.get("longDescription"))
            .or_else(|| value.get("longDescription"));
        if let Some(Value::String(text)) = long_desc
            && let Some(term) = first_decl_hit(text)
        {
            hits.push(format!(
                "kimi.plugin.json (longDescription): {}",
                term.trim_end()
            ));
        }
    }
    AuditItem {
        n: 3,
        surface: "声明面",
        name: "markdown_no_node",
        ok: hits.is_empty(),
        detail: join_detail(&hits, 10),
    }
}

#[cfg(windows)]
fn magic_ok(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && &bytes[..2] == b"MZ"
}

#[cfg(target_os = "linux")]
fn magic_ok(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == b"\x7fELF"
}

#[cfg(target_os = "macos")]
fn magic_ok(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && matches!(
            &bytes[..4],
            [0xFE, 0xED, 0xFA, 0xCE]
                | [0xCE, 0xFA, 0xED, 0xFE]
                | [0xFE, 0xED, 0xFA, 0xCF]
                | [0xCF, 0xFA, 0xED, 0xFE]
        )
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn magic_ok(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..2] == b"MZ"
}

fn check_bin_executables(root: &Path) -> AuditItem {
    let bin = root.join("bin");
    if !bin.is_dir() {
        return AuditItem {
            n: 4,
            surface: "运行面",
            name: "bin_executables",
            ok: false,
            detail: "bin/ 不存在".to_string(),
        };
    }
    let files = walk_files(&bin);
    if files.is_empty() {
        return AuditItem {
            n: 4,
            surface: "运行面",
            name: "bin_executables",
            ok: false,
            detail: "bin/ 中没有可执行文件".to_string(),
        };
    }
    let mut bad: Vec<String> = Vec::new();
    for (rel, path) in &files {
        let ok = fs::read(path)
            .map(|bytes| magic_ok(&bytes))
            .unwrap_or(false);
        if !ok {
            bad.push(format!("bin/{rel}"));
        }
    }
    AuditItem {
        n: 4,
        surface: "运行面",
        name: "bin_executables",
        ok: bad.is_empty(),
        detail: join_detail(&bad, 10),
    }
}

fn strip_verbatim_prefix(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        p.to_string()
    }
}

fn canonical_norm(path: &Path) -> Option<String> {
    let canon = fs::canonicalize(path).ok()?;
    let mut s = strip_verbatim_prefix(&canon.to_string_lossy());
    s = s.replace('\\', "/");
    while s.ends_with('/') && s.len() > 1 {
        s.pop();
    }
    #[cfg(windows)]
    {
        s = s.to_lowercase();
    }
    Some(s)
}

fn hook_command_allowed(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.starts_with(".\\bin\\") || trimmed.starts_with("%KIMI_PLUGIN_ROOT%") {
        return true;
    }
    // Hook commands must start with `.\bin\` or `%KIMI_PLUGIN_ROOT%`; every other form
    // (including the forward-slash `./bin/` spelling) is rejected.
    false
}

fn check_path_rules(root: &Path, manifest: &Result<Value, String>) -> AuditItem {
    let mut hits: Vec<String> = Vec::new();
    let value = match manifest {
        Err(err) => {
            return AuditItem {
                n: 5,
                surface: "运行面",
                name: "path_rules",
                ok: false,
                detail: err.clone(),
            };
        }
        Ok(v) => v,
    };
    let root_canon = canonical_norm(root);
    if let Some(Value::Object(servers)) = value.get("mcpServers") {
        for (name, server) in servers {
            let cmd = match server.get("command") {
                Some(Value::String(s)) => s.clone(),
                _ => {
                    hits.push(format!("mcpServers.{name}.command 不是字符串"));
                    continue;
                }
            };
            if !cmd.starts_with("./") {
                hits.push(format!("mcpServers.{name}.command 不以 ./ 开头：{cmd}"));
                continue;
            }
            let rel = &cmd[2..];
            let mut target = root.to_path_buf();
            for seg in rel.split('/') {
                target.push(seg);
            }
            if !target.exists() {
                hits.push(format!("mcpServers.{name}.command 目标不存在：{cmd}"));
                continue;
            }
            let target_canon = canonical_norm(&target);
            match (&root_canon, &target_canon) {
                (Some(rc), Some(tc)) => {
                    let inside = tc.starts_with(&format!("{rc}/"));
                    if !inside {
                        hits.push(format!("mcpServers.{name}.command 目标越出包目录：{cmd}"));
                    }
                }
                _ => hits.push(format!("mcpServers.{name}.command 无法解析目标：{cmd}")),
            }
        }
    }
    if let Some(Value::Array(hooks)) = value.get("hooks") {
        for (idx, hook) in hooks.iter().enumerate() {
            match hook.get("command") {
                Some(Value::String(cmd)) => {
                    if !hook_command_allowed(cmd) {
                        hits.push(format!(
                            "hooks[{idx}].command 必须位于 .\\bin\\ 或 %KIMI_PLUGIN_ROOT% 下：{}",
                            cmd.trim()
                        ));
                    }
                }
                _ => hits.push(format!("hooks[{idx}].command 不是字符串")),
            }
        }
    }
    AuditItem {
        n: 5,
        surface: "运行面",
        name: "path_rules",
        ok: hits.is_empty(),
        detail: join_detail(&hits, 10),
    }
}

fn check_no_node_wrappers(files: &[(String, PathBuf)]) -> AuditItem {
    let mut hits: Vec<String> = Vec::new();
    for (rel, path) in files {
        let name = file_name_str(path).to_ascii_lowercase();
        let stem = name.split('.').next().unwrap_or("").to_string();
        let ext = extension_lower(&name);
        if matches!(stem.as_str(), "node" | "npm" | "npx") || matches!(ext.as_str(), "cmd" | "bat")
        {
            hits.push(rel.clone());
        }
    }
    AuditItem {
        n: 6,
        surface: "运行面",
        name: "no_node_wrappers",
        ok: hits.is_empty(),
        detail: join_detail(&hits, 10),
    }
}

fn strip_quotes(token: &str) -> &str {
    token.trim_matches(|c| c == '"' || c == '\'')
}

/// Returns (line_no, original_line) for each command hit inside fenced code blocks.
fn scan_command_lines(text: &str) -> Vec<(usize, String)> {
    let mut hits: Vec<(usize, String)> = Vec::new();
    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;
    for (idx, raw) in text.split('\n').enumerate() {
        let line_no = idx + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed_start = raw.trim_start();
        let trimmed = raw.trim();
        if !in_fence {
            let first = trimmed_start.chars().next();
            if let Some(c @ ('`' | '~')) = first {
                let run = trimmed_start.chars().take_while(|ch| *ch == c).count();
                if run >= 3 {
                    in_fence = true;
                    fence_char = c;
                    fence_len = run;
                    continue;
                }
            }
            continue;
        }
        // Inside a fence: a line made only of the fence char (>= opening length) closes it.
        if !trimmed.is_empty()
            && trimmed.chars().all(|ch| ch == fence_char)
            && trimmed.chars().count() >= fence_len
        {
            in_fence = false;
            continue;
        }
        let content = match trimmed_start.strip_prefix("$ ") {
            Some(rest) => rest.trim(),
            None => trimmed,
        };
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = content.split_whitespace().collect();
        let Some(first) = tokens.first() else {
            continue;
        };
        let first_lower = first.to_ascii_lowercase();
        let first_hit = matches!(
            first_lower.as_str(),
            "node" | "node.exe" | "npm" | "npm.cmd" | "npx" | "npx.cmd"
        );
        let mjs_hit = tokens.iter().any(|tok| {
            let cleaned = strip_quotes(tok).to_ascii_lowercase();
            cleaned.ends_with(".mjs")
        });
        if first_hit || mjs_hit {
            hits.push((line_no, trimmed.to_string()));
        }
    }
    hits
}

fn check_command_bodies(root: &Path) -> AuditItem {
    let cmd_dir = root.join("commands");
    if !cmd_dir.is_dir() {
        return AuditItem {
            n: 7,
            surface: "运行面",
            name: "command_bodies",
            ok: true,
            detail: String::new(),
        };
    }
    let mut md_files: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&cmd_dir) {
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            let path = entry.path();
            let name = file_name_str(&path);
            if extension_lower(&name) == "md" {
                md_files.push((name, path));
            }
        }
    }
    md_files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hits: Vec<String> = Vec::new();
    for (name, path) in &md_files {
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for (line_no, line) in scan_command_lines(&text) {
            hits.push(format!("commands/{name}:{line_no}: {line}"));
        }
    }
    AuditItem {
        n: 7,
        surface: "运行面",
        name: "command_bodies",
        ok: hits.is_empty(),
        detail: join_detail(&hits, 10),
    }
}

pub fn audit_no_node(root: &Path) -> AuditReport {
    let files = walk_files(root);
    let manifest = read_manifest(root);
    let items = vec![
        check_no_js_runtime_files(&files),
        check_manifest_no_node(&manifest),
        check_markdown_no_node(&files, &manifest),
        check_bin_executables(root),
        check_path_rules(root, &manifest),
        check_no_node_wrappers(&files),
        check_command_bodies(root),
    ];
    let pass = items.iter().filter(|i| i.ok).count();
    let fail = items.len() - pass;
    let run_blocked = items
        .iter()
        .filter(|i| !i.ok && i.surface == "运行面")
        .count();
    let decl_blocked = items
        .iter()
        .filter(|i| !i.ok && i.surface == "声明面")
        .count();
    AuditReport {
        root: root.to_string_lossy().to_string(),
        pass,
        fail,
        run_blocked,
        decl_blocked,
        items,
    }
}

/// CLI entry for `audit-no-node <plugin-root> [--json]`. Returns the process exit code.
pub fn run(args: &[String]) -> i32 {
    let mut json_flag = false;
    let mut root: Option<String> = None;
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
        } else if root.is_none() {
            root = Some(arg.clone());
        } else {
            eprintln!("{USAGE}");
            return 2;
        }
    }
    let Some(root) = root else {
        eprintln!("{USAGE}");
        return 2;
    };
    let root_path = PathBuf::from(&root);
    if !root_path.is_dir() {
        eprintln!("{USAGE}");
        return 2;
    }
    let report = audit_no_node(&root_path);
    if json_flag {
        println!(
            "{}",
            serde_json::to_string_pretty(&report.to_json()).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        print!("{}", report.render_text());
    }
    if report.fail == 0 { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_node_boundaries() {
        assert!(contains_word_node_ci("node ./x.mjs"));
        assert!(contains_word_node_ci("NODE"));
        assert!(contains_word_node_ci("run node --version"));
        assert!(!contains_word_node_ci("my-node-runner.exe"));
        assert!(!contains_word_node_ci("./bin/nodejs-helper.exe"));
        assert!(!contains_word_node_ci("nodes"));
        assert!(!contains_word_node_ci("anode"));
        assert!(contains_word_node_ci("node"));
        assert!(contains_word_node_ci("node.js"));
        assert!(contains_word_node_ci("%KIMI_PLUGIN_ROOT%\\bin\\node.exe"));
    }
}
