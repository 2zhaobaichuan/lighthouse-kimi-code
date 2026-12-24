use serde_json::{Value, json};

use crate::state_v4::{canonical_json_sha256, sha256_hex};

const CURSOR_VERSION: u64 = 1;

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0usize;
    while i < bytes.len() {
        let hi = hex_val(bytes[i])?;
        let lo = hex_val(bytes[i + 1])?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

pub fn filters_hash(filters: &Value) -> String {
    canonical_json_sha256(filters)
}

pub fn encode_cursor(obj: &Value) -> Option<String> {
    let plain = serde_json::to_vec(obj).ok()?;
    let sum = sha256_hex(&plain);
    let sum16 = sum.get(..16)?;
    let mut buf = plain;
    buf.extend_from_slice(sum16.as_bytes());
    Some(hex_encode(&buf))
}

pub fn decode_cursor(raw: &str, expected_tool: &str) -> Result<Value, String> {
    if raw.is_empty() || raw.len() > 8192 || !raw.len().is_multiple_of(2) {
        return Err("cursor 无效：长度为空、超长或 hex 长度为奇数".to_string());
    }
    let Some(bytes) = hex_decode(raw) else {
        return Err("cursor 无效：包含非十六进制字符".to_string());
    };
    if bytes.len() < 17 {
        return Err("cursor 无效：编码内容过短".to_string());
    }
    let split = bytes.len() - 16;
    let plain = &bytes[..split];
    let sum = &bytes[split..];
    let calc = sha256_hex(plain);
    if calc.as_bytes().get(..16) != Some(sum) {
        return Err("cursor 无效：校验和不匹配".to_string());
    }
    let val: Value =
        serde_json::from_slice(plain).map_err(|_| "cursor 无效：明文 JSON 解析失败".to_string())?;
    if val.get("v").and_then(Value::as_u64) != Some(CURSOR_VERSION) {
        return Err("cursor 无效：版本字段不受支持".to_string());
    }
    if val.get("t").and_then(Value::as_str) != Some(expected_tool) {
        return Err("cursor 无效：游标工具名与当前工具不一致".to_string());
    }
    Ok(val)
}

pub fn extract_cursor_arg(
    args: &Value,
    tool: &str,
    expected_filters_hash: &str,
) -> Result<Option<Value>, String> {
    match args.get("cursor") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let decoded = decode_cursor(s, tool)?;
            let f = decoded.get("f").and_then(Value::as_str).unwrap_or("");
            if f != expected_filters_hash {
                return Err("cursor 失效：过滤条件与游标不一致".to_string());
            }
            Ok(Some(decoded))
        }
        Some(_) => Err("cursor 无效：入参必须是字符串或 null".to_string()),
    }
}

pub fn make_cursor_value(tool: &str, f_hash: &str, sig: &str, position: Value) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("v".into(), json!(CURSOR_VERSION));
    obj.insert("t".into(), json!(tool));
    obj.insert("f".into(), json!(f_hash));
    obj.insert("s".into(), json!(sig));
    if let Some(pos_obj) = position.as_object() {
        for (k, v) in pos_obj {
            obj.insert(k.clone(), v.clone());
        }
    }
    encode_cursor(&Value::Object(obj))
        .map(Value::String)
        .unwrap_or(Value::Null)
}

pub fn cursor_u64_field(v: &Value, key: &str) -> Result<u64, String> {
    v.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("cursor 无效：位置字段 {key} 缺失或不是非负整数"))
}

pub fn check_cursor_sig(cursor: &Option<Value>, sig: &str) -> Result<(), String> {
    if let Some(c) = cursor {
        let cs = c.get("s").and_then(Value::as_str).unwrap_or("");
        if cs != sig {
            return Err("cursor 失效：源文件或目录签名在分页之间变化".to_string());
        }
    }
    Ok(())
}
