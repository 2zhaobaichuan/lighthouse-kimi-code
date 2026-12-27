//! Pure shell command segmentation, argv tokenization and Bash write/delete target scanning.
//! Zero IO; handles common shell syntax (quotes, escapes, `&&`/`||`/`;`/`|`, `>`/`>>`, leading
//! env assignments) and does not claim full static proof of arbitrary shell programs.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BashWriteScan {
    pub paths: Vec<String>,
    pub delete_targets: Vec<String>,
    pub has_unparsed_write_like: bool,
    /// True when dynamic-string (`eval` / `env -S`) recursion hit a depth/length/segment budget
    /// bound (or stopped on cap). Consumers fail closed on enabled `deny_actions`, delete
    /// confirmation exemption, and strict write-scope checks.
    pub shell_expansion_truncated: bool,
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
    AnsiC,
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

/// GNU `env` post-option assignment token rule (coreutils `env.c` `strchr(arg, '=')`): unlike shell
/// leading `VAR=val` (`is_env_assign`), GNU `env` consumes any token containing `=` (including
/// `--ch=.`, `1FOO=bar`, `=val`) as an assignment before the wrapped command word.
fn is_env_assignment_arg(token: &str) -> bool {
    token.contains('=')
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

fn is_bash_reserved_word(s: &str) -> bool {
    matches!(
        s,
        "if" | "then"
            | "elif"
            | "else"
            | "while"
            | "until"
            | "do"
            | "for"
            | "in"
            | "case"
            | "esac"
            | "function"
            | "select"
            | "coproc"
            | "fi"
            | "done"
    )
}

/// `command` is a query when any leading short option token before `--` or the command word
/// contains `v`/`V` (e.g. `-v`, `-V`, `-pv`, `-p -v`, `-p -V`); `-p` alone and `--` are execution
/// prefixes (`--` ends option scanning so `command -- -v` is not a query).
fn command_is_query(argv: &[ShellToken], cmd_idx: usize) -> bool {
    let mut i = cmd_idx + 1;
    while i < argv.len() {
        if argv[i].is_op {
            i += 2;
            continue;
        }
        let opt = argv[i].text.as_str();
        if opt == "--" || !opt.starts_with('-') || opt.len() <= 1 {
            break;
        }
        if !opt.starts_with("--") && (opt.contains('v') || opt.contains('V')) {
            return true;
        }
        i += 1;
    }
    false
}

/// Parsed GNU `env` `-S`/`--split-string` occurrence: the script string and the index into `args`
/// (tokens after `env`) where wrapped-command trailing operands begin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnvSplitString {
    pub(crate) script: String,
    pub(crate) trailing_start: usize,
}

enum EnvOptionStep {
    Continue(usize),
    EndOptions(usize),
    SplitString(EnvSplitString),
    SplitStringMissingValue,
    NotAnOption,
}

/// Single shared GNU `env` option-stepping rule used by BOTH `env_split_string_option` and
/// `normalize_command_argv_with_flags` so their option boundaries never drift. `args[i]` is a
/// non-`is_op` token inside env's pre-command region; returns `(step, consumed_chdir)` where
/// `consumed_chdir` is true only when this step consumes a `-C`/`--chdir` directory option (never
/// `-u`'s variable name such as `-uC` or `--unset`, and never `--` or `-S` scripts).
fn step_env_option(args: &[ShellToken], i: usize) -> (EnvOptionStep, bool) {
    let Some(tok) = args.get(i).filter(|t| !t.is_op) else {
        return (EnvOptionStep::NotAnOption, false);
    };
    let s = tok.text.as_str();
    if s == "--" {
        return (EnvOptionStep::EndOptions(i + 1), false);
    }
    if s.starts_with("--") {
        let (name, inline_val) = match s.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (s, None),
        };
        if name.len() >= 3 && "--split-string".starts_with(name) {
            let step = match inline_val {
                Some(script) => EnvOptionStep::SplitString(EnvSplitString {
                    script: script.to_string(),
                    trailing_start: i + 1,
                }),
                None => match args.get(i + 1).filter(|n| !n.is_op) {
                    Some(v) => EnvOptionStep::SplitString(EnvSplitString {
                        script: v.text.clone(),
                        trailing_start: i + 2,
                    }),
                    None => EnvOptionStep::SplitStringMissingValue,
                },
            };
            return (step, false);
        }
        if name.len() >= 3 && ("--unset".starts_with(name) || "--chdir".starts_with(name)) {
            let chdir = "--chdir".starts_with(name);
            if inline_val.is_some() {
                return (EnvOptionStep::Continue(i + 1), chdir);
            }
            let step = match args.get(i + 1).filter(|n| !n.is_op) {
                Some(_) => EnvOptionStep::Continue(i + 2),
                None => EnvOptionStep::Continue(i + 1),
            };
            return (step, chdir);
        }
        return (EnvOptionStep::Continue(i + 1), false);
    }
    if s.starts_with('-') && s.len() > 1 {
        let cluster = &s[1..];
        for (pos, ch) in cluster.char_indices() {
            if ch == 'S' {
                let rest = &cluster[pos + ch.len_utf8()..];
                if !rest.is_empty() {
                    return (
                        EnvOptionStep::SplitString(EnvSplitString {
                            script: rest.to_string(),
                            trailing_start: i + 1,
                        }),
                        false,
                    );
                }
                let step = match args.get(i + 1).filter(|n| !n.is_op) {
                    Some(v) => EnvOptionStep::SplitString(EnvSplitString {
                        script: v.text.clone(),
                        trailing_start: i + 2,
                    }),
                    None => EnvOptionStep::SplitStringMissingValue,
                };
                return (step, false);
            }
            if ch == 'u' || ch == 'C' {
                let chdir = ch == 'C';
                let rest = &cluster[pos + ch.len_utf8()..];
                if !rest.is_empty() {
                    return (EnvOptionStep::Continue(i + 1), chdir);
                }
                let step = match args.get(i + 1).filter(|n| !n.is_op) {
                    Some(_) => EnvOptionStep::Continue(i + 2),
                    None => EnvOptionStep::Continue(i + 1),
                };
                return (step, chdir);
            }
        }
        return (EnvOptionStep::Continue(i + 1), false);
    }
    (EnvOptionStep::NotAnOption, false)
}

/// GNU `env` split-string option lookup over tokens after `env`: returns `None` when no
/// `-S`/`--split-string` option is present, `Some(None)` when present without its required string
/// operand, and `Some(Some(EnvSplitString))` with the script value and trailing-operand start index.
/// Delegates each option token to shared `step_env_option` (same boundary rule as
/// `normalize_command_argv`): long options (unambiguous prefixes of `--split-string`, `--unset`,
/// `--chdir`) before short clusters; short clusters scan char-by-char so `-u`/`C` consume attached
/// rest or next operand (`-uS` is `-u` arg `S`, `-iuS` is `-u` arg `S`, never `-S`) while `S` starts
/// `-S` (`-iS`). Assignment-like tokens (`is_env_assignment_arg`, `contains('=')`) before `-S` are
/// skipped so mixed `env FOO=1 -S …` still expands (documented conservative fail-closed); `--` or a
/// lone `-` before `-S` ends option recognition (`env -- -S …` and `env - -S …` keep `-S` as command
/// word, no expansion).
fn env_split_string_option(args: &[ShellToken]) -> Option<Option<EnvSplitString>> {
    let mut i = 0usize;
    let mut opts_done = false;
    while i < args.len() {
        if args[i].is_op {
            i += 2;
            continue;
        }
        if !opts_done {
            match step_env_option(args, i).0 {
                EnvOptionStep::SplitString(spec) => return Some(Some(spec)),
                EnvOptionStep::SplitStringMissingValue => return Some(None),
                EnvOptionStep::EndOptions(next) => {
                    opts_done = true;
                    i = next;
                    continue;
                }
                EnvOptionStep::Continue(next) => {
                    i = next;
                    continue;
                }
                EnvOptionStep::NotAnOption => {}
            }
        }
        if is_env_assignment_arg(&args[i].text) {
            i += 1;
            continue;
        }
        break;
    }
    None
}

/// `normalize_command_argv_with_flags` returns `(normalized_argv, wrapper_dir_changed)` where
/// `wrapper_dir_changed` accumulates `consumed_chdir` from shared `step_env_option` across wrapper
/// loop iterations (`normalize_command_argv` is `.0`, returning the exact same Vec unchanged).
/// Single normalization point for a raw token segment's command prefix: moves leading file
/// redirection pairs (`is_op` + operand) to the end of the segment (never dropping them, so redirect
/// write targets and `has_unparsed_write_like` stay intact while `argv[0]` is the command word), and
/// strips leading `VAR=val` assignments, grouping tokens (`{`, `}`, `(`, `)`, `!`), bash reserved
/// words (when a non-op token follows), and wrapper prefixes:
/// - `command`: query (`-v`/`-V`/`-pv` etc.) keeps `command` as argv[0]; execution (`command`,
///   `-p`, `--`, `-` flags) skips wrapper and its options and continues normalizing.
/// - `time`: skips `time` and timing flags (`-p`, `--`, `-o <file>`/`-ofile`, other `-` flags).
/// - `builtin`: skips `builtin` and `--`.
/// - `env`: skips `env`, its options via shared `step_env_option` (same single source as
///   `env_split_string_option`: `-`/`--`, short clusters char-by-char with `u`/`C` consuming attached
///   rest or next non-`is_op` operand and `S` handled by `-S` split-string channel, `-u`/`--unset`
///   and `-C`/`--chdir` with variable/dir operand plus unambiguous long prefixes and `=`/attached
///   forms, other boolean `--` options) and subsequent `VAR=val` assignments; when a `-S`/
///   `--split-string` option is present, keeps `env` outer segment intact for dynamic string
///   expansion by `expand_raw_segments_into`. After Phase A option scan ends (`--` or non-option),
///   Phase B consumes a single lone `-` if present and Phase C consumes GNU `env` assignment tokens
///   (`is_env_assignment_arg`, `contains('=')`), matching coreutils `env.c` post-getopt operand rules.
fn normalize_command_argv_with_flags(argv: Vec<ShellToken>) -> (Vec<ShellToken>, bool) {
    let mut wrapper_dir_changed = false;
    let mut leading_ops: Vec<ShellToken> = Vec::new();
    let mut idx = 0usize;
    loop {
        if idx >= argv.len() {
            break;
        }
        let t = &argv[idx];
        if t.is_op {
            leading_ops.push(t.clone());
            if argv.get(idx + 1).map(|n| !n.is_op).unwrap_or(false) {
                leading_ops.push(argv[idx + 1].clone());
                idx += 2;
            } else {
                idx += 1;
            }
            continue;
        }
        let s = t.text.as_str();
        if is_env_assign(s) || matches!(s, "{" | "}" | "(" | ")" | "!") {
            idx += 1;
            continue;
        }
        if is_bash_reserved_word(s) && argv[idx + 1..].iter().any(|n| !n.is_op) {
            idx += 1;
            continue;
        }
        let base = cmd_basename(s);
        if base == "env" {
            if env_split_string_option(&argv[idx + 1..]).is_some() {
                // Keep outer `env -S` segment intact so shared dynamic-string expansion extracts
                // `-S` script without leaving script text as outer argv[0] or file targets.
                break;
            }
            idx += 1;
            let mut opts_done = false;
            let mut dash_checked = false;
            while idx < argv.len() {
                let nt = &argv[idx];
                if nt.is_op {
                    break;
                }
                let es = nt.text.as_str();
                if !opts_done {
                    let (step, chdir) = step_env_option(&argv, idx);
                    wrapper_dir_changed |= chdir;
                    match step {
                        EnvOptionStep::EndOptions(next) => {
                            opts_done = true;
                            idx = next;
                            continue;
                        }
                        EnvOptionStep::Continue(next) => {
                            idx = next;
                            continue;
                        }
                        EnvOptionStep::SplitString(_) | EnvOptionStep::SplitStringMissingValue => {
                            // Already intercepted above by env_split_string_option.is_some().
                            break;
                        }
                        EnvOptionStep::NotAnOption => {
                            if is_env_assignment_arg(es) {
                                idx += 1;
                                continue;
                            }
                            opts_done = true;
                        }
                    }
                }
                if !dash_checked {
                    dash_checked = true;
                    if es == "-" {
                        idx += 1;
                        continue;
                    }
                }
                if is_env_assignment_arg(es) {
                    idx += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        if base == "command" {
            if command_is_query(&argv, idx) {
                break;
            }
            idx += 1;
            while idx < argv.len() {
                let nt = &argv[idx];
                if nt.is_op {
                    break;
                }
                let cs = nt.text.as_str();
                if cs == "--" {
                    idx += 1;
                    break;
                }
                if cs.starts_with('-') {
                    idx += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        if base == "time" {
            idx += 1;
            while idx < argv.len() {
                let nt = &argv[idx];
                if nt.is_op {
                    break;
                }
                let ts = nt.text.as_str();
                if ts == "--" {
                    idx += 1;
                    break;
                }
                if ts == "-o" {
                    if argv.get(idx + 1).map(|n| !n.is_op).unwrap_or(false) {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                    continue;
                }
                if ts.starts_with('-') && ts.len() > 1 {
                    idx += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        if base == "builtin" {
            idx += 1;
            while let Some(nt) = argv.get(idx) {
                if !nt.is_op && nt.text == "--" {
                    idx += 1;
                } else {
                    break;
                }
            }
            continue;
        }
        break;
    }
    let cleaned = if idx >= argv.len() {
        leading_ops
    } else {
        let mut rest = argv[idx..].to_vec();
        rest.extend(leading_ops);
        rest
    };
    (cleaned, wrapper_dir_changed)
}

fn normalize_command_argv(argv: Vec<ShellToken>) -> Vec<ShellToken> {
    normalize_command_argv_with_flags(argv).0
}

fn flush_segment(
    cur: &mut String,
    started: &mut bool,
    seg: &mut Vec<ShellToken>,
    out: &mut Vec<(Vec<ShellToken>, bool)>,
) {
    flush_token(cur, started, seg);
    let (cleaned, wrapper_dir) = normalize_command_argv_with_flags(std::mem::take(seg));
    if !cleaned.is_empty() || wrapper_dir {
        // Keep bare consumed `-C` prefixes (no trailing command word) as marker entries so the
        // fail-closed cd-exemption check sees their flag; `scan_shell_segments` filters empty segs.
        out.push((cleaned, wrapper_dir));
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

fn push_radix_escape(
    cur: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    radix: u32,
    max_digits: usize,
    esc_letter: char,
) {
    let mut val: u32 = 0;
    let mut count = 0usize;
    while count < max_digits {
        let Some(&c) = chars.peek() else {
            break;
        };
        let Some(d) = c.to_digit(radix) else {
            break;
        };
        val = val.wrapping_mul(radix).wrapping_add(d);
        chars.next();
        count += 1;
    }
    if count == 0 {
        cur.push('\\');
        cur.push(esc_letter);
    } else {
        cur.push(char::from_u32(val).unwrap_or('\u{FFFD}'));
    }
}

/// ANSI-C `$'…'` escape decoder: pushes decoded characters directly into current token buffer
/// (decoded `\n` stays inside the token and never becomes a segment separator). Unknown escapes
/// preserve the backslash (bash `\q` → `\q`); `\<LF>`/`\<CRLF>` are line continuations removed.
fn push_ansi_escape(cur: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.peek().copied() {
        None => cur.push('\\'),
        Some('\'') => {
            chars.next();
            cur.push('\'');
        }
        Some('"') => {
            chars.next();
            cur.push('"');
        }
        Some('\\') => {
            chars.next();
            cur.push('\\');
        }
        Some('n') => {
            chars.next();
            cur.push('\n');
        }
        Some('t') => {
            chars.next();
            cur.push('\t');
        }
        Some('r') => {
            chars.next();
            cur.push('\r');
        }
        Some('a') => {
            chars.next();
            cur.push('\x07');
        }
        Some('b') => {
            chars.next();
            cur.push('\x08');
        }
        Some('f') => {
            chars.next();
            cur.push('\x0c');
        }
        Some('v') => {
            chars.next();
            cur.push('\x0b');
        }
        Some('e' | 'E') => {
            chars.next();
            cur.push('\x1b');
        }
        Some('\n') => {
            chars.next();
        }
        Some('\r') => {
            chars.next();
            if chars.peek() == Some(&'\n') {
                chars.next();
            } else {
                cur.push('\\');
                cur.push('\r');
            }
        }
        Some('x') => {
            chars.next();
            push_radix_escape(cur, chars, 16, 2, 'x');
        }
        Some('u') => {
            chars.next();
            push_radix_escape(cur, chars, 16, 4, 'u');
        }
        Some('U') => {
            chars.next();
            push_radix_escape(cur, chars, 16, 8, 'U');
        }
        Some('0'..='7') => {
            push_radix_escape(cur, chars, 8, 3, '0');
        }
        Some(other) => {
            chars.next();
            cur.push('\\');
            cur.push(other);
        }
    }
}

/// Single internal shell scanner producing normalized command segments with `is_op` redirect tags.
/// Splits segments on unquoted `&&`, `||`, `;`, `|`, `|&`, `&`, subshell `(` / `)` and unquoted
/// newline/CRLF; removes unquoted/double-quoted backslash line continuations (`\<LF>` and `\<CRLF>`)
/// with no inserted space; treats unquoted word-initial `#` to end-of-line as a comment (ending with
/// a segment break at its newline); honors single/double quotes, ANSI-C `$'…'` (with escape decoding
/// into token buffer), and locale `$"…"` (same as `"…"` without catalog translation), concatenating
/// adjacent quoted/unquoted parts of the same word into one token without letting quoted newlines
/// split segments; normalizes each segment's leading env/wrapper/grouping tokens via
/// `normalize_command_argv_with_flags` so `argv[0]` is the effective command word and each segment
/// carries its `(argv, wrapper_dir_changed)` pair.
/// Bash double-quote backslash rule: `\` is special only before `$`, `` ` ``, `"`, `\`, or newline
/// (line continuation); before any other character the backslash is kept literally.
fn push_double_escape(cur: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.peek().copied() {
        Some('\n') => {
            chars.next();
        }
        Some('\r') => {
            chars.next();
            if chars.peek() == Some(&'\n') {
                chars.next();
            } else {
                cur.push('\\');
                cur.push('\r');
            }
        }
        Some(c) => {
            chars.next();
            if matches!(c, '$' | '`' | '"' | '\\') {
                cur.push(c);
            } else {
                cur.push('\\');
                cur.push(c);
            }
        }
        None => cur.push('\\'),
    }
}

fn push_unquoted_escape(
    cur: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    started: &mut bool,
) {
    let mut look = chars.clone();
    match look.next() {
        Some('\n') => {
            chars.next();
        }
        Some('\r') => {
            if look.peek() == Some(&'\n') {
                chars.next();
                chars.next();
            } else if let Some(next) = chars.next() {
                cur.push(next);
                *started = true;
            }
        }
        Some(next) => {
            chars.next();
            cur.push(next);
            *started = true;
        }
        None => {}
    }
}

/// Conservative source-level predicate: only simple single commands already in Bash's canonical
/// one-space form (no control operators, nested expansions, or non-canonical spacing). Inside `$(…)`
/// Bash computes the heredoc delimiter via AST reconstruction; for these inputs that reconstruction
/// is the identity (`$(` + inner + `)`), whereas anything outside this subset can be re-spaced by
/// Bash and therefore must fail closed (`None`) instead of guessing a delimiter that swallows tail commands.
fn is_canonical_simple_cmd_inner(s: &str) -> bool {
    if s.is_empty() || s.starts_with(' ') || s.ends_with(' ') {
        return false;
    }
    let cs: Vec<char> = s.chars().collect();
    let n = cs.len();
    let mut i = 0usize;
    let mut word_idx = 0usize;
    let mut first_word = String::new();
    while i < n {
        let mut started = false;
        while i < n && cs[i] != ' ' {
            let ch = cs[i];
            if ch == '\\' {
                if i + 1 >= n || matches!(cs[i + 1], '\n' | '\r') {
                    return false;
                }
                if word_idx == 0 {
                    first_word.push('\\');
                    first_word.push(cs[i + 1]);
                }
                i += 2;
                started = true;
            } else if ch == '\'' {
                if word_idx == 0 {
                    first_word.push('\'');
                }
                i += 1;
                loop {
                    if i >= n || cs[i] == '\n' || cs[i] == '\r' {
                        return false;
                    }
                    if cs[i] == '\'' {
                        if word_idx == 0 {
                            first_word.push('\'');
                        }
                        i += 1;
                        break;
                    }
                    if cs[i] == '\0' {
                        return false;
                    }
                    if word_idx == 0 {
                        first_word.push(cs[i]);
                    }
                    i += 1;
                }
                started = true;
            } else if ch == '"' {
                i += 1;
                started = true;
                if word_idx == 0 {
                    first_word.push('"');
                }
                let mut closed = false;
                while i < n {
                    let c = cs[i];
                    if c == '"' {
                        if word_idx == 0 {
                            first_word.push('"');
                        }
                        i += 1;
                        closed = true;
                        break;
                    }
                    if c == '\\' {
                        if i + 1 >= n || !matches!(cs[i + 1], '$' | '`' | '"' | '\\') {
                            return false;
                        }
                        if word_idx == 0 {
                            first_word.push('\\');
                            first_word.push(cs[i + 1]);
                        }
                        i += 2;
                    } else if c == '$' || c == '`' || c == '\n' || c == '\r' || c == '\0' {
                        return false;
                    } else {
                        if word_idx == 0 {
                            first_word.push(c);
                        }
                        i += 1;
                    }
                }
                if !closed {
                    return false;
                }
            } else {
                if ch.is_whitespace()
                    || ch == '\0'
                    || matches!(
                        ch,
                        '(' | ')' | '{' | '}' | ';' | '&' | '|' | '<' | '>' | '$' | '`'
                    )
                {
                    return false;
                }
                if word_idx == 0 {
                    first_word.push(ch);
                }
                i += 1;
                started = true;
            }
        }
        if !started {
            return false;
        }
        word_idx += 1;
        if i < n {
            i += 1;
        }
    }
    const RESERVED: &[&str] = &[
        "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
        "in", "select", "function", "time", "coproc", "{", "}", "!", "[[", "]]",
    ];
    !RESERVED.contains(&first_word.as_str())
}

fn consume_group_escape(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
) -> bool {
    chars.next();
    match chars.next() {
        Some('\n') => true,
        Some('\r') => {
            if chars.peek() == Some(&'\n') {
                chars.next();
                true
            } else {
                out.push('\\');
                out.push('\r');
                true
            }
        }
        Some(c) => {
            out.push('\\');
            out.push(c);
            true
        }
        None => false,
    }
}

fn consume_single_quote_in_group(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
) -> bool {
    chars.next();
    out.push('\'');
    for c in chars.by_ref() {
        out.push(c);
        if c == '\'' {
            return true;
        }
        if c == '\n' || c == '\r' {
            return false;
        }
    }
    false
}

fn consume_backtick_body(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
    depth: usize,
) -> bool {
    if depth > 16 {
        return false;
    }
    while let Some(&c) = chars.peek() {
        match c {
            '\n' | '\r' => return false,
            '`' => {
                chars.next();
                out.push('`');
                return true;
            }
            '\\' => {
                if !consume_group_escape(chars, out) {
                    return false;
                }
            }
            _ => {
                chars.next();
                out.push(c);
            }
        }
    }
    false
}

fn consume_double_quote_in_group(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
    depth: usize,
) -> bool {
    if depth > 16 {
        return false;
    }
    chars.next();
    out.push('"');
    while let Some(&c) = chars.peek() {
        match c {
            '\n' | '\r' => return false,
            '"' => {
                chars.next();
                out.push('"');
                return true;
            }
            '\\' => {
                if !consume_group_escape(chars, out) {
                    return false;
                }
            }
            '$' => {
                let mut look = chars.clone();
                look.next();
                match look.peek().copied() {
                    Some('(') => {
                        chars.next();
                        out.push('$');
                        if !consume_paren_group_body(chars, out, depth + 1) {
                            return false;
                        }
                    }
                    Some('{') => {
                        chars.next();
                        out.push('$');
                        if !consume_brace_group_body(chars, out, depth + 1) {
                            return false;
                        }
                    }
                    _ => {
                        chars.next();
                        out.push('$');
                    }
                }
            }
            '`' => {
                chars.next();
                out.push('`');
                if !consume_backtick_body(chars, out, depth + 1) {
                    return false;
                }
            }
            _ => {
                chars.next();
                out.push(c);
            }
        }
    }
    false
}

fn consume_paren_group_body(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
    depth: usize,
) -> bool {
    if depth > 16 || chars.peek() != Some(&'(') {
        return false;
    }
    chars.next();
    out.push('(');
    let mut open_parens = 1usize;
    while let Some(&c) = chars.peek() {
        match c {
            '\n' | '\r' => return false,
            '\\' => {
                if !consume_group_escape(chars, out) {
                    return false;
                }
            }
            '\'' => {
                if !consume_single_quote_in_group(chars, out) {
                    return false;
                }
            }
            '"' => {
                if !consume_double_quote_in_group(chars, out, depth + 1) {
                    return false;
                }
            }
            '`' => {
                chars.next();
                out.push('`');
                if !consume_backtick_body(chars, out, depth + 1) {
                    return false;
                }
            }
            '$' => {
                let mut look = chars.clone();
                look.next();
                match look.peek().copied() {
                    Some('(') => {
                        chars.next();
                        out.push('$');
                        if !consume_paren_group_body(chars, out, depth + 1) {
                            return false;
                        }
                    }
                    Some('{') => {
                        chars.next();
                        out.push('$');
                        if !consume_brace_group_body(chars, out, depth + 1) {
                            return false;
                        }
                    }
                    _ => {
                        chars.next();
                        out.push('$');
                    }
                }
            }
            '(' => {
                chars.next();
                out.push('(');
                open_parens += 1;
            }
            ')' => {
                chars.next();
                out.push(')');
                open_parens -= 1;
                if open_parens == 0 {
                    return true;
                }
            }
            _ => {
                chars.next();
                out.push(c);
            }
        }
    }
    false
}

fn consume_brace_group_body(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
    depth: usize,
) -> bool {
    if depth > 16 || chars.peek() != Some(&'{') {
        return false;
    }
    chars.next();
    out.push('{');
    let mut open_braces = 1usize;
    while let Some(&c) = chars.peek() {
        match c {
            '\n' | '\r' => return false,
            '\\' => {
                if !consume_group_escape(chars, out) {
                    return false;
                }
            }
            '\'' => {
                if !consume_single_quote_in_group(chars, out) {
                    return false;
                }
            }
            '"' => {
                if !consume_double_quote_in_group(chars, out, depth + 1) {
                    return false;
                }
            }
            '`' => {
                chars.next();
                out.push('`');
                if !consume_backtick_body(chars, out, depth + 1) {
                    return false;
                }
            }
            '$' => {
                let mut look = chars.clone();
                look.next();
                match look.peek().copied() {
                    Some('(') => {
                        chars.next();
                        out.push('$');
                        if !consume_paren_group_body(chars, out, depth + 1) {
                            return false;
                        }
                    }
                    Some('{') => {
                        chars.next();
                        out.push('$');
                        if !consume_brace_group_body(chars, out, depth + 1) {
                            return false;
                        }
                    }
                    _ => {
                        chars.next();
                        out.push('$');
                    }
                }
            }
            '{' => {
                chars.next();
                out.push('{');
                open_braces += 1;
            }
            '}' => {
                chars.next();
                out.push('}');
                open_braces -= 1;
                if open_braces == 0 {
                    return true;
                }
            }
            _ => {
                chars.next();
                out.push(c);
            }
        }
    }
    false
}

/// Reads a heredoc delimiter word with full shell quote removal using the exact same `QuoteMode`
/// machine and escape decoders as the main tokenizer (`'…'`, `"…"`, `$'…'`, `$"…"`, `\x` and
/// concatenated segments, NUL-terminated ANSI-C word semantics). Unexpanded `$(…)`/`${…}`/backtick
/// groups in a Bash heredoc delimiter word are consumed as balanced literal word text (Bash does not
/// expand them in delimiters). Returns `None` without leaving a partial word when the delimiter
/// cannot be parsed unambiguously into a single-line word; callers then leave `pending_heredocs`
/// empty so command scanning continues fail-closed instead of swallowing real trailing commands.
fn read_heredoc_delim(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<String> {
    let (result, mode) = read_heredoc_delim_inner(chars);
    if result.is_none() && mode == QuoteMode::Double {
        while let Some(&c) = chars.peek() {
            if c == '\n' || c == '\r' {
                break;
            }
            chars.next();
            if c == '"' {
                break;
            }
            if c == '\\' {
                match chars.peek() {
                    Some('\n') | None => break,
                    Some(_) => {
                        chars.next();
                    }
                }
            }
        }
    }
    result
}

fn read_heredoc_delim_inner(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> (Option<String>, QuoteMode) {
    let mut out = String::new();
    let mut mode = QuoteMode::None;
    let mut started = false;
    while let Some(&ch) = chars.peek() {
        match mode {
            QuoteMode::Single => {
                if ch == '\n' || ch == '\r' {
                    return (None, mode);
                }
                chars.next();
                if ch == '\'' {
                    mode = QuoteMode::None;
                } else {
                    out.push(ch);
                }
            }
            QuoteMode::Double => {
                if ch == '\n' || ch == '\r' {
                    return (None, mode);
                }
                if ch == '\\' {
                    chars.next();
                    push_double_escape(&mut out, chars);
                    continue;
                }
                if ch == '$' {
                    let mut look = chars.clone();
                    look.next();
                    match look.peek().copied() {
                        Some('(') => {
                            chars.next();
                            out.push('$');
                            let paren_start = out.len();
                            if !consume_paren_group_body(chars, &mut out, 1) {
                                return (None, mode);
                            }
                            let raw_paren = &out[paren_start..];
                            let inner = raw_paren
                                .strip_prefix('(')
                                .and_then(|s| s.strip_suffix(')'))
                                .unwrap_or("");
                            if !is_canonical_simple_cmd_inner(inner) {
                                return (None, mode);
                            }
                            continue;
                        }
                        Some('{') => return (None, mode),
                        _ => {
                            chars.next();
                            out.push('$');
                            continue;
                        }
                    }
                }
                if ch == '`' {
                    return (None, mode);
                }
                chars.next();
                if ch == '"' {
                    mode = QuoteMode::None;
                } else {
                    out.push(ch);
                }
            }
            QuoteMode::AnsiC => {
                if ch == '\n' || ch == '\r' {
                    return (None, mode);
                }
                chars.next();
                match ch {
                    '\'' => mode = QuoteMode::None,
                    '\\' => push_ansi_escape(&mut out, chars),
                    _ => out.push(ch),
                }
            }
            QuoteMode::None => {
                if ch.is_whitespace() || matches!(ch, '<' | '>' | '|' | '&' | ';' | '(' | ')') {
                    break;
                }
                if ch == '#' && !started {
                    return (None, mode);
                }
                let mut look = chars.clone();
                look.next();
                let group_kind = match ch {
                    '$' => match look.peek().copied() {
                        Some('(') => {
                            look.next();
                            if look.peek() == Some(&'(') {
                                Some(4u8)
                            } else {
                                Some(1u8)
                            }
                        }
                        Some('{') => Some(2u8),
                        _ => None,
                    },
                    '`' => Some(3u8),
                    _ => None,
                };
                if let Some(kind) = group_kind {
                    let slice_start = out.len();
                    chars.next();
                    out.push(ch);
                    let ok = match kind {
                        2 => consume_brace_group_body(chars, &mut out, 1),
                        3 => consume_backtick_body(chars, &mut out, 1),
                        _ => consume_paren_group_body(chars, &mut out, 1),
                    };
                    if !ok {
                        return (None, mode);
                    }
                    let raw_group = &out[slice_start..];
                    let raw_exact = match kind {
                        1 => raw_group
                            .strip_prefix("$(")
                            .and_then(|s| s.strip_suffix(')'))
                            .map(is_canonical_simple_cmd_inner)
                            .unwrap_or(false),
                        4 => !raw_group[1..].contains("$("),
                        _ => !raw_group.contains("$("),
                    };
                    if !raw_exact {
                        return (None, mode);
                    }
                    started = true;
                    continue;
                }
                chars.next();
                match ch {
                    '\\' => push_unquoted_escape(&mut out, chars, &mut started),
                    '\'' => {
                        mode = QuoteMode::Single;
                        started = true;
                    }
                    '"' => {
                        mode = QuoteMode::Double;
                        started = true;
                    }
                    '$' => match chars.peek().copied() {
                        Some('\'') => {
                            chars.next();
                            mode = QuoteMode::AnsiC;
                            started = true;
                        }
                        Some('"') => {
                            chars.next();
                            mode = QuoteMode::Double;
                            started = true;
                        }
                        _ => {
                            out.push('$');
                            started = true;
                        }
                    },
                    _ => {
                        out.push(ch);
                        started = true;
                    }
                }
            }
        }
    }
    if mode != QuoteMode::None || !started {
        return (None, mode);
    }
    if let Some(nul) = out.find('\0') {
        out.truncate(nul);
    }
    if out.contains('\n') || out.contains('\r') {
        return (None, mode);
    }
    (Some(out), mode)
}

fn skip_heredoc_bodies(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    pending: &mut Vec<(String, bool)>,
) {
    for (delim, strip_tabs) in pending.drain(..) {
        loop {
            let mut line = String::new();
            let mut ended_nl = false;
            while let Some(&c) = chars.peek() {
                chars.next();
                if c == '\n' {
                    ended_nl = true;
                    break;
                }
                if c == '\r' {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    ended_nl = true;
                    break;
                }
                line.push(c);
            }
            let cand = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line.as_str()
            };
            if cand == delim || !ended_nl {
                break;
            }
        }
    }
}

fn tokenize_shell_segments_raw(command: &str) -> Vec<(Vec<ShellToken>, bool)> {
    let mut out: Vec<(Vec<ShellToken>, bool)> = Vec::new();
    let mut seg: Vec<ShellToken> = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut mode = QuoteMode::None;
    let mut pending_heredocs: Vec<(String, bool)> = Vec::new();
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
                '\\' => push_double_escape(&mut cur, &mut chars),
                _ => cur.push(ch),
            },
            QuoteMode::AnsiC => {
                if ch == '\'' {
                    mode = QuoteMode::None;
                } else if ch == '\\' {
                    push_ansi_escape(&mut cur, &mut chars);
                } else {
                    cur.push(ch);
                }
            }
            QuoteMode::None => match ch {
                '\\' => push_unquoted_escape(&mut cur, &mut chars, &mut started),
                '$' => {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                        mode = QuoteMode::AnsiC;
                        started = true;
                    } else if chars.peek() == Some(&'"') {
                        chars.next();
                        mode = QuoteMode::Double;
                        started = true;
                    } else {
                        cur.push('$');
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
                '\n' => {
                    flush_segment(&mut cur, &mut started, &mut seg, &mut out);
                    skip_heredoc_bodies(&mut chars, &mut pending_heredocs);
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    flush_segment(&mut cur, &mut started, &mut seg, &mut out);
                    skip_heredoc_bodies(&mut chars, &mut pending_heredocs);
                }
                '#' if !started => {
                    while let Some(&nc) = chars.peek() {
                        if nc == '\n' || nc == '\r' {
                            break;
                        }
                        chars.next();
                    }
                }
                '(' | ')' => {
                    flush_segment(&mut cur, &mut started, &mut seg, &mut out);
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
                '<' if chars.peek() == Some(&'<') => {
                    chars.next();
                    if chars.peek() == Some(&'<') {
                        chars.next();
                        cur.push_str("<<<");
                        started = true;
                    } else {
                        let mut strip_tabs = false;
                        if chars.peek() == Some(&'-') {
                            chars.next();
                            strip_tabs = true;
                        }
                        while matches!(chars.peek(), Some(' ') | Some('\t')) {
                            chars.next();
                        }
                        match read_heredoc_delim(&mut chars) {
                            Some(d) => {
                                cur.push_str("<<");
                                cur.push_str(&d);
                                started = true;
                                pending_heredocs.push((d, strip_tabs));
                            }
                            None => {
                                cur.push_str("<<");
                                started = true;
                            }
                        }
                    }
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

const EVAL_MAX_DEPTH: usize = 4;
const EVAL_MAX_SCRIPT_CHARS: usize = 32_768;
const SHELL_MAX_EXPANDED_SEGMENTS: usize = 256;

struct SegmentExpansion {
    segments: Vec<Vec<ShellToken>>,
    dir_flags: Vec<bool>,
    shell_expansion_truncated: bool,
}

fn push_expanded_segment(state: &mut SegmentExpansion, seg: Vec<ShellToken>, dir_flag: bool) {
    if state.segments.len() >= SHELL_MAX_EXPANDED_SEGMENTS {
        state.shell_expansion_truncated = true;
        return;
    }
    state.segments.push(seg);
    state.dir_flags.push(dir_flag);
}

fn eval_joined_script(seg: &[ShellToken]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut i = 1usize;
    while i < seg.len() {
        if seg[i].is_op {
            i += 2;
            continue;
        }
        if !seg[i].text.is_empty() {
            parts.push(seg[i].text.as_str());
        }
        i += 1;
    }
    // bash `eval` consumes a single leading `--` option terminator (only one, not a loop).
    if parts.first().copied() == Some("--") {
        parts.remove(0);
    }
    parts.join(" ")
}

/// Appends one already-lexed trailing argv operand as a single-quoted shell word so re-tokenization
/// reproduces the exact GNU `env` appended argv element (no space re-splitting, no `;`/`>` operator
/// or `$`/backtick interpretation from argument text). Embedded `'` becomes `'\''`.
fn push_shell_quoted_arg(out: &mut String, text: &str) {
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
}

/// GNU `env` dynamic script from `args` (`seg[1..]`) and the matched `-S` occurrence: `-S` script text
/// followed by remaining non-`is_op` trailing operands (skipping outer `is_op` redirection pairs, which
/// stay in the outer `env` segment's `paths`; any `--` after the `-S` operand is passed to the wrapped
/// command per real GNU `env` 8.32 behaviour). Empty script with trailing operands yields those
/// operands as command argv (`env -S '' foo` → command `foo`).
fn env_dynamic_script(args: &[ShellToken], split: Option<EnvSplitString>) -> String {
    let Some(spec) = split else {
        return String::new();
    };
    let mut script = spec.script;
    let mut i = spec.trailing_start.min(args.len());
    while i < args.len() {
        if args[i].is_op {
            i += 2;
            continue;
        }
        script.push(' ');
        push_shell_quoted_arg(&mut script, &args[i].text);
        i += 1;
    }
    script
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DynamicScriptKind {
    Eval,
    EnvSplit,
}

fn segment_dynamic_script_and_kind(seg: &[ShellToken]) -> Option<(String, DynamicScriptKind)> {
    let first = seg.first().filter(|t| !t.is_op)?;
    let base = cmd_basename(&first.text);
    if base == "eval" {
        return Some((eval_joined_script(seg), DynamicScriptKind::Eval));
    }
    if base == "env"
        && let Some(script_opt) = env_split_string_option(&seg[1..])
    {
        return Some((
            env_dynamic_script(&seg[1..], script_opt),
            DynamicScriptKind::EnvSplit,
        ));
    }
    None
}

/// Dynamic-string script of an already-normalized segment (`eval` joined args with single leading
/// `--` skipped, or GNU `env` `-S`/`--split-string` script plus trailing operands), `None` for
/// non-dynamic segments. `Some("")` means dynamic executor with empty script and no trailing operands
/// (no inner segments, outer segment still fail-closed).
fn segment_dynamic_script(seg: &[ShellToken]) -> Option<String> {
    segment_dynamic_script_and_kind(seg).map(|(script, _)| script)
}

/// Single source of truth for dynamic string executors (`eval`, `env -S`/`--split-string`) whose
/// outer segments must deny delete-confirmation exemption (fail-closed cd-equivalent guard).
fn segment_has_dynamic_string_exec(seg: &[ShellToken]) -> bool {
    segment_dynamic_script(seg).is_some()
}

fn expand_raw_segments_into(
    raw: Vec<(Vec<ShellToken>, bool)>,
    seg_depth: usize,
    state: &mut SegmentExpansion,
) {
    for (seg, dir_flag) in raw {
        if state.segments.len() >= SHELL_MAX_EXPANDED_SEGMENTS {
            state.shell_expansion_truncated = true;
            break;
        }
        let dyn_script = segment_dynamic_script_and_kind(&seg);
        // Keep the outer segment itself (so outer `eval`/`env -S` stays visible to fail-closed checks).
        push_expanded_segment(state, seg.clone(), dir_flag);
        let Some((script, kind)) = dyn_script else {
            continue;
        };
        if script.is_empty() {
            continue;
        }
        let inner_depth = seg_depth + 1;
        if inner_depth > EVAL_MAX_DEPTH || script.chars().count() > EVAL_MAX_SCRIPT_CHARS {
            state.shell_expansion_truncated = true;
            continue;
        }
        let inner_raw = tokenize_shell_segments_raw(&script);
        let inner_segments: Vec<(Vec<ShellToken>, bool)> = match kind {
            DynamicScriptKind::Eval => inner_raw,
            DynamicScriptKind::EnvSplit => inner_raw
                .into_iter()
                .filter_map(|(inner_seg, _)| {
                    let mut argv = Vec::with_capacity(inner_seg.len() + 1);
                    argv.push(ShellToken {
                        text: "env".to_string(),
                        is_op: false,
                    });
                    argv.extend(inner_seg);
                    let norm = normalize_command_argv(argv);
                    if norm.is_empty() {
                        None
                    } else {
                        Some((norm, false))
                    }
                })
                .collect(),
        };
        expand_raw_segments_into(inner_segments, inner_depth, state);
    }
}

/// `scan_shell_segments_inner` runs the one lex+normalize+recursive expansion pipeline and returns
/// `(segments_with_optional_bare_chdir_markers, parallel_wrapper_dir_flags, shell_expansion_truncated)`;
/// `scan_shell_segments` drops empty marker segments so its segments and `truncated` outputs stay
/// byte-identical to R15 for every input and its signature is unchanged.
/// Single canonical shell scan entry for ALL downstream consumers (blacklist/deny actions,
/// write targets, delete targets, strict/advisory scope scan, `normalize_shell_segments` and
/// `check_bash_changes_directory`): lexes via `tokenize_shell_segments_raw` (which normalizes
/// segment prefixes via `normalize_command_argv`), keeps outer `eval` / `env -S` segments AND
/// recursively appends inner segments from dynamic script strings (`eval` args joined with a space
/// after skipping one leading `--`, or GNU `env -S`/`--split-string` script with remaining non-`is_op`
/// trailing operands appended as single-quoted argv words).
/// Returns `(expanded_segments, shell_expansion_truncated)`. Budgets: inner recursion depth <= 4
/// (first-level inner = depth 1), script <= 32,768 chars, total segments <= 256.
/// Exceeding any budget sets `shell_expansion_truncated = true` for fail-closed handling.
fn scan_shell_segments_inner(command: &str) -> (Vec<Vec<ShellToken>>, Vec<bool>, bool) {
    let raw = tokenize_shell_segments_raw(command);
    let mut state = SegmentExpansion {
        segments: Vec::with_capacity(raw.len().min(SHELL_MAX_EXPANDED_SEGMENTS)),
        dir_flags: Vec::with_capacity(raw.len().min(SHELL_MAX_EXPANDED_SEGMENTS)),
        shell_expansion_truncated: false,
    };
    expand_raw_segments_into(raw, 0, &mut state);
    debug_assert_eq!(state.segments.len(), state.dir_flags.len());
    (
        state.segments,
        state.dir_flags,
        state.shell_expansion_truncated,
    )
}

pub(crate) fn scan_shell_segments(command: &str) -> (Vec<Vec<ShellToken>>, bool) {
    let (segments, _dir_flags, truncated) = scan_shell_segments_inner(command);
    // Filter bare chdir marker entries (empty normalized seg with wrapper_dir=true) so external
    // `scan_shell_segments` segments/truncated are identical to R15 for every input.
    let non_empty: Vec<Vec<ShellToken>> =
        segments.into_iter().filter(|seg| !seg.is_empty()).collect();
    (non_empty, truncated)
}

/// Splits a shell command into normalized + `eval`-expanded per-command argv vectors (text view
/// of `scan_shell_segments` segments; leading redirect pairs sit after the command word).
pub fn normalize_shell_segments(command: &str) -> Vec<Vec<String>> {
    scan_shell_segments(command)
        .0
        .into_iter()
        .map(|seg| seg.into_iter().map(|t| t.text).collect())
        .collect()
}

/// True when any expanded command segment's command word is `cd`, `pushd`, `chdir`, `Set-Location`,
/// or a dynamic string executor (`eval` or `env -S`/`--split-string`, via shared
/// `segment_has_dynamic_string_exec` on retained outer segments and expanded inner segments), OR
/// when the single `scan_shell_segments` normalization pipeline recorded a consumed `env` directory
/// option (`-C`/`--chdir` via shared `step_env_option`, `wrapper_dir` flag; `-u` variable values never
/// set it), OR when a segment has a global `git -C` directory option before its subcommand
/// (`segment_has_git_chdir`), OR when shell expansion hit a budget cap (`shell_expansion_truncated`).
/// Quoted strings like `echo "cd sub"` have command word `echo` and never match. Used only for
/// delete-confirmation exemption fail-closed judgement so wrapper chdir cannot redirect a batch's
/// declared targets to another directory.
pub fn check_bash_changes_directory(command: &str) -> bool {
    let (segments, dir_flags, truncated) = scan_shell_segments_inner(command);
    if truncated {
        return true;
    }
    segments
        .iter()
        .zip(dir_flags.iter())
        .any(|(seg, wrapper_dir)| {
            if *wrapper_dir || segment_has_dynamic_string_exec(seg) || segment_has_git_chdir(seg) {
                return true;
            }
            seg.first()
                .filter(|t| !t.is_op)
                .map(|t| cmd_basename(&t.text))
                .is_some_and(|name| {
                    matches!(name.as_str(), "cd" | "pushd" | "chdir" | "set-location")
                })
        })
}

/// True when `git` segment has a global `-C` (`-C DIR` or attached `-Csrc`) option before the first
/// positional (git subcommand). Steps options identically to `positionals_with_opts` so `-c`/`--git-dir`
/// value tokens containing `-C` are skipped as values, not misread as `-C`; after subcommand or after
/// `--` (`git commit -C HEAD`, `git -- -C ...`) returns false.
fn segment_has_git_chdir(seg: &[ShellToken]) -> bool {
    let Some(first) = seg.first().filter(|t| !t.is_op) else {
        return false;
    };
    if cmd_basename(&first.text) != "git" {
        return false;
    }
    let value_flags = tool_value_flags("git");
    let mut i = 1usize;
    let mut after_dd = false;
    while i < seg.len() {
        let t = &seg[i];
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
            if !t.text.starts_with("--") && t.text.starts_with("-C") {
                return true;
            }
            let exact_value_flag = value_flags.contains(&t.text.as_str());
            let skip = if !t.text.contains('=') && exact_value_flag {
                2
            } else {
                1
            };
            i += skip;
            continue;
        }
        return false;
    }
    false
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
    let (segments, shell_expansion_truncated) = scan_shell_segments(command);
    let mut paths: Vec<String> = Vec::new();
    let mut delete_targets: Vec<String> = Vec::new();
    let mut has_unparsed_write_like = shell_expansion_truncated;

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
        } else if cmd == "find" && argv.iter().any(|t| !t.is_op && t.text == "-delete") {
            let mut roots: Vec<String> = Vec::new();
            let mut fi = 1usize;
            while fi < argv.len() {
                let t = &argv[fi];
                if t.is_op {
                    fi += 2;
                    continue;
                }
                if t.text.starts_with('-') || t.text.starts_with('!') || t.text.starts_with('(') {
                    break;
                }
                if !t.text.is_empty() {
                    push_dedup(&mut roots, &t.text);
                }
                fi += 1;
            }
            if roots.is_empty() {
                push_dedup(&mut delete_targets, ".");
            } else {
                for r in roots {
                    push_dedup(&mut delete_targets, &r);
                }
            }
        } else if cmd == "git"
            && let Some((pos, "clean")) = first_subcommand(argv, tool_value_flags("git"))
        {
            let has_force = argv.iter().skip(pos + 1).any(|t| {
                !t.is_op
                    && (t.text == "--force"
                        || (t.text.starts_with('-')
                            && !t.text.starts_with("--")
                            && t.text.len() > 1
                            && t.text[1..].contains('f')))
            });
            if has_force {
                let pos_args = positionals_with_opts(&argv[pos..], &["-e", "--exclude"]);
                if pos_args.is_empty() {
                    push_dedup(&mut delete_targets, ".");
                } else {
                    for (_, p) in pos_args {
                        if !p.is_empty() {
                            push_dedup(&mut delete_targets, p);
                        }
                    }
                }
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
        shell_expansion_truncated,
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
