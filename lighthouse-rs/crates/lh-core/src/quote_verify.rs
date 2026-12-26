//! Mechanical, read-only user-quote verification against real user messages (`turn.prompt` and
//! real-user `turn.steer` plus `skill_activation` user-slash text) in session main wires
//! (fail-closed on unreadable/missing wires or non-match; zero NL classification).
//!
//! 信任边界（C-2 / RV-27 正式关闭）：本模块只读宿主维护的 `main/wire.jsonl` 做机械字符串匹配，不做 NL 分类；防的是模型在工具入参中编造 `quote`、拼接未被说过的片段（含用 <6 字短段夹带未说过的指令）或引用 hook/steer/接力包/通知文本洗白授权。与 2.8.0 `assert_main_caller` 及本地 `config.json`/`state.json` 一样，本机制信任宿主会话日志文件与宿主配置文件本身未被拥有直接文件写权限的模型主动篡改；对后者文件级篡改不声称防护。

use std::path::Path;

use serde_json::Value;

use crate::paths::Paths;
use crate::state::{Session, State};
use crate::subagents::{list_agent_wires, read_tail};

pub const EXCLUDED_USER_TEXT_PREFIXES: [&str; 21] = [
    "<hook_result",
    "【灯塔自动提醒",
    "【灯塔接力包",
    "【灯塔协议】",
    "【必须换窗",
    "【灯塔手动接力",
    "<notification",
    "<task-notification",
    "User activated the skill",
    "<skill-loaded",
    "<kimi-skill-loaded",
    "【灯塔写集治理提醒",
    "【灯塔老板需求账本",
    "【灯塔风险状态",
    "【灯塔子代理等待保护",
    "【灯塔子代理等待提醒",
    "【灯塔自动生效】",
    "【灯塔目标注册异常】",
    "【灯塔换窗助手】",
    "【上下文测量",
    "【灯塔】本窗口",
];

const LIGHTHOUSE_GUARD_METADATA_KEY: &str = "lighthouse_guard";

const CURRENT_WIRE_MAX_BYTES: u64 = 32 * 1024 * 1024;
const SIBLING_WIRE_MAX_BYTES: u64 = 16 * 1024 * 1024;
const SIBLING_TOTAL_BUDGET_BYTES: u64 = 64 * 1024 * 1024;
const SIBLING_MAX_SESSIONS: usize = 12;

/// Collapses runs of Unicode whitespace into single ASCII spaces and trims ends.
pub fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<&str>>().join(" ")
}

fn has_lighthouse_guard_tag(v: &Value) -> bool {
    v.get(LIGHTHOUSE_GUARD_METADATA_KEY)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

/// Returns `true` when `origin.clientMetadata` (array or single object) carries a non-blank string
/// `lighthouse_guard` tag written by this plugin's `/steer` producers. Used by both `quote_verify`
/// extractors and `boss_reqs` (which clones events and strips `clientMetadata` for input-channel text).
pub fn origin_is_lighthouse_guard(ev: &Value) -> bool {
    let Some(origin) = ev.get("origin") else {
        return false;
    };
    match origin.get("clientMetadata") {
        Some(Value::Array(items)) => items.iter().any(has_lighthouse_guard_tag),
        Some(obj @ Value::Object(_)) => has_lighthouse_guard_tag(obj),
        _ => false,
    }
}

fn clean_real_user_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || EXCLUDED_USER_TEXT_PREFIXES
            .iter()
            .any(|prefix| trimmed.starts_with(prefix))
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn is_non_user_block_prefix(t: &str) -> bool {
    let s = t.trim_start();
    EXCLUDED_USER_TEXT_PREFIXES.iter().any(|p| s.starts_with(p))
}

fn html_unescape_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let limit = tail.len().min(13);
        let found = tail.as_bytes()[..limit]
            .iter()
            .position(|&b| b == b';')
            .and_then(|semi| {
                let ent = &tail[1..semi];
                let ch = match ent {
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "amp" => Some('&'),
                    _ => {
                        if let Some(h) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                            u32::from_str_radix(h, 16).ok().and_then(char::from_u32)
                        } else if let Some(d) = ent.strip_prefix('#') {
                            d.parse::<u32>().ok().and_then(char::from_u32)
                        } else {
                            None
                        }
                    }
                };
                ch.map(|c| (c, semi))
            });
        if let Some((ch, semi)) = found {
            out.push(ch);
            rest = &tail[semi + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn find_skill_open_tag_after(text: &str) -> Option<&str> {
    let mut best: Option<(usize, &str)> = None;
    for tag in ["<skill-loaded", "<kimi-skill-loaded"] {
        let mut start = 0usize;
        while let Some(rel) = text[start..].find(tag) {
            let p = start + rel;
            let after = &text[p + tag.len()..];
            if after.starts_with(|c: char| c.is_whitespace()) {
                if best.map(|(bp, _)| p < bp).unwrap_or(true) {
                    best = Some((p, after));
                }
                break;
            }
            start = p + tag.len();
        }
    }
    best.map(|(_, after)| after)
}

/// Tokenizes opening-tag attributes up to the closing `>` or `/>` outside quotes. Byte offsets stop
/// only at ASCII delimiters so UTF-8 boundaries are never split. Stops before SKILL body.
fn parse_open_tag_trigger_and_args(after_tag_name: &str) -> (Option<String>, Option<String>) {
    let b = after_tag_name.as_bytes();
    let mut trigger: Option<String> = None;
    let mut args: Option<String> = None;
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] == b'>' || b[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < b.len()
            && !b[i].is_ascii_whitespace()
            && b[i] != b'='
            && b[i] != b'>'
            && b[i] != b'/'
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = &after_tag_name[name_start..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val: Option<String> = None;
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vstart = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                val = Some(after_tag_name[vstart..i].to_string());
                if i < b.len() {
                    i += 1;
                }
            } else {
                let vstart = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                val = Some(after_tag_name[vstart..i].to_string());
            }
        }
        if let Some(v) = val {
            if name == "trigger" && trigger.is_none() {
                trigger = Some(v);
            } else if name == "args" && args.is_none() {
                args = Some(v);
            }
        }
    }
    (trigger, args)
}

fn strip_skill_link_prefix(s: &str) -> &str {
    let t = s.trim_start();
    if t.starts_with('[')
        && let Some(mid) = t.find("](kimi-code://skill/")
        && let Some(close) = t[mid..].find(')')
    {
        return t[mid + close + 1..].trim_start();
    }
    t
}

fn first_skill_open_tag_attrs(ev: &Value) -> Option<(Option<String>, Option<String>)> {
    let items = ev.get("input")?.as_array()?;
    for item in items {
        if item.pointer("/meta/source").and_then(Value::as_str) == Some("user prompt submit hook") {
            continue;
        }
        let text = match item {
            Value::String(s) => s.as_str(),
            Value::Object(_) => item.get("text").and_then(Value::as_str).unwrap_or(""),
            _ => "",
        };
        if text.is_empty() {
            continue;
        }
        if let Some(after) = find_skill_open_tag_after(text) {
            return Some(parse_open_tag_trigger_and_args(after));
        }
    }
    None
}

fn skill_model_tool_triggered(ev: &Value) -> bool {
    if ev.get("trigger").and_then(Value::as_str) == Some("model-tool")
        || ev.pointer("/origin/trigger").and_then(Value::as_str) == Some("model-tool")
    {
        return true;
    }
    first_skill_open_tag_attrs(ev)
        .and_then(|(trigger, _)| trigger)
        .as_deref()
        == Some("model-tool")
}

/// User-typed arguments of a `/skill <text>` slash activation, decided ONLY from the first non-hook
/// skill opening tag in `input` when that tag carries `trigger="user-slash"`. Never scans later blocks
/// for a second tag, never reads SKILL body, never reads `model-tool` args (model-authored `Skill` tool
/// arguments), never HTML-double-decodes.
fn skill_user_slash_args_text(ev: &Value) -> Option<String> {
    if !is_real_user_turn_type(ev) || skill_model_tool_triggered(ev) {
        return None;
    }
    let (trigger, args) = first_skill_open_tag_attrs(ev)?;
    if trigger.as_deref() != Some("user-slash") {
        return None;
    }
    let raw_args = args?;
    let decoded = html_unescape_attr(&raw_args);
    clean_real_user_text(strip_skill_link_prefix(&decoded))
}

fn non_hook_input_join(ev: &Value) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(items) = ev.get("input").and_then(Value::as_array) {
        for item in items {
            if item.pointer("/meta/source").and_then(Value::as_str)
                == Some("user prompt submit hook")
            {
                continue;
            }
            let candidate = match item {
                Value::String(s) => Some(s.as_str()),
                Value::Object(_) => item.get("text").and_then(Value::as_str),
                _ => None,
            };
            if let Some(t) = candidate {
                // `EXCLUDED_USER_TEXT_PREFIXES`（含 `<skill-loaded` 等）对每个 `input` 文本块逐一检查（防非首块通知/steer/接力/技能正文块借首块正常用户句混入消息池），
                // 再对 join 整体兜底复查。
                if t.trim().is_empty() || is_non_user_block_prefix(t) {
                    continue;
                }
                parts.push(t);
            }
        }
    }
    parts.join("\n")
}

fn is_real_user_turn_type(ev: &Value) -> bool {
    matches!(
        ev.get("type").and_then(Value::as_str),
        Some("turn.prompt") | Some("turn.steer")
    )
}

fn metadata_display_text(ev: &Value) -> Option<String> {
    let origin = ev.get("origin")?;
    let metadata_display = origin
        .get("clientMetadata")
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find_map(Value::as_object))
        .and_then(|obj| obj.get("display_text"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let legacy_display = origin
        .get("display_text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    metadata_display.or(legacy_display).map(str::to_string)
}

fn extract_input_channel_text(ev: &Value) -> Option<String> {
    if !is_real_user_turn_type(ev) || origin_is_lighthouse_guard(ev) {
        return None;
    }
    let origin = ev.get("origin")?;
    if origin.get("kind").and_then(Value::as_str) != Some("user") {
        return None;
    }
    clean_real_user_text(&non_hook_input_join(ev))
}

fn push_unique_norm(out: &mut Vec<String>, text: &str) {
    let norm = normalize_ws(text);
    if !norm.is_empty() && !out.contains(&norm) {
        out.push(norm);
    }
}

/// Extracts real user text from real user turn events, excluding hook injections and any text
/// starting with `EXCLUDED_USER_TEXT_PREFIXES`. Covered real-user shapes:
/// - `turn.prompt` or `turn.steer` with `origin.kind == "user"` (composer prompt or mid-turn user steer;
///   system-triggered turns with other `origin.kind` are excluded, and plugin `/steer` notify reminders
///   that arrive as `origin.kind == "user"` with `origin.clientMetadata` carrying a non-blank string
///   `lighthouse_guard` tag are excluded by `origin_is_lighthouse_guard` regardless of text prefix);
/// - `origin.kind == "skill_activation"`: returns `None` entirely if `model-tool` triggered (tag,
///   `origin.trigger` or event `trigger`). Otherwise reads user-slash `args` attribute of the first
///   skill opening tag in `input` when that tag has `trigger="user-slash"` (HTML entities decoded once,
///   leading `[name](kimi-code://skill/...)` link stripped), else clean non-model-tool `display_text`
///   (`clientMetadata` → legacy `origin.display_text`). Never reads SKILL body after `>`, never reads
///   later blocks for another tag, never reads `trigger="model-tool"` args.
///
/// For `origin.kind == "user"` the display-priority order is `origin.clientMetadata` first object
/// element's non-blank `display_text` → legacy `origin.display_text` → `input` non-hook text parts
/// joined by newline. `collect_wire_messages` additionally indexes `extract_input_channel_text` (the
/// non-hook `input` channel of `origin.kind=="user"`) alongside this display-priority result (and also
/// indexes clean non-model-tool `display_text` for `skill_activation` alongside `args` when both exist)
/// because `display_text` can be a short composer label while the full user prompt lives elsewhere.
/// The `input` channel is restricted to `origin.kind=="user"` and `turn.prompt`/`turn.steer`, skips
/// `meta.source=="user prompt submit hook"` items, and excludes `EXCLUDED_USER_TEXT_PREFIXES` (which
/// includes `<skill-loaded`/`<kimi-skill-loaded`) per block before joining and re-checking joined text.
/// Events carrying `lighthouse_guard` metadata return `None` before any text channel is read.
pub fn extract_real_user_text(ev: &Value) -> Option<String> {
    if !is_real_user_turn_type(ev) || origin_is_lighthouse_guard(ev) {
        return None;
    }
    let origin = ev.get("origin")?;
    let kind = origin.get("kind").and_then(Value::as_str)?;
    if kind == "skill_activation" {
        if skill_model_tool_triggered(ev) {
            return None;
        }
        return skill_user_slash_args_text(ev).or_else(|| {
            metadata_display_text(ev).and_then(|display| clean_real_user_text(&display))
        });
    }
    if kind != "user" {
        return None;
    }
    let raw = match metadata_display_text(ev) {
        Some(display) => display,
        None => non_hook_input_join(ev),
    };
    clean_real_user_text(&raw)
}

/// Matches a candidate quote against pre-normalized real user messages. Whole-string match uses
/// `min_chars` first; optional segment fallback splits on `;` `；` `。` newline and normalizes each
/// piece, keeping all non-empty segments: splitting covers all non-separator text of the candidate;
/// if there are no non-empty segments or any non-empty segment is <6 chars the whole fallback fails
/// (never filters away short segments to smuggle unspoken approvals); otherwise every segment must
/// appear in some real user message.
pub fn quote_matches_in_messages(
    candidate_raw: &str,
    messages_normalized: &[String],
    min_chars: usize,
    allow_segments: bool,
) -> bool {
    let q = normalize_ws(candidate_raw);
    if !q.is_empty()
        && q.chars().count() >= min_chars
        && messages_normalized.iter().any(|m| m.contains(&q))
    {
        return true;
    }
    if allow_segments {
        let nonempty: Vec<String> = candidate_raw
            .split([';', '；', '。', '\n'])
            .map(normalize_ws)
            .filter(|s| !s.is_empty())
            .collect();
        if nonempty.is_empty() || nonempty.iter().any(|s| s.chars().count() < 6) {
            return false;
        }
        return nonempty
            .iter()
            .all(|seg| messages_normalized.iter().any(|m| m.contains(seg.as_str())));
    }
    false
}

fn collect_wire_messages(wire: &Path, max_bytes: u64) -> (Vec<String>, u64) {
    let (text, truncated) = read_tail(wire, max_bytes);
    if text.is_empty() {
        return (Vec::new(), 0);
    }
    let read_bytes = text.len() as u64;
    let mut line_iter = text.lines();
    if truncated {
        line_iter.next();
    }
    let mut out = Vec::new();
    for line in line_iter.rev() {
        if line.is_empty()
            || (!line.contains("\"turn.prompt\"") && !line.contains("\"turn.steer\""))
        {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if origin_is_lighthouse_guard(&ev) {
            continue;
        }
        if let Some(t) = extract_real_user_text(&ev) {
            push_unique_norm(&mut out, &t);
        }
        if ev.pointer("/origin/kind").and_then(Value::as_str) == Some("skill_activation")
            && !skill_model_tool_triggered(&ev)
            && let Some(d) = metadata_display_text(&ev).and_then(|s| clean_real_user_text(&s))
        {
            push_unique_norm(&mut out, &d);
        }
        if let Some(t) = extract_input_channel_text(&ev) {
            push_unique_norm(&mut out, &t);
        }
    }
    (out, read_bytes)
}

fn main_wire_path(paths: &Paths, session_id: &str) -> Option<std::path::PathBuf> {
    list_agent_wires(paths, session_id)
        .into_iter()
        .find(|w| w.agent_id == "main")
        .map(|w| w.wire)
}

fn sibling_session_ids(state: &State, session_id: &str) -> Vec<String> {
    let Some(gid) = state
        .sessions
        .get(session_id)
        .and_then(Session::goal_id)
        .map(str::trim)
        .filter(|g| !g.is_empty())
    else {
        return Vec::new();
    };
    let mut siblings: Vec<(&String, &Session)> = state
        .sessions
        .iter()
        .filter(|(sid, sess)| {
            sid.as_str() != session_id && sess.goal_id().map(str::trim) == Some(gid)
        })
        .collect();
    siblings.sort_by(|a, b| {
        b.1.last_seen()
            .partial_cmp(&a.1.last_seen())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(b.0))
    });
    let mut ids: Vec<String> = Vec::new();
    for (sid, _) in siblings {
        if !ids.iter().any(|existing| existing == sid) {
            ids.push(sid.clone());
        }
        if ids.len() >= SIBLING_MAX_SESSIONS {
            break;
        }
    }
    ids
}

fn verify_inner(
    paths: &Paths,
    state: &State,
    session_id: &str,
    quote: &str,
    min_chars: usize,
    allow_segments: bool,
) -> std::result::Result<(), String> {
    let fail = || {
        Err(format!(
            "原话未在用户真实消息中找到（quote 须为真实用户消息子串，且不得引用灯塔注入/接力包/通知文本）：session={session_id}"
        ))
    };
    if quote.trim().is_empty() || normalize_ws(quote).chars().count() < min_chars {
        return fail();
    }

    let mut messages: Vec<String> = Vec::new();
    if let Some(wire) = main_wire_path(paths, session_id) {
        let (mut current_msgs, _) = collect_wire_messages(&wire, CURRENT_WIRE_MAX_BYTES);
        if quote_matches_in_messages(quote, &current_msgs, min_chars, allow_segments) {
            return Ok(());
        }
        messages.append(&mut current_msgs);
    }

    let siblings = sibling_session_ids(state, session_id);
    if !siblings.is_empty() {
        let mut budget_used = 0u64;
        for sid in siblings {
            if budget_used >= SIBLING_TOTAL_BUDGET_BYTES {
                break;
            }
            let cap = SIBLING_WIRE_MAX_BYTES.min(SIBLING_TOTAL_BUDGET_BYTES - budget_used);
            if let Some(wire) = main_wire_path(paths, &sid) {
                let (msgs, bytes) = collect_wire_messages(&wire, cap);
                budget_used = budget_used.saturating_add(bytes);
                messages.extend(msgs);
            }
        }
    }

    if quote_matches_in_messages(quote, &messages, min_chars, allow_segments) {
        Ok(())
    } else {
        fail()
    }
}

/// Verifies an authorization `source_quote` (`min_chars=4`, segment fallback allowed) against the
/// session's real user messages plus same-goal sibling sessions' real user messages.
pub fn verify_authorization_quote(
    paths: &Paths,
    state: &State,
    session_id: &str,
    quote: &str,
) -> std::result::Result<(), String> {
    verify_inner(paths, state, session_id, quote, 4, true)
}

/// Verifies a `preserved_verbatim` item (`min_chars=1`, whole-string substring only) against the
/// session's real user messages plus same-goal sibling sessions' real user messages.
pub fn verify_verbatim_quote(
    paths: &Paths,
    state: &State,
    session_id: &str,
    verbatim: &str,
) -> std::result::Result<(), String> {
    if verbatim.trim().is_empty() {
        return Err("preserved_verbatim.verbatim 必须为非空白字符串".to_string());
    }
    verify_inner(paths, state, session_id, verbatim, 1, false)
}
