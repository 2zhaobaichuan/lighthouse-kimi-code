mod l02_support;

use std::collections::BTreeSet;
use std::time::{Duration, UNIX_EPOCH};

use l02_support::*;
use lh_core::{Config, MeasureResult, Paths, measure_session};
use serde_json::{Value, json};

fn measure(paths: &Paths, sid: &str, now: i64) -> Option<MeasureResult> {
    measure_no_cache(paths, sid, now)
}

fn measure_cfg(
    paths: &Paths,
    sid: &str,
    cfg: &Config,
    cache: Option<&Value>,
    now: i64,
) -> Option<MeasureResult> {
    measure_session(paths, sid, cfg, cache, now)
}

fn cache_between(
    file: &std::path::Path,
    sid: &str,
    size: u64,
    last_tokens: f64,
    last_time: i64,
) -> Value {
    json!({
        "session_id": sid,
        "file": file.to_string_lossy().to_string(),
        "size": size,
        "last_tokens": last_tokens,
        "last_time": last_time,
        "last_alias": "test/model",
        "last_source": "measured",
        "last_limit": 100000,
        "last_limit_source": "config.toml·test/model",
        "last_limit_known": true,
        "last_llm_at": last_time,
        "updated_at": last_time
    })
}

// ---------------------------------------------------------------- T1
#[test]
fn t01_only_measured_event() {
    let tmp = TempDir::new("t01");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let wire_path = create_session(&paths, "wd_test", "session_t01", &wire);
    let size = wire.len() as u64;
    let r = measure(&paths, "session_t01", T1 + 1000).expect("result");

    assert_eq!(r.tokens, 60000.0);
    assert_eq!(r.source, "measured");
    assert_eq!(r.model.as_deref(), Some("test/model"));
    assert_eq!(r.limit, Some(100000.0));
    assert_eq!(r.pct, Some(60.0));
    assert!(r.limit_known);
    assert_eq!(r.limit_source, "config.toml·test/model");
    assert_eq!(r.measured_at, Some(T1 as f64));
    assert!(r.fresh);
    assert!(!r.stale);
    assert!(!r.from_cache);
    assert_eq!(r.age_ms, Some(1000.0));
    assert_eq!(r.stale_ms, 0.0);
    assert_eq!(r.fresh_window_ms, 300000.0);
    assert_eq!(r.read_windows, vec![[0, size]]);
    assert_eq!(r.delta_bytes, size as f64);
    assert!(!r.cache_hit);
    assert_eq!(r.cache_invalid_reason, None);
    assert_eq!(r.miss_reason, None);
    assert_eq!(r.latest_event_at, Some(T1 as f64));
    assert_eq!(
        r.latest_event_type.as_deref(),
        Some("token_counting.measured")
    );
    assert_eq!(r.latest_llm_at, Some(T1 as f64));
    assert!(!r.measurement_behind);
    assert!(!r.session_busy);
    assert!(r.wire_active);
    assert_eq!(r.wire_size, size);
    assert!(r.wire_mtime.is_some());
    assert_eq!(r.reason, "新事件 measured（时间 2023-11-14T22:13:20.000Z）");
    assert_eq!(r.cache.session_id, "session_t01");
    assert_eq!(r.cache.file, wire_path.to_string_lossy());
    assert_eq!(r.cache.size, size);
    assert_eq!(r.cache.last_tokens, 60000.0);
    assert_eq!(r.cache.last_time, Some(T1 as f64));
    assert_eq!(r.cache.last_alias.as_deref(), Some("test/model"));
    assert_eq!(r.cache.last_source, "measured");
    assert_eq!(r.cache.last_limit, Some(100000.0));
    assert_eq!(r.cache.last_limit_source, "config.toml·test/model");
    assert!(r.cache.last_limit_known);
    assert_eq!(r.cache.last_llm_at, T1 as f64);
    assert_eq!(r.cache.updated_at, (T1 + 1000) as f64);

    // JSON surface: exact key set, null semantics, integral numbers stay integral.
    let v = r.to_value();
    let expected: BTreeSet<&str> = [
        "tokens",
        "limit",
        "pct",
        "limit_known",
        "limit_source",
        "measured_at",
        "model",
        "source",
        "stale",
        "from_cache",
        "stale_ms",
        "age_ms",
        "fresh",
        "fresh_window_ms",
        "latest_event_at",
        "latest_event_type",
        "latest_llm_at",
        "measurement_behind",
        "session_busy",
        "wire_mtime",
        "wire_size",
        "wire_active",
        "read_windows",
        "delta_bytes",
        "cache_hit",
        "cache_invalid_reason",
        "miss_reason",
        "reason",
        "cache",
    ]
    .into_iter()
    .collect();
    let actual: BTreeSet<&str> = v
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(actual.len(), 29);
    let cache_expected: BTreeSet<&str> = [
        "session_id",
        "file",
        "size",
        "last_tokens",
        "last_time",
        "last_alias",
        "last_source",
        "last_limit",
        "last_limit_source",
        "last_limit_known",
        "last_llm_at",
        "updated_at",
    ]
    .into_iter()
    .collect();
    let cache_actual: BTreeSet<&str> = v["cache"]
        .as_object()
        .expect("cache object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(cache_actual, cache_expected);
    assert!(v["tokens"].is_u64());
    assert_eq!(v["tokens"].as_u64(), Some(60000));
    assert!(v["pct"].is_u64());
    assert_eq!(v["pct"].as_u64(), Some(60));
    assert!(v["limit"].is_u64());
    assert_eq!(v["limit"].as_u64(), Some(100000));
    assert_eq!(v["limit_known"], json!(true));
    assert!(v["cache_invalid_reason"].is_null());
    assert!(v["miss_reason"].is_null());
    assert_eq!(v["read_windows"], json!([[0, size]]));
    let text = serde_json::to_string(&r).unwrap();
    assert!(text.contains("\"tokens\":60000"), "{text}");
    assert!(!text.contains("\"tokens\":60000.0"), "{text}");
    assert!(text.contains("\"pct\":60,"), "{text}");
    assert!(text.contains("\"limit\":100000,"), "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), v);
}

// ---------------------------------------------------------------- T2
#[test]
fn t02_newer_turn_recorded_wins() {
    let tmp = TempDir::new("t02");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}{}",
        llm_request_line("test/model"),
        measured_line(json!(10000), T1),
        turn_recorded_line(json!(70000), T2)
    );
    create_session(&paths, "wd_test", "session_t02", &wire);
    let r = measure(&paths, "session_t02", T2 + 1000).expect("result");
    assert_eq!(r.tokens, 70000.0);
    assert_eq!(r.source, "turn_recorded");
    assert_eq!(r.measured_at, Some(T2 as f64));
    assert_eq!(r.pct, Some(70.0));
    assert!(r.limit_known);
    assert_eq!(r.model.as_deref(), Some("test/model"));
    assert!(r.fresh);
    assert!(!r.stale);
    assert_eq!(
        r.latest_event_type.as_deref(),
        Some("token_counting.turn_recorded")
    );
    assert_eq!(r.latest_event_at, Some(T2 as f64));
    assert_eq!(r.latest_llm_at, Some(T2 as f64));
    assert_eq!(
        r.reason,
        "新事件 turn_recorded（时间 2023-11-14T22:13:25.000Z）"
    );
}

// ---------------------------------------------------------------- T3
#[test]
fn t03_usage_record_four_part_sum() {
    let tmp = TempDir::new("t03");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        usage_line(
            "test/model",
            json!(5000),
            json!(100),
            json!(0),
            json!(0),
            T2
        )
    );
    create_session(&paths, "wd_test", "session_t03", &wire);
    let r = measure(&paths, "session_t03", T2 + 1000).expect("result");
    assert_eq!(r.tokens, 5100.0);
    assert_eq!(r.source, "usage");
    assert_eq!(r.measured_at, Some(T2 as f64));
    assert_eq!(r.pct, Some(5.1));
    assert!(r.limit_known);
    assert_eq!(r.model.as_deref(), Some("test/model"));
    assert!(r.fresh);
    assert!(!r.stale);
    assert_eq!(r.reason, "新事件 usage（时间 2023-11-14T22:13:25.000Z）");

    // Four non-zero segments.
    let wire2 = usage_line(
        "test/model",
        json!(14054),
        json!(917),
        json!(60160),
        json!(10),
        T2,
    );
    create_session(&paths, "wd_test", "session_t03b", &wire2);
    let r2 = measure(&paths, "session_t03b", T2 + 1000).expect("result");
    assert_eq!(r2.tokens, 75141.0);
    assert_eq!(r2.source, "usage");
    assert_eq!(r2.pct, Some(75.1));
    assert!(r2.limit_known);
}

// ---------------------------------------------------------------- T4
#[test]
fn t04_subagent_events_with_non_main_agent_id_skipped() {
    let tmp = TempDir::new("t04");
    let paths = paths_with_models_config(&tmp);
    let only_sub = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_agent_line("agent-1", json!(99999), T2)
    );
    create_session(&paths, "wd_test", "session_t04a", &only_sub);
    assert!(measure(&paths, "session_t04a", T2 + 1000).is_none());

    let mixed = format!(
        "{}{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1),
        measured_agent_line("agent-2", json!(99999), T2)
    );
    create_session(&paths, "wd_test", "session_t04b", &mixed);
    let r = measure(&paths, "session_t04b", T2 + 1000).expect("result");
    assert_eq!(r.tokens, 60000.0);
    assert_eq!(r.source, "measured");
    assert_eq!(r.measured_at, Some(T1 as f64));
    assert_eq!(r.pct, Some(60.0));
}

// ---------------------------------------------------------------- T5 / T6 / T7
#[test]
fn t05_cache_size_larger_than_new_size_rescans_wire_truncated() {
    let tmp = TempDir::new("t05");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(70000), T2)
    );
    let wire_path = create_session(&paths, "wd_test", "session_t05", &wire);
    let size = wire.len() as u64;
    let cache = cache_between(&wire_path, "session_t05", size + 50, 60000.0, T1);
    let r = measure_with_cache(&paths, "session_t05", &cache, T2 + 1000).expect("result");
    assert_eq!(r.cache_invalid_reason.as_deref(), Some("wire-truncated"));
    assert!(!r.cache_hit);
    assert_eq!(r.tokens, 70000.0);
    assert_eq!(r.measured_at, Some(T2 as f64));
    assert!(!r.from_cache);
    assert!(!r.stale);
    assert_eq!(r.miss_reason, None);
    assert_eq!(r.read_windows, vec![[0, size]]);
    assert_eq!(r.delta_bytes, size as f64);
    assert_eq!(r.cache.size, size);
}

#[test]
fn t06_cache_file_changed_rescans_wire_changed() {
    let tmp = TempDir::new("t06");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(70000), T2)
    );
    let wire_path = create_session(&paths, "wd_test", "session_t06", &wire);
    let size = wire.len() as u64;
    let other = paths
        .sessions_dir()
        .join("wd_other")
        .join("x")
        .join("wire.jsonl");
    let cache = cache_between(&other, "session_t06", 10, 60000.0, T1);
    let r = measure_with_cache(&paths, "session_t06", &cache, T2 + 1000).expect("result");
    assert_eq!(r.cache_invalid_reason.as_deref(), Some("wire-changed"));
    assert!(!r.cache_hit);
    assert_eq!(r.tokens, 70000.0);
    assert!(!r.from_cache);
    assert_eq!(r.miss_reason, None);
    assert_eq!(r.delta_bytes, size as f64);
    assert_eq!(r.cache.file, wire_path.to_string_lossy());
}

#[test]
fn t07_cache_session_id_mismatch_rescans_session_mismatch() {
    let tmp = TempDir::new("t07");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(70000), T2)
    );
    let wire_path = create_session(&paths, "wd_test", "session_t07", &wire);
    let size = wire.len() as u64;
    let cache = cache_between(&wire_path, "session_other", size, 60000.0, T1);
    let r = measure_with_cache(&paths, "session_t07", &cache, T2 + 1000).expect("result");
    assert_eq!(r.cache_invalid_reason.as_deref(), Some("session-mismatch"));
    assert!(!r.cache_hit);
    assert_eq!(r.tokens, 70000.0);
    assert!(!r.from_cache);
    assert_eq!(r.miss_reason, None);

    // Empty cached session_id is falsy in Node -> no mismatch, cache stays usable.
    let mut falsy = cache.clone();
    falsy["session_id"] = json!("");
    falsy["size"] = json!(size);
    let r2 = measure_with_cache(&paths, "session_t07", &falsy, T2 + 1000).expect("result");
    assert_eq!(r2.cache_invalid_reason, None);
    assert!(r2.cache_hit);
    assert_eq!(r2.tokens, 70000.0);
    assert!(!r2.from_cache);
}

// ---------------------------------------------------------------- T8
#[test]
fn t08_incremental_without_new_token_event_returns_cache_stale() {
    let tmp = TempDir::new("t08");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let wire_path = create_session(&paths, "wd_test", "session_t08", &wire);
    let m1 = measure(&paths, "session_t08", T1 + 1000).unwrap();
    let cache = cache_of(&m1);
    let appended = json_line(json!({
        "type":"turn.prompt","agentId":"main","turnId":1,"time":T1 + 500
    }));
    append_str(&wire_path, &appended);
    let size2 = std::fs::metadata(&wire_path).unwrap().len();
    let m2 = measure_with_cache(&paths, "session_t08", &cache, T1 + 2000).expect("result");

    assert_eq!(m2.tokens, 60000.0);
    assert!(m2.stale);
    assert!(m2.from_cache);
    assert!(m2.fresh);
    assert_eq!(m2.age_ms, Some(2000.0));
    assert_eq!(m2.stale_ms, 2000.0);
    assert_eq!(m2.miss_reason.as_deref(), Some("overlap-older-event"));
    assert!(m2.cache_hit);
    assert_eq!(m2.cache_invalid_reason, None);
    assert_eq!(m2.pct, Some(60.0));
    assert_eq!(m2.measured_at, Some(T1 as f64));
    assert_eq!(m2.delta_bytes, appended.len() as f64);
    assert_eq!(m2.read_windows, vec![[0, size2]]);
    assert_eq!(
        m2.reason,
        "沿用缓存测量（overlap-older-event；年龄 2s；未超时限）"
    );
    assert_eq!(m2.latest_event_at, Some((T1 + 500) as f64));
    assert_eq!(m2.latest_event_type.as_deref(), Some("turn.prompt"));
    assert!(!m2.measurement_behind);
    assert!(!m2.session_busy);
}

// ---------------------------------------------------------------- T9
#[test]
fn t09_measurement_age_exceeds_freshness_ms() {
    let tmp = TempDir::new("t09");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    create_session(&paths, "wd_test", "session_t09", &wire);

    let stale = measure(&paths, "session_t09", T1 + 300_001).expect("result");
    assert!(!stale.fresh);
    assert!(stale.stale);
    assert!(!stale.from_cache);
    assert_eq!(stale.age_ms, Some(300_001.0));
    assert_eq!(stale.stale_ms, 300_001.0);
    assert_eq!(stale.fresh_window_ms, 300000.0);
    assert_eq!(
        stale.reason,
        "新事件 measured（时间 2023-11-14T22:13:20.000Z）"
    );

    let boundary = measure(&paths, "session_t09", T1 + 300_000).expect("result");
    assert!(boundary.fresh);
    assert!(!boundary.stale);
    assert_eq!(boundary.stale_ms, 0.0);

    let cfg_short = Config {
        freshness_ms: 1000,
        ..Config::default()
    };
    let short_stale = measure_cfg(&paths, "session_t09", &cfg_short, None, T1 + 1001).unwrap();
    assert!(!short_stale.fresh);
    assert!(short_stale.stale);
    assert_eq!(short_stale.fresh_window_ms, 1000.0);
    let short_fresh = measure_cfg(&paths, "session_t09", &cfg_short, None, T1 + 1000).unwrap();
    assert!(short_fresh.fresh);

    // freshness_ms = 0 falls back to DEFAULT_CONFIG.freshness_ms (300000).
    let cfg_zero = Config {
        freshness_ms: 0,
        ..Config::default()
    };
    let zero = measure_cfg(&paths, "session_t09", &cfg_zero, None, T1 + 300_000).unwrap();
    assert_eq!(zero.fresh_window_ms, 300000.0);
    assert!(zero.fresh);
}

// ---------------------------------------------------------------- T10
#[test]
fn t10_limit_unknown_pct_null() {
    let tmp = TempDir::new("t10");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("no/such-model"),
        measured_line(json!(90000), T1)
    );
    create_session(&paths, "wd_test", "session_t10a", &wire);
    let r = measure(&paths, "session_t10a", T1 + 1000).expect("result");
    assert!(!r.limit_known);
    assert_eq!(r.limit, None);
    assert_eq!(r.pct, None);
    assert_eq!(r.limit_source, "config.toml 未找到模型 no/such-model");
    let v = r.to_value();
    assert!(v["pct"].is_null());
    assert!(v["limit"].is_null());
    assert_eq!(v["limit_known"], json!(false));

    // Missing config.toml -> unreadable, still no pct.
    let tmp2 = TempDir::new("t10b");
    let paths2 = Paths::new(tmp2.path());
    let wire2 = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(90000), T1)
    );
    create_session(&paths2, "wd_test", "session_t10b", &wire2);
    let r2 = measure(&paths2, "session_t10b", T1 + 1000).expect("result");
    assert!(!r2.limit_known);
    assert_eq!(r2.pct, None);
    assert_eq!(r2.limit_source, "config.toml 不可读");

    // No alias at all -> default_model fallback with known=false -> pct null.
    let wire3 = measured_line(json!(90000), T1);
    create_session(&paths, "wd_test", "session_t10c", &wire3);
    let r3 = measure(&paths, "session_t10c", T1 + 1000).expect("result");
    assert_eq!(r3.limit, Some(100000.0));
    assert!(!r3.limit_known);
    assert_eq!(r3.pct, None);
    assert_eq!(r3.limit_source, "默认模型 test/model（本会话模型未确认）");
    assert_eq!(r3.model, None);
}

// ---------------------------------------------------------------- HOST-EXISTING-008/009/010
#[test]
fn host_existing_008_009_010_first_measure() {
    let tmp = TempDir::new("h08");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    create_session(&paths, "wd_test", "session_measure", &wire);
    let m1 = measure(&paths, "session_measure", T1 + 1000).expect("m1");
    assert_eq!(m1.tokens, 60000.0, "HOST-EXISTING-008");
    assert_eq!(m1.pct, Some(60.0), "HOST-EXISTING-009");
    assert!(m1.limit_known, "HOST-EXISTING-010");
    assert!(m1.limit_known && m1.pct == Some(60.0));
    println!(
        "PASS HOST-EXISTING-008/009/010 first measure tokens={} pct={:?} limit_known={}",
        m1.tokens, m1.pct, m1.limit_known
    );
}

// ---------------------------------------------------------------- HOST-EXISTING-011/012/013
#[test]
fn host_existing_011_012_013_incremental_big_output_delta_overflow() {
    let tmp = TempDir::new("h11");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let wire_path = create_session(&paths, "wd_test", "session_measure", &wire);

    // m1: first measurement.
    let m1 = measure(&paths, "session_measure", T1 + 1000).expect("m1");
    assert_eq!(m1.tokens, 60000.0);
    let cache1 = cache_of(&m1);
    let size1 = std::fs::metadata(&wire_path).unwrap().len();

    // 011: append a newer measured 70000 -> incremental reads new measurement, not stale.
    let appended_70000 = measured_line(json!(70000), T2);
    append_str(&wire_path, &appended_70000);
    let size2 = std::fs::metadata(&wire_path).unwrap().len();
    let m2 = measure_with_cache(&paths, "session_measure", &cache1, T2 + 1000).expect("m2");
    assert_eq!(m2.tokens, 70000.0, "HOST-EXISTING-011");
    assert!(!m2.stale, "HOST-EXISTING-011");
    assert!(!m2.from_cache);
    assert!(m2.fresh);
    assert_eq!(m2.source, "measured");
    assert_eq!(m2.measured_at, Some(T2 as f64));
    assert_eq!(m2.pct, Some(70.0));
    assert_eq!(m2.read_windows, vec![[0, size2]]);
    assert_eq!(m2.delta_bytes, (size2 - size1) as f64);
    assert!(m2.cache_hit);
    assert_eq!(m2.miss_reason, None);
    assert_eq!(m2.cache.size, size2);
    let cache2 = cache_of(&m2);

    // 012: append a 1.2MB tool.result -> returns previous value + stale (cache reuse).
    let big_tool = tool_result_line('x', 1_200_000);
    append_str(&wire_path, &big_tool);
    let m3 = measure_with_cache(&paths, "session_measure", &cache2, T2 + 2000).expect("m3");
    assert_eq!(m3.tokens, 70000.0, "HOST-EXISTING-012");
    assert!(m3.stale, "HOST-EXISTING-012");
    assert!(m3.from_cache);
    assert!(m3.fresh);
    assert_eq!(m3.miss_reason.as_deref(), Some("overlap-older-event"));
    assert_eq!(m3.pct, Some(70.0));
    assert_eq!(m3.age_ms, Some(2000.0));
    assert_eq!(
        m3.reason,
        "沿用缓存测量（overlap-older-event；年龄 2s；未超时限）"
    );
    let cache3 = cache_of(&m3);
    let size3 = m3.cache.size;
    assert!(size3 > size2);

    // 013: >4MB delta where head (1MB) and tail (4MB) both miss -> cached stale, delta-overflow.
    let mut giant = String::new();
    giant.push_str(&tool_result_line('a', 1_100_000));
    giant.push_str(&measured_line(json!(80000), T3));
    giant.push_str(&tool_result_line('b', 4_500_000));
    append_str(&wire_path, &giant);
    let size4 = std::fs::metadata(&wire_path).unwrap().len();
    assert!(size4 - size3 > 4 * 1024 * 1024);
    let m4 = measure_with_cache(&paths, "session_measure", &cache3, T3 + 1000).expect("m4");
    assert_eq!(m4.tokens, 70000.0, "HOST-EXISTING-013");
    assert!(m4.stale, "HOST-EXISTING-013");
    assert!(m4.from_cache);
    assert_eq!(m4.miss_reason.as_deref(), Some("delta-overflow"));
    assert!(m4.cache_hit);
    assert_eq!(m4.pct, Some(70.0));
    assert!(m4.limit_known);
    assert_eq!(m4.limit_source, "config.toml·test/model");
    assert_eq!(m4.measured_at, Some(T2 as f64));
    assert_eq!(m4.age_ms, Some(6000.0));
    assert!(m4.fresh);
    assert_eq!(m4.stale_ms, 6000.0);
    assert_eq!(m4.delta_bytes, (size4 - size3) as f64);
    let head_from = size3.saturating_sub(8192);
    let head_to = size4.min(size3 + 1024 * 1024);
    let tail_from = size4.saturating_sub(4 * 1024 * 1024);
    assert_eq!(
        m4.read_windows,
        vec![[head_from, head_to], [tail_from, size4]]
    );
    assert_eq!(
        m4.reason,
        "沿用缓存测量（delta-overflow；年龄 6s；未超时限）"
    );
    println!(
        "PASS HOST-EXISTING-011/012/013 m2.tokens={} m3.tokens={} stale={} m4.tokens={} stale={} miss={:?}",
        m2.tokens, m3.tokens, m3.stale, m4.tokens, m4.stale, m4.miss_reason
    );
}

// ---------------------------------------------------------------- HOST-EXISTING-209/210/211
#[test]
fn host_existing_209_210_211_old_measure_not_healthy_idle_not_busy() {
    let tmp = TempDir::new("h209");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(10000), T1)
    );
    create_session(&paths, "wd_test", "session_stale_measure", &wire);
    let now = T1 + 360_000;
    let m = measure(&paths, "session_stale_measure", now).expect("mA");
    assert!(!m.fresh, "HOST-EXISTING-209");
    assert!(m.stale, "HOST-EXISTING-209");
    assert_eq!(m.pct, Some(10.0), "HOST-EXISTING-210");
    assert!(!m.fresh, "HOST-EXISTING-210");
    assert!(!m.session_busy, "HOST-EXISTING-211");
    assert!(!m.measurement_behind);
    assert_eq!(m.age_ms, Some(360_000.0));
    assert_eq!(m.stale_ms, 360_000.0);
    assert_eq!(m.measured_at, Some(T1 as f64));
    assert_eq!(m.latest_llm_at, Some(T1 as f64));
    assert_eq!(m.source, "measured");
    assert!(m.limit_known);
    println!(
        "PASS HOST-EXISTING-209/210/211 fresh={} stale={} pct={:?} session_busy={}",
        m.fresh, m.stale, m.pct, m.session_busy
    );
}

// ---------------------------------------------------------------- HOST-EXISTING-216/217/218
#[test]
fn host_existing_216_217_218_new_events_without_measure_marks_unavailable() {
    let tmp = TempDir::new("h216");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(10000), T1)
    );
    let wire_path = create_session(&paths, "wd_test", "session_stale_measure", &wire);
    let m_a = measure(&paths, "session_stale_measure", T1 + 360_000).expect("mA");
    let cache_a = cache_of(&m_a);

    append_str(
        &wire_path,
        &format!(
            "{}{}",
            json_line(
                json!({"type":"turn.prompt","agentId":"main","turnId":1,"time":T1 + 360_500})
            ),
            json_line(
                json!({"type":"context.append_loop_event","agentId":"main","time":T1 + 360_600})
            )
        ),
    );
    let m_b =
        measure_with_cache(&paths, "session_stale_measure", &cache_a, T1 + 361_000).expect("mB");
    assert!(
        m_b.miss_reason.as_deref().is_some_and(|s| !s.is_empty()),
        "HOST-EXISTING-216"
    );
    assert_eq!(m_b.miss_reason.as_deref(), Some("overlap-older-event"));
    assert!(m_b.from_cache, "HOST-EXISTING-217");
    assert!(!m_b.fresh, "HOST-EXISTING-218");
    assert!(m_b.stale);
    assert_eq!(m_b.tokens, 10000.0);
    assert_eq!(m_b.pct, Some(10.0));
    assert_eq!(m_b.age_ms, Some(361_000.0));
    assert_eq!(m_b.stale_ms, 361_000.0);
    assert_eq!(m_b.measured_at, Some(T1 as f64));
    assert_eq!(
        m_b.reason,
        "沿用缓存测量（overlap-older-event；年龄 361s；已超 300s 时限，不得判健康）"
    );
    assert_eq!(m_b.latest_event_at, Some((T1 + 360_600) as f64));
    assert_eq!(
        m_b.latest_event_type.as_deref(),
        Some("context.append_loop_event")
    );
    assert!(!m_b.session_busy);
    println!(
        "PASS HOST-EXISTING-216/217/218 miss={:?} from_cache={} fresh={}",
        m_b.miss_reason, m_b.from_cache, m_b.fresh
    );
}

// ---------------------------------------------------------------- HOST-EXISTING-219/220
#[test]
fn host_existing_219_220_new_measure_recovers_fresh_turn_recorded() {
    let tmp = TempDir::new("h219");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(10000), T1)
    );
    let wire_path = create_session(&paths, "wd_test", "session_stale_measure", &wire);
    let m_a = measure(&paths, "session_stale_measure", T1 + 360_000).expect("mA");
    let cache_a = cache_of(&m_a);

    let t_new = T1 + 362_000;
    append_str(
        &wire_path,
        &format!(
            "{}{}{}",
            json_line(
                json!({"type":"turn.prompt","agentId":"main","turnId":1,"time":T1 + 360_500})
            ),
            json_line(
                json!({"type":"context.append_loop_event","agentId":"main","time":T1 + 360_600})
            ),
            turn_recorded_line(json!(40000), t_new)
        ),
    );
    let m_c =
        measure_with_cache(&paths, "session_stale_measure", &cache_a, t_new + 1000).expect("mC");
    assert!(m_c.fresh, "HOST-EXISTING-219");
    assert_eq!(m_c.tokens, 40000.0, "HOST-EXISTING-219");
    assert!(!m_c.stale, "HOST-EXISTING-219");
    assert_eq!(m_c.source, "turn_recorded", "HOST-EXISTING-220");
    assert!(!m_c.from_cache);
    assert_eq!(m_c.pct, Some(40.0));
    assert!(m_c.limit_known);
    assert_eq!(m_c.limit, Some(100000.0));
    assert_eq!(m_c.limit_source, "config.toml·test/model");
    assert_eq!(m_c.model.as_deref(), Some("test/model"));
    assert_eq!(m_c.measured_at, Some(t_new as f64));
    assert_eq!(m_c.age_ms, Some(1000.0));
    assert_eq!(m_c.miss_reason, None);
    assert_eq!(m_c.cache_invalid_reason, None);
    assert_eq!(
        m_c.reason,
        "新事件 turn_recorded（时间 2023-11-14T22:19:22.000Z）"
    );
    println!(
        "PASS HOST-EXISTING-219/220 fresh={} tokens={} stale={} source={}",
        m_c.fresh, m_c.tokens, m_c.stale, m_c.source
    );
}

// ---------------------------------------------------------------- HOST-EXISTING-222/223/224
#[test]
fn host_existing_222_223_alternating_sessions_keep_own_values_and_cache_binding() {
    let tmp = TempDir::new("h222");
    let paths = paths_with_models_config(&tmp);
    let wire_a = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(70000), T1)
    );
    create_session(&paths, "wd_test", "session_measure", &wire_a);
    let wire_b = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(40000), T2)
    );
    create_session(&paths, "wd_test", "session_stale_measure", &wire_b);

    let m_a1 = measure(&paths, "session_measure", T1 + 1000).expect("mA1");
    let m_b1 = measure(&paths, "session_stale_measure", T2 + 1000).expect("mB1");
    let cache_a = cache_of(&m_a1);
    let m_a2 = measure_with_cache(&paths, "session_measure", &cache_a, T1 + 2000).expect("mA2");
    assert_ne!(m_a1.tokens, m_b1.tokens, "HOST-EXISTING-222");
    assert_eq!(m_a1.tokens, m_a2.tokens, "HOST-EXISTING-222");
    assert_eq!(m_a1.tokens, 70000.0);
    assert_eq!(m_b1.tokens, 40000.0);
    assert_eq!(m_a2.tokens, 70000.0);
    assert_eq!(
        m_a1.cache.session_id, "session_measure",
        "HOST-EXISTING-223"
    );
    assert_eq!(m_b1.cache.session_id, "session_stale_measure");
    assert_eq!(m_a2.cache.session_id, "session_measure");
    println!(
        "PASS HOST-EXISTING-222/223 A={} B={} A2={} cache.session_id={}",
        m_a1.tokens, m_b1.tokens, m_a2.tokens, m_a1.cache.session_id
    );
}

#[test]
fn host_existing_224_cross_session_cache_invalidated_session_mismatch() {
    let tmp = TempDir::new("h224");
    let paths = paths_with_models_config(&tmp);
    let wire_a = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(70000), T1)
    );
    create_session(&paths, "wd_test", "session_measure", &wire_a);
    let wire_b = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(40000), T2)
    );
    let wire_b_path = create_session(&paths, "wd_test", "session_stale_measure", &wire_b);
    let size_b = wire_b.len() as u64;

    let m_a1 = measure(&paths, "session_measure", T1 + 1000).expect("mA1");
    let mut foreign = cache_of(&m_a1);
    foreign["session_id"] = json!("session_someone_else");
    foreign["file"] = json!(wire_b_path.to_string_lossy().to_string());

    let m_cross =
        measure_with_cache(&paths, "session_stale_measure", &foreign, T2 + 1000).expect("mCross");
    assert_eq!(
        m_cross.cache_invalid_reason.as_deref(),
        Some("session-mismatch"),
        "HOST-EXISTING-224"
    );
    assert!(!m_cross.cache_hit);
    assert_eq!(m_cross.tokens, 40000.0);
    assert!(!m_cross.from_cache);
    assert_eq!(m_cross.miss_reason, None);
    assert_eq!(m_cross.read_windows, vec![[0, size_b]]);
    assert_eq!(m_cross.delta_bytes, size_b as f64);
    println!(
        "PASS HOST-EXISTING-224 cache_invalid_reason={:?} tokens={}",
        m_cross.cache_invalid_reason, m_cross.tokens
    );
}

// ---------------------------------------------------------------- HOST-EXISTING-225/226
#[test]
fn host_existing_225_226_unknown_limit_and_usage_record_tokens() {
    let tmp = TempDir::new("h225");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        measured_agent_line("main", json!(90000), T1),
        usage_line(
            "no/such-model",
            json!(5000),
            json!(100),
            json!(0),
            json!(0),
            T2
        )
    );
    create_session(&paths, "wd_test", "session_unknown_limit_stale", &wire);
    let m = measure(&paths, "session_unknown_limit_stale", T2 + 1000).expect("mE");
    assert!(!m.limit_known, "HOST-EXISTING-225");
    assert_eq!(m.pct, None, "HOST-EXISTING-225");
    assert!(m.to_value()["pct"].is_null());
    assert_eq!(m.limit, None);
    assert_eq!(m.limit_source, "config.toml 未找到模型 no/such-model");
    assert_eq!(m.model.as_deref(), Some("no/such-model"));
    assert_eq!(m.tokens, 5100.0, "HOST-EXISTING-226");
    assert_eq!(m.source, "usage", "HOST-EXISTING-226");
    assert_eq!(m.measured_at, Some(T2 as f64));
    assert!(m.fresh);
    assert!(!m.stale);
    assert_eq!(m.reason, "新事件 usage（时间 2023-11-14T22:13:25.000Z）");
    println!(
        "PASS HOST-EXISTING-225/226 limit_known={} pct={:?} tokens={} source={}",
        m.limit_known, m.pct, m.tokens, m.source
    );
}

// ---------------------------------------------------------------- reason + edge semantics
#[test]
fn reason_new_event_with_unknown_time() {
    let tmp = TempDir::new("reason-unknown");
    let paths = paths_with_models_config(&tmp);
    let wire = json_line(json!({"type":"token_counting.measured","tokens":50000}));
    create_session(&paths, "wd_test", "session_unknown_time", &wire);
    let r = measure(&paths, "session_unknown_time", T1).expect("result");
    assert_eq!(r.tokens, 50000.0);
    assert_eq!(r.measured_at, None);
    assert_eq!(r.age_ms, None);
    assert!(!r.fresh);
    assert!(r.stale);
    assert!(!r.from_cache);
    assert_eq!(r.stale_ms, 0.0);
    assert_eq!(r.latest_llm_at, None);
    assert_eq!(r.cache.last_llm_at, 0.0);
    assert_eq!(r.cache.last_time, None);
    assert_eq!(r.reason, "新事件 measured（时间 未知）");
    assert!(r.to_value()["measured_at"].is_null());
    assert!(r.to_value()["age_ms"].is_null());
    assert!(r.to_value()["latest_llm_at"].is_null());
}

#[test]
fn miss_reason_no_new_token_event_keeps_cache() {
    let tmp = TempDir::new("miss-none");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        measured_line(json!(60000), T1),
        tool_result_line('z', 20_000)
    );
    let wire_path = create_session(&paths, "wd_test", "session_miss_none", &wire);
    let m1 = measure(&paths, "session_miss_none", T1 + 1000).expect("m1");
    assert_eq!(m1.tokens, 60000.0);
    let cache1 = cache_of(&m1);
    let size1 = m1.wire_size;

    append_str(&wire_path, &tool_result_line('q', 100));
    let size2 = std::fs::metadata(&wire_path).unwrap().len();
    let m2 = measure_with_cache(&paths, "session_miss_none", &cache1, T1 + 2000).expect("m2");
    assert_eq!(m2.tokens, 60000.0);
    assert_eq!(m2.miss_reason.as_deref(), Some("no-new-token-event"));
    assert!(m2.from_cache);
    assert!(m2.stale);
    assert!(m2.fresh);
    assert_eq!(m2.age_ms, Some(2000.0));
    assert_eq!(
        m2.reason,
        "沿用缓存测量（no-new-token-event；年龄 2s；未超时限）"
    );
    let from = size1.saturating_sub(8192);
    assert_eq!(m2.read_windows, vec![[from, size2]]);
    assert_eq!(m2.delta_bytes, (size2 - size1) as f64);
    assert_eq!(m2.latest_llm_at, Some(T1 as f64));
}

#[test]
fn probe_newer_token_rescues_middle_gap() {
    let tmp = TempDir::new("probe");
    let paths = paths_with_models_config(&tmp);
    let content = format!(
        "{}{}",
        measured_line(json!(60000), T1),
        tool_result_line('f', 100_000)
    );
    let wire_path = create_session(&paths, "wd_test", "session_probe", &content);
    let size = content.len() as u64;
    let old_t = T1 - 10_000;
    let cache = json!({
        "session_id": "session_probe",
        "file": wire_path.to_string_lossy().to_string(),
        "size": size,
        "last_tokens": 50000,
        "last_time": old_t,
        "last_alias": "test/model",
        "last_source": "measured",
        "last_limit": 100000,
        "last_limit_source": "config.toml·test/model",
        "last_limit_known": true,
        "last_llm_at": old_t,
        "updated_at": old_t
    });
    let r = measure_with_cache(&paths, "session_probe", &cache, T1 + 1000).expect("result");
    assert_eq!(r.tokens, 60000.0);
    assert_eq!(r.source, "measured");
    assert_eq!(r.measured_at, Some(T1 as f64));
    assert!(!r.from_cache);
    assert!(!r.stale);
    assert!(r.fresh);
    assert_eq!(r.pct, Some(60.0));
    assert!(r.limit_known);
    assert_eq!(r.limit_source, "config.toml·test/model");
    // Node keeps missReason once set even when the probe rescues a fresh measurement.
    assert_eq!(r.miss_reason.as_deref(), Some("no-new-token-event"));
    assert_eq!(r.cache_invalid_reason, None);
    assert!(r.cache_hit);
    assert_eq!(
        r.read_windows,
        vec![[size.saturating_sub(8192), size], [0, size]]
    );
    assert_eq!(r.reason, "新事件 measured（时间 2023-11-14T22:13:20.000Z）");
}

#[test]
fn wire_mtime_and_active_window() {
    let tmp = TempDir::new("active");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let wire_path = create_session(&paths, "wd_test", "session_active", &wire);
    let mtime_ms = T1 + 500;
    let mt = UNIX_EPOCH + Duration::from_millis(mtime_ms as u64);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&wire_path)
        .unwrap()
        .set_modified(mt)
        .unwrap();

    let cfg_active = Config {
        wire_active_ms: 1000,
        ..Config::default()
    };
    let r = measure_cfg(&paths, "session_active", &cfg_active, None, T1 + 1000).unwrap();
    assert_eq!(r.wire_mtime, Some(mtime_ms as f64));
    assert!(r.wire_active);
    assert_eq!(r.latest_event_at, Some(T1 as f64));

    let cfg_inactive = Config {
        wire_active_ms: 400,
        ..Config::default()
    };
    let r2 = measure_cfg(&paths, "session_active", &cfg_inactive, None, T1 + 1000).unwrap();
    assert!(!r2.wire_active);
    assert!(!r2.session_busy);

    let cfg_zero = Config {
        wire_active_ms: 0,
        ..Config::default()
    };
    let r3 = measure_cfg(&paths, "session_active", &cfg_zero, None, T1 + 1000).unwrap();
    assert!(r3.wire_active, "wire_active_ms=0 falls back to 300000");
}

#[test]
fn freshness_reason_rounds_window_seconds() {
    let tmp = TempDir::new("fresh-reason");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let wire_path = create_session(&paths, "wd_test", "session_fresh_reason", &wire);
    let m1 = measure(&paths, "session_fresh_reason", T1 + 1000).unwrap();
    let cache = cache_of(&m1);
    append_str(
        &wire_path,
        &json_line(json!({"type":"turn.prompt","agentId":"main","time":T1 + 500})),
    );
    let cfg = Config {
        freshness_ms: 500,
        ..Config::default()
    };
    let r = measure_cfg(
        &paths,
        "session_fresh_reason",
        &cfg,
        Some(&cache),
        T1 + 1000,
    )
    .unwrap();
    assert!(!r.fresh);
    assert!(r.stale);
    assert!(r.from_cache);
    assert_eq!(
        r.reason,
        "沿用缓存测量（overlap-older-event；年龄 1s；已超 1s 时限，不得判健康）"
    );
}

#[test]
fn cache_limit_reuse_requires_alias_match_and_manual_limit_wins() {
    let tmp = TempDir::new("reuse");
    let paths = Paths::new(tmp.path()); // intentionally no config.toml
    assert!(!paths.config_toml().exists());
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T2)
    );
    let wire_path = create_session(&paths, "wd_test", "session_reuse", &wire);
    let size = wire.len() as u64;
    let cache = cache_between(&wire_path, "session_reuse", size, 50000.0, T1);

    let r = measure_with_cache(&paths, "session_reuse", &cache, T2 + 1000).expect("reuse");
    assert_eq!(r.tokens, 60000.0);
    assert_eq!(r.limit, Some(100000.0));
    assert_eq!(r.limit_source, "config.toml·test/model");
    assert!(r.limit_known);
    assert_eq!(r.pct, Some(60.0));
    assert!(!r.from_cache);

    // last_alias mismatch -> falls back to resolveModelLimit -> config.toml unreadable.
    let mut mismatched = cache.clone();
    mismatched["last_alias"] = json!("other/model");
    let r2 = measure_with_cache(&paths, "session_reuse", &mismatched, T2 + 1000).expect("fallback");
    assert_eq!(r2.limit, None);
    assert_eq!(r2.limit_source, "config.toml 不可读");
    assert!(!r2.limit_known);
    assert_eq!(r2.pct, None);

    // Manual model_limit always takes the resolveModelLimit branch (highest priority).
    let cfg_manual = Config {
        model_limit: Some(50000.0),
        ..Config::default()
    };
    let r3 = measure_cfg(
        &paths,
        "session_reuse",
        &cfg_manual,
        Some(&cache),
        T2 + 1000,
    )
    .expect("manual");
    assert_eq!(r3.limit, Some(50000.0));
    assert_eq!(r3.limit_source, "config.json（手动指定）");
    assert!(r3.limit_known);
    assert_eq!(r3.pct, Some(120.0));
}

#[test]
fn pct_rounding_half_boundaries_match_js_math_round() {
    let tmp = TempDir::new("round");
    let paths = paths_with_models_config(&tmp);
    let cfg_manual = Config {
        model_limit: Some(2000.0),
        ..Config::default()
    };
    // (1 / 2000) * 1000 = 0.5 -> Math.round(0.5) = 1 -> pct = 0.1 (positive half rounds up).
    let wire = measured_line(json!(1), T1);
    create_session(&paths, "wd_test", "session_round_a", &wire);
    let a = measure_cfg(&paths, "session_round_a", &cfg_manual, None, T1 + 1000).unwrap();
    assert_eq!(a.pct, Some(0.1));

    // tokens=60050, limit=100000 -> (60050/100000)*1000 = 600.5 in f64 -> Math.round(600.5)
    // = 601 -> pct = 60.1 (the "60.05%" half boundary rounds up, same IEEE ops as Node).
    let wire2 = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60050), T1)
    );
    create_session(&paths, "wd_test", "session_round_b", &wire2);
    let b = measure_cfg(
        &paths,
        "session_round_b",
        &Config::default(),
        None,
        T1 + 1000,
    )
    .unwrap();
    let expected = (60050.0_f64 / 100000.0_f64 * 1000.0).round() / 10.0;
    assert_eq!(b.pct, Some(expected));
    assert_eq!(b.pct, Some(60.1));

    // Just below the boundary: 60049/100000*1000 = 600.49 -> rounds down to 600 -> 60.0.
    let wire3 = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60049), T1)
    );
    create_session(&paths, "wd_test", "session_round_c", &wire3);
    let c = measure_cfg(
        &paths,
        "session_round_c",
        &Config::default(),
        None,
        T1 + 1000,
    )
    .unwrap();
    assert_eq!(c.pct, Some(60.0));
}

#[test]
fn measure_returns_none_without_wire_or_token_event() {
    let tmp = TempDir::new("none");
    let paths = paths_with_models_config(&tmp);
    assert!(measure(&paths, "session_missing", T1).is_none());

    let only_request = llm_request_line("test/model");
    create_session(&paths, "wd_test", "session_no_token", &only_request);
    assert!(measure(&paths, "session_no_token", T1).is_none());

    let only_progress = json_line(json!({"type":"turn.ended","agentId":"main","time":T1}));
    create_session(&paths, "wd_test", "session_only_progress", &only_progress);
    assert!(measure(&paths, "session_only_progress", T1).is_none());

    create_session(&paths, "wd_test", "session_empty_wire", "");
    assert!(measure(&paths, "session_empty_wire", T1).is_none());
}

#[test]
fn cache_array_measure_value_counts_as_wire_changed() {
    let tmp = TempDir::new("cache-array");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    create_session(&paths, "wd_test", "session_arr", &wire);
    let cache = json!([1, 2, 3]);
    let r = measure_with_cache(&paths, "session_arr", &cache, T1 + 1000).unwrap();
    assert_eq!(r.cache_invalid_reason.as_deref(), Some("wire-changed"));
    assert_eq!(r.tokens, 60000.0);
}

#[test]
fn state_session_measure_value_integration() {
    // Mirrors passing `state.sessions[sid].measure` (Option<Map>) through serde_json::Value.
    let tmp = TempDir::new("state-measure");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let wire_path = create_session(&paths, "wd_test", "session_state_integration", &wire);
    let m1 = measure(&paths, "session_state_integration", T1 + 1000).unwrap();
    let measure_map: serde_json::Map<String, Value> = m1
        .cache
        .to_value()
        .as_object()
        .cloned()
        .expect("cache object");
    let session = lh_core::state::Session {
        measure: Some(measure_map),
        ..Default::default()
    };
    let session_value = serde_json::to_value(&session).unwrap();
    let measure_value = session_value.get("measure").unwrap();
    assert_eq!(
        measure_value["file"],
        json!(wire_path.to_string_lossy().to_string())
    );
    append_str(&wire_path, &measured_line(json!(65000), T2));
    let m2 = measure_session(
        &paths,
        "session_state_integration",
        &Config::default(),
        Some(measure_value),
        T2 + 1000,
    )
    .expect("m2");
    assert_eq!(m2.tokens, 65000.0);
    assert!(m2.cache_hit);
    assert!(!m2.from_cache);
    assert!(!m2.stale);
    assert_eq!(m2.pct, Some(65.0));
}
