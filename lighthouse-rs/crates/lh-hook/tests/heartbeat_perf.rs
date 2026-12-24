mod support;

use std::time::Instant;

use serde_json::json;
use support::*;

#[test]
fn heartbeat_p99_under_2s_and_no_network_code() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources: Vec<(&str, String)> = Vec::new();
    for rel in [
        "src/lib.rs",
        "src/guard.rs",
        "src/messages.rs",
        "src/bin/hook-harness.rs",
        "Cargo.toml",
    ] {
        let path = manifest_dir.join(rel);
        sources.push((rel, std::fs::read_to_string(&path).expect("read source")));
    }
    for (name, text) in &sources {
        for forbidden in [
            "TcpStream",
            "TcpListener",
            "UdpSocket",
            "std::net",
            "reqwest",
            "hyper",
            "ureq",
            "curl",
        ] {
            assert!(
                !text.contains(forbidden),
                "{name} contains forbidden network token {forbidden}"
            );
        }
    }
    let cargo = &sources.last().unwrap().1;
    let dep_section = cargo
        .split("[dependencies]")
        .nth(1)
        .expect("dependencies section");
    let deps: Vec<&str> = dep_section
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with('['))
        .collect();
    assert_eq!(deps.len(), 2, "only lh-core + serde_json allowed: {deps:?}");
    assert!(deps[0].starts_with("lh-core"), "{deps:?}");
    assert!(deps[1].starts_with("serde_json"), "{deps:?}");

    let home = basic_home("perf");
    let project = project_dir(&home);
    let sid = "session_perf";
    mk_session(&home, sid, &project, Some(60000));
    let warm = home.run_hook("heartbeat", &json!({"session_id": sid}));
    assert_eq!(warm.status, 0);

    let runs = 60usize;
    let mut samples_ms: Vec<f64> = Vec::with_capacity(runs);
    for _ in 0..runs {
        let started = Instant::now();
        let out = home.run_hook("heartbeat", &json!({"session_id": sid}));
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(out.status, 0);
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
        samples_ms.push(elapsed);
    }
    let mut sorted = samples_ms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pick = |p: f64| -> f64 {
        let idx = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
        sorted[idx.saturating_sub(1).min(sorted.len() - 1)]
    };
    let p50 = pick(50.0);
    let p95 = pick(95.0);
    let p99 = pick(99.0);
    let max = *sorted.last().unwrap();
    println!(
        "heartbeat-p99: runs={runs} p50={p50:.1}ms p95={p95:.1}ms p99={p99:.1}ms max={max:.1}ms"
    );
    if let Ok(out_path) = std::env::var("L05_HEARTBEAT_OUT") {
        let samples: Vec<String> = samples_ms.iter().map(|v| format!("{v:.1}")).collect();
        let content = format!(
            "channel\theartbeat\nruns\t{runs}\np50_ms\t{p50:.1}\np95_ms\t{p95:.1}\np99_ms\t{p99:.1}\nmax_ms\t{max:.1}\nthreshold_ms\t2000\nverdict\t{}\nsamples_ms\t{}\n",
            if p99 < 2000.0 { "PASS" } else { "FAIL" },
            samples.join(",")
        );
        std::fs::write(out_path, content).expect("write heartbeat p99 output");
    }
    assert!(p99 < 2000.0, "heartbeat p99 {p99:.1}ms exceeds 2000ms");
}
