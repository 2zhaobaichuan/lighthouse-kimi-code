use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::atomic::with_suffix;
use crate::paths::Paths;

pub const MAX_SMALL_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub const MIN_EFFECTIVE_MAX_CHARS: u64 = 1;
pub const MAX_EFFECTIVE_MAX_CHARS: u64 = 20_000;
pub const DEFAULT_MAX_CHARS: u64 = 8000;
pub const MAX_TOTAL_PRETTY_CHARS: usize = 20_000;
pub const MAX_TRACE_STATE_PATH_CHARS: usize = 4096;
pub const DEFAULT_MAX_ITEMS: u64 = 50;
pub const MIN_MAX_ITEMS: u64 = 1;
pub const MAX_MAX_ITEMS: u64 = 200;

pub const SUGGESTED_ORDER: [&str; 4] = ["archive", "relay", "wire", "artifacts"];
pub const SUGGESTED_ORDER_LABELS: [&str; 4] = ["档案", "交接/接力", "轨迹", "产物"];

pub fn pretty_chars(v: &Value) -> usize {
    serde_json::to_string_pretty(v)
        .map(|s| s.chars().count())
        .unwrap_or(usize::MAX)
}

pub fn char_prefix(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

pub fn budget_take_prefix(lengths: &[usize], budget: usize) -> Vec<usize> {
    let mut rem = budget;
    let mut out = Vec::new();
    for &len in lengths {
        if rem == 0 {
            break;
        }
        let take = len.min(rem);
        out.push(take);
        rem -= take;
    }
    out
}

pub fn char_byte_offsets(s: &str) -> Vec<usize> {
    s.char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(s.len()))
        .collect()
}

pub fn binary_search_fit<F>(max_n: usize, mut fits: F) -> usize
where
    F: FnMut(usize) -> bool,
{
    let mut lo = 0usize;
    let mut hi = max_n;
    let mut best = 0usize;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        if fits(mid) {
            best = mid;
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }
    best
}

fn parse_clamped_number_arg(
    args: &Value,
    key: &str,
    default_v: u64,
    min_v: u64,
    max_v: u64,
) -> Result<(u64, bool), String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok((default_v, false)),
        Some(v) if v.is_number() => {
            let n = v
                .as_f64()
                .filter(|f| f.is_finite())
                .ok_or_else(|| format!("{key} 须为有限数值"))?;
            let t = n.trunc();
            let applied = t.max(min_v as f64).min(max_v as f64) as u64;
            let clamped = t != applied as f64;
            Ok((applied, clamped))
        }
        Some(_) => Err(format!("{key} 须为数值")),
    }
}

pub fn parse_max_chars_arg(args: &Value) -> Result<(u64, bool), String> {
    parse_clamped_number_arg(
        args,
        "max_chars",
        DEFAULT_MAX_CHARS,
        MIN_EFFECTIVE_MAX_CHARS,
        MAX_EFFECTIVE_MAX_CHARS,
    )
}

pub fn parse_max_items_arg(args: &Value) -> Result<(u64, bool), String> {
    parse_clamped_number_arg(
        args,
        "max_items",
        DEFAULT_MAX_ITEMS,
        MIN_MAX_ITEMS,
        MAX_MAX_ITEMS,
    )
}

pub fn read_state_json_value(paths: &Paths) -> Result<Option<Value>, String> {
    let bak = with_suffix(&paths.state_file, ".bak");
    let candidates = [paths.state_file.clone(), bak];
    let mut any_present = false;
    for p in &candidates {
        if std::fs::metadata(p).is_ok() {
            any_present = true;
        }
        let Ok(file) = File::open(p) else {
            continue;
        };
        let mut limited = file.take(MAX_SMALL_FILE_BYTES + 1);
        let mut buf = Vec::new();
        if limited.read_to_end(&mut buf).is_err() {
            continue;
        }
        if buf.len() as u64 > MAX_SMALL_FILE_BYTES {
            continue;
        }
        if let Ok(v @ Value::Object(_)) = serde_json::from_slice::<Value>(&buf) {
            return Ok(Some(v));
        }
    }
    if any_present {
        Err("state 主文件与备份均读取失败或不是合法 JSON 对象".to_string())
    } else {
        Ok(None)
    }
}

pub fn read_file_prefix_capped(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut limited = file.take(max_bytes);
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf)?;
    Ok(buf)
}

pub fn base_envelope(
    tool: &str,
    cover: &str,
    applied_max_chars: u64,
    max_chars_clamped: bool,
) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("ok".into(), json!(true));
    m.insert("tool".into(), json!(tool));
    m.insert("found".into(), json!(false));
    m.insert("covers".into(), json!([cover]));
    m.insert("suggested_order".into(), json!(SUGGESTED_ORDER));
    m.insert(
        "suggested_order_labels".into(),
        json!(SUGGESTED_ORDER_LABELS),
    );
    m.insert("truncated".into(), json!(false));
    m.insert("next_cursor".into(), Value::Null);
    m.insert("note".into(), Value::Null);
    m.insert("evidence".into(), Value::Array(Vec::new()));
    m.insert("rejected_reason".into(), Value::Null);
    m.insert("applied_max_chars".into(), json!(applied_max_chars));
    m.insert("max_chars_clamped".into(), json!(max_chars_clamped));
    m
}

pub fn apply_rejection_common(m: &mut Map<String, Value>, reason: &str) {
    m.insert("ok".into(), json!(false));
    m.insert("found".into(), json!(false));
    m.insert("truncated".into(), json!(false));
    m.insert("next_cursor".into(), Value::Null);
    m.insert("note".into(), Value::Null);
    m.insert("evidence".into(), Value::Array(Vec::new()));
    m.insert("rejected_reason".into(), json!(reason));
}

pub fn fit_rejection_size(mut v: Value) -> Value {
    let initial = char_prefix(
        v.get("rejected_reason")
            .and_then(Value::as_str)
            .unwrap_or(""),
        900,
    );
    if let Some(obj) = v.as_object_mut() {
        obj.insert("rejected_reason".into(), json!(initial));
    }
    while pretty_chars(&v) > 2000 {
        let cur_text = v
            .get("rejected_reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let cur = cur_text.chars().count();
        if cur <= 16 {
            break;
        }
        let shortened: String = cur_text.chars().take(cur / 2).collect();
        if let Some(obj) = v.as_object_mut() {
            obj.insert("rejected_reason".into(), json!(shortened));
        }
    }
    v
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y_adj = y - i64::from(m <= 2);
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let m_shift = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * m_shift + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(y) => 29,
        2 => 28,
        _ => 0,
    }
}

fn ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_date_prefix(t: &str) -> Option<(i64, i64, i64)> {
    if t.len() < 10 || !t.is_char_boundary(10) {
        return None;
    }
    let b = t.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !ascii_digits(&t[0..4]) || !ascii_digits(&t[5..7]) || !ascii_digits(&t[8..10]) {
        return None;
    }
    let y: i64 = t[0..4].parse().ok()?;
    let m: i64 = t[5..7].parse().ok()?;
    let d: i64 = t[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    Some((y, m, d))
}

pub fn parse_epoch_or_date_str(raw: &str) -> Option<i64> {
    let t = raw.trim();
    if t.is_empty() || t.len() > 64 {
        return None;
    }
    let digits_part = t.strip_prefix('-').unwrap_or(t);
    if ascii_digits(digits_part) {
        return t.parse::<i64>().ok();
    }
    if t.len() == 10 {
        let (y, m, d) = parse_date_prefix(t)?;
        return days_from_civil(y, m, d).checked_mul(86_400_000);
    }
    if !t.ends_with('Z') || t.len() < 20 || t.len() > 24 {
        return None;
    }
    let (y, m, d) = parse_date_prefix(t)?;
    let b = t.as_bytes();
    if b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    if !ascii_digits(&t[11..13]) || !ascii_digits(&t[14..16]) || !ascii_digits(&t[17..19]) {
        return None;
    }
    let hh: i64 = t[11..13].parse().ok()?;
    let mm: i64 = t[14..16].parse().ok()?;
    let ss: i64 = t[17..19].parse().ok()?;
    if hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    let frac = &t[19..t.len() - 1];
    let millis: i64 = if frac.is_empty() {
        0
    } else {
        let digits = frac.strip_prefix('.')?;
        if !(1..=3).contains(&digits.len()) || !ascii_digits(digits) {
            return None;
        }
        let mut ms: i64 = digits.parse().ok()?;
        for _ in digits.len()..3 {
            ms *= 10;
        }
        ms
    };
    let days = days_from_civil(y, m, d);
    days.checked_mul(86_400_000)?
        .checked_add(hh * 3_600_000 + mm * 60_000 + ss * 1000 + millis)
}

pub fn parse_time_value_ms(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_f64()
            .filter(|f| f.is_finite())
            .map(|f| f.trunc() as i64),
        Value::String(s) => parse_epoch_or_date_str(s),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::budget_take_prefix;

    #[test]
    fn budget_take_prefix_exact_edges_and_properties() {
        assert_eq!(budget_take_prefix(&[], 1), Vec::<usize>::new());
        assert_eq!(budget_take_prefix(&[0], 1), vec![0]);
        assert_eq!(budget_take_prefix(&[0, 50], 1), vec![0, 1]);
        assert_eq!(budget_take_prefix(&[100, 100, 100], 150), vec![100, 50]);
        assert_eq!(budget_take_prefix(&[100, 100], 500), vec![100, 100]);
        assert_eq!(budget_take_prefix(&[5, 0, 7], 5), vec![5]);
        assert_eq!(budget_take_prefix(&[0, 0, 5], 1), vec![0, 0, 1]);

        let cases: Vec<(Vec<usize>, usize)> = vec![
            (vec![], 1),
            (vec![0], 1),
            (vec![0, 50], 1),
            (vec![0, 0, 10, 20], 7),
            (vec![100, 100, 100], 150),
            (vec![100, 100], 500),
            (vec![3, 3, 3, 3], 6),
            (vec![1, 1, 1, 1, 1], 3),
        ];
        for (lengths, budget) in cases {
            let out = budget_take_prefix(&lengths, budget);
            assert_eq!(out.is_empty(), lengths.is_empty());
            assert!(out.len() <= lengths.len());
            let sum: usize = out.iter().sum();
            assert!(sum <= budget);
            for (i, &t) in out.iter().enumerate() {
                assert!(t <= lengths[i]);
                if i + 1 < out.len() {
                    assert_eq!(t, lengths[i]);
                }
            }
            let expect_len = if lengths.is_empty() {
                0
            } else {
                let mut r = budget;
                let mut cnt = 0;
                for &l in &lengths {
                    if r == 0 {
                        break;
                    }
                    r -= l.min(r);
                    cnt += 1;
                }
                cnt
            };
            assert_eq!(out.len(), expect_len);
        }
    }
}
