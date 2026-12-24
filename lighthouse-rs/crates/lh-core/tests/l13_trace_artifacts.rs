mod l13_support;

use std::path::Path;

use l13_support::*;
use serde_json::{Value, json};

use lh_core::time_util::file_mtime_ms;

#[test]
fn l13_art_01_files_dirs_binary_sha256_and_found_rules() {
    let tmp = TempDir::new("art01");
    let paths = tmp.paths();
    let text_p = tmp.path().join("note_文本.txt");
    write_text(&text_p, "你好，落盘产物核验！\n第二行\n");
    let bin_p = tmp.path().join("bin.dat");
    let bin_bytes: Vec<u8> = (0u16..2048).map(|i| (i % 256) as u8).collect();
    write_bytes(&bin_p, &bin_bytes);
    let dir_p = tmp.path().join("subdir_产物");
    std::fs::create_dir_all(&dir_p).unwrap();
    let missing_p = tmp.path().join("never_created_file.txt");
    assert!(!missing_p.exists());

    let p_str = text_p.to_string_lossy().to_string();
    let b_str = bin_p.to_string_lossy().to_string();
    let d_str = dir_p.to_string_lossy().to_string();
    let m_str = missing_p.to_string_lossy().to_string();
    let all4 = vec![json!(p_str), json!(b_str), json!(d_str), json!(m_str)];

    // Default with_sha256 omitted (false).
    let v_def = call_dispatch(&paths, "trace_artifacts", &json!({"paths": all4}));
    assert_eq!(v_def["ok"], json!(true));
    assert_eq!(v_def["executed"], json!(true));
    assert_eq!(v_def["found"], json!(true));
    assert_eq!(v_def["covers"], json!(["artifacts"]));
    assert_eq!(v_def["total"], json!(4));
    assert_eq!(v_def["total_existing"], json!(3));

    let v_sha = call_dispatch(
        &paths,
        "trace_artifacts",
        &json!({"paths": all4, "with_sha256": true}),
    );
    assert_eq!(v_sha["total"], json!(4));
    assert_eq!(v_sha["total_existing"], json!(3));
    assert_eq!(v_sha["found"], json!(true));
    assert_eq!(v_sha["note"], Value::Null);

    let items_def = v_def["items"].as_array().unwrap();
    let items_sha = v_sha["items"].as_array().unwrap();
    assert_eq!(items_def.len(), 4);
    for (i, it) in items_sha.iter().enumerate() {
        let it_def = &items_def[i];
        let p = it["path"].as_str().unwrap();
        let meta = std::fs::metadata(p).ok();
        assert_eq!(it["evidence"], json!(format!("$.items[{i}]")));
        assert_eq!(v_sha["evidence"][i], json!(format!("$.items[{i}]")));
        assert_eq!(it["found"], it["exists"]);
        if let Some(m) = meta.as_ref() {
            assert_eq!(it["exists"], json!(true));
            assert_eq!(it["is_file"], json!(m.is_file()));
            assert_eq!(it["is_dir"], json!(m.is_dir()));
            let expected_size = if m.is_file() {
                json!(m.len())
            } else {
                Value::Null
            };
            assert_eq!(it["size"], expected_size);
            assert_eq!(it["mtime"], json!(file_mtime_ms(m)));
            assert_eq!(it_def["mtime"], it["mtime"]);
            assert_eq!(it_def["size"], expected_size);
        } else {
            assert_eq!(it["exists"], json!(false));
            assert_eq!(it["found"], json!(false));
            assert_eq!(it["is_file"], json!(false));
            assert_eq!(it["is_dir"], json!(false));
            assert_eq!(it["size"], Value::Null);
            assert_eq!(it["mtime"], Value::Null);
        }

        // sha256 rules: false -> null; true -> independent hash or null for non-file.
        assert_eq!(it_def["sha256"], Value::Null);
        assert_eq!(it_def["sha256_stable"], Value::Null);
        if meta.as_ref().is_some_and(|m| m.is_file()) {
            let bytes = std::fs::read(p).unwrap();
            assert_eq!(it["sha256"], json!(sha256_bytes_hex(&bytes)));
            assert_eq!(it["sha256_stable"], json!(true));
            assert_eq!(it["sha256"].as_str().unwrap().len(), 64);
        } else {
            assert_eq!(it["sha256"], Value::Null);
        }
    }
    // Specific binary sha256 check.
    assert_eq!(items_sha[1]["sha256"], json!(sha256_bytes_hex(&bin_bytes)));
    assert_eq!(items_sha[2]["exists"], json!(true));
    assert_eq!(items_sha[2]["is_dir"], json!(true));
    assert_eq!(items_sha[3]["exists"], json!(false));
    assert_eq!(items_sha[3]["sha256"], Value::Null);
    assert_eq!(items_sha[3]["sha256_stable"], Value::Null);

    // Top-level found = total_existing > 0; all missing -> found:false with non-empty items!
    let only_missing =
        json!({"paths": [m_str, tmp.str_path("missing_two.txt")], "with_sha256": true});
    let v_miss = call_dispatch(&paths, "trace_artifacts", &only_missing);
    assert_eq!(v_miss["ok"], json!(true));
    assert_eq!(v_miss["executed"], json!(true));
    assert_eq!(v_miss["found"], json!(false));
    assert_eq!(v_miss["total"], json!(2));
    assert_eq!(v_miss["total_existing"], json!(0));
    assert_eq!(v_miss["items"].as_array().unwrap().len(), 2);
    assert_eq!(v_miss["note"], json!(lh_core::trace::TRACE_NOT_FOUND_NOTE));
    assert_eq!(v_miss["next_cursor"], Value::Null);
    assert_eq!(v_miss["truncated"], json!(false));
    assert_found_false_clean_strict(&v_miss);
    assert_same_keys(&v_sha, &v_miss);
    assert_same_keys(&v_def, &v_miss);

    // Empty paths:[] valid call.
    let v_empty = call_dispatch(&paths, "trace_artifacts", &json!({"paths": []}));
    assert_eq!(v_empty["ok"], json!(true));
    assert_eq!(v_empty["executed"], json!(true));
    assert_eq!(v_empty["found"], json!(false));
    assert_eq!(v_empty["total"], json!(0));
    assert_eq!(v_empty["total_existing"], json!(0));
    assert_eq!(v_empty["items"], json!([]));
    assert_eq!(v_empty["truncated"], json!(false));
    assert_eq!(v_empty["next_cursor"], Value::Null);
    assert_eq!(v_empty["evidence"], json!([]));
    assert_same_keys(&v_def, &v_empty);
}

#[test]
fn l13_art_02_over_200_and_invalid_paths_rejected_unexecuted() {
    let tmp = TempDir::new("art02");
    let paths = tmp.paths();

    let mut real_paths = Vec::new();
    for i in 0..200usize {
        let p = tmp.path().join(format!("real_{i}.txt"));
        write_text(&p, &format!("content {i}"));
        real_paths.push(json!(p.to_string_lossy().to_string()));
    }
    for n in [201usize, 250] {
        let mut arr = real_paths.clone();
        while arr.len() < n {
            arr.push(json!(tmp.str_path(&format!("extra_{}.txt", arr.len()))));
        }
        let before = snapshot_tree(tmp.path());
        let v = call_dispatch(
            &paths,
            "trace_artifacts",
            &json!({"paths": arr, "with_sha256": true}),
        );
        assert_eq!(v["ok"], json!(false));
        assert_eq!(v["executed"], json!(false));
        assert_eq!(v["found"], json!(false));
        assert_eq!(v["items"], json!([]));
        assert_eq!(v["next_cursor"], Value::Null);
        assert_eq!(v["truncated"], json!(false));
        assert_eq!(v["evidence"], json!([]));
        assert!(v["rejected_reason"].as_str().unwrap().contains("200"));
        assert_eq!(v["total"], json!(0));
        assert_eq!(
            snapshot_tree(tmp.path()),
            before,
            "no side effects for >200"
        );
        assert_no_partial_data_anywhere(&v);
    }

    let bad_cases: Vec<(Value, &str)> = vec![
        (json!({}), "paths"),
        (json!({"paths": "not-array"}), "paths"),
        (json!({"paths": {"a": 1}}), "paths"),
        (json!({"paths": [123]}), "paths"),
        (json!({"paths": [null]}), "paths"),
        (json!({"paths": ["good", ""]}), "paths"),
        (json!({"paths": ["   "]}), "paths"),
        (json!({"paths": ["has\0nul"]}), "paths"),
        (json!({"paths": ["x".repeat(4097)]}), "paths"),
        (
            json!({"paths": ["ok"], "with_sha256": "yes"}),
            "with_sha256",
        ),
        (json!({"paths": ["ok"], "with_sha256": 1}), "with_sha256"),
        (json!({"paths": ["ok"], "with_sha256": []}), "with_sha256"),
    ];
    for (args, key_token) in bad_cases {
        let before = snapshot_tree(tmp.path());
        let v = call_dispatch(&paths, "trace_artifacts", &args);
        assert_eq!(v["ok"], json!(false), "args {args}");
        assert_eq!(v["executed"], json!(false));
        assert_eq!(v["items"], json!([]));
        assert_eq!(v["found"], json!(false));
        assert_eq!(v["next_cursor"], Value::Null);
        assert_eq!(v["evidence"], json!([]));
        assert!(v["rejected_reason"].as_str().unwrap().contains(key_token));
        assert_eq!(snapshot_tree(tmp.path()), before);
    }

    // Boundary 200 paths succeeds (executed:true).
    let v_200 = call_dispatch(&paths, "trace_artifacts", &json!({"paths": real_paths}));
    assert_eq!(v_200["ok"], json!(true));
    assert_eq!(v_200["executed"], json!(true));
    assert_eq!(v_200["total"], json!(200));
    assert_eq!(v_200["total_existing"], json!(200));
    assert_eq!(v_200["found"], json!(true));
}

#[test]
fn l13_art_03_small_max_chars_300_full_paths_and_first_item_floor() {
    let tmp = TempDir::new("art-small-mc");
    let paths = tmp.paths();
    let mut paths_vec: Vec<String> = Vec::new();
    // First entry is a >300-char path string that does not exist on disk (NTFS-safe probe string).
    let long_first = format!(
        "{}/{}_end_marker.md",
        tmp.str_path("nonexistent_root_for_long_path_probe"),
        "超长路径段中文abcdefgh".repeat(22)
    );
    assert!(long_first.chars().count() > 300);
    assert!(!Path::new(&long_first).exists());
    paths_vec.push(long_first);

    for i in 0..40usize {
        let sub = format!("sub_dir_segment_{i:02}_中文填充段");
        let p = tmp
            .path()
            .join("artifact_files_root")
            .join(&sub)
            .join(format!("file_{i:02}_suffix_abcdefghij.txt"));
        write_text(&p, &format!("content body for artifact {i}"));
        paths_vec.push(p.to_string_lossy().to_string());
    }
    for i in 0..10usize {
        paths_vec.push(tmp.str_path(&format!(
            "missing_artifact_{i}_with_extra_long_segment_abcdefgh.txt"
        )));
    }
    let paths_json: Vec<Value> = paths_vec.iter().map(|s| json!(s)).collect();

    for (mc, with_sha) in [(300u64, false), (300, true), (2000, true)] {
        let mut got_paths: Vec<String> = Vec::new();
        let mut cursor: Option<Value> = None;
        let mut pages = 0usize;
        loop {
            let mut args = json!({"paths": paths_json, "with_sha256": with_sha, "max_chars": mc});
            if let Some(c) = &cursor {
                args["cursor"] = c.clone();
            }
            let v = call_dispatch(&paths, "trace_artifacts", &args);
            assert_eq!(v["ok"], json!(true));
            assert_eq!(v["applied_max_chars"], json!(mc));
            assert!(pretty_len(&v) <= 20000);
            let items = v["items"].as_array().unwrap();
            assert!(!items.is_empty());
            for (pos, it) in items.iter().enumerate() {
                assert_eq!(it.as_object().unwrap().len(), 10);
                assert!(it.get("path_truncated").is_none());
                assert_eq!(it["evidence"], json!(format!("$.items[{pos}]")));
                assert_eq!(it["evidence"], v["evidence"][pos]);
            }
            let first_chars = items[0]["path"].as_str().unwrap().chars().count();
            let sum_chars: usize = items
                .iter()
                .map(|it| it["path"].as_str().unwrap().chars().count())
                .sum();
            assert!(sum_chars <= (mc as usize).max(first_chars));
            if got_paths.is_empty() {
                assert_eq!(
                    items[0]["path"],
                    json!(paths_vec[0]),
                    "first path full string"
                );
            }
            for it in items {
                got_paths.push(it["path"].as_str().unwrap().to_string());
            }
            pages += 1;
            match v["next_cursor"].as_str() {
                Some(cs) => cursor = Some(json!(cs)),
                None => break,
            }
            assert!(pages < 500);
        }
        assert!(pages > 1, "mc={mc} multi-page: {pages}");
        assert_eq!(got_paths, paths_vec, "paths exact full strings in order");
    }

    // Explicit check of expected position equality item-by-item on first page at mc=2000.
    let v_one = call_dispatch(
        &paths,
        "trace_artifacts",
        &json!({"paths": paths_json, "with_sha256": false, "max_chars": 300}),
    );
    for (i, it) in v_one["items"].as_array().unwrap().iter().enumerate() {
        assert_eq!(
            it["path"],
            json!(paths_vec[i]),
            "position {i} full path equal"
        );
    }
}
