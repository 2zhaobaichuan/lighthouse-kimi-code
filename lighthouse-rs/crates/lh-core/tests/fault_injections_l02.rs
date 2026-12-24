mod l02_support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use l02_support::*;
use lh_core::wire::{latest_wire_event, read_range, scan_forward};
use lh_core::{Config, Paths, measure_session};
use serde_json::json;

const MB: usize = 1024 * 1024;

// ---------------------------------------------------------------- F1
#[test]
fn f1_half_line_json_at_tail_is_skipped() {
    let tmp = TempDir::new("f1");
    let paths = paths_with_models_config(&tmp);
    let valid = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let partial = "{\"type\":\"token_counting.measured\",\"tokens\":99999,\"ti";
    let wire = format!("{valid}{partial}");
    let wire_path = create_session(&paths, "wd_test", "session_f1", &wire);
    let r = measure_no_cache(&paths, "session_f1", T1 + 1000).expect("result");
    assert_eq!(r.tokens, 60000.0);
    assert_eq!(r.source, "measured");
    assert_eq!(r.pct, Some(60.0));

    // Only a half line present -> no event -> None (no panic).
    create_session(&paths, "wd_test", "session_f1_only", partial);
    assert!(measure_no_cache(&paths, "session_f1_only", T1 + 1000).is_none());

    // scan_forward directly: valid line followed by a newer half line.
    let fwd = scan_forward(&wire_path, 0, wire.len() as u64).expect("scan");
    assert_eq!(fwd.tokens, Some(60000.0));

    // Incremental path with a half line appended: no new event, cache reused.
    let m1 = measure_no_cache(&paths, "session_f1", T1 + 1000).unwrap();
    let cache = cache_of(&m1);
    append_str(
        &wire_path,
        "{\"type\":\"token_counting.turn_recorded\",\"tokens\":88888",
    );
    let m2 = measure_with_cache(&paths, "session_f1", &cache, T1 + 2000).expect("m2");
    assert_eq!(m2.tokens, 60000.0);
    assert!(m2.from_cache);
    assert!(m2.stale);
    assert_eq!(m2.miss_reason.as_deref(), Some("overlap-older-event"));

    // latestWireEvent ignores the trailing half line and returns the earlier valid event.
    let latest = latest_wire_event(&wire_path, std::fs::metadata(&wire_path).unwrap().len())
        .expect("latest");
    assert_eq!(latest.at, T1 as f64);
}

// ---------------------------------------------------------------- F2
#[test]
fn f2_invalid_utf8_bytes_lossy_no_panic() {
    let tmp = TempDir::new("f2");
    let paths = paths_with_models_config(&tmp);

    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(llm_request_line("test/model").as_bytes());
    bytes.extend_from_slice(b"{\"type\":\"tool.result\",\"text\":\"");
    bytes.extend_from_slice(&[0xFF, 0xFE, 0xC3, 0x28, 0x80]);
    bytes.extend_from_slice(b"\"}\n");
    bytes.extend_from_slice(measured_line(json!(61000), T1).as_bytes());
    let wire_path = create_session_bytes(&paths, "wd_test", "session_f2a", "/proj", &bytes);
    let r = measure_no_cache(&paths, "session_f2a", T1 + 1000).expect("result");
    assert_eq!(r.tokens, 61000.0);
    assert_eq!(r.model.as_deref(), Some("test/model"));
    assert_eq!(r.source, "measured");
    let text = read_range(&wire_path, 0, bytes.len() as u64);
    assert!(text.contains('\u{FFFD}'), "lossy replacement expected");

    // Invalid bytes inside a JSON string field are lossy-decoded to U+FFFD and still parse.
    let mut bytes2: Vec<u8> = Vec::new();
    bytes2.extend_from_slice(b"{\"type\":\"token_counting.measured\",\"note\":\"");
    bytes2.extend_from_slice(&[0xFF, 0x80]);
    bytes2.extend_from_slice(format!("\",\"tokens\":62000,\"time\":{T1}}}\n").as_bytes());
    create_session_bytes(&paths, "wd_test", "session_f2b", "/proj", &bytes2);
    let r2 = measure_no_cache(&paths, "session_f2b", T1 + 1000).expect("result");
    assert_eq!(r2.tokens, 62000.0);
    assert_eq!(r2.source, "measured");
}

// ---------------------------------------------------------------- F3
#[test]
fn f3_overlong_single_line_no_panic_and_neighbours_ok() {
    let tmp = TempDir::new("f3");
    let paths = paths_with_models_config(&tmp);

    // 1MB tool.result line after the only token event.
    let wire_1mb = format!(
        "{}{}{}",
        llm_request_line("test/model"),
        measured_line(json!(55000), T1),
        tool_result_line('x', MB)
    );
    let wire_1mb_path = create_session(&paths, "wd_test", "session_f3a", &wire_1mb);
    let r = measure_no_cache(&paths, "session_f3a", T1 + 1000).expect("result");
    assert_eq!(r.tokens, 55000.0);
    assert_eq!(r.pct, Some(55.0));
    let fwd = scan_forward(&wire_1mb_path, 0, wire_1mb.len() as u64).expect("scan");
    assert_eq!(fwd.tokens, Some(55000.0));

    // 4MB-class single line.
    let wire_4mb = format!(
        "{}{}{}",
        llm_request_line("test/model"),
        measured_line(json!(56000), T1),
        tool_result_line('y', 4 * MB)
    );
    create_session(&paths, "wd_test", "session_f3b", &wire_4mb);
    let r2 = measure_no_cache(&paths, "session_f3b", T1 + 1000).expect("result");
    assert_eq!(r2.tokens, 56000.0);
    assert_eq!(r2.pct, Some(56.0));

    // Giant line sandwiched between two token events: newest still wins.
    let wire_mid = format!(
        "{}{}{}{}",
        llm_request_line("test/model"),
        measured_line(json!(10000), T1),
        tool_result_line('m', 1_500_000),
        measured_line(json!(20000), T2)
    );
    create_session(&paths, "wd_test", "session_f3c", &wire_mid);
    let r3 = measure_no_cache(&paths, "session_f3c", T2 + 1000).expect("result");
    assert_eq!(r3.tokens, 20000.0);
    assert_eq!(r3.measured_at, Some(T2 as f64));

    // Giant tool.result whose text mentions a progress event name: parsed only because the
    // substring matches, then skipped because its `type` is not a progress type.
    let mut giant_keyword = String::from("{\"type\":\"tool.result\",\"text\":\"");
    giant_keyword.push_str(&"usage.record ".repeat(80_000));
    giant_keyword.push_str("\"}\n");
    let wire_kw = format!(
        "{}{}{}",
        llm_request_line("test/model"),
        measured_line(json!(57000), T1),
        giant_keyword
    );
    create_session(&paths, "wd_test", "session_f3d", &wire_kw);
    let r4 = measure_no_cache(&paths, "session_f3d", T1 + 1000).expect("result");
    assert_eq!(r4.tokens, 57000.0);
}

// ---------------------------------------------------------------- F4
#[test]
fn f4_file_appended_after_and_during_scan_no_loss() {
    let tmp = TempDir::new("f4");
    let paths = paths_with_models_config(&tmp);
    let wire = measured_line(json!(60000), T1);
    let wire_path = create_session(&paths, "wd_test", "session_f4", &wire);

    let m1 = measure_no_cache(&paths, "session_f4", T1 + 1000).expect("m1");
    assert_eq!(m1.tokens, 60000.0);
    let mut cache = cache_of(&m1);
    append_str(&wire_path, &measured_line(json!(70000), T2));
    let m2 = measure_with_cache(&paths, "session_f4", &cache, T2 + 1000).expect("m2");
    assert_eq!(m2.tokens, 70000.0);
    assert!(!m2.from_cache);
    assert!(!m2.stale);
    cache = cache_of(&m2);
    append_str(&wire_path, &measured_line(json!(80000), T3));
    let m3 = measure_with_cache(&paths, "session_f4", &cache, T3 + 1000).expect("m3");
    assert_eq!(m3.tokens, 80000.0);
    assert!(!m3.from_cache);
    assert!(!m3.stale);

    // Concurrent append while the reader repeatedly measures the same wire.
    let tmp2 = TempDir::new("f4-concurrent");
    let paths2 = paths_with_models_config(&tmp2);
    let wire2 = measured_line(json!(1000), T1);
    let wire2_path = create_session(&paths2, "wd_test", "session_f4c", &wire2);
    let initial = measure_no_cache(&paths2, "session_f4c", T1 + 1000).expect("initial");
    let cache2 = cache_of(&initial);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_writer = stop.clone();
    let writer_path = wire2_path.clone();
    let writer = thread::spawn(move || {
        for k in 1..=20 {
            let tokens = 1000 * (k + 1);
            let line = measured_line(json!(tokens), T1 + k * 1000);
            append_str(&writer_path, &line);
            thread::sleep(Duration::from_millis(2));
        }
        stop_writer.store(true, Ordering::SeqCst);
    });
    let mut local_cache = cache2;
    let mut observed = 0usize;
    while !stop.load(Ordering::SeqCst) && observed < 200 {
        if let Some(r) = measure_with_cache(&paths2, "session_f4c", &local_cache, T1 + 30_000) {
            assert!(r.tokens >= 1000.0);
            local_cache = cache_of(&r);
        }
        observed += 1;
        thread::sleep(Duration::from_millis(1));
    }
    writer.join().expect("writer join");
    let last = measure_with_cache(&paths2, "session_f4c", &local_cache, T1 + 30_000)
        .expect("final measure");
    assert_eq!(last.tokens, 21000.0, "last appended event must not be lost");
}

// ---------------------------------------------------------------- F5
#[test]
fn f5_worker_process() {
    let Some(home) = std::env::var_os("LH_L02_F5_HOME") else {
        return;
    };
    let Some(session) = std::env::var_os("LH_L02_F5_SESSION") else {
        return;
    };
    let paths = Paths::new(PathBuf::from(home));
    let sid = session.to_string_lossy().to_string();
    let cfg = Config::default();
    let now = T1 + 1000;
    let first = measure_session(&paths, &sid, &cfg, None, now).expect("first measure");
    let cache = cache_of(&first);
    let second = measure_session(&paths, &sid, &cfg, Some(&cache), now).expect("second measure");
    for (label, r) in [("first", &first), ("second", &second)] {
        println!(
            "LH_L02_F5_RESULT {label} tokens={} pct={} limit_known={} source={}",
            r.tokens,
            r.pct.unwrap_or(-1.0),
            r.limit_known,
            r.source
        );
    }
}

#[test]
fn f5_concurrent_two_processes_scan_same_wire() {
    let tmp = TempDir::new("f5");
    let paths = paths_with_models_config(&tmp);
    let wire = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(70000), T1)
    );
    create_session(&paths, "wd_test", "session_f5", &wire);
    let exe = std::env::current_exe().unwrap();
    let spawn = || {
        std::process::Command::new(&exe)
            .args(["--exact", "f5_worker_process", "--nocapture"])
            .env("LH_L02_F5_HOME", tmp.path())
            .env("LH_L02_F5_SESSION", "session_f5")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn worker")
    };
    let child_a = spawn();
    let child_b = spawn();
    let out_a = child_a.wait_with_output().unwrap();
    let out_b = child_b.wait_with_output().unwrap();
    assert_eq!(
        out_a.status.code(),
        Some(0),
        "child a failed: {}",
        String::from_utf8_lossy(&out_a.stderr)
    );
    assert_eq!(
        out_b.status.code(),
        Some(0),
        "child b failed: {}",
        String::from_utf8_lossy(&out_b.stderr)
    );
    let stdout_a = String::from_utf8_lossy(&out_a.stdout).to_string();
    let stdout_b = String::from_utf8_lossy(&out_b.stdout).to_string();
    let lines_a: Vec<&str> = stdout_a
        .lines()
        .filter(|l| l.starts_with("LH_L02_F5_RESULT"))
        .collect();
    let lines_b: Vec<&str> = stdout_b
        .lines()
        .filter(|l| l.starts_with("LH_L02_F5_RESULT"))
        .collect();
    assert_eq!(lines_a.len(), 2, "stdout a: {stdout_a}");
    assert_eq!(lines_b.len(), 2, "stdout b: {stdout_b}");
    assert_eq!(lines_a, lines_b, "both processes must agree");
    for line in &lines_a {
        assert!(
            line.contains("tokens=70000 pct=70 limit_known=true source=measured"),
            "unexpected result line: {line}"
        );
    }
}

// ---------------------------------------------------------------- F6
#[test]
fn f6_four_mb_delta_jump_overflow_and_head_tail_hits() {
    // Scenario A: head and tail both miss -> cached stale + delta-overflow.
    let tmp_a = TempDir::new("f6a");
    let paths_a = paths_with_models_config(&tmp_a);
    let wire_a = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let path_a = create_session(&paths_a, "wd_test", "session_f6a", &wire_a);
    let m1 = measure_no_cache(&paths_a, "session_f6a", T1 + 1000).unwrap();
    let cache1 = cache_of(&m1);
    append_str(&path_a, &measured_line(json!(70000), T2));
    let m2 = measure_with_cache(&paths_a, "session_f6a", &cache1, T2 + 1000).unwrap();
    assert_eq!(m2.tokens, 70000.0);
    let cache2 = cache_of(&m2);
    append_str(&path_a, &tool_result_line('x', 1_200_000));
    let m3 = measure_with_cache(&paths_a, "session_f6a", &cache2, T2 + 2000).unwrap();
    assert_eq!(m3.tokens, 70000.0);
    assert!(m3.stale);
    let cache3 = cache_of(&m3);
    let size3 = m3.cache.size;
    let mut giant = String::new();
    giant.push_str(&tool_result_line('a', 1_100_000));
    giant.push_str(&measured_line(json!(80000), T3));
    giant.push_str(&tool_result_line('b', 4_500_000));
    append_str(&path_a, &giant);
    let size4 = std::fs::metadata(&path_a).unwrap().len();
    let m4 = measure_with_cache(&paths_a, "session_f6a", &cache3, T3 + 1000).unwrap();
    assert_eq!(m4.tokens, 70000.0);
    assert!(m4.stale);
    assert!(m4.from_cache);
    assert_eq!(m4.miss_reason.as_deref(), Some("delta-overflow"));
    assert!(m4.cache_hit);
    assert_eq!(
        m4.read_windows,
        vec![
            [size3.saturating_sub(8192), size4.min(size3 + MB as u64)],
            [size4.saturating_sub(4 * MB as u64), size4]
        ]
    );

    // Scenario B: new token right after the cache boundary is found in the 1MB head window.
    let tmp_b = TempDir::new("f6b");
    let paths_b = paths_with_models_config(&tmp_b);
    let wire_b = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let path_b = create_session(&paths_b, "wd_test", "session_f6b", &wire_b);
    let mb1 = measure_no_cache(&paths_b, "session_f6b", T1 + 1000).unwrap();
    let cache_b = cache_of(&mb1);
    let size_b1 = mb1.wire_size;
    let mut delta_b = String::new();
    delta_b.push_str(&measured_line(json!(80000), T2));
    delta_b.push_str(&tool_result_line('c', 4_600_000));
    append_str(&path_b, &delta_b);
    let size_b2 = std::fs::metadata(&path_b).unwrap().len();
    let mb2 = measure_with_cache(&paths_b, "session_f6b", &cache_b, T2 + 1000).unwrap();
    assert_eq!(mb2.tokens, 80000.0);
    assert_eq!(mb2.source, "measured");
    assert!(!mb2.from_cache);
    assert!(!mb2.stale);
    assert!(mb2.fresh);
    assert_eq!(mb2.miss_reason, None);
    assert_eq!(mb2.pct, Some(80.0));
    assert_eq!(
        mb2.read_windows,
        vec![
            [
                size_b1.saturating_sub(8192),
                size_b2.min(size_b1 + MB as u64)
            ],
            [size_b2.saturating_sub(4 * MB as u64), size_b2]
        ]
    );

    // Scenario C: new token at the very end is found in the 4MB tail window.
    let tmp_c = TempDir::new("f6c");
    let paths_c = paths_with_models_config(&tmp_c);
    let wire_c = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1)
    );
    let path_c = create_session(&paths_c, "wd_test", "session_f6c", &wire_c);
    let mc1 = measure_no_cache(&paths_c, "session_f6c", T1 + 1000).unwrap();
    let cache_c = cache_of(&mc1);
    let size_c1 = mc1.wire_size;
    let mut delta_c = String::new();
    delta_c.push_str(&tool_result_line('d', 4_600_000));
    delta_c.push_str(&measured_line(json!(90000), T2));
    append_str(&path_c, &delta_c);
    let size_c2 = std::fs::metadata(&path_c).unwrap().len();
    let mc2 = measure_with_cache(&paths_c, "session_f6c", &cache_c, T2 + 1000).unwrap();
    assert_eq!(mc2.tokens, 90000.0);
    assert_eq!(mc2.source, "measured");
    assert!(!mc2.from_cache);
    assert!(!mc2.stale);
    assert!(mc2.fresh);
    assert_eq!(mc2.miss_reason, None);
    assert_eq!(mc2.pct, Some(90.0));
    assert_eq!(
        mc2.read_windows,
        vec![
            [
                size_c1.saturating_sub(8192),
                size_c2.min(size_c1 + MB as u64)
            ],
            [size_c2.saturating_sub(4 * MB as u64), size_c2]
        ]
    );
}

#[test]
fn f6_delta_boundary_exactly_4mb_uses_incremental_path() {
    let tmp = TempDir::new("f6-boundary");
    let paths = paths_with_models_config(&tmp);
    let wire = measured_line(json!(60000), T1);
    let wire_path = create_session(&paths, "wd_test", "session_f6_boundary", &wire);
    let m1 = measure_no_cache(&paths, "session_f6_boundary", T1 + 1000).unwrap();
    let cache = cache_of(&m1);
    let size1 = m1.wire_size;

    let measured_line_text = measured_line(json!(70000), T2);
    let pad_len = 4 * MB - measured_line_text.len();
    let delta_exact = format!(
        "{measured_line_text}{}",
        tool_result_line_of_len(pad_len, 'z')
    );
    assert_eq!(delta_exact.len(), 4 * MB);
    append_str(&wire_path, &delta_exact);
    let size2 = std::fs::metadata(&wire_path).unwrap().len();
    let m2 = measure_with_cache(&paths, "session_f6_boundary", &cache, T2 + 1000).unwrap();
    assert_eq!(m2.tokens, 70000.0);
    assert!(!m2.from_cache);
    assert!(!m2.stale);
    assert_eq!(
        m2.read_windows.len(),
        1,
        "exactly 4MB stays on incremental path"
    );
    assert_eq!(m2.read_windows, vec![[size1.saturating_sub(8192), size2]]);
    assert_eq!(m2.delta_bytes, (4 * MB) as f64);

    let tmp2 = TempDir::new("f6-boundary2");
    let paths2 = paths_with_models_config(&tmp2);
    let wire2_path = create_session(&paths2, "wd_test", "session_f6_boundary2", &wire);
    let m1b = measure_no_cache(&paths2, "session_f6_boundary2", T1 + 1000).unwrap();
    let cache_b = cache_of(&m1b);
    let size_b1 = m1b.wire_size;
    let delta_over = format!(
        "{measured_line_text}{}",
        tool_result_line_of_len(pad_len + 1, 'z')
    );
    assert_eq!(delta_over.len(), 4 * MB + 1);
    append_str(&wire2_path, &delta_over);
    let size_b2 = std::fs::metadata(&wire2_path).unwrap().len();
    let m2b = measure_with_cache(&paths2, "session_f6_boundary2", &cache_b, T2 + 1000).unwrap();
    assert_eq!(m2b.tokens, 70000.0);
    assert_eq!(m2b.read_windows.len(), 2, "4MB+1 switches to head/tail");
    assert_eq!(
        m2b.read_windows,
        vec![
            [
                size_b1.saturating_sub(8192),
                size_b2.min(size_b1 + MB as u64)
            ],
            [size_b2.saturating_sub(4 * MB as u64), size_b2]
        ]
    );
}
