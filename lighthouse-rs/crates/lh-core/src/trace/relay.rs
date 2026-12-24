use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::archive::HISTORY_LOG_FILENAME;
use crate::error::{Error, Result};
use crate::paths::{HANDOFF_FILENAME, Paths, resolve_path};
use crate::state_v4::canonical_json_sha256;
use crate::time_util::file_mtime_ms;

use super::{
    TRACE_NOT_FOUND_NOTE,
    common::{
        MAX_TOTAL_PRETTY_CHARS, MAX_TRACE_STATE_PATH_CHARS, apply_rejection_common, base_envelope,
        binary_search_fit, budget_take_prefix, char_prefix, fit_rejection_size,
        parse_max_chars_arg, parse_max_items_arg, parse_time_value_ms, pretty_chars,
        read_file_prefix_capped, read_state_json_value,
    },
    cursor::{
        check_cursor_sig, cursor_u64_field, extract_cursor_arg, filters_hash, make_cursor_value,
    },
    read_trace_enabled,
};

const TOOL_NAME: &str = "trace_relay";
pub const MAX_RELAY_DIR_ENTRIES: usize = 10_000;
pub const MAX_RELAY_RAW_ENTRIES: usize = 20_000;
pub const MAX_RELAY_ITEM_READ_BYTES: u64 = 256 * 1024;
pub const RELAY_EXCERPT_INIT_CHARS: usize = 2000;

struct RelayCandidate {
    source_kind: &'static str,
    path: PathBuf,
    path_str: String,
    size: u64,
    mtime_ms: i64,
    audit_only: bool,
}

struct RelayItemCand {
    item: Value,
    excerpt_prefix_text: String,
    prefix_chars: usize,
    size: u64,
    bytes_read: usize,
}

fn zero_source_counts() -> Value {
    json!({"handoff_prompt": 0, "relay_record": 0, "history_log": 0})
}

struct RelayOutputCtx {
    goal_id: Option<String>,
    project_root: Option<String>,
    applied_max_items: u64,
    max_items_clamped: bool,
    applied_max_chars: u64,
    max_chars_clamped: bool,
}

impl RelayOutputCtx {
    fn base_map(&self) -> Map<String, Value> {
        let mut m = base_envelope(
            TOOL_NAME,
            "relay",
            self.applied_max_chars,
            self.max_chars_clamped,
        );
        m.insert("applied_max_items".into(), json!(self.applied_max_items));
        m.insert("max_items_clamped".into(), json!(self.max_items_clamped));
        m.insert("goal_id".into(), json!(self.goal_id));
        m.insert("project_root".into(), json!(self.project_root));
        m.insert("items".into(), Value::Array(Vec::new()));
        m.insert("total".into(), json!(0));
        m.insert("source_counts".into(), zero_source_counts());
        m.insert("directory_capped".into(), json!(false));
        m
    }

    fn reject(&self, reason: &str) -> Value {
        let mut m = self.base_map();
        apply_rejection_common(&mut m, reason);
        let mut v = fit_rejection_size(Value::Object(m));
        if pretty_chars(&v) > 2000 {
            if let Some(obj) = v.as_object_mut() {
                obj.insert("project_root".into(), Value::Null);
            }
            v = fit_rejection_size(v);
        }
        v
    }
}

fn declared_goal_from_prefix(buf: &[u8], source_kind: &str) -> Option<String> {
    if source_kind == "history_log" {
        return None;
    }
    let head = &buf[..buf.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    for line in text.lines() {
        for marker in ["目标ID：", "目标ID:"] {
            if let Some(pos) = line.find(marker) {
                let rest = line[pos + marker.len()..].trim();
                let tok = rest.split_whitespace().next().unwrap_or("");
                if !tok.is_empty() {
                    return Some(tok.to_string());
                }
            }
        }
    }
    None
}

fn read_item_cand(cand: &RelayCandidate) -> RelayItemCand {
    let buf = read_file_prefix_capped(&cand.path, MAX_RELAY_ITEM_READ_BYTES).unwrap_or_default();
    let bytes_read = buf.len();
    let text = String::from_utf8_lossy(&buf);
    let prefix_chars = text.chars().count();
    let excerpt_full: String = text.chars().take(RELAY_EXCERPT_INIT_CHARS).collect();
    let excerpt_chars = excerpt_full.chars().count();
    let excerpt_truncated = excerpt_chars < prefix_chars || cand.size > bytes_read as u64;
    let declared = declared_goal_from_prefix(&buf, cand.source_kind);
    let evidence = format!("{}:1", cand.path_str);
    let item = json!({
        "source_kind": cand.source_kind,
        "path": cand.path_str,
        "size": cand.size,
        "mtime_ms": cand.mtime_ms,
        "audit_only": cand.audit_only,
        "goal_id": declared,
        "excerpt": excerpt_full,
        "excerpt_chars": excerpt_chars,
        "excerpt_truncated": excerpt_truncated,
        "evidence": evidence,
    });
    RelayItemCand {
        item,
        excerpt_prefix_text: excerpt_full,
        prefix_chars,
        size: cand.size,
        bytes_read,
    }
}

fn relay_item_with_take(c: &RelayItemCand, take: usize) -> Value {
    let excerpt = char_prefix(&c.excerpt_prefix_text, take);
    let excerpt_chars = excerpt.chars().count();
    let excerpt_truncated = excerpt_chars < c.prefix_chars || c.size > c.bytes_read as u64;
    let mut item = c.item.clone();
    if let Some(obj) = item.as_object_mut() {
        obj.insert("excerpt".into(), json!(excerpt));
        obj.insert("excerpt_chars".into(), json!(excerpt_chars));
        obj.insert("excerpt_truncated".into(), json!(excerpt_truncated));
    }
    item
}

fn collect_candidates(project_root: &Path) -> (Vec<RelayCandidate>, bool) {
    let mut out = Vec::new();
    let mut directory_capped = false;

    let handoff = project_root.join(HANDOFF_FILENAME);
    if let Ok(meta) = std::fs::metadata(&handoff)
        && meta.is_file()
    {
        let path_str = handoff.to_string_lossy().to_string();
        out.push(RelayCandidate {
            source_kind: "handoff_prompt",
            path: handoff,
            path_str,
            size: meta.len(),
            mtime_ms: file_mtime_ms(&meta).unwrap_or(0),
            audit_only: false,
        });
    }

    let relay_dir = project_root.join(".lighthouse").join("relay");
    if let Ok(rd) = std::fs::read_dir(&relay_dir) {
        let mut raw_seen = 0usize;
        let mut md_count = 0usize;
        for entry_res in rd.take(MAX_RELAY_RAW_ENTRIES + 1) {
            raw_seen += 1;
            if raw_seen > MAX_RELAY_RAW_ENTRIES {
                directory_capped = true;
                break;
            }
            let Ok(entry) = entry_res else {
                continue;
            };
            let p = entry.path();
            let is_md = p
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("md"))
                .unwrap_or(false);
            if !is_md {
                continue;
            }
            let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
            if !is_file {
                continue;
            }
            if let Ok(meta) = std::fs::metadata(&p) {
                if md_count >= MAX_RELAY_DIR_ENTRIES {
                    directory_capped = true;
                    break;
                }
                let path_str = p.to_string_lossy().to_string();
                out.push(RelayCandidate {
                    source_kind: "relay_record",
                    path: p,
                    path_str,
                    size: meta.len(),
                    mtime_ms: file_mtime_ms(&meta).unwrap_or(0),
                    audit_only: true,
                });
                md_count += 1;
            }
        }
    }

    let history = project_root.join(HISTORY_LOG_FILENAME);
    if let Ok(meta) = std::fs::metadata(&history)
        && meta.is_file()
    {
        let path_str = history.to_string_lossy().to_string();
        out.push(RelayCandidate {
            source_kind: "history_log",
            path: history,
            path_str,
            size: meta.len(),
            mtime_ms: file_mtime_ms(&meta).unwrap_or(0),
            audit_only: false,
        });
    }

    (out, directory_capped)
}

fn candidates_sig(cands: &[RelayCandidate]) -> String {
    let mut rows: Vec<(String, u64, i64)> = cands
        .iter()
        .map(|c| (c.path_str.clone(), c.size, c.mtime_ms))
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let arr: Vec<Value> = rows.into_iter().map(|(p, s, m)| json!([p, s, m])).collect();
    canonical_json_sha256(&Value::Array(arr))
}

pub fn tool_trace_relay(paths: &Paths, args: &Value) -> Result<Value> {
    if !read_trace_enabled(paths) {
        return Err(Error::new(format!("未知工具：{TOOL_NAME}")));
    }
    let mi = parse_max_items_arg(args);
    let (applied_mi, mi_clamped) = mi.as_ref().copied().unwrap_or((50, false));
    let mc = parse_max_chars_arg(args);
    let (applied_mc, mc_clamped) = mc.as_ref().copied().unwrap_or((8000, false));
    let mut ctx = RelayOutputCtx {
        goal_id: None,
        project_root: None,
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

    let since_ms: Option<i64> = match args.get("since") {
        None | Some(Value::Null) => None,
        Some(v) => match parse_time_value_ms(v) {
            Some(ms) => Some(ms),
            None => {
                return Ok(ctx.reject(
                    "since 参数无效：须为有限 epoch 毫秒数值或 YYYY-MM-DD / YYYY-MM-DDTHH:MM:SS(.sss)?Z 字符串",
                ));
            }
        },
    };

    let f_hash = filters_hash(&json!({
        "tool": TOOL_NAME,
        "goal_id": goal_id,
        "since": since_ms,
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
            return Ok(ctx.reject("cursor 失效：目标源状态与游标不一致"));
        }
        let mut m = ctx.base_map();
        m.insert("ok".into(), json!(true));
        m.insert("found".into(), json!(false));
        m.insert("note".into(), json!(TRACE_NOT_FOUND_NOTE));
        return Ok(Value::Object(m));
    };

    let Some(pr_raw) = goal
        .get("project_root")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(ctx.reject("目标记录缺少 project_root，无法定位接力目录"));
    };
    if pr_raw.chars().count() > MAX_TRACE_STATE_PATH_CHARS {
        return Ok(ctx.reject("目标 project_root 字符串超过 4096 字符上限"));
    }
    let pr_path = resolve_path(pr_raw);
    let project_root_str = pr_path.to_string_lossy().to_string();
    if project_root_str.chars().count() > MAX_TRACE_STATE_PATH_CHARS {
        return Ok(ctx.reject("目标 project_root 解析结果超过 4096 字符上限"));
    }
    ctx.project_root = Some(project_root_str);

    let (cands, directory_capped) = collect_candidates(&pr_path);
    let sig = candidates_sig(&cands);
    if let Err(e) = check_cursor_sig(&cursor, &sig) {
        return Ok(ctx.reject(&e));
    }

    let mut filtered: Vec<&RelayCandidate> = cands
        .iter()
        .filter(|c| match since_ms {
            Some(s) => c.mtime_ms >= s,
            None => true,
        })
        .collect();
    filtered.sort_by(|a, b| {
        b.mtime_ms
            .cmp(&a.mtime_ms)
            .then_with(|| a.path_str.cmp(&b.path_str))
    });

    let len = filtered.len();
    let mut counts_hp = 0usize;
    let mut counts_rr = 0usize;
    let mut counts_hl = 0usize;
    for c in &filtered {
        match c.source_kind {
            "handoff_prompt" => counts_hp += 1,
            "relay_record" => counts_rr += 1,
            "history_log" => counts_hl += 1,
            _ => {}
        }
    }
    let source_counts = json!({
        "handoff_prompt": counts_hp,
        "relay_record": counts_rr,
        "history_log": counts_hl,
    });

    let start_idx = if let Some(c) = &cursor {
        let idx_u = match cursor_u64_field(c, "idx") {
            Ok(v) => v,
            Err(e) => return Ok(ctx.reject(&e)),
        };
        if idx_u >= len as u64 {
            return Ok(ctx.reject("cursor 无效：分页下标超出候选总数或不在有效下一页位置"));
        }
        idx_u as usize
    } else {
        0
    };

    let mut page_cands: Vec<RelayItemCand> = Vec::new();
    let mut idx = start_idx;
    while idx < len && page_cands.len() < applied_mi as usize {
        page_cands.push(read_item_cand(filtered[idx]));
        idx += 1;
    }
    let lengths: Vec<usize> = page_cands
        .iter()
        .map(|c| c.excerpt_prefix_text.chars().count())
        .collect();

    let build_page = |takes: &[usize]| -> Value {
        let mut m = ctx.base_map();
        let mut arr = Vec::with_capacity(takes.len());
        let mut ev = Vec::with_capacity(takes.len());
        for (i, &t) in takes.iter().enumerate() {
            let item = relay_item_with_take(&page_cands[i], t);
            if let Some(e) = item.get("evidence") {
                ev.push(e.clone());
            }
            arr.push(item);
        }
        let found = !arr.is_empty();
        let next_idx = start_idx + arr.len();
        let raw_has_more = next_idx < len;
        let next_cursor_val = if raw_has_more {
            make_cursor_value(TOOL_NAME, &f_hash, &sig, json!({"idx": next_idx}))
        } else {
            Value::Null
        };
        let has_more = !next_cursor_val.is_null();
        m.insert("ok".into(), json!(true));
        m.insert("found".into(), json!(found));
        m.insert("items".into(), Value::Array(arr));
        m.insert("total".into(), json!(len));
        m.insert("source_counts".into(), source_counts.clone());
        m.insert("directory_capped".into(), json!(directory_capped));
        m.insert("evidence".into(), Value::Array(ev));
        m.insert("truncated".into(), json!(has_more));
        m.insert("next_cursor".into(), next_cursor_val);
        m.insert(
            "note".into(),
            if found {
                Value::Null
            } else {
                json!(TRACE_NOT_FOUND_NOTE)
            },
        );
        Value::Object(m)
    };

    let mut takes = budget_take_prefix(&lengths, applied_mc as usize);
    loop {
        let v = build_page(&takes);
        if pretty_chars(&v) <= MAX_TOTAL_PRETTY_CHARS {
            return Ok(v);
        }
        if takes.len() > 1 {
            let keep_n = takes.len() - 1;
            takes = budget_take_prefix(&lengths[..keep_n], applied_mc as usize);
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
