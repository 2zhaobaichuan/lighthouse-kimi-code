use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::js::{js_number, js_string};
use crate::paths::{Paths, is_absolute_path, resolve_path};

pub const DEFAULT_THRESHOLD: f64 = 0.5;
pub const DEFAULT_LAUNCH: Launch = Launch::Api;
pub const DEFAULT_ENFORCE: Enforce = Enforce::Once;
pub const DEFAULT_RELAY_REQUIRE_CONTEXT: bool = true;
pub const DEFAULT_REMINDER_STEP_PCT: u64 = 5;
pub const DEFAULT_FRESHNESS_MS: u64 = 300_000;
pub const DEFAULT_WIRE_ACTIVE_MS: u64 = 300_000;
pub const DEFAULT_PRODUCTION_WIRE_ACTIVE_MS: u64 = 1_800_000;
pub const DEFAULT_STALE_REMIND_MS: u64 = 600_000;
pub const DEFAULT_STALE_BLOCK_MS: u64 = 1_200_000;
pub const DEFAULT_STALE_REMIND_INTERVAL_MS: u64 = 300_000;
pub const DEFAULT_UNKNOWN_LIMIT_WARN_TOKENS: u64 = 200_000;
pub const DEFAULT_LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const DEFAULT_LOG_KEEP: u64 = 3;
pub const DEFAULT_STATE_LOCK_TIMEOUT_MS: u64 = 3_000;
pub const DEFAULT_API_TIMEOUT_MS: u64 = 6_000;
pub const DEFAULT_API_ATTEMPTS: u64 = 2;

/// The 28 known config keys (19 pre-L10 + 7 governance + 1 trace + 1 continuation).
pub const KNOWN_KEYS: [&str; 28] = [
    "threshold",
    "model_limit",
    "launch",
    "enforce",
    "relay_require_context",
    "excluded_paths",
    "reminder_step_pct",
    "freshness_ms",
    "wire_active_ms",
    "production_wire_active_ms",
    "stale_remind_ms",
    "stale_block_ms",
    "stale_remind_interval_ms",
    "unknown_limit_warn_tokens",
    "log_max_bytes",
    "log_keep",
    "state_lock_timeout_ms",
    "api_timeout_ms",
    "api_attempts",
    "governance_enabled",
    "intent_gate",
    "intent_gate_ask_budget",
    "intent_gate_scope_default",
    "write_scope_enforce",
    "autonomy",
    "deny_actions",
    "trace_enabled",
    "continuation_enabled",
];

pub const DEFAULT_GOVERNANCE_ENABLED: bool = true;
pub const DEFAULT_TRACE_ENABLED: bool = true;
pub const DEFAULT_CONTINUATION_ENABLED: bool = true;
pub const DEFAULT_INTENT_GATE_ASK_BUDGET: u64 = 3;
pub const DEFAULT_AUTONOMY_MAX_FILES: u64 = 12;
pub const DEFAULT_AUTONOMY_MAX_LOC: u64 = 400;
pub const DEFAULT_AUTONOMY_TASK_TOTAL_FILES: u64 = 40;
pub const DEFAULT_AUTONOMY_TASK_TOTAL_LOC: u64 = 1200;
pub const DEFAULT_AUTONOMY_MAX_SCOPE_EXTENSIONS: u64 = 3;
pub const DEFAULT_BACKUP_DIR: &str = ".lighthouse/backup/";
pub const DEFAULT_BACKUP_KEEP: u64 = 10;
pub const DEFAULT_DENY_ACTIONS: [&str; 6] = [
    "git_push",
    "publish",
    "reset_hard",
    "credential_write",
    "dependency_change",
    "delete_non_temp",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentGate {
    Ask,
    SelfFill,
    Off,
}

impl IntentGate {
    pub fn as_str(self) -> &'static str {
        match self {
            IntentGate::Ask => "ask",
            IntentGate::SelfFill => "self_fill",
            IntentGate::Off => "off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentScope {
    Session,
    Global,
}

impl IntentScope {
    pub fn as_str(self) -> &'static str {
        match self {
            IntentScope::Session => "session",
            IntentScope::Global => "global",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteScopeEnforce {
    Advisory,
    Strict,
}

impl WriteScopeEnforce {
    pub fn as_str(self) -> &'static str {
        match self {
            WriteScopeEnforce::Advisory => "advisory",
            WriteScopeEnforce::Strict => "strict",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VcsRequirement {
    PreferVcs,
    RequireVcs,
    NeverCheck,
}

impl VcsRequirement {
    pub fn as_str(self) -> &'static str {
        match self {
            VcsRequirement::PreferVcs => "prefer_vcs",
            VcsRequirement::RequireVcs => "require_vcs",
            VcsRequirement::NeverCheck => "never_check",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Autonomy {
    pub cleanup: bool,
    pub refactor: bool,
    pub bugfix: bool,
    pub max_files: u64,
    pub max_loc: u64,
    pub task_total_files: u64,
    pub task_total_loc: u64,
    pub max_scope_extensions: u64,
    pub vcs_requirement: VcsRequirement,
    pub backup_dir: String,
    pub backup_keep: u64,
    pub backup_exclude: Vec<String>,
}

impl Default for Autonomy {
    fn default() -> Self {
        Self {
            cleanup: true,
            refactor: true,
            bugfix: true,
            max_files: DEFAULT_AUTONOMY_MAX_FILES,
            max_loc: DEFAULT_AUTONOMY_MAX_LOC,
            task_total_files: DEFAULT_AUTONOMY_TASK_TOTAL_FILES,
            task_total_loc: DEFAULT_AUTONOMY_TASK_TOTAL_LOC,
            max_scope_extensions: DEFAULT_AUTONOMY_MAX_SCOPE_EXTENSIONS,
            vcs_requirement: VcsRequirement::PreferVcs,
            backup_dir: DEFAULT_BACKUP_DIR.to_string(),
            backup_keep: DEFAULT_BACKUP_KEEP,
            backup_exclude: Vec::new(),
        }
    }
}

const POSITIVE_FLOOR_KEYS: [&str; 11] = [
    "unknown_limit_warn_tokens",
    "log_max_bytes",
    "state_lock_timeout_ms",
    "api_timeout_ms",
    "api_attempts",
    "freshness_ms",
    "wire_active_ms",
    "stale_remind_ms",
    "stale_block_ms",
    "stale_remind_interval_ms",
    "production_wire_active_ms",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Launch {
    Api,
    Cli,
    None,
}

impl Launch {
    pub fn as_str(self) -> &'static str {
        match self {
            Launch::Api => "api",
            Launch::Cli => "cli",
            Launch::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Enforce {
    #[serde(rename = "once")]
    Once,
    #[serde(rename = "every-turn")]
    EveryTurn,
}

impl Enforce {
    pub fn as_str(self) -> &'static str {
        match self {
            Enforce::Once => "once",
            Enforce::EveryTurn => "every-turn",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub threshold: f64,
    pub model_limit: Option<f64>,
    pub launch: Launch,
    pub enforce: Enforce,
    pub relay_require_context: bool,
    pub excluded_paths: Vec<PathBuf>,
    pub reminder_step_pct: u64,
    pub freshness_ms: u64,
    pub wire_active_ms: u64,
    pub production_wire_active_ms: u64,
    pub stale_remind_ms: u64,
    pub stale_block_ms: u64,
    pub stale_remind_interval_ms: u64,
    pub unknown_limit_warn_tokens: u64,
    pub log_max_bytes: u64,
    pub log_keep: u64,
    pub state_lock_timeout_ms: u64,
    pub api_timeout_ms: u64,
    pub api_attempts: u64,
    pub governance_enabled: bool,
    pub intent_gate: IntentGate,
    pub intent_gate_ask_budget: u64,
    pub intent_gate_scope_default: IntentScope,
    pub write_scope_enforce: WriteScopeEnforce,
    pub autonomy: Autonomy,
    pub deny_actions: Vec<String>,
    pub trace_enabled: bool,
    pub continuation_enabled: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            threshold: DEFAULT_THRESHOLD,
            model_limit: None,
            launch: DEFAULT_LAUNCH,
            enforce: DEFAULT_ENFORCE,
            relay_require_context: DEFAULT_RELAY_REQUIRE_CONTEXT,
            excluded_paths: Vec::new(),
            reminder_step_pct: DEFAULT_REMINDER_STEP_PCT,
            freshness_ms: DEFAULT_FRESHNESS_MS,
            wire_active_ms: DEFAULT_WIRE_ACTIVE_MS,
            production_wire_active_ms: DEFAULT_PRODUCTION_WIRE_ACTIVE_MS,
            stale_remind_ms: DEFAULT_STALE_REMIND_MS,
            stale_block_ms: DEFAULT_STALE_BLOCK_MS,
            stale_remind_interval_ms: DEFAULT_STALE_REMIND_INTERVAL_MS,
            unknown_limit_warn_tokens: DEFAULT_UNKNOWN_LIMIT_WARN_TOKENS,
            log_max_bytes: DEFAULT_LOG_MAX_BYTES,
            log_keep: DEFAULT_LOG_KEEP,
            state_lock_timeout_ms: DEFAULT_STATE_LOCK_TIMEOUT_MS,
            api_timeout_ms: DEFAULT_API_TIMEOUT_MS,
            api_attempts: DEFAULT_API_ATTEMPTS,
            governance_enabled: DEFAULT_GOVERNANCE_ENABLED,
            intent_gate: IntentGate::Ask,
            intent_gate_ask_budget: DEFAULT_INTENT_GATE_ASK_BUDGET,
            intent_gate_scope_default: IntentScope::Session,
            write_scope_enforce: WriteScopeEnforce::Advisory,
            autonomy: Autonomy::default(),
            deny_actions: DEFAULT_DENY_ACTIONS.iter().map(|s| s.to_string()).collect(),
            trace_enabled: DEFAULT_TRACE_ENABLED,
            continuation_enabled: DEFAULT_CONTINUATION_ENABLED,
            extra: Map::new(),
        }
    }
}

impl Config {
    /// Optional unknown key `relay_require_work_line`: only a literal `true` enables it.
    pub fn relay_require_work_line(&self) -> bool {
        matches!(
            self.extra.get("relay_require_work_line"),
            Some(Value::Bool(true))
        )
    }

    /// Optional unknown key `subagent_wait_guard`: enabled by default, only literal `false` disables it.
    pub fn subagent_wait_guard_enabled(&self) -> bool {
        !matches!(
            self.extra.get("subagent_wait_guard"),
            Some(Value::Bool(false))
        )
    }

    /// Optional unknown key `boss_requirement_guard`: enabled by default, only literal `false` disables it.
    pub fn boss_requirement_guard_enabled(&self) -> bool {
        !matches!(
            self.extra.get("boss_requirement_guard"),
            Some(Value::Bool(false))
        )
    }

    /// Optional unknown key `subagent_parallel_approved`: only literal `true` approves parallel work.
    pub fn subagent_parallel_approved(&self) -> bool {
        matches!(
            self.extra.get("subagent_parallel_approved"),
            Some(Value::Bool(true))
        )
    }

    pub fn extra_value(&self, key: &str) -> Option<&Value> {
        self.extra.get(key)
    }
}

fn u64_of(v: u64) -> Value {
    Value::from(v)
}

fn default_config_map() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("threshold".into(), Value::from(DEFAULT_THRESHOLD));
    m.insert("model_limit".into(), Value::Null);
    m.insert(
        "launch".into(),
        Value::String(DEFAULT_LAUNCH.as_str().into()),
    );
    m.insert(
        "enforce".into(),
        Value::String(DEFAULT_ENFORCE.as_str().into()),
    );
    m.insert(
        "relay_require_context".into(),
        Value::Bool(DEFAULT_RELAY_REQUIRE_CONTEXT),
    );
    m.insert("excluded_paths".into(), Value::Array(Vec::new()));
    m.insert(
        "reminder_step_pct".into(),
        u64_of(DEFAULT_REMINDER_STEP_PCT),
    );
    m.insert("freshness_ms".into(), u64_of(DEFAULT_FRESHNESS_MS));
    m.insert("wire_active_ms".into(), u64_of(DEFAULT_WIRE_ACTIVE_MS));
    m.insert(
        "production_wire_active_ms".into(),
        u64_of(DEFAULT_PRODUCTION_WIRE_ACTIVE_MS),
    );
    m.insert("stale_remind_ms".into(), u64_of(DEFAULT_STALE_REMIND_MS));
    m.insert("stale_block_ms".into(), u64_of(DEFAULT_STALE_BLOCK_MS));
    m.insert(
        "stale_remind_interval_ms".into(),
        u64_of(DEFAULT_STALE_REMIND_INTERVAL_MS),
    );
    m.insert(
        "unknown_limit_warn_tokens".into(),
        u64_of(DEFAULT_UNKNOWN_LIMIT_WARN_TOKENS),
    );
    m.insert("log_max_bytes".into(), u64_of(DEFAULT_LOG_MAX_BYTES));
    m.insert("log_keep".into(), u64_of(DEFAULT_LOG_KEEP));
    m.insert(
        "state_lock_timeout_ms".into(),
        u64_of(DEFAULT_STATE_LOCK_TIMEOUT_MS),
    );
    m.insert("api_timeout_ms".into(), u64_of(DEFAULT_API_TIMEOUT_MS));
    m.insert("api_attempts".into(), u64_of(DEFAULT_API_ATTEMPTS));
    m.insert(
        "governance_enabled".into(),
        Value::Bool(DEFAULT_GOVERNANCE_ENABLED),
    );
    m.insert("intent_gate".into(), Value::String("ask".into()));
    m.insert(
        "intent_gate_ask_budget".into(),
        u64_of(DEFAULT_INTENT_GATE_ASK_BUDGET),
    );
    m.insert(
        "intent_gate_scope_default".into(),
        Value::String("session".into()),
    );
    m.insert(
        "write_scope_enforce".into(),
        Value::String("advisory".into()),
    );
    m.insert(
        "autonomy".into(),
        serde_json::to_value(Autonomy::default()).unwrap_or(Value::Null),
    );
    m.insert(
        "deny_actions".into(),
        Value::Array(
            DEFAULT_DENY_ACTIONS
                .iter()
                .map(|s| Value::String((*s).to_string()))
                .collect(),
        ),
    );
    m.insert("trace_enabled".into(), Value::Bool(DEFAULT_TRACE_ENABLED));
    m.insert(
        "continuation_enabled".into(),
        Value::Bool(DEFAULT_CONTINUATION_ENABLED),
    );
    m
}

fn parse_autonomy(value: Option<&Value>) -> Autonomy {
    let defaults = Autonomy::default();
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };
    let flag = |key: &str| -> bool { !matches!(obj.get(key), Some(Value::Bool(false))) };
    let num = |key: &str, fallback: u64| -> u64 {
        positive_floor(obj.get(key).unwrap_or(&Value::Null)).unwrap_or(fallback)
    };
    let vcs_requirement = match obj.get("vcs_requirement") {
        Some(Value::String(s)) if s == "require_vcs" => VcsRequirement::RequireVcs,
        Some(Value::String(s)) if s == "never_check" => VcsRequirement::NeverCheck,
        _ => VcsRequirement::PreferVcs,
    };
    let backup_dir = match obj.get("backup_dir") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        _ => defaults.backup_dir.clone(),
    };
    let backup_exclude = match obj.get("backup_exclude") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    Autonomy {
        cleanup: flag("cleanup"),
        refactor: flag("refactor"),
        bugfix: flag("bugfix"),
        max_files: num("max_files", DEFAULT_AUTONOMY_MAX_FILES),
        max_loc: num("max_loc", DEFAULT_AUTONOMY_MAX_LOC),
        task_total_files: num("task_total_files", DEFAULT_AUTONOMY_TASK_TOTAL_FILES),
        task_total_loc: num("task_total_loc", DEFAULT_AUTONOMY_TASK_TOTAL_LOC),
        max_scope_extensions: num(
            "max_scope_extensions",
            DEFAULT_AUTONOMY_MAX_SCOPE_EXTENSIONS,
        ),
        vcs_requirement,
        backup_dir,
        backup_keep: num("backup_keep", DEFAULT_BACKUP_KEEP),
        backup_exclude,
    }
}

fn floor_to_u64(n: f64) -> u64 {
    let f = n.floor();
    if f >= u64::MAX as f64 {
        u64::MAX
    } else {
        f as u64
    }
}

fn positive_floor(v: &Value) -> Option<u64> {
    let n = js_number(v);
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    Some(floor_to_u64(n))
}

fn normalize_threshold(v: &Value) -> f64 {
    let mut th = js_number(v);
    if !th.is_finite() || th <= 0.0 {
        th = DEFAULT_THRESHOLD;
    }
    if th > 1.0 {
        th = if th <= 100.0 { th / 100.0 } else { f64::NAN };
    }
    if !(th > 0.0 && th <= 1.0) {
        th = DEFAULT_THRESHOLD;
    }
    th
}

/// `loadConfig` (lib.mjs:239-283) + `production_wire_active_ms`.
pub fn load_config(paths: &Paths) -> Result<Config> {
    paths.ensure_dirs()?;
    let mut user: Option<Map<String, Value>> = None;
    if paths.config_file.exists() {
        let text = std::fs::read_to_string(&paths.config_file).map_err(|err| {
            Error::new(format!(
                "灯塔配置不可读或 JSON 损坏：{}（{}）。为防误开新窗口，已停止按默认配置继续。",
                paths.config_file.display(),
                err
            ))
        })?;
        let parsed: Value = serde_json::from_str(&text).map_err(|err| {
            Error::new(format!(
                "灯塔配置不可读或 JSON 损坏：{}（{}）。为防误开新窗口，已停止按默认配置继续。",
                paths.config_file.display(),
                err
            ))
        })?;
        match parsed {
            Value::Object(m) => user = Some(m),
            _ => {
                return Err(Error::new(format!(
                    "灯塔配置必须是 JSON 对象：{}",
                    paths.config_file.display()
                )));
            }
        }
    }
    build_config(user)
}

/// Pure normalization of an optional user JSON object (exposed for tests).
pub fn build_config(user: Option<Map<String, Value>>) -> Result<Config> {
    let mut merged = default_config_map();
    if let Some(user_map) = user {
        for (k, v) in user_map {
            merged.insert(k, v);
        }
    }

    let threshold = normalize_threshold(merged.get("threshold").unwrap_or(&Value::Null));

    let ml = js_number(merged.get("model_limit").unwrap_or(&Value::Null));
    let model_limit = if ml.is_finite() && ml > 0.0 {
        Some(ml)
    } else {
        None
    };

    let launch = match merged.get("launch") {
        Some(Value::String(s)) if s == "api" => Launch::Api,
        Some(Value::String(s)) if s == "cli" => Launch::Cli,
        Some(Value::String(s)) if s == "none" => Launch::None,
        _ => DEFAULT_LAUNCH,
    };

    let enforce = match merged.get("enforce") {
        Some(Value::String(s)) if s == "once" => Enforce::Once,
        Some(Value::String(s)) if s == "every-turn" => Enforce::EveryTurn,
        _ => DEFAULT_ENFORCE,
    };

    let relay_require_context = !matches!(
        merged.get("relay_require_context"),
        Some(Value::Bool(false))
    );

    let excluded_paths = match merged.get("excluded_paths") {
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(Error::new(format!(
                        "灯塔配置 excluded_paths 含无效绝对目录：{}",
                        js_string(item)
                    )));
                };
                let trimmed = s.trim();
                if trimmed.is_empty() || !is_absolute_path(trimmed) {
                    return Err(Error::new(format!(
                        "灯塔配置 excluded_paths 含无效绝对目录：{}",
                        js_string(item)
                    )));
                }
                out.push(resolve_path(trimmed));
            }
            out
        }
        _ => {
            return Err(Error::new(
                "灯塔配置 excluded_paths 必须是绝对目录字符串数组。",
            ));
        }
    };

    let reminder_step_pct = positive_floor(merged.get("reminder_step_pct").unwrap_or(&Value::Null))
        .map(|n| n.min(100))
        .unwrap_or(DEFAULT_REMINDER_STEP_PCT);

    let mut ints: HashMap<String, u64> = HashMap::new();
    for key in POSITIVE_FLOOR_KEYS {
        let fallback = match key {
            "unknown_limit_warn_tokens" => DEFAULT_UNKNOWN_LIMIT_WARN_TOKENS,
            "log_max_bytes" => DEFAULT_LOG_MAX_BYTES,
            "state_lock_timeout_ms" => DEFAULT_STATE_LOCK_TIMEOUT_MS,
            "api_timeout_ms" => DEFAULT_API_TIMEOUT_MS,
            "api_attempts" => DEFAULT_API_ATTEMPTS,
            "freshness_ms" => DEFAULT_FRESHNESS_MS,
            "wire_active_ms" => DEFAULT_WIRE_ACTIVE_MS,
            "stale_remind_ms" => DEFAULT_STALE_REMIND_MS,
            "stale_block_ms" => DEFAULT_STALE_BLOCK_MS,
            "stale_remind_interval_ms" => DEFAULT_STALE_REMIND_INTERVAL_MS,
            "production_wire_active_ms" => DEFAULT_PRODUCTION_WIRE_ACTIVE_MS,
            _ => 0,
        };
        let val = positive_floor(merged.get(key).unwrap_or(&Value::Null)).unwrap_or(fallback);
        ints.insert(key.to_string(), val);
    }

    let log_keep = positive_floor(merged.get("log_keep").unwrap_or(&Value::Null))
        .map(|n| n.min(20))
        .unwrap_or(DEFAULT_LOG_KEEP);

    let mut extra = Map::new();
    for (k, v) in &merged {
        if !KNOWN_KEYS.contains(&k.as_str()) {
            extra.insert(k.clone(), v.clone());
        }
    }

    let get = |key: &str, fallback: u64| ints.get(key).copied().unwrap_or(fallback);

    let governance_enabled = !matches!(merged.get("governance_enabled"), Some(Value::Bool(false)));
    let trace_enabled = !matches!(merged.get("trace_enabled"), Some(Value::Bool(false)));
    let continuation_enabled =
        !matches!(merged.get("continuation_enabled"), Some(Value::Bool(false)));
    let intent_gate = match merged.get("intent_gate") {
        Some(Value::String(s)) if s == "self_fill" => IntentGate::SelfFill,
        Some(Value::String(s)) if s == "off" => IntentGate::Off,
        Some(Value::String(s)) if s == "ask" => IntentGate::Ask,
        _ => IntentGate::Ask,
    };
    let intent_gate_ask_budget =
        positive_floor(merged.get("intent_gate_ask_budget").unwrap_or(&Value::Null))
            .unwrap_or(DEFAULT_INTENT_GATE_ASK_BUDGET);
    let intent_gate_scope_default = match merged.get("intent_gate_scope_default") {
        Some(Value::String(s)) if s == "global" => IntentScope::Global,
        _ => IntentScope::Session,
    };
    let write_scope_enforce = match merged.get("write_scope_enforce") {
        Some(Value::String(s)) if s == "strict" => WriteScopeEnforce::Strict,
        _ => WriteScopeEnforce::Advisory,
    };
    let autonomy = parse_autonomy(merged.get("autonomy"));
    let deny_actions = match merged.get("deny_actions") {
        Some(Value::Array(items)) => {
            let mut out: Vec<String> = Vec::new();
            for item in items {
                if let Some(s) = item.as_str() {
                    let normalized = s.trim().to_ascii_lowercase();
                    if !normalized.is_empty() && !out.contains(&normalized) {
                        out.push(normalized);
                    }
                }
            }
            out
        }
        _ => DEFAULT_DENY_ACTIONS
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    };

    Ok(Config {
        threshold,
        model_limit,
        launch,
        enforce,
        relay_require_context,
        excluded_paths,
        reminder_step_pct,
        freshness_ms: get("freshness_ms", DEFAULT_FRESHNESS_MS),
        wire_active_ms: get("wire_active_ms", DEFAULT_WIRE_ACTIVE_MS),
        production_wire_active_ms: get(
            "production_wire_active_ms",
            DEFAULT_PRODUCTION_WIRE_ACTIVE_MS,
        ),
        stale_remind_ms: get("stale_remind_ms", DEFAULT_STALE_REMIND_MS),
        stale_block_ms: get("stale_block_ms", DEFAULT_STALE_BLOCK_MS),
        stale_remind_interval_ms: get("stale_remind_interval_ms", DEFAULT_STALE_REMIND_INTERVAL_MS),
        unknown_limit_warn_tokens: get(
            "unknown_limit_warn_tokens",
            DEFAULT_UNKNOWN_LIMIT_WARN_TOKENS,
        ),
        log_max_bytes: get("log_max_bytes", DEFAULT_LOG_MAX_BYTES),
        log_keep,
        state_lock_timeout_ms: get("state_lock_timeout_ms", DEFAULT_STATE_LOCK_TIMEOUT_MS),
        api_timeout_ms: get("api_timeout_ms", DEFAULT_API_TIMEOUT_MS),
        api_attempts: get("api_attempts", DEFAULT_API_ATTEMPTS),
        governance_enabled,
        intent_gate,
        intent_gate_ask_budget,
        intent_gate_scope_default,
        write_scope_enforce,
        autonomy,
        deny_actions,
        trace_enabled,
        continuation_enabled,
        extra,
    })
}

#[cfg(test)]
mod subagent_wait_guard_cfg_tests {
    use super::*;
    use serde_json::json;

    fn cfg_with(pairs: &[(&str, Value)]) -> Config {
        let mut map = Map::new();
        for (k, v) in pairs {
            map.insert((*k).to_string(), v.clone());
        }
        build_config(Some(map)).unwrap()
    }

    #[test]
    fn subagent_wait_guard_config_methods_three_states() {
        let def = cfg_with(&[]);
        assert!(def.subagent_wait_guard_enabled());
        assert!(!def.subagent_parallel_approved());

        assert!(
            !cfg_with(&[("subagent_wait_guard", Value::Bool(false))]).subagent_wait_guard_enabled()
        );
        assert!(
            cfg_with(&[("subagent_wait_guard", Value::Bool(true))]).subagent_wait_guard_enabled()
        );
        for v in [json!("false"), json!(0), Value::Null] {
            assert!(
                cfg_with(&[("subagent_wait_guard", v.clone())]).subagent_wait_guard_enabled(),
                "subagent_wait_guard {v} must not disable guard"
            );
        }

        assert!(
            cfg_with(&[("subagent_parallel_approved", Value::Bool(true))])
                .subagent_parallel_approved()
        );
        for v in [Value::Bool(false), json!("true"), json!(1), Value::Null] {
            assert!(
                !cfg_with(&[("subagent_parallel_approved", v.clone())])
                    .subagent_parallel_approved(),
                "subagent_parallel_approved {v} must not approve parallel"
            );
        }
    }
}
