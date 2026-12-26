mod common;

use std::path::PathBuf;

use common::TempDir;
use lh_core::paths::is_absolute_path;
use lh_core::{
    ARCHIVE_FILENAME, Config, Paths, default_goal_archive, default_goal_id, find_project_root,
    goal_slug, load_config, normalize_root, path_within, project_enabled, project_excluded,
    resolve_from, resolve_path,
};
use serde_json::json;

#[test]
fn paths_new_derives_home_layout() {
    let paths = Paths::new("X:/home-root");
    assert_eq!(paths.home, PathBuf::from("X:/home-root"));
    assert_eq!(paths.state_dir, PathBuf::from("X:/home-root/lighthouse"));
    assert_eq!(
        paths.state_file,
        PathBuf::from("X:/home-root/lighthouse/state.json")
    );
    assert_eq!(
        paths.lock_file,
        PathBuf::from("X:/home-root/lighthouse/state.lock")
    );
    assert_eq!(
        paths.config_file,
        PathBuf::from("X:/home-root/lighthouse/config.json")
    );
    assert_eq!(
        paths.log_file,
        PathBuf::from("X:/home-root/lighthouse/monitor.log")
    );
}

#[test]
fn env_paths_worker() {
    let Some(marker) = std::env::var_os("LH_L01_ENV_WORKER") else {
        return;
    };
    let paths = Paths::from_env();
    println!("LH_ENV_WORKER={}", marker.to_string_lossy());
    println!("LH_STATE_DIR={}", paths.state_dir.display());
    println!("LH_CONFIG_FILE={}", paths.config_file.display());
    println!("LH_LOCK_FILE={}", paths.lock_file.display());
}

#[test]
fn paths_from_env_uses_kimi_code_home_or_user_home() {
    let tmp = TempDir::new("env-home");
    let exe = std::env::current_exe().unwrap();
    let run = |kimi_home: &str| -> String {
        let out = std::process::Command::new(&exe)
            .args(["--exact", "env_paths_worker", "--nocapture"])
            .env("LH_L01_ENV_WORKER", "1")
            .env("KIMI_CODE_HOME", kimi_home)
            .output()
            .expect("spawn env worker");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    };

    let custom = tmp.path().join("kh");
    let stdout = run(&custom.to_string_lossy());
    let expected_state = custom.join("lighthouse");
    assert!(
        stdout.contains(&format!("LH_STATE_DIR={}", expected_state.display())),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!(
            "LH_CONFIG_FILE={}",
            expected_state.join("config.json").display()
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!(
            "LH_LOCK_FILE={}",
            expected_state.join("state.lock").display()
        )),
        "{stdout}"
    );

    let stdout = run("");
    let expected_default = lh_core::paths::user_home_dir()
        .join(".kimi-code")
        .join("lighthouse");
    assert!(
        stdout.contains(&format!("LH_STATE_DIR={}", expected_default.display())),
        "{stdout}"
    );
}

#[test]
fn normalize_root_windows_fixture() {
    #[cfg(windows)]
    {
        assert_eq!(normalize_root("C:\\Proj\\"), "c:/proj");
        assert_eq!(normalize_root("c:/proj"), "c:/proj");
        assert_eq!(normalize_root("C:\\Proj\\"), normalize_root("c:/proj"));
        assert_eq!(normalize_root("C:\\\\Proj//Sub///"), "c:/proj/sub");
        assert_eq!(normalize_root("c:/PROJ/./sub/../proj2"), "c:/proj/proj2");
    }
    #[cfg(not(windows))]
    {
        assert_eq!(normalize_root("/Proj/"), "/Proj");
    }
}

#[test]
fn path_within_fixtures() {
    let tmp = TempDir::new("path-within");
    let parent = tmp.path().join("proj");
    let cases: [(PathBuf, PathBuf, bool); 7] = [
        (parent.clone(), parent.clone(), true),
        (parent.clone(), parent.join("a").join("b"), true),
        (parent.clone(), tmp.path().join("proj2"), false),
        (parent.join("a"), parent.clone(), false),
        (parent.clone(), parent.join("..").join("other"), false),
        (
            parent.clone(),
            parent.join("..").join("proj").join("sub"),
            true,
        ),
        (
            tmp.path().to_path_buf(),
            parent.join("deep").join("file.txt"),
            true,
        ),
    ];
    for (p, c, expected) in cases {
        assert_eq!(
            path_within(&p, &c),
            expected,
            "parent={p:?} candidate={c:?}"
        );
    }

    #[cfg(windows)]
    {
        assert!(path_within(
            &PathBuf::from("C:\\proj"),
            &PathBuf::from("C:\\Proj\\a\\b")
        ));
        assert!(path_within(
            &PathBuf::from("C:\\Proj\\"),
            &PathBuf::from("c:/proj/sub")
        ));
        assert!(!path_within(
            &PathBuf::from("C:\\proj"),
            &PathBuf::from("C:\\proj2\\a")
        ));
        assert!(!path_within(
            &PathBuf::from("C:\\proj\\a"),
            &PathBuf::from("C:\\proj")
        ));
        assert!(!path_within(
            &PathBuf::from("C:\\proj"),
            &PathBuf::from("C:\\proj\\..\\other")
        ));
        assert!(!path_within(
            &PathBuf::from("C:\\proj"),
            &PathBuf::from("D:\\proj\\a")
        ));
    }
}

#[test]
fn path_within_verbatim_canonicalized_temp_paths() {
    let tmp = TempDir::new("pw-canon-verbatim");
    let root_a = tmp.path().join("root-a");
    let root_ab = tmp.path().join("root-ab");
    std::fs::create_dir_all(root_a.join("subdir")).unwrap();
    std::fs::create_dir_all(&root_ab).unwrap();
    std::fs::write(root_a.join("inside.txt"), b"inside\n").unwrap();
    std::fs::write(root_a.join("subdir").join("file.txt"), b"sub\n").unwrap();
    std::fs::write(root_ab.join("sibling.txt"), b"sibling\n").unwrap();
    std::fs::write(tmp.path().join("outside.txt"), b"outside\n").unwrap();
    let root_canon = std::fs::canonicalize(&root_a).unwrap();
    let inside_sub = std::fs::canonicalize(root_a.join("subdir/file.txt")).unwrap();
    let inside_fold = std::fs::canonicalize(root_a.join("subdir/../inside.txt")).unwrap();
    let dotdot_out = std::fs::canonicalize(root_a.join("../outside.txt")).unwrap();
    let sibling_ab = std::fs::canonicalize(root_ab.join("sibling.txt")).unwrap();
    println!("CANON_ROOT_VERBATIM={}", root_canon.display());
    println!("CANON_INSIDE_VERBATIM={}", inside_sub.display());
    if cfg!(windows) {
        assert!(
            root_canon.to_string_lossy().starts_with(r"\\?\"),
            "expected verbatim canonicalize path: {root_canon:?}"
        );
    }
    assert!(path_within(&root_canon, &root_canon));
    assert!(path_within(&root_canon, &inside_sub));
    assert!(path_within(&root_canon, &inside_fold));
    assert!(
        !path_within(&root_canon, &dotdot_out),
        "dotdot outside must be rejected"
    );
    assert!(
        !path_within(&root_canon, &sibling_ab),
        "root-a vs root-ab prefix sibling must not match"
    );
    assert!(!path_within(&inside_sub, &root_canon));
}

#[test]
fn absolute_path_detection() {
    #[cfg(windows)]
    {
        assert!(is_absolute_path("C:\\proj"));
        assert!(is_absolute_path("c:/proj"));
        assert!(is_absolute_path("\\\\server\\share\\x"));
        assert!(is_absolute_path("\\rooted"));
        assert!(!is_absolute_path("relative/path"));
        assert!(!is_absolute_path("C:relative"));
        assert!(!is_absolute_path(""));
    }
    #[cfg(not(windows))]
    {
        assert!(is_absolute_path("/proj"));
        assert!(!is_absolute_path("relative"));
    }
}

#[test]
fn find_project_root_archive_marker_and_nested() {
    let tmp = TempDir::new("proj-root");
    let project = tmp.path().join("project");
    let nested = project.join("nested").join("work");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(project.join(ARCHIVE_FILENAME), "# archive").unwrap();
    let nested_str = nested.to_string_lossy().to_string();
    assert_eq!(
        find_project_root(&nested_str),
        Some(resolve_path(&project.to_string_lossy())),
        "HOST-EXISTING-157"
    );
    let cfg = Config::default();
    assert!(project_enabled(&nested_str, &cfg), "HOST-EXISTING-157");
    assert_eq!(
        find_project_root(&project.to_string_lossy()),
        Some(resolve_path(&project.to_string_lossy()))
    );
}

#[test]
fn find_project_root_enabled_marker() {
    let tmp = TempDir::new("proj-enabled");
    let project = tmp.path().join("proj");
    let nested = project.join("a").join("b");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
    std::fs::write(project.join(".lighthouse").join("enabled"), "").unwrap();
    assert_eq!(
        find_project_root(&nested.to_string_lossy()),
        Some(resolve_path(&project.to_string_lossy()))
    );
}

#[test]
fn host_existing_158_fresh_project_enabled_by_default() {
    let tmp = TempDir::new("proj-fresh");
    let empty_project = tmp.path().join("empty-project");
    std::fs::create_dir_all(&empty_project).unwrap();
    let p = empty_project.to_string_lossy().to_string();
    assert_eq!(find_project_root(&p), Some(resolve_path(&p)));
    assert!(project_enabled(&p, &Config::default()));
}

#[test]
fn find_project_root_disabled_marker_wins() {
    let tmp = TempDir::new("proj-disabled");
    let project = tmp.path().join("proj");
    let nested = project.join("sub");
    std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(project.join(ARCHIVE_FILENAME), "# archive").unwrap();
    std::fs::write(project.join(".lighthouse").join("disabled"), "").unwrap();
    assert_eq!(find_project_root(&project.to_string_lossy()), None);
    assert_eq!(find_project_root(&nested.to_string_lossy()), None);
    assert!(!project_enabled(
        &nested.to_string_lossy(),
        &Config::default()
    ));

    // A directory named `disabled` is not a file and must not disable the project.
    let project2 = tmp.path().join("proj2");
    std::fs::create_dir_all(project2.join(".lighthouse").join("disabled")).unwrap();
    std::fs::write(project2.join(ARCHIVE_FILENAME), "# archive").unwrap();
    assert_eq!(
        find_project_root(&project2.to_string_lossy()),
        Some(resolve_path(&project2.to_string_lossy()))
    );
}

#[test]
fn empty_cwd_is_never_a_project() {
    assert_eq!(find_project_root(""), None);
    assert_eq!(project_excluded("", &Config::default()), None);
    assert!(!project_enabled("", &Config::default()));
}

#[test]
fn host_existing_174_excluded_paths_cover_subdirectories() {
    let tmp = TempDir::new("proj-excl");
    let home = tmp.path().join("home");
    let project = tmp.path().join("project");
    let excluded_project = tmp.path().join("excluded-project");
    let excluded_sub = excluded_project.join("sub").join("dir");
    let enabled_sibling = tmp.path().join("excluded-project2");
    for dir in [&home, &project, &excluded_sub, &enabled_sibling] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(project.join(ARCHIVE_FILENAME), "# archive").unwrap();
    std::fs::write(excluded_project.join(ARCHIVE_FILENAME), "# archive").unwrap();
    std::fs::write(enabled_sibling.join(ARCHIVE_FILENAME), "# archive").unwrap();

    let paths = Paths::new(&home);
    paths.ensure_dirs().unwrap();
    std::fs::write(
        &paths.config_file,
        json!({ "launch": "none", "excluded_paths": [excluded_project] }).to_string(),
    )
    .unwrap();
    let cfg = load_config(&paths).unwrap();

    let excluded_str = excluded_project.to_string_lossy().to_string();
    let sub_str = excluded_sub.to_string_lossy().to_string();
    let sibling_str = enabled_sibling.to_string_lossy().to_string();
    let project_str = project.to_string_lossy().to_string();

    assert_eq!(
        project_excluded(&excluded_str, &cfg),
        Some(resolve_path(&excluded_str))
    );
    assert_eq!(
        project_excluded(&sub_str, &cfg),
        Some(resolve_path(&excluded_str))
    );
    assert!(!project_enabled(&excluded_str, &cfg));
    assert!(!project_enabled(&sub_str, &cfg));
    assert!(project_enabled(&project_str, &cfg));
    assert!(project_enabled(&sibling_str, &cfg));
    #[cfg(windows)]
    {
        let upper = excluded_str.to_uppercase();
        assert!(
            !project_enabled(&upper, &cfg),
            "case-insensitive on Windows"
        );
    }
}

#[test]
fn default_goal_id_trims_session_id() {
    assert_eq!(default_goal_id("session_abc"), "goal_session_abc");
    assert_eq!(default_goal_id("  session_abc  "), "goal_session_abc");
    assert_eq!(default_goal_id(""), "goal_");
}

#[test]
fn default_goal_archive_shape_and_hashes() {
    #[cfg(windows)]
    {
        let p = default_goal_archive("C:\\proj", "goal_session_x").unwrap();
        assert_eq!(
            p,
            PathBuf::from("C:\\proj\\.lighthouse\\goals\\goal_session_x-683738450272.md")
        );
        let p2 = default_goal_archive("C:\\proj\\", "goal_session_x").unwrap();
        assert_eq!(p, p2);
        let pc = default_goal_archive("C:\\proj", "goal_C_new").unwrap();
        assert_eq!(
            pc.file_name().unwrap().to_str().unwrap(),
            "goal_C_new-8f0b8274caed.md"
        );
    }

    let tmp = TempDir::new("goal-archive");
    let root = tmp.path().to_string_lossy().to_string();
    let p = default_goal_archive(&root, "goal_session_x").unwrap();
    assert!(p.is_absolute());
    assert_eq!(
        p.file_name().unwrap().to_str().unwrap(),
        "goal_session_x-683738450272.md"
    );
    assert_eq!(
        p.parent().unwrap(),
        resolve_path(&root).join(".lighthouse").join("goals")
    );

    let err = default_goal_archive(&root, "   ").unwrap_err();
    assert!(err.to_string().contains("分配目标档案前必须有 goal_id。"));
    let err = default_goal_archive(&root, "").unwrap_err();
    assert!(err.to_string().contains("分配目标档案前必须有 goal_id。"));
}

#[test]
fn host_existing_192_slug_collision_prevented_by_hash() {
    let tmp = TempDir::new("goal-192");
    let root = tmp.path().to_string_lossy().to_string();
    let a = default_goal_archive(&root, "goal/a").unwrap();
    let b = default_goal_archive(&root, "goal:a").unwrap();
    assert_ne!(a, b);
    assert_eq!(
        a.file_name().unwrap().to_str().unwrap(),
        "goal-a-cbfe95bbf7cf.md"
    );
    assert_eq!(
        b.file_name().unwrap().to_str().unwrap(),
        "goal-a-fd2061850e44.md"
    );
    assert_eq!(a.parent(), b.parent());
}

#[test]
fn goal_slug_rules() {
    assert_eq!(goal_slug("goal_session_x"), "goal_session_x");
    assert_eq!(goal_slug("a.b_c-d"), "a.b_c-d");
    assert_eq!(goal_slug("---"), "goal");
    assert_eq!(goal_slug("..."), "goal");
    assert_eq!(goal_slug("目标 A"), "A");
    assert_eq!(goal_slug("...hidden..."), "hidden");
    assert_eq!(goal_slug("éclair"), "e-clair");
    assert!(!goal_slug("目标/项目 A").is_empty());
    assert!(!goal_slug("目标/项目 A").contains('目'));
    let long = "a".repeat(80);
    assert_eq!(goal_slug(&long).len(), 64);
    let mixed = format!("{}中", "b".repeat(64));
    assert_eq!(goal_slug(&mixed).len(), 64);
}

#[test]
fn resolve_from_handles_relative_segments() {
    let base = PathBuf::from(if cfg!(windows) {
        "C:\\work\\proj"
    } else {
        "/work/proj"
    });
    let resolved = resolve_from("..\\other\\..\\proj\\sub", &base);
    #[cfg(windows)]
    assert_eq!(resolved, PathBuf::from("C:\\work\\proj\\sub"));
    #[cfg(not(windows))]
    assert_eq!(resolved, PathBuf::from("/work/proj/sub"));
    let abs = resolve_from(
        if cfg!(windows) {
            "c:/abs//x/"
        } else {
            "/abs//x/"
        },
        &base,
    );
    #[cfg(windows)]
    assert_eq!(abs, PathBuf::from("c:\\abs\\x"));
    #[cfg(not(windows))]
    assert_eq!(abs, PathBuf::from("/abs/x"));
}
