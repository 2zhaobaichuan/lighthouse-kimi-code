//! `readModelsConfig` / `resolveModelLimit` (lib.mjs:434-501): narrow `config.toml` subset.

use std::collections::HashMap;

use crate::config::Config;
use crate::js::{js_trim, js_trim_start};
use crate::paths::Paths;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelsConfig {
    /// section alias -> max_context_size
    pub sizes: HashMap<String, f64>,
    /// section `model` field -> max_context_size
    pub by_model: HashMap<String, f64>,
    pub default_model: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLimit {
    pub limit: Option<f64>,
    pub source: String,
    pub known: bool,
}

/// `parseTomlString` (lib.mjs:434-439): `^<key>\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s#]+))\s*(?:#.*)?$`
pub fn parse_toml_string(line: &str, key: &str) -> Option<String> {
    let rest = line.strip_prefix(key)?;
    let rest = js_trim_start(rest);
    let rest = rest.strip_prefix('=')?;
    let rest = js_trim_start(rest);
    if let Some(after) = rest.strip_prefix('"')
        && let Some(end) = after.find('"')
    {
        let value = &after[..end];
        let tail = js_trim_start(&after[end + 1..]);
        if tail.is_empty() || tail.starts_with('#') {
            return Some(value.to_string());
        }
    } else if let Some(after) = rest.strip_prefix('\'')
        && let Some(end) = after.find('\'')
    {
        let value = &after[..end];
        let tail = js_trim_start(&after[end + 1..]);
        if tail.is_empty() || tail.starts_with('#') {
            return Some(value.to_string());
        }
    }
    // Bare alternative `([^\s#]+)`: tried last, exactly like regex backtracking.
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '#' || c == '\u{FEFF}')
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    let value = &rest[..end];
    let tail = js_trim_start(&rest[end..]);
    if tail.is_empty() || tail.starts_with('#') {
        Some(value.to_string())
    } else {
        None
    }
}

/// `^\[models\.(?:"([^"]+)"|'([^']+)')\]\s*(?:#.*)?$` on a trimmed line.
fn parse_models_section_header(line: &str) -> Option<String> {
    let rest = line.strip_prefix("[models.")?;
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let after = &rest[1..];
    let end = after.find(quote)?;
    if end == 0 {
        return None;
    }
    let alias = &after[..end];
    let tail = after[end + 1..].strip_prefix(']')?;
    let tail = js_trim_start(tail);
    if tail.is_empty() || tail.starts_with('#') {
        Some(alias.to_string())
    } else {
        None
    }
}

/// `^max_context_size\s*=\s*"?([\d_]+)"?\s*(?:#.*)?$` → positive finite number.
fn parse_max_context_size(line: &str) -> Option<f64> {
    let rest = line.strip_prefix("max_context_size")?;
    let rest = js_trim_start(rest);
    let rest = rest.strip_prefix('=')?;
    let rest = js_trim_start(rest);
    let rest = rest.strip_prefix('"').unwrap_or(rest);
    let digits_end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '_'))
        .unwrap_or(rest.len());
    if digits_end == 0 {
        return None;
    }
    let digits = &rest[..digits_end];
    let tail = &rest[digits_end..];
    let tail = tail.strip_prefix('"').unwrap_or(tail);
    let tail = js_trim_start(tail);
    if !(tail.is_empty() || tail.starts_with('#')) {
        return None;
    }
    let cleaned: String = digits.chars().filter(|c| *c != '_').collect();
    let n = cleaned.parse::<f64>().unwrap_or(f64::NAN);
    if n.is_finite() && n > 0.0 {
        Some(n)
    } else {
        None
    }
}

fn flush(
    sizes: &mut HashMap<String, f64>,
    by_model: &mut HashMap<String, f64>,
    sec_name: &mut Option<String>,
    sec_model: &mut Option<String>,
    sec_size: &mut Option<f64>,
) {
    if let Some(name) = sec_name.take()
        && let Some(size) = *sec_size
    {
        sizes.insert(name, size);
        if let Some(model) = sec_model.take() {
            by_model.insert(model, size);
        }
    }
    *sec_name = None;
    *sec_model = None;
    *sec_size = None;
}

/// Pure parser over `config.toml` text (lib.mjs:449-480).
pub fn parse_models_config_text(text: &str) -> ModelsConfig {
    let mut sizes: HashMap<String, f64> = HashMap::new();
    let mut by_model: HashMap<String, f64> = HashMap::new();
    let mut default_model: Option<String> = None;
    let mut sec_name: Option<String> = None;
    let mut sec_model: Option<String> = None;
    let mut sec_size: Option<f64> = None;

    for raw_line in text.split('\n') {
        let raw_line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let line = js_trim(raw_line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(alias) = parse_models_section_header(line) {
            flush(
                &mut sizes,
                &mut by_model,
                &mut sec_name,
                &mut sec_model,
                &mut sec_size,
            );
            sec_name = Some(alias);
            continue;
        }
        if line.starts_with('[') {
            flush(
                &mut sizes,
                &mut by_model,
                &mut sec_name,
                &mut sec_model,
                &mut sec_size,
            );
            continue;
        }
        if sec_name.is_none() {
            if let Some(dm) = parse_toml_string(line, "default_model")
                && !dm.is_empty()
            {
                default_model = Some(dm);
            }
            continue;
        }
        if let Some(mm) = parse_toml_string(line, "model")
            && !mm.is_empty()
        {
            sec_model = Some(mm);
            continue;
        }
        if let Some(size) = parse_max_context_size(line) {
            sec_size = Some(size);
        }
    }
    flush(
        &mut sizes,
        &mut by_model,
        &mut sec_name,
        &mut sec_model,
        &mut sec_size,
    );
    ModelsConfig {
        sizes,
        by_model,
        default_model,
    }
}

/// `readModelsConfig` (lib.mjs:446-481): read `<HOME>/config.toml` as UTF-8 (lossy, like Node).
pub fn read_models_config(paths: &Paths) -> Option<ModelsConfig> {
    let bytes = std::fs::read(paths.config_toml()).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(parse_models_config_text(&text))
}

/// `resolveModelLimit` (lib.mjs:488-501). Source strings are byte-for-byte identical.
pub fn resolve_model_limit(alias: Option<&str>, config: &Config, paths: &Paths) -> ResolvedLimit {
    if let Some(ml) = config.model_limit
        && ml > 0.0
    {
        return ResolvedLimit {
            limit: Some(ml),
            source: "config.json（手动指定）".to_string(),
            known: true,
        };
    }
    let Some(cfg) = read_models_config(paths) else {
        return ResolvedLimit {
            limit: None,
            source: "config.toml 不可读".to_string(),
            known: false,
        };
    };
    let alias = alias.filter(|a| !a.is_empty());
    if let Some(a) = alias {
        if let Some(&size) = cfg.sizes.get(a) {
            return ResolvedLimit {
                limit: Some(size),
                source: format!("config.toml·{a}"),
                known: true,
            };
        }
        if let Some(&size) = cfg.by_model.get(a) {
            return ResolvedLimit {
                limit: Some(size),
                source: format!("config.toml·model={a}"),
                known: true,
            };
        }
        return ResolvedLimit {
            limit: None,
            source: format!("config.toml 未找到模型 {a}"),
            known: false,
        };
    }
    if let Some(default_model) = &cfg.default_model
        && let Some(&size) = cfg.sizes.get(default_model)
    {
        return ResolvedLimit {
            limit: Some(size),
            source: format!("默认模型 {default_model}（本会话模型未确认）"),
            known: false,
        };
    }
    ResolvedLimit {
        limit: None,
        source: "未找到模型上限".to_string(),
        known: false,
    }
}
