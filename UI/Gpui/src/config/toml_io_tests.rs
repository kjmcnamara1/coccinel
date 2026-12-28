/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::config::test_support::TempDir;

fn string(text: &str) -> SettingValue {
    SettingValue::String(text.to_owned())
}

fn list(items: &[&str]) -> SettingValue {
    SettingValue::StringList(items.iter().map(|item| (*item).to_owned()).collect())
}

fn map(entries: &[(&str, &str)]) -> SettingValue {
    SettingValue::StringMap(
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    )
}

// Paths

#[test]
fn from_dirs_places_config_files_in_config_dir_and_state_in_data_dir() {
    let paths = ConfigPaths::from_dirs(PathBuf::from("/c"), PathBuf::from("/d"));
    assert_eq!(paths.config_dir, Path::new("/c"));
    assert_eq!(paths.data_dir, Path::new("/d"));
    assert_eq!(paths.autoconfig_toml, Path::new("/c/autoconfig.toml"));
    assert_eq!(paths.config_toml, Path::new("/c/config.toml"));
    assert_eq!(paths.config_lua, Path::new("/c/config.lua"));
    assert_eq!(paths.plugins_toml, Path::new("/c/plugins.toml"));
    assert_eq!(paths.pack_lock_json, Path::new("/c/pack-lock.json"));
    assert_eq!(paths.themes_dir, Path::new("/c/themes"));
    assert_eq!(paths.quickmarks_file, Path::new("/c/quickmarks"));
    assert_eq!(paths.bookmarks_urls_file, Path::new("/c/bookmarks/urls"));
    assert_eq!(paths.sessions_dir, Path::new("/d/sessions"));
    assert_eq!(paths.stores_dir, Path::new("/d/stores"));
    assert_eq!(paths.plugin_permissions_file, Path::new("/d/plugin-permissions.json"));
}

#[test]
fn basedir_uses_config_and_data_subdirectories() {
    let paths = ConfigPaths::resolve(Some(Path::new("/base")));
    assert_eq!(
        paths,
        ConfigPaths::from_dirs("/base/config".into(), "/base/data".into())
    );
}

const XDG_CHILD_VAR: &str = "COCCINEL_CFGTEST_XDG_CHILD";
const XDG_CHILD_TEST: &str = "config::toml_io::toml_io_tests::xdg_child_prints_resolved_paths";

/// Runs `ConfigPaths::resolve(None)` in a child test process with the given environment, so this
/// process never mutates its own environment while other tests run. Returns `(config_dir, data_dir)`.
fn resolve_in_child(home: &str, config: Option<&str>, data: Option<&str>) -> (PathBuf, PathBuf) {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", XDG_CHILD_TEST, "--nocapture", "--test-threads=1"]);
    command.env(XDG_CHILD_VAR, "1").env("HOME", home);
    for (key, value) in [("XDG_CONFIG_HOME", config), ("XDG_DATA_HOME", data)] {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let line = stdout
        .lines()
        .find_map(|line| line.split_once("XDG-RESULT\t").map(|(_, rest)| rest))
        .expect("child printed paths");
    let (config_dir, data_dir) = line.split_once('\t').unwrap();
    (config_dir.into(), data_dir.into())
}

#[test]
fn xdg_child_prints_resolved_paths() {
    if std::env::var_os(XDG_CHILD_VAR).is_none() {
        return;
    }
    let paths = ConfigPaths::resolve(None);
    println!(
        "XDG-RESULT\t{}\t{}",
        paths.config_dir.display(),
        paths.data_dir.display()
    );
}

#[test]
fn xdg_variables_choose_config_and_data_roots() {
    let (config_dir, data_dir) = resolve_in_child("/home/test", Some("/xdg/cfg"), Some("/xdg/data"));
    assert_eq!(config_dir, Path::new("/xdg/cfg/coccinel"));
    assert_eq!(data_dir, Path::new("/xdg/data/coccinel"));
}

#[test]
fn basedir_wins_over_xdg_variables() {
    // `resolve(Some(..))` never reads the environment, so the XDG values in this process do not matter.
    assert_eq!(
        ConfigPaths::resolve(Some(Path::new("/b"))).config_dir,
        Path::new("/b/config")
    );
    assert_eq!(
        ConfigPaths::resolve(Some(Path::new("/b"))).data_dir,
        Path::new("/b/data")
    );
}

#[test]
fn unset_empty_or_relative_xdg_variables_fall_back_to_home() {
    for value in [None, Some(""), Some("relative/dir")] {
        let (config_dir, data_dir) = resolve_in_child("/home/test", value, value);
        assert_eq!(
            config_dir,
            Path::new("/home/test/.config/coccinel"),
            "XDG value {value:?}"
        );
        assert_eq!(
            data_dir,
            Path::new("/home/test/.local/share/coccinel"),
            "XDG value {value:?}"
        );
    }
}

#[test]
fn each_xdg_variable_applies_independently() {
    let (config_dir, data_dir) = resolve_in_child("/home/test", Some("/xdg/cfg"), None);
    assert_eq!(config_dir, Path::new("/xdg/cfg/coccinel"));
    assert_eq!(data_dir, Path::new("/home/test/.local/share/coccinel"));
}

#[test]
fn ensure_dirs_creates_every_directory_and_is_idempotent() {
    let temp = TempDir::new("ensure-dirs");
    let paths = temp.paths();
    paths.ensure_dirs().unwrap();
    paths.ensure_dirs().unwrap();
    for dir in [
        &paths.config_dir,
        &paths.data_dir,
        &paths.themes_dir,
        &paths.sessions_dir,
        &paths.stores_dir,
        &paths.bookmarks_urls_file.parent().unwrap().to_path_buf(),
    ] {
        assert!(dir.is_dir(), "{} missing", dir.display());
    }
}

#[test]
fn format_paths_lists_every_path_on_its_own_line() {
    let text = ConfigPaths::from_dirs("/c".into(), "/d".into()).format_paths();
    assert_eq!(text.lines().count(), 13);
    for line in [
        "config_dir: /c",
        "data_dir: /d",
        "autoconfig.toml: /c/autoconfig.toml",
        "config.toml: /c/config.toml",
        "config.lua: /c/config.lua",
        "themes_dir: /c/themes",
        "quickmarks: /c/quickmarks",
        "bookmarks: /c/bookmarks/urls",
        "sessions_dir: /d/sessions",
    ] {
        assert!(text.lines().any(|l| l == line), "missing '{line}' in:\n{text}");
    }
}

// Parsing

#[test]
fn empty_and_comment_only_files_parse_to_an_empty_layer() {
    assert_eq!(parse_config_toml("").unwrap(), ParsedConfigLayer::default());
    assert_eq!(
        parse_config_toml("# only a comment\n\n").unwrap(),
        ParsedConfigLayer::default()
    );
}

#[test]
fn invalid_toml_syntax_is_an_error() {
    assert!(parse_config_toml("hints.chars = ").is_err());
    assert!(parse_config_toml("[unclosed").is_err());
}

#[test]
fn flat_dotted_keys_quoted_keys_and_nested_tables_are_equivalent() {
    let quoted = parse_config_toml("\"hints.chars\" = \"asdf\"\n\"tabs.width\" = 300\n").unwrap();
    let dotted = parse_config_toml("hints.chars = \"asdf\"\ntabs.width = 300\n").unwrap();
    let nested = parse_config_toml("[hints]\nchars = \"asdf\"\n[tabs]\nwidth = 300\n").unwrap();
    assert_eq!(quoted.settings.get("hints.chars"), Some(&string("asdf")));
    assert_eq!(quoted.settings.get("tabs.width"), Some(&SettingValue::Int(300)));
    assert_eq!(quoted, dotted);
    assert_eq!(quoted, nested);
    assert!(quoted.warnings.is_empty());
}

#[test]
fn values_are_validated_and_bad_ones_become_warnings_without_failing_the_file() {
    let layer = parse_config_toml(
        "\"tabs.width\" = \"wide\"\n\"tabs.position\" = \"middle\"\n\"no.such.setting\" = 1\n\"hints.uppercase\" = true\n",
    )
    .unwrap();
    assert_eq!(layer.settings.len(), 1);
    assert_eq!(layer.settings.get("hints.uppercase"), Some(&SettingValue::Bool(true)));
    assert_eq!(layer.warnings.len(), 3, "{:?}", layer.warnings);
    assert!(layer.warnings.iter().any(|w| w.contains("no.such.setting")));
}

#[test]
fn int_range_is_enforced_when_parsing() {
    let layer = parse_config_toml("\"tabs.width\" = 0\n").unwrap();
    assert!(layer.settings.is_empty());
    assert_eq!(layer.warnings.len(), 1);
}

#[test]
fn enum_values_are_normalized_to_lowercase() {
    let layer = parse_config_toml("\"tabs.position\" = \"TOP\"\n").unwrap();
    assert_eq!(layer.settings.get("tabs.position"), Some(&string("top")));
}

#[test]
fn list_settings_accept_arrays_and_promote_a_single_string() {
    let layer = parse_config_toml("\"url.start_pages\" = [\"https://a.test\", \"https://b.test\"]\n").unwrap();
    assert_eq!(
        layer.settings.get("url.start_pages"),
        Some(&list(&["https://a.test", "https://b.test"]))
    );
    let single = parse_config_toml("\"url.start_pages\" = \"https://a.test\"\n").unwrap();
    assert_eq!(single.settings.get("url.start_pages"), Some(&list(&["https://a.test"])));
    let nested = parse_config_toml("\"url.start_pages\" = [[\"x\"]]\n").unwrap();
    assert!(nested.settings.is_empty());
    assert_eq!(nested.warnings.len(), 1);
}

#[test]
fn dict_settings_parse_from_quoted_table_header_nested_table_and_inline_table() {
    let expected = map(&[("DEFAULT", "https://ddg.test/?q={}"), ("w", "https://wiki.test/{}")]);
    for text in [
        "[\"url.searchengines\"]\nDEFAULT = \"https://ddg.test/?q={}\"\nw = \"https://wiki.test/{}\"\n",
        "[url.searchengines]\nDEFAULT = \"https://ddg.test/?q={}\"\nw = \"https://wiki.test/{}\"\n",
        "\"url.searchengines\" = { DEFAULT = \"https://ddg.test/?q={}\", w = \"https://wiki.test/{}\" }\n",
    ] {
        let layer = parse_config_toml(text).unwrap();
        assert_eq!(layer.settings.get("url.searchengines"), Some(&expected), "{text}");
        assert!(layer.warnings.is_empty(), "{:?}", layer.warnings);
    }
}

#[test]
fn dict_entries_must_be_scalars() {
    let layer = parse_config_toml("[\"url.searchengines\"]\nbad = [\"x\"]\n").unwrap();
    assert!(layer.settings.is_empty());
    assert_eq!(layer.warnings.len(), 1);
}

#[test]
fn structured_url_searchengines_tables_parse_and_render() {
    let toml_text = r#"
[url.searchengines]
DEFAULT = "https://search.brave.com/search?q=$s"

[url.searchengines.Google]
keywords = ["g", "goog"]
url = "https://www.google.com/search?q=$s"
blank = "https://www.google.com"

[url.searchengines.Arch]
keywords = "a"
url = "https://archlinux.org/packages/?q=$s"
"#;
    let layer = parse_config_toml(toml_text).unwrap();
    assert!(layer.warnings.is_empty(), "{:?}", layer.warnings);
    assert_eq!(layer.search_engines.len(), 3);
    let default_e = layer.search_engines.iter().find(|e| e.name == "DEFAULT").unwrap();
    assert_eq!(default_e.keywords, ["DEFAULT"]);
    let google = layer.search_engines.iter().find(|e| e.name == "Google").unwrap();
    assert_eq!(google.keywords, ["g", "goog"]);
    assert_eq!(google.blank.as_deref(), Some("https://www.google.com"));
    let arch = layer.search_engines.iter().find(|e| e.name == "Arch").unwrap();
    assert_eq!(arch.keywords, ["a"]);

    let rendered = render_toml_layer_with_engines(
        "",
        &BTreeMap::new(),
        &layer.search_engines,
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    let reparsed = parse_config_toml(&rendered).unwrap();
    assert_eq!(reparsed.search_engines, layer.search_engines);
}

#[test]
fn per_domain_sections_collect_validated_overrides_per_pattern() {
    let layer = parse_config_toml(
        "[per_domain.\"*.example.com\"]\n\"content.javascript.enabled\" = false\n\
         [per_domain.\"https://docs.test/*\"]\nzoom.default = \"125%\"\n\"tabs.width\" = \"bad\"\n",
    )
    .unwrap();
    assert_eq!(
        layer.per_domain["*.example.com"].get("content.javascript.enabled"),
        Some(&SettingValue::Bool(false))
    );
    assert_eq!(
        layer.per_domain["https://docs.test/*"].get("zoom.default"),
        Some(&string("125%"))
    );
    assert!(!layer.per_domain["https://docs.test/*"].contains_key("tabs.width"));
    assert_eq!(layer.warnings.len(), 1);
    assert!(layer.settings.is_empty());
}

#[test]
fn malformed_per_domain_sections_are_warned_and_skipped() {
    let not_table = parse_config_toml("per_domain = 5\n").unwrap();
    assert!(not_table.per_domain.is_empty());
    assert_eq!(not_table.warnings.len(), 1);
    let entry_not_table = parse_config_toml("[per_domain]\n\"*.a.test\" = true\n").unwrap();
    assert!(entry_not_table.per_domain.is_empty());
    assert_eq!(entry_not_table.warnings.len(), 1);
}

#[test]
fn bindings_sections_parse_commands_and_unbinds_per_mode() {
    let layer = parse_config_toml(
        "[bindings.normal]\n\"J\" = \"tab-prev\"\n\"d\" = \"\"\n\"x\" = false\n\
         [bindings.cmdline]\n\"<Ctrl-p>\" = \"completion-item-focus prev\"\n",
    )
    .unwrap();
    let normal = &layer.bindings["normal"];
    assert_eq!(normal.get("J"), Some(&Some("tab-prev".to_owned())));
    assert_eq!(normal.get("d"), Some(&None));
    assert_eq!(normal.get("x"), Some(&None));
    // Mode aliases are stored under the canonical mode name.
    assert_eq!(
        layer.bindings["command"].get("<Ctrl-p>"),
        Some(&Some("completion-item-focus prev".to_owned()))
    );
    assert!(layer.warnings.is_empty());
}

#[test]
fn quoted_bindings_mode_header_is_accepted() {
    let layer = parse_config_toml("[\"bindings.insert\"]\n\"<Escape>\" = \"mode-leave\"\n").unwrap();
    assert_eq!(
        layer.bindings["insert"].get("<Escape>"),
        Some(&Some("mode-leave".to_owned()))
    );
}

#[test]
fn bad_bindings_are_warned_and_skipped() {
    let layer =
        parse_config_toml("[bindings]\nnormal = 1\n[bindings.nosuchmode]\na = \"b\"\n[bindings.insert]\nq = 5\n")
            .unwrap();
    assert!(layer.bindings.get("insert").is_none_or(|m| m.is_empty()));
    assert_eq!(layer.warnings.len(), 3, "{:?}", layer.warnings);
}

#[test]
fn key_mappings_inside_bindings_is_a_dict_setting() {
    let layer = parse_config_toml("[bindings.key_mappings]\n\"<Ctrl-[>\" = \"<Escape>\"\n").unwrap();
    assert_eq!(
        layer.settings.get("bindings.key_mappings"),
        Some(&map(&[("<Ctrl-[>", "<Escape>")]))
    );
    assert!(layer.bindings.is_empty());
}

#[test]
fn load_toml_file_returns_none_for_missing_file_and_errors_on_bad_syntax() {
    let temp = TempDir::new("load-toml");
    let path = temp.path().join("config.toml");
    assert!(load_toml_file(&path).unwrap().is_none());
    fs::write(&path, "\"hints.uppercase\" = true\n").unwrap();
    assert_eq!(
        load_toml_file(&path).unwrap().unwrap().settings.get("hints.uppercase"),
        Some(&SettingValue::Bool(true))
    );
    fs::write(&path, "= broken").unwrap();
    let err = load_toml_file(&path).unwrap_err();
    assert!(format!("{err:#}").contains("config.toml"));
}

// Rendering

#[test]
fn render_writes_header_then_nested_unquoted_tables() {
    let mut settings = BTreeMap::new();
    settings.insert("tabs.width".to_owned(), SettingValue::Int(300));
    settings.insert("hints.chars".to_owned(), string("asdf"));
    settings.insert("hints.uppercase".to_owned(), SettingValue::Bool(true));
    settings.insert("url.start_pages".to_owned(), list(&["https://a.test"]));
    let out = render_toml_layer(AUTOCONFIG_HEADER, &settings, &BTreeMap::new(), &BTreeMap::new());
    assert!(out.starts_with(AUTOCONFIG_HEADER));
    let body: Vec<&str> = out[AUTOCONFIG_HEADER.len()..]
        .lines()
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(
        body,
        [
            "[hints]",
            "chars = \"asdf\"",
            "uppercase = true",
            "[tabs]",
            "width = 300",
            "[url]",
            "start_pages = [\"https://a.test\"]",
        ]
    );
}

#[test]
fn render_with_nothing_is_just_the_header() {
    let out = render_toml_layer(CONFIG_TOML_HEADER, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new());
    assert_eq!(out, CONFIG_TOML_HEADER);
}

#[test]
fn render_skips_empty_per_domain_and_binding_sections() {
    let mut per_domain = BTreeMap::new();
    per_domain.insert("*.a.test".to_owned(), BTreeMap::new());
    let mut bindings = BTreeMap::new();
    bindings.insert("normal".to_owned(), BTreeMap::new());
    let out = render_toml_layer("", &BTreeMap::new(), &per_domain, &bindings);
    assert_eq!(out, "");
}

#[test]
fn render_round_trips_settings_dicts_per_domain_and_bindings() {
    let mut settings = BTreeMap::new();
    settings.insert("tabs.width".to_owned(), SettingValue::Int(260));
    settings.insert("zoom.default".to_owned(), string("110%"));
    settings.insert("url.start_pages".to_owned(), list(&["https://a.test", "b \"q\" \\ c"]));
    settings.insert(
        "url.searchengines".to_owned(),
        map(&[("DEFAULT", "https://s.test/?q={}"), ("x y", "z")]),
    );
    let mut per_domain = BTreeMap::new();
    let mut overrides = BTreeMap::new();
    overrides.insert("content.javascript.enabled".to_owned(), SettingValue::Bool(false));
    overrides.insert(
        "url.searchengines".to_owned(),
        map(&[("DEFAULT", "https://local.test/{}")]),
    );
    per_domain.insert("https://a.test/*".to_owned(), overrides);
    let mut bindings = BTreeMap::new();
    let mut normal = BTreeMap::new();
    normal.insert("J".to_owned(), Some("tab-prev".to_owned()));
    normal.insert("<Ctrl-x>".to_owned(), None);
    bindings.insert("normal".to_owned(), normal);

    let out = render_toml_layer(AUTOCONFIG_HEADER, &settings, &per_domain, &bindings);
    let parsed = parse_config_toml(&out).unwrap();
    assert!(parsed.warnings.is_empty(), "{:?}\n{out}", parsed.warnings);
    assert_eq!(parsed.settings, settings);
    assert_eq!(parsed.per_domain, per_domain);
    assert_eq!(parsed.bindings, bindings);
}

// Atomic writes

#[test]
fn write_atomic_creates_parents_replaces_content_and_leaves_no_temp_files() {
    let temp = TempDir::new("atomic");
    let path = temp.path().join("a").join("b").join("autoconfig.toml");
    write_atomic(&path, "one\n").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "one\n");
    write_atomic(&path, "two\n").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "two\n");
    let names: Vec<_> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["autoconfig.toml"]);
}

#[test]
fn write_atomic_failure_keeps_the_original_and_cleans_up() {
    let temp = TempDir::new("atomic-fail");
    // Renaming a file onto a non-empty directory fails, which exercises the cleanup path.
    let target = temp.path().join("target");
    fs::create_dir_all(target.join("child")).unwrap();
    assert!(write_atomic(&target, "data").is_err());
    assert!(target.join("child").is_dir());
    let names: Vec<_> = fs::read_dir(temp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from("target")]);
}
