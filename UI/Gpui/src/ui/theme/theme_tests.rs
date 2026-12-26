/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests of the theme lookups that color the chrome.

use std::collections::BTreeMap;

use super::*;
use crate::config::themes::{BUILTIN_THEME_NAMES, builtin_theme, resolve_theme};
use crate::contract::{Mode, ResolvedTheme, SettingValue};

#[test]
fn every_mode_has_its_statusbar_colors() {
    let theme = ResolvedTheme::default();
    let pair = |bg: u32, fg: u32| (color(bg), color(fg));
    for mode in Mode::ALL {
        let expected = match mode {
            Mode::Normal => pair(theme.status_normal_bg, theme.status_normal_fg),
            Mode::Insert => pair(theme.status_insert_bg, theme.status_insert_fg),
            Mode::Passthrough => pair(theme.status_passthrough_bg, theme.status_passthrough_fg),
            Mode::Caret => pair(theme.status_caret_bg, theme.status_caret_fg),
            Mode::Command | Mode::Prompt | Mode::YesNo => pair(theme.status_command_bg, theme.status_command_fg),
            Mode::Hint => pair(theme.status_hint_bg, theme.status_hint_fg),
            Mode::SetMark | Mode::JumpMark => pair(theme.palette.blue, theme.palette.base),
            Mode::RecordMacro | Mode::RunMacro => pair(theme.palette.red, theme.palette.base),
        };
        assert_eq!(mode_colors(&theme, mode, false), expected, "{mode:?}");
        // Only normal mode turns private; other modes keep their own colors.
        let private = if mode == Mode::Normal {
            pair(theme.status_private_bg, theme.status_private_fg)
        } else {
            expected
        };
        assert_eq!(mode_colors(&theme, mode, true), private, "{mode:?}");
    }
}

#[test]
fn url_colors_follow_the_scheme() {
    let theme = ResolvedTheme::default();
    assert_eq!(
        url_color(&theme, "  HTTPS://A.EXAMPLE/", false),
        color(theme.status_url_https)
    );
    assert_eq!(
        url_color(&theme, "Http://a.example/", false),
        color(theme.status_url_http)
    );
    assert_eq!(url_color(&theme, "httpsfoo", false), color(theme.muted));
    assert_eq!(url_color(&theme, "file:///tmp/x", false), color(theme.muted));
    assert_eq!(url_color(&theme, "", false), color(theme.muted));
    assert_eq!(url_color(&theme, "about:blank", true), color(theme.status_url_error));
}

#[test]
fn font_sizes_and_insets_stay_in_range() {
    let mut theme = ResolvedTheme {
        font_size: 4.0,
        ..ResolvedTheme::default()
    };
    assert_eq!(
        (ui_font_size(&theme), meta_font_size(&theme), title_font_size(&theme)),
        (10.0, 9.0, 12.0)
    );
    theme.font_size = 40.0;
    assert_eq!(
        (ui_font_size(&theme), meta_font_size(&theme), title_font_size(&theme)),
        (24.0, 22.0, 26.0)
    );
    theme.page_inset = -3.0;
    assert_eq!(effective_page_inset(&theme, false, false), 0.0);
    theme.page_inset = 8.0;
    assert_eq!(effective_page_inset(&theme, true, false), 0.0);
    assert_eq!(effective_page_inset(&theme, false, true), 0.0);
    assert_eq!(effective_page_inset(&theme, false, false), 8.0);
}

#[test]
fn private_windows_take_the_private_accent() {
    let theme = ResolvedTheme::default();
    assert_eq!(effective_accent(&theme, None, true), theme.status_private_bg);
    assert_eq!(with_alpha_u32(0x1122_3344, 0x80), 0x1122_3380);
    assert_eq!(color_with_alpha(0xffff_ffff, 2.0).a, 1.0);
    assert_eq!(color_with_alpha(0xffff_ffff, -1.0).a, 0.0);
}

#[test]
fn every_builtin_theme_resolves_to_distinct_mode_colors() {
    for name in BUILTIN_THEME_NAMES.iter().filter(|name| **name != "auto") {
        let theme = builtin_theme(name).unwrap_or_else(|| panic!("{name} is a built-in theme"));
        let normal = mode_colors(&theme, Mode::Normal, false);
        assert_ne!(normal, mode_colors(&theme, Mode::Insert, false), "{name}");
        assert_ne!(normal.0, normal.1, "{name} has readable normal mode text");
        assert_ne!(
            url_color(&theme, "https://a/", false),
            url_color(&theme, "https://a/", true),
            "{name}"
        );
    }
}

#[test]
fn color_settings_flow_into_the_chrome_colors() {
    let mut values = BTreeMap::new();
    values.insert(
        "colors.statusbar.insert.bg".to_owned(),
        SettingValue::String("#123456".to_owned()),
    );
    values.insert(
        "colors.statusbar.url.success.https.fg".to_owned(),
        SettingValue::String("#abcdef".to_owned()),
    );
    let theme = resolve_theme("nord", "nord", "nord", true, &BTreeMap::new(), &values);
    assert_eq!(mode_colors(&theme, Mode::Insert, false).0, color(0x1234_56ff));
    assert_eq!(url_color(&theme, "https://a/", false), color(0xabcd_efff));
    // `auto` picks the dark or light theme from the preference.
    let dark = resolve_theme("auto", "dracula", "solarized", true, &BTreeMap::new(), &BTreeMap::new());
    let light = resolve_theme(
        "auto",
        "dracula",
        "solarized",
        false,
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    assert_eq!(dark, builtin_theme("dracula").unwrap());
    assert_eq!(light, builtin_theme("solarized").unwrap());
}
