use std::borrow::Cow;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::paths::{Paths, join_node_path};
use crate::sessions::find_session_dir;
use crate::time_util::file_mtime_ms;

use super::{
    TRACE_WIRE_STATUS_NOTE,
    common::{
        MAX_TOTAL_PRETTY_CHARS, apply_rejection_common, base_envelope, binary_search_fit,
        budget_take_prefix, char_prefix, fit_rejection_size, parse_max_chars_arg,
        parse_max_items_arg, parse_time_value_ms, pretty_chars,
    },
    cursor::{
        check_cursor_sig, cursor_u64_field, extract_cursor_arg, filters_hash, make_cursor_value,
    },
    read_trace_enabled,
};

const TOOL_NAME: &str = "trace_wire";
pub const WIRE_BUF_CAP: usize = 64 * 1024;
pub const MAX_WIRE_LINE_KEEP_BYTES: u64 = 1024 * 1024;
pub const WIRE_PAGE_SCAN_MAX_BYTES: u64 = 64 * 1024 * 1024;
pub const WIRE_SNIPPET_INIT_CHARS: usize = 2000;

struct RawLine {
    line_no: u64,
    start_off: u64,
    line_bytes: u64,
    content_len: u64,
    buf: Vec<u8>,
    line_too_long: bool,
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    line_no: u64,
    start_off: u64,
) -> std::io::Result<Option<RawLine>> {
    let mut buf: Vec<u8> = Vec::new();
    let mut total: u64 = 0;
    let mut had_newline = false;
    let mut prev_byte: Option<u8> = None;
    let mut ends_cr = false;
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            break;
        }
        let nl = avail.iter().position(|b| *b == b'\n');
        let take_n = match nl {
            Some(idx) => idx + 1,
            None => avail.len(),
        };
        if nl.is_some() {
            let before = if take_n >= 2 {
                Some(avail[take_n - 2])
            } else {
                prev_byte
            };
            ends_cr = before == Some(b'\r');
        }
        if total < MAX_WIRE_LINE_KEEP_BYTES {
            let cap_left = (MAX_WIRE_LINE_KEEP_BYTES - total) as usize;
            let keep = take_n.min(cap_left);
            buf.extend_from_slice(&avail[..keep]);
        }
        prev_byte = avail.get(take_n - 1).copied().or(prev_byte);
        reader.consume(take_n);
        total += take_n as u64;
        if nl.is_some() {
            had_newline = true;
            break;
        }
    }
    if total == 0 {
        return Ok(None);
    }
    if !had_newline {
        ends_cr = prev_byte == Some(b'\r');
    }
    let content_len = total - u64::from(had_newline) - u64::from(ends_cr);
    let keep_content = content_len.min(MAX_WIRE_LINE_KEEP_BYTES) as usize;
    if buf.len() > keep_content {
        buf.truncate(keep_content);
    }
    let line_too_long = content_len > MAX_WIRE_LINE_KEEP_BYTES;
    Ok(Some(RawLine {
        line_no,
        start_off,
        line_bytes: total,
        content_len,
        buf,
        line_too_long,
    }))
}

fn validate_last_line_json(path: &Path, offset: u64, content_len: u64) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut file = file;
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return false;
    }
    let limited = file.take(content_len);
    let reader = BufReader::with_capacity(WIRE_BUF_CAP, limited);
    let mut de = serde_json::Deserializer::from_reader(reader);
    serde::de::IgnoredAny::deserialize(&mut de).is_ok() && de.end().is_ok()
}

#[derive(Debug, Clone)]
pub struct WireCollectParams {
    pub wire_path: PathBuf,
    pub wire_path_str: String,
    pub start_off: u64,
    pub max_items: usize,
    pub scan_max_bytes: u64,
    pub event_types: Vec<String>,
    pub keyword: Option<String>,
    pub time_range: TimeRangeFilter,
    pub agent_id: String,
    pub agent_kind: String,
}

pub type TimeRangeFilter = Option<(Option<i64>, Option<i64>)>;
type TimeRangeParsed = (TimeRangeFilter, Value);

#[derive(Debug, Clone)]
pub struct WireCollectedEntry {
    pub item: Value,
    pub byte_offset: u64,
    pub snippet_base: String,
    pub kept_chars: usize,
    pub line_too_long: bool,
}

#[derive(Debug, Clone)]
pub struct WireScanCollectOut {
    pub collected: Vec<WireCollectedEntry>,
    pub scan_has_more: bool,
    pub scan_resume_off: Option<u64>,
    pub budget_stopped: bool,
    pub scanned_collect_bytes: u64,
    pub filtered_out_no_time: u64,
    pub oversized_lines: u64,
    pub last_line_exists: bool,
    pub last_line_number: Option<u64>,
    pub last_line_json_ok: Option<bool>,
    pub prompt_completed_seen: bool,
    pub last_prompt_completed_reason: Option<String>,
    pub last_prompt_completed_line: Option<u64>,
}

fn finite_time_value(rec: &Value) -> Value {
    let top_ok = rec
        .get("time")
        .and_then(Value::as_f64)
        .is_some_and(f64::is_finite);
    if top_ok && let Some(v @ Value::Number(_)) = rec.get("time") {
        return v.clone();
    }
    let inner_ok = rec
        .get("event")
        .and_then(|e| e.get("time"))
        .and_then(Value::as_f64)
        .is_some_and(f64::is_finite);
    if inner_ok && let Some(v @ Value::Number(_)) = rec.get("event").and_then(|e| e.get("time")) {
        return v.clone();
    }
    Value::Null
}

fn precheck_allows(raw: &str, needles: &[Option<String>]) -> bool {
    needles.is_empty()
        || needles.iter().any(|n| match n {
            Some(needle) => raw.contains(needle.as_str()),
            None => true,
        })
}

fn evaluate_line(
    raw: &str,
    params: &WireCollectParams,
    needles: &[Option<String>],
) -> (bool, bool, Option<Value>) {
    if params.time_range.is_none() {
        if let Some(kw) = &params.keyword
            && !raw.contains(kw.as_str())
        {
            return (false, false, None);
        }
        if !precheck_allows(raw, needles) {
            return (false, false, None);
        }
    }

    let parsed: Option<Value> = serde_json::from_str::<Value>(raw).ok();
    let (outer_type, inner_type, time_val) = match &parsed {
        Some(rec) => {
            let ot = rec.get("type").and_then(Value::as_str).map(str::to_string);
            let it = rec
                .get("event")
                .and_then(|e| e.get("type"))
                .and_then(Value::as_str)
                .map(str::to_string);
            (ot, it, finite_time_value(rec))
        }
        None => (None, None, Value::Null),
    };

    let time_f = time_val.as_f64().filter(|f| f.is_finite());
    let no_time_excluded = params.time_range.is_some() && time_f.is_none();
    let time_ok = match &params.time_range {
        Some((start, end)) => match time_f {
            Some(tf) => start.is_none_or(|s| tf >= s as f64) && end.is_none_or(|e| tf <= e as f64),
            None => false,
        },
        None => true,
    };
    let et_ok = if params.event_types.is_empty() {
        true
    } else {
        params.event_types.iter().any(|t| {
            outer_type.as_deref() == Some(t.as_str()) || inner_type.as_deref() == Some(t.as_str())
        })
    };
    let kw_ok = params
        .keyword
        .as_ref()
        .is_none_or(|kw| raw.contains(kw.as_str()));
    let matched = et_ok && kw_ok && time_ok;
    if !matched {
        return (false, no_time_excluded, None);
    }

    let outer_v = outer_type.as_ref().map_or(Value::Null, |s| json!(s));
    let inner_v = inner_type.as_ref().map_or(Value::Null, |s| json!(s));
    let effective_type =
        if outer_type.as_deref() == Some("context.append_loop_event") && inner_type.is_some() {
            inner_v.clone()
        } else {
            outer_v.clone()
        };
    (
        true,
        no_time_excluded,
        Some(json!({
            "type": outer_v,
            "event_type": effective_type,
            "inner_event_type": inner_v,
            "time_ms": time_val,
        })),
    )
}

fn build_collected_item(
    params: &WireCollectParams,
    line: &RawLine,
    raw: &str,
    fields: &Value,
) -> WireCollectedEntry {
    let snippet_base: String = char_prefix(raw, WIRE_SNIPPET_INIT_CHARS);
    let kept_chars = raw.chars().count();
    let snippet_chars = snippet_base.chars().count();
    let snippet_truncated = snippet_chars < kept_chars || line.line_too_long;
    let evidence = format!("{}:{}", params.wire_path_str, line.line_no);
    let item = json!({
        "line": line.line_no,
        "byte_offset": line.start_off,
        "type": fields["type"].clone(),
        "event_type": fields["event_type"].clone(),
        "inner_event_type": fields["inner_event_type"].clone(),
        "time_ms": fields["time_ms"].clone(),
        "line_bytes": line.line_bytes,
        "line_too_long": line.line_too_long,
        "snippet": snippet_base,
        "snippet_truncated": snippet_truncated,
        "agent_id": params.agent_id,
        "agent_kind": params.agent_kind,
        "evidence": evidence,
    });
    WireCollectedEntry {
        item,
        byte_offset: line.start_off,
        snippet_base,
        kept_chars,
        line_too_long: line.line_too_long,
    }
}

pub fn scan_wire_collect(params: &WireCollectParams) -> std::io::Result<WireScanCollectOut> {
    let file = File::open(&params.wire_path)?;
    let mut br = BufReader::with_capacity(WIRE_BUF_CAP, file);

    let needles: Vec<Option<String>> = params
        .event_types
        .iter()
        .map(|t| {
            if t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
            {
                Some(format!("\"{t}\""))
            } else {
                None
            }
        })
        .collect();

    let mut offset: u64 = 0;
    let mut line_no: u64 = 0;
    let mut last_line_no: Option<u64> = None;
    let mut last_line_offset: u64 = 0;
    let mut last_line_content_len: u64 = 0;
    let mut oversized_lines: u64 = 0;
    let mut prompt_completed_seen = false;
    let mut last_prompt_completed_reason: Option<String> = None;
    let mut last_prompt_completed_line: Option<u64> = None;

    let mut collected: Vec<WireCollectedEntry> = Vec::new();
    let mut collecting = true;
    let mut budget_stopped = false;
    let mut scan_resume_off: Option<u64> = None;
    let mut collected_scan_bytes: u64 = 0;
    let mut filtered_out_no_time: u64 = 0;

    loop {
        let next = read_bounded_line(&mut br, line_no + 1, offset)?;
        let Some(line) = next else {
            break;
        };
        line_no = line.line_no;
        offset = line.start_off + line.line_bytes;

        if line.line_too_long {
            oversized_lines += 1;
        }
        if line.content_len > 0 {
            last_line_no = Some(line.line_no);
            last_line_offset = line.start_off;
            last_line_content_len = line.content_len;
        }

        let raw: Cow<'_, str> = String::from_utf8_lossy(&line.buf);
        if raw.contains("\"prompt.completed\"")
            && let Ok(rec) = serde_json::from_str::<Value>(&raw)
        {
            let ot = rec.get("type").and_then(Value::as_str);
            let it = rec
                .get("event")
                .and_then(|e| e.get("type"))
                .and_then(Value::as_str);
            if ot == Some("prompt.completed") || it == Some("prompt.completed") {
                prompt_completed_seen = true;
                last_prompt_completed_line = Some(line.line_no);
                last_prompt_completed_reason = rec
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        rec.get("event")
                            .and_then(|e| e.get("reason"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    });
            }
        }

        if collecting && line.start_off >= params.start_off {
            if collected_scan_bytes >= params.scan_max_bytes {
                collecting = false;
                budget_stopped = true;
                scan_resume_off = Some(line.start_off);
            } else {
                collected_scan_bytes += line.line_bytes;
                if collected.len() < params.max_items {
                    let (matched, no_time_excluded, fields) = evaluate_line(&raw, params, &needles);
                    if no_time_excluded {
                        filtered_out_no_time += 1;
                    }
                    if matched && let Some(f) = fields {
                        collected.push(build_collected_item(params, &line, &raw, &f));
                    }
                } else {
                    let (matched, _, _) = evaluate_line(&raw, params, &needles);
                    if matched {
                        collecting = false;
                        scan_resume_off = Some(line.start_off);
                    }
                }
            }
        }
    }

    let (last_line_exists, last_line_json_ok) = match last_line_no {
        Some(_) => (
            true,
            Some(validate_last_line_json(
                &params.wire_path,
                last_line_offset,
                last_line_content_len,
            )),
        ),
        None => (false, None),
    };

    Ok(WireScanCollectOut {
        collected,
        scan_has_more: !collecting,
        scan_resume_off,
        budget_stopped,
        scanned_collect_bytes: collected_scan_bytes,
        filtered_out_no_time,
        oversized_lines,
        last_line_exists,
        last_line_number: last_line_no,
        last_line_json_ok,
        prompt_completed_seen,
        last_prompt_completed_reason,
        last_prompt_completed_line,
    })
}

struct WireOutputCtx {
    session_id: Option<String>,
    agent_id: Option<String>,
    agent_kind: String,
    applied_max_items: u64,
    max_items_clamped: bool,
    applied_max_chars: u64,
    max_chars_clamped: bool,
}

impl WireOutputCtx {
    fn base_map(&self) -> Map<String, Value> {
        let mut m = base_envelope(
            TOOL_NAME,
            "wire",
            self.applied_max_chars,
            self.max_chars_clamped,
        );
        m.insert("applied_max_items".into(), json!(self.applied_max_items));
        m.insert("max_items_clamped".into(), json!(self.max_items_clamped));
        m.insert("session_id".into(), json!(self.session_id));
        m.insert("agent_id".into(), json!(self.agent_id));
        m.insert("agent_kind".into(), json!(self.agent_kind));
        m.insert("wire_path".into(), Value::Null);
        m.insert("wire_exists".into(), json!(false));
        m.insert("wire_size".into(), Value::Null);
        m.insert("wire_mtime_ms".into(), Value::Null);
        m.insert("interrupted".into(), json!(false));
        m.insert("interruption_reasons".into(), json!([]));
        m.insert("last_line_exists".into(), json!(false));
        m.insert("last_line_number".into(), Value::Null);
        m.insert("last_line_json_ok".into(), Value::Null);
        m.insert("last_line_parse_failed".into(), json!(false));
        m.insert("prompt_completed_seen".into(), json!(false));
        m.insert("last_prompt_completed_reason".into(), Value::Null);
        m.insert("last_prompt_completed_line".into(), Value::Null);
        m.insert("prompt_completed_reason_not_completed".into(), json!(false));
        m.insert("oversized_lines".into(), json!(0));
        m.insert("scan_budget_reached".into(), json!(false));
        m.insert("scanned_collect_bytes".into(), json!(0));
        m.insert("filtered_out_no_time".into(), json!(0));
        m.insert("items".into(), Value::Array(Vec::new()));
        m
    }

    fn reject(&self, reason: &str) -> Value {
        let mut m = self.base_map();
        apply_rejection_common(&mut m, reason);
        fit_rejection_size(Value::Object(m))
    }
}

fn valid_segment(s: &str) -> bool {
    let n = s.chars().count();
    (1..=128).contains(&n)
        && s != "."
        && s != ".."
        && s.trim() == s
        && !s.contains(['/', '\\', '\0', ':'])
}

pub fn tool_trace_wire(paths: &Paths, args: &Value) -> Result<Value> {
    if !read_trace_enabled(paths) {
        return Err(Error::new(format!("未知工具：{TOOL_NAME}")));
    }
    let mi = parse_max_items_arg(args);
    let (applied_mi, mi_clamped) = mi.as_ref().copied().unwrap_or((50, false));
    let mc = parse_max_chars_arg(args);
    let (applied_mc, mc_clamped) = mc.as_ref().copied().unwrap_or((8000, false));
    let mut ctx = WireOutputCtx {
        session_id: None,
        agent_id: None,
        agent_kind: "main".to_string(),
        applied_max_items: applied_mi,
        max_items_clamped: mi_clamped,
        applied_max_chars: applied_mc,
        max_chars_clamped: mc_clamped,
    };
    if let Err(e) = mi {
        return Ok(ctx.reject(&e));
    }
    if let Err(e) = mc {
        return Ok(ctx.reject(&e));
    }

    let session_id = match args.get("session_id") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        _ => return Ok(ctx.reject("session_id 必须为非空字符串")),
    };
    ctx.session_id = Some(session_id.clone());
    if !valid_segment(&session_id) {
        return Ok(ctx.reject(
            "session_id 非法路径段字符/格式：须为 1..=128 字符、非 . 或 ..、无首尾空白、不含 / \\ NUL :",
        ));
    }

    let agent_id = match args.get("agent_id") {
        None | Some(Value::Null) => "main".to_string(),
        Some(Value::String(s)) => {
            if !valid_segment(s) {
                return Ok(ctx.reject(
                    "agent_id 非法路径段字符/格式：须为 1..=128 字符、非 . 或 ..、无首尾空白、不含 / \\ NUL :",
                ));
            }
            s.clone()
        }
        Some(_) => return Ok(ctx.reject("agent_id 必须是字符串或 null")),
    };
    ctx.agent_id = Some(agent_id.clone());
    let agent_kind = if agent_id == "main" {
        "main".to_string()
    } else {
        "subagent".to_string()
    };
    ctx.agent_kind = agent_kind.clone();

    let event_types_norm: Vec<String> = match args.get("event_types") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            if arr.len() > 64 {
                return Ok(ctx.reject("event_types 数组长度不能超过 64"));
            }
            let mut out: Vec<String> = Vec::new();
            for item in arr {
                match item {
                    Value::String(s) if !s.is_empty() && s.chars().count() <= 128 => {
                        if !out.contains(s) {
                            out.push(s.clone());
                        }
                    }
                    _ => {
                        return Ok(
                            ctx.reject("event_types 每项须为非空字符串且长度不超过 128 字符")
                        );
                    }
                }
            }
            out
        }
        Some(_) => return Ok(ctx.reject("event_types 必须是字符串数组或 null")),
    };

    let keyword_opt: Option<String> = match args.get("keyword") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.chars().count() > 256 {
                return Ok(ctx.reject("keyword 长度不能超过 256 字符"));
            }
            if s.is_empty() { None } else { Some(s.clone()) }
        }
        Some(_) => return Ok(ctx.reject("keyword 必须是字符串或 null")),
    };

    let (time_range_opt, time_range_json): TimeRangeParsed = match args.get("time_range") {
        None | Some(Value::Null) => (None, Value::Null),
        Some(Value::Object(obj)) => {
            let parse_side = |key: &str| -> std::result::Result<Option<i64>, String> {
                match obj.get(key) {
                    None | Some(Value::Null) => Ok(None),
                    Some(v) => parse_time_value_ms(v).map(Some).ok_or_else(|| {
                        format!("time_range.{key} 无效：须为 epoch 毫秒数或合法日期字符串")
                    }),
                }
            };
            let start = match parse_side("start") {
                Ok(v) => v,
                Err(e) => return Ok(ctx.reject(&e)),
            };
            let end = match parse_side("end") {
                Ok(v) => v,
                Err(e) => return Ok(ctx.reject(&e)),
            };
            if start.is_none() && end.is_none() {
                (None, Value::Null)
            } else {
                if let (Some(s), Some(e)) = (start, end)
                    && s > e
                {
                    return Ok(ctx.reject("time_range 区间倒置：start 大于 end"));
                }
                (Some((start, end)), json!({"start": start, "end": end}))
            }
        }
        Some(_) => return Ok(ctx.reject("time_range 必须是 JSON 对象或 null")),
    };

    let f_hash = filters_hash(&json!({
        "tool": TOOL_NAME,
        "session_id": session_id,
        "agent_id": agent_id,
        "event_types": event_types_norm,
        "keyword": keyword_opt,
        "time_range": time_range_json,
    }));
    let cursor = match extract_cursor_arg(args, TOOL_NAME, &f_hash) {
        Ok(c) => c,
        Err(e) => return Ok(ctx.reject(&e)),
    };

    let dir = find_session_dir(paths, &session_id);
    let mut preferred_path_str: Option<String> = None;
    let mut wire_file: Option<PathBuf> = None;
    if let Some(d) = &dir {
        if agent_id == "main" {
            let p1 = join_node_path(d, &["agents", "main", "wire.jsonl"]);
            let p2 = join_node_path(d, &["wire.jsonl"]);
            preferred_path_str = Some(p1.to_string_lossy().to_string());
            if p1.is_file() {
                wire_file = Some(p1);
            } else if p2.is_file() {
                wire_file = Some(p2);
            }
        } else {
            let p = join_node_path(d, &["agents", agent_id.as_str(), "wire.jsonl"]);
            preferred_path_str = Some(p.to_string_lossy().to_string());
            if p.is_file() {
                wire_file = Some(p);
            }
        }
    }

    let wire_path_str = match (&wire_file, &preferred_path_str) {
        (Some(p), _) => p.to_string_lossy().to_string(),
        (None, Some(s)) => s.clone(),
        (None, None) => String::new(),
    };
    let wire_exists = wire_file.is_some();
    let (sig, wire_size, wire_mtime_ms) = if wire_exists {
        if let Some(p) = &wire_file {
            match std::fs::metadata(p) {
                Ok(meta) => {
                    let size = meta.len();
                    let mtime = file_mtime_ms(&meta).unwrap_or(0);
                    (
                        format!("{wire_path_str}:{size}:{mtime}"),
                        Some(size),
                        Some(mtime),
                    )
                }
                Err(_) => (format!("{wire_path_str}:absent"), None, None),
            }
        } else {
            ("absent:no-wire".to_string(), None, None)
        }
    } else {
        let tag = if wire_path_str.is_empty() {
            "absent:no-session-dir".to_string()
        } else {
            format!("{wire_path_str}:absent")
        };
        (tag, None, None)
    };

    if let Err(e) = check_cursor_sig(&cursor, &sig) {
        return Ok(ctx.reject(&e));
    }

    let start_off = if let Some(c) = &cursor {
        if !wire_exists {
            return Ok(ctx.reject("cursor 无效：wire 源未找到，无法续读游标"));
        }
        let off_u = match cursor_u64_field(c, "off") {
            Ok(v) => v,
            Err(e) => return Ok(ctx.reject(&e)),
        };
        let size = wire_size.unwrap_or(0);
        if off_u > size {
            return Ok(ctx.reject("cursor 无效：off 偏移超出当前 wire 文件大小"));
        }
        off_u
    } else {
        0
    };

    if !wire_exists {
        let mut m = ctx.base_map();
        if !wire_path_str.is_empty() {
            m.insert("wire_path".into(), json!(wire_path_str));
        }
        m.insert("ok".into(), json!(true));
        m.insert("found".into(), json!(false));
        m.insert("note".into(), json!(TRACE_WIRE_STATUS_NOTE));
        return Ok(Value::Object(m));
    }

    let Some(wpath) = wire_file else {
        return Ok(ctx.reject("wire 文件路径定位失败"));
    };
    let params = WireCollectParams {
        wire_path: wpath,
        wire_path_str: wire_path_str.clone(),
        start_off,
        max_items: applied_mi as usize,
        scan_max_bytes: WIRE_PAGE_SCAN_MAX_BYTES,
        event_types: event_types_norm,
        keyword: keyword_opt,
        time_range: time_range_opt,
        agent_id: agent_id.clone(),
        agent_kind: agent_kind.clone(),
    };
    let facts = match scan_wire_collect(&params) {
        Ok(f) => f,
        Err(e) => return Ok(ctx.reject(&format!("wire 流式扫描读取失败：{e}"))),
    };

    let last_line_parse_failed = facts.last_line_json_ok == Some(false);
    let prompt_completed_reason_not_completed =
        facts.last_prompt_completed_reason.as_deref() != Some("completed");
    let interrupted = last_line_parse_failed || prompt_completed_reason_not_completed;
    let mut reasons = Vec::new();
    if last_line_parse_failed {
        reasons.push(json!("last_line_json_parse_failed"));
    }
    if prompt_completed_reason_not_completed {
        reasons.push(json!("prompt_completed_reason_not_completed"));
    }

    let wire_snippet_lengths: Vec<usize> = facts
        .collected
        .iter()
        .map(|e| e.snippet_base.chars().count())
        .collect();

    let build_page = |takes: &[usize]| -> Value {
        let mut m = ctx.base_map();
        let mut items_json = Vec::with_capacity(takes.len());
        let mut ev = Vec::with_capacity(takes.len());
        for (i, &t) in takes.iter().enumerate() {
            let entry = &facts.collected[i];
            let sn = char_prefix(&entry.snippet_base, t);
            let sn_chars = sn.chars().count();
            let sn_truncated = sn_chars < entry.kept_chars
                || entry.line_too_long
                || t < entry.snippet_base.chars().count();
            let mut item = entry.item.clone();
            if let Some(obj) = item.as_object_mut() {
                obj.insert("snippet".into(), json!(sn));
                obj.insert("snippet_truncated".into(), json!(sn_truncated));
            }
            if let Some(e) = item.get("evidence") {
                ev.push(e.clone());
            }
            items_json.push(item);
        }
        let emitted_items_count = items_json.len();
        let next_off = if emitted_items_count < facts.collected.len() {
            Some(facts.collected[emitted_items_count].byte_offset)
        } else if facts.scan_has_more {
            facts.scan_resume_off
        } else {
            None
        };
        let next_cursor_val = match next_off {
            Some(off) => make_cursor_value(TOOL_NAME, &f_hash, &sig, json!({"off": off})),
            None => Value::Null,
        };
        let has_more = !next_cursor_val.is_null();
        let scan_budget_out = facts.budget_stopped && emitted_items_count == facts.collected.len();
        m.insert("ok".into(), json!(true));
        m.insert("found".into(), json!(!items_json.is_empty()));
        m.insert("wire_path".into(), json!(wire_path_str));
        m.insert("wire_exists".into(), json!(true));
        m.insert("wire_size".into(), json!(wire_size));
        m.insert("wire_mtime_ms".into(), json!(wire_mtime_ms));
        m.insert("interrupted".into(), json!(interrupted));
        m.insert("interruption_reasons".into(), Value::Array(reasons.clone()));
        m.insert("last_line_exists".into(), json!(facts.last_line_exists));
        m.insert("last_line_number".into(), json!(facts.last_line_number));
        m.insert("last_line_json_ok".into(), json!(facts.last_line_json_ok));
        m.insert(
            "last_line_parse_failed".into(),
            json!(last_line_parse_failed),
        );
        m.insert(
            "prompt_completed_seen".into(),
            json!(facts.prompt_completed_seen),
        );
        m.insert(
            "last_prompt_completed_reason".into(),
            json!(facts.last_prompt_completed_reason),
        );
        m.insert(
            "last_prompt_completed_line".into(),
            json!(facts.last_prompt_completed_line),
        );
        m.insert(
            "prompt_completed_reason_not_completed".into(),
            json!(prompt_completed_reason_not_completed),
        );
        m.insert("oversized_lines".into(), json!(facts.oversized_lines));
        m.insert("scan_budget_reached".into(), json!(scan_budget_out));
        m.insert(
            "scanned_collect_bytes".into(),
            json!(facts.scanned_collect_bytes),
        );
        m.insert(
            "filtered_out_no_time".into(),
            json!(facts.filtered_out_no_time),
        );
        m.insert("items".into(), Value::Array(items_json));
        m.insert("evidence".into(), Value::Array(ev));
        m.insert("truncated".into(), json!(has_more));
        m.insert("next_cursor".into(), next_cursor_val);
        m.insert("note".into(), json!(TRACE_WIRE_STATUS_NOTE));
        Value::Object(m)
    };

    let mut takes = budget_take_prefix(&wire_snippet_lengths, applied_mc as usize);
    loop {
        let v = build_page(&takes);
        if pretty_chars(&v) <= MAX_TOTAL_PRETTY_CHARS {
            return Ok(v);
        }
        if takes.len() > 1 {
            let keep_n = takes.len() - 1;
            takes = budget_take_prefix(&wire_snippet_lengths[..keep_n], applied_mc as usize);
            continue;
        }
        if takes.is_empty() {
            return Ok(v);
        }
        let orig_take = takes[0];
        let best_n = binary_search_fit(orig_take, |n| {
            pretty_chars(&build_page(&[n])) <= MAX_TOTAL_PRETTY_CHARS
        });
        let final_takes = [best_n];
        let final_v = build_page(&final_takes);
        debug_assert!(pretty_chars(&final_v) <= MAX_TOTAL_PRETTY_CHARS);
        return Ok(final_v);
    }
}
