use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufReader, Read};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::paths::Paths;
use crate::state_v4::canonical_json_sha256;
use crate::time_util::file_mtime_ms;

use super::{
    TRACE_NOT_FOUND_NOTE,
    common::{
        MAX_TOTAL_PRETTY_CHARS, apply_rejection_common, base_envelope, fit_rejection_size,
        parse_max_chars_arg, pretty_chars,
    },
    cursor::{
        check_cursor_sig, cursor_u64_field, extract_cursor_arg, filters_hash, make_cursor_value,
    },
    read_trace_enabled,
};

const TOOL_NAME: &str = "trace_artifacts";
pub const MAX_ARTIFACT_PATHS: usize = 200;
pub const MAX_ARTIFACT_PATH_CHARS: usize = 4096;
const PLACEHOLDER_SHA256: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Copy)]
struct StatInfo {
    exists: bool,
    is_file: bool,
    is_dir: bool,
    size: Option<u64>,
    mtime: Option<i64>,
}

fn stat_of(p: &str) -> StatInfo {
    match std::fs::metadata(p) {
        Ok(m) => {
            let is_file = m.is_file();
            StatInfo {
                exists: true,
                is_file,
                is_dir: m.is_dir(),
                size: if is_file { Some(m.len()) } else { None },
                mtime: file_mtime_ms(&m),
            }
        }
        Err(_) => StatInfo {
            exists: false,
            is_file: false,
            is_dir: false,
            size: None,
            mtime: None,
        },
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn stream_sha256_hex(path: &str) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hex_lower(&hasher.finalize()))
}

fn size_mtime_pair(p: &str) -> Option<(u64, Option<i64>)> {
    std::fs::metadata(p)
        .ok()
        .map(|m| (m.len(), file_mtime_ms(&m)))
}

fn compute_sha256_stable(path: &str) -> (Value, Value) {
    for _ in 0..2 {
        let before = size_mtime_pair(path);
        let digest = stream_sha256_hex(path);
        let after = size_mtime_pair(path);
        if let (Some(b), Some(a)) = (before, after)
            && b == a
        {
            return match digest {
                Some(h) => (json!(h), json!(true)),
                None => (Value::Null, json!(false)),
            };
        }
    }
    (Value::Null, json!(false))
}

struct ArtOutputCtx {
    applied_max_chars: u64,
    max_chars_clamped: bool,
}

impl ArtOutputCtx {
    fn base_map(&self) -> Map<String, Value> {
        let mut m = base_envelope(
            TOOL_NAME,
            "artifacts",
            self.applied_max_chars,
            self.max_chars_clamped,
        );
        m.insert("executed".into(), json!(false));
        m.insert("items".into(), Value::Array(Vec::new()));
        m.insert("total".into(), json!(0));
        m.insert("total_existing".into(), json!(0));
        m
    }

    fn reject(&self, reason: &str) -> Value {
        let mut m = self.base_map();
        apply_rejection_common(&mut m, reason);
        m.insert("executed".into(), json!(false));
        fit_rejection_size(Value::Object(m))
    }
}

pub fn tool_trace_artifacts(paths: &Paths, args: &Value) -> Result<Value> {
    if !read_trace_enabled(paths) {
        return Err(Error::new(format!("未知工具：{TOOL_NAME}")));
    }
    let mc = parse_max_chars_arg(args);
    let (applied_mc, mc_clamped) = mc.as_ref().copied().unwrap_or((8000, false));
    let ctx = ArtOutputCtx {
        applied_max_chars: applied_mc,
        max_chars_clamped: mc_clamped,
    };

    let Some(paths_arr) = args.get("paths").and_then(Value::as_array) else {
        return Ok(ctx.reject("paths 必须是字符串数组"));
    };
    if paths_arr.len() > MAX_ARTIFACT_PATHS {
        return Ok(ctx.reject("paths 条目数超过硬上限 200，本次拒绝执行核验"));
    }
    let with_sha256 = match args.get("with_sha256") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Ok(ctx.reject("with_sha256 必须是布尔值")),
    };

    let mut paths_vec: Vec<String> = Vec::with_capacity(paths_arr.len());
    for (i, item) in paths_arr.iter().enumerate() {
        let Some(s) = item.as_str() else {
            return Ok(ctx.reject(&format!("paths[{i}] 必须是字符串，本次未执行")));
        };
        if s.trim().is_empty() {
            return Ok(ctx.reject(&format!("paths[{i}] 为空或全空白字符串，本次未执行")));
        }
        if s.chars().count() > MAX_ARTIFACT_PATH_CHARS {
            return Ok(ctx.reject(&format!("paths[{i}] 长度超过 4096 字符，本次未执行")));
        }
        if s.contains('\0') {
            return Ok(ctx.reject(&format!("paths[{i}] 含 NUL 字符，本次未执行")));
        }
        paths_vec.push(s.to_string());
    }

    if let Err(e) = mc {
        return Ok(ctx.reject(&e));
    }

    let f_hash = filters_hash(&json!({
        "tool": TOOL_NAME,
        "paths": paths_vec,
        "with_sha256": with_sha256,
    }));
    let cursor = match extract_cursor_arg(args, TOOL_NAME, &f_hash) {
        Ok(c) => c,
        Err(e) => return Ok(ctx.reject(&e)),
    };

    let stats: Vec<StatInfo> = paths_vec.iter().map(|p| stat_of(p)).collect();
    let sig_rows: Vec<Value> = stats
        .iter()
        .map(|s| json!([s.exists, s.is_file, s.size, s.mtime]))
        .collect();
    let sig = canonical_json_sha256(&Value::Array(sig_rows));
    if let Err(e) = check_cursor_sig(&cursor, &sig) {
        return Ok(ctx.reject(&e));
    }

    let total = paths_vec.len();
    let start_idx = if let Some(c) = &cursor {
        let idx_u = match cursor_u64_field(c, "idx") {
            Ok(v) => v,
            Err(e) => return Ok(ctx.reject(&e)),
        };
        if idx_u >= total as u64 {
            return Ok(ctx.reject("cursor 无效：paths 分页下标越界或不在有效下一页位置"));
        }
        idx_u as usize
    } else {
        0
    };

    let total_existing = stats.iter().filter(|s| s.exists).count();

    let mut kept_count = 0usize;
    if start_idx < total {
        kept_count = 1;
        let mut acc_path_chars = paths_vec[start_idx].chars().count();
        for next_p in paths_vec.iter().take(total).skip(start_idx + 1) {
            let pl = next_p.chars().count();
            if acc_path_chars + pl <= applied_mc as usize {
                acc_path_chars += pl;
                kept_count += 1;
            } else {
                break;
            }
        }
    }

    let build_artifacts_page = |count: usize, use_placeholder_sha: bool| -> Value {
        let mut m = ctx.base_map();
        let mut arr = Vec::with_capacity(count);
        let mut ev = Vec::with_capacity(count);
        for pos in 0..count {
            let idx = start_idx + pos;
            let p = &paths_vec[idx];
            let st = stats[idx];
            let (sha_val, sha_stable) = if with_sha256 && st.is_file {
                if use_placeholder_sha {
                    (json!(PLACEHOLDER_SHA256), json!(true))
                } else {
                    compute_sha256_stable(p)
                }
            } else {
                (Value::Null, Value::Null)
            };
            let evidence = format!("$.items[{pos}]");
            let item = json!({
                "path": p,
                "exists": st.exists,
                "found": st.exists,
                "is_file": st.is_file,
                "is_dir": st.is_dir,
                "size": st.size,
                "mtime": st.mtime,
                "sha256": sha_val,
                "sha256_stable": sha_stable,
                "evidence": evidence,
            });
            if let Some(e) = item.get("evidence") {
                ev.push(e.clone());
            }
            arr.push(item);
        }
        let next_idx = start_idx + arr.len();
        let raw_has_more = next_idx < total;
        let next_cursor_val = if raw_has_more {
            make_cursor_value(TOOL_NAME, &f_hash, &sig, json!({"idx": next_idx}))
        } else {
            Value::Null
        };
        let has_more = !next_cursor_val.is_null();
        m.insert("ok".into(), json!(true));
        m.insert("executed".into(), json!(true));
        m.insert("found".into(), json!(total_existing > 0));
        m.insert("total".into(), json!(total));
        m.insert("total_existing".into(), json!(total_existing));
        m.insert("items".into(), Value::Array(arr));
        m.insert("evidence".into(), Value::Array(ev));
        m.insert("truncated".into(), json!(has_more));
        m.insert("next_cursor".into(), next_cursor_val);
        m.insert(
            "note".into(),
            if total_existing > 0 {
                Value::Null
            } else {
                json!(TRACE_NOT_FOUND_NOTE)
            },
        );
        Value::Object(m)
    };

    loop {
        let v_ph = build_artifacts_page(kept_count, true);
        if pretty_chars(&v_ph) <= MAX_TOTAL_PRETTY_CHARS || kept_count <= 1 {
            break;
        }
        kept_count -= 1;
    }

    let final_v = build_artifacts_page(kept_count, false);
    debug_assert!(pretty_chars(&final_v) <= MAX_TOTAL_PRETTY_CHARS);
    Ok(final_v)
}
