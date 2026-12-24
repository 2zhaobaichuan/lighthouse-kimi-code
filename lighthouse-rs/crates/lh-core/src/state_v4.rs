//! State schema v4 (L09): lazy migration, head resolution, rollback export, prompt revision,
//! canonical JSON hashing and capsule (`state_manifest`) validation.

use std::path::Path;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::js::js_number;
use crate::state::{Handoff, Session, State};

pub const V4_EXPORT_HIT_FIELDS: [&str; 6] = [
    "goals[].generation",
    "goals[].continuation",
    "handoffs[].generation",
    "handoffs[].state_manifest",
    "handoffs[].prompt_revision",
    "handoffs[].superseded_by",
];

const GOAL_EXPORT_KEYS: [&str; 5] = [
    "generation",
    "continuation",
    "current_handoff_id",
    "current_generation",
    "head_revision",
];

const HANDOFF_EXPORT_KEYS: [&str; 10] = [
    "id",
    "generation",
    "parent_handoff_id",
    "supersedes",
    "superseded_by",
    "superseded_at",
    "prompt_revision",
    "state_manifest",
    "state_manifest_sha256",
    "legacy_unverified",
];

/// Integer-valued JSON number with an integer value `>= min` (missing / null / non-number /
/// fractional / out of range all yield `None`).
pub fn int_at_least(v: Option<&Value>, min: f64) -> Option<i64> {
    let n = v?.as_f64()?;
    if !n.is_finite() || n.fract() != 0.0 || n < min || n > i64::MAX as f64 {
        return None;
    }
    Some(n as i64)
}

/// Positive integer generation (`>= 1`); missing/invalid yields `None`.
pub fn positive_int(v: Option<&Value>) -> Option<i64> {
    int_at_least(v, 1.0)
}

/// Idempotent v4 migration applied to a copy of the state right before serialization.
pub fn migrate_state_v4(state: &mut State) {
    state.version = 4;
    for goal in state.goals.values_mut() {
        if positive_int(goal.get("generation")).is_none() {
            goal.fields.insert("generation".into(), Value::from(1));
        }
    }
    for handoff in &mut state.handoffs {
        if positive_int(handoff.get("generation")).is_none() {
            handoff.fields.insert("generation".into(), Value::from(1));
        }
        let has_bool = matches!(handoff.get("legacy_unverified"), Some(Value::Bool(_)));
        if !has_bool {
            let has_manifest = matches!(handoff.get("state_manifest"), Some(v) if !v.is_null());
            handoff
                .fields
                .insert("legacy_unverified".into(), Value::Bool(!has_manifest));
        }
    }
}

/// Resolution of the current head handoff of a goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadResolution {
    Unique(String),
    None,
    Ambiguous(Vec<String>),
}

fn handoff_id_of(handoff: &Handoff) -> Option<&str> {
    handoff.get("id").and_then(Value::as_str)
}

/// New/legacy unified head resolution:
/// 1. `goals[g].current_handoff_id` non-empty, found in handoffs with status != "failed" → Unique(id);
/// 2. otherwise legacy candidates: same goal, status in {created, launched, delivered},
///    `superseded_by` missing/null, and `to` is not the `from` of another non-failed handoff
///    of the same goal → 1 candidate `Unique`, 0 `None`, >1 `Ambiguous(ids)`.
pub fn goal_head(state: &State, goal_id: &str) -> HeadResolution {
    if let Some(goal) = state.goals.get(goal_id)
        && let Some(current) = goal
            .get("current_handoff_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        && state.handoffs.iter().any(|h| {
            handoff_id_of(h) == Some(current)
                && h.get("status").and_then(Value::as_str) != Some("failed")
        })
    {
        return HeadResolution::Unique(current.to_string());
    }

    let mut candidates: Vec<String> = Vec::new();
    for h in &state.handoffs {
        if h.get("goal_id").and_then(Value::as_str) != Some(goal_id) {
            continue;
        }
        let status = h.get("status").and_then(Value::as_str).unwrap_or("");
        if !matches!(status, "created" | "launched" | "delivered") {
            continue;
        }
        if matches!(h.get("superseded_by"), Some(v) if !v.is_null()) {
            continue;
        }
        let to = h
            .get("to")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let is_from_of_other_live = match to {
            Some(to_id) => state.handoffs.iter().any(|other| {
                other.get("goal_id").and_then(Value::as_str) == Some(goal_id)
                    && other.get("from").and_then(Value::as_str) == Some(to_id)
                    && other.get("status").and_then(Value::as_str) != Some("failed")
            }),
            None => false,
        };
        if is_from_of_other_live {
            continue;
        }
        if let Some(id) = handoff_id_of(h)
            && !candidates.iter().any(|c| c == id)
        {
            candidates.push(id.to_string());
        }
    }
    match candidates.len() {
        0 => HeadResolution::None,
        1 => HeadResolution::Unique(candidates.remove(0)),
        _ => HeadResolution::Ambiguous(candidates),
    }
}

fn field_present(v: Option<&Value>) -> bool {
    matches!(v, Some(x) if !x.is_null())
}

fn export_hit_fields(state: &State) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    if state
        .goals
        .values()
        .any(|g| field_present(g.get("generation")))
    {
        out.push(V4_EXPORT_HIT_FIELDS[0]);
    }
    if state
        .goals
        .values()
        .any(|g| field_present(g.get("continuation")))
    {
        out.push(V4_EXPORT_HIT_FIELDS[1]);
    }
    if state
        .handoffs
        .iter()
        .any(|h| field_present(h.get("generation")))
    {
        out.push(V4_EXPORT_HIT_FIELDS[2]);
    }
    if state
        .handoffs
        .iter()
        .any(|h| field_present(h.get("state_manifest")))
    {
        out.push(V4_EXPORT_HIT_FIELDS[3]);
    }
    if state
        .handoffs
        .iter()
        .any(|h| field_present(h.get("prompt_revision")))
    {
        out.push(V4_EXPORT_HIT_FIELDS[4]);
    }
    if state
        .handoffs
        .iter()
        .any(|h| field_present(h.get("superseded_by")))
    {
        out.push(V4_EXPORT_HIT_FIELDS[5]);
    }
    out
}

/// Rollback-export necessity: existence of any v4 field, independent of `state.version`.
pub fn v4_export_required(state: &State) -> bool {
    !export_hit_fields(state).is_empty()
}

/// Collect the v4 rollback export envelope (in-memory only; never writes files).
pub fn collect_v4_export(state: &State, now_ms: i64) -> Value {
    let mut goals = Map::new();
    for (gid, goal) in &state.goals {
        let mut m = Map::new();
        for key in GOAL_EXPORT_KEYS {
            if let Some(v) = goal.get(key) {
                m.insert(key.to_string(), v.clone());
            }
        }
        goals.insert(gid.clone(), Value::Object(m));
    }
    let handoffs: Vec<Value> = state
        .handoffs
        .iter()
        .map(|h| {
            let mut m = Map::new();
            for key in HANDOFF_EXPORT_KEYS {
                m.insert(key.to_string(), h.get(key).cloned().unwrap_or(Value::Null));
            }
            Value::Object(m)
        })
        .collect();
    let mut out = Map::new();
    out.insert("exported_at".into(), Value::from(now_ms));
    out.insert("state_version".into(), Value::from(state.version));
    out.insert(
        "hit_fields".into(),
        Value::Array(
            export_hit_fields(state)
                .into_iter()
                .map(|name| Value::String(name.to_string()))
                .collect(),
        ),
    );
    out.insert("goals".into(), Value::Object(goals));
    out.insert("handoffs".into(), Value::Array(handoffs));
    Value::Object(out)
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = Map::new();
            for key in keys {
                out.insert(key.clone(), canonicalize(&map[key]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

/// `sha256(compact_json(value))` with object keys sorted recursively; lowercase hex.
pub fn canonical_json_sha256(value: &Value) -> String {
    let canonical = canonicalize(value);
    let text = serde_json::to_string(&canonical).unwrap_or_default();
    sha256_hex(text.as_bytes())
}

/// `"sha256:" + hex(sha256(utf8(prompt) ++ "\n" ++ decimal(last_user_prompt_at) ++ "\n" ++ session_id))`
pub fn prompt_revision_for(prompt: &str, last_user_prompt_at: i64, session_id: &str) -> String {
    let payload = format!("{prompt}\n{last_user_prompt_at}\n{session_id}");
    format!("sha256:{}", sha256_hex(payload.as_bytes()))
}

/// `Number(last_user_prompt_at)` when truthy, otherwise `0`.
pub fn last_user_prompt_at_of(sess: Option<&Session>) -> i64 {
    match sess.and_then(|s| s.get_extra("last_user_prompt_at")) {
        Some(v) => {
            let n = js_number(v);
            if n.is_finite() && n != 0.0 {
                n as i64
            } else {
                0
            }
        }
        None => 0,
    }
}

pub fn handoff_generation(handoff: &Handoff) -> i64 {
    positive_int(handoff.get("generation")).unwrap_or(1)
}

/// True when `cur_id` has a non-failed handoff for the same goal (revival after handoff).
pub fn revived_same_goal(state: &State, cur_id: &str, goal_id: &str) -> bool {
    state.handoffs.iter().any(|h| {
        h.get("from").and_then(Value::as_str) == Some(cur_id)
            && h.get("goal_id").and_then(Value::as_str) == Some(goal_id)
            && h.get("status").and_then(Value::as_str) != Some("failed")
    })
}

/// R14: the finalization write may only move missing/null/`pending` to `delivered`;
/// `prompt_seen` and an existing `delivered` are preserved.
pub fn finalized_activation_status(current: Option<&str>) -> Option<&'static str> {
    match current {
        None | Some("pending") => Some("delivered"),
        _ => None,
    }
}

/// `legacy_unverified` for a handoff record: stored bool, or derived from missing
/// `state_manifest` (missing/null → true, otherwise false).
pub fn handoff_legacy_unverified(handoff: &Handoff) -> bool {
    match handoff.get("legacy_unverified") {
        Some(Value::Bool(b)) => *b,
        _ => !matches!(handoff.get("state_manifest"), Some(Value::Object(_))),
    }
}

/// Derived read-only capsule view. No capsule → `null`; capsule without `status` → all-false
/// object. `effective_accepted = accepted && !disputed && !revoked`.
pub fn capsule_status_view(manifest: Option<&Value>) -> Value {
    let Some(Value::Object(map)) = manifest else {
        return Value::Null;
    };
    let status = map.get("status").and_then(Value::as_object);
    let flag = |key: &str| -> bool {
        status
            .and_then(|s| s.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let revoked = flag("revoked");
    let disputed = flag("disputed");
    let immutable = flag("immutable");
    let accepted = flag("accepted");
    let mut out = Map::new();
    out.insert("revoked".into(), Value::Bool(revoked));
    out.insert("disputed".into(), Value::Bool(disputed));
    out.insert("immutable".into(), Value::Bool(immutable));
    out.insert("accepted".into(), Value::Bool(accepted));
    out.insert(
        "effective_accepted".into(),
        Value::Bool(accepted && !disputed && !revoked),
    );
    Value::Object(out)
}

fn non_empty_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn schema_error(reason: &str) -> Error {
    Error::new(format!("state_manifest 校验失败：{reason}"))
}

/// Validate a capsule envelope against the pending handoff. Returns
/// `canonical_json_sha256(state_manifest)` on success.
pub fn validate_state_manifest(
    manifest: &Value,
    goal_id: &str,
    generation: i64,
    parent_handoff_id: Option<&str>,
) -> Result<String> {
    let Some(map) = manifest.as_object() else {
        return Err(schema_error(
            "缺少有效对象（state_manifest 必须是 capsule envelope 对象）。",
        ));
    };

    match map.get("schema_version") {
        None => return Err(schema_error("缺少必需字段 schema_version。")),
        Some(Value::Number(n)) => {
            let ok = n
                .as_f64()
                .map(|f| f.is_finite() && f.fract() == 0.0 && f >= 1.0)
                .unwrap_or(false);
            if !ok {
                return Err(schema_error(
                    "schema_version 不符（必须是 ≥1 的整数或非空字符串）。",
                ));
            }
        }
        Some(Value::String(s)) if !s.is_empty() => {}
        Some(_) => {
            return Err(schema_error(
                "schema_version 不符（必须是 ≥1 的整数或非空字符串）。",
            ));
        }
    }

    for field in ["capsule_id", "source_store_id", "source_revision_set_id"] {
        match map.get(field) {
            None => return Err(schema_error(&format!("缺少必需字段 {field}。"))),
            Some(v) if non_empty_str(Some(v)).is_none() => {
                return Err(schema_error(&format!(
                    "字段 {field} 不符（必须是非空字符串）。"
                )));
            }
            _ => {}
        }
    }

    match map.get("goal_id") {
        None => return Err(schema_error("缺少必需字段 goal_id。")),
        Some(v) => match v.as_str() {
            Some(g) if g == goal_id => {}
            Some(g) => {
                return Err(schema_error(&format!(
                    "goal_id 不符：envelope 为 {g}，本次交班目标为 {goal_id}。"
                )));
            }
            None => return Err(schema_error("字段 goal_id 不符（必须是非空字符串）。")),
        },
    }

    match map.get("generation") {
        None => return Err(schema_error("缺少必需字段 generation。")),
        Some(v) => match positive_int(Some(v)) {
            Some(g) if g == generation => {}
            Some(g) => {
                return Err(schema_error(&format!(
                    "generation 不符：envelope 为 {g}，本次新 handoff 代次为 {generation}。"
                )));
            }
            None => {
                return Err(schema_error("generation 不符（必须是 ≥1 的整数）。"));
            }
        },
    }

    match map.get("parent_handoff_id") {
        None => return Err(schema_error("缺少必需字段 parent_handoff_id。")),
        Some(Value::Null) => {}
        Some(Value::String(p)) => {
            if parent_handoff_id != Some(p.as_str()) {
                let expected = parent_handoff_id.unwrap_or("null");
                return Err(schema_error(&format!(
                    "parent_handoff_id 不符：envelope 为 {p}，本次父代次为 {expected}。"
                )));
            }
        }
        Some(_) => {
            return Err(schema_error(
                "parent_handoff_id 不符（必须是字符串或 null）。",
            ));
        }
    }

    match map.get("source_digest") {
        None => return Err(schema_error("缺少必需字段 source_digest。")),
        Some(v) => match v.as_str() {
            Some(s) if !s.is_empty() => {
                if let Some(rest) = s.strip_prefix("sha256:")
                    && !is_hex64(rest)
                {
                    return Err(schema_error(
                        "source_digest 不符（sha256: 后必须为 64 位 hex）。",
                    ));
                }
            }
            _ => {
                return Err(schema_error(
                    "字段 source_digest 不符（必须是非空字符串）。",
                ));
            }
        },
    }

    match map.get("manifest_path") {
        None => return Err(schema_error("缺少必需字段 manifest_path。")),
        Some(v) => match v.as_str() {
            Some(path_str) if !path_str.is_empty() => {
                let path = Path::new(path_str);
                let is_file = std::fs::metadata(path)
                    .map(|m| m.is_file())
                    .unwrap_or(false);
                if !is_file {
                    return Err(schema_error(&format!(
                        "manifest_path 指向的 manifest 文件不存在或不可读（缺少）：{path_str}"
                    )));
                }
            }
            _ => {
                return Err(schema_error(
                    "字段 manifest_path 不符（必须是非空字符串）。",
                ));
            }
        },
    }

    let manifest_sha = match map.get("manifest_sha256") {
        None => return Err(schema_error("缺少必需字段 manifest_sha256。")),
        Some(Value::String(s)) if is_hex64(s) => s.to_ascii_lowercase(),
        Some(_) => {
            return Err(schema_error("manifest_sha256 不符（必须是 64 位 hex）。"));
        }
    };

    match map.get("created_at") {
        None => return Err(schema_error("缺少必需字段 created_at。")),
        Some(Value::Number(n)) => {
            let ok = n
                .as_f64()
                .map(|f| f.is_finite() && f != 0.0)
                .unwrap_or(false);
            if !ok {
                return Err(schema_error("created_at 不符（必须是真值数字）。"));
            }
        }
        Some(_) => return Err(schema_error("created_at 不符（必须是真值数字）。")),
    }

    if let Some(status) = map.get("status") {
        let Some(status_map) = status.as_object() else {
            return Err(schema_error(
                "status 类型不符（必须为对象，已知键值为 bool）。",
            ));
        };
        for key in ["revoked", "disputed", "immutable", "accepted"] {
            if let Some(v) = status_map.get(key)
                && !v.is_boolean()
            {
                return Err(schema_error(&format!(
                    "status.{key} 类型不符（必须为 bool）。"
                )));
            }
        }
    }

    if let Some(payload) = map.get("payload")
        && !payload.is_object()
    {
        return Err(schema_error("payload 类型不符（必须为对象）。"));
    }

    let path_str = map
        .get("manifest_path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let bytes = std::fs::read(Path::new(path_str)).map_err(|err| {
        schema_error(&format!(
            "manifest_path 指向的 manifest 文件不可读（缺少）：{path_str}（{err}）"
        ))
    })?;
    let actual = sha256_hex(&bytes);
    if actual != manifest_sha {
        return Err(schema_error(
            "manifest_sha256 不符（stale）：manifest 字节已变化，请重新生成 capsule。",
        ));
    }

    Ok(canonical_json_sha256(manifest))
}
