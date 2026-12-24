use std::path::Path;

use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::goal::resolve_goal_archive;
use crate::paths::{Paths, find_project_root};
use crate::relay::{ARCHIVE_SECTION_KEYS, ArchiveSectionSpan, read_archive_four_sections};
use crate::time_util::file_mtime_ms;

use super::{
    TRACE_NOT_FOUND_NOTE,
    common::{
        MAX_TOTAL_PRETTY_CHARS, MAX_TRACE_STATE_PATH_CHARS, apply_rejection_common, base_envelope,
        binary_search_fit, char_byte_offsets, fit_rejection_size, parse_max_chars_arg,
        pretty_chars, read_state_json_value,
    },
    cursor::{
        check_cursor_sig, cursor_u64_field, extract_cursor_arg, filters_hash, make_cursor_value,
    },
    read_trace_enabled,
};

const TOOL_NAME: &str = "trace_archive";

#[derive(Clone)]
struct SliceCand {
    si: usize,
    start_co: usize,
    end_co: usize,
}

fn placeholder_available() -> Vec<Value> {
    ARCHIVE_SECTION_KEYS
        .iter()
        .map(|key| {
            json!({
                "key": key,
                "present": false,
                "chars": 0,
                "heading_line": null,
                "start_line": null,
                "end_line": null,
            })
        })
        .collect()
}

struct ArchiveOutputCtx {
    goal_id: Option<String>,
    project_root: Option<String>,
    archive_path: Option<String>,
    archive_exists: bool,
    available_sections: Vec<Value>,
    section_count: usize,
    applied_max_chars: u64,
    max_chars_clamped: bool,
}

impl ArchiveOutputCtx {
    fn base_map(&self) -> Map<String, Value> {
        let mut m = base_envelope(
            TOOL_NAME,
            "archive",
            self.applied_max_chars,
            self.max_chars_clamped,
        );
        m.insert("goal_id".into(), json!(self.goal_id));
        m.insert("project_root".into(), json!(self.project_root));
        m.insert("archive_path".into(), json!(self.archive_path));
        m.insert("archive_exists".into(), json!(self.archive_exists));
        m.insert("sections".into(), Value::Array(Vec::new()));
        m.insert("available_sections".into(), json!(self.available_sections));
        m.insert("section_count".into(), json!(self.section_count));
        m
    }

    fn reject(&self, reason: &str) -> Value {
        let mut m = self.base_map();
        apply_rejection_common(&mut m, reason);
        let mut v = fit_rejection_size(Value::Object(m));
        if pretty_chars(&v) > 2000 {
            if let Some(obj) = v.as_object_mut() {
                obj.insert("project_root".into(), Value::Null);
                obj.insert("archive_path".into(), Value::Null);
            }
            v = fit_rejection_size(v);
        }
        v
    }
}

fn ctx_new(applied: u64, clamped: bool) -> ArchiveOutputCtx {
    ArchiveOutputCtx {
        goal_id: None,
        project_root: None,
        archive_path: None,
        archive_exists: false,
        available_sections: placeholder_available(),
        section_count: 0,
        applied_max_chars: applied,
        max_chars_clamped: clamped,
    }
}

fn normalize_pos(mut si: usize, mut co: usize, lens: &[usize; 4]) -> (usize, usize) {
    si = si.min(4);
    while si < 4 && co >= lens[si] {
        si += 1;
        co = 0;
    }
    (si, co)
}

pub fn tool_trace_archive(paths: &Paths, args: &Value) -> Result<Value> {
    if !read_trace_enabled(paths) {
        return Err(Error::new(format!("未知工具：{TOOL_NAME}")));
    }
    let mc = parse_max_chars_arg(args);
    let (applied_mc, mc_clamped) = mc.as_ref().copied().unwrap_or((8000, false));
    let mut ctx = ctx_new(applied_mc, mc_clamped);
    if let Err(e) = mc {
        return Ok(ctx.reject(&e));
    }

    let goal_id = match args.get("goal_id") {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            let t = s.trim().to_string();
            if t.chars().count() > 180 {
                return Ok(ctx.reject("goal_id 长度不能超过 180 字符"));
            }
            t
        }
        _ => return Ok(ctx.reject("goal_id 必须为非空字符串")),
    };
    ctx.goal_id = Some(goal_id.clone());

    let f_hash = filters_hash(&json!({
        "tool": TOOL_NAME,
        "goal_id": goal_id,
    }));
    let cursor = match extract_cursor_arg(args, TOOL_NAME, &f_hash) {
        Ok(c) => c,
        Err(e) => return Ok(ctx.reject(&e)),
    };

    let state_val = match read_state_json_value(paths) {
        Ok(s) => s,
        Err(e) => return Ok(ctx.reject(&e)),
    };
    let goal = state_val
        .as_ref()
        .and_then(|v| v.get("goals"))
        .and_then(Value::as_object)
        .and_then(|m| m.get(&goal_id));

    let Some(goal) = goal else {
        if cursor.is_some() {
            return Ok(ctx.reject("cursor 失效：目标或档案源状态与游标不一致"));
        }
        let mut m = ctx.base_map();
        m.insert("ok".into(), json!(true));
        m.insert("found".into(), json!(false));
        m.insert("note".into(), json!(TRACE_NOT_FOUND_NOTE));
        return Ok(Value::Object(m));
    };

    let Some(cwd) = goal
        .get("project_root")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(ctx.reject("目标记录 goal 缺少 project_root，无法定位目标档案路径"));
    };
    if cwd.chars().count() > MAX_TRACE_STATE_PATH_CHARS {
        return Ok(ctx.reject("目标 project_root 字符串超过 4096 字符上限"));
    }
    let project_root = find_project_root(cwd)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| cwd.to_string());
    if project_root.chars().count() > MAX_TRACE_STATE_PATH_CHARS {
        return Ok(ctx.reject("目标 project_root 解析结果超过 4096 字符上限"));
    }
    ctx.project_root = Some(project_root.clone());

    let archive_opt = goal
        .get("archive_path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    if archive_opt.is_some_and(|s| s.chars().count() > MAX_TRACE_STATE_PATH_CHARS) {
        return Ok(ctx.reject("目标 archive_path 字符串超过 4096 字符上限"));
    }
    let archive_path = match resolve_goal_archive(&project_root, archive_opt, Some(&goal_id)) {
        Ok(p) => p,
        Err(e) => return Ok(ctx.reject(e.message())),
    };
    if archive_path.chars().count() > MAX_TRACE_STATE_PATH_CHARS {
        return Ok(ctx.reject("目标 archive_path 解析结果超过 4096 字符上限"));
    }
    ctx.archive_path = Some(archive_path.clone());
    ctx.archive_exists = Path::new(&archive_path).is_file();

    let sig = if ctx.archive_exists {
        match std::fs::metadata(&archive_path) {
            Ok(meta) => {
                let mtime = file_mtime_ms(&meta).unwrap_or(0);
                format!("{}:{}:{}", archive_path, meta.len(), mtime)
            }
            Err(_) => format!("{}:absent", archive_path),
        }
    } else {
        format!("{}:absent", archive_path)
    };

    if let Err(e) = check_cursor_sig(&cursor, &sig) {
        return Ok(ctx.reject(&e));
    }
    if !ctx.archive_exists {
        if cursor.is_some() {
            return Ok(ctx.reject("cursor 无效：当前档案源未找到，无法续读游标"));
        }
        let mut m = ctx.base_map();
        m.insert("ok".into(), json!(true));
        m.insert("found".into(), json!(false));
        m.insert("note".into(), json!(TRACE_NOT_FOUND_NOTE));
        return Ok(Value::Object(m));
    }

    let sections_vec = match read_archive_four_sections(Path::new(&archive_path)) {
        Ok(v) => v,
        Err(e) => return Ok(ctx.reject(&format!("archive 读取失败：{e}"))),
    };
    let mut sections_arr: Vec<ArchiveSectionSpan> = Vec::with_capacity(4);
    let mut texts: Vec<String> = Vec::with_capacity(4);
    let mut offs: Vec<Vec<usize>> = Vec::with_capacity(4);
    let mut lens = [0usize; 4];
    let mut available = Vec::with_capacity(4);
    let mut section_count = 0usize;
    for (idx, entry) in sections_vec.into_iter().enumerate().take(4) {
        let (present, chars, hl, bl, el) = match &entry.span {
            Some(sp) => {
                section_count += 1;
                (
                    true,
                    sp.text.chars().count(),
                    json!(sp.heading_line),
                    json!(sp.body_start_line),
                    json!(sp.body_end_line),
                )
            }
            None => (false, 0, Value::Null, Value::Null, Value::Null),
        };
        available.push(json!({
            "key": entry.key,
            "present": present,
            "chars": chars,
            "heading_line": hl,
            "start_line": bl,
            "end_line": el,
        }));
        let text = entry
            .span
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default();
        let o = char_byte_offsets(&text);
        lens[idx] = o.len().saturating_sub(1);
        texts.push(text);
        offs.push(o);
        sections_arr.push(entry);
    }
    ctx.available_sections = available;
    ctx.section_count = section_count;

    let (start_si, start_co) = if let Some(c) = &cursor {
        let si_u = match cursor_u64_field(c, "si") {
            Ok(v) => v,
            Err(e) => return Ok(ctx.reject(&e)),
        };
        let co_u = match cursor_u64_field(c, "co") {
            Ok(v) => v,
            Err(e) => return Ok(ctx.reject(&e)),
        };
        if si_u > 4 || co_u > usize::MAX as u64 {
            return Ok(ctx.reject("cursor 无效：分页节下标或字符偏移越界"));
        }
        let si = si_u as usize;
        let co = co_u as usize;
        let valid = if si == 4 { co == 0 } else { co <= lens[si] };
        if !valid {
            return Ok(ctx.reject("cursor 无效：分页位置超出该节字符范围"));
        }
        normalize_pos(si, co, &lens)
    } else {
        normalize_pos(0, 0, &lens)
    };

    let mut slices: Vec<SliceCand> = Vec::new();
    let mut cur_si = start_si;
    let mut cur_co = start_co;
    let mut acc_chars = 0usize;
    while cur_si < 4 && acc_chars < applied_mc as usize {
        let len = lens[cur_si];
        if cur_co >= len {
            cur_si += 1;
            cur_co = 0;
            continue;
        }
        let take = (len - cur_co).min(applied_mc as usize - acc_chars);
        slices.push(SliceCand {
            si: cur_si,
            start_co: cur_co,
            end_co: cur_co + take,
        });
        cur_co += take;
        acc_chars += take;
        if cur_co >= len {
            cur_si += 1;
            cur_co = 0;
        }
    }

    let archive_path_ref = archive_path.as_str();
    let build_page = |kept: &[SliceCand], last_end_override: Option<usize>| -> Value {
        let mut m = ctx.base_map();
        let mut items_json = Vec::new();
        let mut evidences = Vec::new();
        for (i, s) in kept.iter().enumerate() {
            let mut end_co = s.end_co;
            if i + 1 == kept.len()
                && let Some(ov) = last_end_override
            {
                end_co = ov;
            }
            let Some(sp) = sections_arr[s.si].span.as_ref() else {
                continue;
            };
            let start_byte = offs[s.si][s.start_co];
            let end_byte = offs[s.si][end_co];
            let text_slice = &texts[s.si][start_byte..end_byte];
            let char_count = end_co - s.start_co;
            let slice_start_line = if text_slice.is_empty() {
                sp.body_start_line
            } else {
                sp.body_start_line + texts[s.si][..start_byte].matches('\n').count()
            };
            let evidence = format!("{}:{}", archive_path_ref, slice_start_line);
            evidences.push(json!(evidence));
            items_json.push(json!({
                "key": sections_arr[s.si].key,
                "text": text_slice,
                "chars": char_count,
                "char_offset": s.start_co,
                "slice_start_line": slice_start_line,
                "heading_line": sp.heading_line,
                "section_start_line": sp.body_start_line,
                "section_end_line": sp.body_end_line,
                "section_chars": lens[s.si],
                "evidence": evidence,
            }));
        }
        let (end_si, end_co) = match (kept.last(), last_end_override) {
            (Some(last), None) => normalize_pos(last.si, last.end_co, &lens),
            (Some(last), Some(ov)) => normalize_pos(last.si, ov, &lens),
            (None, _) => (start_si, start_co),
        };
        let raw_has_more = !kept.is_empty() && end_si < 4;
        let next_cursor_val = if raw_has_more {
            make_cursor_value(
                TOOL_NAME,
                &f_hash,
                &sig,
                json!({"si": end_si, "co": end_co}),
            )
        } else {
            Value::Null
        };
        let has_more = !next_cursor_val.is_null();
        m.insert("ok".into(), json!(true));
        m.insert("found".into(), json!(ctx.archive_exists));
        m.insert("sections".into(), Value::Array(items_json));
        m.insert("evidence".into(), Value::Array(evidences));
        m.insert("truncated".into(), json!(has_more));
        m.insert("next_cursor".into(), next_cursor_val);
        m.insert(
            "note".into(),
            if ctx.archive_exists {
                Value::Null
            } else {
                json!(TRACE_NOT_FOUND_NOTE)
            },
        );
        Value::Object(m)
    };

    let mut kept = slices;
    loop {
        let v = build_page(&kept, None);
        if pretty_chars(&v) <= MAX_TOTAL_PRETTY_CHARS {
            return Ok(v);
        }
        if kept.len() > 1 {
            kept.pop();
            continue;
        }
        if kept.is_empty() {
            return Ok(v);
        }
        let s = kept[0].clone();
        let max_keep = s.end_co - s.start_co;
        let best_n = binary_search_fit(max_keep, |n| {
            if n == 0 {
                return false;
            }
            pretty_chars(&build_page(&kept, Some(s.start_co + n))) <= MAX_TOTAL_PRETTY_CHARS
        });
        debug_assert!(
            best_n >= 1,
            "single slice must fit >=1 char under 20000 pretty cap"
        );
        if best_n == 0 {
            return Ok(build_page(&[], None));
        }
        let final_v = build_page(&kept, Some(s.start_co + best_n));
        debug_assert!(pretty_chars(&final_v) <= MAX_TOTAL_PRETTY_CHARS);
        return Ok(final_v);
    }
}
