//! Structured deny-action matching over tool_name / parsed shell argv segments / path basenames.

use crate::command_parse::{
    BashWriteScan, ShellToken, check_bash_write_scan_with_tokens, first_subcommand,
    positionals_with_opts, tool_value_flags,
};

pub const DENY_ACTION_NAMES: [&str; 6] = [
    "git_push",
    "publish",
    "reset_hard",
    "credential_write",
    "dependency_change",
    "delete_non_temp",
];

pub const WRITE_TOOL_NAMES: [&str; 6] = [
    "write",
    "edit",
    "multiedit",
    "notebookedit",
    "create_file",
    "delete_file",
];

pub const DEPENDENCY_BASENAMES: [&str; 9] = [
    "Cargo.toml",
    "Cargo.lock",
    "package.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "pyproject.toml",
    "requirements.txt",
    "poetry.lock",
];

/// Normalizes a tool name: trim, lowercase, strip a trailing `.exe`, and canonicalize the host
/// `DeleteFile` spelling (`deletefile`) to `delete_file` so both share one delete tool branch.
pub fn normalize_tool_name(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let stripped = lower.strip_suffix(".exe").unwrap_or(&lower);
    if stripped == "deletefile" {
        "delete_file".to_string()
    } else {
        stripped.to_string()
    }
}

/// Normalizes a deny action name to its canonical snake_case value.
pub fn normalize_deny_action(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "git_push" => Some("git_push"),
        "publish" => Some("publish"),
        "reset_hard" => Some("reset_hard"),
        "credential_write" => Some("credential_write"),
        "dependency_change" => Some("dependency_change"),
        "delete_non_temp" => Some("delete_non_temp"),
        _ => None,
    }
}

pub fn check_is_write_tool(tool_name: &str) -> bool {
    let normalized = normalize_tool_name(tool_name);
    WRITE_TOOL_NAMES.contains(&normalized.as_str())
}

/// True when a path is in a temporary location:
/// `/tmp/...`, relative `tmp/...` or `temp/...` directories (existing relative-temp convention),
/// `$TMP`/`$TEMP` (exact or followed by `/`, plus `${TMP}`/`${TMP}/` and `${TEMP}`/`${TEMP}/`),
/// `%TEMP%` (exact or `%TEMP%/`), `/temp/...`, or a trailing `.tmp` name. Lookalike variable
/// names such as `$TMPFOO` are NOT exempted.
pub fn check_is_temp_delete_path(path: &str) -> bool {
    let p = path.trim().to_ascii_lowercase().replace('\\', "/");
    p.starts_with("/tmp/")
        || p.starts_with("tmp/")
        || p.contains("/tmp/")
        || p.starts_with("temp/")
        || p.contains("/temp/")
        || p == "$tmp"
        || p.starts_with("$tmp/")
        || p == "${tmp}"
        || p.starts_with("${tmp}/")
        || p == "$temp"
        || p.starts_with("$temp/")
        || p == "${temp}"
        || p.starts_with("${temp}/")
        || p == "%temp%"
        || p.starts_with("%temp%/")
        || p.ends_with(".tmp")
}

fn basename_of(token: &str) -> &str {
    token.rsplit(['/', '\\']).next().unwrap_or(token)
}

fn cmd_basename(argv: &[ShellToken]) -> String {
    argv.first()
        .map(|t| normalize_tool_name(basename_of(&t.text)))
        .unwrap_or_default()
}

fn is_credential_basename(base: &str) -> bool {
    let b = base.to_ascii_lowercase();
    b == ".env"
        || b.starts_with(".env.")
        || b == "id_rsa"
        || b == "id_ed25519"
        || b == "server.token"
}

fn is_credential_path(p: &str) -> bool {
    is_credential_basename(basename_of(p))
}

fn is_dependency_basename(base: &str) -> bool {
    DEPENDENCY_BASENAMES.contains(&base)
}

fn count_non_flag_after(argv: &[ShellToken], value_flags: &[&str], pos: usize) -> usize {
    positionals_with_opts(argv, value_flags)
        .into_iter()
        .filter(|(idx, _)| *idx > pos)
        .count()
}

fn segment_matches_dependency_pkg(argv: &[ShellToken]) -> bool {
    let cmd = cmd_basename(argv);
    let flags = tool_value_flags(cmd.as_str());
    match cmd.as_str() {
        "cargo" => matches!(first_subcommand(argv, flags), Some((_, "add"))),
        "npm" | "pnpm" => {
            if let Some((pos, sub)) = first_subcommand(argv, flags)
                && matches!(sub, "install" | "i" | "add")
            {
                return count_non_flag_after(argv, flags, pos) >= 1;
            }
            false
        }
        "yarn" => matches!(first_subcommand(argv, flags), Some((_, "add"))),
        _ => false,
    }
}

fn matches_scanned(
    action: &str,
    tool_norm: &str,
    path: Option<&str>,
    scan: &BashWriteScan,
    token_segs: &[Vec<ShellToken>],
) -> bool {
    let is_write_tool = check_is_write_tool(tool_norm);
    let is_bash = tool_norm == "bash";

    match action {
        "git_push" => token_segs.iter().any(|argv| {
            if argv.is_empty() || cmd_basename(argv) != "git" {
                return false;
            }
            matches!(
                first_subcommand(argv, tool_value_flags("git")),
                Some((_, "push"))
            )
        }),
        "reset_hard" => token_segs.iter().any(|argv| {
            if argv.is_empty() || cmd_basename(argv) != "git" {
                return false;
            }
            match first_subcommand(argv, tool_value_flags("git")) {
                Some((pos, "reset")) => argv
                    .iter()
                    .enumerate()
                    .skip(1)
                    .any(|(idx, t)| idx > pos && t.text == "--hard"),
                _ => false,
            }
        }),
        "publish" => token_segs.iter().any(|argv| {
            if argv.is_empty() {
                return false;
            }
            let cmd = cmd_basename(argv);
            matches!(cmd.as_str(), "npm" | "pnpm" | "yarn" | "cargo")
                && matches!(
                    first_subcommand(argv, tool_value_flags(cmd.as_str())),
                    Some((_, "publish"))
                )
        }),
        "credential_write" => {
            if is_write_tool {
                return path
                    .map(|p| !p.is_empty() && is_credential_path(p))
                    .unwrap_or(false);
            }
            if is_bash {
                return scan.paths.iter().any(|p| is_credential_path(p));
            }
            false
        }
        "dependency_change" => {
            if is_write_tool
                && path
                    .map(|p| is_dependency_basename(basename_of(p)))
                    .unwrap_or(false)
            {
                return true;
            }
            if is_bash {
                if scan
                    .paths
                    .iter()
                    .any(|p| is_dependency_basename(basename_of(p)))
                {
                    return true;
                }
                return token_segs
                    .iter()
                    .any(|argv| segment_matches_dependency_pkg(argv));
            }
            false
        }
        "delete_non_temp" => {
            if tool_norm == "delete_file" {
                return path
                    .map(|p| !p.trim().is_empty() && !check_is_temp_delete_path(p))
                    .unwrap_or(false);
            }
            if is_bash {
                if scan.shell_expansion_truncated {
                    return true;
                }
                return scan
                    .delete_targets
                    .iter()
                    .any(|t| !check_is_temp_delete_path(t));
            }
            false
        }
        _ => false,
    }
}

fn scan_pair(command: Option<&str>) -> (BashWriteScan, Vec<Vec<ShellToken>>) {
    match command {
        Some(cmd) => check_bash_write_scan_with_tokens(cmd),
        None => (
            BashWriteScan {
                paths: Vec::new(),
                delete_targets: Vec::new(),
                has_unparsed_write_like: false,
                shell_expansion_truncated: false,
                segments: Vec::new(),
            },
            Vec::new(),
        ),
    }
}

/// True when the structured fields match the named deny action (closed-field matching over parsed
/// shell segments and write-target paths only). Tokenizes the command once per call via the shared
/// tokenizer and shares `positionals_with_opts` for subcommand and package-argument positions.
pub fn check_matches_deny_action(
    action: &str,
    tool_name: &str,
    command: Option<&str>,
    path: Option<&str>,
) -> bool {
    let tool_norm = normalize_tool_name(tool_name);
    let (scan, token_segs) = scan_pair(command);
    matches_scanned(action, &tool_norm, path, &scan, &token_segs)
}

/// Returns the first matching deny action enabled in `deny_actions`, if any. Runs one shell
/// tokenization shared across all 6 candidate actions (no per-action re-tokenization). When Bash
/// dynamic-string expansion (`eval` / `env -S`) hits a budget cap (`shell_expansion_truncated`),
/// fails closed against the enabled `deny_actions` list: `delete_non_temp` is preferred when enabled
/// (preserving default ledger kind and confirmed-batch non-exemption), otherwise the first enabled
/// action is returned so truncation cannot hide `git_push`/`publish`/etc. An empty `deny_actions`
/// list keeps normal (non-truncated) matching only.
pub fn check_deny_action(
    tool_name: &str,
    command: Option<&str>,
    path: Option<&str>,
    deny_actions: &[String],
) -> Option<String> {
    let enabled: Vec<&'static str> = deny_actions
        .iter()
        .filter_map(|raw| normalize_deny_action(raw))
        .collect();
    let tool_norm = normalize_tool_name(tool_name);
    let (scan, token_segs) = scan_pair(command);
    if tool_norm == "bash" && scan.shell_expansion_truncated {
        let chosen = if enabled.contains(&"delete_non_temp") {
            Some("delete_non_temp")
        } else {
            DENY_ACTION_NAMES
                .iter()
                .copied()
                .find(|action| enabled.contains(action))
        };
        if let Some(action) = chosen {
            return Some(action.to_string());
        }
    }
    for action in DENY_ACTION_NAMES {
        if enabled.contains(&action)
            && matches_scanned(action, &tool_norm, path, &scan, &token_segs)
        {
            return Some(action.to_string());
        }
    }
    None
}
