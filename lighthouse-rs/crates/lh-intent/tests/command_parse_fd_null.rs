use lh_intent::{
    ViolationResolutionItem, check_bash_write_scan, normalize_shell_segments,
    normalize_violation_resolutions,
};

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn vitem(kind: &str, path: Option<&str>, resolved: bool) -> ViolationResolutionItem {
    ViolationResolutionItem {
        kind: kind.to_string(),
        path: path.map(str::to_string),
        at: 1000,
        resolved,
        batch_id: None,
    }
}

#[test]
fn b0_fd_null_redirect_excluded_from_paths() {
    for cmd in [
        "ls -la 2>/dev/null",
        "ls -la >/dev/null",
        "echo hi > /dev/null",
        "echo hi > NUL",
        "echo hi > nul",
        "echo hi > NUL:",
        "cat x 1>/dev/null",
        "cat x 12>/dev/null",
    ] {
        let scan = check_bash_write_scan(cmd);
        assert!(
            scan.paths.is_empty(),
            "{cmd}: null redirect must produce empty paths, got {:?}",
            scan.paths
        );
        assert!(
            !scan.has_unparsed_write_like,
            "{cmd}: null redirect must not set has_unparsed_write_like"
        );
        let flat: Vec<&str> = scan.segments.iter().flatten().map(String::as_str).collect();
        for fd_tok in ["1", "2", "12"] {
            assert!(
                !flat.contains(&fd_tok),
                "{cmd}: leaked standalone fd token {fd_tok} in {:?}",
                scan.segments
            );
        }
    }

    let dot = check_bash_write_scan("echo hi > ./dev/null");
    assert!(
        !dot.paths.is_empty(),
        "./dev/null is an ordinary relative file path and must stay non-empty"
    );
    assert!(
        dot.paths.iter().any(|p| p == "./dev/null"),
        "./dev/null must remain in paths, got {:?}",
        dot.paths
    );
}

#[test]
fn b0_fd_dup_consumed_without_file_or_token_pollution() {
    for cmd in [
        "echo hi 2>&1",
        "echo hi 1>&2",
        "echo hi >&2",
        "echo hi 2>&-",
        "echo hi >&-",
    ] {
        let scan = check_bash_write_scan(cmd);
        assert!(
            scan.paths.is_empty(),
            "{cmd}: fd dup must not write paths: {:?}",
            scan.paths
        );
        assert!(
            !scan.has_unparsed_write_like,
            "{cmd}: fd dup must not set has_unparsed_write_like"
        );
        let segs = normalize_shell_segments(cmd);
        let flat: Vec<&str> = segs.iter().flatten().map(String::as_str).collect();
        for bad in ["&1", "&2", ">&", "&"] {
            assert!(
                !flat.contains(&bad),
                "{cmd}: fd dup leaked fragment token {bad} in {segs:?}"
            );
        }
    }

    assert_eq!(
        normalize_shell_segments("echo hi 2>&1"),
        vec![sv(&["echo", "hi"])]
    );
    assert_eq!(
        check_bash_write_scan("echo hi 2>&1 > out.txt").paths,
        sv(&["out.txt"])
    );
    let o = check_bash_write_scan("echo x >& out.log");
    assert!(
        o.paths.iter().any(|p| p == "out.log"),
        "bash >& out.log must write out.log, got {:?}",
        o.paths
    );
    assert!(
        o.paths.iter().all(|p| !p.starts_with("&")),
        ">& target must not be prefixed with &: {:?}",
        o.paths
    );
}

#[test]
fn b0_fd_prefix_no_leak_into_rm_delete_targets_and_cp_dest() {
    let r = check_bash_write_scan("rm -rf /tmp/lh-scratch-1 2>/dev/null");
    assert_eq!(r.delete_targets, sv(&["/tmp/lh-scratch-1"]));
    assert!(
        r.paths.is_empty(),
        "rm stderr null must not enter paths: {:?}",
        r.paths
    );

    for (cmd, want) in [
        ("cp a.txt real_dst.txt 2>/dev/null", sv(&["real_dst.txt"])),
        ("mv a.txt real_dst.txt 2>/dev/null", sv(&["real_dst.txt"])),
        ("cp a.txt real_dst.txt 2>&1", sv(&["real_dst.txt"])),
        ("install -m 755 s dst 2>/dev/null", sv(&["dst"])),
        ("sed -i 's/a/b/' src/f.rs 2>/dev/null", sv(&["src/f.rs"])),
        (
            "cp a.txt real_dst.txt 2>err.log",
            sv(&["err.log", "real_dst.txt"]),
        ),
    ] {
        let s = check_bash_write_scan(cmd);
        assert_eq!(s.paths, want, "{cmd}: write paths mismatch");
        assert!(
            !s.has_unparsed_write_like,
            "{cmd}: unexpected unparsed flag"
        );
    }
}

#[test]
fn b0_null_device_out_of_scope_self_heals_without_weakening_real_oos() {
    let items = vec![
        vitem("out_of_scope", Some("/dev/null"), false),
        vitem("out_of_scope", Some("nul"), false),
        vitem("out_of_scope", Some("NUL:"), false),
        vitem("out_of_scope", Some("other/real.rs"), false),
        vitem("out_of_scope", Some("./dev/null"), false),
        vitem("unbatched_write", Some("/dev/null"), false),
    ];
    let out = normalize_violation_resolutions(&items, &[], &[], &[]);
    assert_eq!(out, vec![true, true, true, false, false, false]);
}

#[test]
fn b0_bg_and_stderr_pipe_write_targets_attributed() {
    let p1 = check_bash_write_scan("echo a |& tee out_pipe.txt");
    assert!(
        p1.paths.iter().any(|p| p == "out_pipe.txt"),
        "|& tee target missing: {:?}",
        p1.paths
    );
    let p2 = check_bash_write_scan("echo a & tee out_bg.txt");
    assert!(
        p2.paths.iter().any(|p| p == "out_bg.txt"),
        "background & tee target missing: {:?}",
        p2.paths
    );
    let d = check_bash_write_scan("echo a & rm -rf /tmp/lh-del-bg");
    assert!(
        d.delete_targets.iter().any(|t| t == "/tmp/lh-del-bg"),
        "background & rm delete target missing: {:?}",
        d.delete_targets
    );
    assert_eq!(
        normalize_shell_segments("echo a & rm -rf /tmp/lh-del-bg"),
        vec![sv(&["echo", "a"]), sv(&["rm", "-rf", "/tmp/lh-del-bg"])]
    );

    let a1 = check_bash_write_scan("echo a &> both.log");
    assert_eq!(a1.paths, sv(&["both.log"]));
    assert!(a1.segments.iter().flatten().all(|t| t != "&"));
    assert_eq!(
        normalize_shell_segments("echo x&>file"),
        vec![sv(&["echo", "x", ">", "file"])]
    );
    assert_eq!(
        check_bash_write_scan("echo x &>> app.log").paths,
        sv(&["app.log"])
    );
}

#[test]
fn control_existing_redirect_and_quote_contracts_preserved() {
    assert_eq!(
        normalize_shell_segments("echo x>Cargo.lock"),
        vec![sv(&["echo", "x", ">", "Cargo.lock"])]
    );
    assert_eq!(check_bash_write_scan("2> err.log").paths, sv(&["err.log"]));

    let sp = check_bash_write_scan("echo 2 > out.txt");
    assert_eq!(sp.paths, sv(&["out.txt"]));
    assert_eq!(
        normalize_shell_segments("echo 2 > out.txt"),
        vec![sv(&["echo", "2", ">", "out.txt"])]
    );

    assert!(
        check_bash_write_scan("echo \">\" Cargo.lock")
            .paths
            .is_empty()
    );
    let u = check_bash_write_scan("echo x > $f; echo y >");
    assert!(u.has_unparsed_write_like);
    assert!(u.paths.is_empty());

    let items = vec![
        vitem("out_of_scope", None, false),
        vitem("out_of_scope", None, true),
    ];
    let out = normalize_violation_resolutions(&items, &[], &[], &[]);
    assert_eq!(out, vec![false, true]);
}
