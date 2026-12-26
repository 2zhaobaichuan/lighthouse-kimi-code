use lh_intent::{
    SettledFileRecord, ViolationResolutionItem, check_bash_write_scan, check_path_in_scope,
    check_paths_equal, normalize_tool_name, normalize_violation_resolutions,
};

#[test]
fn r5_trailing_slash_equal_and_violation_resolves() {
    assert!(
        check_paths_equal("outdir/", "outdir"),
        "outdir/ and outdir equal"
    );
    assert!(
        check_paths_equal("src\\a\\", "src/a"),
        "backslash trailing sep ignored"
    );
    assert!(check_paths_equal("/", "/"), "root / stays comparable");
    assert!(
        check_paths_equal("C:/", "C:\\"),
        "drive root preserved and not stripped empty"
    );

    // check_path_in_scope keeps directory-declaration semantics (dir scope does not contain dir entry itself).
    assert!(!check_path_in_scope(&["src/".to_string()], "src/"));

    // outdir/ violation covered by declared scope ["outdir/"] -> resolves true on reconcile.
    let items = vec![ViolationResolutionItem {
        kind: "out_of_scope".to_string(),
        path: Some("outdir/".to_string()),
        at: 100,
        resolved: false,
        batch_id: None,
    }];
    let scope1 = vec!["outdir/".to_string()];
    let res1 = normalize_violation_resolutions(&items, &scope1, &[], &[]);
    assert_eq!(
        res1,
        vec![true],
        "outdir/ violation with scope outdir/ resolves"
    );

    let scope2 = vec!["outdir".to_string()];
    let res2 = normalize_violation_resolutions(&items, &scope2, &[], &[]);
    assert_eq!(
        res2,
        vec![true],
        "outdir/ violation with scope outdir resolves"
    );

    // settled file path outdir vs violation outdir/ also resolves when timestamps qualify.
    let settled = vec![SettledFileRecord {
        path: "outdir".to_string(),
        recorded_at: 200,
        begin_at: 50,
    }];
    let res3 = normalize_violation_resolutions(&items, &[], &settled, &[]);
    assert_eq!(
        res3,
        vec![true],
        "settled files_changed comparison ignores trailing slash"
    );

    // unbatched_write path trailing slash vs settled file equality.
    let u_items = vec![ViolationResolutionItem {
        kind: "unbatched_write".to_string(),
        path: Some("src/b.rs/".to_string()),
        at: 100,
        resolved: false,
        batch_id: None,
    }];
    let u_settled = vec![SettledFileRecord {
        path: "src/b.rs".to_string(),
        recorded_at: 200,
        begin_at: 150,
    }];
    assert_eq!(
        normalize_violation_resolutions(&u_items, &[], &u_settled, &[]),
        vec![true]
    );
}

#[test]
fn r5_normalize_tool_name_handles_deletefile() {
    assert_eq!(normalize_tool_name("DeleteFile"), "delete_file");
    assert_eq!(normalize_tool_name("delete_file"), "delete_file");
    assert_eq!(normalize_tool_name("deletefile.exe"), "delete_file");
    assert_eq!(normalize_tool_name("Bash"), "bash");
}

#[test]
fn r5_bash_scan_find_delete_and_git_clean_targets() {
    let f1 = check_bash_write_scan("find . -delete");
    assert!(
        f1.delete_targets.iter().any(|t| t == "."),
        "find . -delete target . in delete_targets: {:?}",
        f1.delete_targets
    );

    let f2 = check_bash_write_scan("find src -name '*.tmp' -delete");
    assert!(
        f2.delete_targets.iter().any(|t| t == "src"),
        "find src ... -delete target src: {:?}",
        f2.delete_targets
    );

    let g1 = check_bash_write_scan("git clean -fd");
    assert!(
        g1.delete_targets.iter().any(|t| t == "."),
        "git clean -fd default target .: {:?}",
        g1.delete_targets
    );

    let g2 = check_bash_write_scan("git clean -fdx src/build");
    assert!(
        g2.delete_targets.iter().any(|t| t == "src/build"),
        "git clean pathspec src/build: {:?}",
        g2.delete_targets
    );

    // Non-trigger negatives: echo strings and git clean without force flag (-n dry run).
    let e1 = check_bash_write_scan("echo \"find . -delete\" && echo \"git clean -fd\"");
    assert!(
        e1.delete_targets.is_empty(),
        "quoted echo strings never produce delete targets: {:?}",
        e1.delete_targets
    );
    let gn = check_bash_write_scan("git clean -n -d");
    assert!(
        gn.delete_targets.is_empty(),
        "git clean -n without -f does not delete: {:?}",
        gn.delete_targets
    );
}
