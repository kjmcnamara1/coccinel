/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for built-in themes, `auto` selection, custom theme files, and color and font overrides.

use std::collections::BTreeMap;
use std::fs;

use super::*;
use crate::config::test_support::TempDir;

fn builtins_where(is_dark: bool) -> Vec<&'static str> {
    BUILTIN_THEME_NAMES
        .iter()
        .copied()
        .filter(|name| *name != "auto" && builtin_theme(name).unwrap().is_dark == is_dark)
        .collect()
}

fn spec(palette: &[(&str, &str)], colors: &[(&str, &str)]) -> ThemeSpec {
    ThemeSpec {
        palette: palette
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        colors: colors.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
    }
}

fn values(pairs: &[(&str, SettingValue)]) -> BTreeMap<String, SettingValue> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

fn s(text: &str) -> SettingValue {
    SettingValue::String(text.to_owned())
}

fn resolve(name: &str, prefers_dark: bool) -> ResolvedTheme {
    resolve_theme(
        name,
        "fret",
        "fret-light",
        prefers_dark,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
}

#[test]
fn builtin_list_has_the_common_themes_plus_auto() {
    assert_eq!(BUILTIN_THEME_NAMES.last(), Some(&"auto"));
    for name in [
        "nord",
        "dracula",
        "catppuccin-latte",
        "catppuccin-mocha",
        "gruvbox-dark",
        "tokyo-night",
    ] {
        assert!(BUILTIN_THEME_NAMES.contains(&name), "{name}");
    }
    // `one-dark` and `one-light` remain distinct built-in themes after `fret` adopted the soundhole palette.
    assert!(BUILTIN_THEME_NAMES.contains(&"one-dark"));
    assert!(BUILTIN_THEME_NAMES.contains(&"one-light"));
    assert_eq!(builtin_theme("one-dark").unwrap().name, "one-dark");
    assert_eq!(builtin_theme("one-light").unwrap().name, "one-light");
    assert_ne!(
        builtin_theme("one-dark").unwrap().palette,
        builtin_theme("fret").unwrap().palette
    );
    assert_ne!(
        builtin_theme("one-light").unwrap().palette,
        builtin_theme("fret-light").unwrap().palette
    );
    // The older names still work.
    assert_eq!(builtin_theme("catppuccin").unwrap().name, "catppuccin-mocha");
    assert_eq!(builtin_theme("Gruvbox").unwrap().name, "gruvbox-dark");
}

#[test]
fn fret_themes_use_the_soundhole_icon_palette() {
    let dark = builtin_theme("fret").unwrap();
    assert_eq!(dark.palette.base, 0x1e18_15ff);
    assert_eq!(dark.palette.fg, 0xf5ee_e2ff);
    assert_eq!(dark.palette.accent, 0xd96b_38ff);
    assert_eq!(dark.palette.yellow, 0xd9a0_5bff);

    let light = builtin_theme("fret-light").unwrap();
    assert_eq!(light.palette.base, 0xf5ee_e2ff);
    assert_eq!(light.palette.surface, 0xe8df_d0ff);
    assert_eq!(light.palette.fg, 0x1e18_15ff);
    assert_eq!(light.palette.accent, 0x9641_1cff);
}

#[test]
fn color_for_key_and_format_hex_cover_schema_color_settings() {
    let theme = builtin_theme("fret").unwrap();
    assert_eq!(format_hex_color(0x2820_1bff), "#28201b");
    assert_eq!(format_hex_color(0xd9a0_5bf2), "#d9a05bf2");
    assert_eq!(color_for_key(&theme, "colors.tabs.bar.bg"), Some(theme.tab_bar_bg));
    for meta in crate::config::schema::all_settings() {
        if meta.setting_type == crate::config::schema::SettingType::Color {
            assert!(
                color_for_key(&theme, meta.name).is_some(),
                "missing color_for_key mapping for {}",
                meta.name
            );
        }
    }
}

#[test]
fn every_builtin_resolves_with_its_own_name_and_brightness() {
    for name in &builtins_where(true) {
        let theme = builtin_theme(name).unwrap_or_else(|| panic!("missing built-in {name}"));
        assert_eq!(theme.name, *name);
        assert!(theme.is_dark, "{name} should be dark");
    }
    for name in &builtins_where(false) {
        let theme = builtin_theme(name).unwrap_or_else(|| panic!("missing built-in {name}"));
        assert_eq!(theme.name, *name);
        assert!(!theme.is_dark, "{name} should be light");
    }
}

#[test]
fn builtin_palettes_are_distinct() {
    let names: Vec<&str> = BUILTIN_THEME_NAMES
        .iter()
        .copied()
        .filter(|name| *name != "auto")
        .collect();
    for (i, a) in names.iter().enumerate() {
        for b in &names[i + 1..] {
            assert_ne!(
                builtin_theme(a).unwrap().palette,
                builtin_theme(b).unwrap().palette,
                "{a} and {b} share a palette"
            );
        }
    }
}

#[test]
fn builtin_lookup_is_case_and_space_insensitive_and_auto_is_not_a_builtin() {
    assert_eq!(builtin_theme("  Nord ").unwrap().name, "nord");
    assert!(builtin_theme("auto").is_none());
    assert!(builtin_theme("no-such-theme").is_none());
    assert!(builtin_theme("").is_none());
}

#[test]
fn fret_builtin_is_the_default_theme() {
    assert_eq!(builtin_theme("fret").unwrap(), ResolvedTheme::default());
}

#[test]
fn unknown_theme_name_falls_back_to_the_default() {
    let theme = resolve("does-not-exist", true);
    assert_eq!(theme, ResolvedTheme::default());
}

#[test]
fn auto_uses_the_dark_or_light_setting_by_preference() {
    let custom = BTreeMap::new();
    let none = BTreeMap::new();
    let dark = resolve_theme("auto", "nord", "riptide-light", true, &custom, &none);
    assert_eq!(dark.name, "nord");
    let light = resolve_theme("auto", "nord", "riptide-light", false, &custom, &none);
    assert_eq!(light.name, "riptide-light");
    // Matching `auto` ignores case and surrounding space.
    assert_eq!(
        resolve_theme(" AUTO ", "dracula", "riptide-light", true, &custom, &none).name,
        "dracula"
    );
}

#[test]
fn auto_pointing_at_auto_or_empty_falls_back_to_fret_pair() {
    let custom = BTreeMap::new();
    let none = BTreeMap::new();
    assert_eq!(resolve_theme("auto", "auto", "", true, &custom, &none).name, "fret");
    assert_eq!(
        resolve_theme("auto", "auto", "", false, &custom, &none).name,
        "fret-light"
    );
    assert_eq!(
        resolve_theme("auto", "  ", "AUTO", false, &custom, &none).name,
        "fret-light"
    );
}

#[test]
fn auto_can_select_a_custom_theme() {
    let custom = BTreeMap::from([("midnight".to_owned(), spec(&[("base", "#000010")], &[]))]);
    let theme = resolve_theme("auto", "midnight", "riptide-light", true, &custom, &BTreeMap::new());
    assert_eq!(theme.name, "midnight");
    assert_eq!(theme.palette.base, 0x0000_10ff);
}

#[test]
fn custom_theme_shadows_a_builtin_of_the_same_name() {
    let custom = BTreeMap::from([("nord".to_owned(), spec(&[("base", "#ffffff")], &[]))]);
    let theme = resolve_theme("nord", "", "", true, &custom, &BTreeMap::new());
    assert_eq!(theme.palette.base, 0xffff_ffff);
    assert!(!theme.is_dark);
}

#[test]
fn custom_palette_sets_every_named_slot_and_ignores_unknown_or_bad_entries() {
    let theme = resolve_theme_spec(
        "full",
        &spec(
            &[
                ("base", "#010101"),
                ("surface", "#020202"),
                ("surface2", "#030303"),
                ("surface3", "#040404"),
                ("fg", "#fefefe"),
                ("muted", "#050505"),
                ("accent", "#060606"),
                ("yellow", "#070707"),
                ("red", "#080808"),
                ("green", "#090909"),
                ("blue", "#0a0a0a"),
                ("ORANGE", "#0b0b0b"),
                ("bogus", "#ffffff"),
            ],
            &[],
        ),
    );
    let p = theme.palette;
    assert_eq!(
        [
            p.base, p.surface, p.surface2, p.surface3, p.fg, p.muted, p.accent, p.yellow, p.red, p.green, p.blue,
            p.orange
        ],
        [
            0x0101_01ff,
            0x0202_02ff,
            0x0303_03ff,
            0x0404_04ff,
            0xfefe_feff,
            0x0505_05ff,
            0x0606_06ff,
            0x0707_07ff,
            0x0808_08ff,
            0x0909_09ff,
            0x0a0a_0aff,
            0x0b0b_0bff
        ]
    );

    // An unparsable color keeps the default slot.
    let fallback = resolve_theme_spec("bad", &spec(&[("accent", "not-a-color")], &[]));
    assert_eq!(fallback.palette.accent, ResolvedTheme::default().palette.accent);
}

#[test]
fn custom_theme_brightness_follows_its_base_color() {
    assert!(resolve_theme_spec("d", &spec(&[("base", "#101010")], &[])).is_dark);
    assert!(!resolve_theme_spec("l", &spec(&[("base", "#f0f0f0")], &[])).is_dark);
}

#[test]
fn custom_colors_accept_literals_palette_tokens_and_both_key_styles() {
    let theme = resolve_theme_spec(
        "mix",
        &spec(
            &[("base", "#101010"), ("accent", "#ff0000")],
            &[
                ("hints.bg", "accent"),
                ("colors.prompts.fg", "#00ff00"),
                ("tab_bar_bg", "rgb(1, 2, 3)"),
                ("statusbar.normal.bg", "nonsense"),
                ("unknown.key", "#123456"),
            ],
        ),
    );
    assert_eq!(theme.hint_bg, 0xff00_00ff);
    assert_eq!(theme.prompt_fg, 0x00ff_00ff);
    assert_eq!(theme.tab_bar_bg, 0x0102_03ff);
    let baseline = resolve_theme_spec("mix", &spec(&[("base", "#101010"), ("accent", "#ff0000")], &[]));
    assert_eq!(theme.status_normal_bg, baseline.status_normal_bg);
}

#[test]
fn theme_file_with_palette_and_colors_loads() {
    let temp = TempDir::new("theme-file");
    let path = temp.path().join("kanagawa.toml");
    fs::write(
        &path,
        "[palette]\nbase = \"#181616\"\naccent = \"#8ba4b0\"\n\n[colors]\n\"completion.item.selected.bg\" = \"#2d4f67\"\n",
    )
    .unwrap();
    let loaded = load_theme_file(&path).unwrap();
    assert_eq!(
        loaded,
        spec(
            &[("base", "#181616"), ("accent", "#8ba4b0")],
            &[("completion.item.selected.bg", "#2d4f67")]
        )
    );
    assert_eq!(
        resolve_theme_spec("kanagawa", &loaded).completion_selected_bg,
        0x2d4f_67ff
    );
}

#[test]
fn theme_file_sections_are_optional_and_bad_files_error() {
    let temp = TempDir::new("theme-file-edge");
    let empty = temp.path().join("empty.toml");
    fs::write(&empty, "").unwrap();
    assert_eq!(load_theme_file(&empty).unwrap(), ThemeSpec::default());

    let broken = temp.path().join("broken.toml");
    fs::write(&broken, "[palette\n").unwrap();
    assert!(load_theme_file(&broken).is_err());
    assert!(load_theme_file(&temp.path().join("missing.toml")).is_err());
}

#[test]
fn themes_dir_loads_toml_files_by_stem_and_skips_others() {
    let temp = TempDir::new("theme-dir");
    let dir = temp.path().join("themes");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("ocean.toml"), "[palette]\nbase = \"#001122\"\n").unwrap();
    fs::write(dir.join("Forest.toml"), "[palette]\nbase = \"#002200\"\n").unwrap();
    fs::write(dir.join("broken.toml"), "[palette\n").unwrap();
    fs::write(dir.join("notes.txt"), "[palette]\n").unwrap();
    fs::write(dir.join("noext"), "[palette]\n").unwrap();
    let loaded = load_themes_from_dir(&dir);
    assert_eq!(
        loaded.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["Forest", "ocean"]
    );
    assert_eq!(loaded["ocean"].palette["base"], "#001122");

    assert!(load_themes_from_dir(&temp.path().join("missing")).is_empty());
}

#[test]
fn color_settings_override_the_theme_and_empty_values_are_ignored() {
    let mut theme = ResolvedTheme::default();
    let before = theme.clone();
    apply_setting_overrides(
        &mut theme,
        &values(&[
            ("colors.hints.bg", s("#123456")),
            ("colors.statusbar.insert.bg", s("rgba(255, 0, 0, 0.5)")),
            ("colors.completion.fg", s("")),
            ("colors.prompts.bg", s("garbage")),
        ]),
    );
    assert_eq!(theme.hint_bg, 0x1234_56ff);
    assert_eq!(theme.status_insert_bg, 0xff00_0080);
    assert_eq!(theme.completion_fg, before.completion_fg);
    assert_eq!(theme.prompt_bg, before.prompt_bg);
}

#[test]
fn odd_tab_foreground_wins_over_even_when_both_are_set() {
    let mut theme = ResolvedTheme::default();
    apply_setting_overrides(
        &mut theme,
        &values(&[
            ("colors.tabs.even.fg", s("#111111")),
            ("colors.tabs.odd.fg", s("#222222")),
        ]),
    );
    assert_eq!(theme.tab_fg, 0x2222_22ff);

    let mut even_only = ResolvedTheme::default();
    apply_setting_overrides(&mut even_only, &values(&[("colors.tabs.even.fg", s("#111111"))]));
    assert_eq!(even_only.tab_fg, 0x1111_11ff);
}

#[test]
fn font_family_size_and_hint_radius_overrides() {
    let mut theme = ResolvedTheme::default();
    apply_setting_overrides(
        &mut theme,
        &values(&[
            ("fonts.default_family", s("  Inter  ")),
            ("fonts.default_size", s("12pt")),
            ("hints.radius", SettingValue::Int(7)),
        ]),
    );
    assert_eq!(theme.font_family, "Inter");
    assert_eq!(theme.font_size, 16.0);
    assert_eq!(theme.hint_radius, 7.0);

    for (raw, expected) in [("15px", 15.0), ("14", 14.0), ("1px", 6.0), ("500px", 72.0)] {
        let mut t = ResolvedTheme::default();
        apply_setting_overrides(&mut t, &values(&[("fonts.default_size", s(raw))]));
        assert_eq!(t.font_size, expected, "fonts.default_size = {raw}");
    }
}

#[test]
fn invalid_font_and_radius_overrides_keep_theme_values() {
    let mut theme = ResolvedTheme::default();
    let before = theme.clone();
    apply_setting_overrides(
        &mut theme,
        &values(&[
            ("fonts.default_family", s("   ")),
            ("fonts.default_size", s("large")),
            ("hints.radius", SettingValue::Int(-1)),
        ]),
    );
    assert_eq!(theme.font_family, before.font_family);
    assert_eq!(theme.font_size, before.font_size);
    assert_eq!(theme.hint_radius, before.hint_radius);
}

#[test]
fn overrides_apply_on_top_of_auto_and_custom_themes() {
    let custom = BTreeMap::from([(
        "midnight".to_owned(),
        spec(&[("base", "#000010")], &[("hints.bg", "#abcdef")]),
    )]);
    let theme = resolve_theme(
        "auto",
        "midnight",
        "",
        true,
        &custom,
        &values(&[("colors.hints.bg", s("#010203"))]),
    );
    assert_eq!(theme.name, "midnight");
    assert_eq!(theme.hint_bg, 0x0102_03ff);
}

#[test]
fn fonts_parse_styles_sizes_and_families() {
    let font = parse_font_spec("bold 16px Fira Code", "Inter", 13.0).unwrap();
    assert_eq!(
        (font.family.as_str(), font.size, font.is_bold, font.is_italic),
        ("Fira Code", 16.0, true, false)
    );
    let font = parse_font_spec("italic default_size default_family", "Inter", 13.0).unwrap();
    assert_eq!(
        (font.family.as_str(), font.size, font.is_bold, font.is_italic),
        ("Inter", 13.0, false, true)
    );
    assert_eq!(parse_font_spec("monospace", "Inter", 13.0).unwrap().family, "monospace");
    assert!(parse_font_spec("  ", "Inter", 13.0).is_none());
}

#[test]
fn private_tint_applies_purplish_shift_preserving_polarity_for_every_builtin_theme() {
    for &name in BUILTIN_THEME_NAMES {
        if name == "auto" {
            continue;
        }
        let base = builtin_theme(name).unwrap();
        let private = base.with_private_tint();
        assert_ne!(private.tab_bar_bg, base.tab_bar_bg, "{name} tab_bar_bg");
        assert_ne!(private.window_bg, base.window_bg, "{name} window_bg");
        assert_ne!(private.status_normal_bg, base.status_normal_bg, "{name} status_normal_bg");
        assert_ne!(private.overlay_bg, base.overlay_bg, "{name} overlay_bg");
        assert_eq!(is_dark_color(private.tab_bar_bg), base.is_dark, "{name} polarity");
        // Blue should rise relative to green when shifted toward purple.
        let bg_diff = |c: u32| ((c >> 8) & 0xff) as i32 - ((c >> 16) & 0xff) as i32;
        assert!(
            bg_diff(private.tab_bar_bg) > bg_diff(base.tab_bar_bg),
            "{name} should shift toward purple"
        );
    }
}
