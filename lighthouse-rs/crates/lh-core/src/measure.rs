//! `measureSession` (lib.mjs:1015-1201): wire measurement with incremental cache, stale/fresh,
//! model limit resolution and busy/behind diagnostics.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::config::{Config, DEFAULT_FRESHNESS_MS, DEFAULT_WIRE_ACTIVE_MS};
use crate::js::{js_number, js_string, js_truthy};
use crate::model_limit::{ResolvedLimit, resolve_model_limit};
use crate::paths::Paths;
use crate::sessions::find_wire_file;
use crate::time_util::{file_mtime_ms, iso8601_utc_ms};
use crate::wire::{
    CACHE_OVERLAP, DEFAULT_SCAN_DEADLINE_MS, DEFAULT_SCAN_MAX_BYTES, NEW_TAIL_MAX, ScanResult,
    TAIL_PROBE_MAX, latest_wire_event, scan_backward, scan_forward,
};

#[derive(Debug, Clone, PartialEq)]
pub struct MeasureCache {
    pub session_id: String,
    pub file: String,
    pub size: u64,
    pub last_tokens: f64,
    pub last_time: Option<f64>,
    pub last_alias: Option<String>,
    pub last_source: String,
    pub last_limit: Option<f64>,
    pub last_limit_source: String,
    pub last_limit_known: bool,
    pub last_llm_at: f64,
    pub updated_at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeasureResult {
    pub tokens: f64,
    pub limit: Option<f64>,
    pub pct: Option<f64>,
    pub limit_known: bool,
    pub limit_source: String,
    pub measured_at: Option<f64>,
    pub model: Option<String>,
    pub source: String,
    pub stale: bool,
    pub from_cache: bool,
    pub stale_ms: f64,
    pub age_ms: Option<f64>,
    pub fresh: bool,
    pub fresh_window_ms: f64,
    pub latest_event_at: Option<f64>,
    pub latest_event_type: Option<String>,
    pub latest_llm_at: Option<f64>,
    pub measurement_behind: bool,
    pub session_busy: bool,
    pub wire_mtime: Option<f64>,
    pub wire_size: u64,
    pub wire_active: bool,
    pub read_windows: Vec<[u64; 2]>,
    pub delta_bytes: f64,
    pub cache_hit: bool,
    pub cache_invalid_reason: Option<String>,
    pub miss_reason: Option<String>,
    pub reason: String,
    pub cache: MeasureCache,
}

/// JSON number formatting matching `JSON.stringify`: integral values print without `.0`,
/// non-finite values become `null`.
pub fn js_num_value(n: f64) -> Value {
    if n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
        if n >= 0.0 {
            Value::from(n as u64)
        } else {
            Value::from(n as i64)
        }
    } else if n.is_finite() {
        serde_json::Number::from_f64(n)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    }
}

fn opt_num_value(v: Option<f64>) -> Value {
    v.map(js_num_value).unwrap_or(Value::Null)
}

fn opt_str_value(v: &Option<String>) -> Value {
    v.clone().map(Value::String).unwrap_or(Value::Null)
}

impl MeasureCache {
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("session_id".into(), Value::String(self.session_id.clone()));
        m.insert("file".into(), Value::String(self.file.clone()));
        m.insert("size".into(), Value::from(self.size));
        m.insert("last_tokens".into(), js_num_value(self.last_tokens));
        m.insert("last_time".into(), opt_num_value(self.last_time));
        m.insert("last_alias".into(), opt_str_value(&self.last_alias));
        m.insert(
            "last_source".into(),
            Value::String(self.last_source.clone()),
        );
        m.insert("last_limit".into(), opt_num_value(self.last_limit));
        m.insert(
            "last_limit_source".into(),
            Value::String(self.last_limit_source.clone()),
        );
        m.insert(
            "last_limit_known".into(),
            Value::Bool(self.last_limit_known),
        );
        m.insert("last_llm_at".into(), js_num_value(self.last_llm_at));
        m.insert("updated_at".into(), js_num_value(self.updated_at));
        Value::Object(m)
    }
}

impl Serialize for MeasureCache {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl MeasureResult {
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("tokens".into(), js_num_value(self.tokens));
        m.insert("limit".into(), opt_num_value(self.limit));
        m.insert("pct".into(), opt_num_value(self.pct));
        m.insert("limit_known".into(), Value::Bool(self.limit_known));
        m.insert(
            "limit_source".into(),
            Value::String(self.limit_source.clone()),
        );
        m.insert("measured_at".into(), opt_num_value(self.measured_at));
        m.insert("model".into(), opt_str_value(&self.model));
        m.insert("source".into(), Value::String(self.source.clone()));
        m.insert("stale".into(), Value::Bool(self.stale));
        m.insert("from_cache".into(), Value::Bool(self.from_cache));
        m.insert("stale_ms".into(), js_num_value(self.stale_ms));
        m.insert("age_ms".into(), opt_num_value(self.age_ms));
        m.insert("fresh".into(), Value::Bool(self.fresh));
        m.insert("fresh_window_ms".into(), js_num_value(self.fresh_window_ms));
        m.insert(
            "latest_event_at".into(),
            opt_num_value(self.latest_event_at),
        );
        m.insert(
            "latest_event_type".into(),
            opt_str_value(&self.latest_event_type),
        );
        m.insert("latest_llm_at".into(), opt_num_value(self.latest_llm_at));
        m.insert(
            "measurement_behind".into(),
            Value::Bool(self.measurement_behind),
        );
        m.insert("session_busy".into(), Value::Bool(self.session_busy));
        m.insert("wire_mtime".into(), opt_num_value(self.wire_mtime));
        m.insert("wire_size".into(), Value::from(self.wire_size));
        m.insert("wire_active".into(), Value::Bool(self.wire_active));
        let windows: Vec<Value> = self
            .read_windows
            .iter()
            .map(|w| Value::Array(vec![Value::from(w[0]), Value::from(w[1])]))
            .collect();
        m.insert("read_windows".into(), Value::Array(windows));
        m.insert("delta_bytes".into(), js_num_value(self.delta_bytes));
        m.insert("cache_hit".into(), Value::Bool(self.cache_hit));
        m.insert(
            "cache_invalid_reason".into(),
            opt_str_value(&self.cache_invalid_reason),
        );
        m.insert("miss_reason".into(), opt_str_value(&self.miss_reason));
        m.insert("reason".into(), Value::String(self.reason.clone()));
        m.insert("cache".into(), self.cache.to_value());
        Value::Object(m)
    }
}

impl Serialize for MeasureResult {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Measured {
    tokens: f64,
    time: Option<f64>,
    alias: Option<String>,
    source: Option<String>,
    from_cache: bool,
    llm_at: f64,
}

fn number_truthy(n: f64) -> bool {
    n != 0.0 && !n.is_nan()
}

fn cache_num(map: &Map<String, Value>, key: &str) -> f64 {
    map.get(key).map(js_number).unwrap_or(f64::NAN)
}

fn truthy_number_or_zero(value: Option<&Value>) -> f64 {
    match value {
        Some(v) if js_truthy(v) => js_number(v),
        _ => 0.0,
    }
}

fn truthy_string(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if !js_truthy(value) {
        return None;
    }
    Some(match value {
        Value::String(s) => s.clone(),
        other => js_string(other),
    })
}

fn measured_from_scan(scan: ScanResult) -> Measured {
    Measured {
        tokens: scan.tokens.unwrap_or(0.0),
        time: scan.time,
        alias: scan.alias,
        source: scan.source,
        from_cache: false,
        llm_at: scan.llm_at,
    }
}

fn cache_sentinel(cache: &Map<String, Value>) -> Measured {
    let tokens = cache_num(cache, "last_tokens");
    let time = cache
        .get("last_time")
        .filter(|v| js_truthy(v))
        .map(js_number)
        .filter(|n| number_truthy(*n));
    Measured {
        tokens,
        time,
        alias: truthy_string(cache.get("last_alias")),
        source: truthy_string(cache.get("last_source")),
        from_cache: true,
        llm_at: 0.0,
    }
}

fn take_scan(scan: Option<ScanResult>, llm_at: &mut f64) -> Option<ScanResult> {
    let scan = scan?;
    if scan.llm_at > *llm_at {
        *llm_at = scan.llm_at;
    }
    match scan.tokens {
        Some(tokens) if number_truthy(tokens) => Some(scan),
        _ => None,
    }
}

/// `measureSession(sessionId, config, sessionState)` (lib.mjs:1025-1201).
///
/// `session_state_measure` is the `measure` field of `state.sessions[sessionId]`
/// (`sessionState.measure` in Node); pass `None` when there is no cached measurement.
pub fn measure_session(
    paths: &Paths,
    session_id: &str,
    config: &Config,
    session_state_measure: Option<&Value>,
    now_ms: i64,
) -> Option<MeasureResult> {
    let file = find_wire_file(paths, session_id)?;
    let meta = std::fs::metadata(&file).ok()?;
    let size = meta.len();
    let file_str = file.to_string_lossy().to_string();
    let mtime: Option<f64> = file_mtime_ms(&meta).map(|v| v as f64).filter(|v| *v != 0.0);
    let now = now_ms as f64;

    // Cache must be bound to session_id + wire path; path changed, session mismatch or
    // truncation all invalidate it.
    let mut cache: Option<&Map<String, Value>> = None;
    let mut cache_reason: Option<String> = None;
    let raw = match session_state_measure {
        Some(Value::Object(map)) => Some(map),
        Some(Value::Array(_)) => {
            cache_reason = Some("wire-changed".to_string());
            None
        }
        _ => None,
    };
    if let Some(raw_map) = raw {
        if raw_map.get("file").and_then(Value::as_str) != Some(file_str.as_str()) {
            cache_reason = Some("wire-changed".to_string());
        } else if raw_map.get("session_id").map(js_truthy).unwrap_or(false)
            && raw_map.get("session_id").and_then(Value::as_str) != Some(session_id)
        {
            cache_reason = Some("session-mismatch".to_string());
        } else {
            let raw_size = cache_num(raw_map, "size");
            if !raw_size.is_finite() || (size as f64) < raw_size {
                cache_reason = Some("wire-truncated".to_string());
            } else {
                cache = Some(raw_map);
            }
        }
    }

    let mut measured: Option<Measured>;
    let mut read_windows: Vec<[u64; 2]> = Vec::new();
    let mut miss_reason: Option<String> = None;
    let mut llm_at = 0.0f64;

    if let Some(cache_map) = cache {
        let cache_size_or_zero = {
            let n = cache_num(cache_map, "size");
            if n != 0.0 && !n.is_nan() { n } else { 0.0 }
        };
        let child = cache_size_or_zero.max(0.0);
        let new_bytes = size as f64 - child;
        if new_bytes <= NEW_TAIL_MAX as f64 {
            let child_u = child as u64;
            let from = child_u.saturating_sub(CACHE_OVERLAP);
            read_windows.push([from, size]);
            measured =
                take_scan(scan_forward(&file, from, size), &mut llm_at).map(measured_from_scan);
            if measured.is_none() {
                miss_reason = Some("no-new-token-event".to_string());
            }
        } else {
            let child_u = child as u64;
            let head_from = child_u.saturating_sub(CACHE_OVERLAP);
            let head_to = size.min(child_u.saturating_add(1024 * 1024));
            let tail_from = size.saturating_sub(NEW_TAIL_MAX);
            read_windows.push([head_from, head_to]);
            read_windows.push([tail_from, size]);
            let tail = take_scan(scan_forward(&file, tail_from, size), &mut llm_at);
            let head = take_scan(scan_forward(&file, head_from, head_to), &mut llm_at);
            measured = tail.or(head).map(measured_from_scan);
            if measured.is_none() {
                miss_reason = Some("delta-overflow".to_string());
            }
        }
        let cache_last_tokens_truthy = cache_map.get("last_tokens").map(js_truthy).unwrap_or(false);
        if measured.is_none() && cache_last_tokens_truthy {
            let probe = take_scan(scan_backward(&file, size, TAIL_PROBE_MAX, 150), &mut llm_at);
            let probe_time = probe.as_ref().and_then(|p| p.time).unwrap_or(0.0);
            let cache_last_time_num = truthy_number_or_zero(cache_map.get("last_time"));
            if probe.is_some() && probe_time > cache_last_time_num {
                read_windows.push([size.saturating_sub(TAIL_PROBE_MAX), size]);
                measured = probe.map(measured_from_scan);
            } else {
                measured = Some(cache_sentinel(cache_map));
                if miss_reason.is_none() {
                    miss_reason = Some("no-new-token-event".to_string());
                }
            }
        }
        let overlap_not_newer = match &measured {
            Some(m) if !m.from_cache && cache_last_tokens_truthy => {
                let measured_time_truthy = m.time.map(number_truthy).unwrap_or(false);
                let cache_time_truthy = cache_map.get("last_time").map(js_truthy).unwrap_or(false);
                if measured_time_truthy && cache_time_truthy {
                    m.time.unwrap_or(0.0) <= cache_num(cache_map, "last_time")
                } else {
                    cache_map
                        .get("last_tokens")
                        .and_then(Value::as_f64)
                        .map(|ct| ct == m.tokens)
                        .unwrap_or(false)
                }
            }
            _ => false,
        };
        if overlap_not_newer {
            measured = Some(cache_sentinel(cache_map));
            miss_reason = Some("overlap-older-event".to_string());
        }
    } else {
        read_windows.push([size.saturating_sub(NEW_TAIL_MAX), size]);
        measured = take_scan(
            scan_backward(
                &file,
                size,
                DEFAULT_SCAN_MAX_BYTES,
                DEFAULT_SCAN_DEADLINE_MS,
            ),
            &mut llm_at,
        )
        .map(measured_from_scan);
        if measured.is_none() {
            miss_reason = Some("no-token-event".to_string());
        }
    }

    let measured = measured?;
    if !number_truthy(measured.tokens) {
        return None;
    }
    let tokens = measured.tokens;
    let alias: Option<String> = measured
        .alias
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| cache.and_then(|c| truthy_string(c.get("last_alias"))));

    let resolved: ResolvedLimit = if config.model_limit.map(|v| v > 0.0).unwrap_or(false) {
        resolve_model_limit(alias.as_deref(), config, paths)
    } else {
        let mut reused = None;
        if let (Some(a), Some(c)) = (alias.as_deref(), cache)
            && c.get("last_alias").and_then(Value::as_str) == Some(a)
            && c.get("last_limit_known").map(js_truthy).unwrap_or(false)
            && c.get("last_limit").map(js_truthy).unwrap_or(false)
        {
            reused = Some(ResolvedLimit {
                limit: Some(cache_num(c, "last_limit")),
                source: c
                    .get("last_limit_source")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                known: true,
            });
        }
        reused.unwrap_or_else(|| resolve_model_limit(alias.as_deref(), config, paths))
    };

    let known = resolved.known;
    let pct = if known {
        resolved
            .limit
            .map(|limit| (tokens / limit * 1000.0).round() / 10.0)
    } else {
        None
    };
    let t1 = measured.time.unwrap_or(0.0);
    let measured_at: Option<f64> = if number_truthy(t1) {
        Some(t1)
    } else if let Some(c) = cache {
        let n = cache_num(c, "last_time");
        if number_truthy(n) { Some(n) } else { None }
    } else {
        None
    };
    let age_ms = measured_at.map(|t| (now - t).max(0.0));
    let from_cache = measured.from_cache;

    let fresh_window = if config.freshness_ms > 0 {
        config.freshness_ms as f64
    } else {
        DEFAULT_FRESHNESS_MS as f64
    };
    let fresh = matches!(age_ms, Some(age) if age <= fresh_window);
    let stale = from_cache || !fresh;

    let latest = latest_wire_event(&file, size);
    let active_window = if config.wire_active_ms > 0 {
        config.wire_active_ms as f64
    } else {
        DEFAULT_WIRE_ACTIVE_MS as f64
    };
    let wire_at = mtime
        .unwrap_or(0.0)
        .max(latest.as_ref().map(|l| l.at).unwrap_or(0.0));
    let wire_active = number_truthy(wire_at) && (now - wire_at) <= active_window;

    let llm1 = if number_truthy(measured.llm_at) {
        measured.llm_at
    } else {
        0.0
    };
    let prev_llm = if llm1 != 0.0 {
        llm1
    } else if let Some(c) = cache {
        let n = cache_num(c, "last_llm_at");
        if number_truthy(n) { n } else { 0.0 }
    } else {
        0.0
    };
    let newest_llm = llm_at.max(prev_llm);
    let measurement_behind = age_ms.is_some()
        && newest_llm > 0.0
        && newest_llm > measured_at.unwrap_or(0.0) + fresh_window;
    let session_busy = wire_active && measurement_behind;

    let source: String = measured
        .source
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| cache.and_then(|c| truthy_string(c.get("last_source"))))
        .unwrap_or_else(|| "unknown".to_string());

    let reason = if from_cache {
        let miss = miss_reason
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("no-new-token-event");
        let age_secs = (age_ms.unwrap_or(0.0) / 1000.0).round();
        let tail = if fresh {
            "未超时限".to_string()
        } else {
            format!("已超 {}s 时限，不得判健康", (fresh_window / 1000.0).round())
        };
        format!("沿用缓存测量（{miss}；年龄 {age_secs}s；{tail}）")
    } else {
        let when = match measured_at {
            Some(t) => iso8601_utc_ms(t as i64),
            None => "未知".to_string(),
        };
        format!("新事件 {source}（时间 {when}）")
    };

    let stale_ms = if stale {
        age_ms.unwrap_or(0.0).max(0.0)
    } else {
        0.0
    };
    let latest_llm_at = if number_truthy(newest_llm) {
        Some(newest_llm)
    } else {
        None
    };
    let delta_bytes = match cache {
        Some(c) => {
            let raw = {
                let n = cache_num(c, "size");
                if n != 0.0 && !n.is_nan() { n } else { 0.0 }
            };
            (size as f64 - raw).max(0.0)
        }
        None => size as f64,
    };

    Some(MeasureResult {
        tokens,
        limit: resolved.limit,
        pct,
        limit_known: known,
        limit_source: resolved.source.clone(),
        measured_at,
        model: alias.clone(),
        source: source.clone(),
        stale,
        from_cache,
        stale_ms,
        age_ms,
        fresh,
        fresh_window_ms: fresh_window,
        latest_event_at: latest.as_ref().map(|l| l.at),
        latest_event_type: latest.as_ref().map(|l| l.event_type.clone()),
        latest_llm_at,
        measurement_behind,
        session_busy,
        wire_mtime: mtime,
        wire_size: size,
        wire_active,
        read_windows,
        delta_bytes,
        cache_hit: cache.is_some(),
        cache_invalid_reason: cache_reason,
        miss_reason,
        reason,
        cache: MeasureCache {
            session_id: session_id.to_string(),
            file: file_str,
            size,
            last_tokens: tokens,
            last_time: measured_at,
            last_alias: alias,
            last_source: source,
            last_limit: resolved.limit,
            last_limit_source: resolved.source,
            last_limit_known: known,
            last_llm_at: newest_llm,
            updated_at: now,
        },
    })
}
