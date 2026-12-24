//! Library-level selftest harness tests: S1 (ledger), S10/F4 (write-fault injection),
//! S11/F5 (fail-closed finalize), F1 library-level temp-dir failure, ledger parse defects.

use std::path::PathBuf;

use lh_cli::selftest::fixture::Fault;
use lh_cli::selftest::harness::{CheckOutcome, finalize, finalize_two, json_temp, render_text};
use lh_cli::selftest::ledger::{LEDGER_COUNT, ledger, parse_ledger};
use lh_cli::selftest::r_ledger::{R_LEDGER_COUNT, parse_r_ledger, r_ledger};
use lh_cli::selftest::{Options, run_with};

#[test]
fn s1_ledger_is_274_contiguous_unique_rows() {
    let rows = ledger().expect("embedded ledger parses");
    assert_eq!(rows.len(), LEDGER_COUNT);
    assert_eq!(rows.len(), 274);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row.id, format!("HOST-EXISTING-{:03}", i + 1));
        assert!(!row.name.trim().is_empty());
        assert!(!row.section.trim().is_empty());
        assert!(row.js_line > 0);
    }
    let unique: std::collections::BTreeSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(unique.len(), 274);
    assert_eq!(rows[31].id, "HOST-EXISTING-032");
    assert_eq!(rows[31].name, "initialize 返回插件版本 2.8.0");
    assert_eq!(rows[263].id, "HOST-EXISTING-264");
    assert_eq!(
        rows[263].name,
        "HTTP500业务错误/HTTP200业务错误 不得误标 not_created"
    );
    // sections from ledger A are preserved verbatim
    assert_eq!(rows[0].section, "1. 配置与模型上限");
    assert_eq!(rows[98].section, "2.4b 子代理终止证据与残留回收");
    assert_eq!(
        rows[273].section,
        "18. API 有效模型、dry-run 预检与失败身份回滚"
    );
}

#[test]
fn s1_ledger_parse_rejects_defects() {
    let rows = ledger().expect("ledger");
    let good = rows
        .iter()
        .map(|r| format!("{}\t{}\t{}\t{}", r.id, r.name, r.section, r.js_line))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(parse_ledger(&good).is_ok());
    // 273 rows
    let short = rows[..273]
        .iter()
        .map(|r| format!("{}\t{}\t{}\t{}", r.id, r.name, r.section, r.js_line))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(parse_ledger(&short).is_err());
    // wrong order / duplicate id
    let mut bad_rows: Vec<String> = rows
        .iter()
        .map(|r| format!("{}\t{}\t{}\t{}", r.id, r.name, r.section, r.js_line))
        .collect();
    bad_rows[5] = bad_rows[4].clone();
    assert!(parse_ledger(&bad_rows.join("\n")).is_err());
    // empty name
    let mut empty_name: Vec<String> = rows
        .iter()
        .map(|r| format!("{}\t{}\t{}\t{}", r.id, r.name, r.section, r.js_line))
        .collect();
    empty_name[10] = format!(
        "HOST-EXISTING-011\t \t{}\t{}",
        rows[10].section, rows[10].js_line
    );
    assert!(parse_ledger(&empty_name.join("\n")).is_err());
}

#[test]
fn r1_r_ledger_is_28_unique_rows_and_rejects_defects() {
    let rows = r_ledger().expect("embedded R ledger parses");
    assert_eq!(rows.len(), R_LEDGER_COUNT);
    assert_eq!(rows.len(), 28);
    let unique: std::collections::BTreeSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(unique.len(), 28);
    assert_eq!(rows[0].id, "R03-P1");
    assert_eq!(rows[0].section, "R03 子代理对账加固");
    assert_eq!(rows[27].id, "MIG-P2");
    assert_eq!(rows[27].section, "STATE-v4 迁移与导出");
    for row in &rows {
        assert!(!row.id.trim().is_empty());
        assert!(!row.name.trim().is_empty());
        assert!(!row.section.trim().is_empty());
    }
    let join = |rs: &[lh_cli::selftest::r_ledger::RLedgerRow]| -> String {
        rs.iter()
            .map(|r| format!("{}\t{}\t{}", r.id, r.name, r.section))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(
        parse_r_ledger(&join(&rows[..27])).is_err(),
        "27 rows rejected"
    );
    let mut dup = rows.clone();
    dup[1].id = dup[0].id.clone();
    assert!(
        parse_r_ledger(&join(&dup)).is_err(),
        "duplicate id rejected"
    );
    let mut empty = rows.clone();
    empty[4].name.clear();
    assert!(
        parse_r_ledger(&join(&empty)).is_err(),
        "empty name rejected"
    );
    assert!(
        parse_r_ledger("R03-P1\tname-only").is_err(),
        "2 columns rejected"
    );
}

#[test]
fn r2_two_ledger_finalize_and_json_contract() {
    let a_rows = ledger().expect("A ledger");
    let r_rows = r_ledger().expect("R ledger");
    let mut outcomes: Vec<CheckOutcome> = a_rows
        .iter()
        .map(|r| CheckOutcome {
            id: r.id.clone(),
            ok: true,
            detail: String::new(),
        })
        .collect();
    outcomes.extend(r_rows.iter().map(|r| CheckOutcome {
        id: r.id.clone(),
        ok: true,
        detail: String::new(),
    }));
    let full = finalize_two(&outcomes, &a_rows, &r_rows);
    assert!(full.all_pass());
    assert!(full.complete);
    assert_eq!((full.pass, full.fail), (302, 0));
    assert_eq!((full.ledger_a_pass, full.ledger_a_fail), (274, 0));
    assert_eq!((full.r_ledger_pass, full.r_ledger_fail), (28, 0));
    let text = render_text(&full);
    assert!(text.contains("账 A：PASS 274 / FAIL 0"));
    assert!(text.contains("R 账：PASS 28 / FAIL 0"));
    assert!(text.contains("结果：PASS 302 / FAIL 0"));
    assert!(text.contains("== R03 子代理对账加固 =="));
    assert!(text.contains("== STATE-v4 迁移与导出 =="));
    let json = json_temp(&full, "C:/tmp/x", false);
    assert_eq!(json["pass"], 302);
    assert_eq!(json["fail"], 0);
    assert_eq!(json["ledger_a"]["pass"], 274);
    assert_eq!(json["ledger_a"]["fail"], 0);
    assert_eq!(json["r_ledger"]["pass"], 28);
    assert_eq!(json["r_ledger"]["fail"], 0);
    let checks = json["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 302);
    assert_eq!(checks.iter().filter(|c| c["ledger"] == "A").count(), 274);
    assert_eq!(checks.iter().filter(|c| c["ledger"] == "R").count(), 28);

    // missing R id -> fail-closed with per-ledger counts
    let missing = finalize_two(&outcomes[..301], &a_rows, &r_rows);
    assert!(!missing.complete);
    assert!(!missing.all_pass());
    assert_eq!((missing.ledger_a_pass, missing.ledger_a_fail), (274, 0));
    assert_eq!((missing.r_ledger_pass, missing.r_ledger_fail), (27, 1));
    assert_eq!((missing.pass, missing.fail), (301, 1));
    let missing_text = render_text(&missing);
    assert!(missing_text.contains("FAIL MIG-P2"));
    assert!(missing_text.contains("(missing check)"));

    // duplicate R id -> fail-closed
    let mut dup = outcomes.clone();
    dup.push(CheckOutcome {
        id: "R09-P1".to_string(),
        ok: true,
        detail: String::new(),
    });
    let dup_res = finalize_two(&dup, &a_rows, &r_rows);
    assert!(!dup_res.complete);
    assert!(!dup_res.errors.is_empty());

    // unknown R id -> fail-closed
    let mut unknown = outcomes.clone();
    unknown.push(CheckOutcome {
        id: "R99-X1".to_string(),
        ok: true,
        detail: String::new(),
    });
    let unk_res = finalize_two(&unknown, &a_rows, &r_rows);
    assert!(!unk_res.complete);
    assert!(unk_res.errors.iter().any(|e| e.contains("R99-X1")));
}

#[test]
fn s11_finalize_fail_closed_f5() {
    let rows = ledger().expect("ledger");
    let full: Vec<CheckOutcome> = rows
        .iter()
        .map(|r| CheckOutcome {
            id: r.id.clone(),
            ok: true,
            detail: String::new(),
        })
        .collect();
    let ok = finalize(&full, &rows);
    assert!(ok.all_pass());
    assert!(ok.complete);
    assert_eq!((ok.pass, ok.fail), (274, 0));

    // missing one → FAIL ... (missing check), overall fail
    let missing = finalize(&full[..273], &rows);
    assert!(!missing.complete);
    assert!(!missing.all_pass());
    assert_eq!(missing.fail, 1);
    let last = missing.rows.last().expect("last row");
    assert!(!last.ok);
    assert_eq!(last.detail, "missing check");
    let text = render_text(&missing);
    assert!(text.contains("FAIL HOST-EXISTING-274"));
    assert!(text.contains("(missing check)"));

    // duplicate one → fail-closed
    let mut dup = full.clone();
    dup.push(CheckOutcome {
        id: rows[0].id.clone(),
        ok: true,
        detail: String::new(),
    });
    let dup_res = finalize(&dup, &rows);
    assert!(!dup_res.complete);
    assert!(!dup_res.all_pass());
    assert!(!dup_res.rows[0].ok);
    assert!(!dup_res.errors.is_empty());

    // unknown id → fail-closed
    let mut unknown = full.clone();
    unknown.push(CheckOutcome {
        id: "HOST-EXISTING-999".to_string(),
        ok: true,
        detail: String::new(),
    });
    let unk_res = finalize(&unknown, &rows);
    assert!(!unk_res.complete);
    assert!(!unk_res.all_pass());
    assert!(
        unk_res
            .errors
            .iter()
            .any(|e| e.contains("HOST-EXISTING-999"))
    );
    assert_eq!(unk_res.rows.len(), 274);

    // JSON shape
    let json = json_temp(&ok, "C:/tmp/x", false);
    assert_eq!(json["mode"], "temp");
    assert_eq!(json["pass"], 274);
    assert_eq!(json["fail"], 0);
    assert_eq!(json["kept"], false);
    assert_eq!(json["checks"].as_array().map(Vec::len), Some(274));
}

#[test]
fn f4_write_fault_injection_keeps_tmp_and_reports() {
    let outcome = run_with(&Options {
        fault: Fault::WriteFailAt(0),
        ..Default::default()
    });
    assert_ne!(outcome.exit_code, 0);
    let combined = format!("{}{}", outcome.stdout, outcome.stderr);
    assert!(combined.contains("夹具写入失败"), "output={combined}");
    assert!(combined.contains("写入"), "output={combined}");
    assert!(!combined.contains("panicked at"), "output={combined}");
    let keep_line = combined
        .lines()
        .find_map(|line| line.strip_prefix("临时目录保留："))
        .map(str::trim)
        .map(str::to_string);
    let kept = keep_line.expect("kept tmp line");
    let path = PathBuf::from(&kept);
    assert!(path.exists(), "kept dir should exist: {kept}");
    let _ = std::fs::remove_dir_all(&path);

    // also fail mid-fixture (n = 3)
    let outcome2 = run_with(&Options {
        fault: Fault::WriteFailAt(3),
        ..Default::default()
    });
    assert_ne!(outcome2.exit_code, 0);
    let combined2 = format!("{}{}", outcome2.stdout, outcome2.stderr);
    assert!(combined2.contains("夹具写入失败"), "output={combined2}");
    if let Some(kept2) = combined2
        .lines()
        .find_map(|line| line.strip_prefix("临时目录保留："))
        .map(str::trim)
    {
        let _ = std::fs::remove_dir_all(kept2);
    }
}

#[test]
fn f1_library_temp_root_unusable_reports_without_panic() {
    let blocker = std::env::temp_dir().join(format!(
        "lh-l08-f1-blocker-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&blocker, b"not a directory").expect("write blocker");
    let outcome = run_with(&Options {
        temp_root: Some(blocker.clone()),
        ..Default::default()
    });
    let _ = std::fs::remove_file(&blocker);
    assert_eq!(outcome.exit_code, 1);
    assert!(
        outcome.stderr.contains("无法创建临时目录"),
        "stderr={}",
        outcome.stderr
    );
    assert!(!outcome.stderr.contains("panicked at"));
}
