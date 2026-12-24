mod support;

use serde_json::json;
use support::*;

#[test]
fn forced_panic_library_entry_catches_and_logs() {
    let home = basic_home("paniclib");
    let paths = home.paths();
    let payload = json!({"session_id": "sid"});

    // Control: default run_hook never injects a panic (no env involved).
    let normal = lh_hook::run_hook("user-prompt-submit", &payload, &paths, now_ms());
    assert_eq!(normal.exit_code, 0);
    assert!(normal.stdout.is_empty());
    assert!(normal.stderr.is_empty());
    assert!(
        !log_messages(&home)
            .iter()
            .any(|m| m == "guard error: injected panic for test"),
        "default run_hook must not inject panic: {:?}",
        log_messages(&home)
    );
    let before_state = if home.state_path().exists() {
        Some(std::fs::read(home.state_path()).unwrap())
    } else {
        None
    };

    // Explicit test injection path: panic caught, logged, fail-open allow.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_info| {}));
    let outcome =
        lh_hook::run_hook_test_inject("user-prompt-submit", &payload, &paths, now_ms(), true);
    std::panic::set_hook(previous_hook);
    assert_eq!(outcome.exit_code, 0);
    assert!(outcome.stdout.is_empty());
    assert!(outcome.stderr.is_empty());
    assert!(
        log_messages(&home)
            .iter()
            .any(|m| m == "guard error: injected panic for test"),
        "log={:?}",
        log_messages(&home)
    );
    let after_state = if home.state_path().exists() {
        Some(std::fs::read(home.state_path()).unwrap())
    } else {
        None
    };
    assert_eq!(
        after_state, before_state,
        "panic path must not create or modify state"
    );

    // Fresh isolated home without prior state: explicit panic leaves no state.json created.
    let home2 = basic_home("paniclib2");
    let out2 = lh_hook::run_hook_test_inject(
        "user-prompt-submit",
        &payload,
        &home2.paths(),
        now_ms(),
        true,
    );
    assert_eq!(out2.exit_code, 0);
    assert!(out2.stdout.is_empty() && out2.stderr.is_empty());
    assert!(
        !home2.state_path().exists(),
        "panic path must not write state"
    );
}
