/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for Riptide key notation parsing, display, GPUI conversion, and `bindings.key_mappings` remapping.

use std::collections::{BTreeMap, HashMap};

use gpui::{Keystroke, Modifiers};

use super::*;
use crate::contract::{ResolvedTheme, SettingValue};

fn key(spec: &str) -> RiptideKey {
    parse_key(spec).unwrap_or_else(|err| panic!("failed to parse {spec}: {err}"))
}

fn fmt(spec: &str) -> String {
    format_key(&key(spec))
}

fn mods(ctrl: bool, alt: bool, shift: bool, meta: bool) -> KeyModifiers {
    KeyModifiers { ctrl, alt, shift, meta }
}

fn keystroke(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Keystroke {
    Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: key_char.map(str::to_owned),
    }
}

#[test]
fn modifier_names_are_case_insensitive_and_accept_short_aliases() {
    for spec in ["<Ctrl-d>", "<ctrl-d>", "<CTRL-d>", "<Control-d>", "<C-d>", "<c-d>"] {
        assert_eq!(fmt(spec), "<Ctrl-d>", "spec={spec}");
    }
    for spec in ["<Alt-x>", "<alt-x>", "<A-x>", "<a-x>"] {
        assert_eq!(fmt(spec), "<Alt-x>", "spec={spec}");
    }
    for spec in ["<Meta-x>", "<Super-x>", "<Cmd-x>", "<Command-x>", "<meta-x>"] {
        assert_eq!(fmt(spec), "<Meta-x>", "spec={spec}");
    }
    for spec in ["<Shift-Tab>", "<S-Tab>", "<s-tab>"] {
        assert_eq!(fmt(spec), "<BackTab>", "spec={spec}");
    }
}

#[test]
fn special_key_names_are_case_insensitive_with_aliases() {
    let cases = [
        (&["<Escape>", "<escape>", "<ESC>", "<Esc>"][..], "<Escape>"),
        (&["<Return>", "<Enter>", "<enter>", "<CR>", "<cr>"][..], "<Return>"),
        (&["<Space>", "<space>", "<Spc>", "< >", " "][..], "<Space>"),
        (&["<Tab>", "<TAB>"][..], "<Tab>"),
        (&["<BackTab>", "<Back-Tab>", "<backtab>"][..], "<BackTab>"),
        (&["<BackSpace>", "<Backspace>", "<BS>"][..], "<BackSpace>"),
        (&["<Delete>", "<Del>"][..], "<Delete>"),
        (&["<Insert>", "<Ins>"][..], "<Insert>"),
        (&["<PageUp>", "<PgUp>", "<Page_Up>", "<Prior>"][..], "<PageUp>"),
        (
            &["<PageDown>", "<PgDown>", "<PgDn>", "<Page_Down>", "<Next>"][..],
            "<PageDown>",
        ),
        (&["<Up>", "<UP>"][..], "<Up>"),
        (&["<Down>"][..], "<Down>"),
        (&["<Left>"][..], "<Left>"),
        (&["<Right>"][..], "<Right>"),
        (&["<Home>"][..], "<Home>"),
        (&["<End>"][..], "<End>"),
    ];
    for (specs, expected) in cases {
        for spec in specs {
            assert_eq!(fmt(spec), expected, "spec={spec}");
        }
    }
}

#[test]
fn symbol_key_names_map_to_literal_characters() {
    assert_eq!(key("<less>").code, KeyCode::Char('<'));
    assert_eq!(key("<lt>").code, KeyCode::Char('<'));
    assert_eq!(key("<greater>").code, KeyCode::Char('>'));
    assert_eq!(key("<gt>").code, KeyCode::Char('>'));
    assert_eq!(key("<bar>").code, KeyCode::Char('|'));
    assert_eq!(key("<minus>").code, KeyCode::Char('-'));
    assert_eq!(key("<dash>").code, KeyCode::Char('-'));
    assert_eq!(key("<plus>").code, KeyCode::Char('+'));
    // `<` is the only character that needs a name to display unambiguously.
    assert_eq!(fmt("<lt>"), "<less>");
    assert_eq!(fmt("<gt>"), ">");
    assert_eq!(fmt("<Ctrl-lt>"), "<Ctrl-<>");
}

#[test]
fn function_keys_cover_f1_through_f24_only() {
    for n in 1..=24u8 {
        let parsed = key(&format!("<f{n}>"));
        assert_eq!(parsed.code, KeyCode::Function(n));
        assert_eq!(format_key(&parsed), format!("<F{n}>"));
    }
    assert_eq!(fmt("<Ctrl-F5>"), "<Ctrl-F5>");
    assert_eq!(fmt("<Shift-F5>"), "<Shift-F5>");
    for bad in ["<F0>", "<F25>", "<F-1>", "<Fx>"] {
        assert!(
            matches!(parse_key(bad), Err(KeyParseError::UnknownKey(_))),
            "spec={bad}"
        );
    }
}

#[test]
fn uppercase_letters_and_shift_letters_are_the_same_key() {
    assert_eq!(key("G"), key("<Shift-g>"));
    assert_eq!(key("G"), key("<Shift-G>"));
    assert_eq!(key("G"), key("<S-g>"));
    assert_ne!(key("g"), key("G"));
    assert_eq!(key("G").modifiers, KeyModifiers::NONE);
    assert_eq!(key("G").code, KeyCode::Char('G'));
}

#[test]
fn ctrl_letters_are_lowercased_and_carry_shift_explicitly() {
    assert_eq!(key("<Ctrl-B>"), key("<Ctrl-Shift-b>"));
    assert_eq!(key("<Ctrl-Shift-B>"), key("<Ctrl-Shift-b>"));
    assert_ne!(key("<Ctrl-b>"), key("<Ctrl-B>"));
    assert_eq!(key("<Ctrl-b>").code, KeyCode::Char('b'));
    assert_eq!(fmt("<Alt-X>"), "<Alt-Shift-x>");
    assert_eq!(fmt("<Meta-Q>"), "<Meta-Shift-q>");
}

#[test]
fn shift_is_absorbed_by_symbols_but_kept_for_digits_and_named_keys() {
    // Shifted symbols carry Shift inside the produced character.
    assert_eq!(fmt("<Shift-:>"), ":");
    assert_eq!(fmt("<Ctrl-Shift-^>"), "<Ctrl-^>");
    assert_eq!(key("<Ctrl-Shift-^>"), key("<Ctrl-^>"));
    // Digits and named keys keep Shift.
    assert_eq!(fmt("<Ctrl-Shift-1>"), "<Ctrl-Shift-1>");
    assert_eq!(fmt("<Shift-Escape>"), "<Shift-Escape>");
    assert_eq!(fmt("<Shift-Return>"), "<Shift-Return>");
    assert_eq!(fmt("<Shift-Space>"), "<Shift-Space>");
    assert_eq!(fmt("<Shift-Up>"), "<Shift-Up>");
}

#[test]
fn tab_and_backtab_normalize_to_one_canonical_form() {
    assert_eq!(key("<Shift-Tab>"), key("<BackTab>"));
    assert_eq!(key("<Shift-BackTab>"), key("<BackTab>"));
    assert_eq!(key("<Ctrl-BackTab>"), key("<Ctrl-Shift-Tab>"));
    assert_eq!(fmt("<Ctrl-BackTab>"), "<Ctrl-Shift-Tab>");
    assert_eq!(fmt("<Ctrl-Tab>"), "<Ctrl-Tab>");
}

#[test]
fn display_orders_modifiers_ctrl_alt_meta_shift() {
    assert_eq!(fmt("<Shift-Meta-Alt-Ctrl-Up>"), "<Ctrl-Alt-Meta-Shift-Up>");
    assert_eq!(fmt("<Alt-Ctrl-x>"), "<Ctrl-Alt-x>");
    assert_eq!(key("<Alt-Ctrl-x>"), key("<Ctrl-Alt-x>"));
    assert_eq!(key("<Ctrl-Alt-x>").modifiers, mods(true, true, false, false));
}

#[test]
fn every_formatted_key_parses_back_to_the_same_key() {
    let specs = [
        "a",
        "Z",
        "5",
        "<Space>",
        "<Ctrl-Space>",
        "<Ctrl-a>",
        "<Ctrl-Shift-a>",
        "<Alt-Shift-Tab>",
        "<Meta-Return>",
        "<Ctrl-Alt-Meta-Shift-F12>",
        "<less>",
        "<Ctrl-<>",
        "<Ctrl->>",
        "<Ctrl-->",
        "<BackTab>",
        "<Ctrl-Shift-Tab>",
        "é",
        "<Insert>",
        "<Ctrl-PageDown>",
    ];
    for spec in specs {
        let parsed = key(spec);
        let shown = format_key(&parsed);
        assert_eq!(key(&shown), parsed, "spec={spec} shown={shown}");
        assert_eq!(parse_key_sequence(&shown).unwrap(), vec![parsed.clone()], "spec={spec}");
        assert_eq!(parsed.to_string(), shown);
    }
}

#[test]
fn non_ascii_characters_follow_shift_case_rules() {
    assert_eq!(fmt("<Shift-é>"), "É");
    // `ß` uppercases to two characters, so it stays unchanged.
    assert_eq!(fmt("<Shift-ß>"), "ß");
    assert_eq!(parse_key_sequence("éa").unwrap(), vec![key("é"), key("a")]);
}

#[test]
fn parse_key_rejects_empty_unterminated_and_unknown_input() {
    assert_eq!(parse_key(""), Err(KeyParseError::Empty));
    assert_eq!(
        parse_key("<"),
        Err(KeyParseError::UnterminatedAngleBracket("<".to_owned()))
    );
    assert_eq!(
        parse_key("<Ctrl-x"),
        Err(KeyParseError::UnterminatedAngleBracket("<Ctrl-x".to_owned()))
    );
    assert_eq!(parse_key("<>"), Err(KeyParseError::UnknownKey("<>".to_owned())));
    assert_eq!(parse_key("jk"), Err(KeyParseError::UnknownKey("jk".to_owned())));
    assert_eq!(parse_key("<Foo>"), Err(KeyParseError::UnknownKey("<Foo>".to_owned())));
    assert_eq!(
        parse_key("<Hyper-x>"),
        Err(KeyParseError::UnknownKey("<Hyper-x>".to_owned()))
    );
    assert_eq!(
        parse_key("<Ctrl-Foo>"),
        Err(KeyParseError::UnknownKey("<Ctrl-Foo>".to_owned()))
    );
}

#[test]
fn parse_error_messages_name_the_offending_input() {
    assert_eq!(KeyParseError::Empty.to_string(), "empty key sequence");
    assert_eq!(
        parse_key("<Ctrl-x").unwrap_err().to_string(),
        "unterminated angle bracket in key '<Ctrl-x'"
    );
    assert_eq!(parse_key("<Foo>").unwrap_err().to_string(), "unknown key '<Foo>'");
}

#[test]
fn key_sequences_mix_plain_and_bracketed_keys() {
    assert_eq!(
        parse_key_sequence("<Ctrl-w>j").unwrap(),
        vec![key("<Ctrl-w>"), key("j")]
    );
    assert_eq!(
        parse_key_sequence("<Space>po").unwrap(),
        vec![key("<Space>"), key("p"), key("o")]
    );
    assert_eq!(
        parse_key_sequence("a<lt>b").unwrap(),
        vec![key("a"), key("<less>"), key("b")]
    );
    assert_eq!(format_key_sequence(&parse_key_sequence("a<lt>b").unwrap()), "a<less>b");
    assert_eq!(parse_key_sequence("<>>").unwrap(), vec![key(">")]);
    assert_eq!(
        parse_key_sequence("<Ctrl->>j").unwrap(),
        vec![key("<Ctrl->>"), key("j")]
    );
    assert_eq!(
        parse_key_sequence("a b").unwrap(),
        vec![key("a"), key("<Space>"), key("b")]
    );
    assert_eq!(parse_key_sequence("G").unwrap(), vec![key("<Shift-g>")]);
    assert_eq!(format_key_sequence(&[]), "");
}

#[test]
fn key_sequence_errors_report_the_bad_token() {
    assert_eq!(parse_key_sequence(""), Err(KeyParseError::Empty));
    assert_eq!(
        parse_key_sequence("g<Ctrl-x"),
        Err(KeyParseError::UnterminatedAngleBracket("<Ctrl-x".to_owned()))
    );
    assert_eq!(
        parse_key_sequence("g<Bogus>j"),
        Err(KeyParseError::UnknownKey("<Bogus>".to_owned()))
    );
    // A literal `<` has to be written as `<lt>` or `<less>`.
    assert!(parse_key_sequence("<<").is_err());
}

#[test]
fn text_char_and_special_key_classification() {
    assert_eq!(key("a").as_text_char(), Some('a'));
    assert_eq!(key("A").as_text_char(), Some('A'));
    assert_eq!(key("<Space>").as_text_char(), Some(' '));
    assert_eq!(key("<Ctrl-a>").as_text_char(), None);
    assert_eq!(key("<Shift-Space>").as_text_char(), None);
    assert_eq!(key("<Escape>").as_text_char(), None);

    assert!(!key("a").is_special_or_modified());
    assert!(!key("A").is_special_or_modified());
    assert!(!key("<Space>").is_special_or_modified());
    assert!(key("<Ctrl-a>").is_special_or_modified());
    assert!(key("<Alt-a>").is_special_or_modified());
    assert!(key("<Escape>").is_special_or_modified());
    assert!(key("<F1>").is_special_or_modified());
    assert!(key("<Up>").is_special_or_modified());
}

#[test]
fn from_char_maps_space_to_the_space_key() {
    assert_eq!(RiptideKey::from_char(' '), key("<Space>"));
    assert_eq!(RiptideKey::from_char(' ').code, KeyCode::Space);
    assert_eq!(RiptideKey::from_char('x'), key("x"));
}

#[test]
fn modifier_helpers() {
    assert!(KeyModifiers::NONE.is_empty());
    assert!(!KeyModifiers::NONE.has_non_shift());
    assert!(!mods(false, false, true, false).is_empty());
    assert!(!mods(false, false, true, false).has_non_shift());
    assert!(mods(true, false, false, false).has_non_shift());
    assert!(mods(false, true, false, false).has_non_shift());
    assert!(mods(false, false, false, true).has_non_shift());
}

#[test]
fn gpui_bare_modifier_presses_are_ignored() {
    for name in [
        "shift",
        "control",
        "ctrl",
        "alt",
        "super",
        "meta",
        "platform",
        "capslock",
        "numlock",
        "scrolllock",
        "Shift",
    ] {
        assert!(
            from_gpui_keystroke(&keystroke(name, None, Modifiers::default()), false).is_none(),
            "name={name}"
        );
    }
}

#[test]
fn gpui_named_keys_map_to_riptide_names() {
    let cases = [
        ("escape", "<Escape>"),
        ("enter", "<Return>"),
        ("space", "<Space>"),
        ("tab", "<Tab>"),
        ("backspace", "<BackSpace>"),
        ("delete", "<Delete>"),
        ("insert", "<Insert>"),
        ("up", "<Up>"),
        ("down", "<Down>"),
        ("left", "<Left>"),
        ("right", "<Right>"),
        ("home", "<Home>"),
        ("end", "<End>"),
        ("pageup", "<PageUp>"),
        ("pagedown", "<PageDown>"),
        ("f1", "<F1>"),
        ("f12", "<F12>"),
    ];
    for (name, expected) in cases {
        let converted = from_gpui_keystroke(&keystroke(name, None, Modifiers::default()), false).unwrap();
        assert_eq!(converted.to_string(), expected, "name={name}");
    }
    let shift_tab = from_gpui_keystroke(&keystroke("tab", None, Modifiers::default()), true).unwrap();
    assert_eq!(shift_tab.to_string(), "<BackTab>");
}

#[test]
fn gpui_modifiers_map_to_riptide_modifiers() {
    let ctrl_d = keystroke(
        "d",
        None,
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    assert_eq!(from_gpui_keystroke(&ctrl_d, false).unwrap(), key("<Ctrl-d>"));

    let alt_1 = keystroke(
        "1",
        Some("¡"),
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    assert_eq!(from_gpui_keystroke(&alt_1, false).unwrap(), key("<Alt-1>"));

    let platform_q = keystroke(
        "q",
        None,
        Modifiers {
            platform: true,
            ..Default::default()
        },
    );
    assert_eq!(from_gpui_keystroke(&platform_q, false).unwrap(), key("<Meta-q>"));

    let ctrl_shift_b = keystroke(
        "b",
        None,
        Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        },
    );
    assert_eq!(from_gpui_keystroke(&ctrl_shift_b, false).unwrap(), key("<Ctrl-B>"));

    let ctrl_space = keystroke(
        "space",
        None,
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    assert_eq!(from_gpui_keystroke(&ctrl_space, false).unwrap(), key("<Ctrl-Space>"));
}

#[test]
fn gpui_typed_characters_win_over_the_physical_key() {
    // Shift+; on a US layout types `:`; the typed character is the Riptide key.
    let shift_semicolon = keystroke(";", Some(":"), Modifiers::default());
    assert_eq!(from_gpui_keystroke(&shift_semicolon, true).unwrap(), key(":"));
    let upper = keystroke("g", Some("G"), Modifiers::default());
    assert_eq!(from_gpui_keystroke(&upper, true).unwrap(), key("G"));
    let typed_space = keystroke("x", Some(" "), Modifiers::default());
    assert_eq!(from_gpui_keystroke(&typed_space, false).unwrap(), key("<Space>"));
    // Control characters in `key_char` are ignored in favor of the key name.
    let control_char = keystroke("a", Some("\u{1}"), Modifiers::default());
    assert_eq!(from_gpui_keystroke(&control_char, false).unwrap(), key("a"));
}

#[test]
fn gpui_unknown_multi_character_keys_are_dropped() {
    assert!(from_gpui_keystroke(&keystroke("brightnessup", None, Modifiers::default()), false).is_none());
    let ctrl_unknown = keystroke(
        "brightnessup",
        None,
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    assert!(from_gpui_keystroke(&ctrl_unknown, false).is_none());
}

#[test]
fn remap_returns_the_canonical_key_when_nothing_matches() {
    let mut map = BTreeMap::new();
    map.insert("x".to_owned(), "y".to_owned());
    let raw = RiptideKey {
        code: KeyCode::Char('g'),
        modifiers: mods(false, false, true, false),
    };
    assert_eq!(remap_key_with_map(&raw, &map), key("G"));
    assert_eq!(remap_key_with_map(&key("x"), &map), key("y"));
    assert_eq!(remap_key_with_map(&key("j"), &BTreeMap::new()), key("j"));
}

#[test]
fn remap_skips_invalid_entries() {
    let mut map = BTreeMap::new();
    map.insert("<Bogus>".to_owned(), "j".to_owned());
    map.insert("a".to_owned(), "<Bogus>".to_owned());
    map.insert("b".to_owned(), "<Ctrl-c>".to_owned());
    assert_eq!(remap_key_with_map(&key("a"), &map), key("a"));
    assert_eq!(remap_key_with_map(&key("b"), &map), key("<Ctrl-c>"));
}

#[test]
fn remap_matches_alias_spellings_on_both_sides() {
    let mut map = BTreeMap::new();
    map.insert("<C-[>".to_owned(), "<Esc>".to_owned());
    map.insert("<S-Tab>".to_owned(), "<C-p>".to_owned());
    assert_eq!(remap_key_with_map(&key("<Ctrl-[>"), &map), key("<Escape>"));
    assert_eq!(remap_key_with_map(&key("<BackTab>"), &map), key("<Ctrl-p>"));
}

#[derive(Default)]
struct UrlConfig {
    global: HashMap<String, SettingValue>,
    scoped: Vec<(String, String, SettingValue)>,
}

impl ConfigAccess for UrlConfig {
    fn get(&self, name: &str) -> Option<SettingValue> {
        self.global.get(name).cloned()
    }

    fn get_for_url(&self, name: &str, url: &str) -> Option<SettingValue> {
        self.scoped
            .iter()
            .rev()
            .find(|(pattern, setting, _)| setting == name && crate::modal::keymap::glob_matches(pattern, url))
            .map(|(_, _, value)| value.clone())
    }

    fn set(&mut self, name: &str, value: SettingValue, _pattern: Option<&str>) -> anyhow::Result<()> {
        self.global.insert(name.to_owned(), value);
        Ok(())
    }

    fn theme(&self) -> ResolvedTheme {
        ResolvedTheme::default()
    }
}

#[test]
fn remap_key_prefers_url_scoped_mappings_over_global_ones() {
    let mut cfg = UrlConfig::default();
    assert_eq!(remap_key(&key("x"), &cfg, "https://a.test/"), key("x"));

    let mut global = BTreeMap::new();
    global.insert("x".to_owned(), "j".to_owned());
    cfg.global
        .insert("bindings.key_mappings".to_owned(), SettingValue::StringMap(global));
    let mut scoped = BTreeMap::new();
    scoped.insert("x".to_owned(), "k".to_owned());
    cfg.scoped.push((
        "*://scoped.test/*".to_owned(),
        "bindings.key_mappings".to_owned(),
        SettingValue::StringMap(scoped),
    ));

    assert_eq!(remap_key(&key("x"), &cfg, "https://a.test/"), key("j"));
    assert_eq!(remap_key(&key("x"), &cfg, "https://scoped.test/page"), key("k"));
}

#[test]
fn remap_key_ignores_non_map_settings() {
    let mut cfg = UrlConfig::default();
    cfg.global.insert(
        "bindings.key_mappings".to_owned(),
        SettingValue::String("x=j".to_owned()),
    );
    assert_eq!(remap_key(&key("x"), &cfg, "https://a.test/"), key("x"));
}
