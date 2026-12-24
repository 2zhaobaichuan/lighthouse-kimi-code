//! JavaScript value-coercion helpers that mirror `Number()`, `String()` and truthiness.

use serde_json::Value;

pub fn js_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => parse_js_number_string(s),
        Value::Array(items) => {
            if items.is_empty() {
                return 0.0;
            }
            let joined = items
                .iter()
                .map(|item| match item {
                    Value::Null => String::new(),
                    other => js_string(other),
                })
                .collect::<Vec<_>>()
                .join(",");
            parse_js_number_string(&joined)
        }
        Value::Object(_) => f64::NAN,
    }
}

pub fn parse_js_number_string(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    let lower = t.to_ascii_lowercase();
    match lower.as_str() {
        "infinity" | "+infinity" => return f64::INFINITY,
        "-infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    for (prefix, radix) in [("0x", 16u32), ("0o", 8u32), ("0b", 2u32)] {
        if lower.starts_with(prefix) {
            let digits = &t[2..];
            if digits.is_empty() {
                return f64::NAN;
            }
            let mut acc = 0.0f64;
            for ch in digits.chars() {
                match ch.to_digit(radix) {
                    Some(d) => acc = acc * radix as f64 + d as f64,
                    None => return f64::NAN,
                }
            }
            return acc;
        }
    }
    match t.parse::<f64>() {
        Ok(v) if v.is_infinite() => f64::NAN,
        Ok(v) => v,
        Err(_) => f64::NAN,
    }
}

pub fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

/// `String.prototype.trim()`: Unicode whitespace plus BOM (JS `\s` includes U+FEFF).
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// Leading `\s*` from a JS regex.
pub fn js_trim_start(s: &str) -> &str {
    s.trim_start_matches(is_js_space)
}

pub fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{FEFF}'
}

pub fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|x| x != 0.0 && !x.is_nan()).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `Number.isInteger(v)`: finite integral value.
pub fn is_js_integer(v: f64) -> bool {
    v.is_finite() && v.fract() == 0.0
}

/// JS `String.prototype.length`: UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// JS `s.slice(0, max_units)` without splitting a surrogate pair: when the code unit at
/// `max_units - 1` would be the high half of a pair, the result is one unit shorter.
pub fn slice_utf16(s: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut units = 0usize;
    for ch in s.chars() {
        let len = ch.len_utf16();
        if units + len > max_units {
            break;
        }
        out.push(ch);
        units += len;
    }
    out
}

/// JS `s.slice(-n)` for `n > 0`, without splitting a surrogate pair (stops before a pair that
/// would not fit in the last `n` code units).
pub fn slice_last_utf16(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut units = 0usize;
    let mut start = chars.len();
    while start > 0 {
        let ch = chars[start - 1];
        let len = ch.len_utf16();
        if units + len > n {
            break;
        }
        units += len;
        start -= 1;
    }
    chars[start..].iter().collect()
}

/// JS template-literal `${n}` for a number (`Number.prototype.toString` shape for finite
/// values; `NaN` / `Infinity` spelled out).
pub fn format_js_number(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_string();
    }
    if n == f64::INFINITY {
        return "Infinity".to_string();
    }
    if n == f64::NEG_INFINITY {
        return "-Infinity".to_string();
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
        if n > 0.0 {
            return (n as u64).to_string();
        }
        return (n as i64).to_string();
    }
    serde_json::Number::from_f64(n)
        .map(|num| num.to_string())
        .unwrap_or_else(|| "null".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn js_number_matches_number_coercion() {
        assert_eq!(js_number(&Value::Null), 0.0);
        assert_eq!(js_number(&json!(true)), 1.0);
        assert_eq!(js_number(&json!(false)), 0.0);
        assert_eq!(js_number(&json!(" 12.5 ")), 12.5);
        assert_eq!(js_number(&json!("")), 0.0);
        assert_eq!(js_number(&json!("   ")), 0.0);
        assert_eq!(js_number(&json!("0x10")), 16.0);
        assert_eq!(js_number(&json!("0o17")), 15.0);
        assert_eq!(js_number(&json!("0b101")), 5.0);
        assert_eq!(js_number(&json!("Infinity")), f64::INFINITY);
        assert_eq!(js_number(&json!("-Infinity")), f64::NEG_INFINITY);
        assert!(js_number(&json!("inf")).is_nan());
        assert!(js_number(&json!("abc")).is_nan());
        assert_eq!(js_number(&json!([])), 0.0);
        assert_eq!(js_number(&json!([null])), 0.0);
        assert_eq!(js_number(&json!(["7"])), 7.0);
        assert!(js_number(&json!([1, 2])).is_nan());
        assert!(js_number(&json!({"a": 1})).is_nan());
    }

    #[test]
    fn js_string_and_truthy() {
        assert_eq!(js_string(&Value::Null), "null");
        assert_eq!(js_string(&json!([null, 1, "a"])), ",1,a");
        assert_eq!(js_string(&json!({"a": 1})), "[object Object]");
        assert_eq!(js_string(&json!(12.5)), "12.5");
        assert!(!js_truthy(&json!(0)));
        assert!(!js_truthy(&json!("")));
        assert!(js_truthy(&json!("0")));
        assert!(js_truthy(&json!([])));
        assert!(js_truthy(&json!({})));
    }
}
