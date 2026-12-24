//! Pure shell command segmentation, argv tokenization and Bash write/delete target scanning.
//! Zero IO; handles common shell syntax (quotes, escapes, `&&`/`||`/`;`/`|`, `>`/`>>`, leading
//! env assignments) and does not claim full static proof of arbitrary shell programs.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BashWriteScan {
    pub paths: Vec<String>,
    pub delete_targets: Vec<String>,
    pub has_unparsed_write_like: bool,
    pub segments: Vec<Vec<String>>,
}

/// Internal shell token: `is_op` is true only for an unquoted, unescaped standalone `>` or `>>`
/// redirection operator emitted by the tokenizer. Quoted or escaped `">"` text has `is_op=false`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellToken {
    pub(crate) text: String,
    pub(crate) is_op: bool,
}

pub(crate) const GIT_GLOBAL_VALUE_FLAGS: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
    "--config-env",
];

pub(crate) const NPM_LIKE_VALUE_FLAGS: &[&str] = &[
    "-C",
    "--dir",
    "--prefix",
    "--registry",
    "--filter",
    "-F",
    "--workspace",
    "--userconfig",
    "--cache",
];

pub(crate) const CARGO_VALUE_FLAGS: &[&str] = &[
    "--manifest-path",
    "--target-dir",
    "--target",
    "--config",
    "--package",
    "-p",
];

/// Per-tool-family value-taking options used by the single positional iterator.
pub(crate) fn tool_value_flags(cmd: &str) -> &'static [&'static str] {
    match cmd {
        "git" => GIT_GLOBAL_VALUE_FLAGS,
        "npm" | "pnpm" | "yarn" => NPM_LIKE_VALUE_FLAGS,
        "cargo" => CARGO_VALUE_FLAGS,
        _ => &[],
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuoteMode {
    None,
    Single,
    Double,
}

fn cmd_basename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let lower = base.to_ascii_lowercase();
    match lower.strip_suffix(".exe") {
        Some(stripped) => stripped.to_string(),
        None => lower,
    }
}

fn is_env_assign(token: &str) -> bool {
    let Some((key, _)) = token.split_once('=') else {
        return false;
    };
    let mut chars = key.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        _ => false,
    }
}

fn flush_token(cur: &mut String, started: &mut bool, seg: &mut Vec<ShellToken>) {
    if *started {
        seg.push(ShellToken {
            text: std::mem::take(cur),
            is_op: false,
        });
        *started = false;
    }
}

fn strip_env_prefix(argv: Vec<ShellToken>) -> Vec<ShellToken> {
    let mut idx = 0usize;
    loop {
        while idx < argv.len() && is_env_assign(&argv[idx].text) {
            idx += 1;
        }
        let env_with_assign = idx + 1 < argv.len()
            && cmd_basename(&argv[idx].text) == "env"
            && is_env_assign(&argv[idx + 1].text);
        if env_with_assign {
            idx += 1;
        } else {
            break;
        }
    }
    argv[idx..].to_vec()
}

fn flush_segment(
    cur: &mut String,
    started: &mut bool,
    seg: &mut Vec<ShellToken>,
    out: &mut Vec<Vec<ShellToken>>,
) {
    flush_token(cur, started, seg);
    let cleaned = strip_env_prefix(std::mem::take(seg));
    if !cleaned.is_empty() {
        out.push(cleaned);
    }
}

/// Null sink device paths never name a filesystem write target.
/// Only exact `/dev/null` (POSIX) and case-insensitive `nul` / `nul:` (Windows) match;
/// relative files such as `./dev/null` or `dev/null` are ordinary paths.
pub(crate) fn is_null_device_path(raw: &str) -> bool {
    raw == "/dev/null" || raw.eq_ignore_ascii_case("nul") || raw.eq_ignore_ascii_case("nul:")
}

/// Shared redirect handler used by both `>` and `&>` (after `&` and the first `>` are consumed).
/// Absorbs an adjacent all-ASCII-digit fd prefix in `cur` instead of emitting it as a token, then
/// handles `>&` fd duplication/close (`2>&1`, `1>&2`, `>&-`) with no file operand, otherwise emits
/// a single `is_op=true` `>` or `>>` token. Returns `true` only when the caller must `continue` its
/// outer tokenizer loop immediately because a complete fd-dup sequence was consumed.
fn handle_redirect(
    cur: &mut String,
    started: &mut bool,
    seg: &mut Vec<ShellToken>,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> bool {
    if *started && !cur.is_empty() && cur.bytes().all(|b| b.is_ascii_digit()) {
        cur.clear();
        *started = false;
    } else {
        flush_token(cur, started, seg);
    }
    let text = if chars.peek() == Some(&'>') {
        chars.next();
        ">>"
    } else {
        ">"
    };
    if chars.peek() == Some(&'&') {
        chars.next();
        match chars.peek().copied() {
            Some(c) if c.is_ascii_digit() || c == '-' => {
                if c == '-' {
                    chars.next();
                } else {
                    while let Some(d) = chars.peek().copied() {
                        if !d.is_ascii_digit() {
                            break;
                        }
                        chars.next();
                    }
                }
                return true;
            }
            _ => {}
        }
    }
    seg.push(ShellToken {
        text: text.to_string(),
        is_op: true,
    });
    false
}

/// Single internal shell scanner producing tokens with unquoted redirect-operator provenance.
/// Splits on unquoted `&&`, `||`, `;`, `|`, `|&` and single background `&`; handles `&>`/`&>>` via
/// the shared redirect handler; honors quotes and backslash escapes; emits unquoted file `>`/`>>`
/// as tokens with `is_op=true` (adjacent numeric fd prefixes absorbed, fd `>&` consumed); strips
/// leading env prefixes. Thin text projection via `normalize_shell_segments` uses this one pass.
pub(crate) fn tokenize_shell_segments(command: &str) -> Vec<Vec<ShellToken>> {
    let mut out: Vec<Vec<ShellToken>> = Vec::new();
    let mut seg: Vec<ShellToken> = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut mode = QuoteMode::None;
    let mut chars = command.chars().peekable();

    'outer: while let Some(ch) = chars.next() {
        match mode {
            QuoteMode::Single => {
                if ch == '\'' {
                    mode = QuoteMode::None;
                } else {
                    cur.push(ch);
                }
            }
            QuoteMode::Double => match ch {
                '"' => mode = QuoteMode::None,
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                _ => cur.push(ch),
            },
            QuoteMode::None => match ch {
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                        started = true;
                    }
                }
                '\'' => {
                    mode = QuoteMode::Single;
                    started = true;
                }
                '"' => {
                    mode = QuoteMode::Double;
                    started = true;
                }
                '&' => {
                    if chars.peek() == Some(&'&') {
                        chars.next();
                        flush_segment(&mut cur, &mut started, &mut seg, &mut out);
                    } else if chars.peek() == Some(&'>') {
                        chars.next();
                        if handle_redirect(&mut cur, &mut started, &mut seg, &mut chars) {
                            continue 'outer;
                        }
                    } else {
                        flush_segment(&mut cur, &mut started, &mut seg, &mut out);
                    }
                }
                '|' => {
                    if chars.peek() == Some(&'|') || chars.peek() == Some(&'&') {
                        chars.next();
                    }
                    flush_segment(&mut cur, &mut started, &mut seg, &mut out);
                }
                ';' => {
                    flush_segment(&mut cur, &mut started, &mut seg, &mut out);
                }
                '>' => {
                    if handle_redirect(&mut cur, &mut started, &mut seg, &mut chars) {
                        continue 'outer;
                    }
                }
                c if c.is_whitespace() => flush_token(&mut cur, &mut started, &mut seg),
                _ => {
                    cur.push(ch);
                    started = true;
                }
            },
        }
    }
    flush_segment(&mut cur, &mut started, &mut seg, &mut out);
    out
}

/// Splits a shell command on unquoted `&&`, `||`, `;`, `|` into per-command argv vectors.
/// Single/double quotes and backslash escapes are honored (single quotes literal, double quotes
/// and unquoted `\` escape the next char). Quote characters do not enter tokens. Unquoted `>`/`>>`
/// become standalone tokens inside the segment. Leading `VAR=val` assignments (and `env VAR=val`
/// prefixes) are stripped; empty segments are omitted. Thin text projection of the single
/// `tokenize_shell_segments` scanner (no second tokenizer).
pub fn normalize_shell_segments(command: &str) -> Vec<Vec<String>> {
    tokenize_shell_segments(command)
        .into_iter()
        .map(|seg| seg.into_iter().map(|t| t.text).collect())
        .collect()
}

/// Single option/positional iterator over tokens after `argv[0]` (command word).
/// Returns `(token_index, text)` pairs:
/// 1. unquoted `>`/`>>` (`t.is_op`) skips itself and its following target token;
/// 2. standalone `--` (not `is_op`, before `after_dd`) enters `after_dd`, after which every
///    non-empty non-`is_op` token (including `-dashfile`) is a positional;
/// 3. option tokens (`starts_with('-')` and `len > 1`) skip 1 token for `--flag=value` or unknown
///    boolean flags, skip 2 for exact `value_flags` entries (skipping their value token), skip 1
///    for attached short value flags (`-C/tmp/x` where `-C` is a two-char `value_flags` entry);
/// 4. other non-empty tokens are positionals and are collected.
pub(crate) fn positionals_with_opts<'a>(
    argv: &'a [ShellToken],
    value_flags: &[&str],
) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut i = 1usize;
    let mut after_dd = false;
    while i < argv.len() {
        let t: &'a ShellToken = &argv[i];
        if t.is_op {
            i += 2;
            continue;
        }
        if t.text.is_empty() {
            i += 1;
            continue;
        }
        if !after_dd && t.text == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if !after_dd && t.text.starts_with('-') && t.text.len() > 1 {
            let exact_value_flag = value_flags.contains(&t.text.as_str());
            let skip = if !t.text.contains('=') && exact_value_flag {
                2
            } else {
                1
            };
            i += skip;
            continue;
        }
        out.push((i, t.text.as_str()));
        i += 1;
    }
    out
}

/// First subcommand (first positional after `argv[0]`) via `positionals_with_opts`.
pub(crate) fn first_subcommand<'a>(
    argv: &'a [ShellToken],
    value_flags: &[&str],
) -> Option<(usize, &'a str)> {
    positionals_with_opts(argv, value_flags).into_iter().next()
}

fn push_dedup(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_string());
    }
}

fn push_write_path(paths: &mut Vec<String>, raw: &str, has_unparsed: &mut bool) {
    if raw.is_empty() {
        return;
    }
    if is_null_device_path(raw) {
        return;
    }
    if raw.contains('$') {
        *has_unparsed = true;
    } else {
        push_dedup(paths, raw);
    }
}

/// Positional arguments of `argv` after index 0 from `positionals_with_opts` (one shared iterator).
fn collect_positional<'a>(argv: &'a [ShellToken], skip_value_flags: &[&str]) -> Vec<&'a str> {
    positionals_with_opts(argv, skip_value_flags)
        .into_iter()
        .map(|(_, t)| t)
        .collect()
}

struct CopyArgs<'a> {
    target_dir: Option<&'a str>,
    target_dir_missing_value: bool,
    positionals: Vec<&'a str>,
}

/// Single-pass getopt-style parser shared by `cp`/`mv`/`install` so short option clusters
/// (`-at`, `-avt`, `-Dt`, `-tDIR`) and long `--target-directory[=DIR]` are interpreted once:
/// `-t` sets `target_dir` (missing/empty value sets `target_dir_missing_value`), other `value_flags`
/// consume their attached or following value without entering `positionals`, and operands after
/// `--` are all positionals.
fn parse_copy_args<'a>(argv: &'a [ShellToken], value_flags: &[&str]) -> CopyArgs<'a> {
    let mut out = CopyArgs {
        target_dir: None,
        target_dir_missing_value: false,
        positionals: Vec::new(),
    };
    let mut i = 1usize;
    let mut after_dd = false;
    while i < argv.len() {
        let t = &argv[i];
        if t.is_op {
            i += 2;
            continue;
        }
        if t.text.is_empty() {
            i += 1;
            continue;
        }
        if !after_dd && t.text == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if after_dd || !t.text.starts_with('-') || t.text.len() <= 1 {
            out.positionals.push(t.text.as_str());
            i += 1;
            continue;
        }
        if t.text.starts_with("--") {
            if t.text == "--target-directory" {
                match argv.get(i + 1).filter(|n| !n.is_op && !n.text.is_empty()) {
                    Some(next) => {
                        out.target_dir = Some(next.text.as_str());
                        out.target_dir_missing_value = false;
                    }
                    None => {
                        out.target_dir = None;
                        out.target_dir_missing_value = true;
                    }
                }
                i += 2;
            } else if let Some(val) = t.text.strip_prefix("--target-directory=") {
                if val.is_empty() {
                    out.target_dir = None;
                    out.target_dir_missing_value = true;
                } else {
                    out.target_dir = Some(val);
                    out.target_dir_missing_value = false;
                }
                i += 1;
            } else if !t.text.contains('=') && value_flags.contains(&t.text.as_str()) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        let cluster = &t.text[1..];
        let mut matched_value_flag = false;
        for (pos, ch) in cluster.char_indices() {
            let is_short_value = value_flags.iter().any(|vf| {
                let b = vf.as_bytes();
                b.len() == 2 && b[0] == b'-' && b[1].is_ascii() && (b[1] as char) == ch
            });
            if !is_short_value {
                continue;
            }
            matched_value_flag = true;
            let is_t = ch == 't';
            let rest = &cluster[pos + ch.len_utf8()..];
            if !rest.is_empty() {
                if is_t {
                    out.target_dir = Some(rest);
                    out.target_dir_missing_value = false;
                }
                i += 1;
            } else {
                match argv.get(i + 1).filter(|n| !n.is_op && !n.text.is_empty()) {
                    Some(next) => {
                        if is_t {
                            out.target_dir = Some(next.text.as_str());
                            out.target_dir_missing_value = false;
                        }
                    }
                    None => {
                        if is_t {
                            out.target_dir = None;
                            out.target_dir_missing_value = true;
                        }
                    }
                }
                i += 2;
            }
            break;
        }
        if !matched_value_flag {
            i += 1;
        }
    }
    out
}

fn join_dir_child(dir: &str, src: &str) -> String {
    let base = src
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(src);
    if base.is_empty() {
        return dir.to_string();
    }
    if dir.ends_with('/') || dir.ends_with('\\') {
        format!("{dir}{base}")
    } else {
        format!("{dir}/{base}")
    }
}

fn push_copy_write_targets(
    parsed: &CopyArgs<'_>,
    paths: &mut Vec<String>,
    has_unparsed: &mut bool,
) {
    if parsed.target_dir_missing_value {
        *has_unparsed = true;
        return;
    }
    if let Some(dir) = parsed.target_dir {
        for src in &parsed.positionals {
            let target = join_dir_child(dir, src);
            push_write_path(paths, &target, has_unparsed);
        }
        return;
    }
    let pos = &parsed.positionals;
    if pos.len() >= 3 {
        let dest = pos[pos.len() - 1];
        for src in &pos[..pos.len() - 1] {
            let target = join_dir_child(dest, src);
            push_write_path(paths, &target, has_unparsed);
        }
    } else if pos.len() == 2 {
        let dest = pos[1];
        if dest.ends_with('/') || dest.ends_with('\\') {
            let target = join_dir_child(dest, pos[0]);
            push_write_path(paths, &target, has_unparsed);
        } else {
            push_write_path(paths, dest, has_unparsed);
        }
    }
}

fn is_del_switch(lower_t: &str) -> bool {
    if matches!(
        lower_t,
        "-f" | "-q" | "-s" | "-force" | "-recurse" | "-confirm" | "-whatif" | "/f" | "/q" | "/s"
    ) {
        return true;
    }
    if lower_t.starts_with("/a:") {
        return true;
    }
    let bytes = lower_t.as_bytes();
    bytes.len() == 2
        && (bytes[0] == b'/' || bytes[0] == b'-')
        && (bytes[1] as char).is_ascii_alphabetic()
}

/// Internal single-pass scan returning both public text scan and provenance-tagged token segments.
/// Used by `check_bash_write_scan` and `blacklist` so subcommand/flag and write-target views come
/// from one tokenization and one positional iterator.
pub(crate) fn check_bash_write_scan_with_tokens(
    command: &str,
) -> (BashWriteScan, Vec<Vec<ShellToken>>) {
    let segments = tokenize_shell_segments(command);
    let mut paths: Vec<String> = Vec::new();
    let mut delete_targets: Vec<String> = Vec::new();
    let mut has_unparsed_write_like = false;

    for argv in &segments {
        if argv.is_empty() {
            continue;
        }
        let mut i = 0usize;
        while i < argv.len() {
            if argv[i].is_op {
                match argv.get(i + 1).filter(|n| !n.is_op && !n.text.is_empty()) {
                    Some(next) => {
                        push_write_path(&mut paths, &next.text, &mut has_unparsed_write_like);
                    }
                    None => has_unparsed_write_like = true,
                }
                i += 2;
            } else {
                i += 1;
            }
        }

        let cmd = cmd_basename(&argv[0].text);
        match cmd.as_str() {
            "tee" => {
                for p in collect_positional(argv, &[]) {
                    push_write_path(&mut paths, p, &mut has_unparsed_write_like);
                }
            }
            "cp" | "mv" | "install" => {
                let value_flags: &[&str] = if cmd == "install" {
                    &[
                        "-m",
                        "-o",
                        "-g",
                        "-t",
                        "--mode",
                        "--owner",
                        "--group",
                        "--target-directory",
                    ]
                } else {
                    &["-t", "--target-directory", "-S", "--suffix"]
                };
                let parsed = parse_copy_args(argv, value_flags);
                push_copy_write_targets(&parsed, &mut paths, &mut has_unparsed_write_like);
            }
            "sed" => {
                let has_i = argv.iter().skip(1).any(|t| {
                    !t.is_op
                        && ((!t.text.starts_with("--") && t.text.starts_with("-i"))
                            || t.text == "--in-place"
                            || t.text.starts_with("--in-place="))
                });
                if has_i {
                    let used_script_flag = argv.iter().skip(1).any(|t| {
                        if t.is_op {
                            return false;
                        }
                        let s = t.text.as_str();
                        s == "-e"
                            || s == "--expression"
                            || s.starts_with("--expression=")
                            || (s.starts_with("-e") && !s.starts_with("--") && s.len() > 2)
                            || s == "-f"
                            || s == "--file"
                            || s.starts_with("--file=")
                            || (s.starts_with("-f") && !s.starts_with("--") && s.len() > 2)
                    });
                    let pos = collect_positional(argv, &["-e", "--expression", "-f", "--file"]);
                    if used_script_flag {
                        for p in &pos {
                            push_write_path(&mut paths, p, &mut has_unparsed_write_like);
                        }
                    } else if pos.len() >= 2 {
                        for p in &pos[1..] {
                            push_write_path(&mut paths, p, &mut has_unparsed_write_like);
                        }
                    }
                }
            }
            _ => {}
        }

        if matches!(cmd.as_str(), "rm" | "rmdir" | "del" | "remove-item") {
            let mut j = 1usize;
            let mut after_dd = false;
            while j < argv.len() {
                let t = &argv[j];
                if t.is_op {
                    j += 2;
                    continue;
                }
                if !after_dd && t.text == "--" {
                    after_dd = true;
                    j += 1;
                    continue;
                }
                if t.text.is_empty() {
                    j += 1;
                    continue;
                }
                if !after_dd {
                    let lower_t = t.text.to_ascii_lowercase();
                    let is_path_flag = lower_t == "-path"
                        || lower_t == "-literalpath"
                        || ((cmd == "del" || cmd == "remove-item") && lower_t == "/path");
                    if is_path_flag {
                        if let Some(next) =
                            argv.get(j + 1).filter(|n| !n.is_op && !n.text.is_empty())
                        {
                            push_dedup(&mut delete_targets, &next.text);
                        }
                        j += 2;
                        continue;
                    }
                    if cmd == "del" || cmd == "remove-item" {
                        if is_del_switch(&lower_t) {
                            j += 1;
                            continue;
                        }
                    } else if t.text.starts_with('-') && t.text.len() > 1 {
                        j += 1;
                        continue;
                    }
                }
                push_dedup(&mut delete_targets, &t.text);
                j += 1;
            }
        }
    }

    let text_segments: Vec<Vec<String>> = segments
        .iter()
        .map(|seg| seg.iter().map(|t| t.text.clone()).collect())
        .collect();
    let scan = BashWriteScan {
        paths,
        delete_targets,
        has_unparsed_write_like,
        segments: text_segments,
    };
    (scan, segments)
}

/// Scans a Bash command once into write paths, delete targets, unparsed-write flag and parsed
/// segments (implements the master-spec `extract_bash_write_paths` semantics).
///
/// `paths` holds redirect/`tee`/`cp`/`mv`/`sed -i`/`install` targets with deterministic literal
/// paths; `$`-containing or missing redirect targets set `has_unparsed_write_like` instead of
/// entering `paths`. Only unquoted, unescaped `>`/`>>` (`is_op`) are redirect operators, so a
/// quoted literal `">"` argument is never treated as a redirect. `delete_targets` holds raw
/// targets of `rm`/`rmdir`/`del`/`Remove-Item` separately and is intentionally NOT mixed into
/// `paths`, so deletion is judged once by the `delete_non_temp` Pre hard gate.
pub fn check_bash_write_scan(command: &str) -> BashWriteScan {
    check_bash_write_scan_with_tokens(command).0
}
