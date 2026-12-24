//! Test-only hook process harness (not part of the 10-file release package). It is the
//! sole reader of the two L05 test override environment variables and forwards them as
//! explicit parameters to `run_process_with_timeout_and_panic`.

fn main() {
    let channel = match std::env::args().nth(1) {
        Some(arg) if !arg.is_empty() => arg,
        _ => "unknown".to_string(),
    };
    let timeout_secs = std::env::var("LIGHTHOUSE_HOOK_TIMEOUT_SECS")
        .ok()
        .and_then(|raw| raw.parse::<i64>().ok())
        .filter(|n| *n >= 1)
        .map(|n| n as u64)
        .unwrap_or(lh_hook::HOOK_TIMEOUT_SECS);
    let force_panic = std::env::var("LIGHTHOUSE_HOOK_FORCE_PANIC").ok().as_deref() == Some("1");
    std::process::exit(lh_hook::run_process_with_timeout_and_panic(
        &channel,
        timeout_secs,
        force_panic,
    ));
}
