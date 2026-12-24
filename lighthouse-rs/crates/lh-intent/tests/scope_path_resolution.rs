use lh_intent::{
    check_bash_write_scan, check_path_in_scope, check_paths_equal, check_write_scope_extend,
    count_concrete_declared_files, normalize_hook_target_path, normalize_msys_drive_path,
    normalize_scope_input_path, normalize_scope_path, path_prefix_within,
};

#[test]
fn msys_drive_mapping_and_scope_normalization() {
    let cases = [
        ("/c/Users/X/a.md", "C:/Users/X/a.md"),
        ("/cygdrive/d/Proj/a.rs", "D:/Proj/a.rs"),
        ("/c", "C:/"),
        ("/c/", "C:/"),
        ("/tmp/x", "/tmp/x"),
        ("/dev/null", "/dev/null"),
        ("//server/share/x", "//server/share/x"),
        ("/cygdrive/cd/x", "/cygdrive/cd/x"),
    ];
    for (raw, want) in cases {
        assert_eq!(
            normalize_msys_drive_path(raw, true).as_ref(),
            want,
            "raw={raw}"
        );
    }
    assert_eq!(
        normalize_msys_drive_path("/c/Users/X", false).as_ref(),
        "/c/Users/X"
    );
    if cfg!(windows) {
        assert_eq!(
            normalize_scope_path("/c/Users/X/AGENTS.md", "D:/Proj").unwrap(),
            "C:/Users/X/AGENTS.md"
        );
        assert_eq!(
            normalize_scope_path("/d/Proj/src/a.rs", "D:/Proj").unwrap(),
            "src/a.rs"
        );
        assert_eq!(
            normalize_scope_input_path("/d/Proj/src/a.rs", "D:/Proj/sub", "D:/Proj").unwrap(),
            "src/a.rs"
        );
    }
}

#[test]
fn normalize_scope_input_path_anchors_relative_at_base_cwd() {
    let ok_cases = [
        ("src/a.rs", "sub/src/a.rs"),
        ("src\\b.rs", "sub/src/b.rs"),
        ("./x//a.rs", "sub/x/a.rs"),
        ("src/", "sub/src/"),
        ("C:\\Other\\x.md", "C:/Other/x.md"),
        ("/etc/x.conf", "D:/etc/x.conf"),
        ("\\root\\x.conf", "D:/root/x.conf"),
    ];
    for (raw, want) in ok_cases {
        assert_eq!(
            normalize_scope_input_path(raw, "D:/Proj/sub", "D:/Proj").unwrap(),
            want,
            "raw={raw}"
        );
    }
    assert_eq!(
        normalize_scope_input_path("src/a.rs", "D:/Proj", "D:/Proj").unwrap(),
        "src/a.rs"
    );
    for bad in [
        "",
        ".",
        "../etc",
        "c:rel",
        "//server/share",
        "\\\\server\\share",
    ] {
        assert!(
            normalize_scope_input_path(bad, "D:/Proj/sub", "D:/Proj").is_err(),
            "expected reject for {bad:?}"
        );
    }
}

#[test]
fn path_compare_dedup_and_extend_rules() {
    assert!(check_paths_equal("src/a.rs", "src/a.rs"));
    assert!(path_prefix_within("src/", "src/a.rs"));
    assert!(check_path_in_scope(&["src/".to_string()], "src/a.rs"));
    assert!(!check_path_in_scope(&["src/".to_string()], "src/"));
    assert!(
        check_write_scope_extend(&["src/foobar.rs".to_string()], &["src/foo".to_string()]).is_ok()
    );
    assert!(
        check_write_scope_extend(&["src/foobar.rs".to_string()], &["src/".to_string()]).is_err()
    );
    if cfg!(windows) {
        assert!(check_paths_equal("C:\\Users\\X\\a.rs", "c:/users/x/A.RS"));
        assert!(path_prefix_within("src\\", "src\\a.rs"));
        assert!(check_path_in_scope(&["src/".to_string()], "src\\a.rs"));
        assert!(!check_path_in_scope(&["src/".to_string()], "src\\"));
        assert_eq!(
            count_concrete_declared_files(&[&["src/A.rs".to_string(), "src/a.rs".to_string()]]),
            1
        );
        assert!(
            check_write_scope_extend(&["Src/Sub/a.rs".to_string()], &["src/".to_string()]).is_err()
        );
    }
}

#[test]
fn cmp_key_accepts_legacy_msys_scope_paths_on_windows() {
    assert_eq!(
        normalize_msys_drive_path("/tmp/x", true).as_ref(),
        "/tmp/x",
        "/tmp must not be misread as a drive"
    );
    if !cfg!(windows) {
        return;
    }
    assert!(check_path_in_scope(
        &["/c/Users/X/".to_string()],
        "C:/Users/X/a.txt"
    ));
    assert!(path_prefix_within("/c/x/", "C:/x/a"));
    assert!(check_paths_equal("/c/Users/X/a.txt", "C:/Users/X/A.txt"));
    assert!(check_path_in_scope(&["/tmp/".to_string()], "/tmp/a"));
    assert!(!check_path_in_scope(
        &["/c/Users/X/".to_string()],
        "D:/Users/X/a.txt"
    ));
}

#[test]
fn normalize_hook_target_path_folds_dotdot_for_hooks_only() {
    assert!(
        normalize_scope_input_path("src/../lib/a.rs", "D:/Proj/sub", "D:/Proj").is_err(),
        "MCP declare path contract must keep rejecting .."
    );
    assert_eq!(
        normalize_hook_target_path("src/../lib/a.rs", "D:/Proj/sub", "D:/Proj").unwrap(),
        "sub/lib/a.rs"
    );
    assert_eq!(
        normalize_hook_target_path("../out.txt", "D:/Proj", "D:/Proj").unwrap(),
        if cfg!(windows) {
            "D:/out.txt"
        } else {
            "/out.txt"
        }
    );
    if cfg!(windows) {
        assert_eq!(
            normalize_hook_target_path("src/a.rs", "D:/Proj/sub", "D:/Proj").unwrap(),
            "sub/src/a.rs"
        );
        assert_eq!(
            normalize_hook_target_path("/d/Proj/sub/../lib/a.rs", "D:/Other", "D:/Proj").unwrap(),
            "lib/a.rs"
        );
        assert_eq!(
            normalize_hook_target_path("src\\..\\lib\\a.rs", "D:/Proj/sub", "D:/Proj").unwrap(),
            "sub/lib/a.rs"
        );
    }
    for bad in [
        "",
        "   ",
        "c:rel",
        "//server/share/x",
        "\\\\server\\share\\x",
    ] {
        assert!(
            normalize_hook_target_path(bad, "D:/Proj/sub", "D:/Proj").is_err(),
            "expected hook target reject for {bad:?}"
        );
    }
    assert!(
        normalize_hook_target_path("../../../escape.txt", "D:/a", "D:/Proj").is_err(),
        ".. escaping filesystem root must be rejected"
    );
}

#[test]
fn bash_cp_mv_install_write_target_scan() {
    let cases = [
        ("cp -t /dst src1 src2", vec!["/dst/src1", "/dst/src2"]),
        (
            "cp src1 src2 --target-directory=/dst/",
            vec!["/dst/src1", "/dst/src2"],
        ),
        ("mv -t/dstdir a", vec!["/dstdir/a"]),
        ("install -m 755 -t /bin a b", vec!["/bin/a", "/bin/b"]),
        ("cp a b dst/", vec!["dst/a", "dst/b"]),
        ("cp a b dst", vec!["dst/a", "dst/b"]),
        ("cp a b c dst", vec!["dst/a", "dst/b", "dst/c"]),
        ("mv x y dst", vec!["dst/x", "dst/y"]),
        ("install a b dst", vec!["dst/a", "dst/b"]),
        ("cp -at out src/a.txt", vec!["out/a.txt"]),
        ("cp -avt out src/a.txt", vec!["out/a.txt"]),
        ("install -Dt out src/a.txt", vec!["out/a.txt"]),
        ("cp -rt out src/a.txt", vec!["out/a.txt"]),
        ("cp -atout src/a.txt", vec!["out/a.txt"]),
        ("cp -t out a b dst", vec!["out/a", "out/b", "out/dst"]),
        ("cp -T src dst", vec!["dst"]),
        ("cp -r src dst_dir", vec!["dst_dir"]),
        ("install -m 755 bin srcbin", vec!["srcbin"]),
        ("cp -S .bak a b dst", vec!["dst/a", "dst/b"]),
        ("cp -S.bak a b dst", vec!["dst/a", "dst/b"]),
        ("cp --suffix .bak -at out src/a.txt", vec!["out/a.txt"]),
        ("cp -t out -- a -weird", vec!["out/a", "out/-weird"]),
    ];
    for (cmd, want) in cases {
        let want_s: Vec<String> = want.into_iter().map(str::to_string).collect();
        assert_eq!(check_bash_write_scan(cmd).paths, want_s, "cmd={cmd}");
    }
    for missing_cmd in [
        "cp -t",
        "cp --target-directory",
        "cp --target-directory= src",
    ] {
        let missing = check_bash_write_scan(missing_cmd);
        assert!(
            missing.paths.is_empty() && missing.has_unparsed_write_like,
            "expected unparsed for {missing_cmd}: {missing:?}"
        );
    }
}
