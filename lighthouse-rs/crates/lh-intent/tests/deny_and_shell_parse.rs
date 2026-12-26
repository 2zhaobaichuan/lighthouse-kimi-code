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
        "temp/a",
        "/tmp/a.txt",
        "src/tmp/keep.txt",
        "src/temp/keep.log",
        "src/sub/temp/x",
        "${TEMP}/x",
    ] {
        assert!(check_is_temp_delete_path(p), "expected temp: {p}");
    }
    for p in ["src/a.rs", "foo", "Cargo.toml", "src/tmpfile/keep.rs"] {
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
    let lead_redir = check_bash_write_scan("> out.txt rm a");
    assert_eq!(lead_redir.paths, vec!["out.txt".to_string()]);
    assert_eq!(lead_redir.delete_targets, vec!["a".to_string()]);
    assert!(lead_redir.paths.iter().all(|p| p != "a"));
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

fn r10_wrap_eval(inner: &str) -> String {
    format!(
        "eval \"{}\"",
        inner.replace('\\', "\\\\").replace('"', "\\\"")
    )
}

#[test]
fn r10_f_r2_3_reserved_words_pure_scan() {
    use lh_intent::check_bash_changes_directory;
    let deny = deny6();
    let s1 = check_bash_write_scan("for i in 1; do rm src/a.rs; done");
    assert!(
        s1.delete_targets.iter().any(|t| t == "src/a.rs"),
        "{:?}",
        s1.delete_targets
    );
    assert_eq!(
        check_deny_action(
            "Bash",
            Some("for i in 1; do rm src/a.rs; done"),
            None,
            &deny
        )
        .as_deref(),
        Some("delete_non_temp")
    );
    for cmd in [
        "if true; then git push; fi",
        "if git push; then true; fi",
        "while git push; do true; done",
        "if false; then :; elif true; then git push; fi",
    ] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("git_push"),
            "{cmd}"
        );
    }
    let cp_scan = check_bash_write_scan("if true; then cp src/a.txt outside/b.txt; fi");
    assert!(
        cp_scan.paths.iter().any(|p| p == "outside/b.txt"),
        "{:?}",
        cp_scan.paths
    );
    let mv_scan = check_bash_write_scan("if true; then mv src/a.txt outside/c.txt; fi");
    assert!(
        mv_scan.paths.iter().any(|p| p == "outside/c.txt"),
        "{:?}",
        mv_scan.paths
    );

    assert!(check_bash_changes_directory(
        "if true; then cd sub; fi\nrm a"
    ));
    assert!(check_bash_changes_directory(
        "for i in 1; do cd sub; done; rm a"
    ));
    assert!(!check_bash_changes_directory("echo if then else"));
    let echo_scan = check_bash_write_scan("echo if then else");
    assert!(
        echo_scan.paths.is_empty()
            && echo_scan.delete_targets.is_empty()
            && !echo_scan.has_unparsed_write_like
    );
    let for_seg = check_bash_write_scan("for i in 1");
    assert!(for_seg.paths.is_empty() && for_seg.delete_targets.is_empty());
}

#[test]
fn r10_f_r2_4_wrapper_options_pure_scan() {
    assert_eq!(
        normalize_shell_segments("command -p rm src/a.rs"),
        vec![vec!["rm".to_string(), "src/a.rs".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("command -- git push"),
        vec![vec!["git".to_string(), "push".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("command -p -- rm a"),
        vec![vec!["rm".to_string(), "a".to_string()]]
    );
    for q in [
        "command -v git",
        "command -V git",
        "command -pv git",
        "command -pV git",
    ] {
        let segs = normalize_shell_segments(q);
        assert_eq!(segs.len(), 1, "{q} -> {segs:?}");
        assert_eq!(
            segs[0].first().map(String::as_str),
            Some("command"),
            "{q} must stay query: {segs:?}"
        );
    }
    assert_eq!(
        normalize_shell_segments("time -p git push"),
        vec![vec!["git".to_string(), "push".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("time -o t.log git push"),
        vec![vec!["git".to_string(), "push".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("time -p -o t.log rm a"),
        vec![vec!["rm".to_string(), "a".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("time -p true"),
        vec![vec!["true".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("builtin -- rm a"),
        vec![vec!["rm".to_string(), "a".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("env -u FOO --unset=BAR -i FOO=1 -- git push"),
        vec![vec!["git".to_string(), "push".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("env -i git push"),
        vec![vec!["git".to_string(), "push".to_string()]]
    );
    assert!(normalize_shell_segments("env").is_empty());
    assert!(normalize_shell_segments("env -i").is_empty());
}

#[test]
fn r10_f_r2_5_eval_expansion_and_limits_pure_scan() {
    use lh_intent::check_bash_changes_directory;
    let deny = deny6();
    let s = check_bash_write_scan("eval \"rm src/a.rs\"");
    assert!(!s.shell_expansion_truncated);
    assert!(
        s.delete_targets.iter().any(|t| t == "src/a.rs"),
        "{:?}",
        s.delete_targets
    );
    let outer_kept = s
        .segments
        .iter()
        .any(|seg| seg.first().map(String::as_str) == Some("eval"));
    let inner_appended = s
        .segments
        .iter()
        .any(|seg| seg.first().map(String::as_str) == Some("rm"));
    assert!(
        outer_kept && inner_appended,
        "outer eval + inner rm both required: {:?}",
        s.segments
    );
    assert!(
        check_bash_changes_directory("eval \"rm a\""),
        "outer eval keeps cd fail-closed"
    );

    assert_eq!(
        check_deny_action("Bash", Some("eval 'git push'"), None, &deny).as_deref(),
        Some("git_push")
    );
    let cp = check_bash_write_scan("eval 'cp src/a.txt outside/e.txt'");
    assert!(
        cp.paths.iter().any(|p| p == "outside/e.txt"),
        "{:?}",
        cp.paths
    );

    for safe in [
        "echo \"eval rm x\"",
        "eval \"echo hi\"",
        "eval 'echo \"git push\"'",
    ] {
        let es = check_bash_write_scan(safe);
        assert!(
            es.delete_targets.is_empty()
                && es.paths.is_empty()
                && !es.shell_expansion_truncated
                && !es.has_unparsed_write_like,
            "{safe}: {es:?}"
        );
    }

    // Depth 4 inner rm (within <=4) expanded and matched without truncation flag.
    let mut four = String::from("rm src/a.rs");
    for _ in 0..4 {
        four = r10_wrap_eval(&four);
    }
    let s4 = check_bash_write_scan(&four);
    assert!(!s4.shell_expansion_truncated, "depth 4 must not truncate");
    assert!(
        s4.delete_targets.iter().any(|t| t == "src/a.rs"),
        "depth 4 inner rm must expand: {s4:?}"
    );

    // Depth 5 around harmless echo exceeds depth 4 -> truncated flag fail-closed on delete_non_temp and unparsed.
    let mut five_harmless = String::from("echo harmless_depth5");
    for _ in 0..5 {
        five_harmless = r10_wrap_eval(&five_harmless);
    }
    let s5 = check_bash_write_scan(&five_harmless);
    assert!(
        s5.shell_expansion_truncated && s5.has_unparsed_write_like && s5.delete_targets.is_empty(),
        "{s5:?}"
    );
    assert!(
        check_bash_changes_directory(&five_harmless),
        "truncation sets bash_has_cd fail-closed"
    );
    assert_eq!(
        check_deny_action("Bash", Some(&five_harmless), None, &deny).as_deref(),
        Some("delete_non_temp")
    );

    // Length > 32,768 around harmless letters -> truncated flag without fake targets.
    let long_inner = "a".repeat(32_769);
    let long_cmd = format!("eval '{}'", long_inner);
    let sl = check_bash_write_scan(&long_cmd);
    assert!(
        sl.shell_expansion_truncated && sl.has_unparsed_write_like && sl.delete_targets.is_empty()
    );
    assert_eq!(
        check_deny_action("Bash", Some(&long_cmd), None, &deny).as_deref(),
        Some("delete_non_temp")
    );
    // Boundary exactly 32,768 inner chars (echo + padding harmless command) is allowed (not length-truncated).
    let exact_inner = format!("echo {}", "b".repeat(32_768 - 5));
    assert_eq!(exact_inner.chars().count(), 32_768);
    let exact_cmd = format!("eval '{}'", exact_inner);
    let se = check_bash_write_scan(&exact_cmd);
    assert!(
        !se.shell_expansion_truncated,
        "32,768 chars exactly must be within budget"
    );
    assert_eq!(
        check_deny_action("Bash", Some(&exact_cmd), None, &deny),
        None
    );

    // Segment count > 256 from harmless echo commands -> total segments capped at 256 and truncated fail-closed.
    let many = (1..=300)
        .map(|i| format!("echo {i}"))
        .collect::<Vec<_>>()
        .join("; ");
    let many_cmd = format!("eval '{}'", many);
    let sm = check_bash_write_scan(&many_cmd);
    assert!(
        sm.shell_expansion_truncated && sm.segments.len() == 256,
        "len={} truncated={}",
        sm.segments.len(),
        sm.shell_expansion_truncated
    );
    assert_eq!(
        check_deny_action("Bash", Some(&many_cmd), None, &deny).as_deref(),
        Some("delete_non_temp")
    );
}

fn r11_wrap_eval_n(inner: &str, n: usize) -> String {
    let mut s = inner.to_string();
    for _ in 0..n {
        s = r10_wrap_eval(&s);
    }
    s
}

#[test]
fn r11_f_r2_8_ansi_c_and_locale_quote_pure_scan() {
    let deny = deny6();
    for cmd in [
        r#"$'rm' src/a.rs"#,
        r#"$'\x72m' src/a.rs"#,
        r#"$'\162m' src/a.rs"#,
        r#"$'\u0072m' src/a.rs"#,
        r#"$'\U00000072m' src/a.rs"#,
        r#"$"rm" src/a.rs"#,
        "eval $'rm src/a.rs'",
    ] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("delete_non_temp"),
            "{cmd}"
        );
    }
    for cmd in [
        r#"$'git' push"#,
        r#"$"git" push"#,
        r#"$'g\x69t' push"#,
        r#"$'git' $'push'"#,
        r#"$'git' $'pu\x73h'"#,
    ] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("git_push"),
            "{cmd}"
        );
    }

    assert_eq!(
        normalize_shell_segments(r#"$'\x72m' src/a.rs"#),
        vec![vec!["rm".to_string(), "src/a.rs".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments(r#"$'a\'b'"#),
        vec![vec!["a'b".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments(r#"$'\\'"#),
        vec![vec![r"\".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments(r#"$'\q'"#),
        vec![vec![r"\q".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments(r#"$'\x'"#),
        vec![vec![r"\x".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments(r#"$'\8'"#),
        vec![vec![r"\8".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments(r#"$'\e'"#),
        vec![vec!["\x1b".to_string()]]
    );

    // Decoded newline stays inside the token and never becomes a segment separator (bash: command name `echo\nhi`).
    assert_eq!(
        normalize_shell_segments(r#"$'echo\nhi'"#),
        vec![vec!["echo\nhi".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments(r#"echo $'a\nb'"#),
        vec![vec!["echo".to_string(), "a\nb".to_string()]]
    );
    assert_eq!(
        check_deny_action("Bash", Some(r#"$'echo\nhi'"#), None, &deny),
        None
    );
    // Decoded `>` inside quotes is token content (is_op=false), never a redirect operator.
    let gt_scan = check_bash_write_scan(r#"echo $'a>b'"#);
    assert!(gt_scan.paths.is_empty() && !gt_scan.has_unparsed_write_like);
    // ANSI-C redirect target IS a real redirect target (decoded path without `$`).
    let redir_scan = check_bash_write_scan(r#"echo hi > $'outside/r11_ansi_redir.txt'"#);
    assert_eq!(
        redir_scan.paths,
        vec!["outside/r11_ansi_redir.txt".to_string()]
    );

    // Adjacent concatenation without space forms ONE word (bash `$'git'$' push'` is command name "git push").
    assert_eq!(
        normalize_shell_segments(r#"$'git'$' push'"#),
        vec![vec!["git push".to_string()]]
    );
    assert_eq!(
        check_deny_action("Bash", Some(r#"$'git'$' push'"#), None, &deny),
        None
    );
    // Existing quote/escape concatenation equivalence with `$'…'`.
    for cmd in [
        "'r''m' src/a.rs",
        r#""r"m src/a.rs"#,
        r"\rm src/a.rs",
        r#"$'rm' src/a.rs"#,
    ] {
        assert_eq!(
            normalize_shell_segments(cmd),
            vec![vec!["rm".to_string(), "src/a.rs".to_string()]],
            "{cmd}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("delete_non_temp"),
            "{cmd}"
        );
    }

    // Double quotes take precedence: `$'` inside `"…"` is literal text and never swallows closing `"`.
    assert_eq!(
        normalize_shell_segments(r#"echo "$'not ansi'""#),
        vec![vec!["echo".to_string(), "$'not ansi'".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments(r#"echo "$'rm'""#),
        vec![vec!["echo".to_string(), "$'rm'".to_string()]]
    );
    assert_eq!(
        normalize_shell_segments("echo \"$'abc\"\ngit push"),
        vec![
            vec!["echo".to_string(), "$'abc".to_string()],
            vec!["git".to_string(), "push".to_string()]
        ]
    );
    assert_eq!(
        check_deny_action("Bash", Some("echo \"$'abc\"\ngit push"), None, &deny).as_deref(),
        Some("git_push")
    );
    assert_eq!(
        check_deny_action("Bash", Some(r#"echo "$'abc""#), None, &deny),
        None
    );
    assert_eq!(
        normalize_shell_segments(r#"echo $'a"b'"#),
        vec![vec!["echo".to_string(), "a\"b".to_string()]]
    );

    for safe in ["echo $'hello'", "echo $'rm src/a.rs'", r#"echo "$'rm'""#] {
        let s = check_bash_write_scan(safe);
        assert!(
            s.paths.is_empty()
                && s.delete_targets.is_empty()
                && !s.has_unparsed_write_like
                && !s.shell_expansion_truncated,
            "{safe}: {s:?}"
        );
        assert_eq!(check_deny_action("Bash", Some(safe), None, &deny), None);
    }
}

#[test]
fn r11_f_r2_6_eval_dashdash_pure_scan() {
    use lh_intent::check_bash_changes_directory;
    let deny = deny6();
    for cmd in [
        r#"eval -- "rm src/a.rs""#,
        r#"builtin eval -- "rm src/a.rs""#,
        "time eval -- \"rm src/a.rs\"",
    ] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("delete_non_temp"),
            "{cmd}"
        );
    }
    for cmd in [r#"eval -- "git push""#, r#"command -- eval -- "git push""#] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("git_push"),
            "{cmd}"
        );
    }
    assert!(check_bash_changes_directory(r#"eval -- "rm a""#));
    assert!(check_bash_changes_directory(r#"eval -- -- 'echo hi'"#));

    for safe in [
        "eval -- 'echo hi'",
        "eval 'echo -- rm a'",
        "eval -- -- 'echo hi'",
        r#"eval -- -- "rm src/a.rs""#,
        "eval - 'echo hi'",
    ] {
        let s = check_bash_write_scan(safe);
        assert!(
            s.paths.is_empty()
                && s.delete_targets.is_empty()
                && !s.has_unparsed_write_like
                && !s.shell_expansion_truncated,
            "{safe}: {s:?}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(safe), None, &deny),
            None,
            "{safe}"
        );
    }
    let segs = normalize_shell_segments("eval -- -- 'echo hi'");
    assert!(
        segs.iter()
            .any(|s| s == &vec!["--".to_string(), "echo".to_string(), "hi".to_string()])
    );
}

#[test]
fn r11_f_r2_7_env_split_string_pure_scan() {
    use lh_intent::check_bash_changes_directory;
    let deny = deny6();
    for cmd in [
        "env -S 'rm src/a.rs'",
        "env -S'rm src/a.rs'",
        "env --split-string='rm src/a.rs'",
        "env -i -S 'rm src/a.rs'",
        "env -iS 'rm src/a.rs'",
        "env -u FOO -S 'rm src/a.rs'",
        "env -uS -S 'rm src/a.rs'",
        "builtin env -S 'rm src/a.rs'",
    ] {
        let s = check_bash_write_scan(cmd);
        assert_eq!(
            s.delete_targets,
            vec!["src/a.rs".to_string()],
            "script string must not pollute outer delete_targets for {cmd}: {s:?}"
        );
        assert!(s.paths.is_empty(), "{cmd}: {:?}", s.paths);
        assert!(!s.shell_expansion_truncated, "{cmd}");
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("delete_non_temp"),
            "{cmd}"
        );
    }
    // Attached `-S'rm src/a.rs'` lexes into single token `-Srm src/a.rs` in outer retained segment.
    let segs = normalize_shell_segments("env -S'rm src/a.rs'");
    assert_eq!(
        segs[0],
        vec!["env".to_string(), "-Srm src/a.rs".to_string()],
        "outer env -S segment retained: {segs:?}"
    );
    assert!(
        segs.iter()
            .any(|s| s == &vec!["rm".to_string(), "src/a.rs".to_string()])
    );

    for cmd in [
        "env -S 'git push'",
        "env --split-string 'git push'",
        "env --split-string='git push'",
        "env FOO=1 -S 'git push'",
        "command -p env -i -S 'git push'",
        r#"eval "env -S 'git push'""#,
        r#"env -S 'eval "git push"'"#,
        r#"env -S 'env --split-string="git push"'"#,
    ] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("git_push"),
            "{cmd}"
        );
    }

    let both_redir = check_bash_write_scan(
        "env -S 'echo hi > outside/inner_s_r11.txt' > outside/outer_s_r11.txt",
    );
    assert!(
        both_redir
            .paths
            .iter()
            .any(|p| p == "outside/inner_s_r11.txt")
    );
    assert!(
        both_redir
            .paths
            .iter()
            .any(|p| p == "outside/outer_s_r11.txt")
    );
    assert!(both_redir.delete_targets.is_empty());

    assert!(check_bash_changes_directory("env -S 'echo hi'"));
    assert!(check_bash_changes_directory("env -i -S 'echo hi'"));
    assert!(check_bash_changes_directory("env --split-string='echo hi'"));
    assert!(!check_bash_changes_directory("env -i"));
    assert!(!check_bash_changes_directory("env FOO=1"));
    assert!(!check_bash_changes_directory("echo \"env -S rm x\""));

    for safe in [
        "env -S 'echo hi'",
        "env -S 'echo \"rm src/a.rs\"'",
        "env -S 'echo \"git push\"'",
        "env --split-string='echo \"git push\"'",
        "env -S",
        "env --split-string",
        "env -S ''",
        "env --split-string=",
        "env -- -S 'rm a'",
        "echo \"env -S rm x\"",
        "env",
        "env -i",
    ] {
        let s = check_bash_write_scan(safe);
        assert!(
            s.delete_targets.is_empty()
                && s.paths.is_empty()
                && !s.shell_expansion_truncated
                && !s.has_unparsed_write_like,
            "{safe}: {s:?}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(safe), None, &deny),
            None,
            "{safe}"
        );
    }
}

#[test]
fn r11_truncation_all_enabled_deny_actions_pure_scan() {
    use lh_intent::check_bash_changes_directory;
    let five_push = r11_wrap_eval_n("git push", 5);
    let sp = check_bash_write_scan(&five_push);
    assert!(
        sp.shell_expansion_truncated && sp.has_unparsed_write_like && sp.delete_targets.is_empty()
    );
    assert!(check_bash_changes_directory(&five_push));

    assert_eq!(
        check_deny_action("Bash", Some(&five_push), None, &deny6()).as_deref(),
        Some("delete_non_temp"),
        "default deny_actions keeps delete_non_temp kind on truncation"
    );
    assert_eq!(
        check_deny_action("Bash", Some(&five_push), None, &["git_push".to_string()]).as_deref(),
        Some("git_push")
    );
    assert_eq!(
        check_deny_action("Bash", Some(&five_push), None, &[]),
        None,
        "empty deny_actions must not trigger truncation deny"
    );
    assert_eq!(
        check_deny_action("Write", Some(&five_push), Some("src/x.txt"), &deny6()),
        None,
        "truncation deny fail-closed applies to Bash only"
    );

    let five_pub = r11_wrap_eval_n("npm publish", 5);
    assert_eq!(
        check_deny_action("Bash", Some(&five_pub), None, &["publish".to_string()]).as_deref(),
        Some("publish")
    );
    for act in ["reset_hard", "credential_write", "dependency_change"] {
        assert_eq!(
            check_deny_action("Bash", Some(&five_push), None, &[act.to_string()]).as_deref(),
            Some(act),
            "{act} enabled must fail closed on truncation"
        );
    }

    // git push placed after 280 inner echo segments -> beyond 256 cap and never in segments.
    let inner_many_git = format!(
        "{}git push",
        (1..=280).map(|i| format!("echo {i}; ")).collect::<String>()
    );
    let many_git_cmd = format!("eval '{}'", inner_many_git);
    let sm = check_bash_write_scan(&many_git_cmd);
    assert!(sm.shell_expansion_truncated && sm.segments.len() == 256);
    assert!(
        check_deny_action("Bash", Some(&many_git_cmd), None, &["git_push".to_string()]).is_some()
    );
    // When git push is within first segments (no truncation of position), non-truncated control matches too.
    assert_eq!(
        check_deny_action(
            "Bash",
            Some("eval 'git push'"),
            None,
            &["git_push".to_string()]
        )
        .as_deref(),
        Some("git_push")
    );
    assert_eq!(
        check_deny_action(
            "Bash",
            Some("eval 'echo hi'"),
            None,
            &["git_push".to_string()]
        ),
        None
    );
}

#[test]
fn r11_command_query_options_scan_pure_scan() {
    let deny = deny6();
    for q in [
        "command -p -v git push",
        "command -p -V rm src/a.rs",
        "command -v -p git",
        "command -p -vp git push",
        "command -vp git",
        "command -p -v -- git push",
        "command -pv git",
        "command -pV git",
        "command -v -- git push",
    ] {
        let segs = normalize_shell_segments(q);
        assert_eq!(segs.len(), 1, "{q} -> {segs:?}");
        assert_eq!(segs[0].first().map(String::as_str), Some("command"), "{q}");
        assert_eq!(check_deny_action("Bash", Some(q), None, &deny), None, "{q}");
    }
    for (cmd, act) in [
        ("command -p git push", "git_push"),
        ("command -- git push", "git_push"),
        ("command -p -- git push", "git_push"),
        ("command -- rm src/a.rs", "delete_non_temp"),
    ] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some(act),
            "{cmd}"
        );
    }
    // After `--`, `-v` is the command word (not a query flag); `-v` matches no deny -> None.
    assert_eq!(
        normalize_shell_segments("command -- -v"),
        vec![vec!["-v".to_string()]]
    );
    assert_eq!(
        check_deny_action("Bash", Some("command -- -v"), None, &deny),
        None
    );
}

#[test]
fn r11_boundary_non_turing_documented_pure_scan() {
    // Pins README documented non-Turing static-proof boundary items (prevents doc/code drift).
    // Command substitution `$(...)` / backticks are intentionally NOT pinned to a fixed exit code here.
    let deny = deny6();
    for cmd in [
        "bash -c 'git push'",
        "sh -c \"rm src/a.rs\"",
        "cmd /c \"git push\"",
        "powershell -Command \"git push\"",
        "$MY_CMD push",
        "${CMD} push",
        "source ./nonexistent_script_r11.sh",
        ". ./nonexistent_script_r11.sh",
        "sudo git push",
        "xargs rm",
    ] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny),
            None,
            "boundary_non_turing_documented (README): {cmd}"
        );
        assert!(
            check_bash_write_scan(cmd).delete_targets.is_empty(),
            "boundary command must produce no direct delete_targets: {cmd}"
        );
    }
    // Positive contract controls adjacent to boundary: NOT boundary, MUST still match.
    assert_eq!(
        check_deny_action("Bash", Some("find src -delete"), None, &deny).as_deref(),
        Some("delete_non_temp")
    );
    assert_eq!(
        check_deny_action("Bash", Some("git push"), None, &deny).as_deref(),
        Some("git_push")
    );
    assert_eq!(
        check_deny_action("Bash", Some("eval 'git push'"), None, &deny).as_deref(),
        Some("git_push")
    );
    assert_eq!(
        check_deny_action("Bash", Some("env -S 'git push'"), None, &deny).as_deref(),
        Some("git_push")
    );
}

#[test]
fn r12_f_r2_9_env_trailing_canonical_pure_scan() {
    let deny = deny6();
    for cmd in [
        "env -S 'rm' src/a.rs",
        "env -S 'rm -rf' src",
        "env -S 'find' src -delete",
        "env -Srm src/a.rs",
        "env --split-string=rm src/a.rs",
        "env -iS 'rm' src/a.rs",
        "env -u S -S 'rm' src/a.rs",
        r#"eval "env -S 'rm' src/a.rs""#,
        "builtin env -S 'rm' src/a.rs",
        "env -S 'rm' -- src/a.rs",
        "env -C sub -S 'rm' src/a.rs",
        "env --chdir=sub -S 'rm' src/a.rs",
    ] {
        let s = check_bash_write_scan(cmd);
        assert!(
            s.delete_targets.contains(&"src".to_string())
                || s.delete_targets.contains(&"src/a.rs".to_string()),
            "{cmd} delete_targets={:?}",
            s.delete_targets
        );
        assert!(!s.shell_expansion_truncated, "{cmd}: {s:?}");
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("delete_non_temp"),
            "{cmd}"
        );
    }
    for cmd in [
        "env -S 'git' push",
        "env --split-string='git' push",
        "env -iS 'git' push",
        "env -u S -S 'git' push",
        r#"eval "env -S 'git' push""#,
        "env -Sgit push",
        "env -S 'git' -c x push",
        "git -c x push",
        "git -c user.name=x push",
        "env -S 'git' -- push",
        "env -C sub -S 'git' push",
        "env -Csub -S 'git' push",
        "env --chdir sub --split-string 'git' push",
        "env --chdir=sub -S 'git' push",
        "env -C sub git push",
        "env -u -S 'git' push",
        "env -S '' git push",
        "env --split-string= git push",
        "env -S 'env -S \"git\"' push",
    ] {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some("git_push"),
            "{cmd}"
        );
    }
    assert_eq!(
        check_bash_write_scan("env -S 'find' src -delete").delete_targets,
        vec!["src".to_string()]
    );
    assert_eq!(
        check_bash_write_scan("env -S 'git' clean -fd").delete_targets,
        vec![".".to_string()]
    );
}

#[test]
fn r12_env_trailing_gnu_semantics_boundaries_pure_scan() {
    let deny = deny6();
    let inner_git = normalize_shell_segments("env -Sprintf '<%s>\\n' A B");
    assert!(
        inner_git.iter().any(|s| s
            == &vec![
                "printf".to_string(),
                "<%s>\\n".to_string(),
                "A".to_string(),
                "B".to_string(),
            ]),
        "attached -Sprintf script is printf and A/B are printf args: {inner_git:?}"
    );
    let inner_git2 = normalize_shell_segments("env -S 'echo' 'a b' c");
    assert!(
        inner_git2
            .iter()
            .any(|s| s == &vec!["echo".to_string(), "a b".to_string(), "c".to_string()]),
        "trailing quoted token 'a b' must stay one argv element, not split on space: {inner_git2:?}"
    );
    let apos = normalize_shell_segments("env -S 'echo' \"it's; rm x\"");
    assert!(
        apos.iter()
            .any(|s| s == &vec!["echo".to_string(), "it's; rm x".to_string()]),
        "apostrophe + semicolon inside one trailing argv token stays literal echo arg: {apos:?}"
    );
    assert_eq!(
        check_deny_action("Bash", Some("env -S 'echo' \"it's; rm x\""), None, &deny),
        None
    );

    for cmd in [
        "env -S 'echo hi'",
        "env -S",
        "env --split-string",
        "env -S ''",
        "env --split-string=",
        "env -- -S 'rm a'",
        "env -- -S 'git' push",
        "env -uS 'echo hi'",
        "env -u -S 'echo hi'",
        "env -CS 'echo hi'",
        "env -S 'echo' hi",
        "env -S 'echo' -n hi",
        "env -S 'echo' -- foo",
        "env -S 'echo' -i",
        "env -S 'echo' -S 'MULTI'",
        "env -Sprintf '<%s>\\n' A B",
        "env -S 'printf' '<%s>\\n' A B",
        "env --split-string='echo' SPLIT_TAIL",
        "env -S '' echo hi",
        "env -S '' 'git push'",
        "env -S 'echo' FOO=1",
        "env -S 'git' pushx",
        "env -S 'git' -c x status",
    ] {
        let s = check_bash_write_scan(cmd);
        assert!(
            s.delete_targets.is_empty()
                && s.paths.is_empty()
                && !s.shell_expansion_truncated
                && !s.has_unparsed_write_like,
            "{cmd}: {s:?}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny),
            None,
            "{cmd}"
        );
    }

    let env_assign_after = normalize_shell_segments("env -S 'echo' FOO=1");
    assert!(
        env_assign_after
            .iter()
            .any(|s| s == &vec!["echo".to_string(), "FOO=1".to_string()]),
        "FOO=1 after -S script is a command arg, not a leading env assignment: {env_assign_after:?}"
    );
}

#[test]
fn r12_env_trailing_redirects_and_operators_pure_scan() {
    let s1 = check_bash_write_scan("env -S 'rm' a > log");
    assert_eq!(s1.delete_targets, vec!["a".to_string()], "{s1:?}");
    assert!(s1.paths.contains(&"log".to_string()), "{s1:?}");
    assert!(!s1.paths.contains(&"a".to_string()), "{s1:?}");

    let s2 = check_bash_write_scan("env -S 'echo' a > out_env_tail_r12.txt");
    assert_eq!(s2.paths, vec!["out_env_tail_r12.txt".to_string()], "{s2:?}");
    assert!(s2.delete_targets.is_empty());

    let s3 = check_bash_write_scan("env -S 'rm' a 2>&1");
    assert_eq!(s3.delete_targets, vec!["a".to_string()], "{s3:?}");
    assert!(s3.paths.is_empty(), "{s3:?}");

    let s4 = check_bash_write_scan("env -S 'echo' a; rm src/b.rs");
    assert_eq!(s4.delete_targets, vec!["src/b.rs".to_string()], "{s4:?}");
    assert!(
        s4.segments
            .iter()
            .any(|seg| seg == &vec!["echo".to_string(), "a".to_string()]),
        "{s4:?}"
    );
    assert!(
        s4.segments
            .iter()
            .any(|seg| seg == &vec!["rm".to_string(), "src/b.rs".to_string()]),
        "{s4:?}"
    );

    use lh_intent::check_bash_changes_directory;
    assert!(check_bash_changes_directory("env -S 'echo' hi"));
    assert!(!check_bash_changes_directory("env -- -S 'rm a'"));
}

#[test]
fn r12_env_trailing_shared_budgets_truncation_pure_scan() {
    use lh_intent::check_bash_changes_directory;
    let wrap_env_s = |inner: &str, n: usize| {
        let mut s = inner.to_string();
        for _ in 0..n {
            let q = s.replace('\\', "\\\\").replace('"', "\\\"");
            s = format!("env -S \"{q}\" trailing_{n}");
        }
        s
    };
    let deep = wrap_env_s("git push", 5);
    let sd = check_bash_write_scan(&deep);
    assert!(
        sd.shell_expansion_truncated && sd.has_unparsed_write_like,
        "5-level env -S with trailing args must hit shared depth budget: {sd:?}"
    );
    assert!(check_bash_changes_directory(&deep));
    assert_eq!(
        check_deny_action("Bash", Some(&deep), None, &deny6()).as_deref(),
        Some("delete_non_temp")
    );
    assert_eq!(
        check_deny_action("Bash", Some(&deep), None, &["git_push".to_string()]).as_deref(),
        Some("git_push")
    );
    assert_eq!(check_deny_action("Bash", Some(&deep), None, &[]), None);

    let four_ok = wrap_env_s("git push", 4);
    let s4 = check_bash_write_scan(&four_ok);
    assert!(!s4.shell_expansion_truncated, "depth 4 within budget");
    assert_eq!(
        check_deny_action("Bash", Some(&four_ok), None, &deny6()).as_deref(),
        Some("git_push")
    );

    let long_tail = format!("env -S 'echo' {}", "a".repeat(33_000));
    let sl = check_bash_write_scan(&long_tail);
    assert!(sl.shell_expansion_truncated && sl.has_unparsed_write_like);
    assert_eq!(
        check_deny_action("Bash", Some(&long_tail), None, &deny6()).as_deref(),
        Some("delete_non_temp")
    );
    assert_eq!(
        check_deny_action("Bash", Some(&long_tail), None, &["git_push".to_string()]).as_deref(),
        Some("git_push")
    );
    assert_eq!(check_deny_action("Bash", Some(&long_tail), None, &[]), None);
}

#[test]
fn r14_f_r2_9b_env_split_inner_env_options_deny_cases() {
    let deny = deny6();
    let cases: [(&str, &str); 22] = [
        ("env -S '--' rm src/a.rs", "delete_non_temp"),
        ("env -S '--' git push", "git_push"),
        ("env --split-string='--' rm src/a.rs", "delete_non_temp"),
        ("env -S'--' git push", "git_push"),
        ("env -iS '--' rm src/a.rs", "delete_non_temp"),
        ("env -S '-i' /usr/bin/rm src/a.rs", "delete_non_temp"),
        (
            "env -S '--ignore-environment' /usr/bin/rm src/a.rs",
            "delete_non_temp",
        ),
        ("env -S '-u HOME' /usr/bin/rm src/a.rs", "delete_non_temp"),
        ("env -S '-uHOME' /usr/bin/rm src/a.rs", "delete_non_temp"),
        (
            "env -S '--unset=HOME' /usr/bin/rm src/a.rs",
            "delete_non_temp",
        ),
        ("env -S '-C .' /usr/bin/rm src/a.rs", "delete_non_temp"),
        ("env -S '-C.' /usr/bin/rm src/a.rs", "delete_non_temp"),
        ("env -S '--chdir=.' /usr/bin/rm src/a.rs", "delete_non_temp"),
        ("env -S '--' /usr/bin/rm src/a.rs", "delete_non_temp"),
        ("env -S '-i --' /usr/bin/rm src/a.rs", "delete_non_temp"),
        (r#"eval "env -S '--' rm src/a.rs""#, "delete_non_temp"),
        ("env -S '-u HOME' git push", "git_push"),
        ("env -S '--' npm publish", "publish"),
        ("env -S '--' cargo add serde", "dependency_change"),
        (
            "env -S '--' tee C:/Users/tester/AppData/Local/Temp/lh-r14-rev-r2-p4/wtest/.env",
            "credential_write",
        ),
        ("env -S '--' git reset --hard HEAD~1", "reset_hard"),
        ("env -S '-u HOME' cargo add serde", "dependency_change"),
    ];
    for (cmd, expected) in cases {
        let s = check_bash_write_scan(cmd);
        assert!(
            !s.shell_expansion_truncated,
            "22-case non-truncation violated for {cmd}: {s:?}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some(expected),
            "R14 F-R2-9B inner env option bypass must hit {expected}: {cmd} segs={:?}",
            s.segments
        );
    }

    let extra_deny: [(&str, &str); 11] = [
        ("env -S '-u HOME' npm publish", "publish"),
        ("env -S '--' pnpm publish", "publish"),
        ("env -S '-i' yarn publish", "publish"),
        ("env -S '-i' git reset --hard HEAD~1", "reset_hard"),
        ("env -S '--chdir .' cargo add tokio", "dependency_change"),
        ("env -S '--uns HOME' git push", "git_push"),
        ("env -S '--uns=HOME' git push", "git_push"),
        ("env -S '--ch=.' git push", "git_push"),
        (r#"eval "env -S '--' git push""#, "git_push"),
        (r#"env -S 'eval "git push"'"#, "git_push"),
        (r#"env -S 'env -S "--" git push'"#, "git_push"),
    ];
    for (cmd, expected) in extra_deny {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some(expected),
            "extra R14 F-R2-9B case must hit {expected}: {cmd}"
        );
    }

    let segs_push = normalize_shell_segments("env -S '--' git push");
    assert!(
        segs_push
            .iter()
            .any(|s| s == &vec!["git".to_string(), "push".to_string()]),
        "inner normalized segment must be real argv [git, push]: {segs_push:?}"
    );
    assert!(
        segs_push
            .iter()
            .any(|s| s.first().map(String::as_str) == Some("env")),
        "outer env -S segment retained for fail-closed dynamic checks: {segs_push:?}"
    );
    use lh_intent::check_bash_changes_directory;
    assert!(check_bash_changes_directory("env -S '--' echo hi"));
    assert!(check_bash_changes_directory("env -S '-u HOME' echo hi"));
}

#[test]
fn r14_f_r2_9b_env_split_inner_env_options_safe_and_budget_cases() {
    let deny = deny6();
    for cmd in [
        "env -S 'echo hi'",
        "env -S '--' echo hi",
        "env -S '-i' echo hi",
        "env -S '-u HOME' echo hi",
        "env -S '-uHOME' echo hi",
        "env -S '--unset=HOME' echo hi",
        "env -S '-C .' echo hi",
        "env -S '-i --' echo hi",
        "env -S '--uns HOME' echo hi",
        "env -S '--ch .' echo hi",
        "env -S '' echo hi",
        "env -S ''",
        "env -- -S 'rm a'",
        "env -S 'echo' -- foo",
        "env -S 'echo' -S 'MULTI'",
        "env -S '' 'git push'",
        "env -- -S 'git' push",
        "env -S 'echo --' git push",
        "env -S 'FOO=1' echo hi",
    ] {
        let s = check_bash_write_scan(cmd);
        assert!(
            s.delete_targets.is_empty()
                && s.paths.is_empty()
                && !s.shell_expansion_truncated
                && !s.has_unparsed_write_like,
            "safe inner env-option command must not create targets or truncation: {cmd}: {s:?}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny),
            None,
            "safe inner env-option command must exit-0 equivalent (no deny): {cmd}"
        );
    }
    let fold_segs = normalize_shell_segments("env -S 'echo --' git push");
    assert!(
        fold_segs.iter().any(|s| s
            == &vec![
                "echo".to_string(),
                "--".to_string(),
                "git".to_string(),
                "push".to_string()
            ]),
        "command word echo before -- stops env option parsing: {fold_segs:?}"
    );

    let wrap_env_s = |inner: &str, n: usize| {
        let mut s = inner.to_string();
        for i in 0..n {
            let q = s.replace('\\', "\\\\").replace('"', "\\\"");
            s = format!("env -S \"{q}\" trailing_{i}");
        }
        s
    };
    let four_ok = wrap_env_s("-- git push", 4);
    let s4 = check_bash_write_scan(&four_ok);
    assert!(
        !s4.shell_expansion_truncated,
        "depth 4 with inner -- within budget: {s4:?}"
    );
    assert_eq!(
        check_deny_action("Bash", Some(&four_ok), None, &deny).as_deref(),
        Some("git_push")
    );
    let deep = wrap_env_s("-- git push", 5);
    let sd = check_bash_write_scan(&deep);
    assert!(
        sd.shell_expansion_truncated && sd.has_unparsed_write_like,
        "depth 5 with inner -- hits shared depth budget: {sd:?}"
    );
    assert_eq!(
        check_deny_action("Bash", Some(&deep), None, &deny).as_deref(),
        Some("delete_non_temp")
    );
    assert_eq!(
        check_deny_action("Bash", Some(&deep), None, &["git_push".to_string()]).as_deref(),
        Some("git_push")
    );
    assert_eq!(check_deny_action("Bash", Some(&deep), None, &[]), None);

    let many_inner = std::iter::repeat_n("echo hi", 300)
        .collect::<Vec<_>>()
        .join("; ");
    let many_cmd = format!("env -S '{many_inner}'");
    let sm = check_bash_write_scan(&many_cmd);
    assert!(
        sm.shell_expansion_truncated && sm.has_unparsed_write_like,
        ">256 segments hits segment budget"
    );
    assert_eq!(
        check_deny_action("Bash", Some(&many_cmd), None, &deny).as_deref(),
        Some("delete_non_temp")
    );
    assert_eq!(check_deny_action("Bash", Some(&many_cmd), None, &[]), None);
}

#[test]
fn r15_f_r2_9c_p5_fifteen_and_plain_env_clusters_deny() {
    let deny = deny6();
    let p5_fifteen: [(&str, &str); 15] = [
        ("env -S '-vC .' git push", "git_push"),
        ("env -S '-vu HOME' git push", "git_push"),
        ("env -S '-iu HOME' /mingw64/bin/git push", "git_push"),
        ("env -S '-iC .' /usr/bin/rm src/a.rs", "delete_non_temp"),
        ("env -S '-viu HOME' /usr/bin/rm src/a.rs", "delete_non_temp"),
        ("env -S '-ivC .' /usr/bin/rm src/a.rs", "delete_non_temp"),
        ("env -S '-iu' HOME /mingw64/bin/git push", "git_push"),
        ("env -S '' -vC . git push", "git_push"),
        ("env --split-string='-vC .' git push", "git_push"),
        ("env -S'-vC .' git push", "git_push"),
        ("env -S '-vC .' npm publish", "publish"),
        ("env -S '-vC .' cargo add serde", "dependency_change"),
        ("env -S '-vC .' git reset --hard HEAD~1", "reset_hard"),
        (
            "env -S '-vC .' tee C:/Users/tester/AppData/Local/Temp/lh-rev-r2-r14-p5/wtest/.env",
            "credential_write",
        ),
        ("env -S '-vC .' env -S '--' git push", "git_push"),
    ];
    for (cmd, expected) in p5_fifteen {
        let s = check_bash_write_scan(cmd);
        assert!(
            !s.shell_expansion_truncated,
            "F-R2-9C p5 case must not hit budget truncation: {cmd}: {s:?}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some(expected),
            "R15 F-R2-9C p5 original fail command must now hit {expected}: {cmd} segs={:?}",
            s.segments
        );
    }
    let plain_and_dash: [(&str, &str); 14] = [
        ("env -iu HOME git push", "git_push"),
        ("env -vC . rm src/a.rs", "delete_non_temp"),
        ("env -vuHOME git push", "git_push"),
        ("env -iC . npm publish", "publish"),
        ("env -vC . git reset --hard HEAD~1", "reset_hard"),
        ("env -iu HOME cargo add serde", "dependency_change"),
        (
            "env -ivC . tee C:/Users/tester/AppData/Local/Temp/lh-r15-pre-batch-cand/wtest/.env",
            "credential_write",
        ),
        ("env - git push", "git_push"),
        ("env -- - git push", "git_push"),
        ("env - FOO=1 git push", "git_push"),
        ("env --uns HOME -S 'git push'", "git_push"),
        ("env --ch . -S 'rm src/a.rs'", "delete_non_temp"),
        ("env -iuS git push", "git_push"),
        ("env -uS 'git' push", "git_push"),
    ];
    for (cmd, expected) in plain_and_dash {
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some(expected),
            "plain env short-cluster/dash option must hit {expected}: {cmd}"
        );
    }
    let segs_a1 = normalize_shell_segments("env -S '-vC .' git push");
    assert!(
        segs_a1
            .iter()
            .any(|s| s == &vec!["git".to_string(), "push".to_string()]),
        "inner git push segment must be [git, push]: {segs_a1:?}"
    );
    let segs_u = normalize_shell_segments("env -iu HOME git push");
    assert!(
        segs_u
            .iter()
            .any(|s| s == &vec!["git".to_string(), "push".to_string()]),
        "plain env -iu HOME must normalize to [git, push]: {segs_u:?}"
    );
}

#[test]
fn r15_f_r2_9c_gnu_verified_matrix_deny_cases() {
    let deny = deny6();
    let matrix_pos: [(&str, &str); 162] = [
        ("env '-' 'FOO=1' 'git' 'push'", "git_push"),
        ("env '-' 'git' 'push'", "git_push"),
        ("env '--' '-' 'git' 'push'", "git_push"),
        ("env '--c' '.' 'git' 'push'", "git_push"),
        ("env '--ch' '.' '-S-ivC .' 'git' 'push'", "git_push"),
        ("env '--ch' '.' 'git' 'push'", "git_push"),
        ("env '--chdir' '.' 'git' 'push'", "git_push"),
        ("env '--chdir=.' 'git' 'push'", "git_push"),
        (
            "env '--ignore-environment' '-vC' '.' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string' '--ch .' 'git' 'push'", "git_push"),
        ("env '--split-string' '--ch' '.' 'git' 'push'", "git_push"),
        ("env '--split-string' '-iu FOO=1' 'git' 'push'", "git_push"),
        (
            "env '--split-string' '-iu' 'FOO=1' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string' '-ivC .' 'git' 'push'", "git_push"),
        ("env '--split-string' '-ivC' '.' 'git' 'push'", "git_push"),
        ("env '--split-string' '-u -i' 'git' 'push'", "git_push"),
        ("env '--split-string' '-u' '-i' 'git' 'push'", "git_push"),
        ("env '--split-string' '-vu HOME' 'git' 'push'", "git_push"),
        ("env '--split-string' '-vu' 'HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=' '--c' '.' 'git' 'push'", "git_push"),
        ("env '--split-string=' '--ch' '.' 'git' 'push'", "git_push"),
        (
            "env '--split-string=' '--u' 'HOME' 'git' 'push'",
            "git_push",
        ),
        (
            "env '--split-string=' '--uns' 'HOME' 'git' 'push'",
            "git_push",
        ),
        (
            "env '--split-string=' '-i' '-iu' 'HOME' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string=' '-iC' '.' 'git' 'push'", "git_push"),
        ("env '--split-string=' '-iu' '--' 'git' 'push'", "git_push"),
        ("env '--split-string=' '-iu' '-v' 'git' 'push'", "git_push"),
        (
            "env '--split-string=' '-iu' 'FOO=1' 'git' 'push'",
            "git_push",
        ),
        (
            "env '--split-string=' '-iu' 'HOME' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string=' '-ivC' '.' 'git' 'push'", "git_push"),
        (
            "env '--split-string=' '-ivu' 'HOME' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string=' '-u' '-i' 'git' 'push'", "git_push"),
        (
            "env '--split-string=' '-v' '-vC' '.' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string=' '-vC' '.' 'git' 'push'", "git_push"),
        ("env '--split-string=' '-viC' '.' 'git' 'push'", "git_push"),
        (
            "env '--split-string=' '-viu' 'HOME' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string=' '-vu' 'FOO' 'git' 'push'", "git_push"),
        (
            "env '--split-string=' '-vu' 'HOME' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string=--c .' 'git' 'push'", "git_push"),
        ("env '--split-string=--c' '.' 'git' 'push'", "git_push"),
        ("env '--split-string=--u HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=--u' 'HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=--uns HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=--uns' 'HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=-i -iu HOME' 'git' 'push'", "git_push"),
        (
            "env '--split-string=-i' '-iu' 'HOME' 'git' 'push'",
            "git_push",
        ),
        ("env '--split-string=-iC .' 'git' 'push'", "git_push"),
        ("env '--split-string=-iC' '.' 'git' 'push'", "git_push"),
        ("env '--split-string=-iu --' 'git' 'push'", "git_push"),
        ("env '--split-string=-iu -v' 'git' 'push'", "git_push"),
        ("env '--split-string=-iu HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=-iu' '--' 'git' 'push'", "git_push"),
        ("env '--split-string=-iu' '-v' 'git' 'push'", "git_push"),
        ("env '--split-string=-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=-ivu HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=-ivu' 'HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=-vC .' 'git' 'push'", "git_push"),
        ("env '--split-string=-vC' '.' 'git' 'push'", "git_push"),
        ("env '--split-string=-viC .' 'git' 'push'", "git_push"),
        ("env '--split-string=-viC' '.' 'git' 'push'", "git_push"),
        ("env '--split-string=-viu HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=-viu' 'HOME' 'git' 'push'", "git_push"),
        ("env '--split-string=-vu FOO' 'git' 'push'", "git_push"),
        ("env '--split-string=-vu' 'FOO' 'git' 'push'", "git_push"),
        ("env '--u' 'HOME' 'git' 'push'", "git_push"),
        ("env '--u' 'X' '--spl=-vC .' 'git' 'push'", "git_push"),
        (
            "env '--uns' 'HOME' '--split-string=-iu HOME' 'git' 'push'",
            "git_push",
        ),
        ("env '--uns' 'HOME' '-S' '-vC .' 'git' 'push'", "git_push"),
        ("env '--uns' 'HOME' 'git' 'push'", "git_push"),
        ("env '--unset' 'HOME' 'git' 'push'", "git_push"),
        ("env '--unset=HOME' 'git' 'push'", "git_push"),
        ("env '-C' '.' 'git' 'push'", "git_push"),
        ("env '-C.' 'git' 'push'", "git_push"),
        ("env '-S' '' '--c' '.' 'git' 'push'", "git_push"),
        ("env '-S' '' '--ch' '.' 'git' 'push'", "git_push"),
        ("env '-S' '' '--u' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '' '--uns' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '' '-i' '-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '' '-iC' '.' 'git' 'push'", "git_push"),
        ("env '-S' '' '-iu' '--' 'git' 'push'", "git_push"),
        ("env '-S' '' '-iu' '-v' 'git' 'push'", "git_push"),
        ("env '-S' '' '-iu' 'FOO=1' 'git' 'push'", "git_push"),
        ("env '-S' '' '-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '' '-ivC' '.' 'git' 'push'", "git_push"),
        ("env '-S' '' '-ivu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '' '-u' '-i' 'git' 'push'", "git_push"),
        ("env '-S' '' '-v' '-vC' '.' 'git' 'push'", "git_push"),
        ("env '-S' '' '-vC' '.' 'git' 'push'", "git_push"),
        ("env '-S' '' '-viC' '.' 'git' 'push'", "git_push"),
        ("env '-S' '' '-viu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '' '-vu' 'FOO' 'git' 'push'", "git_push"),
        ("env '-S' '' '-vu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '--c .' 'git' 'push'", "git_push"),
        ("env '-S' '--c' '.' 'git' 'push'", "git_push"),
        ("env '-S' '--u HOME' 'git' 'push'", "git_push"),
        ("env '-S' '--u' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '--uns HOME' 'git' 'push'", "git_push"),
        ("env '-S' '--uns' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-i -iu HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-i' '-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-iC .' 'git' 'push'", "git_push"),
        ("env '-S' '-iC' '.' 'git' 'push'", "git_push"),
        ("env '-S' '-iu --' 'git' 'push'", "git_push"),
        ("env '-S' '-iu -v' 'git' 'push'", "git_push"),
        ("env '-S' '-iu HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-iu' '--' 'git' 'push'", "git_push"),
        ("env '-S' '-iu' '-v' 'git' 'push'", "git_push"),
        ("env '-S' '-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-ivu HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-ivu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-vC .' 'git' 'push'", "git_push"),
        ("env '-S' '-vC' '.' 'git' 'push'", "git_push"),
        ("env '-S' '-viC .' 'git' 'push'", "git_push"),
        ("env '-S' '-viC' '.' 'git' 'push'", "git_push"),
        ("env '-S' '-viu HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-viu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S' '-vu FOO' 'git' 'push'", "git_push"),
        ("env '-S' '-vu' 'FOO' 'git' 'push'", "git_push"),
        ("env '-S--ch .' 'git' 'push'", "git_push"),
        ("env '-S--ch' '.' 'git' 'push'", "git_push"),
        ("env '-S--u HOME' 'git' 'push'", "git_push"),
        ("env '-S--u' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S-iC .' 'git' 'push'", "git_push"),
        ("env '-S-iC' '.' 'git' 'push'", "git_push"),
        ("env '-S-iu --' 'git' 'push'", "git_push"),
        ("env '-S-iu FOO=1' 'git' 'push'", "git_push"),
        ("env '-S-iu HOME' 'git' 'push'", "git_push"),
        ("env '-S-iu' '--' 'git' 'push'", "git_push"),
        ("env '-S-iu' 'FOO=1' 'git' 'push'", "git_push"),
        ("env '-S-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S-ivC .' 'git' 'push'", "git_push"),
        ("env '-S-ivC' '.' 'git' 'push'", "git_push"),
        ("env '-S-ivu HOME' 'git' 'push'", "git_push"),
        ("env '-S-ivu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-S-u -i' 'git' 'push'", "git_push"),
        ("env '-S-u' '-i' 'git' 'push'", "git_push"),
        ("env '-S-vu HOME' 'git' 'push'", "git_push"),
        ("env '-S-vu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-i' '--uns' 'HOME' 'git' 'push'", "git_push"),
        ("env '-i' '-S' '-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-i' '-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-i' '-u' 'HOME' 'git' 'push'", "git_push"),
        ("env '-iC' '.' 'git' 'push'", "git_push"),
        ("env '-iu' '--' 'git' 'push'", "git_push"),
        ("env '-iu' '-v' 'git' 'push'", "git_push"),
        ("env '-iu' 'FOO=1' 'git' 'push'", "git_push"),
        ("env '-iu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-ivC' '.' 'git' 'push'", "git_push"),
        ("env '-ivu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-u' '-i' 'git' 'push'", "git_push"),
        ("env '-u' 'HOME' 'git' 'push'", "git_push"),
        ("env '-u' 'OUTX' '-S' '-vC .' 'git' 'push'", "git_push"),
        ("env '-u' 'X' '--s' '-iu HOME' 'git' 'push'", "git_push"),
        ("env '-uHOME' 'git' 'push'", "git_push"),
        ("env '-v' '--split-string' '-vC .' 'git' 'push'", "git_push"),
        ("env '-v' '-C' '.' 'git' 'push'", "git_push"),
        ("env '-v' '-vC' '.' 'git' 'push'", "git_push"),
        ("env '-vC' '.' 'git' 'push'", "git_push"),
        ("env '-viC' '.' 'git' 'push'", "git_push"),
        ("env '-viu' 'HOME' 'git' 'push'", "git_push"),
        ("env '-vu' 'FOO' 'git' 'push'", "git_push"),
        ("env '-vu' 'HOME' 'git' 'push'", "git_push"),
    ];
    assert!(
        matrix_pos.len() >= 120,
        "gnu-verified positive matrix must be >=120, got {}",
        matrix_pos.len()
    );
    for (cmd, expected) in matrix_pos {
        let s = check_bash_write_scan(cmd);
        assert!(
            !s.shell_expansion_truncated,
            "gnu-verified matrix positive must not truncate: {cmd}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny).as_deref(),
            Some(expected),
            "gnu-verified real-exec command position must block: {cmd} segs={:?}",
            s.segments
        );
        assert!(
            s.segments
                .iter()
                .any(|seg| seg.first().map(String::as_str) == Some("git")
                    && seg.iter().any(|a| a == "push")),
            "normalized segment must place git at command position: {cmd} segs={:?}",
            s.segments
        );
    }
}

#[test]
fn r15_f_r2_9c_safe_negative_matrix_and_static_contract() {
    let deny = deny6();
    let safe_cmds: [&str; 81] = [
        "env '-' 'FOO=1' 'echo' 'hi'",
        "env '-' 'echo' 'hi'",
        "env '--' '-' 'echo' 'hi'",
        "env '--c' '.' 'echo' 'hi'",
        "env '--ch' '.' 'echo' 'hi'",
        "env '--chdir' '.' 'echo' 'hi'",
        "env '--chdir=.' 'echo' 'hi'",
        "env '--ignore-environment' '-vC' '.' 'echo' 'hi'",
        "env '--split-string=--uns' 'HOME' 'echo' 'hi'",
        "env '--split-string=-iC' '.' 'echo' 'hi'",
        "env '--split-string=-iu' 'HOME' 'echo' 'hi'",
        "env '--split-string=-ivC' '.' 'echo' 'hi'",
        "env '--split-string=-ivu' 'HOME' 'echo' 'hi'",
        "env '--split-string=-vC' '.' 'echo' 'hi'",
        "env '--split-string=-viC' '.' 'echo' 'hi'",
        "env '--split-string=-viu' 'HOME' 'echo' 'hi'",
        "env '--split-string=-vu' 'FOO' 'echo' 'hi'",
        "env '--split-string=-vu' 'HOME' 'echo' 'hi'",
        "env '--u' 'HOME' 'echo' 'hi'",
        "env '--uns' 'HOME' 'echo' 'hi'",
        "env '--unset' 'HOME' 'echo' 'hi'",
        "env '--unset=HOME' 'echo' 'hi'",
        "env '-C' '.' 'echo' 'hi'",
        "env '-C.' 'echo' 'hi'",
        "env '-S' '--ch' '.' 'echo' 'hi'",
        "env '-S' '--uns' 'HOME' 'echo' 'hi'",
        "env '-S' '-iC' '.' 'echo' 'hi'",
        "env '-S' '-iu' 'HOME' 'echo' 'hi'",
        "env '-S' '-ivC' '.' 'echo' 'hi'",
        "env '-S' '-ivu' 'HOME' 'echo' 'hi'",
        "env '-S' '-vC' '.' 'echo' 'hi'",
        "env '-S' '-viC' '.' 'echo' 'hi'",
        "env '-S' '-viu' 'HOME' 'echo' 'hi'",
        "env '-S' '-vu' 'FOO' 'echo' 'hi'",
        "env '-S' '-vu' 'HOME' 'echo' 'hi'",
        "env '-i' '--uns' 'HOME' 'echo' 'hi'",
        "env '-i' '-iu' 'HOME' 'echo' 'hi'",
        "env '-i' '-u' 'HOME' 'echo' 'hi'",
        "env '-iC' '.' 'echo' 'hi'",
        "env '-iu' '--' 'echo' 'hi'",
        "env '-iu' '-v' 'echo' 'hi'",
        "env '-iu' 'FOO=1' 'echo' 'hi'",
        "env '-iu' 'HOME' 'echo' 'hi'",
        "env '-ivC' '.' 'echo' 'hi'",
        "env '-ivu' 'HOME' 'echo' 'hi'",
        "env '-u' '-i' 'echo' 'hi'",
        "env '-u' 'HOME' 'echo' 'hi'",
        "env '-uHOME' 'echo' 'hi'",
        "env '-v' '-C' '.' 'echo' 'hi'",
        "env '-v' '-vC' '.' 'echo' 'hi'",
        "env '-vC' '.' 'echo' 'hi'",
        "env '-viC' '.' 'echo' 'hi'",
        "env '-viu' 'HOME' 'echo' 'hi'",
        "env '-vu' 'FOO' 'echo' 'hi'",
        "env '-vu' 'HOME' 'echo' 'hi'",
        "env -S '-iu HOME' echo hi",
        "env -iu HOME echo ok",
        "env -vC . printf hi",
        "env -S 'echo' -- foo",
        "env -S ''",
        "env -vC . echo hi",
        "env -vu HOME echo hi",
        "env -iC . echo hi",
        "env -S '-vC .' echo hi",
        "env -S '-iC .' echo hi",
        "env -S '-viu HOME' echo hi",
        "env -S '-ivC .' echo hi",
        "env -iuS",
        "env -iuS 'echo hi'",
        "env -uS 'echo hi'",
        "env - - git push",
        "env - -u HOME git push",
        "env -- - - git push",
        "env --ch=. git status",
        "env --uns HOME git status",
        "env -S '-iu HOME' git status",
        "env -S '-vC .' git status",
        "env -- -S 'rm a'",
        "env - -S 'rm a'",
        "env --split-string=-iu HOME echo hi",
        "env --split-string=-vC. git status",
    ];
    assert!(
        safe_cmds.len() >= 30,
        "safe negatives must be >=30, got {}",
        safe_cmds.len()
    );
    for cmd in safe_cmds {
        let s = check_bash_write_scan(cmd);
        assert!(
            s.delete_targets.is_empty()
                && s.paths.is_empty()
                && !s.shell_expansion_truncated
                && !s.has_unparsed_write_like,
            "safe negative must not create targets/unparsed/truncation: {cmd}: {s:?}"
        );
        assert_eq!(
            check_deny_action("Bash", Some(cmd), None, &deny),
            None,
            "safe negative must not hit deny: {cmd}"
        );
    }
    let gnu_safe_echo: [&str; 55] = [
        "env '-' 'FOO=1' 'echo' 'hi'",
        "env '-' 'echo' 'hi'",
        "env '--' '-' 'echo' 'hi'",
        "env '--c' '.' 'echo' 'hi'",
        "env '--ch' '.' 'echo' 'hi'",
        "env '--chdir' '.' 'echo' 'hi'",
        "env '--chdir=.' 'echo' 'hi'",
        "env '--ignore-environment' '-vC' '.' 'echo' 'hi'",
        "env '--split-string=--uns' 'HOME' 'echo' 'hi'",
        "env '--split-string=-iC' '.' 'echo' 'hi'",
        "env '--split-string=-iu' 'HOME' 'echo' 'hi'",
        "env '--split-string=-ivC' '.' 'echo' 'hi'",
        "env '--split-string=-ivu' 'HOME' 'echo' 'hi'",
        "env '--split-string=-vC' '.' 'echo' 'hi'",
        "env '--split-string=-viC' '.' 'echo' 'hi'",
        "env '--split-string=-viu' 'HOME' 'echo' 'hi'",
        "env '--split-string=-vu' 'FOO' 'echo' 'hi'",
        "env '--split-string=-vu' 'HOME' 'echo' 'hi'",
        "env '--u' 'HOME' 'echo' 'hi'",
        "env '--uns' 'HOME' 'echo' 'hi'",
        "env '--unset' 'HOME' 'echo' 'hi'",
        "env '--unset=HOME' 'echo' 'hi'",
        "env '-C' '.' 'echo' 'hi'",
        "env '-C.' 'echo' 'hi'",
        "env '-S' '--ch' '.' 'echo' 'hi'",
        "env '-S' '--uns' 'HOME' 'echo' 'hi'",
        "env '-S' '-iC' '.' 'echo' 'hi'",
        "env '-S' '-iu' 'HOME' 'echo' 'hi'",
        "env '-S' '-ivC' '.' 'echo' 'hi'",
        "env '-S' '-ivu' 'HOME' 'echo' 'hi'",
        "env '-S' '-vC' '.' 'echo' 'hi'",
        "env '-S' '-viC' '.' 'echo' 'hi'",
        "env '-S' '-viu' 'HOME' 'echo' 'hi'",
        "env '-S' '-vu' 'FOO' 'echo' 'hi'",
        "env '-S' '-vu' 'HOME' 'echo' 'hi'",
        "env '-i' '--uns' 'HOME' 'echo' 'hi'",
        "env '-i' '-iu' 'HOME' 'echo' 'hi'",
        "env '-i' '-u' 'HOME' 'echo' 'hi'",
        "env '-iC' '.' 'echo' 'hi'",
        "env '-iu' '--' 'echo' 'hi'",
        "env '-iu' '-v' 'echo' 'hi'",
        "env '-iu' 'FOO=1' 'echo' 'hi'",
        "env '-iu' 'HOME' 'echo' 'hi'",
        "env '-ivC' '.' 'echo' 'hi'",
        "env '-ivu' 'HOME' 'echo' 'hi'",
        "env '-u' '-i' 'echo' 'hi'",
        "env '-u' 'HOME' 'echo' 'hi'",
        "env '-uHOME' 'echo' 'hi'",
        "env '-v' '-C' '.' 'echo' 'hi'",
        "env '-v' '-vC' '.' 'echo' 'hi'",
        "env '-vC' '.' 'echo' 'hi'",
        "env '-viC' '.' 'echo' 'hi'",
        "env '-viu' 'HOME' 'echo' 'hi'",
        "env '-vu' 'FOO' 'echo' 'hi'",
        "env '-vu' 'HOME' 'echo' 'hi'",
    ];
    for cmd in gnu_safe_echo {
        let segs = normalize_shell_segments(cmd);
        assert!(
            segs.iter()
                .any(|seg| seg == &vec!["echo".to_string(), "hi".to_string()]),
            "gnu-proven echo-position safe command must normalize to [echo, hi] segment: {cmd} segs={segs:?}"
        );
    }
}

#[test]
fn r16_f_r2_11_check_bash_changes_directory_chdir_positives() {
    use lh_intent::check_bash_changes_directory;
    let positives: [&str; 48] = [
        "env -C src rm keep.txt",
        "env -C src rm ./keep.txt",
        "env --chdir=src rm keep.txt",
        "env --chdir src rm keep.txt",
        "env --ch src rm keep.txt",
        "env --ch=src rm keep.txt",
        "env --c src rm keep.txt",
        "env -Csrc rm keep.txt",
        "env -iC src rm keep.txt",
        "env -vC src rm keep.txt",
        "env -ivC src rm keep.txt",
        "env -vC . rm src/keep.txt",
        "env -u HOME -C src rm keep.txt",
        "env -C src -u HOME rm keep.txt",
        "env -C a -C b rm f",
        "env -i env -C src rm keep.txt",
        "command env -C src rm keep.txt",
        "time env -C src rm keep.txt",
        "FOO=1 env -C src rm keep.txt",
        "env -C src FOO=1 rm keep.txt",
        "env --chdir=. echo hi",
        "env -C",
        "git -C src clean -fd keep.txt",
        "git -Csrc clean -fd keep.txt",
        "git -c k=v -C src clean -fd x",
        "git --git-dir=g -C src clean -fd x",
        "git -C src status",
        "git -C src push",
        "env -C src git clean -fd keep.txt",
        "env -iC src git clean -fd keep.txt",
        "env -C . rm keep.txt",
        "env -C. rm keep.txt",
        "env --chdir=. rm keep.txt",
        "env -C a --chdir=b rm f",
        "env --chdir src --ch . rm f",
        "env --c=src rm keep.txt",
        "builtin env -C src rm keep.txt",
        "env -u HOME env -C src rm keep.txt",
        "env -C src git -C . clean -fd keep.txt",
        "git -C src -C dst clean -fd keep.txt",
        "git -C . status",
        "git -C status",
        "env --chdir",
        "env --ch",
        "env -iC",
        "git -c a=-C -C src status",
        "cd .",
        "env -S 'rm' keep.txt",
    ];
    assert!(positives.len() >= 40);
    for cmd in positives {
        assert!(
            check_bash_changes_directory(cmd),
            "wrapper/env/git chdir or existing cd/dynamic rule must return true: {cmd}"
        );
    }
    assert!(check_bash_changes_directory("env -C . rm keep.txt"));
    assert!(check_bash_changes_directory("cd ."));
}

#[test]
fn r16_f_r2_11_check_bash_changes_directory_non_chdir_negatives_and_invariants() {
    use lh_intent::{check_bash_changes_directory, check_bash_write_scan, check_deny_action};
    let negatives: [&str; 32] = [
        "env -iu HOME rm src/keep.txt",
        "env -uC rm keep.txt",
        "env -iuC rm keep.txt",
        "env -uv rm x",
        "env -i",
        "env FOO=1",
        "env -- -C src rm keep.txt",
        "echo \"env -C src rm keep.txt\"",
        "echo \"git -C src clean -fd x\"",
        "git status",
        "git -c foo=bar status",
        "git -c foo=bar clean -fd src/a",
        "git clean -fd keep.txt",
        "git commit -C HEAD",
        "git commit -c x=y",
        "env -vuC rm keep.txt",
        "env --unset=C rm keep.txt",
        "env --un=C rm keep.txt",
        "env --u C rm keep.txt",
        "git -- -C src status",
        "git --git-dir=-C status",
        "git -c foo=-C clean -fd x",
        "git --git-dir -C status",
        "env -i -u C",
        "env -- --chdir=src rm keep.txt",
        "env -u C rm keep.txt",
        "git status -C src",
        "git diff -C",
        "env",
        "echo \"cd sub\"",
        "rm keep.txt",
        "env -i rm keep.txt",
    ];
    assert!(negatives.len() >= 30);
    for cmd in negatives {
        assert!(
            !check_bash_changes_directory(cmd),
            "non-chdir command must stay false so legal rm/-u/-uC exemption unaffected: {cmd}"
        );
    }
    let deny = deny6();
    for (cmd, expected) in [
        ("env -C src rm keep.txt", "delete_non_temp"),
        ("env -C src git push", "git_push"),
        ("git -C src push", "git_push"),
        ("git -C src clean -fd keep.txt", "delete_non_temp"),
        ("env -C src echo hi", "__NONE__"),
    ] {
        let got = check_deny_action("Bash", Some(cmd), None, &deny);
        if expected == "__NONE__" {
            assert_eq!(
                got, None,
                "non-delete chdir command must not hit deny_actions: {cmd}"
            );
        } else {
            assert_eq!(
                got.as_deref(),
                Some(expected),
                "deny_actions match unchanged by chdir flag: {cmd}"
            );
        }
    }
    assert_eq!(
        normalize_shell_segments("env -C src rm keep.txt"),
        vec![vec!["rm".to_string(), "keep.txt".to_string()]],
        "normalized argv unchanged: still strips env -C src to inner command"
    );
    assert_eq!(
        check_bash_write_scan("env -C src rm keep.txt").delete_targets,
        vec!["keep.txt".to_string()],
        "delete_targets unchanged by wrapper_dir pipeline"
    );
}
