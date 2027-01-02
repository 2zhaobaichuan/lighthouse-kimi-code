//! Governance sub-objects persisted under `state.sessions[<sid>].extra` (intent / induction /
//! scope) and their whitelisted state helpers.

use std::collections::BTreeMap;

use lh_intent::{
    OUT_OF_SCOPE_DETAIL_PREFIX, ScopeLimits, SettledFileRecord, UNBATCHED_DETAIL_PREFIX,
    ViolationResolutionItem, check_is_normal_budget_code, normalize_gap_code,
    normalize_violation_resolutions,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::Autonomy;
use crate::state::Session;

pub const LEDGER_MAX: usize = 200;

pub const INTENT_FIELDS: [&str; 8] = [
    "gate",
    "mode",
    "dialogue_mode",
    "stop_blocked_once",
    "intent_missing_notified",
    "asks_remaining",
    "audit_file",
    "updated_at",
];

pub const INDUCTION_FIELDS: [&str; 6] = [
    "prompted",
    "last_audit_file",
    "induction_hash",
    "count",
    "task_count",
    "updated_at",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LimitsJson {
    pub max_files: u64,
    pub max_loc: u64,
    pub task_total_files: u64,
    pub task_total_loc: u64,
    pub max_scope_extensions: u64,
}

impl Default for LimitsJson {
    fn default() -> Self {
        let d = ScopeLimits::default();
        Self {
            max_files: d.max_files,
            max_loc: d.max_loc,
            task_total_files: d.task_total_files,
            task_total_loc: d.task_total_loc,
            max_scope_extensions: d.max_scope_extensions,
        }
    }
}

impl LimitsJson {
    pub fn from_limits(limits: &ScopeLimits) -> Self {
        Self {
            max_files: limits.max_files,
            max_loc: limits.max_loc,
            task_total_files: limits.task_total_files,
            task_total_loc: limits.task_total_loc,
            max_scope_extensions: limits.max_scope_extensions,
        }
    }

    pub fn to_limits(&self) -> ScopeLimits {
        ScopeLimits {
            max_files: self.max_files,
            max_loc: self.max_loc,
            task_total_files: self.task_total_files,
            task_total_loc: self.task_total_loc,
            max_scope_extensions: self.max_scope_extensions,
        }
    }

    pub fn from_autonomy(autonomy: &Autonomy) -> Self {
        Self {
            max_files: autonomy.max_files,
            max_loc: autonomy.max_loc,
            task_total_files: autonomy.task_total_files,
            task_total_loc: autonomy.task_total_loc,
            max_scope_extensions: autonomy.max_scope_extensions,
        }
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct BudgetUsed {
    pub files: u64,
    pub loc: u64,
    pub extensions: u64,
    pub task_total_files: u64,
    pub task_total_loc: u64,
    pub declared_file_entries: u64,
}

impl BudgetUsed {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ScopeSnapshot {
    pub paths: Vec<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Violation {
    pub kind: String,
    pub detail: String,
    pub at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    pub resolved: bool,
}

impl Violation {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Extracts the normalized relative path carried by out_of_scope / unbatched_write details.
    pub fn path_in_detail(&self) -> Option<&str> {
        let stripped = match self.kind.as_str() {
            "out_of_scope" => self.detail.strip_prefix(OUT_OF_SCOPE_DETAIL_PREFIX),
            "unbatched_write" => self.detail.strip_prefix(UNBATCHED_DETAIL_PREFIX),
            _ => None,
        }?;
        if stripped.is_empty() {
            None
        } else {
            Some(stripped)
        }
    }
}

fn default_batch_status() -> String {
    "open".to_string()
}

fn default_batch_purpose() -> String {
    "task_product".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BatchRecord {
    pub batch_id: String,
    pub batch_index: u64,
    pub scope_id: String,
    pub paths: Vec<String>,
    pub estimated_files: u64,
    pub estimated_loc: u64,
    pub actual_paths: Vec<String>,
    pub evidence: Option<Value>,
    #[serde(default = "default_batch_status")]
    pub status: String,
    #[serde(default = "default_batch_purpose")]
    pub purpose: String,
    #[serde(default)]
    pub delete_confirmed: bool,
    #[serde(default)]
    pub created_at: i64,
}

impl Default for BatchRecord {
    fn default() -> Self {
        Self {
            batch_id: String::new(),
            batch_index: 0,
            scope_id: String::new(),
            paths: Vec::new(),
            estimated_files: 0,
            estimated_loc: 0,
            actual_paths: Vec::new(),
            evidence: None,
            status: default_batch_status(),
            purpose: default_batch_purpose(),
            delete_confirmed: false,
            created_at: 0,
        }
    }
}

impl BatchRecord {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

fn default_next_batch_index() -> u64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScopeState {
    pub task_id: Option<String>,
    pub scope_id: Option<String>,
    pub scope_ids: Vec<String>,
    pub scopes: BTreeMap<String, ScopeSnapshot>,
    pub paths: Vec<String>,
    pub effective_limits: LimitsJson,
    pub budget_used: BudgetUsed,
    pub vcs_state: Option<String>,
    pub backup_path: Option<String>,
    pub downgraded_advisory: bool,
    #[serde(default = "default_next_batch_index")]
    pub next_batch_index: u64,
    pub open_batch_id: Option<String>,
    pub batches: Vec<BatchRecord>,
    pub violations: Vec<Violation>,
    pub stop_violation_blocked_once: bool,
    pub ledger: Vec<Value>,
    pub updated_at: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for ScopeState {
    fn default() -> Self {
        Self {
            task_id: None,
            scope_id: None,
            scope_ids: Vec::new(),
            scopes: BTreeMap::new(),
            paths: Vec::new(),
            effective_limits: LimitsJson::default(),
            budget_used: BudgetUsed::default(),
            vcs_state: None,
            backup_path: None,
            downgraded_advisory: false,
            next_batch_index: 1,
            open_batch_id: None,
            batches: Vec::new(),
            violations: Vec::new(),
            stop_violation_blocked_once: false,
            ledger: Vec::new(),
            updated_at: 0,
            extra: Map::new(),
        }
    }
}

impl ScopeState {
    pub fn push_ledger(&mut self, entry: Value) {
        self.ledger.push(entry);
        if self.ledger.len() > LEDGER_MAX {
            let drop_count = self.ledger.len() - LEDGER_MAX;
            self.ledger.drain(0..drop_count);
        }
    }

    /// Pushes a violation: only newly created unresolved write-set violations
    /// (`out_of_scope`/`unbatched_write`/`task_total_exceeded` with `resolved:false`) set
    /// `downgraded_advisory=true`. Audit/info items (`deny_action:*`, `loc_deviation`,
    /// `estimate_exceeded`, any `resolved:true` entry) never degrade. Unresolved `out_of_scope`
    /// and `unbatched_write` merge only with an existing unresolved item of same kind/detail.
    pub fn push_violation(&mut self, violation: Violation) {
        if !violation.resolved
            && matches!(
                violation.kind.as_str(),
                "out_of_scope" | "unbatched_write" | "task_total_exceeded"
            )
        {
            self.downgraded_advisory = true;
        }
        if !violation.resolved
            && (violation.kind == "out_of_scope" || violation.kind == "unbatched_write")
        {
            if let Some(existing) = self
                .violations
                .iter_mut()
                .find(|v| !v.resolved && v.kind == violation.kind && v.detail == violation.detail)
            {
                existing.at = violation.at;
            } else {
                self.violations.push(violation);
            }
        } else {
            self.violations.push(violation);
        }
        self.enforce_violations_cap();
    }

    /// Open batch whose declared `paths` contains `rel` (highest `batch_index` on ties/multiple).
    pub fn open_batch_for_path(&self, rel: &str) -> Option<&BatchRecord> {
        self.batches
            .iter()
            .filter(|b| {
                b.status == "open" && b.paths.iter().any(|p| lh_intent::check_paths_equal(p, rel))
            })
            .max_by_key(|b| b.batch_index)
    }

    /// Current open batch: `open_batch_id` when it still points to an open batch, else fallback to
    /// the open batch with highest `batch_index`, or `None` when no batch is open.
    pub fn open_batch(&self) -> Option<&BatchRecord> {
        self.open_batch_id
            .as_deref()
            .and_then(|id| {
                self.batches
                    .iter()
                    .find(|b| b.batch_id == id && b.status == "open")
            })
            .or_else(|| {
                self.batches
                    .iter()
                    .filter(|b| b.status == "open")
                    .max_by_key(|b| b.batch_index)
            })
    }

    /// Unified Pre/Post batch attribution: open batch declaring `rel`, else current `open_batch()`
    /// (so in-scope planned or unplanned writes under an existing open batch belong to that batch,
    /// while out-of-scope paths are handled by callers before attribution).
    pub fn resolve_open_batch_for_path(&self, rel: &str) -> Option<&BatchRecord> {
        self.open_batch_for_path(rel).or_else(|| self.open_batch())
    }

    /// One-way resolution pass driven by lh-intent pure rules (never flips true back to false),
    /// then enforces the violations cap. `begin_at` uses batch open `created_at` (falling back to
    /// settle `recorded_at` for legacy batches with `created_at == 0`); `settled_batch_ids`
    /// carries all `status=="settled"` batch ids for `task_total_exceeded` convergence.
    pub fn reconcile_violations(&mut self) {
        let items: Vec<ViolationResolutionItem> = self
            .violations
            .iter()
            .map(|v| ViolationResolutionItem {
                kind: v.kind.clone(),
                path: v.path_in_detail().map(str::to_string),
                at: v.at,
                resolved: v.resolved,
                batch_id: v.batch_id.clone(),
            })
            .collect();
        let mut settled_files: Vec<SettledFileRecord> = Vec::new();
        let mut settled_batch_ids: Vec<String> = Vec::new();
        for batch in &self.batches {
            if batch.status != "settled" {
                continue;
            }
            settled_batch_ids.push(batch.batch_id.clone());
            let Some(ev) = batch.evidence.as_ref().and_then(Value::as_object) else {
                continue;
            };
            let recorded_at = ev.get("recorded_at").and_then(Value::as_i64).unwrap_or(0);
            let begin_at = if batch.created_at > 0 {
                batch.created_at
            } else {
                recorded_at
            };
            if let Some(files) = ev.get("files_changed").and_then(Value::as_array) {
                for f in files.iter().filter_map(Value::as_str) {
                    settled_files.push(SettledFileRecord {
                        path: f.to_string(),
                        recorded_at,
                        begin_at,
                    });
                }
            }
        }
        let resolved = normalize_violation_resolutions(
            &items,
            &self.paths,
            &settled_files,
            &settled_batch_ids,
        );
        for (violation, flag) in self.violations.iter_mut().zip(resolved) {
            violation.resolved = flag;
        }
        self.enforce_violations_cap();
    }
}

pub fn read_scope(sess: &Session) -> Option<ScopeState> {
    let value = sess.extra.get("scope")?;
    if !value.is_object() {
        return None;
    }
    serde_json::from_value::<ScopeState>(value.clone()).ok()
}

pub fn write_scope(sess: &mut Session, scope: &ScopeState) {
    let value = serde_json::to_value(scope).unwrap_or(Value::Null);
    sess.extra.insert("scope".to_string(), value);
}

pub fn read_intent_obj(sess: &Session) -> Option<Map<String, Value>> {
    sess.extra.get("intent").and_then(Value::as_object).cloned()
}

pub fn write_intent_obj(sess: &mut Session, obj: &Map<String, Value>) {
    sess.extra
        .insert("intent".to_string(), Value::Object(obj.clone()));
}

pub fn read_induction_obj(sess: &Session) -> Option<Map<String, Value>> {
    sess.extra
        .get("induction")
        .and_then(Value::as_object)
        .cloned()
}

pub fn write_induction_obj(sess: &mut Session, obj: &Map<String, Value>) {
    sess.extra
        .insert("induction".to_string(), Value::Object(obj.clone()));
}

pub fn intent_bool(obj: Option<&Map<String, Value>>, key: &str) -> bool {
    obj.and_then(|o| o.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn intent_str<'a>(obj: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    obj.and_then(|o| o.get(key)).and_then(Value::as_str)
}

pub fn intent_u64(obj: Option<&Map<String, Value>>, key: &str) -> i64 {
    obj.and_then(|o| o.get(key))
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .map(|n| n as i64)
        .unwrap_or(0)
}

pub fn read_asks_remaining(obj: Option<&Map<String, Value>>) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    if let Some(map) = obj
        .and_then(|o| o.get("asks_remaining"))
        .and_then(Value::as_object)
    {
        for (key, value) in map {
            if let Some(code) = normalize_gap_code(key)
                && check_is_normal_budget_code(code)
                && let Some(n) = value.as_f64()
                && n.is_finite()
            {
                let clamped = if n < 0.0 { 0 } else { n.floor() as u64 };
                out.insert(code.to_string(), clamped);
            }
        }
    }
    out
}

pub fn asks_to_value(asks: &BTreeMap<String, u64>) -> Value {
    let mut map = Map::new();
    for (key, value) in asks {
        map.insert(key.clone(), Value::from(*value));
    }
    Value::Object(map)
}

/// Writes the intent whitelist: `updates` fields override, other whitelisted fields
/// are carried from `existing`; unknown keys (including legacy `intent_prompted`) are dropped.
pub fn merge_intent_whitelist(
    existing: Option<&Map<String, Value>>,
    updates: &Map<String, Value>,
    updated_at: i64,
) -> Map<String, Value> {
    let mut out = Map::new();
    for field in INTENT_FIELDS {
        if field == "updated_at" {
            continue;
        }
        if let Some(v) = updates.get(field) {
            out.insert(field.to_string(), v.clone());
        } else if let Some(v) = existing.and_then(|o| o.get(field)) {
            out.insert(field.to_string(), v.clone());
        }
    }
    for key in ["stop_blocked_once", "intent_missing_notified"] {
        if !out.contains_key(key) {
            out.insert(key.to_string(), Value::Bool(false));
        }
    }
    if !out.contains_key("asks_remaining") {
        out.insert("asks_remaining".into(), Value::Object(Map::new()));
    }
    if let Some(Value::String(mode)) = out.get("mode")
        && mode != "ask"
        && mode != "self_fill"
    {
        out.remove("mode");
    }
    out.insert("updated_at".into(), Value::from(updated_at));
    out
}

pub const VIOLATIONS_MAX: usize = 200;

impl ScopeState {
    fn enforce_violations_cap(&mut self) {
        while self.violations.len() > VIOLATIONS_MAX {
            let victim = self
                .violations
                .iter()
                .enumerate()
                .filter(|(_, v)| v.resolved)
                .min_by_key(|(idx, v)| (v.at, *idx))
                .or_else(|| {
                    self.violations
                        .iter()
                        .enumerate()
                        .min_by_key(|(idx, v)| (v.at, *idx))
                })
                .map(|(idx, _)| idx);
            let Some(idx) = victim else {
                break;
            };
            self.violations.remove(idx);
        }
    }
}

pub fn current_out_of_scope_paths(scope: &ScopeState) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for v in &scope.violations {
        if !v.resolved
            && v.kind == "out_of_scope"
            && let Some(p) = v.path_in_detail()
            && !lh_intent::check_path_in_scope(&scope.paths, p)
        {
            out.insert(p.to_string());
        }
    }
    out.into_iter().collect()
}

pub fn current_unbatched_write_paths(scope: &ScopeState) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for v in &scope.violations {
        if !v.resolved
            && v.kind == "unbatched_write"
            && let Some(p) = v.path_in_detail()
        {
            out.insert(p.to_string());
        }
    }
    out.into_iter().collect()
}
