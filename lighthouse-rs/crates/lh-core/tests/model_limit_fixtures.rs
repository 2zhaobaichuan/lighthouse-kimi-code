mod l02_support;

use std::path::PathBuf;

use l02_support::{CONFIG_TOML, TempDir, paths_with_models_config};
use lh_core::paths::Paths;
use lh_core::{
    Config, parse_models_config_text, parse_toml_string, read_models_config, resolve_model_limit,
};

fn cfg() -> Config {
    Config::default()
}

// ---------------------------------------------------------------- HOST-EXISTING-005 / 006
#[test]
fn host_existing_005_alias_exact_match_100000() {
    let tmp = TempDir::new("ml005");
    let paths = paths_with_models_config(&tmp);
    let r = resolve_model_limit(Some("test/model"), &cfg(), &paths);
    assert!(r.known);
    assert_eq!(r.limit, Some(100000.0));
    assert_eq!(r.source, "config.toml·test/model");
    println!(
        "PASS HOST-EXISTING-005 alias exact -> known={} limit={:?} source={}",
        r.known, r.limit, r.source
    );
}

#[test]
fn host_existing_006_unknown_alias_not_guessed() {
    let tmp = TempDir::new("ml006");
    let paths = paths_with_models_config(&tmp);
    let r = resolve_model_limit(Some("no/such-model"), &cfg(), &paths);
    assert!(!r.known);
    assert_eq!(r.limit, None);
    assert_eq!(r.source, "config.toml 未找到模型 no/such-model");
    println!(
        "PASS HOST-EXISTING-006 unknown alias -> known={} limit={:?} source={}",
        r.known, r.limit, r.source
    );
}

// ---------------------------------------------------------------- resolveModelLimit branches
#[test]
fn branch_manual_model_limit_priority() {
    let tmp = TempDir::new("mlmanual");
    let paths = Paths::new(tmp.path());
    let c = Config {
        model_limit: Some(50000.0),
        ..Config::default()
    };
    let r = resolve_model_limit(Some("test/model"), &c, &paths);
    assert_eq!(r.limit, Some(50000.0));
    assert_eq!(r.source, "config.json（手动指定）");
    assert!(r.known);
    std::fs::write(paths.config_toml(), CONFIG_TOML).unwrap();
    let r2 = resolve_model_limit(Some("test/model"), &c, &paths);
    assert_eq!(r2, r);
    println!("PASS branch-1 manual model_limit -> {}", r.source);
}

#[test]
fn branch_by_model_hit() {
    let tmp = TempDir::new("mlbymodel");
    let paths = Paths::new(tmp.path());
    std::fs::write(
        paths.config_toml(),
        "[models.\"vendor/alias\"]\nmodel = \"canonical-model\"\nmax_context_size = 200_000\n",
    )
    .unwrap();
    let r = resolve_model_limit(Some("canonical-model"), &cfg(), &paths);
    assert_eq!(r.limit, Some(200000.0));
    assert_eq!(r.source, "config.toml·model=canonical-model");
    assert!(r.known);
    let r2 = resolve_model_limit(Some("vendor/alias"), &cfg(), &paths);
    assert_eq!(r2.limit, Some(200000.0));
    assert_eq!(r2.source, "config.toml·vendor/alias");
    assert!(r2.known);
    println!("PASS branch-4 byModel -> {}", r.source);
}

#[test]
fn branch_default_model_fallback_known_false() {
    let tmp = TempDir::new("mldefault");
    let paths = paths_with_models_config(&tmp);
    let r = resolve_model_limit(None, &cfg(), &paths);
    assert_eq!(r.limit, Some(100000.0));
    assert_eq!(r.source, "默认模型 test/model（本会话模型未确认）");
    assert!(!r.known);
    let r2 = resolve_model_limit(Some(""), &cfg(), &paths);
    assert_eq!(r2, r);
    println!("PASS branch-6 default_model fallback -> {}", r.source);
}

#[test]
fn branch_config_toml_unreadable() {
    let tmp = TempDir::new("mlunread");
    let paths = Paths::new(tmp.path());
    let r = resolve_model_limit(Some("test/model"), &cfg(), &paths);
    assert_eq!(r.limit, None);
    assert_eq!(r.source, "config.toml 不可读");
    assert!(!r.known);
    let r2 = resolve_model_limit(None, &cfg(), &paths);
    assert_eq!(r2.source, "config.toml 不可读");
    assert!(!r2.known);
    println!("PASS branch-2 config.toml unreadable -> {}", r.source);
}

#[test]
fn branch_not_found_no_alias_and_no_default() {
    let tmp = TempDir::new("mlnone");
    let paths = Paths::new(tmp.path());
    std::fs::write(
        paths.config_toml(),
        "[models.\"x\"]\nmax_context_size = 100\n",
    )
    .unwrap();
    let r = resolve_model_limit(None, &cfg(), &paths);
    assert_eq!(r.limit, None);
    assert_eq!(r.source, "未找到模型上限");
    assert!(!r.known);
    std::fs::write(
        paths.config_toml(),
        "default_model = \"ghost\"\n[models.\"x\"]\nmax_context_size = 100\n",
    )
    .unwrap();
    let r2 = resolve_model_limit(None, &cfg(), &paths);
    assert_eq!(r2.limit, None);
    assert_eq!(r2.source, "未找到模型上限");
    assert!(!r2.known);
    println!("PASS branch-7 not found -> {}", r.source);
}

// ---------------------------------------------------------------- config.toml syntax fixtures
#[test]
fn fixture_parse_toml_string_table() {
    let cases: &[(&str, &str, Option<&str>)] = &[
        ("default_model = \"a#b\" # c", "default_model", Some("a#b")),
        ("model = ''", "model", Some("")),
        ("model = \"\"", "model", Some("")),
        ("model = 'x y'", "model", Some("x y")),
        ("model = bare", "model", Some("bare")),
        ("model = bare#c", "model", Some("bare")),
        ("model = bare # c", "model", Some("bare")),
        ("model = \"abc\" trailing", "model", None),
        ("model = \"abc\"#ok", "model", Some("abc")),
        ("model = \"", "model", Some("\"")),
        ("model = \"abc", "model", Some("\"abc")),
        ("model = 'abc", "model", Some("'abc")),
        ("model = \"a\"b", "model", Some("\"a\"b")),
        ("model =", "model", None),
        ("model =    ", "model", None),
        ("model = # c", "model", None),
        ("model_x = \"a\"", "model", None),
        (" default_model = \"x\"", "default_model", None),
        ("model = true", "model", Some("true")),
        ("model = \"a\" 'b'", "model", None),
        ("max_context_size = 5", "model", None),
    ];
    for (line, key, expected) in cases {
        let got = parse_toml_string(line, key);
        assert_eq!(got.as_deref(), *expected, "line={line:?} key={key}");
    }
    println!(
        "PASS parse_toml_string table {}/{}",
        cases.len(),
        cases.len()
    );
}

#[test]
fn fixture_read_models_config_syntax() {
    let text = "\
# top comment
default_model = \"test/model\"   # trailing

[models.\"a/b\"]
model = \"model-a\"
max_context_size = \"200_000\"  # quoted underscores

[models.'c d']
model = 'model-c' # single quotes
max_context_size = 300_000

[models.\"no-model\"]
max_context_size = 42

[models.\"no-size\"]
model = \"model-n\"

[other]
model = \"ignored\"
max_context_size = 999999
";
    let cfg = parse_models_config_text(text);
    assert_eq!(cfg.default_model.as_deref(), Some("test/model"));
    assert_eq!(cfg.sizes.get("a/b"), Some(&200000.0));
    assert_eq!(cfg.sizes.get("c d"), Some(&300000.0));
    assert_eq!(cfg.sizes.get("no-model"), Some(&42.0));
    assert!(!cfg.sizes.contains_key("no-size"));
    assert_eq!(cfg.by_model.get("model-a"), Some(&200000.0));
    assert_eq!(cfg.by_model.get("model-c"), Some(&300000.0));
    assert!(!cfg.by_model.contains_key("model-n"));
    assert!(!cfg.by_model.contains_key("ignored"));
    assert_eq!(cfg.sizes.len(), 3);
    println!(
        "PASS readModelsConfig syntax fixture 1 (double/single quotes, comments, underscores, flush) sizes={} by_model={}",
        cfg.sizes.len(),
        cfg.by_model.len()
    );
}

#[test]
fn fixture_read_models_config_malformed_headers_and_quirk() {
    let text = "\
[models.\"\"]
max_context_size = 111

[models.\"d\"]
model = \"m-d\"
max_context_size = \"123

[models.\"not closed
max_context_size = 222

[models.\"e\"] trailing text
max_context_size = 333

[models.\"f\"] # comment ok
max_context_size = 444
";
    let cfg = parse_models_config_text(text);
    assert_eq!(cfg.sizes.len(), 2);
    assert_eq!(cfg.sizes.get("d"), Some(&123.0));
    assert_eq!(cfg.sizes.get("f"), Some(&444.0));
    assert_eq!(cfg.by_model.get("m-d"), Some(&123.0));
    assert_eq!(cfg.default_model, None);

    // Node quirk: after a non-models `[other]` header, top-level keys are still parsed.
    let quirk = parse_models_config_text("[other]\ndefault_model = \"ghost/model\"\n");
    assert_eq!(quirk.default_model.as_deref(), Some("ghost/model"));
    let empty_quoted =
        parse_models_config_text("default_model = \"\"\ndefault_model = 'real/model'\n");
    assert_eq!(empty_quoted.default_model.as_deref(), Some("real/model"));
    println!("PASS readModelsConfig malformed headers + post-[other] default_model quirk");
}

#[test]
fn fixture_max_context_size_edges() {
    let text = "\
[models.\"edges\"]
model = \"m-e\"
max_context_size = 12__3
[models.\"zero\"]
max_context_size = 0
[models.\"neg\"]
max_context_size = -5
[models.\"float\"]
max_context_size = 12.5
[models.\"word\"]
max_context_size = abc
[models.\"quoted-empty\"]
max_context_size = \"\"
[models.\"spaced\"]
max_context_size = 123 456
[models.\"quoted-ok\"]
max_context_size = \"12_3\" # c
[models.\"leading-zero\"]
max_context_size = 00123
[models.\"no-spaces\"]
max_context_size=42
";
    let cfg = parse_models_config_text(text);
    assert_eq!(cfg.sizes.get("edges"), Some(&123.0));
    assert_eq!(cfg.sizes.get("quoted-ok"), Some(&123.0));
    assert_eq!(cfg.sizes.get("leading-zero"), Some(&123.0));
    assert_eq!(cfg.sizes.get("no-spaces"), Some(&42.0));
    for absent in ["zero", "neg", "float", "word", "quoted-empty", "spaced"] {
        assert!(
            !cfg.sizes.contains_key(absent),
            "{absent} should not be recorded"
        );
    }
    assert_eq!(cfg.sizes.len(), 4);
    println!("PASS max_context_size edge fixture (4 recorded / 6 ignored)");
}

#[test]
fn fixture_models_config_duplicate_alias_and_file_reads() {
    let cfg = parse_models_config_text(
        "[models.\"dup\"]\nmodel = \"m1\"\nmax_context_size = 100\n[models.\"dup\"]\nmodel = \"m2\"\nmax_context_size = 200\n",
    );
    assert_eq!(cfg.sizes.get("dup"), Some(&200.0));
    assert_eq!(cfg.by_model.get("m1"), Some(&100.0));
    assert_eq!(cfg.by_model.get("m2"), Some(&200.0));

    let tmp = TempDir::new("mlread");
    let paths = Paths::new(tmp.path());
    assert!(read_models_config(&paths).is_none());
    std::fs::write(
        paths.config_toml(),
        "default_model = \"x\"\r\n[models.\"x\"]\r\nmax_context_size = 50\r\n",
    )
    .unwrap();
    let from_file = read_models_config(&paths).unwrap();
    assert_eq!(from_file.default_model.as_deref(), Some("x"));
    assert_eq!(from_file.sizes.get("x"), Some(&50.0));

    std::fs::write(
        paths.config_toml(),
        b"# \xff\xfe\n[models.\"y\"]\nmax_context_size = 60\n".as_slice(),
    )
    .unwrap();
    let lossy = read_models_config(&paths).unwrap();
    assert_eq!(lossy.sizes.get("y"), Some(&60.0));
    println!("PASS duplicate alias mapping + CRLF/lossy file reads");
}

#[test]
fn fixture_paths_derived_sessions_and_config_toml() {
    let paths = Paths::new(PathBuf::from("X:/home-root"));
    assert!(paths.config_toml().ends_with("config.toml"));
    assert!(paths.sessions_dir().ends_with("sessions"));
}
