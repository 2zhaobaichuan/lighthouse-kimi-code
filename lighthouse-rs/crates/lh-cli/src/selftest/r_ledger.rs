//! Static 28-row R ledger (`r_ledger.tsv`: id, name, section). Separate parser from the
//! 274-row A ledger (no HOST-EXISTING-NNN continuity requirement).

use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RLedgerRow {
    pub id: String,
    pub name: String,
    pub section: String,
}

pub const R_LEDGER_COUNT: usize = 28;
pub const R_LEDGER_TSV: &str = include_str!("r_ledger.tsv");

pub fn parse_r_ledger(text: &str) -> Result<Vec<RLedgerRow>, String> {
    let mut rows: Vec<RLedgerRow> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if line.trim().is_empty() {
            return Err(format!("R 账表第 {line_no} 行为空行"));
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 3 {
            return Err(format!(
                "R 账表第 {line_no} 行列数为 {}（应为 3）",
                parts.len()
            ));
        }
        let id = parts[0].trim();
        let name = parts[1].trim();
        let section = parts[2].trim();
        if id.is_empty() {
            return Err(format!("R 账表第 {line_no} 行 id 为空"));
        }
        if name.is_empty() {
            return Err(format!("R 账表第 {line_no} 行 name 为空"));
        }
        if section.is_empty() {
            return Err(format!("R 账表第 {line_no} 行 section 为空"));
        }
        if !seen.insert(id.to_string()) {
            return Err(format!("R 账表第 {line_no} 行 id 重复：{id}"));
        }
        rows.push(RLedgerRow {
            id: id.to_string(),
            name: name.to_string(),
            section: section.to_string(),
        });
    }
    if rows.len() != R_LEDGER_COUNT {
        return Err(format!("R 账表行数 {} ≠ {R_LEDGER_COUNT}", rows.len()));
    }
    Ok(rows)
}

/// Parses the embedded R ledger; any defect is fail-closed.
pub fn r_ledger() -> Result<Vec<RLedgerRow>, String> {
    parse_r_ledger(R_LEDGER_TSV)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_r_ledger_is_28_unique_rows() {
        let rows = r_ledger().expect("r ledger parses");
        assert_eq!(rows.len(), R_LEDGER_COUNT);
        assert_eq!(rows.len(), 28);
        let unique: BTreeSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(unique.len(), 28);
        assert_eq!(rows[0].id, "R03-P1");
        assert_eq!(rows[0].section, "R03 子代理对账加固");
        assert_eq!(rows[27].id, "MIG-P2");
        assert_eq!(rows[27].section, "STATE-v4 迁移与导出");
        assert_eq!(rows[7].id, "R06-P1");
        assert_eq!(rows[9].id, "R06-N2");
        for row in &rows {
            assert!(!row.name.trim().is_empty());
            assert!(!row.section.trim().is_empty());
        }
    }

    #[test]
    fn r_ledger_parse_rejects_defects() {
        let rows = r_ledger().expect("r ledger");
        let join = |rs: &[RLedgerRow]| -> String {
            rs.iter()
                .map(|r| format!("{}\t{}\t{}", r.id, r.name, r.section))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(parse_r_ledger(&join(&rows)).is_ok());
        assert!(parse_r_ledger(&join(&rows[..27])).is_err(), "short ledger");
        let mut dup = rows.clone();
        dup[1].id = dup[0].id.clone();
        assert!(parse_r_ledger(&join(&dup)).is_err(), "duplicate id");
        let mut empty_name = rows.clone();
        empty_name[3].name = " ".to_string();
        assert!(parse_r_ledger(&join(&empty_name)).is_err());
        let malformed = rows[0].id.clone() + "\t" + &rows[0].name + "\n";
        assert!(parse_r_ledger(&malformed).is_err(), "wrong column count");
    }
}
