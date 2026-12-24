//! Relay context and relay package (lib.mjs:88-129, 1976-2152).
//!
//! `extract_section`, `pick_labeled_enum`, `normalize_relay_list`, `normalize_enum`,
//! `read_relay_context`, `build_relay_package`. `work_line` follows D13: it is read through
//! `workline::extract_work_line` (09 §3.3), not `pick_labeled_enum`.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::js::{is_js_space, js_string, js_trim, js_truthy};
use crate::paths::{ARCHIVE_FILENAME, default_goal_archive, find_project_root, join_node_path};
use crate::state::Goal;
use crate::time_util::iso8601_utc_ms;
use crate::workline::{WorkLine, extract_work_line, is_placeholder};

/// `WORK_LINES` (lib.mjs:88-95) in declaration order.
pub const WORK_LINES: [(&str, &str); 6] = [
    ("production", "项目生产（写正文/炼句/设计/建库）"),
    ("toolchain", "工具链改进（技能本体/插件本体/脚本）"),
    ("maintenance", "档案维护/整理/迁移"),
    ("research", "调研/审计（只读）"),
    ("mixed", "同一窗口内两类以上都做了"),
    ("unknown", "未声明（按 await_user 保守处理）"),
];

/// `HANDOFF_INTENTS` (lib.mjs:96-102) in declaration order.
pub const HANDOFF_INTENTS: [(&str, &str); 5] = [
    ("continue", "继续上一窗口的生产动作"),
    ("await_user", "等用户指令：只汇报，不得自行开工"),
    ("await_decision", "等用户拍板具体事项"),
    ("closed", "本轮结束，无后续动作"),
    ("unknown", "未声明（按 await_user 保守处理）"),
];

fn table_label<'a>(table: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    table
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
}

/// Result of `normalizeEnum` (lib.mjs:103-107).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedEnum {
    pub value: String,
    pub known: bool,
}

/// `normalizeEnum(value, table)` (lib.mjs:103-107). `table` includes its `unknown` key, so the
/// literal `"unknown"` is reported as known.
pub fn normalize_enum(value: &str, table: &[(&str, &str)]) -> NormalizedEnum {
    let v = js_trim(value).to_lowercase();
    if !v.is_empty() && table.iter().any(|(k, _)| *k == v) {
        return NormalizedEnum {
            value: v,
            known: true,
        };
    }
    NormalizedEnum {
        value: if v.is_empty() {
            "unknown".to_string()
        } else {
            v
        },
        known: false,
    }
}

/// `split(/\r?\n/)`: split on `\n`, stripping a `\r` only when it directly preceded that `\n`.
pub(crate) fn split_js_lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        match rest.find('\n') {
            Some(i) => {
                let seg = &rest[..i];
                out.push(seg.strip_suffix('\r').unwrap_or(seg));
                rest = &rest[i + 1..];
            }
            None => {
                out.push(rest);
                break;
            }
        }
    }
    out
}

/// `^(#{1,6})\s+(.*)$`: returns `(level, title)` with leading JS whitespace stripped from title.
pub(crate) fn heading_line(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &line[hashes..];
    let trimmed = rest.trim_start_matches(is_js_space);
    if trimmed.len() == rest.len() {
        return None;
    }
    if trimmed.contains(['\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    Some((hashes, trimmed))
}

/// `^(#{1,6})\s+`: returns the heading level when the line starts a Markdown heading.
pub(crate) fn heading_start(line: &str) -> Option<usize> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    match line[hashes..].chars().next() {
        Some(c) if is_js_space(c) => Some(hashes),
        _ => None,
    }
}

pub const CAPABILITIES_KEYWORDS: [&str; 6] = [
    "所需能力",
    "能力清单",
    "插件 / Skill",
    "插件/Skill",
    "插件、Skill",
    "MCP 清单",
];
pub const USER_DIRECTIVES_KEYWORDS: [&str; 5] = [
    "用户长期指令",
    "长期指令",
    "阶段目标",
    "暂停条件",
    "交付节奏",
];
pub const NEXT_STEPS_KEYWORDS: [&str; 2] = ["下一步", "进度快照"];
pub const PENDING_DECISIONS_KEYWORDS: [&str; 2] = ["等待用户拍板", "待拍板"];

pub const ARCHIVE_SECTION_KEYS: [&str; 4] = [
    "capabilities",
    "user_directives",
    "next_steps",
    "pending_decisions",
];

pub const ARCHIVE_SECTION_KEYWORDS: [&[&str]; 4] = [
    &CAPABILITIES_KEYWORDS,
    &USER_DIRECTIVES_KEYWORDS,
    &NEXT_STEPS_KEYWORDS,
    &PENDING_DECISIONS_KEYWORDS,
];

pub const MAX_ARCHIVE_READ_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSpan {
    pub heading_line: usize,
    pub body_start_line: usize,
    pub body_end_line: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveSectionSpan {
    pub key: &'static str,
    pub title_keywords: Vec<String>,
    pub span: Option<SectionSpan>,
}

pub fn extract_section_span(md: &str, keywords: &[&str]) -> Option<SectionSpan> {
    if md.is_empty() {
        return None;
    }
    let lines = split_js_lines(md);
    let mut start: Option<(usize, usize)> = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some((level, title)) = heading_line(line)
            && keywords.iter().any(|k| title.contains(k))
        {
            start = Some((i, level));
            break;
        }
    }
    let (start, level) = start?;
    let heading_line_no = start + 1;
    let mut end = lines.len();
    for (j, line) in lines.iter().enumerate().skip(start + 1) {
        if let Some(h) = heading_start(line)
            && h <= level
        {
            end = j;
            break;
        }
    }
    let body = &lines[(start + 1)..end];
    let mut first = 0usize;
    while first < body.len() && body[first].chars().all(is_js_space) {
        first += 1;
    }
    if first == body.len() {
        return Some(SectionSpan {
            heading_line: heading_line_no,
            body_start_line: heading_line_no,
            body_end_line: heading_line_no,
            text: String::new(),
        });
    }
    let mut last_excl = body.len();
    while last_excl > first && body[last_excl - 1].chars().all(is_js_space) {
        last_excl -= 1;
    }
    let body_start_line = (start + 1) + first + 1;
    let body_end_line = (start + 1) + last_excl;
    let text = js_trim(&body[first..last_excl].join("\n")).to_string();
    Some(SectionSpan {
        heading_line: heading_line_no,
        body_start_line,
        body_end_line,
        text,
    })
}

/// `extractSection(md, keywords)` (lib.mjs:1976-1993).
pub fn extract_section(md: &str, keywords: &[&str]) -> String {
    extract_section_span(md, keywords)
        .map(|s| s.text)
        .unwrap_or_default()
}

pub fn four_section_spans(md: &str) -> Vec<ArchiveSectionSpan> {
    ARCHIVE_SECTION_KEYS
        .iter()
        .zip(ARCHIVE_SECTION_KEYWORDS.iter())
        .map(|(key, keywords)| ArchiveSectionSpan {
            key,
            title_keywords: keywords.iter().map(|s| (*s).to_string()).collect(),
            span: extract_section_span(md, keywords),
        })
        .collect()
}

pub fn read_archive_four_sections(path: &Path) -> std::io::Result<Vec<ArchiveSectionSpan>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path)?;
    let mut limited = file.take(MAX_ARCHIVE_READ_BYTES + 1);
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_ARCHIVE_READ_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "archive exceeds bounded read byte limit",
        ));
    }
    let md = String::from_utf8_lossy(&buf);
    Ok(four_section_spans(&md))
}

fn find_first_colon(line: &str) -> Option<usize> {
    let mut best: Option<usize> = line.find(':');
    if let Some(full) = line.find('：')
        && best.is_none_or(|b| full < b)
    {
        best = Some(full);
    }
    best
}

fn backtick_enum_candidates(value: &str, names: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let bytes = value.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j] == b'`' {
                let captured = value[i + 1..j].to_ascii_lowercase();
                if names.contains(&captured.as_str()) && !out.contains(&captured) {
                    out.push(captured);
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether `word` occurs in `haystack` bounded by ASCII word characters, case-insensitively.
fn contains_word_ci(haystack: &str, word: &str) -> bool {
    let h = haystack.as_bytes();
    let w = word.as_bytes();
    if w.is_empty() || w.len() > h.len() {
        return false;
    }
    for i in 0..=(h.len() - w.len()) {
        if h[i..i + w.len()].eq_ignore_ascii_case(w) {
            let before_ok = i == 0 || !is_word_byte(h[i - 1]);
            let after_ok = i + w.len() == h.len() || !is_word_byte(h[i + w.len()]);
            if before_ok && after_ok {
                return true;
            }
        }
    }
    false
}

/// `pickLabeledEnum(text, labels, names)` (lib.mjs:109-129). `None` stands for `""`.
pub fn pick_labeled_enum(text: &str, labels: &[&str], names: &[&str]) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    for ln in split_js_lines(text) {
        if ["待填", "待确认", "未确认", "⚠"]
            .iter()
            .any(|marker| ln.contains(marker))
        {
            continue;
        }
        let Some(colon) = find_first_colon(ln) else {
            continue;
        };
        let raw_key = &ln[..colon];
        let after_ws = raw_key.trim_start_matches(is_js_space);
        let stripped = match after_ws
            .strip_prefix('-')
            .or_else(|| after_ws.strip_prefix('*'))
        {
            Some(rest) => rest.trim_start_matches(is_js_space),
            None => raw_key,
        };
        let no_bold: String = stripped.replace("**", "");
        let key = js_trim(&no_bold);
        if !labels.iter().any(|label| key.contains(label)) {
            continue;
        }
        let colon_len = ln[colon..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        let value = &ln[colon + colon_len..];
        let bt = backtick_enum_candidates(value, names);
        if bt.len() == 1 {
            return Some(bt[0].clone());
        }
        if bt.len() > 1 {
            continue;
        }
        let mut found: Vec<&str> = Vec::new();
        for name in names {
            if contains_word_ci(value, name) && !found.contains(name) {
                found.push(name);
            }
        }
        if found.len() == 1 {
            return Some(found[0].to_string());
        }
    }
    None
}

/// `normalizeRelayList(value)` (lib.mjs:2042-2052).
pub fn normalize_relay_list(value: Option<&Value>) -> String {
    let Some(v) = value else {
        return String::new();
    };
    if !js_truthy(v) {
        return String::new();
    }
    if let Value::Array(items) = v {
        let mut lines: Vec<String> = Vec::new();
        for item in items {
            let text = match item {
                Value::Null => String::new(),
                other => js_string(other),
            };
            let trimmed = js_trim(&text);
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with('-') || trimmed.starts_with('*') {
                lines.push(trimmed.to_string());
            } else {
                lines.push(format!("- {trimmed}"));
            }
        }
        return lines.join("\n");
    }
    js_trim(&js_string(v)).to_string()
}

/// Result of `readRelayContext` (lib.mjs:2008-2040). `work_line` follows D13.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayContext {
    pub archive_path: String,
    pub archive_exists: bool,
    pub capabilities: String,
    pub user_directives: String,
    pub next_steps: String,
    pub pending_decisions: String,
    pub work_line: Option<WorkLine>,
    pub handoff_intent: Option<String>,
    pub capabilities_missing: bool,
    pub user_directives_missing: bool,
}

/// Serialization view of `get_relay_context.sections` (mcp-server.mjs:556-563; P2-L03R-03):
/// `work_line` is `""` when `None` (D13) and the lowercase enum string otherwise;
/// `handoff_intent` is `""` when `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelaySections {
    pub capabilities: String,
    pub user_directives: String,
    pub next_steps: String,
    pub pending_decisions: String,
    pub work_line: String,
    pub handoff_intent: String,
}

impl RelayContext {
    pub fn to_sections(&self) -> RelaySections {
        RelaySections {
            capabilities: self.capabilities.clone(),
            user_directives: self.user_directives.clone(),
            next_steps: self.next_steps.clone(),
            pending_decisions: self.pending_decisions.clone(),
            work_line: self
                .work_line
                .map(|work_line| work_line.as_str().to_string())
                .unwrap_or_default(),
            handoff_intent: self.handoff_intent.clone().unwrap_or_default(),
        }
    }
}

/// `readRelayContext(cwd, archivePath)` (lib.mjs:2008-2040) with D13 `work_line`.
pub fn read_relay_context(cwd: &str, archive_path: Option<&str>) -> RelayContext {
    let p = match archive_path.filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => {
            let base = match find_project_root(cwd) {
                Some(root) => root.to_string_lossy().to_string(),
                None => cwd.to_string(),
            };
            join_node_path(Path::new(&base), &[ARCHIVE_FILENAME])
                .to_string_lossy()
                .to_string()
        }
    };
    let text: Option<String> = match std::fs::read(&p) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Err(_) => None,
    };
    let md = text.as_deref().unwrap_or("");
    let capabilities = extract_section(md, &CAPABILITIES_KEYWORDS);
    let user_directives = extract_section(md, &USER_DIRECTIVES_KEYWORDS);
    let next_steps = extract_section(md, &NEXT_STEPS_KEYWORDS);
    let pending_decisions = extract_section(md, &PENDING_DECISIONS_KEYWORDS);
    let work_line_section = extract_section(md, &["当前工作线", "本轮工作线", "工作线"]);
    let handoff_intent_section = extract_section(md, &["接管意图", "复工意图"]);
    let work_line = extract_work_line(md);
    let handoff_intent_source = if handoff_intent_section.is_empty() {
        work_line_section.as_str()
    } else {
        handoff_intent_section.as_str()
    };
    let handoff_intent = pick_labeled_enum(
        handoff_intent_source,
        &["接管意图", "复工意图"],
        &["continue", "await_user", "await_decision", "closed"],
    );
    let capabilities_missing = is_placeholder(&capabilities);
    let user_directives_missing = is_placeholder(&user_directives);
    RelayContext {
        archive_path: p,
        archive_exists: !md.is_empty(),
        capabilities,
        user_directives,
        next_steps,
        pending_decisions,
        work_line,
        handoff_intent,
        capabilities_missing,
        user_directives_missing,
    }
}

/// Input for [`build_relay_package`]. The Node `config` parameter is unused in 2.8.0 and not
/// carried here; `now_ms` is injected for the `生成时间` line.
#[derive(Debug, Clone, Copy, Default)]
pub struct RelayPackageInput<'a> {
    pub cwd: &'a str,
    pub handoff_prompt: &'a str,
    pub session_id: &'a str,
    pub capabilities: Option<&'a Value>,
    pub user_directives: Option<&'a Value>,
    pub archive: Option<&'a RelayContext>,
    pub work_line: Option<&'a str>,
    pub handoff_intent: Option<&'a str>,
    pub changed_scope: Option<&'a str>,
    pub next_action: Option<&'a str>,
    pub do_not: Option<&'a Value>,
    pub goal: Option<&'a Goal>,
    pub handoff_id: Option<&'a str>,
    pub now_ms: i64,
}

/// Result of `buildRelayPackage` (lib.mjs:2054-2152).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPackage {
    pub block: String,
    pub capabilities: String,
    pub user_directives: String,
    pub work_line: String,
    pub work_line_known: bool,
    pub handoff_intent: String,
    pub handoff_intent_known: bool,
    pub work_line_missing: bool,
    pub must_await_user: bool,
    pub warnings: Vec<String>,
    pub missing: bool,
}

/// Context for L14 continuation-aware relay rendering (09 §6.7.5).
#[derive(Debug, Clone, Copy)]
pub struct ContinuationSwitchCtx<'a> {
    pub cont_enabled: bool,
    pub goal_cont: Option<&'a Value>,
    pub goal_exists: bool,
    pub goal_key: &'a str,
    pub goal_status: Option<&'a str>,
    pub um_flag: bool,
    pub um_quote: Option<&'a str>,
}

/// `buildRelayPackage({...})` (lib.mjs:2054-2152). The block text is verbatim.
pub fn build_relay_package(input: &RelayPackageInput<'_>) -> RelayPackage {
    build_relay_package_impl(input, None).0
}

/// Builds the relay package with L14 continuation rendering applied directly to the
/// structural lines of the「复工判定」block and confirmation item 0 (never string surgery
/// on a finished block, never assertions on interpolated user/archive text).
pub fn build_relay_package_with_continuation(
    input: &RelayPackageInput<'_>,
    ctx: ContinuationSwitchCtx<'_>,
) -> (RelayPackage, Value) {
    build_relay_package_impl(input, Some(ctx))
}

fn resume_template_lines(goal_key: &str, resume: &Value) -> (Vec<String>, String) {
    let proceed = resume
        .get("proceed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let basis = resume
        .get("basis")
        .and_then(Value::as_str)
        .unwrap_or("default_ask");
    let directive_id = resume
        .get("directive_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let source_quote = resume
        .get("source_quote")
        .and_then(Value::as_str)
        .unwrap_or("");
    let user_quote = resume
        .get("user_quote")
        .and_then(Value::as_str)
        .unwrap_or("");
    let compact_json = serde_json::to_string(resume).unwrap_or_else(|_| "{}".to_string());

    let block_lines = if proceed {
        let basis_line = match basis {
            "directive" => format!(
                "- 续行依据（basis=directive）：proceed=true、basis=directive、directive_id={directive_id}、source_quote={source_quote}；持续指令继承自 state.goals[{goal_key}].continuation，不依赖上一窗口手抄 user_directives。"
            ),
            "user_message" => format!(
                "- 续行依据（basis=user_message）：proceed=true、basis=user_message、user_quote={user_quote}；本轮用户消息明确授权继续，优先于持续指令与 handoff_intent。"
            ),
            _ => "- 续行依据（basis=handoff_intent_production_continue）：proceed=true、basis=handoff_intent_production_continue（2.8.0 原有放行路径：工作线＝production 且 接管意图＝continue）。"
                .to_string(),
        };
        vec![
            "复工判定（硬规则，与下文冲突时以本节为准）：".to_string(),
            format!("- resume_decision：{compact_json}"),
            format!(
                "- 本包判定＝**按「五、上一窗口交接」的下一步直接开工，不询问用户**（proceed=true、basis={basis}）。"
            ),
            basis_line,
            "- 允许域与硬边界：work_line 只作动作允许域（toolchain 仍不许写小说正文，maintenance 只整理档案）；遇「四、等待用户拍板的事项」中的待拍板事项只停该事项请用户裁决、不得替用户裁决，其余可继续项继续；遇权限／审批闸、硬禁止表、不可逆／高风险确认照常停下询问；单阶段 GO 不外推。".to_string(),
            "- 本轮用户消息优先：本轮用户消息若撤销或覆盖持续指令（如「先问我」「停」），以本轮用户消息为准（模型应调 record_continuation_directive(action=revoke) 留痕），优先级为「本轮用户消息 > 持续指令 > handoff_intent > 保守默认」。".to_string(),
        ]
    } else {
        vec![
            "复工判定（硬规则，与下文冲突时以本节为准）：".to_string(),
            format!("- resume_decision：{compact_json}"),
            "- 本包判定＝**先验签、汇报并询问用户确认**（proceed=false、basis=default_ask）。".to_string(),
            "- 当前无生效持续指令或本轮用户继续授权，且不满足「工作线＝production 且 接管意图＝continue」：新窗口先完成①验签 ②汇报上一窗口改了什么 ③向用户询问是否按「五、上一窗口交接」的下一步继续，得到用户明确同意后再执行。".to_string(),
            "- work_line 只作允许域（例如 toolchain 不写小说正文），不单独反推停问；接管意图与档案「三、档案中的下一步」冲突时，以接管意图为准（档案是长期事实源，不是本次指令）。".to_string(),
            "- 若用户在本轮消息已明确授权继续，模型可在入参 user_message_authorizes_continue=true 并附非空 user_continue_quote 重新发起交班，或按本轮用户消息优先级直接执行。".to_string(),
        ]
    };

    let item0 = if proceed {
        format!(
            "0. **复工判定（先做这一条）**：本包 resume_decision 为 proceed=true（basis={basis}）——完成验签与本条接力包逐项确认后，直接按「五、上一窗口交接」的下一步开工，不询问「还有没有其他需求」；但「四、等待用户拍板的事项」只停对应拍板事项、不替用户裁决，权限／审批／硬禁止表／不可逆确认照常遵守。"
        )
    } else {
        "0. **复工判定（先做这一条）**：本包 resume_decision 为 proceed=false（basis=default_ask）——先完成①验签 ②汇报上一窗口改动 ③向用户询问确认下一步；得到用户明确同意或本轮用户消息已明确授权继续后再按「五、上一窗口交接」执行。"
            .to_string()
    };
    (block_lines, item0)
}

fn build_relay_package_impl(
    input: &RelayPackageInput<'_>,
    cont_ctx: Option<ContinuationSwitchCtx<'_>>,
) -> (RelayPackage, Value) {
    let caps_param = normalize_relay_list(input.capabilities);
    let caps = if !caps_param.is_empty() {
        caps_param
    } else {
        match input.archive {
            Some(archive) if !archive.capabilities_missing => archive.capabilities.clone(),
            _ => String::new(),
        }
    };
    let dirs_param = normalize_relay_list(input.user_directives);
    let dirs = if !dirs_param.is_empty() {
        dirs_param
    } else {
        match input.archive {
            Some(archive) if !archive.user_directives_missing => archive.user_directives.clone(),
            _ => String::new(),
        }
    };
    let next_steps = input
        .archive
        .map(|archive| archive.next_steps.clone())
        .unwrap_or_default();
    let pending = input
        .archive
        .map(|archive| archive.pending_decisions.clone())
        .unwrap_or_default();

    let wl_param = input.work_line.map(js_trim).unwrap_or("");
    let wl_raw = if !wl_param.is_empty() {
        wl_param.to_string()
    } else {
        input
            .archive
            .and_then(|archive| archive.work_line)
            .map(|wl| js_trim(wl.as_str()).to_string())
            .unwrap_or_default()
    };
    let hi_param = input.handoff_intent.map(js_trim).unwrap_or("");
    let hi_raw = if !hi_param.is_empty() {
        hi_param.to_string()
    } else {
        input
            .archive
            .and_then(|archive| archive.handoff_intent.as_deref())
            .filter(|s| !s.is_empty())
            .map(|s| js_trim(s).to_string())
            .unwrap_or_default()
    };
    let wl = normalize_enum(&wl_raw, &WORK_LINES);
    let hi = normalize_enum(&hi_raw, &HANDOFF_INTENTS);
    let intent_known = hi.known;
    let mut must_await_user = wl.value != "production" || hi.value != "continue";
    let mut cont_render: Option<(Vec<String>, String)> = None;
    let mut resume_out = Value::Null;
    if let Some(ctx) = cont_ctx {
        let eval = crate::continuation::evaluate_continuation(
            ctx.goal_cont,
            ctx.goal_exists,
            ctx.goal_key,
            ctx.goal_status,
            Some(&wl.value),
        );
        let resume = crate::continuation::resume_decision(
            ctx.cont_enabled,
            &eval,
            &wl.value,
            &hi.value,
            ctx.um_flag,
            ctx.um_quote,
        );
        if ctx.cont_enabled {
            let (block_lines, item0) = resume_template_lines(ctx.goal_key, &resume);
            must_await_user = !resume
                .get("proceed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            cont_render = Some((block_lines, item0));
        }
        resume_out = resume;
    }
    let do_not_text = normalize_relay_list(input.do_not);

    let mut warnings: Vec<String> = Vec::new();
    if caps.is_empty() {
        warnings.push("缺少「本项目所需能力（插件 / Skill / MCP）」".to_string());
    }
    if dirs.is_empty() {
        warnings.push("缺少「用户长期指令与阶段目标（含暂停/交付条件）」".to_string());
    }
    if !wl.known {
        warnings.push(
            "未声明「工作线」（work_line：production/toolchain/maintenance/research/mixed），新窗口将按 await_user 保守处理"
                .to_string(),
        );
    }
    if !intent_known {
        warnings.push(
            "未声明「接管意图」（handoff_intent：continue/await_user/await_decision/closed），新窗口将按 await_user 保守处理"
                .to_string(),
        );
    }
    let missing = caps.is_empty() || dirs.is_empty();
    let work_line_missing = !wl.known || !intent_known;

    let work_line_line = if wl.known {
        format!(
            "工作线：{}（{}）",
            wl.value,
            table_label(&WORK_LINES, &wl.value).unwrap_or("")
        )
    } else {
        format!(
            "工作线：⚠ {}（{}）",
            wl.value,
            table_label(&WORK_LINES, "unknown").unwrap_or("")
        )
    };
    let intent_line = if intent_known {
        format!(
            "接管意图：{}（{}）",
            hi.value,
            table_label(&HANDOFF_INTENTS, &hi.value).unwrap_or("")
        )
    } else {
        format!(
            "接管意图：⚠ {}（{}）",
            hi.value,
            table_label(&HANDOFF_INTENTS, "unknown").unwrap_or("")
        )
    };

    let mut lines: Vec<String> = Vec::new();
    lines.push("【灯塔接力包 · 自动附加 · 新窗口必须逐项确认】".to_string());
    lines.push(format!("项目目录：{}", input.cwd));
    lines.push(format!("来源会话：{}", input.session_id));
    if let Some(handoff_id) = input.handoff_id.filter(|s| !s.is_empty()) {
        lines.push(format!("交接ID：{handoff_id}"));
    }
    if let Some(goal) = input.goal {
        let raw_id = goal.get("id").map(js_string);
        let goal_id_display = raw_id.clone().unwrap_or_else(|| "undefined".to_string());
        let title = match goal.get("title").filter(|v| js_truthy(v)) {
            Some(v) => js_string(v),
            None => "⚠ 未命名（以来源会话标题为准）".to_string(),
        };
        let objective = match goal.get("objective").filter(|v| js_truthy(v)) {
            Some(v) => js_string(v),
            None => "⚠ 未单独声明；以用户最新指令与交接词为准".to_string(),
        };
        let archive = match goal.get("archive_path").filter(|v| js_truthy(v)) {
            Some(v) => js_string(v),
            None => match raw_id.as_deref() {
                Some(id) => default_goal_archive(input.cwd, id)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default(),
                None => String::new(),
            },
        };
        lines.push(format!("目标ID：{goal_id_display}"));
        lines.push(format!("目标名称：{title}"));
        lines.push(format!("目标说明：{objective}"));
        lines.push(format!("目标档案：{archive}"));
        lines.push(
            "目标规则：同一目标的后续窗口必须沿用目标ID；同项目其他目标不得读取/改写本目标档案，除非用户明确授权。"
                .to_string(),
        );
    }
    lines.push(format!("生成时间：{}", iso8601_utc_ms(input.now_ms)));
    lines.push(String::new());
    lines.push("〇、本轮工作线与接管意图（最高优先，先读这一节再做任何事）".to_string());
    lines.push(work_line_line);
    lines.push(intent_line);
    match input.changed_scope.filter(|s| !s.is_empty()) {
        Some(scope) => lines.push(format!("上一窗口改动的对象：{}", js_trim(scope))),
        None => {
            lines.push("上一窗口改动的对象：⚠ 未声明（先看「五、上一窗口交接」再判断）".to_string())
        }
    }
    if let Some(next_action) = input.next_action.filter(|s| !s.is_empty()) {
        lines.push(format!("新窗口第一动作：{}", js_trim(next_action)));
    }
    if !do_not_text.is_empty() {
        lines.push("禁止事项：".to_string());
        lines.push(do_not_text);
    }
    lines.push(String::new());
    if let Some((block_lines, _)) = &cont_render {
        lines.extend(block_lines.iter().cloned());
    } else {
        lines.push("复工判定（硬规则，与下文冲突时以本节为准）：".to_string());
        lines.push(format!(
            "- {}。",
            if must_await_user {
                "本包判定＝**不得自行开工项目生产**"
            } else {
                "本包判定＝可按交接词的「下一步」继续项目生产"
            }
        ));
        lines.push(
            "- 工作线不是 production，或接管意图是 await_user / await_decision / closed → 新窗口只允许：①验签 ②汇报上一窗口改了什么 ③问用户「还有没有其他需求」；**禁止**写正文、炼句、建库、派写手、按「档案下一步」顺推。"
                .to_string(),
        );
        lines.push(
            "- 只有「工作线＝production 且 接管意图＝continue」才允许按下一节「五、上一窗口交接」的下一步开工。"
                .to_string(),
        );
        lines.push(
            "- 接管意图与档案「三、档案中的下一步」冲突时，以接管意图为准（档案是长期事实源，不是本次指令）。"
                .to_string(),
        );
        lines.push("- 缺工作线/接管意图 = 按 await_user 处理（只汇报、不开工）。".to_string());
    }
    lines.push(String::new());
    lines.push("一、本项目所需能力（插件 / Skill / MCP；灯塔插件本身强制加载，不列）".to_string());
    lines.push(if caps.is_empty() {
        "⚠ 未记录：请先向用户确认本项目需要哪些插件 / Skill / MCP，并补录到【灯塔协议】接手必读.md 的「本项目所需能力」一节。"
            .to_string()
    } else {
        caps.clone()
    });
    lines.push(String::new());
    lines
        .push("二、用户长期指令与阶段目标（含完成到什么程度暂停、交付节奏、禁止事项）".to_string());
    lines.push(if dirs.is_empty() {
        "⚠ 未记录：请先向用户确认阶段性目标、完成标准、暂停/交付条件、禁止事项，并补录到【灯塔协议】接手必读.md 的「用户长期指令与阶段目标」一节。"
            .to_string()
    } else {
        dirs.clone()
    });
    lines.push(String::new());
    if !next_steps.is_empty() {
        lines.push("三、档案中的下一步（供核对；与「〇」冲突时以「〇」为准）".to_string());
        lines.push(next_steps.clone());
        lines.push(String::new());
    }
    if !pending.is_empty() {
        lines.push("四、等待用户拍板的事项".to_string());
        lines.push(pending.clone());
        lines.push(String::new());
    }
    lines.push("五、上一窗口交接（模型撰写）".to_string());
    lines.push(input.handoff_prompt.to_string());
    lines.push(String::new());
    lines.push("【新窗口开工前必须在回复里逐项确认】".to_string());
    if let Some((_, item0)) = &cont_render {
        lines.push(item0.clone());
    } else {
        lines.push(
            "0. **复工判定（先做这一条）**：读「〇、本轮工作线与接管意图」。若工作线不是 production，或接管意图是 await_user / await_decision / closed —— 只允许 ①验签 ②汇报上一窗口改了什么 ③问用户「还有没有其他需求」，**禁止执行项目生产**。缺这两项＝按 await_user 处理。"
                .to_string(),
        );
    }
    lines.push(
        "1. 所需能力核对：逐项列出上述插件 / Skill / MCP，并确认已加载/可用；缺一项立即报告用户，不得默认。"
            .to_string(),
    );
    lines.push(
        "2. 用户长期指令复述：逐项复述阶段目标、完成到什么程度暂停、交付节奏、禁止事项；缺一项立即问用户，不得开工。"
            .to_string(),
    );
    lines.push("3. 若以上各节标有「⚠ 未记录」，先向用户确认并补录档案，再继续。".to_string());

    (
        RelayPackage {
            block: lines.join("\n"),
            capabilities: caps,
            user_directives: dirs,
            work_line: wl.value,
            work_line_known: wl.known,
            handoff_intent: hi.value,
            handoff_intent_known: intent_known,
            work_line_missing,
            must_await_user,
            warnings,
            missing,
        },
        resume_out,
    )
}
