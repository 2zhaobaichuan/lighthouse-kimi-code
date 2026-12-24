use lh_intent::{
    DENY_ACTION_NAMES, check_bash_write_scan, check_deny_action, check_is_temp_delete_path,
    check_is_write_tool, check_matches_deny_action, normalize_shell_segments,
};

fn deny6() -> Vec<String> {
    DENY_ACTION_NAMES.iter().map(|s| s.to_string()).collect()
}

fn match_action(tool: &str, cmd: Option<&str>, path: Option<&str>) -> Option<String> {
    check_deny_action(tool, cmd, path, &deny6())
}

#[test]
fn r_bl_01_cd_chain_git_push_bypass() {
    let got = match_action("Bash", Some("cd x && git push"), None);
    assert_eq!(
        got.as_deref(),
        Some("git_push"),
        "cd chain must not bypass git_push"
    );
}

#[test]
fn r_bl_02_git_dash_c_dir_git_push_bypass() {
    let got = match_action("Bash", Some("git -C /tmp/x push"), None);
    assert_eq!(
        got.as_deref(),
        Some("git_push"),
        "git -C <dir> push must match git_push"
    );
}

#[test]
fn r_bl_03_git_dash_c_cfg_git_push_bypass() {
    let got = match_action("Bash", Some("git -c a=b push"), None);
    assert_eq!(
        got.as_deref(),
        Some("git_push"),
        "git -c a=b push must match git_push"
    );
}

#[test]
fn r_bl_04_plain_git_push_control_matches() {
    let got = match_action("Bash", Some("git push"), None);
    assert_eq!(got.as_deref(), Some("git_push"));
}

#[test]
fn r_bl_05_env_prefix_git_push_bypass() {
    let got = match_action("Bash", Some("FOO=1 git push"), None);
    assert_eq!(got.as_deref(), Some("git_push"));
}

#[test]
fn r_bl_06_cd_chain_npm_publish_bypass() {
    let got = match_action("Bash", Some("cd x && npm publish"), None);
    assert_eq!(got.as_deref(), Some("publish"));
}

#[test]
fn r_bl_07_cd_chain_git_reset_hard_bypass() {
    let got = match_action("Bash", Some("cd x && git reset --hard"), None);
    assert_eq!(got.as_deref(), Some("reset_hard"));
}

#[test]
fn r_bl_08_bash_cargo_add_dependency_bypass() {
    let got = match_action("Bash", Some("cargo add serde"), None);
    assert_eq!(
        got.as_deref(),
        Some("dependency_change"),
        "Bash cargo add must hit dependency_change"
    );
}

#[test]
fn r_bl_09_bash_npm_install_dependency_bypass() {
    let got = match_action("Bash", Some("npm install lodash"), None);
    assert_eq!(
        got.as_deref(),
        Some("dependency_change"),
        "Bash npm install <pkg> must hit dependency_change"
    );
}

#[test]
fn r_bl_10_bash_readonly_grep_env_misclassified() {
    let got_grep = match_action("Bash", Some("grep KEY .env"), None);
    let got_cat = match_action("Bash", Some("cat .env"), None);
    assert_eq!(
        got_grep, None,
        "read-only grep KEY .env must not be credential_write"
    );
    assert_eq!(
        got_cat, None,
        "read-only cat .env must not be credential_write"
    );
}

#[test]
fn r_bl_11_write_env_local_not_caught() {
    let got_local = match_action("Write", None, Some("/tmp/proj/.env.local"));
    let got_prod = match_action("Write", None, Some("/tmp/proj/.env.production"));
    assert_eq!(
        got_local.as_deref(),
        Some("credential_write"),
        ".env.local write must hit credential_write"
    );
    assert_eq!(
        got_prod.as_deref(),
        Some("credential_write"),
        ".env.production write must hit credential_write"
    );
}

#[test]
fn r_bl_12_write_env_exact_control_matches() {
    let got = match_action("Write", None, Some("/tmp/proj/.env"));
    assert_eq!(got.as_deref(), Some("credential_write"));
}

#[test]
fn r_bl_13_bash_rm_rf_zero_deny_and_zero_write_scope() {
    let deny_got = match_action("Bash", Some("rm -rf foo"), None);
    // Bash stays outside WRITE_TOOL_NAMES (keeps check_is_write_tool semantics intact);
    // Bash write/delete coverage runs through check_bash_write_scan at the hook layer.
    assert!(!check_is_write_tool("Bash"));
    assert_eq!(
        deny_got.as_deref(),
        Some("delete_non_temp"),
        "Bash rm -rf non-temp delete must hit delete_non_temp"
    );
}

#[test]
fn r_bl_14_bash_redirect_lockfile_not_dependency_change() {
    let got = match_action("Bash", Some("echo x > Cargo.lock"), None);
    assert_eq!(
        got.as_deref(),
        Some("dependency_change"),
        "Bash redirect to Cargo.lock must hit dependency_change"
    );
}

#[test]
fn deny_extended_segment_and_bypass_matrix() {
    assert_eq!(
        match_action("Bash", Some("git -C /tmp reset --hard"), None).as_deref(),
        Some("reset_hard")
    );
    for cmd in [
        "git -C /tmp/x -c core.a=b push",
        "git --no-pager push origin main",
        "env FOO=1 git push",
        "FOO=1 BAR=two git push",
        "env FOO=1 env BAR=2 git push",
        "cd x && git status && git push",
        "echo ok; git -C sub push",
        "true || git push",
        "cat f | git push",
        "'git' push",
        "\"git\" push",
        "git.exe push",
        "/usr/bin/git push",
    ] {
        assert_eq!(
            match_action("Bash", Some(cmd), None).as_deref(),
            Some("git_push"),
            "expected git_push for {cmd}"
        );
    }
    for cmd in [
        "echo \"git push\"",
        "echo 'git push'",
        "echo \"a && git push\"",
        "echo 'a; git push'",
        "git status",
        "git reset --soft HEAD~1",
        "git commit -m push",
        "mygit push",
        "git pushx",
    ] {
        assert_eq!(
            match_action("Bash", Some(cmd), None),
            None,
            "must not false-positive deny on {cmd}"
        );
    }
    assert_eq!(
        match_action("Bash", Some("cd x && git -C sub reset --hard HEAD"), None).as_deref(),
        Some("reset_hard")
    );
    for cmd in [
        "cd a && npm publish",
        "pnpm publish",
        "yarn publish",
        "cargo publish",
    ] {
        assert_eq!(
            match_action("Bash", Some(cmd), None).as_deref(),
            Some("publish"),
            "publish expected for {cmd}"
        );
    }
    for cmd in ["echo \"rm -rf foo\"", "echo \"npm publish\""] {
        assert_eq!(match_action("Bash", Some(cmd), None), None, "{cmd}");
    }
}

#[test]
fn deny_dependency_change_package_manager_matrix() {
    for cmd in [
        "npm install lodash",
        "npm i lodash",
        "npm add lodash",
        "pnpm install lodash",
        "pnpm add x",
        "yarn add x",
        "cargo add serde",
        "npm install --save-dev lodash",
        "echo x >> package.json",
        "echo x > Cargo.toml",
    ] {
        assert_eq!(
            match_action("Bash", Some(cmd), None).as_deref(),
            Some("dependency_change"),
            "expected dependency_change for {cmd}"
        );
    }
    for cmd in [
        "npm install",
        "npm ci",
        "npm install --frozen-lockfile",
        "pnpm install",
        "pnpm ci",
        "yarn install",
        "cargo build",
        "cargo update",
        "cat Cargo.lock",
        "npm install > out.log",
    ] {
        assert_eq!(
            match_action("Bash", Some(cmd), None),
            None,
            "must not judge dependency_change for {cmd}"
        );
    }
    assert_eq!(
        check_deny_action(
            "Write",
            None,
            Some("Cargo.toml"),
            &["dependency_change".to_string()]
        )
        .as_deref(),
        Some("dependency_change")
    );
}

#[test]
fn deny_credential_and_temp_delete_matrix() {
    assert_eq!(
        match_action("Bash", Some("echo x > .env.local"), None).as_deref(),
        Some("credential_write")
    );
    assert_eq!(
        match_action("Bash", Some("tee .env"), None).as_deref(),
        Some("credential_write")
    );
    assert_eq!(
        match_action("Bash", Some("sed -i s/a/b/ .env"), None).as_deref(),
        Some("credential_write")
    );
    assert_eq!(match_action("Bash", Some("cat .env.local"), None), None);
    assert_eq!(match_action("Bash", Some("grep K .env"), None), None);
    assert_eq!(match_action("Write", None, Some("id_rsa.pub")), None);
    assert_eq!(
        match_action("Write", None, Some("keys/id_ed25519")).as_deref(),
        Some("credential_write")
    );
    assert_eq!(
        match_action("Bash", Some("echo tok > server.token"), None).as_deref(),
        Some("credential_write")
    );

    for cmd in [
        "rm -rf /tmp/lh-clean-dir",
        "rm -rf $TMP/clean",
        "rm -rf \"$TEMP\"/clean",
        "rm -rf C:/Users/x/AppData/Local/Temp/a",
        "rm -rf foo.tmp",
        "rmdir tmp/subdir",
    ] {
        assert_eq!(
            match_action("Bash", Some(cmd), None),
            None,
            "temp delete allowed: {cmd}"
        );
    }
    for cmd in [
        "rm -rf src/foo",
        "cd x; rm file.txt",
        "del /f /q foo.txt",
        "Remove-Item -Path src/b.rs -Force",
        "rmdir build",
    ] {
        assert_eq!(
            match_action("Bash", Some(cmd), None).as_deref(),
            Some("delete_non_temp"),
            "non-temp delete blocked: {cmd}"
        );
    }
    assert_eq!(
        match_action("delete_file", None, Some("src/a.rs")).as_deref(),
        Some("delete_non_temp")
    );
    assert_eq!(match_action("delete_file", None, Some("src/a.tmp")), None);
    assert_eq!(match_action("delete_file", None, Some("/tmp/a")), None);

    // Explicit deny_actions list still gates delete_non_temp.
    let only_push = vec!["git_push".to_string()];
    assert_eq!(
        check_deny_action("Bash", Some("rm -rf foo"), None, &only_push),
        None
    );
    assert!(
        DENY_ACTION_NAMES
            .iter()
            .all(|a| lh_intent::normalize_deny_action(a) == Some(*a))
    );
}

#[test]
fn temp_delete_path_rules() {
    for p in [
        "/tmp/a",
        "$TMP/a",
        "${TMP}/a",
        "$TEMP/a",
        "%TEMP%/a",
        "C:\\Users\\x\\AppData\\Local\\Temp\\a",
        "foo/bar.tmp",
        "tmp/a",
    ] {
        assert!(check_is_temp_delete_path(p), "expected temp: {p}");
    }
    for p in ["src/a.rs", "foo", "Cargo.toml"] {
        assert!(!check_is_temp_delete_path(p), "expected non-temp: {p}");
    }
}

#[test]
fn command_parse_segments_quotes_and_env_prefix() {
    assert_eq!(
        normalize_shell_segments("echo x>Cargo.lock"),
        vec![vec![
            "echo".to_string(),
            "x".to_string(),
            ">".to_string(),
            "Cargo.lock".to_string()
        ]]
    );
    assert_eq!(
        normalize_shell_segments("'git' push && echo \"a && b;c>d\""),
        vec![
            vec!["git".to_string(), "push".to_string()],
            vec!["echo".to_string(), "a && b;c>d".to_string()],
        ]
    );
    assert_eq!(
        normalize_shell_segments("FOO=1 BAR=\"x y\" git -c a=b status; env BAZ=2 npm run x"),
        vec![
            vec![
                "git".to_string(),
                "-c".to_string(),
                "a=b".to_string(),
                "status".to_string()
            ],
            vec!["npm".to_string(), "run".to_string(), "x".to_string()],
        ]
    );
    assert_eq!(
        normalize_shell_segments("echo a\\ b; echo \"c\\\"d\""),
        vec![
            vec!["echo".to_string(), "a b".to_string()],
            vec!["echo".to_string(), "c\"d".to_string()],
        ]
    );
    assert!(normalize_shell_segments("  ;  &&  ").is_empty());

    let scan = check_bash_write_scan("echo hi; cat .env; ls -la");
    assert!(scan.paths.is_empty());
    assert!(scan.delete_targets.is_empty());
    assert!(!scan.has_unparsed_write_like);
    assert_eq!(scan.segments.len(), 3);

    let scan2 = check_bash_write_scan("cat a > out.txt && echo x>Cargo.lock");
    assert_eq!(
        scan2.paths,
        vec!["out.txt".to_string(), "Cargo.lock".to_string()]
    );
    assert!(!scan2.has_unparsed_write_like);

    let scan3 = check_bash_write_scan("echo x > $f; echo y >");
    assert!(scan3.has_unparsed_write_like);
    assert!(scan3.paths.is_empty());

    let scan4 = check_bash_write_scan("rm -rf a b a > log.txt; rm /tmp/t");
    assert_eq!(
        scan4.delete_targets,
        vec!["a".to_string(), "b".to_string(), "/tmp/t".to_string()]
    );
    assert_eq!(
        scan4.paths,
        vec!["log.txt".to_string()],
        "only explicit redirect target enters paths; delete targets never mix in"
    );

    // Tee/cp/mv/install/sed targets and stderr redirect targets.
    let scan5 = check_bash_write_scan(
        "cp -r src dst_dir; mv a b; install -m 755 bin srcbin; tee out1 out2",
    );
    assert_eq!(
        scan5.paths,
        vec![
            "dst_dir".to_string(),
            "b".to_string(),
            "srcbin".to_string(),
            "out1".to_string(),
            "out2".to_string()
        ]
    );
    assert_eq!(
        check_bash_write_scan("cp onlyone").paths,
        Vec::<String>::new(),
        "cp with a single non-flag arg has no destination"
    );
    assert_eq!(
        check_bash_write_scan("2> err.log").paths,
        vec!["err.log".to_string()],
        "stderr file redirection target is a write target"
    );
}

#[test]
fn check_matches_deny_action_direct_pure_fn() {
    assert!(check_matches_deny_action(
        "git_push",
        "bash",
        Some("git -c x=y -C dir push"),
        None
    ));
    assert!(!check_matches_deny_action(
        "credential_write",
        "bash",
        Some("cat .env"),
        None
    ));
    assert!(check_matches_deny_action(
        "delete_non_temp",
        "bash",
        Some("rm foo"),
        None
    ));
    assert!(!check_matches_deny_action(
        "unknown_action",
        "bash",
        Some("rm foo"),
        None
    ));
}

mod fix1_regression_tests {
    use super::*;

    #[test]
    fn fix1_p1_4_valued_flags_subcommand_bypass_matrix() {
        let cases = [
            ("git --git-dir /tmp/x push", "git_push"),
            ("git --work-tree /tmp/x push", "git_push"),
            (
                "npm --registry https://registry.example.com publish",
                "publish",
            ),
            ("npm --prefix ./subpkg publish", "publish"),
            ("cargo --manifest-path sub/Cargo.toml publish", "publish"),
            ("pnpm --filter mypkg publish", "publish"),
            ("npm -C subpkg publish", "publish"),
            (
                "cargo --manifest-path sub/Cargo.toml add serde",
                "dependency_change",
            ),
            ("npm --prefix subpkg install lodash", "dependency_change"),
            ("git --git-dir=/tmp/x push", "git_push"),
            ("git --work-tree=/tmp/w push", "git_push"),
            (
                "npm --registry=https://registry.example.com publish",
                "publish",
            ),
            ("npm --prefix=./subpkg publish", "publish"),
            ("cargo --manifest-path=sub/Cargo.toml publish", "publish"),
            ("pnpm --filter=mypkg publish", "publish"),
            ("git -Csub push", "git_push"),
            ("git -C/tmp/x push", "git_push"),
            ("git -C=/tmp push", "git_push"),
            (r#"git -C"/tmp/x" push"#, "git_push"),
            ("git --namespace ns push", "git_push"),
            ("git --exec-path /tmp/e push", "git_push"),
            ("npm > out.log publish", "publish"),
            (
                "yarn --registry https://r.example add lodash",
                "dependency_change",
            ),
        ];
        let mut misses = Vec::new();
        for (cmd, expected) in cases {
            let got = match_action("Bash", Some(cmd), None);
            if got.as_deref() != Some(expected) {
                misses.push(format!("{cmd:?}: expected {expected}, got {got:?}"));
            }
        }
        assert!(
            misses.is_empty(),
            "valued-flag bypasses not caught: {misses:#?}"
        );
    }

    #[test]
    fn fix1_p2_2_write_scan_sed_quoted_redirect_and_rm_dd() {
        let mut issues = Vec::new();
        for cmd in [
            "sed -i -e 's/a/b/' f",
            "sed --in-place 's/a/b/' f",
            "sed -i -f s.sed f",
            "sed --in-place=.bak 's/a/b/' f",
        ] {
            let sc = check_bash_write_scan(cmd);
            if sc.paths != vec!["f".to_string()] {
                issues.push(format!("{cmd}: paths={:?}, expected [\"f\"]", sc.paths));
            }
        }
        let sq = check_bash_write_scan("echo \">\" Cargo.lock");
        if !sq.paths.is_empty() || sq.has_unparsed_write_like {
            issues.push(format!(
                "quoted > produced scan paths={:?} unparsed={}",
                sq.paths, sq.has_unparsed_write_like
            ));
        }
        if match_action("Bash", Some("echo \">\" Cargo.lock"), None).is_some() {
            issues.push("quoted > Cargo.lock falsely hit deny action".to_string());
        }
        let rm_dd = check_bash_write_scan("rm -- -dashfile");
        if rm_dd.delete_targets != vec!["-dashfile".to_string()]
            || match_action("Bash", Some("rm -- -dashfile"), None).as_deref()
                != Some("delete_non_temp")
        {
            issues.push(format!(
                "rm -- -dashfile delete_targets={:?}",
                rm_dd.delete_targets
            ));
        }
        let del_abs = check_bash_write_scan("del /f /abs/path/x");
        if !del_abs.delete_targets.iter().any(|p| p == "/abs/path/x")
            || del_abs.delete_targets.iter().any(|p| p == "/f")
        {
            issues.push(format!(
                "del /f /abs/path/x targets={:?}",
                del_abs.delete_targets
            ));
        }
        let del_tmp = check_bash_write_scan("del /f /tmp/x");
        if del_tmp.delete_targets != vec!["/tmp/x".to_string()]
            || match_action("Bash", Some("del /f /tmp/x"), None).is_some()
        {
            issues.push(format!(
                "del /f /tmp/x targets={:?}",
                del_tmp.delete_targets
            ));
        }
        for cmd in [
            "npm install --registry https://registry.example.com",
            "npm install --prefix ./sub",
        ] {
            if match_action("Bash", Some(cmd), None).is_some() {
                issues.push(format!(
                    "bare install with valued flag falsely denied: {cmd}"
                ));
            }
        }
        for (p, want) in [
            ("$TMPFOO/x", false),
            ("${TMPFOO}/x", false),
            ("$TEMPFOO/x", false),
            ("$TMP/x", true),
            ("${TMP}/a", true),
            ("$TEMP/a", true),
            ("%TEMP%/a", true),
            ("tmp/a", true),
            ("temp/a", true),
        ] {
            if check_is_temp_delete_path(p) != want {
                issues.push(format!("temp path {p}: expected {want}"));
            }
        }
        assert!(
            issues.is_empty(),
            "write scan / delete edge issues: {issues:#?}"
        );
    }

    #[test]
    fn fix1_control_shell_non_vuln_baseline() {
        for (cmd, act) in [
            ("git push origin main", "git_push"),
            ("npm publish", "publish"),
            ("cargo add serde", "dependency_change"),
            ("git reset --hard HEAD~1", "reset_hard"),
        ] {
            assert_eq!(match_action("Bash", Some(cmd), None).as_deref(), Some(act));
        }
        for cmd in [
            "npm ci",
            "npm install",
            "git status",
            "echo \"git push\"",
            "ls .env",
            "cat .env",
        ] {
            assert_eq!(match_action("Bash", Some(cmd), None), None, "{cmd}");
        }
        assert_eq!(match_action("Write", None, Some("id_rsa.pub")), None);
        assert_eq!(
            check_bash_write_scan("sed -i 's/a/b/' src/file.rs").paths,
            vec!["src/file.rs".to_string()]
        );
        assert_eq!(
            normalize_shell_segments("FOO=1 git -c a=b status"),
            vec![vec![
                "git".to_string(),
                "-c".to_string(),
                "a=b".to_string(),
                "status".to_string()
            ]]
        );
    }
}
