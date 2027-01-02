/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for the settings schema: every setting's name, type, default and range, plus validation,
//! coercion, `:set` text parsing, color parsing, and the `--lua-types` output.

use super::*;

fn s(text: &str) -> SettingValue {
    SettingValue::String(text.to_owned())
}

fn list(items: &[&str]) -> SettingValue {
    SettingValue::StringList(items.iter().map(|item| (*item).to_owned()).collect())
}

fn names_of(kind: fn(&SettingType) -> bool) -> Vec<&'static SettingMeta> {
    all_settings().iter().filter(|meta| kind(&meta.setting_type)).collect()
}

#[test]
fn schema_matches_expected_names_types_defaults_and_ranges() {
    let actual: Vec<(String, String, String, String, String)> = all_settings()
        .iter()
        .map(|meta| {
            (
                meta.name.to_owned(),
                format!("{:?}", meta.setting_type),
                format!("{:?}", meta.default),
                format!("{:?}", meta.min_int),
                format!("{:?}", meta.max_int),
            )
        })
        .collect();
    let expected: Vec<(String, String, String, String, String)> = EXPECTED_SCHEMA
        .iter()
        .map(|(n, t, d, lo, hi)| ((*n).into(), (*t).into(), (*d).into(), (*lo).into(), (*hi).into()))
        .collect();
    for (a, e) in actual.iter().zip(&expected) {
        assert_eq!(a, e);
    }
    assert_eq!(actual.len(), expected.len(), "setting count changed");
}

#[test]
fn setting_names_are_unique_and_indexed() {
    let names: Vec<&str> = setting_names().collect();
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "duplicate setting names");
    for name in &names {
        assert_eq!(setting_meta(name).map(|meta| meta.name), Some(*name));
    }
    assert!(setting_meta("no.such.setting").is_none());
    assert!(setting_meta("").is_none());
    assert!(setting_meta("TABS.WIDTH").is_none(), "names are case-sensitive");
}

#[test]
fn every_setting_has_a_description() {
    for meta in all_settings() {
        assert!(!meta.description.trim().is_empty(), "{}", meta.name);
    }
}

#[test]
fn default_values_cover_every_setting_with_its_default() {
    let defaults = default_values();
    assert_eq!(defaults.len(), all_settings().len());
    for meta in all_settings() {
        assert_eq!(defaults.get(meta.name), Some(&meta.default), "{}", meta.name);
    }
}

#[test]
fn every_default_passes_its_own_validation_unchanged() {
    for meta in all_settings() {
        let validated = validate_and_coerce(meta.name, meta.default.clone())
            .unwrap_or_else(|error| panic!("{}: {error:#}", meta.name));
        assert_eq!(validated, meta.default, "{}", meta.name);
    }
}

#[test]
fn defaults_respect_their_ranges_and_ranges_are_ordered() {
    for meta in all_settings() {
        if let (Some(lo), Some(hi)) = (meta.min_int, meta.max_int) {
            assert!(lo <= hi, "{}", meta.name);
        }
        if meta.min_int.is_some() || meta.max_int.is_some() {
            assert_eq!(
                meta.setting_type,
                SettingType::Int,
                "{} has a range but is not an int",
                meta.name
            );
        }
    }
}

#[test]
fn enum_choices_are_lowercase_unique_and_include_the_default() {
    for meta in all_settings() {
        let (SettingType::Enum(allowed) | SettingType::EnumList(allowed)) = meta.setting_type else {
            continue;
        };
        assert!(!allowed.is_empty(), "{}", meta.name);
        let mut unique = allowed.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), allowed.len(), "{} has duplicate choices", meta.name);
        for choice in allowed {
            assert_eq!(
                *choice,
                choice.trim().to_ascii_lowercase(),
                "{}: choice '{choice}'",
                meta.name
            );
        }
        if let SettingType::Enum(_) = meta.setting_type {
            let default = meta.default.as_str().unwrap();
            assert!(allowed.contains(&default), "{} default '{default}'", meta.name);
        }
    }
}

#[test]
fn bool_settings_accept_bools_and_true_false_text_only() {
    for meta in names_of(|t| *t == SettingType::Bool) {
        let name = meta.name;
        assert_eq!(
            validate_and_coerce(name, SettingValue::Bool(true)).unwrap(),
            SettingValue::Bool(true)
        );
        assert_eq!(
            validate_and_coerce(name, s(" FALSE ")).unwrap(),
            SettingValue::Bool(false)
        );
        assert!(validate_and_coerce(name, s("yes")).is_err(), "{name}");
        assert!(validate_and_coerce(name, SettingValue::Int(1)).is_err(), "{name}");
        for (text, expected) in [("true", true), ("1", true), ("yes", true), ("On", true)] {
            assert_eq!(parse_setting_value(name, text).unwrap(), SettingValue::Bool(expected));
        }
        for text in ["false", "0", "no", "OFF"] {
            assert_eq!(parse_setting_value(name, text).unwrap(), SettingValue::Bool(false));
        }
        assert!(parse_setting_value(name, "maybe").is_err());
        assert!(parse_setting_value(name, "").is_err());
    }
}

#[test]
fn int_settings_enforce_their_bounds_inclusively() {
    for meta in names_of(|t| *t == SettingType::Int) {
        let name = meta.name;
        if let Some(lo) = meta.min_int {
            assert!(
                validate_and_coerce(name, SettingValue::Int(lo)).is_ok(),
                "{name} at min"
            );
            assert!(
                validate_and_coerce(name, SettingValue::Int(lo - 1)).is_err(),
                "{name} below min"
            );
        }
        if let Some(hi) = meta.max_int {
            assert!(
                validate_and_coerce(name, SettingValue::Int(hi)).is_ok(),
                "{name} at max"
            );
            assert!(
                validate_and_coerce(name, SettingValue::Int(hi + 1)).is_err(),
                "{name} above max"
            );
        }
        assert!(validate_and_coerce(name, s("10")).is_err(), "{name} rejects strings");
        assert!(
            validate_and_coerce(name, SettingValue::Float(1.0)).is_err(),
            "{name} rejects floats"
        );
    }
}

#[test]
fn int_text_parsing_accepts_quotes_and_px_suffix() {
    assert_eq!(
        parse_setting_value("tabs.width", "250").unwrap(),
        SettingValue::Int(250)
    );
    assert_eq!(
        parse_setting_value("tabs.width", " '250' ").unwrap(),
        SettingValue::Int(250)
    );
    assert_eq!(
        parse_setting_value("tabs.width", "250px").unwrap(),
        SettingValue::Int(250)
    );
    assert!(parse_setting_value("tabs.width", "250em").is_err());
    assert!(parse_setting_value("tabs.width", "2.5").is_err());
    assert!(parse_setting_value("tabs.width", "").is_err());
    assert!(parse_setting_value("tabs.width", "0").is_err(), "below min 1");
}

#[test]
fn enum_settings_accept_each_choice_case_insensitively_and_reject_others() {
    for meta in names_of(|t| matches!(t, SettingType::Enum(_))) {
        let SettingType::Enum(allowed) = meta.setting_type else {
            unreachable!()
        };
        for choice in allowed {
            assert_eq!(validate_and_coerce(meta.name, s(choice)).unwrap(), s(choice));
            let upper = format!(" {} ", choice.to_ascii_uppercase());
            assert_eq!(
                validate_and_coerce(meta.name, s(&upper)).unwrap(),
                s(choice),
                "{}",
                meta.name
            );
            assert_eq!(
                parse_setting_value(meta.name, &format!("\"{choice}\"")).unwrap(),
                s(choice)
            );
        }
        assert!(
            validate_and_coerce(meta.name, s("not-a-choice")).is_err(),
            "{}",
            meta.name
        );
        assert!(
            validate_and_coerce(meta.name, SettingValue::Int(1)).is_err(),
            "{}",
            meta.name
        );
    }
}

#[test]
fn enum_settings_take_bools_only_when_true_false_are_choices() {
    for meta in names_of(|t| matches!(t, SettingType::Enum(_))) {
        let SettingType::Enum(allowed) = meta.setting_type else {
            unreachable!()
        };
        assert_eq!(
            validate_and_coerce(meta.name, SettingValue::Bool(true)).is_ok(),
            allowed.contains(&"true"),
            "{}",
            meta.name
        );
    }
}

#[test]
fn enum_list_settings_normalize_items_and_reject_unknown_ones() {
    let enum_lists = names_of(|t| matches!(t, SettingType::EnumList(_)));
    assert!(!enum_lists.is_empty());
    for meta in enum_lists {
        let SettingType::EnumList(allowed) = meta.setting_type else {
            unreachable!()
        };
        let upper: Vec<String> = allowed.iter().map(|choice| choice.to_ascii_uppercase()).collect();
        let upper_refs: Vec<&str> = upper.iter().map(String::as_str).collect();
        assert_eq!(
            validate_and_coerce(meta.name, list(&upper_refs)).unwrap(),
            list(allowed)
        );
        assert_eq!(validate_and_coerce(meta.name, list(&[])).unwrap(), list(&[]));
        assert!(validate_and_coerce(meta.name, list(&[allowed[0], "bogus"])).is_err());
        assert!(
            validate_and_coerce(meta.name, s(allowed[0])).is_err(),
            "a bare string is not a list"
        );
        let text = allowed.join(",");
        assert_eq!(parse_setting_value(meta.name, &text).unwrap(), list(allowed));
    }
}

#[test]
fn tristate_settings_accept_ask_true_false_and_bools() {
    let tristates = names_of(|t| *t == SettingType::TriState);
    assert!(!tristates.is_empty());
    for meta in tristates {
        let name = meta.name;
        assert_eq!(validate_and_coerce(name, SettingValue::Bool(true)).unwrap(), s("true"));
        assert_eq!(
            validate_and_coerce(name, SettingValue::Bool(false)).unwrap(),
            s("false")
        );
        assert_eq!(validate_and_coerce(name, s(" ASK ")).unwrap(), s("ask"));
        assert!(validate_and_coerce(name, s("sometimes")).is_err());
        assert!(validate_and_coerce(name, SettingValue::Int(1)).is_err());
        for (text, expected) in [("ask", "ask"), ("yes", "true"), ("'off'", "false"), ("1", "true")] {
            assert_eq!(parse_setting_value(name, text).unwrap(), s(expected), "{name} {text}");
        }
        assert!(parse_setting_value(name, "never").is_err());
    }
}

#[test]
fn color_settings_accept_empty_and_valid_colors_and_reject_others() {
    for meta in names_of(|t| *t == SettingType::Color) {
        let name = meta.name;
        assert_eq!(meta.default, s(""), "{name}: colors default to the theme");
        assert_eq!(validate_and_coerce(name, s("   ")).unwrap(), s(""));
        assert_eq!(validate_and_coerce(name, s(" #AbC ")).unwrap(), s("#AbC"));
        assert!(validate_and_coerce(name, s("rgb(1, 2, 3)")).is_ok());
        assert!(validate_and_coerce(name, s("not-a-color")).is_err(), "{name}");
        assert!(validate_and_coerce(name, SettingValue::Int(0xffffff)).is_err());
        assert_eq!(parse_setting_value(name, "'#123456'").unwrap(), s("#123456"));
    }
}

#[test]
fn parse_color_supports_hex_names_rgb_and_rgba() {
    assert_eq!(parse_color("#abc"), Some(0xaabb_ccff));
    assert_eq!(parse_color("#AABBCC"), Some(0xaabb_ccff));
    assert_eq!(parse_color("#11223344"), Some(0x1122_3344));
    assert_eq!(parse_color(" white "), Some(0xffff_ffff));
    assert_eq!(parse_color("Black"), Some(0x0000_00ff));
    assert_eq!(parse_color("transparent"), Some(0));
    assert_eq!(parse_color("rgb(255, 0, 16)"), Some(0xff00_10ff));
    assert_eq!(parse_color("RGBA(1,2,3,128)"), Some(0x0102_0380));
    assert_eq!(parse_color("rgba(1,2,3,0.5)"), Some(0x0102_0380));
    assert_eq!(parse_color("rgba(1,2,3,1.0)"), Some(0x0102_03ff));
}

#[test]
fn parse_color_rejects_malformed_input() {
    for bad in [
        "",
        "#",
        "#ab",
        "#abcd",
        "#abcde",
        "#abcdefg",
        "#gggggg",
        "abcdef",
        "red",
        "rgb(1,2)",
        "rgb(1,2,3,4)",
        "rgb(256,0,0)",
        "rgb(-1,0,0)",
        "rgba(1,2,3)",
        "rgba(1,2,3,1.5)",
        "rgba(1,2,3,256)",
        "rgb(1,2,3",
    ] {
        assert_eq!(parse_color(bad), None, "{bad:?}");
    }
}

#[test]
fn parse_color_rejects_signs_and_non_ascii_without_panicking() {
    // Regression: `u32::from_str_radix` accepts a leading `+`, and byte slicing panicked on multibyte input.
    for bad in ["#+abcde", "#+bc", "#+1223344", "#é1", "#ééé", "#aé", "#ab€"] {
        assert_eq!(parse_color(bad), None, "{bad:?}");
    }
    assert!(validate_and_coerce("colors.hints.bg", s("#é1")).is_err());
}

#[test]
fn string_settings_accept_strings_and_strip_matching_quotes_from_text() {
    assert_eq!(
        validate_and_coerce("url.default_page", s("about:blank")).unwrap(),
        s("about:blank")
    );
    assert!(validate_and_coerce("url.default_page", SettingValue::Int(1)).is_err());
    assert!(validate_and_coerce("url.default_page", SettingValue::Bool(true)).is_err());
    assert_eq!(
        parse_setting_value("url.default_page", "\"https://a.test\"").unwrap(),
        s("https://a.test")
    );
    assert_eq!(parse_setting_value("url.default_page", "'x'").unwrap(), s("x"));
    assert_eq!(
        parse_setting_value("url.default_page", "\"x'").unwrap(),
        s("\"x'"),
        "mismatched quotes stay"
    );
    assert_eq!(parse_setting_value("url.default_page", "\"").unwrap(), s("\""));
}

#[test]
fn zoom_default_coerces_integers_to_percent() {
    assert_eq!(
        validate_and_coerce("zoom.default", SettingValue::Int(125)).unwrap(),
        s("125%")
    );
    assert!(
        validate_and_coerce("url.default_page", SettingValue::Int(125)).is_err(),
        "only zoom.default"
    );
}

#[test]
fn fonts_default_family_joins_lists() {
    assert_eq!(
        validate_and_coerce("fonts.default_family", list(&["Inter", "Noto Sans"])).unwrap(),
        s("Inter, Noto Sans")
    );
    assert!(
        validate_and_coerce("url.default_page", list(&["a"])).is_err(),
        "only fonts.default_family"
    );
}

#[test]
fn hints_chars_needs_two_distinct_characters() {
    assert!(validate_and_coerce("hints.chars", s("asdf")).is_ok());
    assert!(validate_and_coerce("hints.chars", s("ab")).is_ok());
    assert!(validate_and_coerce("hints.chars", s("aaaa")).is_err());
    assert!(validate_and_coerce("hints.chars", s("a")).is_err());
    assert!(validate_and_coerce("hints.chars", s("")).is_err());
    assert!(parse_setting_value("hints.chars", "'zz'").is_err());
}

#[test]
fn string_list_settings_accept_lists_and_parse_json_or_comma_text() {
    let name = "url.start_pages";
    assert!(
        validate_and_coerce(name, s("https://a.test")).is_err(),
        "lists need a list value"
    );
    assert_eq!(parse_setting_value(name, "").unwrap(), list(&[]));
    assert_eq!(parse_setting_value(name, " [] ").unwrap(), list(&[]));
    assert_eq!(
        parse_setting_value(name, "[\"a, b\", \"c\"]").unwrap(),
        list(&["a, b", "c"])
    );
    assert_eq!(
        parse_setting_value(name, "a, 'b', \"c\",,").unwrap(),
        list(&["a", "b", "c"])
    );
    assert_eq!(parse_setting_value(name, "single").unwrap(), list(&["single"]));
    assert!(parse_setting_value(name, "[\"unterminated").is_err());
    assert!(
        parse_setting_value(name, "[1, 2]").is_err(),
        "JSON items must be strings"
    );
}

#[test]
fn string_map_settings_accept_maps_and_parse_json_or_pair_text() {
    let name = "url.searchengines";
    assert!(validate_and_coerce(name, list(&["a"])).is_err());
    let map = |pairs: &[(&str, &str)]| {
        SettingValue::StringMap(pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect())
    };
    assert_eq!(parse_setting_value(name, "").unwrap(), map(&[]));
    assert_eq!(parse_setting_value(name, "{}").unwrap(), map(&[]));
    assert_eq!(
        parse_setting_value(name, "{\"DEFAULT\": \"https://d.test/?q={}\"}").unwrap(),
        map(&[("DEFAULT", "https://d.test/?q={}")])
    );
    assert_eq!(
        parse_setting_value(name, "ddg='https://ddg.test/?q={}', g = \"https://g.test/?q={}\",").unwrap(),
        map(&[("ddg", "https://ddg.test/?q={}"), ("g", "https://g.test/?q={}")])
    );
    assert!(parse_setting_value(name, "novalue").is_err());
    assert!(parse_setting_value(name, "{\"a\": 1}").is_err());
}

#[test]
fn unknown_settings_are_rejected_everywhere() {
    assert!(validate_and_coerce("no.such", SettingValue::Bool(true)).is_err());
    assert!(parse_setting_value("no.such", "true").is_err());
}

#[test]
fn notable_fret_defaults() {
    let get = |name: &str| setting_meta(name).unwrap().default.clone();
    assert_eq!(get("session.auto_save_interval"), SettingValue::Int(15000));
    assert_eq!(get("session.auto_save"), SettingValue::Bool(false));
    assert_eq!(get("hints.chars"), s("asdfghjkl"));
    assert_eq!(get("tabs.position"), s("left"));
    assert_eq!(get("colors.webpage.preferred_color_scheme"), s("auto"));
}

#[test]
fn lua_types_declare_every_setting_with_its_lua_type() {
    let text = lua_types_definitions();
    assert!(text.starts_with("---@meta\n"));
    assert!(text.contains("---@class FretConfig"));
    assert!(text.contains("---@class FretRuntime"));
    for meta in all_settings() {
        assert!(text.contains(&format!("c[\"{}\"] = nil\n", meta.name)), "{}", meta.name);
    }
    assert_eq!(text.matches("---@type ").count(), all_settings().len());
    assert!(text.contains("---@type boolean\nc[\"session.auto_save\"]"));
    assert!(text.contains("---@type integer\nc[\"session.auto_save_interval\"]"));
    assert!(text.contains("---@type string[]\nc[\"url.start_pages\"]"));
    assert!(text.contains("---@type table<string, string>\nc[\"url.searchengines\"]"));
    assert!(text.contains("---@type 'left'|"), "enums become string literal unions");
    assert!(text.contains("---@type 'ask'|'true'|'false'\n"));
    assert!(text.contains(")[]\n"), "enum lists become arrays of unions");
}

/// Every setting as `(name, type, default, min, max)` in `{:?}` form, in schema order.
/// Update this table on purpose when the schema changes.
const EXPECTED_SCHEMA: &[(&str, &str, &str, &str, &str)] = &[
    (
        "aliases",
        r#"StringMap"#,
        r#"StringMap({"q": "close", "qa": "quit", "w": "session-save", "wq": "session-save ;; quit"})"#,
        "None",
        "None",
    ),
    (
        "bindings.key_mappings",
        r#"StringMap"#,
        r#"StringMap({})"#,
        "None",
        "None",
    ),
    (
        "changelog_after_upgrade",
        r#"Enum(["major", "minor", "patch", "never"])"#,
        r#"String("minor")"#,
        "None",
        "None",
    ),
    (
        "colors.completion.category.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.completion.category.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.completion.description.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("colors.completion.even.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.completion.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    (
        "colors.completion.item.selected.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.completion.item.selected.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.completion.match.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("colors.completion.odd.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.hints.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.hints.border", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.hints.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.hints.match.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.keyhint.suffix.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.messages.error.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.messages.error.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.messages.info.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.messages.info.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    (
        "colors.messages.warning.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.messages.warning.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("colors.prompts.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.prompts.border", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.prompts.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.prompts.key.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.statusbar.caret.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.statusbar.caret.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    (
        "colors.statusbar.command.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.command.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("colors.statusbar.hint.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.statusbar.hint.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    (
        "colors.statusbar.insert.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.insert.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.normal.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.normal.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.passthrough.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.passthrough.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.private.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.private.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.url.error.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.url.hover.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.url.success.http.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.statusbar.url.success.https.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("colors.tabs.bar.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.tabs.even.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.tabs.even.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    (
        "colors.tabs.indicator.error",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.tabs.indicator.start",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("colors.tabs.odd.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.tabs.odd.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    (
        "colors.tabs.pinned.even.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.tabs.pinned.even.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("colors.tabs.pinned.odd.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    ("colors.tabs.pinned.odd.fg", r#"Color"#, r#"String("")"#, "None", "None"),
    (
        "colors.tabs.selected.accent",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.tabs.selected.even.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.tabs.selected.even.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.tabs.selected.odd.bg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "colors.tabs.selected.odd.fg",
        r#"Color"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("colors.webpage.bg", r#"Color"#, r#"String("")"#, "None", "None"),
    (
        "colors.webpage.darkmode.enabled",
        r#"Bool"#,
        r#"Bool(false)"#,
        "None",
        "None",
    ),
    (
        "colors.webpage.preferred_color_scheme",
        r#"Enum(["auto", "light", "dark"])"#,
        r#"String("auto")"#,
        "None",
        "None",
    ),
    (
        "completion.cmd_history_max_items",
        r#"Int"#,
        r#"Int(100)"#,
        "Some(-1)",
        "None",
    ),
    ("completion.delay", r#"Int"#, r#"Int(0)"#, "Some(0)", "None"),
    ("completion.favicons", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("completion.height", r#"String"#, r#"String("50%")"#, "None", "None"),
    (
        "completion.marks_order",
        r#"String"#,
        r#"String("alphabetical")"#,
        "None",
        "None",
    ),
    ("completion.min_chars", r#"Int"#, r#"Int(1)"#, "Some(0)", "None"),
    ("completion.multi_select", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "completion.open_categories",
        r#"StringList"#,
        r#"StringList(["searchengines", "bookmarks", "history", "filesystem"])"#,
        "None",
        "None",
    ),
    ("completion.quick", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "completion.show",
        r#"Enum(["always", "auto", "never"])"#,
        r#"String("always")"#,
        "None",
        "None",
    ),
    ("completion.shrink", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "completion.timestamp_format",
        r#"String"#,
        r#"String("%Y-%m-%d %H:%M")"#,
        "None",
        "None",
    ),
    ("completion.use_best_match", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "completion.web_history.exclude",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    (
        "completion.web_history.max_items",
        r#"Int"#,
        r#"Int(-1)"#,
        "Some(-1)",
        "None",
    ),
    (
        "completion.web_history.relative_dates",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    ("config.watch", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "confirm_quit",
        r#"EnumList(["always", "multiple-tabs", "downloads", "never"])"#,
        r#"StringList(["never"])"#,
        "None",
        "None",
    ),
    ("content.autoplay", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "content.blocking.adblock.lists",
        r#"StringList"#,
        r#"StringList(["https://easylist.to/easylist/easylist.txt", "https://easylist.to/easylist/easyprivacy.txt", "https://ublockorigin.github.io/uAssets/filters/filters.min.txt", "https://ublockorigin.github.io/uAssets/filters/quick-fixes.min.txt", "https://ublockorigin.github.io/uAssets/filters/privacy.min.txt", "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt"])"#,
        "None",
        "None",
    ),
    (
        "content.blocking.adblock.rules",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    (
        "content.blocking.adblock.update_interval",
        r#"Int"#,
        r#"Int(86400)"#,
        "Some(0)",
        "None",
    ),
    ("content.blocking.enabled", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "content.blocking.ublock_origin",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    (
        "content.blocking.whitelist",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    ("content.cache.size", r#"Int"#, r#"Int(0)"#, "Some(0)", "None"),
    (
        "content.call_mute_keys",
        r#"StringMap"#,
        r#"StringMap({})"#,
        "None",
        "None",
    ),
    (
        "content.call_sites",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    ("content.canvas_reading", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "content.cookies.accept",
        r#"Enum(["all", "no-3rdparty", "no-unknown-3rdparty", "never"])"#,
        r#"String("all")"#,
        "None",
        "None",
    ),
    ("content.cookies.store", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "content.desktop_capture",
        r#"TriState"#,
        r#"String("ask")"#,
        "None",
        "None",
    ),
    ("content.dns_prefetch", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("content.geolocation", r#"TriState"#, r#"String("ask")"#, "None", "None"),
    (
        "content.headers.accept_language",
        r#"String"#,
        r#"String("en-US,en;q=0.9")"#,
        "None",
        "None",
    ),
    (
        "content.headers.custom",
        r#"StringMap"#,
        r#"StringMap({})"#,
        "None",
        "None",
    ),
    (
        "content.headers.do_not_track",
        r#"Enum(["true", "false", "auto", "none"])"#,
        r#"String("true")"#,
        "None",
        "None",
    ),
    (
        "content.headers.referer",
        r#"Enum(["always", "never", "same-domain"])"#,
        r#"String("same-domain")"#,
        "None",
        "None",
    ),
    (
        "content.headers.user_agent",
        r#"String"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("content.images", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "content.javascript.can_close_tabs",
        r#"Bool"#,
        r#"Bool(false)"#,
        "None",
        "None",
    ),
    (
        "content.javascript.can_open_tabs_automatically",
        r#"Bool"#,
        r#"Bool(false)"#,
        "None",
        "None",
    ),
    (
        "content.javascript.clipboard",
        r#"Enum(["none", "access", "access-paste", "ask", "true", "false"])"#,
        r#"String("none")"#,
        "None",
        "None",
    ),
    ("content.javascript.enabled", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "content.javascript.log_message.levels",
        r#"StringMap"#,
        r#"StringMap({})"#,
        "None",
        "None",
    ),
    (
        "content.local_content_can_access_file_urls",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    (
        "content.media.audio_capture",
        r#"TriState"#,
        r#"String("ask")"#,
        "None",
        "None",
    ),
    (
        "content.media.blocked_codecs",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    ("content.media.camera", r#"String"#, r#"String("")"#, "None", "None"),
    ("content.media.microphone", r#"String"#, r#"String("")"#, "None", "None"),
    ("content.media.speaker", r#"String"#, r#"String("")"#, "None", "None"),
    (
        "content.media.video_capture",
        r#"TriState"#,
        r#"String("ask")"#,
        "None",
        "None",
    ),
    ("content.mouse_lock", r#"TriState"#, r#"String("ask")"#, "None", "None"),
    ("content.mute", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "content.notifications.app_name",
        r#"String"#,
        r#"String("Fret")"#,
        "None",
        "None",
    ),
    (
        "content.notifications.enabled",
        r#"TriState"#,
        r#"String("ask")"#,
        "None",
        "None",
    ),
    (
        "content.notifications.presenter",
        r#"Enum(["auto", "libnotify", "qt", "messages", "herbe", "dunst", "none"])"#,
        r#"String("auto")"#,
        "None",
        "None",
    ),
    (
        "content.notifications.show_origin",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    (
        "content.notifications.site_icon",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    (
        "content.notifications.timeout",
        r#"Int"#,
        r#"Int(-1)"#,
        "Some(-1)",
        "None",
    ),
    (
        "content.notifications.urgency",
        r#"Enum(["low", "normal", "critical"])"#,
        r#"String("normal")"#,
        "None",
        "None",
    ),
    (
        "content.pdf_viewer",
        r#"Enum(["builtin", "pdfjs", "download", "external", "none", "true", "false"])"#,
        r#"String("builtin")"#,
        "None",
        "None",
    ),
    (
        "content.prefers_reduced_motion",
        r#"Bool"#,
        r#"Bool(false)"#,
        "None",
        "None",
    ),
    ("content.proxy", r#"String"#, r#"String("system")"#, "None", "None"),
    (
        "content.register_protocol_handler",
        r#"TriState"#,
        r#"String("ask")"#,
        "None",
        "None",
    ),
    (
        "content.tls.certificate_errors",
        r#"Enum(["ask", "ask-block-thirdparty", "block", "load-insecurely"])"#,
        r#"String("ask")"#,
        "None",
        "None",
    ),
    (
        "content.unknown_url_scheme_policy",
        r#"Enum(["disallow", "allow-from-user-interaction", "allow-all"])"#,
        r#"String("allow-from-user-interaction")"#,
        "None",
        "None",
    ),
    (
        "content.user_stylesheets",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    ("content.webgl", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "content.webrtc_ip_handling_policy",
        r#"Enum(["all-interfaces", "default-public-and-private-interfaces", "default-public-interface-only", "disable-non-proxied-udp"])"#,
        r#"String("all-interfaces")"#,
        "None",
        "None",
    ),
    ("content.widevine", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "content.widevine_update_interval",
        r#"Int"#,
        r#"Int(604800)"#,
        "Some(0)",
        "None",
    ),
    ("crash_report.email", r#"String"#, r#"String("")"#, "None", "None"),
    (
        "downloads.location.directory",
        r#"String"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    (
        "downloads.location.picker",
        r#"Enum(["builtin", "command", "system", "external", "none"])"#,
        r#"String("builtin")"#,
        "None",
        "None",
    ),
    ("downloads.location.prompt", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "downloads.location.remember",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    (
        "downloads.location.suggestion",
        r#"Enum(["path", "filename", "both"])"#,
        r#"String("path")"#,
        "None",
        "None",
    ),
    (
        "downloads.open_dispatcher",
        r#"String"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("downloads.remove_finished", r#"Int"#, r#"Int(-1)"#, "Some(-1)", "None"),
    (
        "editor.command",
        r#"StringList"#,
        r#"StringList(["nvim", "-f", "{file}", "-c", "normal {line}G{column0}l"])"#,
        "None",
        "None",
    ),
    ("editor.file_urls", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    ("editor.remove_file", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("editor.vim", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    ("extensions.enabled", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("extensions.paths", r#"StringList"#, r#"StringList([])"#, "None", "None"),
    ("extensions.load", r#"StringList"#, r#"StringList([])"#, "None", "None"),
    ("extensions.directory", r#"String"#, r#"String("")"#, "None", "None"),
    ("extensions.auto_update", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "fileselect.handler",
        r#"Enum(["default", "external", "builtin"])"#,
        r#"String("default")"#,
        "None",
        "None",
    ),
    (
        "fileselect.picker",
        r#"Enum(["builtin", "external", "system"])"#,
        r#"String("builtin")"#,
        "None",
        "None",
    ),
    (
        "fileselect.single_file.command",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    (
        "fileselect.multiple_files.command",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    (
        "fileselect.folder.command",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    (
        "fonts.default_family",
        r#"String"#,
        r#"String("sans-serif")"#,
        "None",
        "None",
    ),
    ("fonts.default_size", r#"String"#, r#"String("13px")"#, "None", "None"),
    (
        "fonts.completion.category",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.completion.entry",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.contextmenu",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.debug_console",
        r#"String"#,
        r#"String("default_size monospace")"#,
        "None",
        "None",
    ),
    (
        "fonts.downloads",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.hints",
        r#"String"#,
        r#"String("bold default_size monospace")"#,
        "None",
        "None",
    ),
    (
        "fonts.keyhint",
        r#"String"#,
        r#"String("default_size monospace")"#,
        "None",
        "None",
    ),
    (
        "fonts.messages.error",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.messages.info",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.messages.warning",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.prompts",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.statusbar",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.tabs.selected",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.tabs.unselected",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    (
        "fonts.tooltip",
        r#"String"#,
        r#"String("default_size default_family")"#,
        "None",
        "None",
    ),
    ("fonts.web.family.cursive", r#"String"#, r#"String("")"#, "None", "None"),
    ("fonts.web.family.fantasy", r#"String"#, r#"String("")"#, "None", "None"),
    ("fonts.web.family.fixed", r#"String"#, r#"String("")"#, "None", "None"),
    (
        "fonts.web.family.sans_serif",
        r#"String"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("fonts.web.family.serif", r#"String"#, r#"String("")"#, "None", "None"),
    (
        "fonts.web.family.standard",
        r#"String"#,
        r#"String("")"#,
        "None",
        "None",
    ),
    ("fonts.web.size.default", r#"Int"#, r#"Int(16)"#, "Some(1)", "None"),
    (
        "fonts.web.size.default_fixed",
        r#"Int"#,
        r#"Int(13)"#,
        "Some(1)",
        "None",
    ),
    ("fonts.web.size.minimum", r#"Int"#, r#"Int(0)"#, "Some(0)", "None"),
    (
        "fonts.web.size.minimum_logical",
        r#"Int"#,
        r#"Int(6)"#,
        "Some(0)",
        "None",
    ),
    (
        "hints.auto_follow",
        r#"Enum(["always", "unique-match", "full-match", "never"])"#,
        r#"String("unique-match")"#,
        "None",
        "None",
    ),
    ("hints.auto_follow_timeout", r#"Int"#, r#"Int(0)"#, "Some(0)", "None"),
    ("hints.chars", r#"String"#, r#"String("asdfghjkl")"#, "None", "None"),
    (
        "hints.dictionary",
        r#"String"#,
        r#"String("/usr/share/dict/words")"#,
        "None",
        "None",
    ),
    (
        "hints.hide_unmatched_rapid_hints",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    ("hints.leave_on_load", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    ("hints.min_chars", r#"Int"#, r#"Int(1)"#, "Some(1)", "None"),
    (
        "hints.mode",
        r#"Enum(["letter", "number", "word"])"#,
        r#"String("letter")"#,
        "None",
        "None",
    ),
    (
        "hints.next_regexes",
        r#"StringList"#,
        r#"StringList(["\\bnext\\b", "\\bmore\\b", "\\bnewer\\b", "\\b[>→»]\\b", "\\b(>>|»)\\b", "\\bcontinue\\b"])"#,
        "None",
        "None",
    ),
    (
        "hints.padding",
        r#"StringMap"#,
        r#"StringMap({"bottom": "1", "left": "3", "right": "3", "top": "1"})"#,
        "None",
        "None",
    ),
    (
        "hints.prev_regexes",
        r#"StringList"#,
        r#"StringList(["\\bprev(ious)?\\b", "\\bback\\b", "\\bolder\\b", "\\b[<←«]\\b", "\\b(<<|«)\\b"])"#,
        "None",
        "None",
    ),
    ("hints.radius", r#"Int"#, r#"Int(4)"#, "Some(0)", "None"),
    ("hints.scatter", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "hints.selectors",
        r#"StringMap"#,
        r#"StringMap({"all": "a, area, textarea, select, input:not([type=hidden]), button, frame, iframe, [onclick], [onmousedown], [role=link], [role=option], [role=button], [role=tab], [role=checkbox], [role=menuitem], [role=menuitemcheckbox], [role=menuitemradio], [role=treeitem], [tabindex]:not([tabindex=\"-1\"])", "images": "img", "inputs": "input[type=text], input[type=date], input[type=datetime-local], input[type=email], input[type=month], input[type=number], input[type=password], input[type=search], input[type=tel], input[type=time], input[type=url], input[type=week], input:not([type]), textarea, [contenteditable=\"\"], [contenteditable=true]", "links": "a[href], area[href], link[href], [role=link][href]", "media": "audio, img, video", "url": "[src], [href]"})"#,
        "None",
        "None",
    ),
    ("hints.uppercase", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "input.forward_unbound_keys",
        r#"Enum(["all", "auto", "none"])"#,
        r#"String("auto")"#,
        "None",
        "None",
    ),
    (
        "input.insert_mode.auto_enter",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    (
        "input.insert_mode.auto_leave",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    (
        "input.insert_mode.auto_load",
        r#"Bool"#,
        r#"Bool(false)"#,
        "None",
        "None",
    ),
    (
        "input.insert_mode.leave_on_load",
        r#"Bool"#,
        r#"Bool(true)"#,
        "None",
        "None",
    ),
    ("input.match_counts", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("input.media_keys", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "input.mode_override",
        r#"Enum(["none", "normal", "insert", "passthrough"])"#,
        r#"String("none")"#,
        "None",
        "None",
    ),
    (
        "input.mouse.rocker_gestures",
        r#"Bool"#,
        r#"Bool(false)"#,
        "None",
        "None",
    ),
    ("input.partial_timeout", r#"Int"#, r#"Int(0)"#, "Some(0)", "None"),
    ("input.spatial_navigation", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "keyhint.blacklist",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    ("keyhint.delay", r#"Int"#, r#"Int(500)"#, "Some(0)", "None"),
    ("messages.timeout", r#"Int"#, r#"Int(3000)"#, "Some(0)", "None"),
    (
        "new_instance_open_target",
        r#"Enum(["tab", "tab-bg", "tab-silent", "tab-bg-silent", "window", "private-window"])"#,
        r#"String("tab")"#,
        "None",
        "None",
    ),
    (
        "new_instance_open_target_window",
        r#"Enum(["first-opened", "last-opened", "last-focused", "last-visible"])"#,
        r#"String("last-focused")"#,
        "None",
        "None",
    ),
    ("pip.auto_on_tab_switch", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    ("plugins.catalog", r#"String"#, r#"String("")"#, "None", "None"),
    ("plugins.check_interval", r#"Int"#, r#"Int(86400)"#, "Some(0)", "None"),
    (
        "prompt.position",
        r#"Enum(["bottom", "center", "docked"])"#,
        r#"String("bottom")"#,
        "None",
        "None",
    ),
    ("prompt.width", r#"Int"#, r#"Int(560)"#, "Some(1)", "None"),
    (
        "scrolling.bar",
        r#"Enum(["always", "never", "when-searching", "overlay"])"#,
        r#"String("overlay")"#,
        "None",
        "None",
    ),
    ("scrolling.smooth", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "search.ignore_case",
        r#"Enum(["always", "never", "smart"])"#,
        r#"String("smart")"#,
        "None",
        "None",
    ),
    ("search.incremental", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("search.wrap", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("search.wrap_messages", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("session.auto_save", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "session.auto_save_interval",
        r#"Int"#,
        r#"Int(15000)"#,
        "Some(0)",
        "None",
    ),
    (
        "session.default_name",
        r#"String"#,
        r#"String("default")"#,
        "None",
        "None",
    ),
    ("session.lazy_restore", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "spellcheck.languages",
        r#"StringList"#,
        r#"StringList([])"#,
        "None",
        "None",
    ),
    (
        "statusbar.padding",
        r#"StringMap"#,
        r#"StringMap({"bottom": "2", "left": "6", "right": "6", "top": "2"})"#,
        "None",
        "None",
    ),
    (
        "statusbar.hide_inactive_nav",
        r#"Bool"#,
        r#"Bool(false)"#,
        "None",
        "None",
    ),
    (
        "statusbar.position",
        r#"Enum(["top", "bottom"])"#,
        r#"String("bottom")"#,
        "None",
        "None",
    ),
    (
        "statusbar.progress_height",
        r#"Int"#,
        r#"Int(2)"#,
        "Some(0)",
        "Some(12)",
    ),
    (
        "statusbar.show",
        r#"Enum(["always", "never", "in-mode"])"#,
        r#"String("always")"#,
        "None",
        "None",
    ),
    (
        "statusbar.widgets",
        r#"StringList"#,
        r#"StringList(["mode", "url", "keypress", "search_match", "history", "refresh", "block", "extensions", "close"])"#,
        "None",
        "None",
    ),
    (
        "tabs.auto_unload_minutes",
        r#"Int"#,
        r#"Int(0)"#,
        "Some(0)",
        "Some(10080)",
    ),
    (
        "tabs.close_mouse_button",
        r#"Enum(["right", "middle", "none"])"#,
        r#"String("middle")"#,
        "None",
        "None",
    ),
    (
        "tabs.close_mouse_button_on_bar",
        r#"Enum(["new-tab", "close-current", "close-last", "ignore"])"#,
        r#"String("new-tab")"#,
        "None",
        "None",
    ),
    ("tabs.collapsed", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "tabs.favicons.show",
        r#"Enum(["always", "never", "pinned"])"#,
        r#"String("always")"#,
        "None",
        "None",
    ),
    ("tabs.focus_stack_size", r#"Int"#, r#"Int(10)"#, "Some(-1)", "None"),
    ("tabs.indicator.width", r#"Int"#, r#"Int(3)"#, "Some(0)", "None"),
    ("tabs.island", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "tabs.last_close",
        r#"Enum(["ignore", "blank", "startpage", "default-page", "close"])"#,
        r#"String("ignore")"#,
        "None",
        "None",
    ),
    ("tabs.max_width", r#"Int"#, r#"Int(-1)"#, "Some(-1)", "None"),
    ("tabs.min_width", r#"Int"#, r#"Int(-1)"#, "Some(-1)", "None"),
    (
        "tabs.mode_on_change",
        r#"Enum(["persist", "normal", "restore"])"#,
        r#"String("normal")"#,
        "None",
        "None",
    ),
    ("tabs.mousewheel_switching", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "tabs.new_position.related",
        r#"Enum(["prev", "next", "first", "last"])"#,
        r#"String("next")"#,
        "None",
        "None",
    ),
    (
        "tabs.new_position.unrelated",
        r#"Enum(["prev", "next", "first", "last"])"#,
        r#"String("last")"#,
        "None",
        "None",
    ),
    (
        "tabs.padding",
        r#"StringMap"#,
        r#"StringMap({"bottom": "4", "left": "8", "right": "8", "top": "4"})"#,
        "None",
        "None",
    ),
    ("tabs.pinned.close", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    ("tabs.pinned.frozen", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("tabs.pinned.retain_index", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("tabs.pinned.shrink", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "tabs.position",
        r#"Enum(["left", "right", "top", "bottom"])"#,
        r#"String("left")"#,
        "None",
        "None",
    ),
    (
        "tabs.select_on_remove",
        r#"Enum(["prev", "next", "last-used"])"#,
        r#"String("next")"#,
        "None",
        "None",
    ),
    (
        "tabs.show",
        r#"Enum(["always", "never", "multiple", "switching"])"#,
        r#"String("always")"#,
        "None",
        "None",
    ),
    ("tabs.show_edge_px", r#"Int"#, r#"Int(12)"#, "Some(2)", "Some(100)"),
    ("tabs.show_switching_delay", r#"Int"#, r#"Int(800)"#, "Some(0)", "None"),
    ("tabs.tabs_are_windows", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "tabs.title.alignment",
        r#"Enum(["left", "right", "center"])"#,
        r#"String("left")"#,
        "None",
        "None",
    ),
    (
        "tabs.title.format",
        r#"String"#,
        r#"String("{current_title}")"#,
        "None",
        "None",
    ),
    (
        "tabs.title.format_pinned",
        r#"String"#,
        r#"String("{index}")"#,
        "None",
        "None",
    ),
    ("tabs.tooltips", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "tabs.widgets",
        r#"StringList"#,
        r#"StringList(["pinned", "tabs", "new_tab", "collapse", "workspaces"])"#,
        "None",
        "None",
    ),
    ("tabs.tooltips.max_width", r#"Int"#, r#"Int(280)"#, "Some(120)", "None"),
    ("tabs.tooltips.show_memory", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("tabs.tooltips.show_preview", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("tabs.tooltips.show_status", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("tabs.tooltips.show_title", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("tabs.tooltips.show_url", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    ("tabs.undo_stack_size", r#"Int"#, r#"Int(100)"#, "Some(-1)", "None"),
    ("tabs.width", r#"Int"#, r#"Int(220)"#, "Some(1)", "None"),
    ("tabs.wrap", r#"Bool"#, r#"Bool(true)"#, "None", "None"),
    (
        "ui.auto_theme.dark",
        r#"String"#,
        r#"String("fret")"#,
        "None",
        "None",
    ),
    (
        "ui.auto_theme.light",
        r#"String"#,
        r#"String("fret-light")"#,
        "None",
        "None",
    ),
    (
        "ui.overlay.position",
        r#"Enum(["floating", "center", "docked"])"#,
        r#"String("floating")"#,
        "None",
        "None",
    ),
    ("ui.overlay.width", r#"Int"#, r#"Int(640)"#, "Some(1)", "None"),
    ("ui.theme", r#"String"#, r#"String("fret")"#, "None", "None"),
    (
        "url.auto_search",
        r#"Enum(["naive", "dns", "never", "schemeless"])"#,
        r#"String("naive")"#,
        "None",
        "None",
    ),
    (
        "url.default_page",
        r#"String"#,
        r#"String("about:blank")"#,
        "None",
        "None",
    ),
    (
        "url.incdec_segments",
        r#"EnumList(["host", "port", "path", "query", "anchor"])"#,
        r#"StringList(["path", "query"])"#,
        "None",
        "None",
    ),
    ("url.searchengines", r#"StringMap"#, r#"StringMap({})"#, "None", "None"),
    ("url.start_pages", r#"StringList"#, r#"StringList([])"#, "None", "None"),
    (
        "url.yank_ignored_parameters",
        r#"StringList"#,
        r#"StringList(["ref", "utm_source", "utm_medium", "utm_campaign", "utm_term", "utm_content", "utm_name"])"#,
        "None",
        "None",
    ),
    ("window.hide_decoration", r#"Bool"#, r#"Bool(false)"#, "None", "None"),
    (
        "window.title_format",
        r#"String"#,
        r#"String("{perc}{current_title}{title_sep}Fret")"#,
        "None",
        "None",
    ),
    ("zoom.default", r#"String"#, r#"String("100%")"#, "None", "None"),
    (
        "zoom.levels",
        r#"StringList"#,
        r#"StringList(["25%", "33%", "50%", "67%", "75%", "90%", "100%", "110%", "125%", "150%", "175%", "200%", "250%", "300%", "400%", "500%"])"#,
        "None",
        "None",
    ),
];

#[test]
fn settings_without_effect_are_settings() {
    for name in NO_EFFECT_YET {
        assert!(setting_meta(name).is_some(), "{name} is not a setting");
    }
    assert!(has_effect("confirm_quit"));
    assert!(!has_effect("content.proxy"));
    assert!(has_effect("fonts.hints"));
}
