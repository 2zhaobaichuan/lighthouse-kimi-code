//! Wire scanning primitives: `readRange` / `tokenAmountOf` / `collectNewestToken` /
//! `scanForward` / `scanBackward` / `latestWireEvent` (lib.mjs:552-563, 883-1013).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

use serde_json::Value;

use crate::js::js_number;

pub const MAIN_AGENT_ID: &str = "main";
pub const TOKEN_EVENT_TYPES: [&str; 3] = [
    "token_counting.measured",
    "token_counting.turn_recorded",
    "usage.record",
];
pub const PROGRESS_EVENT_TYPES: [&str; 4] = [
    "token_counting.measured",
    "token_counting.turn_recorded",
    "usage.record",
    "turn.ended",
];
pub const SCAN_CHUNK: u64 = 512 * 1024;
pub const SCAN_OVERLAP: u64 = 8 * 1024;
pub const EVENT_PROBE_MAX: u64 = 128 * 1024;
pub const NEW_TAIL_MAX: u64 = 4 * 1024 * 1024;
pub const CACHE_OVERLAP: u64 = 8 * 1024;
pub const TAIL_PROBE_MAX: u64 = 256 * 1024;
pub const DEFAULT_SCAN_MAX_BYTES: u64 = 16 * 1024 * 1024;
pub const DEFAULT_SCAN_DEADLINE_MS: u64 = 700;

#[derive(Debug, Clone, PartialEq)]
pub struct TokenAmount {
    pub tokens: f64,
    pub source: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TokenHit {
    pub tokens: f64,
    pub time: Option<f64>,
    pub source: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TokenAcc {
    pub hit: Option<TokenHit>,
    pub alias_strict: Option<String>,
    pub alias_loose: Option<String>,
    pub llm_at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScanResult {
    pub tokens: Option<f64>,
    pub time: Option<f64>,
    pub source: Option<String>,
    pub alias: Option<String>,
    pub llm_at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LatestWireEvent {
    pub at: f64,
    pub event_type: String,
}

/// `Number(v) || 0` for an optional JSON value (missing/null/NaN/0 -> 0).
fn truthy_number_or_zero(value: Option<&Value>) -> f64 {
    let n = value.map(js_number).unwrap_or(f64::NAN);
    if n != 0.0 && !n.is_nan() { n } else { 0.0 }
}

fn read_from_handle(file: &mut File, from: u64, len: u64) -> String {
    if len == 0 {
        return String::new();
    }
    let available = match file.metadata() {
        Ok(meta) => meta.len().saturating_sub(from),
        Err(_) => len,
    };
    let want = len.min(available);
    if want == 0 {
        return String::new();
    }
    if file.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut buf = vec![0u8; want as usize];
    let mut filled = 0usize;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return String::new(),
        }
    }
    String::from_utf8_lossy(&buf[..filled]).into_owned()
}

/// `readRange` (lib.mjs:552-563): read `[from, to)` bytes and lossy-decode UTF-8.
/// Read failures return an empty string (Node throws; registered as a Rust difference).
pub fn read_range(file: &Path, from: u64, to: u64) -> String {
    if to <= from {
        return String::new();
    }
    let Ok(mut handle) = File::open(file) else {
        return String::new();
    };
    read_from_handle(&mut handle, from, to - from)
}

/// `tokenAmountOf` (lib.mjs:896-910): three-tier token ladder.
pub fn token_amount_of(e: &Value) -> Option<TokenAmount> {
    let obj = e.as_object()?;
    if let Some(tokens_val) = obj.get("tokens")
        && tokens_val.is_number()
        && let Some(tokens) = tokens_val.as_f64()
        && tokens > 0.0
    {
        let source =
            if obj.get("type").and_then(Value::as_str) == Some("token_counting.turn_recorded") {
                "turn_recorded"
            } else {
                "measured"
            };
        return Some(TokenAmount { tokens, source });
    }
    if obj.get("type").and_then(Value::as_str) == Some("usage.record")
        && let Some(usage) = obj.get("usage").and_then(Value::as_object)
    {
        let mut sum = 0.0;
        for key in [
            "inputOther",
            "output",
            "inputCacheRead",
            "inputCacheCreation",
        ] {
            let n = usage.get(key).map(js_number).unwrap_or(f64::NAN);
            if n.is_finite() && n > 0.0 {
                sum += n;
            }
        }
        if sum > 0.0 {
            return Some(TokenAmount {
                tokens: sum,
                source: "usage",
            });
        }
    }
    None
}

/// `isMainAgentEvent` (lib.mjs:913-916): skip only explicit non-empty, non-`main` agentId.
pub fn is_main_agent_event(e: &Value) -> bool {
    !matches!(
        e.get("agentId"),
        Some(Value::String(a)) if !a.is_empty() && a != MAIN_AGENT_ID
    )
}

/// `collectNewestToken` (lib.mjs:923-949): reverse line scan, newest token event wins.
pub fn collect_newest_token(text: &str, acc: &mut TokenAcc) {
    if text.is_empty() {
        return;
    }
    for line in text.split('\n').rev() {
        if line.is_empty() || !line.starts_with('{') {
            continue;
        }
        if acc.alias_strict.is_none()
            && line.contains("\"modelAlias\":\"")
            && let Ok(e) = serde_json::from_str::<Value>(line)
            && let Some(alias) = e.get("modelAlias").and_then(Value::as_str)
            && !alias.is_empty()
        {
            acc.alias_strict = Some(alias.to_string());
        }
        let mut matched = false;
        for event_type in PROGRESS_EVENT_TYPES {
            if line.contains(event_type) {
                matched = true;
                break;
            }
        }
        if !matched {
            continue;
        }
        let Ok(e) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(e_type) = e.get("type").and_then(Value::as_str) else {
            continue;
        };
        if !is_main_agent_event(&e) {
            continue;
        }
        let ev_time = truthy_number_or_zero(e.get("time"));
        if PROGRESS_EVENT_TYPES.contains(&e_type) && ev_time > acc.llm_at {
            acc.llm_at = ev_time;
        }
        if acc.hit.is_some() || !TOKEN_EVENT_TYPES.contains(&e_type) {
            continue;
        }
        if acc.alias_loose.is_none()
            && let Some(model) = e.get("model").and_then(Value::as_str)
            && !model.is_empty()
        {
            acc.alias_loose = Some(model.to_string());
        }
        if let Some(amount) = token_amount_of(&e) {
            acc.hit = Some(TokenHit {
                tokens: amount.tokens,
                time: if ev_time != 0.0 { Some(ev_time) } else { None },
                source: amount.source,
            });
        }
    }
}

fn finalize_scan(acc: TokenAcc) -> Option<ScanResult> {
    match acc.hit {
        None => {
            if acc.llm_at > 0.0 {
                Some(ScanResult {
                    tokens: None,
                    time: None,
                    source: None,
                    alias: None,
                    llm_at: acc.llm_at,
                })
            } else {
                None
            }
        }
        Some(hit) => Some(ScanResult {
            tokens: Some(hit.tokens),
            time: hit.time,
            source: Some(hit.source.to_string()),
            alias: acc.alias_strict.or(acc.alias_loose),
            llm_at: acc.llm_at,
        }),
    }
}

/// `scanForward` (lib.mjs:951-961).
pub fn scan_forward(file: &Path, from: u64, to: u64) -> Option<ScanResult> {
    let text = read_range(file, from, to);
    if text.is_empty() {
        return None;
    }
    let mut acc = TokenAcc::default();
    collect_newest_token(&text, &mut acc);
    finalize_scan(acc)
}

/// `scanBackward` (lib.mjs:966-994): tail-first chunks with 8KB overlap, max bytes / time budget.
pub fn scan_backward(
    file: &Path,
    size: u64,
    max_bytes: u64,
    deadline_ms: u64,
) -> Option<ScanResult> {
    let started = Instant::now();
    let mut hi = size;
    let mut scanned: u64 = 0;
    let mut acc = TokenAcc::default();
    let Ok(mut handle) = File::open(file) else {
        return None;
    };
    while hi > 0 && scanned < max_bytes && started.elapsed().as_millis() < deadline_ms as u128 {
        let chunk = SCAN_CHUNK.min(hi);
        let lo = hi - chunk;
        let read_hi = size.min(hi.saturating_add(SCAN_OVERLAP));
        let len = read_hi - lo;
        let text = read_from_handle(&mut handle, lo, len);
        collect_newest_token(&text, &mut acc);
        if acc.hit.is_some() && (acc.alias_strict.is_some() || acc.alias_loose.is_some()) {
            break;
        }
        scanned += chunk;
        hi = lo;
    }
    finalize_scan(acc)
}

/// `latestWireEvent` (lib.mjs:998-1013): newest event with a positive finite `time` in the
/// trailing 128KB window.
pub fn latest_wire_event(file: &Path, size: u64) -> Option<LatestWireEvent> {
    let text = read_range(file, size.saturating_sub(EVENT_PROBE_MAX), size);
    if text.is_empty() {
        return None;
    }
    for line in text.split('\n').rev() {
        if line.is_empty() || !line.starts_with('{') {
            continue;
        }
        let Ok(e) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(obj) = e.as_object() else {
            continue;
        };
        let Some(event_type) = obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        let at = obj.get("time").map(js_number).unwrap_or(f64::NAN);
        if at.is_finite() && at > 0.0 {
            return Some(LatestWireEvent {
                at,
                event_type: event_type.to_string(),
            });
        }
    }
    None
}
