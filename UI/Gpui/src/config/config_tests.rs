/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for `Config`: layer precedence, per-domain overrides, mutation commands, autoconfig write-back,
//! `:config-write-toml`, and the typed accessors.

use std::fs;

use super::test_support::TempDir;
use super::*;

fn s(text: &str) -> SettingValue {
    SettingValue::String(text.to_owned())
}

fn list(items: &[&str]) -> SettingValue {
    SettingValue::StringList(items.iter().map(|item| (*item).to_owned()).collect())
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[test]
fn new_config_holds_schema_defaults_and_is_clean() {
    let temp = TempDir::new("cfg-new");
    let cfg = Config::new(temp.paths());
    assert_eq!(cfg.get("tabs.width"), Some(SettingValue::Int(220)));
    assert!(!cfg.is_dirty());
    assert!(cfg.load_warnings().is_empty());
    assert!(cfg.system_prefers_dark());
    assert!(cfg.per_domain_overrides().is_empty());
    assert!(cfg.all_bindings().is_empty());
    assert!(cfg.effective_non_default_values().is_empty());
    assert_eq!(cfg.get("no.such.setting"), None);
}

#[test]
fn load_without_any_files_yields_defaults() {
    let temp = TempDir::new("cfg-empty");
    let cfg = Config::load(temp.paths()).unwrap();
    assert_eq!(cfg.get_int("tabs.width"), 220);
    assert!(
        !temp.paths().autoconfig_toml.exists(),
        "load must not create autoconfig.toml"
    );
}

#[test]
fn config_toml_overrides_autoconfig_which_overrides_defaults() {
    let temp = TempDir::new("cfg-layers");
    let paths = temp.paths();
    write(
        &paths.autoconfig_toml,
        "\"tabs.width\" = 300\n\"hints.chars\" = \"qwer\"\n[bindings.normal]\n\"x\" = \"auto-cmd\"\n\"y\" = \"auto-y\"\n",
    );
    write(
        &paths.config_toml,
        "\"tabs.width\" = 400\n[bindings.normal]\n\"x\" = \"user-cmd\"\n",
    );
    let cfg = Config::load(paths).unwrap();
    assert_eq!(cfg.get_int("tabs.width"), 400, "config.toml wins over autoconfig.toml");
    assert_eq!(cfg.hints_chars(), "qwer", "autoconfig.toml wins over the default");
    assert!(
        cfg.get_bool("scrolling.smooth"),
        "untouched settings keep their default"
    );
    let normal = cfg.bindings(Mode::Normal).unwrap();
    assert_eq!(normal.get("x"), Some(&Some("user-cmd".to_owned())));
    assert_eq!(normal.get("y"), Some(&Some("auto-y".to_owned())));
}

#[test]
fn per_domain_from_config_toml_overrides_autoconfig_for_same_pattern() {
    let temp = TempDir::new("cfg-pd-layers");
    let paths = temp.paths();
    write(
        &paths.autoconfig_toml,
        "[per_domain.\"example.com\"]\n\"content.javascript.enabled\" = false\n\"zoom.default\" = \"90%\"\n",
    );
    write(
        &paths.config_toml,
        "[per_domain.\"example.com\"]\n\"content.javascript.enabled\" = true\n",
    );
    let cfg = Config::load(paths).unwrap();
    let overrides = cfg.per_domain_overrides().get("example.com").unwrap();
    assert_eq!(
        overrides.get("content.javascript.enabled"),
        Some(&SettingValue::Bool(true))
    );
    assert_eq!(overrides.get("zoom.default"), Some(&s("90%")));
}

#[test]
fn load_fails_on_malformed_toml_and_reports_the_file() {
    let temp = TempDir::new("cfg-bad");
    let paths = temp.paths();
    write(&paths.config_toml, "this is = = not toml\n");
    let error = format!("{:#}", Config::load(paths.clone()).unwrap_err());
    assert!(error.contains("config.toml"), "{error}");
}

#[test]
fn load_collects_warnings_for_invalid_values_and_keeps_defaults() {
    let temp = TempDir::new("cfg-warn");
    let paths = temp.paths();
    write(
        &paths.config_toml,
        "\"tabs.width\" = \"wide\"\n\"tabs.position\" = \"diagonal\"\n",
    );
    let cfg = Config::load(paths).unwrap();
    assert_eq!(cfg.load_warnings().len(), 2, "{:?}", cfg.load_warnings());
    assert_eq!(cfg.get_int("tabs.width"), 220);
    assert_eq!(cfg.get_str("tabs.position"), "left");
}

#[test]
fn reload_picks_up_edits_drops_removed_keys_and_keeps_system_preference() {
    let temp = TempDir::new("cfg-reload");
    let paths = temp.paths();
    write(&paths.config_toml, "\"tabs.width\" = 260\n");
    let mut cfg = Config::load(paths.clone()).unwrap();
    cfg.set_system_prefers_dark(false);
    cfg.set("hints.uppercase", SettingValue::Bool(true), None).unwrap();
    assert!(cfg.is_dirty());

    write(&paths.config_toml, "\"tabs.position\" = \"right\"\n");
    cfg.reload().unwrap();
    assert_eq!(cfg.get_int("tabs.width"), 220, "removed key falls back to default");
    assert_eq!(cfg.tab_position(), TabPosition::Right);
    assert!(
        !cfg.hints_uppercase(),
        "unsaved runtime changes are discarded by reload"
    );
    assert!(!cfg.is_dirty());
    assert!(!cfg.system_prefers_dark());
}

#[test]
fn set_validates_marks_dirty_and_rejects_unknown_or_bad_values() {
    let temp = TempDir::new("cfg-set");
    let mut cfg = Config::new(temp.paths());
    cfg.set("tabs.width", SettingValue::Int(300), None).unwrap();
    assert!(cfg.is_dirty());
    assert_eq!(cfg.tab_width(), 300);
    assert!(cfg.set("no.such.setting", SettingValue::Bool(true), None).is_err());
    assert!(cfg.set("tabs.width", s("wide"), None).is_err());
    assert!(cfg.set("tabs.position", s("diagonal"), None).is_err());
    assert_eq!(cfg.tab_width(), 300, "failed set keeps the old value");
}

#[test]
fn set_from_str_parses_by_schema_type() {
    let temp = TempDir::new("cfg-setstr");
    let mut cfg = Config::new(temp.paths());
    assert_eq!(
        cfg.set_from_str("tabs.width", "321", None).unwrap(),
        SettingValue::Int(321)
    );
    assert_eq!(
        cfg.set_from_str("scrolling.smooth", "false", None).unwrap(),
        SettingValue::Bool(false)
    );
    cfg.set_from_str("url.start_pages", "[\"https://a.test\",\"https://b.test\"]", None)
        .unwrap();
    assert_eq!(
        cfg.start_pages(),
        ["https://a.test".to_owned(), "https://b.test".to_owned()]
    );
    assert!(cfg.set_from_str("tabs.width", "abc", None).is_err());
    assert!(cfg.set_from_str("bogus", "1", None).is_err());
}

#[test]
fn set_with_pattern_only_affects_matching_urls() {
    let temp = TempDir::new("cfg-pattern");
    let mut cfg = Config::new(temp.paths());
    cfg.set_from_str("content.javascript.enabled", "false", Some("*.example.org"))
        .unwrap();
    assert!(!cfg.get_bool_for_url("content.javascript.enabled", "https://www.example.org/x"));
    assert!(!cfg.get_bool_for_url("content.javascript.enabled", "https://example.org/"));
    assert!(cfg.get_bool_for_url("content.javascript.enabled", "https://other.test/"));
    assert!(cfg.get_bool("content.javascript.enabled"), "global value is unchanged");
    assert!(
        cfg.set("content.javascript.enabled", s("maybe"), Some("x.test"))
            .is_err()
    );
}

#[test]
fn get_for_url_prefers_the_most_specific_pattern() {
    let temp = TempDir::new("cfg-specific");
    let mut cfg = Config::new(temp.paths());
    let name = "zoom.default";
    cfg.set_for_pattern(name, s("110%"), "*.example.com").unwrap();
    cfg.set_for_pattern(name, s("120%"), "*://www.example.com/*").unwrap();
    cfg.set_for_pattern(name, s("130%"), "https://www.example.com").unwrap();
    cfg.set_for_pattern(name, s("140%"), "https://www.example.com/page")
        .unwrap();

    assert_eq!(cfg.get_str_for_url(name, "https://www.example.com/page"), "140%");
    assert_eq!(cfg.get_str_for_url(name, "https://www.example.com/"), "130%");
    assert_eq!(cfg.get_str_for_url(name, "http://www.example.com/other"), "120%");
    assert_eq!(cfg.get_str_for_url(name, "https://mail.example.com/"), "110%");
    assert_eq!(cfg.get_str_for_url(name, "https://unrelated.test/"), "100%");
}

#[test]
fn get_for_url_ignores_patterns_without_the_setting() {
    let temp = TempDir::new("cfg-pd-other");
    let mut cfg = Config::new(temp.paths());
    cfg.set_for_pattern("zoom.default", s("150%"), "https://example.com/page")
        .unwrap();
    cfg.set_for_pattern("content.javascript.enabled", SettingValue::Bool(false), "*.example.com")
        .unwrap();
    assert!(!cfg.get_bool_for_url("content.javascript.enabled", "https://example.com/page"));
}

#[test]
fn pattern_specificity_tiers() {
    assert_eq!(
        pattern_specificity("https://a.test/p", "https://a.test/p").map(|s| s.0),
        Some(4)
    );
    assert_eq!(
        pattern_specificity("https://a.test", "https://a.test/p").map(|s| s.0),
        Some(3)
    );
    assert_eq!(
        pattern_specificity("https://a.test/", "https://a.test/").map(|s| s.0),
        Some(3)
    );
    assert_eq!(
        pattern_specificity("a.test", "https://a.test:8080/p").map(|s| s.0),
        Some(3)
    );
    assert_eq!(
        pattern_specificity("https://a.test/*", "https://a.test/p").map(|s| s.0),
        Some(2)
    );
    assert_eq!(
        pattern_specificity("*://a.test/*", "http://a.test/p").map(|s| s.0),
        Some(2)
    );
    assert_eq!(
        pattern_specificity("*.a.test", "https://x.y.a.test/").map(|s| s.0),
        Some(1)
    );
    assert_eq!(
        pattern_specificity("*://*.a.test/*", "https://x.a.test/q").map(|s| s.0),
        Some(1)
    );
    assert_eq!(
        pattern_specificity("*a.test/p*", "https://a.test/page").map(|s| s.0),
        Some(0)
    );
}

#[test]
fn pattern_matching_rejects_near_misses() {
    assert!(
        !url_matches_pattern("https://a.test", "http://a.test/"),
        "scheme must match"
    );
    assert!(!url_matches_pattern("https://a.test/p", "https://a.test/q"));
    assert!(
        !url_matches_pattern("a.test", "https://b.a.test/"),
        "bare host is exact"
    );
    assert!(
        !url_matches_pattern("*.a.test", "https://evila.test/"),
        "subdomain needs a dot boundary"
    );
    assert!(!url_matches_pattern("https://a.test/*", "https://b.test/x"));
    assert!(!url_matches_pattern("", "https://a.test/"));
    assert!(!url_matches_pattern("a.test", ""));
    assert!(
        !url_matches_pattern("a.test:8080", "https://a.test:9090/"),
        "explicit port must match"
    );
}

#[test]
fn pattern_matching_is_case_insensitive_for_scheme_and_host() {
    assert!(url_matches_pattern("HTTPS://Example.COM", "https://example.com/"));
    assert!(url_matches_pattern("*.Example.com", "https://WWW.example.com/"));
    assert!(
        url_matches_pattern("  example.com  ", "https://example.com/"),
        "patterns are trimmed"
    );
}

#[test]
fn pattern_matching_handles_ports_and_ipv6_hosts() {
    assert!(url_matches_pattern("localhost", "http://localhost:3000/"));
    assert!(url_matches_pattern("localhost:3000", "http://localhost:3000/x"));
    assert!(url_matches_pattern("[::1]", "http://[::1]:8080/"));
    assert!(url_matches_pattern("[::1]:8080", "http://[::1]:8080/"));
    assert!(!url_matches_pattern("[::1]:8080", "http://[::1]:9090/"));
    assert!(url_matches_pattern("*://[::1]/*", "http://[::1]:8080/a"));
    assert!(url_matches_pattern("*://localhost:3000/*", "http://localhost:3000/a"));
    assert!(!url_matches_pattern("*://localhost:3000/*", "http://localhost:4000/a"));
}

#[test]
fn unset_resets_global_to_default_and_removes_from_autoconfig() {
    let temp = TempDir::new("cfg-unset");
    let paths = temp.paths();
    let mut cfg = Config::new(paths.clone());
    cfg.set("tabs.width", SettingValue::Int(300), None).unwrap();
    cfg.save_autoconfig().unwrap();
    cfg.unset_setting("tabs.width", None).unwrap();
    assert_eq!(cfg.tab_width(), 220);
    assert!(cfg.is_dirty());
    cfg.save_autoconfig().unwrap();
    assert!(
        !fs::read_to_string(&paths.autoconfig_toml)
            .unwrap()
            .contains("tabs.width")
    );
    assert!(cfg.unset_setting("no.such.setting", None).is_err());
}

#[test]
fn unset_with_pattern_removes_only_that_override_and_empty_sections() {
    let temp = TempDir::new("cfg-unset-pd");
    let paths = temp.paths();
    let mut cfg = Config::new(paths.clone());
    cfg.set_for_pattern("zoom.default", s("120%"), "a.test").unwrap();
    cfg.set_for_pattern("content.javascript.enabled", SettingValue::Bool(false), "a.test")
        .unwrap();
    cfg.unset_setting("zoom.default", Some("a.test")).unwrap();
    assert_eq!(cfg.get_str_for_url("zoom.default", "https://a.test/"), "100%");
    assert!(!cfg.get_bool_for_url("content.javascript.enabled", "https://a.test/"));
    cfg.unset_setting("content.javascript.enabled", Some("a.test")).unwrap();
    assert!(cfg.per_domain_overrides().is_empty());
    cfg.save_autoconfig().unwrap();
    assert!(
        !fs::read_to_string(&paths.autoconfig_toml)
            .unwrap()
            .contains("per_domain")
    );
    cfg.unset_setting("zoom.default", Some("never.set")).unwrap();
}

#[test]
fn cycle_setting_advances_and_wraps() {
    let temp = TempDir::new("cfg-cycle");
    let mut cfg = Config::new(temp.paths());
    // The default "left" is the second choice, so cycling starts at "bottom".
    let choices = ["top", "left", "bottom"];
    assert_eq!(
        cfg.cycle_setting_strs("tabs.position", &choices, None).unwrap(),
        s("bottom")
    );
    assert_eq!(
        cfg.cycle_setting_strs("tabs.position", &choices, None).unwrap(),
        s("top")
    );
    assert_eq!(
        cfg.cycle_setting_strs("tabs.position", &choices, None).unwrap(),
        s("left")
    );
    assert_eq!(
        cfg.cycle_setting_strs("tabs.position", &choices, None).unwrap(),
        s("bottom")
    );
    assert_eq!(cfg.tab_position(), TabPosition::Bottom);
}

#[test]
fn cycle_setting_starts_at_first_when_current_is_not_a_choice() {
    let temp = TempDir::new("cfg-cycle-start");
    let mut cfg = Config::new(temp.paths());
    assert_eq!(
        cfg.cycle_setting_strs("tabs.position", &["top", "right"], None)
            .unwrap(),
        s("top")
    );
    assert_eq!(
        cfg.cycle_setting_strs("scrolling.smooth", &["true", "false"], None)
            .unwrap(),
        SettingValue::Bool(false),
        "default true is a choice, so the next one is picked"
    );
}

#[test]
fn cycle_setting_rejects_empty_and_invalid_choices_without_change() {
    let temp = TempDir::new("cfg-cycle-bad");
    let mut cfg = Config::new(temp.paths());
    assert!(cfg.cycle_setting("tabs.position", &[], None).is_err());
    assert!(
        cfg.cycle_setting_strs("tabs.position", &["top", "diagonal"], None)
            .is_err()
    );
    assert!(cfg.cycle_setting_strs("no.such", &["a"], None).is_err());
    assert_eq!(cfg.tab_position(), TabPosition::Left);
    assert!(!cfg.is_dirty());
}

#[test]
fn cycle_setting_per_pattern_uses_the_pattern_value() {
    let temp = TempDir::new("cfg-cycle-pd");
    let mut cfg = Config::new(temp.paths());
    let choices = ["true", "false"];
    cfg.cycle_setting_strs("content.javascript.enabled", &choices, Some("a.test"))
        .unwrap();
    assert!(!cfg.get_bool_for_url("content.javascript.enabled", "https://a.test/"));
    cfg.cycle_setting_strs("content.javascript.enabled", &choices, Some("a.test"))
        .unwrap();
    assert!(cfg.get_bool_for_url("content.javascript.enabled", "https://a.test/"));
    assert!(cfg.get_bool("content.javascript.enabled"));
}

#[test]
fn dict_add_and_remove_edit_one_key() {
    let temp = TempDir::new("cfg-dict");
    let mut cfg = Config::new(temp.paths());
    let before = cfg.search_engines().unwrap().len();
    cfg.dict_add("url.searchengines", "ddg", "https://duckduckgo.com/?q={}", None)
        .unwrap();
    assert_eq!(cfg.search_engines().unwrap().len(), before + 1);
    cfg.dict_add("url.searchengines", "ddg", "https://ddg.test/?q={}", None)
        .unwrap();
    assert_eq!(
        cfg.search_engines().unwrap().get("ddg").map(String::as_str),
        Some("https://ddg.test/?q={}")
    );
    assert!(cfg.dict_remove("url.searchengines", "ddg", None).unwrap());
    assert!(!cfg.dict_remove("url.searchengines", "ddg", None).unwrap());
    assert_eq!(cfg.search_engines().unwrap().len(), before);
}

#[test]
fn per_site_darkmode_takes_precedence_over_domain() {
    let mut cfg = Config::new(ConfigPaths::from_dirs(
        PathBuf::from("/tmp/fret-dm-cfg"),
        PathBuf::from("/tmp/fret-dm-data"),
    ));
    cfg.set("colors.webpage.darkmode.enabled", SettingValue::Bool(false), None)
        .unwrap();
    cfg.set_for_pattern(
        "colors.webpage.darkmode.enabled",
        SettingValue::Bool(true),
        "docs.example.com",
    )
    .unwrap();
    cfg.set_for_pattern(
        "colors.webpage.darkmode.enabled",
        SettingValue::Bool(false),
        "*.example.com",
    )
    .unwrap();
    assert!(cfg.get_bool_for_url("colors.webpage.darkmode.enabled", "https://docs.example.com/"));
    assert!(!cfg.get_bool_for_url("colors.webpage.darkmode.enabled", "https://www.example.com/"));
}

#[test]
fn url_searchengines_uses_vimium_c_syntax() {
    let mut cfg = Config::new(ConfigPaths::from_dirs(
        PathBuf::from("/tmp/fret-se-cfg"),
        PathBuf::from("/tmp/fret-se-data"),
    ));
    cfg.dict_add(
        "url.searchengines",
        "g|gg",
        "https://g.example/?q=$s blank=https://g.example/ Google",
        None,
    )
    .unwrap();
    let engine = cfg.search_engine("gg").unwrap();
    assert_eq!(engine.name, "Google");
    assert_eq!(engine.search_url("a b"), "https://g.example/?q=a+b");
    assert_eq!(engine.search_url(""), "https://g.example/");
}

#[test]
fn dict_commands_reject_non_dict_and_unknown_settings() {
    let temp = TempDir::new("cfg-dict-bad");
    let mut cfg = Config::new(temp.paths());
    assert!(cfg.dict_add("tabs.width", "k", "v", None).is_err());
    assert!(cfg.dict_remove("tabs.width", "k", None).is_err());
    assert!(cfg.dict_add("no.such", "k", "v", None).is_err());
    assert!(cfg.dict_remove("no.such", "k", None).is_err());
}

#[test]
fn dict_remove_of_missing_key_does_not_mark_dirty() {
    let temp = TempDir::new("cfg-dict-clean");
    let mut cfg = Config::new(temp.paths());
    assert!(!cfg.dict_remove("aliases", "never-defined", None).unwrap());
    assert!(!cfg.is_dirty());
}

#[test]
fn list_add_and_remove_edit_items() {
    let temp = TempDir::new("cfg-list");
    let mut cfg = Config::new(temp.paths());
    cfg.set("url.start_pages", list(&["https://a.test"]), None).unwrap();
    cfg.list_add("url.start_pages", "https://b.test", None).unwrap();
    cfg.list_add("url.start_pages", "https://a.test", None).unwrap();
    assert_eq!(cfg.start_pages().len(), 3, "list-add appends even duplicates");
    assert!(cfg.list_remove("url.start_pages", "https://a.test", None).unwrap());
    assert_eq!(
        cfg.start_pages(),
        ["https://b.test".to_owned()],
        "list-remove removes every match"
    );
    assert!(!cfg.list_remove("url.start_pages", "https://a.test", None).unwrap());
}

#[test]
fn list_commands_reject_non_list_unknown_and_invalid_enum_items() {
    let temp = TempDir::new("cfg-list-bad");
    let mut cfg = Config::new(temp.paths());
    assert!(cfg.list_add("tabs.width", "x", None).is_err());
    assert!(cfg.list_remove("tabs.width", "x", None).is_err());
    assert!(cfg.list_add("no.such", "x", None).is_err());
    assert!(cfg.list_remove("no.such", "x", None).is_err());
    let enum_list = all_settings()
        .iter()
        .find(|meta| matches!(meta.setting_type, SettingType::EnumList(_)))
        .expect("schema has an enum list");
    assert!(cfg.list_add(enum_list.name, "definitely-not-allowed", None).is_err());
}

#[test]
fn list_and_dict_edits_with_pattern_start_from_global_value() {
    let temp = TempDir::new("cfg-list-pd");
    let mut cfg = Config::new(temp.paths());
    cfg.set("url.start_pages", list(&["https://a.test"]), None).unwrap();
    cfg.list_add("url.start_pages", "https://b.test", Some("x.test"))
        .unwrap();
    let overrides = cfg.per_domain_overrides().get("x.test").unwrap();
    assert_eq!(
        overrides.get("url.start_pages"),
        Some(&list(&["https://a.test", "https://b.test"]))
    );
    assert_eq!(cfg.start_pages().len(), 1);
}

#[test]
fn save_autoconfig_writes_only_runtime_changes_and_round_trips() {
    let temp = TempDir::new("cfg-roundtrip");
    let paths = temp.paths();
    write(&paths.config_toml, "\"tabs.width\" = 400\n");
    let mut cfg = Config::load(paths.clone()).unwrap();
    cfg.set("hints.chars", s("asdf"), None).unwrap();
    cfg.set("url.start_pages", list(&["https://a.test"]), None).unwrap();
    cfg.dict_add("aliases", "x", "close", None).unwrap();
    cfg.set_for_pattern("content.javascript.enabled", SettingValue::Bool(false), "*.b.test")
        .unwrap();
    cfg.bind(Mode::Normal, "gx", "open -t");
    cfg.unbind(Mode::Insert, "<Ctrl-e>");
    cfg.save_autoconfig().unwrap();
    assert!(!cfg.is_dirty());

    let text = fs::read_to_string(&paths.autoconfig_toml).unwrap();
    assert!(text.starts_with(AUTOCONFIG_HEADER));
    assert!(
        !text.contains("tabs.width"),
        "config.toml values never leak into autoconfig.toml"
    );
    assert_eq!(
        fs::read_to_string(&paths.config_toml).unwrap(),
        "\"tabs.width\" = 400\n"
    );

    let reloaded = Config::load(paths).unwrap();
    assert_eq!(reloaded.hints_chars(), "asdf");
    assert_eq!(reloaded.start_pages(), ["https://a.test".to_owned()]);
    assert_eq!(reloaded.aliases().unwrap().get("x").map(String::as_str), Some("close"));
    assert!(!reloaded.get_bool_for_url("content.javascript.enabled", "https://c.b.test/"));
    assert_eq!(
        reloaded.bindings(Mode::Normal).unwrap().get("gx"),
        Some(&Some("open -t".to_owned()))
    );
    assert_eq!(reloaded.bindings(Mode::Insert).unwrap().get("<Ctrl-e>"), Some(&None));
    assert_eq!(reloaded.tab_width(), 400);
    assert!(reloaded.load_warnings().is_empty(), "{:?}", reloaded.load_warnings());
}

#[test]
fn save_autoconfig_is_idempotent() {
    let temp = TempDir::new("cfg-idem");
    let paths = temp.paths();
    let mut cfg = Config::new(paths.clone());
    cfg.set("tabs.position", s("top"), None).unwrap();
    cfg.save_autoconfig().unwrap();
    let first = fs::read_to_string(&paths.autoconfig_toml).unwrap();
    let mut reloaded = Config::load(paths.clone()).unwrap();
    reloaded.save_autoconfig().unwrap();
    assert_eq!(fs::read_to_string(&paths.autoconfig_toml).unwrap(), first);
}

#[test]
fn bind_and_unbind_override_each_other_and_mark_dirty() {
    let temp = TempDir::new("cfg-bind");
    let mut cfg = Config::new(temp.paths());
    assert!(cfg.bindings(Mode::Normal).is_none());
    cfg.bind(Mode::Normal, "J", "tab-next");
    assert!(cfg.is_dirty());
    cfg.unbind(Mode::Normal, "J");
    assert_eq!(cfg.bindings(Mode::Normal).unwrap().get("J"), Some(&None));
    cfg.bind(Mode::Normal, "J", "tab-prev");
    assert_eq!(
        cfg.bindings(Mode::Normal).unwrap().get("J"),
        Some(&Some("tab-prev".to_owned()))
    );
    assert_eq!(cfg.all_bindings().len(), 1);
}

#[test]
fn write_config_toml_dumps_effective_values_and_reloads_identically() {
    let temp = TempDir::new("cfg-write");
    let paths = temp.paths();
    write(&paths.autoconfig_toml, "\"tabs.position\" = \"right\"\n");
    let mut cfg = Config::load(paths.clone()).unwrap();
    cfg.set("tabs.width", SettingValue::Int(300), None).unwrap();
    cfg.set_for_pattern("zoom.default", s("125%"), "a.test").unwrap();
    cfg.bind(Mode::Normal, "gx", "open -t");

    let written = cfg.write_config_toml().unwrap();
    assert_eq!(written, paths.config_toml);
    let text = fs::read_to_string(&written).unwrap();
    assert!(text.starts_with(CONFIG_TOML_HEADER));
    assert!(!text.contains("scrolling.smooth"), "defaults are not dumped");

    fs::remove_file(&paths.autoconfig_toml).unwrap();
    let reloaded = Config::load(paths).unwrap();
    assert_eq!(reloaded.tab_position(), TabPosition::Right);
    assert_eq!(reloaded.tab_width(), 300);
    assert_eq!(reloaded.get_str_for_url("zoom.default", "https://a.test/"), "125%");
    assert_eq!(
        reloaded.bindings(Mode::Normal).unwrap().get("gx"),
        Some(&Some("open -t".to_owned()))
    );
}

#[test]
fn write_config_toml_to_custom_path_leaves_config_toml_alone() {
    let temp = TempDir::new("cfg-write-to");
    let paths = temp.paths();
    let mut cfg = Config::new(paths.clone());
    cfg.set("tabs.width", SettingValue::Int(301), None).unwrap();
    let target = temp.path().join("out").join("dump.toml");
    cfg.write_config_toml_to(&target).unwrap();
    assert!(fs::read_to_string(&target).unwrap().contains("301"));
    assert!(!paths.config_toml.exists());
    assert_eq!(cfg.render_config_toml(), fs::read_to_string(&target).unwrap());
}

#[test]
fn available_themes_lists_builtins_auto_and_custom_sorted_without_duplicates() {
    let temp = TempDir::new("cfg-themes");
    let paths = temp.paths();
    write(&paths.themes_dir.join("ocean.toml"), "[palette]\nbase = \"#102030\"\n");
    let mut cfg = Config::load(paths).unwrap();
    cfg.define_theme("nord", ThemeSpec::default());
    cfg.define_theme("zzz", ThemeSpec::default());
    let names = cfg.available_themes();
    for builtin in BUILTIN_THEME_NAMES {
        assert!(names.iter().any(|name| name == builtin), "{builtin}");
    }
    assert!(names.contains(&"ocean".to_owned()));
    assert_eq!(names.iter().filter(|name| *name == "nord").count(), 1);
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
}

#[test]
fn enum_accessors_map_every_value_and_fall_back() {
    let temp = TempDir::new("cfg-accessors");
    let mut cfg = Config::new(temp.paths());
    for (value, expected) in [
        ("left", TabPosition::Left),
        ("right", TabPosition::Right),
        ("top", TabPosition::Top),
        ("bottom", TabPosition::Bottom),
    ] {
        cfg.set("tabs.position", s(value), None).unwrap();
        assert_eq!(cfg.tab_position(), expected);
    }
    for (value, expected) in [("top", StatusbarPosition::Top), ("bottom", StatusbarPosition::Bottom)] {
        cfg.set("statusbar.position", s(value), None).unwrap();
        assert_eq!(cfg.statusbar_position(), expected);
    }
    for (value, expected) in [
        ("tab", OpenTarget::Tab),
        ("tab-bg", OpenTarget::TabBg),
        ("window", OpenTarget::Window),
    ] {
        cfg.set("new_instance_open_target", s(value), None).unwrap();
        assert_eq!(cfg.new_instance_open_target(), expected);
    }
}

#[test]
fn typed_accessors_read_their_settings() {
    let temp = TempDir::new("cfg-typed");
    let mut cfg = Config::new(temp.paths());
    cfg.set("session.auto_save_interval", SettingValue::Int(5000), None)
        .unwrap();
    cfg.set("session.auto_save", SettingValue::Bool(true), None).unwrap();
    cfg.set("session.default_name", s("work"), None).unwrap();
    cfg.set("messages.timeout", SettingValue::Int(1234), None).unwrap();
    cfg.set("ui.theme", s("nord"), None).unwrap();
    assert_eq!(cfg.auto_save_interval_ms(), 5000);
    assert!(cfg.auto_save_session());
    assert_eq!(cfg.session_default_name(), "work");
    assert_eq!(cfg.messages_timeout_ms(), 1234);
    assert_eq!(cfg.theme_name(), "nord");
    assert_eq!(cfg.get_int("no.such"), 0);
    assert_eq!(cfg.get_str("no.such"), "");
    assert!(cfg.get_string_list("no.such").is_empty());
    assert!(cfg.get_string_map("no.such").is_none());
}

#[test]
fn theme_resolves_through_config_values_and_system_preference() {
    let temp = TempDir::new("cfg-theme");
    let mut cfg = Config::new(temp.paths());
    cfg.set("ui.theme", s("auto"), None).unwrap();
    cfg.set("ui.auto_theme.dark", s("nord"), None).unwrap();
    cfg.set("ui.auto_theme.light", s("riptide-light"), None).unwrap();
    // The fonts come from fonts.*, not from the theme.
    let colors = |cfg: &Config| ResolvedTheme {
        fonts: Default::default(),
        ..cfg.theme()
    };
    cfg.set_system_prefers_dark(true);
    assert_eq!(colors(&cfg), builtin_theme("nord").unwrap());
    cfg.set_system_prefers_dark(false);
    assert_eq!(colors(&cfg), builtin_theme("riptide-light").unwrap());
}
