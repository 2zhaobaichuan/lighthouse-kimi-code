use lh_intent::command_parse::{check_bash_write_scan, normalize_shell_segments};

#[test]
fn r20_python_comparison_inside_heredoc_not_redirect_target() {
    let cmd = "python - <<'PY'\nif len(s) > 600:\n    print(1)\nPY";
    let sc = check_bash_write_scan(cmd);
    assert!(
        sc.paths.is_empty(),
        "python comparison `> 600:` inside heredoc is stdin text, not shell redirect: {:?}",
        sc.paths
    );
    assert!(
        !sc.has_unparsed_write_like,
        "must not mark unparsed write-like for python heredoc body"
    );
}

#[test]
fn r20_outer_redirect_still_caught_and_heredoc_body_not_shell_segments() {
    let cmd = "python - <<'PY' > out_result.txt\nif a > b:\n    print(1)\nPY";
    let sc = check_bash_write_scan(cmd);
    assert!(
        sc.paths.iter().any(|p| p.contains("out_result.txt")),
        "redirect on the python command line itself must still be captured: {:?}",
        sc.paths
    );
    assert!(
        sc.paths.iter().all(|p| !p.contains(':')),
        "python `> b:` must not become a target: {:?}",
        sc.paths
    );

    let segs = normalize_shell_segments("cat <<'EOF'\ngit push origin main\nEOF");
    assert!(
        !segs
            .iter()
            .any(|s| s.first().map(String::as_str) == Some("git")),
        "heredoc body text `git push ...` must not be parsed as a shell command segment: {segs:?}"
    );
}

fn push_deny(cmd: &str) -> Option<String> {
    lh_intent::check_deny_action("Bash", Some(cmd), None, &["git_push".to_string()])
}

#[test]
fn r20_composite_and_ansi_c_delimiters_cannot_hide_trailing_git_push() {
    for cmd in [
        "cat <<E'OF'\nplain stdin\nEOF\ngit push origin main",
        "cat <<$'EOF'\nplain stdin\nEOF\ngit push origin main",
        "cat <<$'\\x45OF'\ngit push body\nEOF\ngit push origin main",
        "cat <<\"E\"'OF'\ngit push body\nEOF\ngit push origin main",
        "cat <<EOF # trailing comment\ngit push body\nEOF\ngit push origin main",
    ] {
        assert_eq!(
            push_deny(cmd).as_deref(),
            Some("git_push"),
            "trailing push hidden by {cmd:?}"
        );
        let segs = normalize_shell_segments(cmd);
        let git_segs = segs
            .iter()
            .filter(|s| s.first().map(String::as_str) == Some("git"))
            .count();
        assert_eq!(
            git_segs, 1,
            "body push must stay stdin while trailing push is command: {cmd:?} -> {segs:?}"
        );
    }
}

#[test]
fn r20_empty_delimiter_and_ambiguous_delimiter_fail_in_right_direction() {
    let empty = "cat <<''\ngit push origin main\n\nprintf ok";
    assert_eq!(push_deny(empty), None, "empty delimiter ends at blank line");
    let segs = normalize_shell_segments(empty);
    assert!(
        segs.iter()
            .any(|s| s.first().map(String::as_str) == Some("printf")),
        "command after blank delimiter line must still be scanned: {segs:?}"
    );

    for cmd in [
        "cat <<'EOF\nbody\nEOF\ngit push origin main",
        "cat <<$'EOF\\n'\nbody\nEOF\ngit push origin main",
        "cat <<\ngit push origin main",
    ] {
        assert_eq!(
            push_deny(cmd).as_deref(),
            Some("git_push"),
            "unparseable delimiter must fail closed without swallowing commands: {cmd:?}"
        );
    }
}

#[test]
fn r20_double_quote_backslash_matches_bash_delimiter() {
    for cmd in [
        "cat <<\"E\\OF\"\ngit push body\nE\\OF\ngit push origin main",
        "cat <<$\"E\\OF\"\ngit push body\nE\\OF\ngit push origin main",
        "cat <<\"E\\$OF\"\ngit push body\nE$OF\ngit push origin main",
    ] {
        assert_eq!(
            push_deny(cmd).as_deref(),
            Some("git_push"),
            "delimiter backslash misdecoded: {cmd:?}"
        );
        let segs = normalize_shell_segments(cmd);
        let git_segs = segs
            .iter()
            .filter(|s| s.first().map(String::as_str) == Some("git"))
            .count();
        assert_eq!(
            git_segs, 1,
            "body push must stay stdin and tail push must remain command: {cmd:?} -> {segs:?}"
        );
    }
    let main_segs = normalize_shell_segments("printf \"a\\qb\" \"c\\\\d\"");
    assert!(
        main_segs
            .iter()
            .any(|s| s.contains(&"a\\qb".to_string()) && s.contains(&"c\\d".to_string())),
        "main double-quote backslash shares Bash rule: {main_segs:?}"
    );
}

#[test]
fn r20_expansion_shaped_delimiters_stay_literal_and_end_at_exact_body_line() {
    for (open, close) in [
        ("cat <<$(printf EOF)", "$(printf EOF)"),
        ("cat <<${X:-EOF}", "${X:-EOF}"),
        ("cat <<$((1+2))", "$((1+2))"),
        ("cat <<`printf EOF`", "`printf EOF`"),
        ("cat <<pre$(printf X)suf", "pre$(printf X)suf"),
    ] {
        let benign_body = format!("{open}\ngit push origin main\n{close}\necho AFTER_OK\n");
        assert_eq!(
            push_deny(&benign_body),
            None,
            "literal delimiter body is stdin in real bash: {benign_body:?} -> {:?}",
            normalize_shell_segments(&benign_body)
        );
        let benign_segs = normalize_shell_segments(&benign_body);
        assert!(
            !benign_segs
                .iter()
                .any(|s| s.first().map(String::as_str) == Some("git")),
            "body push must stay stdin: {benign_segs:?}"
        );
        assert!(
            benign_segs
                .iter()
                .any(|s| s.first().map(String::as_str) == Some("echo")),
            "command after literal delimiter close line must be scanned: {benign_segs:?}"
        );

        let tail_push = format!("{open}\nplain body\n{close}\ngit push origin main\n");
        assert_eq!(
            push_deny(&tail_push).as_deref(),
            Some("git_push"),
            "trailing push after literal delimiter close must be caught: {tail_push:?}"
        );
        let segs = normalize_shell_segments(&tail_push);
        assert_eq!(
            segs.iter()
                .filter(|s| s.first().map(String::as_str) == Some("git"))
                .count(),
            1,
            "expected exactly one command git segment: {segs:?}"
        );
        let expected_tok = format!("<<{close}");
        assert!(
            segs.iter().any(|s| s.contains(&expected_tok)),
            "delimiter token must preserve full literal group word {expected_tok}: {segs:?}"
        );
    }
}

#[test]
fn r20_unclosed_expansion_groups_fail_closed_without_swallowing_tail() {
    for cmd in [
        "cat <<$(printf EOF\necho line2\ngit push origin main",
        "cat <<${X\necho line2\ngit push origin main",
        "cat <<`printf EOF\necho line2\ngit push origin main",
        "cat <<\"$(printf EOF)\nbody\ngit push origin main",
    ] {
        assert_eq!(
            push_deny(cmd).as_deref(),
            Some("git_push"),
            "unclosed expansion delimiter must fail closed: {cmd:?} -> {:?}",
            normalize_shell_segments(cmd)
        );
    }
}

#[test]
fn r20_noncanonical_cmdsub_delimiters_fail_closed_and_never_swallow_tail() {
    for cmd in [
        "cat <<$( (printf x) ; printf EOF )\nbody\n$( ( printf x ); printf EOF)\ngit push origin main",
        "cat <<$(  printf  EOF  )\nbody\n$(printf EOF)\ngit push origin main",
        "cat <<$(( $(echo  1) ))\nx\n$(( $(echo 1) ))\ngit push origin main",
        "cat <<${X:-$(echo  1)}\nx\n${X:-$(echo 1)}\ngit push origin main",
        "cat <<\"$(echo  a)\"\nbody\n$(echo a)\ngit push origin main",
    ] {
        assert_eq!(
            push_deny(cmd).as_deref(),
            Some("git_push"),
            "bash-normalized delimiter close line is real terminator; tail push must be caught: {cmd:?} -> {:?}",
            normalize_shell_segments(cmd)
        );
    }
}

#[test]
fn r20_failed_delim_same_line_suffix_push_stays_visible() {
    for cmd in [
        "cat <<$(echo a;echo b); git push origin main\nbody\n$(echo a; echo b)",
        "cat <<$(  printf  EOF  ); git push origin main\nbody\n$(printf EOF)",
        "cat <<\"$(echo  a)\"; git push origin main\nbody\n$(echo a)",
        "cat <<${X:-$(echo  1)}; git push origin main\nx\n${X:-$(echo 1)}",
    ] {
        assert_eq!(
            push_deny(cmd).as_deref(),
            Some("git_push"),
            "same-line suffix push after failed delimiter must be scanned: {cmd:?} -> {:?}",
            normalize_shell_segments(cmd)
        );
        let segs = normalize_shell_segments(cmd);
        assert_eq!(
            segs.iter()
                .filter(|s| s.first().map(String::as_str) == Some("git"))
                .count(),
            1,
            "expected exactly one git command segment: {segs:?}"
        );
    }
}
