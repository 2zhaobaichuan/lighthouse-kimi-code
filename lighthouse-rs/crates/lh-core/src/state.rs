use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::atomic::{save_json_atomic, with_suffix};
use crate::error::{Error, Result};
use crate::js::{js_number, js_truthy};
use crate::paths::{Paths, STATE_VERSION};
use crate::time_util::now_ms;

pub const PRUNE_MAX_SESSIONS: usize = 200;
pub const PRUNE_MAX_GOALS: usize = 200;
pub const PRUNE_MAX_HANDOFFS: usize = 50;
pub const PRUNE_MAX_AGE_MS: i64 = 7 * 24 * 3600 * 1000;

/// The 13 alert keys from `DEFAULTS.alerts` (lib.mjs:152-168), in declaration order.
pub const ALERT_KEYS: [&str; 13] = [
    "soft",
    "stop",
    "unknown_limit",
    "last_pct",
    "soft_band",
    "last_soft_pct",
    "soft_count",
    "stop_blocks",
    "last_stop_block_at",
    "measure_invalid_at",
    "measure_invalid_count",
    "measure_blocks",
    "last_measure_source",
];

pub fn empty_alerts_map() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("soft".into(), Value::Bool(false));
    m.insert("stop".into(), Value::Bool(false));
    m.insert("unknown_limit".into(), Value::Bool(false));
    m.insert("last_pct".into(), Value::Null);
    m.insert("soft_band".into(), Value::Null);
    m.insert("last_soft_pct".into(), Value::Null);
    m.insert("soft_count".into(), Value::from(0));
    m.insert("stop_blocks".into(), Value::from(0));
    m.insert("last_stop_block_at".into(), Value::from(0));
    m.insert("measure_invalid_at".into(), Value::from(0));
    m.insert("measure_invalid_count".into(), Value::from(0));
    m.insert("measure_blocks".into(), Value::from(0));
    m.insert("last_measure_source".into(), Value::Null);
    m
}

/// Alert counters/state; keeps any unknown keys. Always carries the 13 defaults after load.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Alerts {
    pub fields: Map<String, Value>,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            fields: empty_alerts_map(),
        }
    }
}

impl Alerts {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.fields.get(key).and_then(Value::as_bool)
    }

    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.fields.get(key).and_then(Value::as_f64)
    }

    pub fn set(&mut self, key: &str, value: impl Into<Value>) {
        self.fields.insert(key.to_string(), value.into());
    }
}

/// A goal record: preserves every field, including ones unknown to this version.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Goal {
    pub fields: Map<String, Value>,
}

impl Goal {
    pub fn new(fields: Map<String, Value>) -> Self {
        Self { fields }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.fields.get_mut(key)
    }

    pub fn id(&self) -> Option<&str> {
        self.fields.get("id").and_then(Value::as_str)
    }

    pub fn project_root(&self) -> Option<&str> {
        self.fields.get("project_root").and_then(Value::as_str)
    }

    pub fn archive_path(&self) -> Option<&str> {
        self.fields.get("archive_path").and_then(Value::as_str)
    }

    /// `Number(updated_at) || 0`
    pub fn updated_at(&self) -> f64 {
        self.fields
            .get("updated_at")
            .map(js_number)
            .filter(|n| *n != 0.0)
            .unwrap_or(0.0)
    }
}

/// A handoff record: preserves every field, including ones unknown to this version.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Handoff {
    pub fields: Map<String, Value>,
}

impl Handoff {
    pub fn new(fields: Map<String, Value>) -> Self {
        Self { fields }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Active,
    HandedOff,
    Ended,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Active => "active",
            SessionStatus::HandedOff => "handed_off",
            SessionStatus::Ended => "ended",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub status: SessionStatus,
    #[serde(default)]
    pub alerts: Alerts,
    #[serde(default)]
    pub measure: Option<Map<String, Value>>,
    #[serde(default)]
    pub subagents: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            status: SessionStatus::Active,
            alerts: Alerts::default(),
            measure: None,
            subagents: Map::new(),
            extra: Map::new(),
        }
    }
}

impl Session {
    /// `Number(last_seen) || 0` (matches Node's `(sess.last_seen || 0)` for numeric input).
    pub fn last_seen(&self) -> f64 {
        self.extra.get("last_seen").map(js_number).unwrap_or(0.0)
    }

    pub fn goal_id(&self) -> Option<&str> {
        self.extra.get("goal_id").and_then(Value::as_str)
    }

    pub fn get_extra(&self, key: &str) -> Option<&Value> {
        self.extra.get(key)
    }

    pub fn set_extra(&mut self, key: &str, value: impl Into<Value>) {
        self.extra.insert(key.to_string(), value.into());
    }
}

/// `state.json` v3 with unknown fields preserved at every level.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub version: u64,
    pub current: Option<String>,
    pub sessions: BTreeMap<String, Session>,
    pub goals: BTreeMap<String, Goal>,
    pub handoffs: Vec<Handoff>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for State {
    fn default() -> Self {
        Self::empty()
    }
}

impl State {
    pub fn empty() -> Self {
        Self {
            version: STATE_VERSION,
            current: None,
            sessions: BTreeMap::new(),
            goals: BTreeMap::new(),
            handoffs: Vec::new(),
            extra: Map::new(),
        }
    }
}

fn read_json_value(path: &std::path::Path) -> std::result::Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Value>(&text).map_err(|err| err.to_string()),
        Err(err) => Err(err.to_string()),
    }
}

fn invalid_structure(paths: &Paths) -> Error {
    Error::new(format!(
        "灯塔状态结构无效：{}；已拒绝按空状态继续。",
        paths.state_file.display()
    ))
}

fn merge_alerts(existing: Option<&Value>) -> Value {
    let mut map = empty_alerts_map();
    if let Some(Value::Object(existing_map)) = existing {
        for (k, v) in existing_map {
            map.insert(k.clone(), v.clone());
        }
    }
    Value::Object(map)
}

/// `loadState` (lib.mjs:285-329). `now` is epoch ms and injectable for tests.
pub fn load_state(paths: &Paths) -> Result<State> {
    load_state_with_now(paths, now_ms())
}

pub fn load_state_with_now(paths: &Paths, now: i64) -> Result<State> {
    paths.ensure_dirs()?;
    let mut raw: Option<Value> = None;
    if paths.state_file.exists() {
        match read_json_value(&paths.state_file) {
            Ok(v) => raw = Some(v),
            Err(primary_err) => {
                let bak = with_suffix(&paths.state_file, ".bak");
                match read_json_value(&bak) {
                    Ok(v) => raw = Some(v),
                    Err(backup_err) => {
                        return Err(Error::new(format!(
                            "灯塔状态及备份均不可读：{}（{}；备份：{}）。已拒绝用空状态覆盖。",
                            paths.state_file.display(),
                            primary_err,
                            backup_err
                        )));
                    }
                }
            }
        }
    }
    let Some(raw) = raw else {
        return Ok(State::empty());
    };
    let Some(raw_obj) = raw.as_object() else {
        return Err(invalid_structure(paths));
    };
    if !matches!(raw_obj.get("sessions"), Some(Value::Object(_))) {
        return Err(invalid_structure(paths));
    }
    normalize_state_obj(raw_obj.clone(), now, paths)
}

fn normalize_state_obj(mut obj: Map<String, Value>, now: i64, paths: &Paths) -> Result<State> {
    let version = match obj.get("version") {
        None => STATE_VERSION,
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) => v,
            None => return Err(invalid_structure(paths)),
        },
        Some(_) => return Err(invalid_structure(paths)),
    };
    obj.insert("version".into(), Value::from(version));
    if !matches!(obj.get("handoffs"), Some(Value::Array(_))) {
        obj.insert("handoffs".into(), Value::Array(Vec::new()));
    }
    if !matches!(obj.get("goals"), Some(Value::Object(_))) {
        obj.insert("goals".into(), Value::Object(Map::new()));
    }

    let Some(Value::Object(session_map)) = obj.get_mut("sessions") else {
        return Err(invalid_structure(paths));
    };
    let mut remove_ids: Vec<String> = Vec::new();
    for (id, sess) in session_map.iter_mut() {
        let Some(sobj) = sess.as_object_mut() else {
            remove_ids.push(id.clone());
            continue;
        };

        let merged = merge_alerts(sobj.get("alerts"));
        sobj.insert("alerts".into(), merged);

        let status_ok = matches!(
            sobj.get("status"),
            Some(Value::String(s)) if matches!(s.as_str(), "active" | "handed_off" | "ended")
        );
        if !status_ok {
            sobj.insert("status".into(), Value::String("active".into()));
        }

        if !matches!(sobj.get("measure"), Some(Value::Object(_))) {
            sobj.insert("measure".into(), Value::Null);
        }

        if !matches!(sobj.get("subagents"), Some(Value::Object(_))) {
            sobj.insert("subagents".into(), Value::Object(Map::new()));
        }
        if let Some(Value::Object(subs)) = sobj.get_mut("subagents") {
            let mut delete: Vec<String> = Vec::new();
            for (name, v) in subs.iter() {
                if name.is_empty() || !v.is_object() {
                    delete.push(name.clone());
                }
            }
            for name in delete {
                subs.remove(&name);
            }
        }

        if let Some(skip_val) = sobj.get("skip_until")
            && js_truthy(skip_val)
        {
            let skip_ms = js_number(skip_val);
            if skip_ms < now as f64 {
                sobj.insert("skip_until".into(), Value::from(0));
                sobj.insert("skip_reason".into(), Value::Null);
                sobj.insert("alerts".into(), Value::Object(empty_alerts_map()));
            }
        }
    }
    for id in remove_ids {
        session_map.remove(&id);
    }

    let current_ok = match (obj.get("current"), obj.get("sessions")) {
        (Some(Value::String(cur)), Some(Value::Object(session_map))) => {
            session_map.contains_key(cur)
        }
        _ => false,
    };
    if !current_ok {
        obj.insert("current".into(), Value::Null);
    }

    serde_json::from_value::<State>(Value::Object(obj)).map_err(|_| invalid_structure(paths))
}

pub fn save_state(paths: &Paths, state: &State) -> Result<()> {
    let mut migrated = state.clone();
    crate::state_v4::migrate_state_v4(&mut migrated);
    save_json_atomic(paths, &paths.state_file, &migrated)
}

/// `pruneState` (lib.mjs:404-430).
pub fn prune_state(state: &mut State, now: i64) {
    let current = state.current.clone();

    let mut remove_ids: Vec<String> = Vec::new();
    for (id, sess) in &state.sessions {
        if current.as_deref() == Some(id.as_str()) {
            continue;
        }
        if (now as f64) - sess.last_seen() > PRUNE_MAX_AGE_MS as f64 {
            remove_ids.push(id.clone());
        }
    }
    for id in remove_ids {
        state.sessions.remove(&id);
    }

    if state.sessions.len() > PRUNE_MAX_SESSIONS {
        let mut ids: Vec<String> = state.sessions.keys().cloned().collect();
        ids.sort_by(|a, b| {
            let la = state.sessions.get(a).map(Session::last_seen).unwrap_or(0.0);
            let lb = state.sessions.get(b).map(Session::last_seen).unwrap_or(0.0);
            la.partial_cmp(&lb).unwrap_or(std::cmp::Ordering::Equal)
        });
        let excess = ids.len() - PRUNE_MAX_SESSIONS;
        for id in ids.into_iter().take(excess) {
            if current.as_deref() != Some(id.as_str()) {
                state.sessions.remove(&id);
            }
        }
    }

    if state.goals.len() > PRUNE_MAX_GOALS {
        let mut referenced: HashSet<String> = HashSet::new();
        for sess in state.sessions.values() {
            if let Some(gid) = sess.goal_id()
                && !gid.is_empty()
            {
                referenced.insert(gid.to_string());
            }
        }
        let mut goal_ids: Vec<String> = state.goals.keys().cloned().collect();
        goal_ids.sort_by(|a, b| {
            let ua = state.goals.get(a).map(Goal::updated_at).unwrap_or(0.0);
            let ub = state.goals.get(b).map(Goal::updated_at).unwrap_or(0.0);
            ua.partial_cmp(&ub).unwrap_or(std::cmp::Ordering::Equal)
        });
        for id in goal_ids {
            if state.goals.len() <= PRUNE_MAX_GOALS {
                break;
            }
            if !referenced.contains(&id) {
                state.goals.remove(&id);
            }
        }
    }

    if state.handoffs.len() > PRUNE_MAX_HANDOFFS {
        let drop_count = state.handoffs.len() - PRUNE_MAX_HANDOFFS;
        state.handoffs.drain(0..drop_count);
    }

    if let Some(cur) = &state.current
        && !state.sessions.contains_key(cur)
    {
        state.current = None;
    }
}
