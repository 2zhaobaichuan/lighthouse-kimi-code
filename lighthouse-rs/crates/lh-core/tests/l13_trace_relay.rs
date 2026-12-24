mod l13_support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use l13_support::*;
use serde_json::{Value, json};

use lh_core::time_util::iso8601_utc_ms;
use lh_core::trace::common::{parse_epoch_or_date_str, parse_time_value_ms};

static SHORT_N: AtomicU64 = AtomicU64::new(0);

struct ShortDir {
    path: PathBuf,
}

impl ShortDir {
    fn new() -> Self {
        let n = SHORT_N.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let drive = &env!("CARGO_MANIFEST_DIR")[..1];
        let name = format!("rt{}_{}_{}", std::process::id() % 1000, n, nanos % 1000);
        let path = PathBuf::from(format!("{drive}:\\{name}"));
        std::fs::create_dir_all(&path).expect("create short root dir");
        Self { path }
    }
}

impl Drop for ShortDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn set_mtime_ms(path: &Path, epoch_ms: i64) {
    let dur = Duration::from_millis(epoch_ms.unsigned_abs());
    let t = if epoch_ms >= 0 {
        UNIX_EPOCH + dur
    } else {
        UNIX_EPOCH - dur
    };
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open to set mtime");
    f.set_modified(t).expect("set mtime");
}

fn setup_relay_goal(tmp_root: &Path, goal_id: &str, proj_rel: &str) -> (String, lh_core::Paths) {
    let proj = tmp_root.join(proj_rel);
    write_text(&proj.join(".lighthouse/enabled"), "");
    let pr_str = proj.to_string_lossy().to_string();
    let paths = lh_core::Paths::new(tmp_root);
    make_state_with_goals(
        &paths,
        json!({ goal_id: {"id": goal_id, "project_root": pr_str} }),
    );
    (pr_str, paths)
}

fn sorted_expected_paths(proj: &Path, since_ms: Option<i64>) -> Vec<String> {
    let mut rows: Vec<(i64, String)> = Vec::new();
    let mut consider = |p: PathBuf| {
        if let Ok(m) = std::fs::metadata(&p)
            && m.is_file()
        {
            let mt = lh_core::time_util::file_mtime_ms(&m).unwrap_or(0);
            if since_ms.is_none_or(|s| mt >= s) {
                rows.push((mt, p.to_string_lossy().to_string()));
            }
        }
    };
    consider(proj.join(lh_core::HANDOFF_FILENAME));
    consider(proj.join(lh_core::HISTORY_LOG_FILENAME));
    let rdir = proj.join(".lighthouse").join("relay");
    if let Ok(rd) = std::fs::read_dir(&rdir) {
        for e in rd {
            let p = e.unwrap().path();
            if p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            {
                consider(p);
            }
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    rows.into_iter().map(|(_, p)| p).collect()
}

fn collect_relay_all(paths: &lh_core::Paths, goal_id: &str, extra: &Value) -> (Vec<Value>, usize) {
    let mut items_all = Vec::new();
    let mut cursor: Option<Value> = None;
    let mut page_count = 0usize;
    loop {
        let mut args = extra.clone();
        args["goal_id"] = json!(goal_id);
        if let Some(c) = &cursor {
            args["cursor"] = c.clone();
        } else if let Some(obj) = args.as_object_mut() {
            obj.remove("cursor");
        }
        let v = call_dispatch(paths, "trace_relay", &args);
        assert_eq!(v["ok"], json!(true), "relay page ok: {v}");
        let applied_mi = v["applied_max_items"].as_u64().unwrap() as usize;
        let page_items = v["items"].as_array().unwrap();
        assert!(
            page_items.len() <= applied_mi,
            "page items <= applied_max_items"
        );
        assert_eq!(
            v["truncated"].as_bool().unwrap(),
            v["next_cursor"].is_string()
        );
        for it in page_items {
            items_all.push(it.clone());
        }
        page_count += 1;
        match v["next_cursor"].as_str() {
            Some(cs) if page_count < 500 => cursor = Some(json!(cs)),
            _ => break,
        }
    }
    assert!(page_count < 500);
    (items_all, page_count)
}

#[test]
fn l13_rly_01_three_sources_no_recursion_and_counts() {
    let tmp = TempDir::new("rly01");
    let (pr_str, paths) = setup_relay_goal(tmp.path(), "goal_rly1", "proj");
    let proj = PathBuf::from(&pr_str);

    let handoff = proj.join(lh_core::HANDOFF_FILENAME);
    write_text(
        &handoff,
        "【灯塔协议】交接提示词\n目标ID：goal_rly1\n内容：交接待办\n",
    );

    let rdir = proj.join(".lighthouse").join("relay");
    write_text(&rdir.join("a.md"), "目标ID：goal_other_a\n记录 A 内容\n");
    write_text(&rdir.join("b.MD"), "目标ID: goal_other_b\n记录 B 内容\n");
    write_text(&rdir.join("notes.txt"), "不是 md 文件，不应收入\n");
    write_text(
        &rdir.join("sub").join("decoy.md"),
        "目标ID：goal_decoy\n子目录诱饵不应递归\n",
    );

    let history = proj.join(lh_core::HISTORY_LOG_FILENAME);
    write_text(&history, "# 历史日志\n\n目标ID：hist_line_not_declared\n");

    // Make mtimes deterministic and distinct.
    let base = 1_780_000_000_000i64;
    set_mtime_ms(&history, base);
    set_mtime_ms(&rdir.join("a.md"), base + 3000);
    set_mtime_ms(&rdir.join("b.MD"), base + 2000);
    set_mtime_ms(&handoff, base + 1000);

    let v_default = call_dispatch(&paths, "trace_relay", &json!({"goal_id": "goal_rly1"}));
    assert_eq!(v_default["found"], json!(true));
    assert_eq!(v_default["total"], json!(4));
    assert_eq!(
        v_default["source_counts"],
        json!({"handoff_prompt": 1, "relay_record": 2, "history_log": 1})
    );
    assert_eq!(v_default["directory_capped"], json!(false));

    let (all_items, pages) = collect_relay_all(
        &paths,
        "goal_rly1",
        &json!({"max_items": 2, "max_chars": 2000}),
    );
    assert!(pages >= 2);
    assert_eq!(all_items.len(), 4);
    assert_eq!(all_items.len() as u64, v_default["total"].as_u64().unwrap());
    let sc = &v_default["source_counts"];
    let sum = sc["handoff_prompt"].as_u64().unwrap()
        + sc["relay_record"].as_u64().unwrap()
        + sc["history_log"].as_u64().unwrap();
    assert_eq!(sum, v_default["total"].as_u64().unwrap());

    let expected_order = sorted_expected_paths(&proj, None);
    let got_paths: Vec<String> = all_items
        .iter()
        .map(|it| it["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        got_paths, expected_order,
        "sorted (mtime DESC, path ASC) full order"
    );

    for it in &all_items {
        let p = it["path"].as_str().unwrap();
        assert!(p.starts_with(&pr_str), "path under project root: {p}");
        assert!(!p.contains("decoy.md"));
        assert!(!p.ends_with("notes.txt"));
        assert!(Path::new(p).is_file(), "path exists on disk");
        assert_eq!(it["evidence"], json!(format!("{p}:1")));
        assert!(it["size"].is_u64());
        assert!(it["mtime_ms"].is_i64());
        let sk = it["source_kind"].as_str().unwrap();
        match sk {
            "relay_record" => {
                assert_eq!(it["audit_only"], json!(true));
                assert!(it["goal_id"].is_string());
            }
            "handoff_prompt" => {
                assert_eq!(it["audit_only"], json!(false));
                assert_eq!(it["goal_id"], json!("goal_rly1"));
            }
            "history_log" => {
                assert_eq!(it["audit_only"], json!(false));
                assert_eq!(it["goal_id"], Value::Null);
            }
            other => panic!("unexpected source_kind {other}"),
        }
        assert!(it["excerpt_chars"].as_u64().unwrap() <= 2000);
        assert_eq!(
            it["excerpt_chars"].as_u64().unwrap(),
            it["excerpt"].as_str().unwrap().chars().count() as u64
        );
        assert!(it["excerpt_truncated"].is_boolean());
    }
    // goal_id from declared line surfaced, not used to drop project-level files.
    let r_a = all_items
        .iter()
        .find(|it| {
            it["source_kind"] == json!("relay_record")
                && it["path"].as_str().unwrap().ends_with("a.md")
        })
        .unwrap();
    assert_eq!(r_a["goal_id"], json!("goal_other_a"));

    // >5MB single relay file bounded prefix read.
    let big_file = rdir.join("huge.md");
    let big_content = format!("目标ID：goal_bigrelay\n{}\n", "甲B".repeat(3 * 1024 * 1024));
    write_text(&big_file, &big_content);
    assert!(std::fs::metadata(&big_file).unwrap().len() > 5 * 1024 * 1024);
    let before_big = snapshot_tree(tmp.path());
    let t0 = std::time::Instant::now();
    let v_big = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_rly1", "max_items": 5, "max_chars": 20000}),
    );
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(elapsed_ms < 30_000, "bounded read elapsed_ms={elapsed_ms}");
    assert_eq!(snapshot_tree(tmp.path()), before_big);
    let big_item = v_big["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["path"].as_str().unwrap().ends_with("huge.md"))
        .unwrap();
    assert_eq!(big_item["excerpt_chars"], json!(2000));
    assert_eq!(big_item["excerpt_truncated"], json!(true));
    assert!(
        big_item["excerpt"]
            .as_str()
            .unwrap()
            .starts_with("目标ID：goal_bigrelay")
    );
    assert_eq!(
        big_item["size"],
        json!(std::fs::metadata(&big_file).unwrap().len())
    );
    assert_eq!(big_item["goal_id"], json!("goal_bigrelay"));
}

#[test]
fn l13_rly_02_max_items_defaults_clamps_and_path_order() {
    let sd = ShortDir::new();
    let (pr_str, paths) = setup_relay_goal(&sd.path, "goal_rly2", "p");
    let proj = PathBuf::from(&pr_str);
    let rdir = proj.join(".lighthouse").join("relay");
    std::fs::create_dir_all(&rdir).unwrap();

    let base_mt = 1_780_000_000_000i64;
    for i in 0..235usize {
        let name = format!("{i:x}.md");
        let p = rdir.join(&name);
        // Empty excerpt (0-byte files) so 50 items fit in 20,000 pretty chars and max_items is the binding cap.
        write_text(&p, "");
        set_mtime_ms(&p, base_mt + (235 - i) as i64 * 1000);
    }

    // Default max_items=50 reported on every page; returned items <= applied_max_items (char budget also applies).
    let v_def = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_rly2", "max_chars": 20000}),
    );
    assert_eq!(v_def["applied_max_items"], json!(50));
    assert_eq!(v_def["max_items_clamped"], json!(false));
    assert_eq!(v_def["applied_max_chars"], json!(20000));
    let def_len = v_def["items"].as_array().unwrap().len();
    assert!(
        (1..=50).contains(&def_len),
        "default max_items caps at 50, got {def_len}"
    );
    assert!(v_def["total"].as_u64().unwrap() >= 230);
    assert_eq!(v_def["truncated"], json!(true));
    assert!(v_def["next_cursor"].is_string());

    // Default max_chars=8000 still reports applied_max_items=50 and stays bounded.
    let v_def_mc = call_dispatch(&paths, "trace_relay", &json!({"goal_id": "goal_rly2"}));
    assert_eq!(v_def_mc["applied_max_items"], json!(50));
    assert_eq!(v_def_mc["max_items_clamped"], json!(false));
    assert_eq!(v_def_mc["applied_max_chars"], json!(8000));
    assert!(v_def_mc["items"].as_array().unwrap().len() <= 50);
    assert!(pretty_len(&v_def_mc) <= 20000);

    // max_items:500 clamped to 200; page items bounded by both max_items<=200 and 20,000 char cap.
    let v_500 = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_rly2", "max_items": 500, "max_chars": 20000}),
    );
    assert_eq!(v_500["applied_max_items"], json!(200));
    assert_eq!(v_500["max_items_clamped"], json!(true));
    assert!(v_500["items"].as_array().unwrap().len() <= 200);
    assert!(!v_500["items"].as_array().unwrap().is_empty());
    assert_eq!(v_500["truncated"], json!(true));

    // Exact max_items binding proof for K=10 where 10 items always fit in 20,000 chars.
    let v_10 = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_rly2", "max_items": 10, "max_chars": 20000}),
    );
    assert_eq!(v_10["items"].as_array().unwrap().len(), 10);
    assert_eq!(v_10["applied_max_items"], json!(10));
    assert_eq!(v_10["max_items_clamped"], json!(false));

    // max_items:0 clamps to 1.
    let v_0 = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_rly2", "max_items": 0, "max_chars": 20000}),
    );
    assert_eq!(v_0["applied_max_items"], json!(1));
    assert_eq!(v_0["max_items_clamped"], json!(true));
    assert_eq!(v_0["items"].as_array().unwrap().len(), 1);

    // Exact max_items binding for K=3 as well.
    let v_3 = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_rly2", "max_items": 3, "max_chars": 20000}),
    );
    assert_eq!(v_3["items"].as_array().unwrap().len(), 3);

    // max_items=500 -> applied 200 while filtered total==50: applied/capped fields reported honestly, page bounded.
    let (pr50, _) = setup_relay_goal(&sd.path, "goal_50", "p50");
    let p50 = PathBuf::from(&pr50);
    let r50 = p50.join(".lighthouse").join("relay");
    std::fs::create_dir_all(&r50).unwrap();
    for i in 0..50usize {
        write_text(&r50.join(format!("{i:x}.md")), "");
    }
    make_state_with_goals(
        &paths,
        json!({
            "goal_rly2": {"id": "goal_rly2", "project_root": sd.path.join("p").to_string_lossy().to_string()},
            "goal_50": {"id": "goal_50", "project_root": pr50}
        }),
    );
    let v_50total = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_50", "max_items": 500, "max_chars": 20000}),
    );
    assert_eq!(v_50total["total"], json!(50));
    assert_eq!(v_50total["applied_max_items"], json!(200));
    assert_eq!(v_50total["max_items_clamped"], json!(true));
    assert!(v_50total["items"].as_array().unwrap().len() <= 50);
    assert_eq!(
        v_50total["truncated"].as_bool().unwrap(),
        v_50total["next_cursor"].is_string()
    );

    // Multi-page path sequence equals one-shot ordered list (exact, no dup, no miss).
    let expected_paths = sorted_expected_paths(&proj, None);
    assert!(expected_paths.len() >= 230);
    for extra in [
        json!({"max_items": 7, "max_chars": 2000}),
        json!({"max_items": 500, "max_chars": 20000}),
        json!({"max_items": 200, "max_chars": 8000}),
    ] {
        let (items_all, pages) = collect_relay_all(&paths, "goal_rly2", &extra);
        assert!(pages > 1);
        let got: Vec<String> = items_all
            .iter()
            .map(|it| it["path"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            got, expected_paths,
            "relay full ordered path sequence for {extra}"
        );
    }
}

#[test]
fn l13_rly_03_since_formats_boundaries_roundtrip_and_invalid() {
    // Direct parser roundtrip for >=20 known epoch ms values.
    let epochs: Vec<i64> = vec![
        0,
        1,
        999,
        1000,
        -1,
        -999,
        -1000,
        86_399_999,
        86_400_000,
        -86_400_001,
        1_709_164_800_000,
        1_709_164_800_001,
        1_709_251_199_999,
        1_709_251_200_000,
        1_797_877_943_000,
        1_797_877_943_395,
        1_797_883_670_714,
        1_700_000_000_123,
        951_782_400_000,
        2_208_988_800_000,
        4_102_444_800_123,
        -2_208_988_800_001,
        12_345_678_901_234,
        -12_345_678_901_234,
    ];
    assert!(epochs.len() >= 20);
    for ms in &epochs {
        let iso = iso8601_utc_ms(*ms);
        assert!(iso.ends_with('Z'), "iso format ends Z: {iso}");
        assert_eq!(
            parse_epoch_or_date_str(&iso),
            Some(*ms),
            "roundtrip ms={ms} iso={iso}"
        );
        assert_eq!(parse_time_value_ms(&json!(iso)), Some(*ms));
        assert_eq!(parse_time_value_ms(&json!(*ms)), Some(*ms));
        assert_eq!(parse_time_value_ms(&json!(ms.to_string())), Some(*ms));
    }

    assert_eq!(
        parse_epoch_or_date_str("2024-02-29"),
        Some(1_709_164_800_000)
    );
    assert_eq!(
        parse_epoch_or_date_str("2024-02-29T00:00:00Z"),
        Some(1_709_164_800_000)
    );
    assert_eq!(
        parse_epoch_or_date_str("2026-12-21T18:32:23Z"),
        Some(1_797_877_943_000)
    );
    assert_eq!(
        parse_epoch_or_date_str("2026-12-21T18:32:23.395Z"),
        Some(1_797_877_943_395)
    );
    assert_eq!(
        parse_epoch_or_date_str("2026-12-21T18:32:23.4Z"),
        Some(1_797_877_943_400)
    );
    assert_eq!(
        parse_epoch_or_date_str("2026-12-21T18:32:23.42Z"),
        Some(1_797_877_943_420)
    );

    for bad_str in [
        "昨天",
        "2026-02-30",
        "2023-02-29",
        "2024-02-30",
        "2026-13-01",
        "2026-00-01",
        "2026-01-00",
        "2026-01-32",
        "2026-1-01",
        "26-01-01",
        "2026/01/01",
        "2026-12-21T25:00:00Z",
        "2026-12-21T23:60:00Z",
        "2026-12-21T23:59:60Z",
        "2026-12-21T18:32:23",
        "2026-12-21T18:32:23.1234Z",
        "2026-12-21T18:32:23.Z",
        "2026-12-21T18:32:23+08:00",
        "",
        "   ",
    ] {
        assert_eq!(
            parse_epoch_or_date_str(bad_str),
            None,
            "must reject bad date string {bad_str:?}"
        );
    }

    let tmp = TempDir::new("rly03");
    let (pr_str, paths) = setup_relay_goal(tmp.path(), "goal_since", "proj");
    let proj = PathBuf::from(&pr_str);
    let rdir = proj.join(".lighthouse").join("relay");
    std::fs::create_dir_all(&rdir).unwrap();

    // t0 = 2024-02-29T00:00:00.000Z = 1709164800000 ms (leap day boundary).
    let t0 = 1_709_164_800_000i64;
    let f_before = rdir.join("before.md");
    let f_exact = rdir.join("exact.md");
    let f_after = rdir.join("after.md");
    write_text(&f_before, "before\n");
    write_text(&f_exact, "exact\n");
    write_text(&f_after, "after\n");
    set_mtime_ms(&f_before, t0 - 1);
    set_mtime_ms(&f_exact, t0);
    set_mtime_ms(&f_after, t0 + 1000);

    // 1. number since (closed >=)
    let v_num = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_since", "since": t0, "max_items": 50}),
    );
    assert_eq!(v_num["total"], json!(2));
    for it in v_num["items"].as_array().unwrap() {
        assert!(it["mtime_ms"].as_i64().unwrap() >= t0);
    }
    let paths_num: Vec<String> = v_num["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].as_str().unwrap().to_string())
        .collect();
    assert!(paths_num.contains(&f_exact.to_string_lossy().to_string()));
    assert!(paths_num.contains(&f_after.to_string_lossy().to_string()));
    assert!(!paths_num.contains(&f_before.to_string_lossy().to_string()));

    // 2. YYYY-MM-DD string
    let v_day = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_since", "since": "2024-02-29"}),
    );
    assert_eq!(v_day["total"], v_num["total"]);

    // 3. YYYY-MM-DDTHH:MM:SSZ
    let v_sec = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_since", "since": "2024-02-29T00:00:00Z"}),
    );
    assert_eq!(v_sec["total"], v_num["total"]);

    // 4. YYYY-MM-DDTHH:MM:SS.sssZ
    let v_ms = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_since", "since": "2024-02-29T00:00:00.000Z"}),
    );
    assert_eq!(v_ms["total"], v_num["total"]);

    // Boundary strict lower bound t0+1000 excludes exact t0 file.
    let v_b2 = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_since", "since": "2024-02-29T00:00:01.000Z"}),
    );
    assert_eq!(v_b2["total"], json!(1));
    assert_eq!(
        v_b2["items"][0]["path"],
        json!(f_after.to_string_lossy().to_string())
    );

    // Negative number string since
    let v_neg = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_since", "since": "-1000"}),
    );
    assert_eq!(v_neg["total"], json!(3));

    for bad in [
        json!("昨天"),
        json!(true),
        json!([1]),
        json!("2026-02-30"),
        json!({"a":1}),
        json!(""),
    ] {
        let v = call_dispatch(
            &paths,
            "trace_relay",
            &json!({"goal_id": "goal_since", "since": bad}),
        );
        assert_eq!(v["ok"], json!(false), "bad since must fail: {bad}");
        assert!(v["rejected_reason"].as_str().unwrap().contains("since"));
        assert_eq!(v["items"], json!([]));
    }

    let v_unknown_goal = call_dispatch(
        &paths,
        "trace_relay",
        &json!({"goal_id": "goal_not_in_goals", "since": t0}),
    );
    assert_eq!(v_unknown_goal["ok"], json!(true));
    assert_eq!(v_unknown_goal["found"], json!(false));
    assert_eq!(v_unknown_goal["total"], json!(0));
    assert_eq!(v_unknown_goal["items"], json!([]));
    assert_eq!(
        v_unknown_goal["source_counts"],
        json!({"handoff_prompt": 0, "relay_record": 0, "history_log": 0})
    );
    assert_same_keys(&v_num, &v_unknown_goal);

    // goal missing project_root -> ok:false mentioning project_root and goal.
    make_state_with_goals(
        &paths,
        json!({
            "goal_since": {"id": "goal_since", "project_root": pr_str},
            "goal_nopr": {"id": "goal_nopr", "archive_path": pr_str}
        }),
    );
    let v_nopr = call_dispatch(&paths, "trace_relay", &json!({"goal_id": "goal_nopr"}));
    assert_eq!(v_nopr["ok"], json!(false));
    assert!(
        v_nopr["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("project_root")
    );
}

#[test]
fn l13_rly_02_small_max_chars_default_max_items_path_no_dup_no_miss() {
    let tmp = TempDir::new("rly-small-mc");
    let (pr_str, paths) = setup_relay_goal(tmp.path(), "goal_rly_small_mc", "p");
    let proj = PathBuf::from(&pr_str);
    let rdir = proj.join(".lighthouse").join("relay");
    std::fs::create_dir_all(&rdir).unwrap();
    let base_mt = 1_780_000_000_000i64;
    for i in 0..45usize {
        let p = rdir.join(format!("rec_{i:03}.md"));
        let body_len = match i % 5 {
            0 => 0usize,
            1 => 60,
            2 => 240,
            3 => 500,
            _ => 1200,
        };
        write_text(
            &p,
            &format!(
                "目标ID：goal_rly_small_mc\n第{i}条{}\n",
                "片段内容xyz中文".repeat(body_len / 6 + 1)
            ),
        );
        set_mtime_ms(&p, base_mt + (45 - i) as i64 * 1000);
    }
    let expected_paths = sorted_expected_paths(&proj, None);
    assert_eq!(expected_paths.len(), 45);

    for mc in [150u64, 1200, 1] {
        let mut items_all: Vec<Value> = Vec::new();
        let mut cursor: Option<Value> = None;
        let mut pages = 0usize;
        loop {
            let mut args = json!({"goal_id": "goal_rly_small_mc", "max_chars": mc});
            if let Some(c) = &cursor {
                args["cursor"] = c.clone();
            }
            let v = call_dispatch(&paths, "trace_relay", &args);
            assert_eq!(v["ok"], json!(true));
            assert_eq!(v["applied_max_chars"], json!(mc));
            assert_eq!(
                v["applied_max_items"],
                json!(50),
                "default max_items stays 50"
            );
            assert!(pretty_len(&v) <= 20000);
            let arr = v["items"].as_array().unwrap();
            assert!(!arr.is_empty(), "non-empty items page when more");
            assert!(arr.len() <= 50);
            let ex_sum: usize = arr
                .iter()
                .map(|it| {
                    let s = it["excerpt"].as_str().unwrap();
                    assert_eq!(
                        it["excerpt_chars"].as_u64().unwrap() as usize,
                        s.chars().count()
                    );
                    assert!(it.get("path_truncated").is_none());
                    s.chars().count()
                })
                .sum();
            assert!(
                ex_sum <= mc as usize,
                "mc={mc} page {pages} ex_sum={ex_sum}"
            );
            for it in arr {
                assert!(it.get("path_truncated").is_none());
                let expected_p = &expected_paths[items_all.len()];
                assert_eq!(
                    it["path"],
                    json!(expected_p),
                    "item full path exact at position"
                );
                items_all.push(it.clone());
            }
            pages += 1;
            match v["next_cursor"].as_str() {
                Some(cs) => cursor = Some(json!(cs)),
                None => break,
            }
            assert!(pages < 1000, "pagination converges");
        }
        assert!(pages > 1, "mc={mc} multi-page: {pages}");
        let got: Vec<String> = items_all
            .iter()
            .map(|it| it["path"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(got, expected_paths, "mc={mc} full path seq no dup no miss");
        assert_eq!(items_all.len() as u64, 45);
    }
}

#[test]
fn l13_rly_02_directory_capped_exact_10000_boundary() {
    let t0 = std::time::Instant::now();
    let tmp = ShortDir::new();
    let goal_id = "goal_rly_cap_exact";
    let (pr_str, paths) = setup_relay_goal(&tmp.path, goal_id, "p");
    let proj = PathBuf::from(&pr_str);
    assert!(!proj.join(lh_core::HANDOFF_FILENAME).exists());
    assert!(!proj.join(lh_core::HISTORY_LOG_FILENAME).exists());

    let rdir = proj.join(".lighthouse").join("relay");
    std::fs::create_dir_all(&rdir).expect("create relay dir");
    for i in 0..10_000usize {
        std::fs::File::create(rdir.join(format!("f{i:05}.md"))).expect("create empty md");
    }
    assert_eq!(std::fs::read_dir(&rdir).unwrap().count(), 10_000);

    let args = json!({"goal_id": goal_id, "max_items": 1, "max_chars": 2000});
    let t_call1 = std::time::Instant::now();
    let v1 = call_dispatch(&paths, "trace_relay", &args);
    let call1_ms = t_call1.elapsed().as_millis();
    assert_eq!(v1["ok"], json!(true));
    assert_eq!(v1["source_counts"]["relay_record"], json!(10000));
    assert_eq!(v1["source_counts"]["handoff_prompt"], json!(0));
    assert_eq!(v1["source_counts"]["history_log"], json!(0));
    assert_eq!(v1["total"], json!(10000));
    assert_eq!(v1["directory_capped"], json!(false));
    assert_eq!(v1["items"].as_array().unwrap().len(), 1);

    std::fs::File::create(rdir.join("f10000.md")).expect("create 10001st md");
    assert_eq!(std::fs::read_dir(&rdir).unwrap().count(), 10_001);

    let t_call2 = std::time::Instant::now();
    let v2 = call_dispatch(&paths, "trace_relay", &args);
    let call2_ms = t_call2.elapsed().as_millis();
    assert_eq!(v2["ok"], json!(true));
    assert_eq!(v2["source_counts"]["relay_record"], json!(10000));
    assert_eq!(v2["source_counts"]["handoff_prompt"], json!(0));
    assert_eq!(v2["source_counts"]["history_log"], json!(0));
    assert_eq!(v2["total"], json!(10000));
    assert_eq!(v2["directory_capped"], json!(true));
    assert_eq!(v2["items"].as_array().unwrap().len(), 1);

    let work_elapsed_ms = t0.elapsed().as_millis();
    println!(
        "F3_BOUNDARY files1=10000 relay_record1={} total1={} capped1={} call1_ms={} files2=10001 relay_record2={} total2={} capped2={} call2_ms={} work_elapsed_ms={}",
        v1["source_counts"]["relay_record"],
        v1["total"],
        v1["directory_capped"],
        call1_ms,
        v2["source_counts"]["relay_record"],
        v2["total"],
        v2["directory_capped"],
        call2_ms,
        work_elapsed_ms
    );
}
