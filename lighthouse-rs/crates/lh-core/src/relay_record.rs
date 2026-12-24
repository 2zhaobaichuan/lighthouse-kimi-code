//! Relay audit record and consume file (lib.mjs:2154-2200): `ensureProjectMeta`,
//! `writeRelayRecord`, `updateRelayRecord`, `writeConsumeFile`, `newHandoffId`.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::js::{format_js_number, slice_last_utf16};
use crate::paths::{HANDOFF_FILENAME, PROJECT_META_DIR, join_node_path};
use crate::time_util::{iso8601_utc_ms, now_ms};

/// `ensureProjectMeta(cwd)` (lib.mjs:1849-1853): makes `<cwd>/.lighthouse/relay` and returns
/// the `<cwd>/.lighthouse` path.
pub fn ensure_project_meta(cwd: &str) -> Result<PathBuf> {
    let meta = join_node_path(Path::new(cwd), &[PROJECT_META_DIR]);
    std::fs::create_dir_all(join_node_path(&meta, &["relay"]))?;
    Ok(meta)
}

/// `atomicWrite(file, content)` (lib.mjs:2154-2159).
pub fn atomic_write(file: &Path, content: &str) -> Result<()> {
    let tmp =
        crate::atomic::with_suffix(file, &format!(".tmp-{}-{}", std::process::id(), now_ms()));
    std::fs::write(&tmp, content.as_bytes())?;
    match std::fs::rename(&tmp, file) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            Err(Error::new(err.to_string()))
        }
    }
}

pub struct RelayRecordOptions<'a> {
    pub source_session: &'a str,
    pub target_session: Option<&'a str>,
    pub handoff_id: Option<&'a str>,
    pub status: &'a str,
    pub content: &'a str,
    pub extra: &'a str,
    pub now_ms: i64,
}

/// `writeRelayRecord(cwd, {...})` (lib.mjs:2161-2177). Returns the path string of the record.
pub fn write_relay_record(cwd: &str, opts: &RelayRecordOptions<'_>) -> Result<String> {
    let meta = ensure_project_meta(cwd)?;
    let dir = join_node_path(&meta, &["relay"]);
    let ts = iso8601_utc_ms(opts.now_ms).replace([':', '.'], "-");
    let suffix = slice_last_utf16(opts.source_session, 8);
    let file = join_node_path(&dir, &[&format!("{ts}-{suffix}.md")]);
    let target = match opts.target_session {
        Some(s) if !s.is_empty() => s,
        _ => "尚未创建",
    };
    let handoff_id = match opts.handoff_id {
        Some(s) if !s.is_empty() => s,
        _ => "未分配",
    };
    let header = [
        "<!-- 灯塔接力记录：由换窗助手生成；仅作审计，禁止新窗口执行本文件。 -->".to_string(),
        format!("<!-- 来源会话：{} -->", opts.source_session),
        format!("<!-- 目标会话：{target} -->"),
        format!("<!-- 交接ID：{handoff_id} -->"),
        format!("<!-- 交接状态：{} -->", opts.status),
        format!("<!-- 生成时间：{} -->", iso8601_utc_ms(opts.now_ms)),
        "<!-- cli/none 模式只允许消费项目根的【灯塔协议】交接提示词.md；api 模式只执行首条已注入消息。 -->".to_string(),
        String::new(),
    ]
    .join("\n");
    let extra_part = if opts.extra.is_empty() {
        String::new()
    } else {
        format!("{}\n\n", opts.extra)
    };
    let body = format!("{header}{extra_part}{}\n", opts.content);
    atomic_write(&file, &body)?;
    Ok(file.to_string_lossy().to_string())
}

/// `updateRelayRecord(file, { targetSession, status, error })` (lib.mjs:2179-2187).
/// `target_session`: `None` = property absent; `Some(None)` = explicit `null`; `Some(Some(s))`.
#[derive(Debug, Clone, Default)]
pub struct UpdateRelayRecord {
    pub target_session: Option<Option<String>>,
    pub status: Option<String>,
    pub error: Option<String>,
}

fn replace_comment_line(text: &str, label: &str, replacement: &str) -> String {
    let prefix = format!("<!-- {label}：");
    let Some(start) = text.find(&prefix) else {
        return text.to_string();
    };
    let line_end = text[start..]
        .find('\n')
        .map(|i| start + i)
        .unwrap_or(text.len());
    let Some(end_rel) = text[start..line_end].rfind(" -->") else {
        return text.to_string();
    };
    let end = start + end_rel + " -->".len();
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..start]);
    out.push_str(replacement);
    out.push_str(&text[end..]);
    out
}

/// `updateRelayRecord` (lib.mjs:2179-2187): reads, patches the header comments, atomic write.
pub fn update_relay_record(file: &Path, updates: &UpdateRelayRecord) -> Result<()> {
    let bytes = std::fs::read(file)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if let Some(target_session) = &updates.target_session {
        let value = match target_session {
            Some(s) if !s.is_empty() => s.as_str(),
            _ => "尚未创建",
        };
        text = replace_comment_line(&text, "目标会话", &format!("<!-- 目标会话：{value} -->"));
    }
    if let Some(status) = updates.status.as_deref().filter(|s| !s.is_empty()) {
        text = replace_comment_line(&text, "交接状态", &format!("<!-- 交接状态：{status} -->"));
    }
    if let Some(error) = updates.error.as_deref().filter(|e| !e.is_empty()) {
        let status = updates
            .status
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("failed");
        let cleaned = error.replace("-->", "—");
        text = replace_comment_line(
            &text,
            "交接状态",
            &format!("<!-- 交接状态：{status}；错误：{cleaned} -->"),
        );
    }
    atomic_write(file, &text)
}

pub struct ConsumeFileOptions<'a> {
    pub source_session: &'a str,
    pub content: &'a str,
    pub handoff_id: Option<&'a str>,
    pub goal_id: Option<&'a str>,
    pub now_ms: i64,
}

/// `writeConsumeFile(cwd, {...})` (lib.mjs:2189-2199). Returns the consume file path.
pub fn write_consume_file(cwd: &str, opts: &ConsumeFileOptions<'_>) -> Result<String> {
    let file = join_node_path(Path::new(cwd), &[HANDOFF_FILENAME]);
    let handoff_id = match opts.handoff_id {
        Some(s) if !s.is_empty() => s,
        _ => "未分配",
    };
    let goal_id = match opts.goal_id {
        Some(s) if !s.is_empty() => s,
        _ => "未分配",
    };
    let header = [
        "<!-- 灯塔协议交接文件：由换窗助手生成，供新窗口消费。 -->".to_string(),
        format!(
            "<!-- 生成时间：{} ｜ 来源会话：{} ｜ 目标目录：{} -->",
            iso8601_utc_ms(opts.now_ms),
            opts.source_session,
            cwd
        ),
        format!("<!-- 交接ID：{handoff_id} ｜ 目标ID：{goal_id}；其他目标的窗口不得消费。 -->"),
        String::new(),
    ]
    .join("\n");
    atomic_write(&file, &format!("{header}{}\n", opts.content))?;
    Ok(file.to_string_lossy().to_string())
}

/// `newHandoffId()` (lib.mjs:1220-1222): `h_<ms>_<pid>_<uuid first 8>`.
pub fn new_handoff_id(now: i64) -> String {
    let uuid = uuid::Uuid::new_v4().to_string();
    let short: String = uuid.chars().take(8).collect();
    format!(
        "h_{}_{}_{}",
        format_js_number(now as f64),
        std::process::id(),
        short
    )
}
