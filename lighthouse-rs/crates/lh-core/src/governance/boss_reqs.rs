//! Boss requirement ledger (`boss_reqs`): mechanical wire extraction reusing `quote_verify`'s public
//! extractor, per-session byte-offset incremental scanning with half-line protection, goal-scoped
//! cross-window ledger persistence, read-only merged views, unified open-item predicates, compact
//! UPS/steer templates + throttle plan, and main-session transactional `requirement_updates` commit.
//! Zero NL classification: plugin only extracts/classifies provenance mechanically; model declares
//! semantic disposition with structured reason/acceptance/evidence audited on disk.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::caller::{
    CallerMatcher, assert_main_caller, commit_caller_proof_in_lock, provenance_view_for,
};
use crate::error::{Error, Result};
use crate::lock::{UpdateOptions, update_state_try};
use crate::paths::Paths;
use crate::quote_verify::{
    EXCLUDED_USER_TEXT_PREFIXES, extract_real_user_text, origin_is_lighthouse_guard,
};
use crate::state::{State, load_state};
use crate::state_v4::sha256_hex;
use crate::subagents::list_agent_wires;
use crate::time_util::now_ms;
use crate::tools::support::resolve_target_session;

use super::scope_state::{INDUCTION_FIELDS, read_induction_obj, write_induction_obj};
use super::{session_project_root, write_audit_file};

pub const BOSS_REQ_DISPOSITIONS: [&str; 5] =
    ["unreviewed", "task", "answered", "excluded", "await_user"];
pub const BOSS_REQ_UPDATE_DISPOSITIONS: [&str; 4] = ["task", "answered", "excluded", "await_user"];

const OFFSET_KEY: &str = "boss_req_wire_offset";
pub const BOSS_REQ_COMPACT_PENDING_KEY: &str = "boss_req_compact_pending";
const WIRE_SCAN_MAX_BYTES_PER_CALL: u64 = 16 * 1024 * 1024;
const BOSS_REQ_SOFT_CAP: usize = 400;
const STEER_SAME_HASH_INTERVAL_MS: i64 = 120_000;
const STEER_FAILURE_BACKOFF_MS: i64 = 30_000;

const REQ_UPDATE_KEYS: [&str; 8] = [
    "req_id",
    "disposition",
    "plan_ref",
    "acceptance",
    "reason",
    "done",
    "evidence_paths",
    "evidence_summary",
];
const INDUCTION_CARD_ARRAY_KEYS: [&str; 7] = [
    "verbatim_items",
    "explicit_constraints",
    "inferred",
    "missing",
    "tasks",
    "excluded",
    "dedupe_map",
];

/// Single-source requirement extraction reusing `quote_verify` private filter logic through its
/// public `extract_real_user_text` (on a clone with display fields stripped, `extract_real_user_text`
/// executes its exact private `non_hook_input_join` = input channel with per-block hook/skill/prefix
/// cleaning, equivalent to `extract_input_channel_text`).
/// - `origin.kind == "user"`: prefers full non-hook input text, falls back to display-priority text.
/// - `origin.kind == "skill_activation"`: uses `extract_real_user_text` (excludes `model-tool`).
/// - Any other origin (`system_trigger`/`steer`/etc.) or non `turn.prompt`/`turn.steer` type: `None`.
pub fn extract_requirement_user_text(ev: &Value) -> Option<String> {
    let ty = ev.get("type").and_then(Value::as_str)?;
    if ty != "turn.prompt" && ty != "turn.steer" {
        return None;
    }
    let kind = ev.pointer("/origin/kind").and_then(Value::as_str)?;
    let raw = match kind {
        "user" => {
            let mut clone = ev.clone();
            if let Some(origin) = clone.get_mut("origin").and_then(Value::as_object_mut) {
                origin.remove("display_text");
                origin.remove("clientMetadata");
            }
            extract_real_user_text(&clone).or_else(|| extract_real_user_text(ev))
        }
        "skill_activation" => extract_real_user_text(ev),
        _ => None,
    }?;
    let t = raw.trim();
    if t.is_empty()
        || origin_is_lighthouse_guard(ev)
        || EXCLUDED_USER_TEXT_PREFIXES.iter().any(|p| t.starts_with(p))
        || t.starts_with("<skill-loaded")
        || t.starts_with("<kimi-skill-loaded")
        || t.starts_with("【灯塔风险状态")
        || t.starts_with("【灯塔老板需求账本")
    {
        return None;
    }
    Some(t.to_string())
}

pub fn is_unreviewed(entry: &Value) -> bool {
    entry.get("disposition").and_then(Value::as_str) == Some("unreviewed")
}

pub fn is_open_task(entry: &Value) -> bool {
    entry.get("disposition").and_then(Value::as_str) == Some("task")
        && !entry.get("done").and_then(Value::as_bool).unwrap_or(false)
}

pub fn is_awaiting_user(entry: &Value) -> bool {
    entry.get("disposition").and_then(Value::as_str) == Some("await_user")
}

fn is_terminal_closed(entry: &Value) -> bool {
    matches!(
        entry.get("disposition").and_then(Value::as_str),
        Some("answered" | "excluded")
    ) || entry.get("done").and_then(Value::as_bool).unwrap_or(false)
}

fn seq_of(e: &Value) -> u64 {
    e.get("seq").and_then(Value::as_u64).unwrap_or(0)
}

fn req_id_of(e: &Value) -> &str {
    e.get("req_id").and_then(Value::as_str).unwrap_or("")
}

fn preview_of_entry(e: &Value) -> &str {
    e.get("preview").and_then(Value::as_str).unwrap_or("")
}

fn sort_entries(mut v: Vec<Value>) -> Vec<Value> {
    v.sort_by(|a, b| {
        seq_of(a)
            .cmp(&seq_of(b))
            .then_with(|| req_id_of(a).cmp(req_id_of(b)))
    });
    v
}

fn entries_from_map(map: &Map<String, Value>) -> Vec<Value> {
    sort_entries(map.values().cloned().collect())
}

fn filter_sorted(entries: &[Value], pred: fn(&Value) -> bool) -> Vec<Value> {
    sort_entries(entries.iter().filter(|e| pred(e)).cloned().collect())
}

pub fn unreviewed_entries(entries: &[Value]) -> Vec<Value> {
    filter_sorted(entries, is_unreviewed)
}

pub fn open_task_entries(entries: &[Value]) -> Vec<Value> {
    filter_sorted(entries, is_open_task)
}

pub fn awaiting_user_entries(entries: &[Value]) -> Vec<Value> {
    filter_sorted(entries, is_awaiting_user)
}

pub fn stored_boss_reqs_entries(state: &State, goal_id: &str) -> Vec<Value> {
    state
        .goals
        .get(goal_id)
        .and_then(|g| g.get("boss_reqs"))
        .and_then(Value::as_object)
        .map(entries_from_map)
        .unwrap_or_default()
}

fn chars_prefix(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn preview_text(text: &str) -> String {
    let norm = text.split_whitespace().collect::<Vec<&str>>().join(" ");
    if norm.chars().count() > 100 {
        let mut p: String = norm.chars().take(100).collect();
        p.push('…');
        p
    } else {
        norm
    }
}

fn safe_goal_stem(goal_id: &str) -> String {
    let s: String = goal_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "_".to_string() } else { s }
}

fn canonical_path_string(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").unwrap_or(&s).to_string()
}

#[derive(Debug, Clone)]
pub struct BossReqCandidate {
    pub turn_key: String,
    pub preview: String,
    pub text_sha256: String,
    pub text_chars: usize,
}

#[derive(Debug, Clone)]
pub struct BossReqWireScan {
    pub candidates: Vec<BossReqCandidate>,
    pub next_offset: u64,
    pub scan_capped: bool,
}

fn main_wire_path(paths: &Paths, session_id: &str) -> Option<PathBuf> {
    list_agent_wires(paths, session_id)
        .into_iter()
        .find(|w| w.agent_id == "main")
        .map(|w| w.wire)
}

/// Incremental main-wire scan from byte `offset`:
/// - missing file: no items, `next_offset = 0`.
/// - `offset > file_len` (truncation/rotation): rescan from 0 (caller dedups by `turn_key`).
/// - only complete `\n`-terminated lines are parsed; trailing half-line is never crossed.
/// - bad JSON lines are skipped without advancing rollback (`next_offset` still advances past them).
/// - single call byte cap 16 MiB (`scan_capped = true` when unread bytes remain).
pub fn scan_main_wire_increment(paths: &Paths, session_id: &str, offset: u64) -> BossReqWireScan {
    let empty = |next_offset: u64, capped: bool| BossReqWireScan {
        candidates: Vec::new(),
        next_offset,
        scan_capped: capped,
    };
    let Some(wire) = main_wire_path(paths, session_id) else {
        return empty(0, false);
    };
    let Ok(mut f) = File::open(&wire) else {
        return empty(0, false);
    };
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start_offset = if offset > file_len { 0 } else { offset };
    let avail = file_len.saturating_sub(start_offset);
    let to_read = avail.min(WIRE_SCAN_MAX_BYTES_PER_CALL);
    if to_read == 0 {
        return empty(start_offset, false);
    }
    if f.seek(SeekFrom::Start(start_offset)).is_err() {
        return empty(start_offset, false);
    }
    let mut buf = Vec::with_capacity(to_read as usize);
    if (&mut f).take(to_read).read_to_end(&mut buf).is_err() {
        return empty(start_offset, false);
    }
    let Some(last_nl) = buf.iter().rposition(|b| *b == b'\n') else {
        return empty(start_offset, avail > to_read);
    };
    let complete_len = last_nl + 1;
    let next_offset = start_offset + complete_len as u64;
    let scan_capped = next_offset < file_len;

    let mut candidates = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut rel_pos = 0usize;
    for part in buf[..complete_len].split_inclusive(|b| *b == b'\n') {
        let line_start = start_offset + rel_pos as u64;
        rel_pos += part.len();
        let line_bytes = &part[..part.len() - 1];
        if line_bytes.is_empty() {
            continue;
        }
        let Ok(line_str) = std::str::from_utf8(line_bytes) else {
            continue;
        };
        if !line_str.contains("\"turn.prompt\"") && !line_str.contains("\"turn.steer\"") {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Value>(line_str) else {
            continue;
        };
        let Some(text) = extract_requirement_user_text(&ev) else {
            continue;
        };
        let line_hash = sha256_hex(line_bytes);
        let turn_key = format!("{}-{}", line_start, &line_hash[..16]);
        if !seen_keys.insert(turn_key.clone()) {
            continue;
        }
        candidates.push(BossReqCandidate {
            turn_key,
            preview: preview_text(&text),
            text_sha256: sha256_hex(text.as_bytes()),
            text_chars: text.chars().count(),
        });
    }

    BossReqWireScan {
        candidates,
        next_offset,
        scan_capped,
    }
}

fn session_offset(state: &State, session_id: &str) -> u64 {
    state
        .sessions
        .get(session_id)
        .and_then(|s| s.extra.get(OFFSET_KEY))
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|n| n as u64)))
        .unwrap_or(0)
}

fn evict_closed_overflow(
    map: &Map<String, Value>,
    goal_id: &str,
    project_root: Option<&Path>,
) -> Result<Map<String, Value>> {
    if map.len() <= BOSS_REQ_SOFT_CAP {
        return Ok(map.clone());
    }
    let excess = map.len() - BOSS_REQ_SOFT_CAP;
    let mut closed: Vec<&Value> = map.values().filter(|e| is_terminal_closed(e)).collect();
    closed.sort_by_key(|e| seq_of(e));
    let to_evict: Vec<String> = closed
        .into_iter()
        .take(excess)
        .map(|e| req_id_of(e).to_string())
        .collect();
    if to_evict.is_empty() {
        return Ok(map.clone());
    }
    let root = project_root.ok_or_else(|| {
        Error::new("boss_reqs 闭环归档失败：无法确定项目根，未淘汰任何条目且 state 不变")
    })?;
    let dir = crate::paths::governance_dir(root);
    std::fs::create_dir_all(&dir).map_err(|e| {
        Error::new(format!(
            "boss_reqs 闭环归档失败：无法创建审计目录 {}（{e}），未淘汰且 state 不变",
            dir.display()
        ))
    })?;
    let archive_path = dir.join(format!(
        "boss-reqs-archive-{}.jsonl",
        safe_goal_stem(goal_id)
    ));
    let mut lines = Vec::new();
    for rid in &to_evict {
        if let Some(entry) = map.get(rid) {
            let text = serde_json::to_string(entry)
                .map_err(|e| Error::new(format!("boss_reqs 归档序列化失败：{e}")))?;
            lines.extend_from_slice(text.as_bytes());
            lines.push(b'\n');
        }
    }
    let mut handle = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&archive_path)
        .map_err(|e| {
            Error::new(format!(
                "boss_reqs 闭环归档失败：无法打开 {}（{e}），未淘汰且 state 不变",
                archive_path.display()
            ))
        })?;
    handle.write_all(&lines).map_err(|e| {
        Error::new(format!(
            "boss_reqs 闭环归档失败：写入 {} 失败（{e}），未淘汰且 state 不变",
            archive_path.display()
        ))
    })?;

    let mut out = map.clone();
    for rid in to_evict {
        out.remove(&rid);
    }
    Ok(out)
}

fn merge_candidates_into_map(
    map: &mut Map<String, Value>,
    candidates: &[BossReqCandidate],
    session_id: &str,
    next_seq: &mut u64,
    now: i64,
) -> usize {
    let mut turn_keys: HashSet<String> = map
        .values()
        .filter_map(|e| {
            e.get("turn_key")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    let mut new_count = 0usize;
    for cand in candidates {
        if turn_keys.contains(&cand.turn_key) {
            continue;
        }
        let full = sha256_hex(format!("{session_id}:{}", cand.turn_key).as_bytes());
        let mut len = 12usize;
        let mut rid = format!("rq_{}", &full[..len]);
        while map
            .get(&rid)
            .and_then(|e| e.get("turn_key").and_then(Value::as_str))
            .is_some_and(|existing_tk| existing_tk != cand.turn_key)
        {
            len = (len + 4).min(full.len());
            rid = format!("rq_{}", &full[..len]);
        }
        let entry = json!({
            "req_id": rid,
            "turn_key": cand.turn_key,
            "source_session_id": session_id,
            "first_seen_at": now,
            "updated_at": now,
            "seq": *next_seq,
            "preview": cand.preview,
            "text_sha256": cand.text_sha256,
            "text_chars": cand.text_chars,
            "disposition": "unreviewed",
            "done": false,
            "plan_ref": "",
            "acceptance": [],
            "reason": "",
            "evidence_paths": [],
            "evidence_summary": "",
        });
        *next_seq = next_seq.saturating_add(1);
        turn_keys.insert(cand.turn_key.clone());
        map.insert(rid, entry);
        new_count += 1;
    }
    new_count
}

fn next_seq_for_goal(state: &State, goal_id: &str, map: &Map<String, Value>) -> u64 {
    let max_seq = map.values().map(seq_of).max().unwrap_or(0);
    let stored = state
        .goals
        .get(goal_id)
        .and_then(|g| g.get("boss_req_next_seq"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    stored.max(max_seq.saturating_add(1))
}

fn apply_merged_to_state(
    state: &mut State,
    session_id: &str,
    goal_id: &str,
    map: Map<String, Value>,
    next_seq: u64,
    next_offset: u64,
) {
    let g = state.goals.entry(goal_id.to_string()).or_default();
    if g.get("id").is_none() {
        g.fields
            .insert("id".into(), Value::String(goal_id.to_string()));
    }
    g.fields.insert("boss_reqs".into(), Value::Object(map));
    g.fields
        .insert("boss_req_next_seq".into(), Value::from(next_seq));
    if let Some(sess) = state.sessions.get_mut(session_id) {
        sess.set_extra(OFFSET_KEY, Value::from(next_offset));
    }
}

fn reconcile_inner(
    state: &mut State,
    paths: &Paths,
    session_id: &str,
    goal_id: &str,
    now: i64,
    persist_archive: bool,
) -> Result<usize> {
    if session_id.trim().is_empty() || goal_id.trim().is_empty() {
        return Ok(0);
    }
    if !state.sessions.contains_key(session_id) {
        return Ok(0);
    }
    let offset = session_offset(state, session_id);
    let scan = scan_main_wire_increment(paths, session_id, offset);
    let mut map = state
        .goals
        .get(goal_id)
        .and_then(|g| g.get("boss_reqs"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut next_seq = next_seq_for_goal(state, goal_id, &map);
    let new_count =
        merge_candidates_into_map(&mut map, &scan.candidates, session_id, &mut next_seq, now);
    let final_map = if persist_archive {
        let root = state
            .sessions
            .get(session_id)
            .and_then(|sess| session_project_root(paths, session_id, sess))
            .or_else(|| {
                state
                    .goals
                    .get(goal_id)
                    .and_then(|g| g.get("project_root"))
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
            });
        evict_closed_overflow(&map, goal_id, root.as_deref())?
    } else {
        map
    };
    apply_merged_to_state(
        state,
        session_id,
        goal_id,
        final_map,
        next_seq,
        scan.next_offset,
    );
    Ok(new_count)
}

/// Persistent incremental reconcile for `state` inside caller's state transaction (or direct caller
/// who saves `state`). Deduplicates by `turn_key`, never resets disposed entries, archives only
/// terminal closed overflow items with write-before-evict safety. Returns `new_count`.
pub fn reconcile_goal_boss_reqs_in_state(
    state: &mut State,
    paths: &Paths,
    session_id: &str,
    goal_id: &str,
    now: i64,
) -> Result<usize> {
    reconcile_inner(state, paths, session_id, goal_id, now, true)
}

/// Pure read-only merged view: scans newest wire delta on a temporary state clone (no archive IO, no
/// mutation of input `state`, zero disk writes) and returns all tracked entries sorted by `seq`.
pub fn boss_reqs_view(
    state: &State,
    paths: &Paths,
    session_id: &str,
    goal_id: &str,
    now: i64,
) -> Vec<Value> {
    let mut tmp = state.clone();
    let _ = reconcile_inner(&mut tmp, paths, session_id, goal_id, now, false);
    stored_boss_reqs_entries(&tmp, goal_id)
}

fn build_boss_ups_candidate(
    unrev: &[Value],
    open: &[Value],
    aw: &[Value],
    max_items: usize,
    prev_chars: usize,
    rich_tail: bool,
) -> String {
    let n = unrev.len().min(max_items);
    let listed: Vec<String> = unrev[..n]
        .iter()
        .map(|e| {
            format!(
                "[{}] {}",
                req_id_of(e),
                chars_prefix(preview_of_entry(e), prev_chars)
            )
        })
        .collect();
    let more = if unrev.len() > n {
        format!(" …另有 {} 条", unrev.len() - n)
    } else {
        String::new()
    };
    let mut s = format!(
        "【灯塔老板需求账本 · 非用户输入】以下老板真实输入尚未核实分类：{}{}。须在本回合结束前调用 record_task_induction（带 requirement_updates，附 session_id 及 schema 必填归纳空数组）逐条处置：需开发/动手标 disposition=task 并先把 [req_id] 写进目标档案『下一步』合适位置后填 plan_ref 与 acceptance；纯问答标 answered、不纳入开发标 excluded 并给非空 reason（汇报中说明未纳入项）；需老板拍板标 await_user 并写清问题。未处置将触发 Stop 核实闸。",
        listed.join("；"),
        more
    );
    if open.is_empty() && aw.is_empty() {
        return s;
    }
    if rich_tail {
        let tasks_part: Vec<String> = open
            .iter()
            .take(2)
            .map(|e| {
                let pr = chars_prefix(e.get("plan_ref").and_then(Value::as_str).unwrap_or(""), 16);
                format!(
                    "[{}] {}（{}）",
                    req_id_of(e),
                    pr,
                    chars_prefix(preview_of_entry(e), 24)
                )
            })
            .collect();
        let aw_part: Vec<String> = aw
            .iter()
            .take(2)
            .map(|e| {
                format!(
                    "[{}] {}",
                    req_id_of(e),
                    chars_prefix(preview_of_entry(e), 20)
                )
            })
            .collect();
        if !tasks_part.is_empty() {
            let more_tasks = if open.len() > 2 {
                format!("等 {} 项", open.len())
            } else {
                String::new()
            };
            let joined = tasks_part.join("、");
            s.push_str(&format!(" 当前未闭环 task：{joined}{more_tasks}。"));
        }
        if !aw_part.is_empty() {
            let more_aw = if aw.len() > 2 {
                format!("等 {} 项", aw.len())
            } else {
                String::new()
            };
            let joined_aw = aw_part.join("、");
            s.push_str(&format!(
                " 待老板拍板 await_user：{joined_aw}{more_aw}（见档案待拍板清单/get_context_status.boss_requirements）。"
            ));
        }
    } else if !open.is_empty() || !aw.is_empty() {
        s.push_str(&format!(
            " 当前另有未闭环 task {} 项、await_user {} 项，按目标档案『下一步』顺序继续推进（明细见 get_context_status.boss_requirements.open_items）。",
            open.len(),
            aw.len()
        ));
    }
    s
}

/// Single-line UPS reminder for `unreviewed` items (returns `None` when `unreviewed` is empty so
/// already-classified open tasks do not nag every turn). Always `<= 600` Unicode chars.
pub fn boss_reqs_ups_line(entries_view: &[Value], max_list: usize) -> Option<String> {
    let unrev = unreviewed_entries(entries_view);
    if unrev.is_empty() {
        return None;
    }
    let open = open_task_entries(entries_view);
    let aw = awaiting_user_entries(entries_view);
    let max_items = max_list.clamp(1, 6);
    let tiers = [
        (max_items, 36usize, true),
        (max_items.min(4), 24usize, true),
        (max_items.min(3), 20usize, false),
        (2, 16usize, false),
        (1, 12usize, false),
    ];
    for (m, pc, rich) in tiers {
        let s = build_boss_ups_candidate(&unrev, &open, &aw, m, pc, rich);
        if s.chars().count() <= 600 {
            return Some(s);
        }
    }
    let ids: String = unrev
        .iter()
        .take(6)
        .map(|e| format!("[{}]", req_id_of(e)))
        .collect::<Vec<_>>()
        .join(" ");
    Some(format!(
        "【灯塔老板需求账本 · 非用户输入】老板真实输入尚未核实分类（共 {} 条）：{ids}。本回合结束前用 record_task_induction(requirement_updates=...) 逐条处置为 task/answered/excluded/await_user（reason/plan_ref/acceptance 按类必填，task 先把 [req_id] 写进档案『下一步』），未清零 Stop 首拦一次。",
        unrev.len()
    ))
}

fn open_all_items(entries_view: &[Value]) -> Vec<Value> {
    let mut all: Vec<Value> = entries_view
        .iter()
        .filter(|e| is_unreviewed(e) || is_open_task(e) || is_awaiting_user(e))
        .cloned()
        .collect();
    all = sort_entries(all);
    all
}

/// Compact replay summary (used by UPS fallback when `/steer` was unreachable). `None` when no
/// unclosed items remain. Always `<= 600` Unicode chars.
pub fn boss_reqs_compact_ups_line(entries_view: &[Value]) -> Option<String> {
    let open = open_all_items(entries_view);
    if open.is_empty() {
        return None;
    }
    let listed: Vec<String> = open
        .iter()
        .take(6)
        .map(|e| {
            format!(
                "[{}] {}（{}）",
                req_id_of(e),
                chars_prefix(preview_of_entry(e), 28),
                e.get("disposition").and_then(Value::as_str).unwrap_or("")
            )
        })
        .collect();
    let more = if open.len() > 6 {
        format!(" …另有 {} 项", open.len() - 6)
    } else {
        String::new()
    };
    Some(format!(
        "【灯塔老板需求账本 · 非用户输入】上下文压缩后重投未闭环老板要求（共 {} 项）：{}{}。请按目标档案『下一步』顺序继续推进或先用 record_task_induction(requirement_updates=...) 核实处置；换窗时未闭环 task/await_user 的 [req_id] 须同时出现在档案与 handoff_prompt。",
        open.len(),
        listed.join("；"),
        more
    ))
}

fn unreviewed_batch_hash(unrev: &[Value]) -> String {
    let mut ids: Vec<&str> = unrev.iter().map(req_id_of).collect();
    ids.sort();
    ids.dedup();
    sha256_hex(ids.join("|").as_bytes())[..16].to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BossReqSteerPlan {
    Skip,
    Send {
        batch_hash: String,
        text: String,
        compact: bool,
    },
}

fn steer_items_preview(items: &[Value], max_items: usize) -> String {
    let listed: Vec<String> = items
        .iter()
        .take(max_items)
        .map(|e| {
            format!(
                "[{}] {}",
                req_id_of(e),
                chars_prefix(preview_of_entry(e), 28)
            )
        })
        .collect();
    let more = if items.len() > max_items {
        format!(" …另有 {} 条", items.len() - max_items)
    } else {
        String::new()
    };
    format!("{}{}", listed.join("；"), more)
}

/// Pure steer decision: new `unreviewed` batch hash differs from last successful send or >=120s
/// elapsed since last successful send, and >=30s backoff after a failed attempt. Compact replay
/// bypasses the same-hash 120s rule (still honors >=30s failure backoff) and lists all open items.
pub fn evaluate_boss_req_steer_plan(
    entries_view: &[Value],
    compact_pending: bool,
    last_batch_hash: &str,
    last_sent_at: i64,
    last_attempt_at: i64,
    now_ms: i64,
) -> BossReqSteerPlan {
    let failed_attempt_pending = last_attempt_at > last_sent_at
        && now_ms.saturating_sub(last_attempt_at) < STEER_FAILURE_BACKOFF_MS;
    if failed_attempt_pending {
        return BossReqSteerPlan::Skip;
    }
    if compact_pending {
        let open = open_all_items(entries_view);
        if open.is_empty() {
            return BossReqSteerPlan::Skip;
        }
        let mut ids: Vec<&str> = open.iter().map(req_id_of).collect();
        ids.sort();
        let batch_hash = format!("c{}", &sha256_hex(ids.join("|").as_bytes())[..15]);
        let text = format!(
            "【灯塔老板需求账本 · 非用户输入】上下文压缩后重投未闭环老板要求，共 {} 项未闭环（其中未核实 {} 条）：{}。请先完成手头当前原子步骤落盘，随后用 record_task_induction(requirement_updates=...) 核实未分类项、并按档案『下一步』推进 task/await_user，不要替老板丢弃要求。",
            open.len(),
            unreviewed_entries(entries_view).len(),
            steer_items_preview(&open, 8)
        );
        return BossReqSteerPlan::Send {
            batch_hash,
            text,
            compact: true,
        };
    }
    let unrev = unreviewed_entries(entries_view);
    if unrev.is_empty() {
        return BossReqSteerPlan::Skip;
    }
    let batch_hash = unreviewed_batch_hash(&unrev);
    let same_recent = last_sent_at > 0
        && last_batch_hash == batch_hash
        && now_ms.saturating_sub(last_sent_at) < STEER_SAME_HASH_INTERVAL_MS;
    if same_recent {
        return BossReqSteerPlan::Skip;
    }
    let text = format!(
        "【灯塔老板需求账本 · 非用户输入】检测到你刚收到老板新输入/插话，共 {} 条尚未核实进计划：{}。请先继续完成手头当前原子步骤落盘，随后立即用 record_task_induction(requirement_updates=...) 逐条核实分类；需做的标 task 写进档案『下一步』对应位置并填 plan_ref/acceptance，不要替老板丢弃要求。",
        unrev.len(),
        steer_items_preview(&unrev, 6)
    );
    BossReqSteerPlan::Send {
        batch_hash,
        text,
        compact: false,
    }
}

/// `/steer` body in `steer_common`/`subagent_wait` format (`agent_id: "main"` so host routes to main
/// loop). Host records system steers with `origin.kind` `system_trigger`/`steer` (never `"user"`), and
/// its text starts with `【灯塔老板需求账本` which `extract_requirement_user_text` also rejects.
pub fn build_boss_req_steer_body(session_id: &str, text: &str, salt: &str) -> Value {
    let hash = sha256_hex(format!("{session_id}|{salt}").as_bytes());
    let prompt_id = format!("lh-bossreq-{}-{}", &hash[..24], &hash[24..32]);
    json!({
        "content": [{"type": "text", "text": text}],
        "agent_id": "main",
        "metadata": {"lighthouse_guard": "boss_requirement_guard"},
        "prompt_id": prompt_id,
    })
}

#[derive(Debug, Clone)]
struct NormalizedReqUpdate {
    req_id: String,
    disposition: String,
    plan_ref: Option<String>,
    acceptance: Option<Vec<String>>,
    reason: Option<String>,
    done: bool,
    evidence_paths: Vec<String>,
    evidence_summary: String,
}

fn opt_string_field(
    obj: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{key} 必须是字符串")),
    }
}

fn opt_str_array_field(
    obj: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<Vec<String>>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                let Some(s) = it.as_str() else {
                    return Err(format!("{key} 必须是字符串数组"));
                };
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!("{key} 必须是字符串数组")),
    }
}

fn normalize_evidence_paths(
    raw_paths: Option<Vec<String>>,
    project_root: &Path,
) -> std::result::Result<Vec<String>, String> {
    let Some(paths) = raw_paths else {
        return Err("done=true 要求 evidence_paths 非空字符串数组".to_string());
    };
    if paths.is_empty() || paths.len() > 20 {
        return Err("done=true 要求 evidence_paths 条数在 1..=20".to_string());
    }
    let root_canon = std::fs::canonicalize(project_root).map_err(|e| {
        format!(
            "project_root canonicalize failed ({}): {e}",
            project_root.display()
        )
    })?;
    let mut out = Vec::with_capacity(paths.len());
    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("evidence_paths 每项必须为非空白字符串".to_string());
        }
        let p = if Path::new(trimmed).is_absolute() {
            PathBuf::from(trimmed)
        } else {
            project_root.join(trimmed)
        };
        let canon = std::fs::canonicalize(&p)
            .map_err(|_| format!("evidence path missing or empty: {trimmed}"))?;
        if !crate::paths::path_within(&root_canon, &canon) {
            return Err(format!("evidence path outside project_root: {trimmed}"));
        }
        let meta = std::fs::metadata(&canon)
            .map_err(|_| format!("evidence path missing or empty: {trimmed}"))?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(format!("evidence path missing or empty: {trimmed}"));
        }
        out.push(canonical_path_string(&canon));
    }
    Ok(out)
}

fn normalize_one_requirement_update(
    raw: &Value,
    project_root: &Path,
) -> std::result::Result<NormalizedReqUpdate, String> {
    let obj = raw
        .as_object()
        .ok_or_else(|| "requirement_updates 元素必须是对象".to_string())?;
    for k in obj.keys() {
        if !REQ_UPDATE_KEYS.contains(&k.as_str()) {
            return Err(format!("requirement_updates 含不支持字段 {k}"));
        }
    }
    let req_id = obj
        .get("req_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "req_id 必填非空字符串".to_string())?
        .to_string();
    let disposition = obj
        .get("disposition")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !BOSS_REQ_UPDATE_DISPOSITIONS.contains(&disposition.as_str()) {
        return Err(format!(
            "req_id={req_id} disposition 非法 {disposition:?}：只允许 task/answered/excluded/await_user（不允许改回 unreviewed）"
        ));
    }
    let done_raw = match obj.get("done") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(format!("req_id={req_id} done 必须是 boolean")),
    };
    let plan_ref_raw = opt_string_field(obj, "plan_ref")?;
    let acc_raw = opt_str_array_field(obj, "acceptance")?;
    let reason_raw = opt_string_field(obj, "reason")?;
    let ev_sum_raw = opt_string_field(obj, "evidence_summary")?;
    let ev_paths_raw = opt_str_array_field(obj, "evidence_paths")?;

    let validate_opt_plan = |p: &Option<String>| -> std::result::Result<Option<String>, String> {
        match p {
            None => Ok(None),
            Some(s) => {
                let t = s.trim();
                if t.is_empty() || t.chars().count() > 200 {
                    Err(format!(
                        "req_id={req_id} plan_ref 提供时必须非空白且 ≤200 字符"
                    ))
                } else {
                    Ok(Some(t.to_string()))
                }
            }
        }
    };
    let validate_opt_acc =
        |a: &Option<Vec<String>>| -> std::result::Result<Option<Vec<String>>, String> {
            match a {
                None => Ok(None),
                Some(items) => {
                    if items.len() > 20 || items.iter().any(|x| x.trim().is_empty()) {
                        Err(format!("req_id={req_id} acceptance 每项须非空白且条数 ≤20"))
                    } else {
                        Ok(Some(items.iter().map(|s| s.trim().to_string()).collect()))
                    }
                }
            }
        };

    let opt_plan_norm = validate_opt_plan(&plan_ref_raw)?;
    let opt_acc_norm = validate_opt_acc(&acc_raw)?;

    match disposition.as_str() {
        "task" => {
            let plan_ref = plan_ref_raw
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("req_id={req_id} disposition=task 要求 plan_ref 非空"))?
                .to_string();
            if plan_ref.chars().count() > 200 {
                return Err(format!("req_id={req_id} plan_ref 长度须 ≤200 字符"));
            }
            let acceptance = acc_raw.ok_or_else(|| {
                format!("req_id={req_id} disposition=task 要求 acceptance 非空字符串数组")
            })?;
            if acceptance.is_empty() || acceptance.len() > 20 {
                return Err(format!(
                    "req_id={req_id} acceptance 条数须在 1..=20 且每项非空白"
                ));
            }
            if acceptance.iter().any(|s| s.trim().is_empty()) {
                return Err(format!("req_id={req_id} acceptance 每项须非空白"));
            }
            let acceptance: Vec<String> = acceptance
                .into_iter()
                .map(|s| s.trim().to_string())
                .collect();
            let done = done_raw.unwrap_or(false);
            let (evidence_paths, evidence_summary) = if done {
                let sum = ev_sum_raw.unwrap_or_default().trim().to_string();
                if sum.is_empty() {
                    return Err(format!(
                        "req_id={req_id} done=true 要求 evidence_summary 非空（写清测试/审查/验收结论）"
                    ));
                }
                let paths = normalize_evidence_paths(ev_paths_raw, project_root)?;
                (paths, sum)
            } else {
                (Vec::new(), String::new())
            };
            if let Some(r) = &reason_raw
                && r.chars().count() > 500
            {
                return Err(format!("req_id={req_id} reason 长度须 ≤500 字符"));
            }
            Ok(NormalizedReqUpdate {
                req_id,
                disposition,
                plan_ref: Some(plan_ref),
                acceptance: Some(acceptance),
                reason: reason_raw.map(|s| s.trim().to_string()),
                done,
                evidence_paths,
                evidence_summary,
            })
        }
        "answered" | "excluded" => {
            if done_raw == Some(true) {
                return Err(format!(
                    "req_id={req_id} 非 task 不允许显式传 done:true（answered/excluded 服务端落盘 done=true，请省略 done 或传 false）"
                ));
            }
            let reason = reason_raw.unwrap_or_default().trim().to_string();
            if reason.is_empty() {
                return Err(format!(
                    "req_id={req_id} disposition={disposition} 要求 reason 非空（写清答复摘要或不纳入原因）"
                ));
            }
            if reason.chars().count() > 500 {
                return Err(format!("req_id={req_id} reason 长度须 ≤500 字符"));
            }
            Ok(NormalizedReqUpdate {
                req_id,
                disposition,
                plan_ref: opt_plan_norm,
                acceptance: opt_acc_norm,
                reason: Some(reason),
                done: true,
                evidence_paths: Vec::new(),
                evidence_summary: String::new(),
            })
        }
        "await_user" => {
            if done_raw == Some(true) {
                return Err(format!(
                    "req_id={req_id} await_user 不允许传 done:true（仍待老板拍板，服务端强制 done=false）"
                ));
            }
            let reason = reason_raw.unwrap_or_default().trim().to_string();
            if reason.is_empty() {
                return Err(format!(
                    "req_id={req_id} disposition=await_user 要求 reason 非空（写清等老板拍板的具体问题）"
                ));
            }
            if reason.chars().count() > 500 {
                return Err(format!("req_id={req_id} reason 长度须 ≤500 字符"));
            }
            Ok(NormalizedReqUpdate {
                req_id,
                disposition,
                plan_ref: opt_plan_norm,
                acceptance: opt_acc_norm,
                reason: Some(reason),
                done: false,
                evidence_paths: Vec::new(),
                evidence_summary: String::new(),
            })
        }
        _ => Err(format!("req_id={req_id} disposition 非法")),
    }
}

fn validate_updates_pure_and_fs(
    updates: &[Value],
    project_root: &Path,
) -> std::result::Result<Vec<NormalizedReqUpdate>, String> {
    if updates.is_empty() || updates.len() > 50 {
        return Err("requirement_updates 数组长度须在 1..=50".to_string());
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::with_capacity(updates.len());
    for item in updates {
        let norm = normalize_one_requirement_update(item, project_root)?;
        if !seen.insert(norm.req_id.clone()) {
            return Err(format!(
                "requirement_updates 含重复 req_id: {}",
                norm.req_id
            ));
        }
        out.push(norm);
    }
    Ok(out)
}

fn validate_req_ids_exist(
    updates: &[NormalizedReqUpdate],
    entries: &[Value],
) -> std::result::Result<(), String> {
    for u in updates {
        if !entries.iter().any(|e| req_id_of(e) == u.req_id) {
            return Err(format!("unknown req_id: {}", u.req_id));
        }
    }
    Ok(())
}

fn write_req_reject(
    project_root: Option<&Path>,
    session_id: &str,
    goal_id: &str,
    args: &Value,
    reason: &str,
) -> Value {
    let now = now_ms();
    let mut reason_full = reason.to_string();
    let mut audit_file = Value::Null;
    if let Some(root) = project_root {
        let doc = json!({
            "kind": "boss_requirement_updates",
            "tool": "record_task_induction",
            "at": now,
            "session_id": session_id,
            "goal_id": goal_id,
            "input": args,
            "rejected": true,
            "result": {"ok": false, "rejected_reason": reason},
        });
        match write_audit_file(root, session_id, now, &doc) {
            Ok(rel) => audit_file = Value::String(rel),
            Err(e) => reason_full = format!("{reason_full}；{e}"),
        }
    }
    json!({
        "ok": false,
        "status": "rejected",
        "rejected_reason": reason_full,
        "audit_file": audit_file,
    })
}

fn counts_json(entries: &[Value]) -> Value {
    json!({
        "unreviewed_count": unreviewed_entries(entries).len(),
        "open_task_count": open_task_entries(entries).len(),
        "await_user_count": awaiting_user_entries(entries).len(),
    })
}

/// Main-session transactional `requirement_updates` branch of `record_task_induction`.
/// Order: pre-lock pure/fs validation + read-only existence check + `assert_main_caller` → in-lock
/// reconcile → recheck length/dedup/existence/fields → apply atomically → archive overflow →
/// single proof consumption → audit → single `save_state`. Any failure leaves `state.json` bytes and
/// unconsumed proofs untouched and returns `isError:false` business body (`ok:false`).
pub fn tool_record_requirement_updates(paths: &Paths, args: &Value) -> Result<Value> {
    let updates_val = args
        .get("requirement_updates")
        .cloned()
        .unwrap_or(Value::Null);
    let Some(updates_arr) = updates_val.as_array() else {
        return Ok(write_req_reject(
            None,
            "",
            "",
            args,
            "requirement_updates 必须是非空数组",
        ));
    };
    if updates_arr.is_empty() {
        return Ok(write_req_reject(
            None,
            "",
            "",
            args,
            "requirement_updates 必须是非空数组",
        ));
    }

    for key in INDUCTION_CARD_ARRAY_KEYS {
        if let Some(v) = args.get(key)
            && !v.is_null()
            && !v.is_array()
        {
            return Ok(write_req_reject(
                None,
                args.get("session_id").and_then(Value::as_str).unwrap_or(""),
                "",
                args,
                &format!("{key} 必须是数组（requirement_updates 调用请传空数组 []）"),
            ));
        }
        if args
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            return Ok(write_req_reject(
                None,
                args.get("session_id").and_then(Value::as_str).unwrap_or(""),
                "",
                args,
                "requirement_updates 处置调用请只传处置参数＋schema 必填归纳空数组，不与非空七栏归纳卡字段同传",
            ));
        }
    }

    let state = load_state(paths)?;
    let (session_id, sess) = match resolve_target_session(&state, args.get("session_id")) {
        Ok(p) => p,
        Err(err) => {
            return Ok(write_req_reject(
                None,
                args.get("session_id").and_then(Value::as_str).unwrap_or(""),
                "",
                args,
                err.message(),
            ));
        }
    };
    let goal_id = crate::risk_consent::bound_goal_id_of(&state, &session_id);
    if goal_id.trim().is_empty() {
        let fb_root = project_root_fallback(&state, paths, &session_id, &sess);
        return Ok(write_req_reject(
            Some(&fb_root),
            &session_id,
            "",
            args,
            "无法解析当前会话绑定 goal_id",
        ));
    }
    let Some(project_root) = session_project_root(paths, &session_id, &sess) else {
        return Ok(write_req_reject(
            None,
            &session_id,
            &goal_id,
            args,
            "无法确定项目根（会话缺少 cwd），requirement_updates 拒绝提交",
        ));
    };

    let normalized = match validate_updates_pure_and_fs(updates_arr, &project_root) {
        Ok(n) => n,
        Err(reason) => {
            return Ok(write_req_reject(
                Some(&project_root),
                &session_id,
                &goal_id,
                args,
                &reason,
            ));
        }
    };
    let pre_view = boss_reqs_view(&state, paths, &session_id, &goal_id, now_ms());
    if let Err(reason) = validate_req_ids_exist(&normalized, &pre_view) {
        return Ok(write_req_reject(
            Some(&project_root),
            &session_id,
            &goal_id,
            args,
            &reason,
        ));
    }

    let matcher = CallerMatcher::TaskInductionReq {
        session_id: session_id.clone(),
        requirement_updates: updates_val.clone(),
    };
    let mut state_for_caller = load_state(paths)?;
    let caller_hit = match assert_main_caller(
        paths,
        &mut state_for_caller,
        &session_id,
        "处置老板需求账本（requirement_updates，仅主会话）",
        &matcher,
    ) {
        Ok(h) => h,
        Err(err) => {
            return Ok(write_req_reject(
                Some(&project_root),
                &session_id,
                &goal_id,
                args,
                err.message(),
            ));
        }
    };
    let proof_view = provenance_view_for(paths, &session_id, &matcher, now_ms());
    let fail_reason: RefCell<Option<String>> = RefCell::new(None);
    let root_for_closure = project_root.clone();
    let sid_for_closure = session_id.clone();
    let gid_for_closure = goal_id.clone();

    let update_result = update_state_try(
        paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s: &mut State| -> Result<Value> {
            let fail = |msg: String, code: &'static str| -> Error {
                *fail_reason.borrow_mut() = Some(msg);
                Error::new(code)
            };
            if !s.sessions.contains_key(&sid_for_closure) {
                return Err(fail(
                    format!("会话 {sid_for_closure} 在提交时已不存在"),
                    "req-update-session-missing",
                ));
            }
            let gid_now = crate::risk_consent::bound_goal_id_of(s, &sid_for_closure);
            if gid_now != gid_for_closure {
                return Err(fail(
                    format!("提交锁内会话绑定 goal_id 已变化（{gid_for_closure} → {gid_now}）"),
                    "req-update-goal-changed",
                ));
            }
            let now_in = now_ms();
            if let Err(e) = reconcile_goal_boss_reqs_in_state(
                s,
                paths,
                &sid_for_closure,
                &gid_for_closure,
                now_in,
            ) {
                return Err(fail(
                    format!("锁内老板需求对账失败：{}", e.message()),
                    "req-update-reconcile-failed",
                ));
            }

            let mut map = s
                .goals
                .get(&gid_for_closure)
                .and_then(|g| g.get("boss_reqs"))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if updates_arr.is_empty() || updates_arr.len() > 50 {
                return Err(fail(
                    "requirement_updates 数组长度须在 1..=50".to_string(),
                    "req-update-len",
                ));
            }
            let norm_in = match validate_updates_pure_and_fs(updates_arr, &root_for_closure) {
                Ok(n) => n,
                Err(reason) => return Err(fail(reason, "req-update-fields")),
            };
            let entries_now = entries_from_map(&map);
            if let Err(reason) = validate_req_ids_exist(&norm_in, &entries_now) {
                return Err(fail(reason, "req-update-unknown"));
            }

            let mut audit_changes: Vec<Value> = Vec::new();
            let mut markers: Vec<Value> = Vec::new();
            let mut has_excluded = false;
            for u in &norm_in {
                let before = map.get(&u.req_id).cloned().unwrap_or(Value::Null);
                let mut entry = before.as_object().cloned().unwrap_or_default();
                entry.insert("disposition".into(), Value::String(u.disposition.clone()));
                entry.insert("done".into(), Value::Bool(u.done));
                entry.insert("updated_at".into(), Value::from(now_in));
                if let Some(pr) = &u.plan_ref {
                    entry.insert("plan_ref".into(), Value::String(pr.clone()));
                } else if !entry.contains_key("plan_ref") {
                    entry.insert("plan_ref".into(), Value::String(String::new()));
                }
                if let Some(acc) = &u.acceptance {
                    entry.insert("acceptance".into(), json!(acc));
                } else if !entry.contains_key("acceptance") {
                    entry.insert("acceptance".into(), json!([]));
                }
                if let Some(r) = &u.reason {
                    entry.insert("reason".into(), Value::String(r.clone()));
                } else if !entry.contains_key("reason") {
                    entry.insert("reason".into(), Value::String(String::new()));
                }
                entry.insert("evidence_paths".into(), json!(u.evidence_paths));
                entry.insert(
                    "evidence_summary".into(),
                    Value::String(u.evidence_summary.clone()),
                );
                let updated_val = Value::Object(entry.clone());
                if u.disposition == "excluded" {
                    has_excluded = true;
                }
                if u.disposition == "task" || u.disposition == "await_user" {
                    markers.push(json!({
                        "req_id": u.req_id,
                        "marker": format!("[{}]", u.req_id),
                        "disposition": u.disposition,
                        "done": u.done,
                        "preview": updated_val.get("preview").cloned().unwrap_or(Value::String(String::new())),
                    }));
                }
                audit_changes.push(json!({
                    "req_id": u.req_id,
                    "preview": updated_val.get("preview").cloned().unwrap_or(Value::Null),
                    "before": {
                        "disposition": before.get("disposition").cloned().unwrap_or(Value::Null),
                        "done": before.get("done").cloned().unwrap_or(Value::Null),
                        "plan_ref": before.get("plan_ref").cloned().unwrap_or(Value::Null),
                    },
                    "after": {
                        "disposition": u.disposition,
                        "done": u.done,
                        "plan_ref": updated_val.get("plan_ref").cloned().unwrap_or(Value::Null),
                        "reason": updated_val.get("reason").cloned().unwrap_or(Value::Null),
                        "evidence_paths": updated_val.get("evidence_paths").cloned().unwrap_or(Value::Null),
                        "evidence_summary": updated_val.get("evidence_summary").cloned().unwrap_or(Value::Null),
                    },
                }));
                map.insert(u.req_id.clone(), updated_val);
            }

            let final_map =
                match evict_closed_overflow(&map, &gid_for_closure, Some(&root_for_closure)) {
                    Ok(m) => m,
                    Err(e) => return Err(fail(e.message().to_string(), "req-update-archive")),
                };
            let final_entries = entries_from_map(&final_map);
            let remaining = counts_json(&final_entries);
            let unreviewed_remaining = remaining
                .get("unreviewed_count")
                .and_then(Value::as_u64)
                .unwrap_or(0);

            let g = s.goals.entry(gid_for_closure.clone()).or_default();
            if g.get("id").is_none() {
                g.fields
                    .insert("id".into(), Value::String(gid_for_closure.clone()));
            }
            g.fields
                .insert("boss_reqs".into(), Value::Object(final_map));
            g.fields.insert("updated_at".into(), Value::from(now_in));

            if let Err(e) = commit_caller_proof_in_lock(
                paths,
                s,
                &sid_for_closure,
                &caller_hit.call_id,
                &matcher,
                &proof_view,
                now_in,
            ) {
                return Err(fail(
                    format!(
                        "提交锁内凭据复核/核销未通过（state 与凭据均未落盘变更）：{}",
                        e.message()
                    ),
                    "req-update-caller-commit",
                ));
            }

            let audit_doc = json!({
                "kind": "boss_requirement_updates",
                "tool": "record_task_induction",
                "at": now_in,
                "session_id": sid_for_closure,
                "goal_id": gid_for_closure,
                "caller_agent": caller_hit.agent_id,
                "input": args,
                "rejected": false,
                "changes": audit_changes,
                "result": {"ok": true, "applied": norm_in.len(), "remaining": remaining},
            });
            let audit_rel =
                match write_audit_file(&root_for_closure, &sid_for_closure, now_in, &audit_doc) {
                    Ok(rel) => rel,
                    Err(msg) => return Err(fail(msg, "req-update-audit-failed")),
                };

            let Some(sess_mut) = s.sessions.get_mut(&sid_for_closure) else {
                return Err(fail("会话在提交时丢失".to_string(), "req-update-sess-lost"));
            };
            if unreviewed_remaining == 0 {
                sess_mut.extra.remove("req_stop_blocked_once");
            }
            let mut ind = read_induction_obj(sess_mut).unwrap_or_default();
            for f in INDUCTION_FIELDS {
                if !ind.contains_key(f) {
                    let dv = match f {
                        "prompted" => Value::Bool(false),
                        "last_audit_file" | "induction_hash" => Value::String(String::new()),
                        "count" | "task_count" => Value::from(0),
                        _ => Value::from(now_in),
                    };
                    ind.insert(f.to_string(), dv);
                }
            }
            ind.insert("prompted".into(), Value::Bool(true));
            ind.insert("last_audit_file".into(), Value::String(audit_rel.clone()));
            ind.insert("updated_at".into(), Value::from(now_in));
            write_induction_obj(sess_mut, &ind);

            let mut resp = json!({
                "ok": true,
                "status": "applied",
                "applied": norm_in.len(),
                "plan_markers": markers,
                "remaining": remaining,
                "audit_file": audit_rel,
                "rejected_reason": Value::Null,
                "next_hint": "把返回的 [req_id] marker 写到目标档案『下一步』对应任务旁（await_user 可写待拍板清单）；换窗时未闭环 task/await_user 的 marker 须同时写入目标档案与 handoff_prompt。",
            });
            if has_excluded && let Some(obj) = resp.as_object_mut() {
                obj.insert("visible_note".into(), Value::String("本次含 disposition=excluded（不纳入开发）条目：请在给老板的汇报中显式列出未纳入项与 reason，保持透明。".to_string()));
            }
            Ok(resp)
        },
    );

    match update_result {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Ok(write_req_reject(
            Some(&project_root),
            &session_id,
            &goal_id,
            args,
            "状态更新失败：未获得状态锁（state 与凭据均未变更）",
        )),
        Err(err) => {
            let reason = fail_reason.borrow_mut().take().unwrap_or_else(|| {
                format!(
                    "requirement_updates 提交未成功（state 与凭据均未变更）：{}",
                    err.message()
                )
            });
            Ok(write_req_reject(
                Some(&project_root),
                &session_id,
                &goal_id,
                args,
                &reason,
            ))
        }
    }
}

fn project_root_fallback(
    state: &State,
    paths: &Paths,
    session_id: &str,
    sess: &crate::state::Session,
) -> PathBuf {
    session_project_root(paths, session_id, sess).unwrap_or_else(|| {
        state
            .goals
            .get(&crate::risk_consent::bound_goal_id_of(state, session_id))
            .and_then(|g| g.get("project_root"))
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| paths.home.clone())
    })
}

/// Read-only `get_context_status.boss_requirements` object computed from `boss_reqs_view` without any
/// state write (`open_items` at most 30 items sorted by `seq`, plus `truncated`/`omitted_count`).
pub fn boss_requirements_status_json(
    state: &State,
    paths: &Paths,
    session_id: &str,
    goal_id: &str,
    now: i64,
    enabled: bool,
) -> Value {
    let entries = boss_reqs_view(state, paths, session_id, goal_id, now);
    let unrev = unreviewed_entries(&entries).len();
    let open_task = open_task_entries(&entries).len();
    let aw = awaiting_user_entries(&entries).len();
    let open = open_all_items(&entries);
    let items: Vec<Value> = open
        .iter()
        .take(30)
        .map(|e| {
            json!({
                "req_id": req_id_of(e),
                "marker": format!("[{}]", req_id_of(e)),
                "disposition": e.get("disposition").cloned().unwrap_or(Value::Null),
                "done": e.get("done").and_then(Value::as_bool).unwrap_or(false),
                "plan_ref": e.get("plan_ref").cloned().unwrap_or(Value::String(String::new())),
                "preview": chars_prefix(preview_of_entry(e), 60),
            })
        })
        .collect();
    json!({
        "enabled": enabled,
        "unreviewed_count": unrev,
        "open_task_count": open_task,
        "await_user_count": aw,
        "total_tracked": entries.len(),
        "open_items": items,
        "truncated": open.len() > 30,
        "omitted_count": open.len().saturating_sub(30),
    })
}

/// Compacting pending flag accessor (`true` only when literal bool `true`).
pub fn compact_pending_of(state: &State, session_id: &str) -> bool {
    state
        .sessions
        .get(session_id)
        .and_then(|s| s.get_extra(BOSS_REQ_COMPACT_PENDING_KEY))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Used by sidecar `/steer` runner (`lh-hook`) to clear compact flag after confirmed `SentOk`.
pub fn clear_compact_pending_in_state(state: &mut State, session_id: &str) {
    if let Some(sess) = state.sessions.get_mut(session_id) {
        sess.extra.remove(BOSS_REQ_COMPACT_PENDING_KEY);
    }
}
