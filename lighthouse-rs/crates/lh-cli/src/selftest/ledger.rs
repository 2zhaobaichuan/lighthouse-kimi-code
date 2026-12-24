//! Static 274-row ledger (`ledger.tsv`: id, name, section, js_line) mirrored from ledger A.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRow {
    pub id: String,
    pub name: String,
    pub section: String,
    pub js_line: u32,
}

pub const LEDGER_COUNT: usize = 274;
pub const LEDGER_TSV: &str = include_str!("ledger.tsv");

pub fn parse_ledger(text: &str) -> Result<Vec<LedgerRow>, String> {
    let mut rows: Vec<LedgerRow> = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if line.trim().is_empty() {
            return Err(format!("账表第 {line_no} 行为空行"));
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 4 {
            return Err(format!(
                "账表第 {line_no} 行列数为 {}（应为 4）",
                parts.len()
            ));
        }
        let expected = format!("HOST-EXISTING-{:03}", rows.len() + 1);
        if parts[0] != expected {
            return Err(format!(
                "账表第 {line_no} 行 ID 不连续：期望 {expected}，实际 {}",
                parts[0]
            ));
        }
        if parts[1].trim().is_empty() {
            return Err(format!("账表第 {line_no} 行 name 为空"));
        }
        if parts[2].trim().is_empty() {
            return Err(format!("账表第 {line_no} 行 section 为空"));
        }
        let js_line: u32 = parts[3]
            .trim()
            .parse()
            .map_err(|_| format!("账表第 {line_no} 行 js_line 非法：{}", parts[3]))?;
        rows.push(LedgerRow {
            id: parts[0].to_string(),
            name: parts[1].to_string(),
            section: parts[2].to_string(),
            js_line,
        });
    }
    if rows.len() != LEDGER_COUNT {
        return Err(format!("账表行数 {} ≠ {LEDGER_COUNT}", rows.len()));
    }
    Ok(rows)
}

/// Parses the embedded ledger; any defect is fail-closed.
pub fn ledger() -> Result<Vec<LedgerRow>, String> {
    parse_ledger(LEDGER_TSV)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ledger_is_274_contiguous_rows() {
        let rows = ledger().expect("ledger parses");
        assert_eq!(rows.len(), 274);
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row.id, format!("HOST-EXISTING-{:03}", i + 1));
            assert!(!row.name.trim().is_empty());
            assert!(!row.section.trim().is_empty());
            assert!(row.js_line > 0);
        }
        assert_eq!(rows[31].name, "initialize 返回插件版本 2.8.0");
        assert_eq!(
            rows[263].name,
            "HTTP500业务错误/HTTP200业务错误 不得误标 not_created"
        );
    }
}
