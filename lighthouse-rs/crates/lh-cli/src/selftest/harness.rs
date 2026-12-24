//! Selftest harness: outcome collection, fail-closed completeness finalize and rendering for
//! the two ledgers (A = 274 HOST-EXISTING rows, R = 28 L09 hardening rows).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::selftest::ledger::LedgerRow;
use crate::selftest::r_ledger::RLedgerRow;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckOutcome {
    pub id: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalRow {
    pub id: String,
    pub name: String,
    pub section: String,
    pub ok: bool,
    pub detail: String,
    /// `"A"` for the 274-row ledger, `"R"` for the 28-row L09 ledger.
    pub ledger: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finalized {
    pub rows: Vec<FinalRow>,
    pub pass: usize,
    pub fail: usize,
    /// Violation lines (duplicate / unknown check ids); empty when complete.
    pub errors: Vec<String>,
    /// True only when every ledger id was reported exactly once and no unknown id appeared.
    pub complete: bool,
    pub ledger_a_pass: usize,
    pub ledger_a_fail: usize,
    pub r_ledger_pass: usize,
    pub r_ledger_fail: usize,
}

impl Finalized {
    pub fn all_pass(&self) -> bool {
        self.complete && self.fail == 0
    }
}

/// Single-line, ≤200-character detail (newlines → spaces).
pub fn sanitize_detail(detail: &str) -> String {
    let one = detail.replace(['\r', '\n'], " ");
    let trimmed = one.trim();
    if trimmed.chars().count() > 200 {
        trimmed.chars().take(200).collect()
    } else {
        trimmed.to_string()
    }
}

fn finalize_tagged(outcomes: &[CheckOutcome], tagged: &[(LedgerRow, &'static str)]) -> Finalized {
    let mut by_id: BTreeMap<&str, Vec<&CheckOutcome>> = BTreeMap::new();
    for outcome in outcomes {
        by_id.entry(outcome.id.as_str()).or_default().push(outcome);
    }
    let known: BTreeSet<&str> = tagged.iter().map(|(row, _)| row.id.as_str()).collect();
    let mut errors: Vec<String> = Vec::new();
    let mut complete = true;
    let mut rows: Vec<FinalRow> = Vec::with_capacity(tagged.len());
    for (row, ledger) in tagged {
        let found = by_id.get(row.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
        let (ok, detail) = match found.len() {
            0 => {
                complete = false;
                (false, "missing check".to_string())
            }
            1 => (found[0].ok, sanitize_detail(&found[0].detail)),
            n => {
                complete = false;
                errors.push(format!("重复检查 ID：{}（{} 次）", row.id, n));
                (false, format!("duplicate check ({n})"))
            }
        };
        rows.push(FinalRow {
            id: row.id.clone(),
            name: row.name.clone(),
            section: row.section.clone(),
            ok,
            detail,
            ledger,
        });
    }
    for (id, list) in &by_id {
        if !known.contains(id) {
            complete = false;
            errors.push(format!("未知检查 ID：{id}（{} 次）", list.len()));
        }
    }
    let pass = rows.iter().filter(|row| row.ok).count();
    let fail = rows.len() - pass;
    let ledger_a_pass = rows
        .iter()
        .filter(|row| row.ledger == "A" && row.ok)
        .count();
    let ledger_a_fail = rows
        .iter()
        .filter(|row| row.ledger == "A" && !row.ok)
        .count();
    let r_ledger_pass = rows
        .iter()
        .filter(|row| row.ledger == "R" && row.ok)
        .count();
    let r_ledger_fail = rows
        .iter()
        .filter(|row| row.ledger == "R" && !row.ok)
        .count();
    Finalized {
        rows,
        pass,
        fail,
        errors,
        complete,
        ledger_a_pass,
        ledger_a_fail,
        r_ledger_pass,
        r_ledger_fail,
    }
}

/// Pure fail-closed finalize for the A ledger alone (kept for existing harness tests).
pub fn finalize(outcomes: &[CheckOutcome], ledger: &[LedgerRow]) -> Finalized {
    let tagged: Vec<(LedgerRow, &'static str)> =
        ledger.iter().cloned().map(|row| (row, "A")).collect();
    finalize_tagged(outcomes, &tagged)
}

/// Pure fail-closed finalize across both ledgers (A first, then R); both use the same logic.
pub fn finalize_two(
    outcomes: &[CheckOutcome],
    ledger_a: &[LedgerRow],
    r_rows: &[RLedgerRow],
) -> Finalized {
    let mut tagged: Vec<(LedgerRow, &'static str)> =
        ledger_a.iter().cloned().map(|row| (row, "A")).collect();
    for row in r_rows {
        tagged.push((
            LedgerRow {
                id: row.id.clone(),
                name: row.name.clone(),
                section: row.section.clone(),
                js_line: 0,
            },
            "R",
        ));
    }
    finalize_tagged(outcomes, &tagged)
}

/// Text rendering: section headers, PASS/FAIL lines in ledger order, error lines, per-ledger
/// summary lines, result line and the failure list (without the tmp-dir line).
pub fn render_text(finalized: &Finalized) -> String {
    let mut out = String::new();
    let mut current_section: Option<&str> = None;
    for row in &finalized.rows {
        if current_section != Some(row.section.as_str()) {
            if current_section.is_some() {
                out.push('\n');
            }
            out.push_str(&format!("== {} ==\n", row.section));
            current_section = Some(row.section.as_str());
        }
        if row.ok {
            out.push_str(&format!("PASS {} {}\n", row.id, row.name));
        } else if row.detail.is_empty() {
            out.push_str(&format!("FAIL {} {}\n", row.id, row.name));
        } else {
            out.push_str(&format!("FAIL {} {} ({})\n", row.id, row.name, row.detail));
        }
    }
    for error in &finalized.errors {
        out.push_str(&format!("错误：{error}\n"));
    }
    out.push_str(&format!(
        "账 A：PASS {} / FAIL {}\n",
        finalized.ledger_a_pass, finalized.ledger_a_fail
    ));
    out.push_str(&format!(
        "R 账：PASS {} / FAIL {}\n",
        finalized.r_ledger_pass, finalized.r_ledger_fail
    ));
    out.push_str(&format!(
        "结果：PASS {} / FAIL {}\n",
        finalized.pass, finalized.fail
    ));
    if !finalized.all_pass() {
        out.push_str("失败项：\n");
        for row in finalized.rows.iter().filter(|row| !row.ok) {
            out.push_str(&format!("- {} {}\n", row.id, row.name));
        }
    }
    out
}

pub fn json_temp(finalized: &Finalized, tmp_home: &str, kept: bool) -> Value {
    let checks: Vec<Value> = finalized
        .rows
        .iter()
        .map(|row| {
            json!({
                "id": row.id,
                "name": row.name,
                "ok": row.ok,
                "detail": row.detail.clone(),
                "ledger": row.ledger,
            })
        })
        .collect();
    json!({
        "mode": "temp",
        "pass": finalized.pass,
        "fail": finalized.fail,
        "checks": checks,
        "tmp_home": tmp_home,
        "kept": kept,
        "ledger_a": {"pass": finalized.ledger_a_pass, "fail": finalized.ledger_a_fail},
        "r_ledger": {"pass": finalized.r_ledger_pass, "fail": finalized.r_ledger_fail},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, name: &str) -> LedgerRow {
        LedgerRow {
            id: id.to_string(),
            name: name.to_string(),
            section: "sec".to_string(),
            js_line: 1,
        }
    }

    fn outcome(id: &str, ok: bool) -> CheckOutcome {
        CheckOutcome {
            id: id.to_string(),
            ok,
            detail: String::new(),
        }
    }

    #[test]
    fn missing_duplicate_and_unknown_fail_closed() {
        let ledger = vec![row("A", "a"), row("B", "b")];
        let full = finalize(&[outcome("A", true), outcome("B", true)], &ledger);
        assert!(full.all_pass());
        assert!(full.complete);
        assert_eq!((full.pass, full.fail), (2, 0));
        assert_eq!((full.ledger_a_pass, full.ledger_a_fail), (2, 0));
        assert_eq!((full.r_ledger_pass, full.r_ledger_fail), (0, 0));

        let missing = finalize(&[outcome("A", true)], &ledger);
        assert!(!missing.complete);
        assert!(!missing.all_pass());
        assert_eq!(missing.rows[1].detail, "missing check");
        assert!(!missing.rows[1].ok);

        let duplicate = finalize(
            &[outcome("A", true), outcome("A", true), outcome("B", true)],
            &ledger,
        );
        assert!(!duplicate.complete);
        assert!(!duplicate.all_pass());
        assert!(!duplicate.errors.is_empty());

        let unknown = finalize(
            &[outcome("A", true), outcome("B", true), outcome("ZZZ", true)],
            &ledger,
        );
        assert!(!unknown.complete);
        assert!(!unknown.all_pass());
        assert!(unknown.errors.iter().any(|e| e.contains("ZZZ")));
    }

    #[test]
    fn two_ledger_finalize_reports_per_ledger_counts() {
        let ledger_a = vec![row("A1", "a1"), row("A2", "a2")];
        let r_rows = vec![
            RLedgerRow {
                id: "R1".into(),
                name: "r1".into(),
                section: "R sec".into(),
            },
            RLedgerRow {
                id: "R2".into(),
                name: "r2".into(),
                section: "R sec".into(),
            },
        ];
        let full = finalize_two(
            &[
                outcome("A1", true),
                outcome("A2", true),
                outcome("R1", true),
                outcome("R2", true),
            ],
            &ledger_a,
            &r_rows,
        );
        assert!(full.all_pass());
        assert_eq!((full.pass, full.fail), (4, 0));
        assert_eq!((full.ledger_a_pass, full.ledger_a_fail), (2, 0));
        assert_eq!((full.r_ledger_pass, full.r_ledger_fail), (2, 0));
        assert_eq!(full.rows[2].ledger, "R");
        let text = render_text(&full);
        assert!(text.contains("账 A：PASS 2 / FAIL 0"));
        assert!(text.contains("R 账：PASS 2 / FAIL 0"));
        assert!(text.contains("结果：PASS 4 / FAIL 0"));
        assert!(text.contains("== R sec =="));

        let missing_r = finalize_two(
            &[
                outcome("A1", true),
                outcome("A2", true),
                outcome("R1", true),
            ],
            &ledger_a,
            &r_rows,
        );
        assert!(!missing_r.complete);
        assert!(!missing_r.all_pass());
        assert_eq!((missing_r.r_ledger_pass, missing_r.r_ledger_fail), (1, 1));
        assert_eq!(missing_r.rows[3].detail, "missing check");

        let unknown_r = finalize_two(
            &[
                outcome("A1", true),
                outcome("A2", true),
                outcome("R1", true),
                outcome("R2", true),
                outcome("R-UNKNOWN", true),
            ],
            &ledger_a,
            &r_rows,
        );
        assert!(!unknown_r.complete);
        assert!(unknown_r.errors.iter().any(|e| e.contains("R-UNKNOWN")));

        let json = json_temp(&full, "C:/tmp/x", false);
        assert_eq!(json["pass"], 4);
        assert_eq!(json["ledger_a"]["pass"], 2);
        assert_eq!(json["r_ledger"]["pass"], 2);
        assert_eq!(json["checks"][2]["ledger"], "R");
    }
}
