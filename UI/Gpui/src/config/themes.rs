/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Built-in themes, `auto` theme selection, custom `themes/<name>.toml` loading, and `colors.*` overrides.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::Context as _;

use crate::contract::{ResolvedTheme, SettingValue, ThemePalette, ThemeSpec};

use super::schema::parse_color;

/// Names of all built-in themes plus the dynamic `"auto"` theme selector.
pub const BUILTIN_THEME_NAMES: &[&str] = &[
    "coccinel",
    "coccinel-light",
    "nord",
    "catppuccin",
    "gruvbox",
    "dracula",
    "tokyo-night",
    "solarized",
    "riptide",
    "riptide-light",
    "auto",
];

fn rgba_with_alpha(color: u32, alpha: u8) -> u32 {
    (color & 0xffff_ff00) | (alpha as u32)
}

fn mix_rgb(a: u32, b: u32, b_weight: u32, total: u32) -> u32 {
    let a_weight = total - b_weight;
    let r = (((a >> 24) & 0xff) * a_weight + ((b >> 24) & 0xff) * b_weight) / total;
    let g = (((a >> 16) & 0xff) * a_weight + ((b >> 16) & 0xff) * b_weight) / total;
    let bl = (((a >> 8) & 0xff) * a_weight + ((b >> 8) & 0xff) * b_weight) / total;
    (r << 24) | (g << 16) | (bl << 8) | 0xff
}

fn is_dark_color(color: u32) -> bool {
    let r = (color >> 24) & 0xff;
    let g = (color >> 16) & 0xff;
    let b = (color >> 8) & 0xff;
    // Rec. 601 integer luminance approximation (0..=255000).
    let luma = r * 299 + g * 587 + b * 114;
    luma < 128_000
}

fn from_palette(name: &str, is_dark: bool, palette: ThemePalette) -> ResolvedTheme {
    let overlay_tint = if is_dark { 0xffff_ff00 } else { 0x0000_0000 };
    let text_on_accent = if is_dark_color(palette.accent) {
        0xffff_ffff
    } else {
        palette.base
    };
    let text_on_insert = if is_dark_color(palette.green) {
        0xffff_ffff
    } else {
        palette.base
    };
    let text_on_passthrough = if is_dark_color(palette.orange) {
        0xffff_ffff
    } else {
        palette.base
    };
    let text_on_hint = if is_dark_color(palette.yellow) {
        0xffff_ffff
    } else {
        palette.base
    };
    let caret_bg = mix_rgb(palette.accent, palette.red, 3, 10);
    let text_on_caret = if is_dark_color(caret_bg) {
        0xffff_ffff
    } else {
        palette.base
    };
    let private_bg = if is_dark { 0xb48e_adff } else { 0x7c58_82ff };
    let private_fg = if is_dark_color(private_bg) {
        0xffff_ffff
    } else {
        0x1e1f_26ff
    };

    ResolvedTheme {
        name: name.to_owned(),
        is_dark,
        palette,

        window_bg: palette.base,
        page_bg: mix_rgb(palette.base, palette.surface, 1, 2),
        frame_border: rgba_with_alpha(overlay_tint, if is_dark { 0x1a } else { 0x1e }),
        split_divider: palette.base,
        split_active_border: rgba_with_alpha(palette.accent, 0xaa),
        scrim: if is_dark { 0x0000_0055 } else { 0x0000_0030 },

        tab_bar_bg: mix_rgb(palette.base, palette.surface, 1, 3),
        tab_bg: 0x0000_0000,
        tab_even_bg: rgba_with_alpha(overlay_tint, if is_dark { 0x06 } else { 0x08 }),
        tab_fg: mix_rgb(palette.muted, palette.fg, 2, 5),
        tab_hover_bg: rgba_with_alpha(overlay_tint, if is_dark { 0x10 } else { 0x12 }),
        tab_selected_bg: palette.surface2,
        tab_selected_fg: palette.fg,
        tab_selected_accent: palette.accent,
        tab_pinned_bg: palette.surface,
        tab_pinned_fg: palette.fg,
        tab_indicator_start: palette.accent,
        tab_indicator_error: palette.red,

        toolbar_bg: palette.surface,
        field_bg: rgba_with_alpha(overlay_tint, if is_dark { 0x0d } else { 0x0b }),
        field_border: rgba_with_alpha(overlay_tint, if is_dark { 0x16 } else { 0x1c }),
        field_focus_border: rgba_with_alpha(palette.accent, 0xcc),
        text: palette.fg,
        muted: palette.muted,
        icon: mix_rgb(palette.muted, palette.fg, 3, 5),
        disabled: mix_rgb(palette.surface3, palette.muted, 2, 5),
        hover: rgba_with_alpha(overlay_tint, 0x12),
        accent: palette.accent,
        accent_soft: rgba_with_alpha(palette.accent, 0x29),

        status_normal_bg: palette.surface,
        status_normal_fg: palette.fg,
        status_insert_bg: palette.green,
        status_insert_fg: text_on_insert,
        status_passthrough_bg: palette.orange,
        status_passthrough_fg: text_on_passthrough,
        status_caret_bg: caret_bg,
        status_caret_fg: text_on_caret,
        status_command_bg: palette.accent,
        status_command_fg: text_on_accent,
        status_hint_bg: palette.yellow,
        status_hint_fg: text_on_hint,
        status_private_bg: private_bg,
        status_private_fg: private_fg,
        status_url_http: palette.orange,
        status_url_https: palette.green,
        status_url_hover: palette.blue,
        status_url_error: palette.red,

        msg_info_bg: palette.surface2,
        msg_info_fg: palette.fg,
        msg_warning_bg: mix_rgb(palette.surface, palette.yellow, 2, 10),
        msg_warning_fg: palette.yellow,
        msg_error_bg: mix_rgb(palette.surface, palette.red, 2, 10),
        msg_error_fg: palette.red,

        overlay_bg: rgba_with_alpha(palette.surface, 0xee),
        overlay_border: rgba_with_alpha(overlay_tint, if is_dark { 0x22 } else { 0x24 }),
        completion_bg: palette.surface,
        completion_odd_bg: mix_rgb(palette.surface, palette.surface2, 1, 2),
        completion_fg: palette.fg,
        completion_desc_fg: palette.muted,
        completion_match_fg: palette.accent,
        completion_category_bg: palette.surface2,
        completion_category_fg: palette.fg,
        completion_selected_bg: mix_rgb(palette.surface3, palette.accent, 3, 10),
        completion_selected_fg: if is_dark { 0xffff_ffff } else { palette.fg },

        hint_bg: rgba_with_alpha(palette.yellow, 0xf2),
        hint_fg: text_on_hint,
        hint_border: rgba_with_alpha(palette.base, 0xaa),
        hint_match_fg: palette.red,

        prompt_bg: palette.surface2,
        prompt_fg: palette.fg,
        prompt_border: rgba_with_alpha(overlay_tint, 0x26),
        prompt_key_bg: palette.surface3,
        keyhint_suffix_fg: palette.accent,

        caret_cursor: palette.accent,
        caret_selection: rgba_with_alpha(palette.accent, 0x48),

        font_family: "sans-serif".to_owned(),
        font_size: 13.0,
        tab_radius: 9.0,
        overlay_radius: 14.0,
        hint_radius: 4.0,
        page_inset: 6.0,
    }
}

/// Returns a built-in theme by name (excluding `"auto"`).
pub fn builtin_theme(name: &str) -> Option<ResolvedTheme> {
    let normalized = name.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "coccinel" => Some(ResolvedTheme::default()),
        "coccinel-light" => Some(from_palette(
            "coccinel-light",
            false,
            ThemePalette {
                base: 0xf4f6_faff,
                surface: 0xffff_ffff,
                surface2: 0xe9ed_f5ff,
                surface3: 0xd9e0_ecff,
                fg: 0x1e24_30ff,
                muted: 0x5c66_7aff,
                accent: 0x2f68_d8ff,
                yellow: 0xb779_1fff,
                red: 0xc530_30ff,
                green: 0x2f85_5aff,
                blue: 0x2b6c_b0ff,
                orange: 0xc056_21ff,
            },
        )),
        "nord" => Some(from_palette(
            "nord",
            true,
            ThemePalette {
                base: 0x2e34_40ff,
                surface: 0x3b42_52ff,
                surface2: 0x434c_5eff,
                surface3: 0x4c56_6aff,
                fg: 0xecef_f4ff,
                muted: 0xa5b1_c5ff,
                accent: 0x88c0_d0ff,
                yellow: 0xebcb_8bff,
                red: 0xbf61_6aff,
                green: 0xa3be_8cff,
                blue: 0x81a1_c1ff,
                orange: 0xd087_70ff,
            },
        )),
        "catppuccin" => Some(from_palette(
            "catppuccin",
            true,
            ThemePalette {
                base: 0x1e1e_2eff,
                surface: 0x2427_3aff,
                surface2: 0x3132_44ff,
                surface3: 0x4547_5aff,
                fg: 0xcdd6_f4ff,
                muted: 0xa6ad_c8ff,
                accent: 0x89b4_faff,
                yellow: 0xf9e2_afff,
                red: 0xf38b_a8ff,
                green: 0xa6e3_a1ff,
                blue: 0x74c7_ecff,
                orange: 0xfab3_87ff,
            },
        )),
        "gruvbox" => Some(from_palette(
            "gruvbox",
            true,
            ThemePalette {
                base: 0x2828_28ff,
                surface: 0x3230_2fff,
                surface2: 0x3c38_36ff,
                surface3: 0x5049_45ff,
                fg: 0xebdb_b2ff,
                muted: 0xa899_84ff,
                accent: 0x83a5_98ff,
                yellow: 0xfabd_2fff,
                red: 0xfb49_34ff,
                green: 0xb8bb_26ff,
                blue: 0x83a5_98ff,
                orange: 0xfe80_19ff,
            },
        )),
        "dracula" => Some(from_palette(
            "dracula",
            true,
            ThemePalette {
                base: 0x282a_36ff,
                surface: 0x2f31_40ff,
                surface2: 0x383b_4dff,
                surface3: 0x4447_5aff,
                fg: 0xf8f8_f2ff,
                muted: 0x9aa5_c9ff,
                accent: 0xbd93_f9ff,
                yellow: 0xf1fa_8cff,
                red: 0xff55_55ff,
                green: 0x50fa_7bff,
                blue: 0x8be9_fdff,
                orange: 0xffb8_6cff,
            },
        )),
        "tokyo-night" => Some(from_palette(
            "tokyo-night",
            true,
            ThemePalette {
                base: 0x1a1b_26ff,
                surface: 0x2023_33ff,
                surface2: 0x292e_42ff,
                surface3: 0x3b42_61ff,
                fg: 0xc0ca_f5ff,
                muted: 0x8994_b8ff,
                accent: 0x7aa2_f7ff,
                yellow: 0xe0af_68ff,
                red: 0xf776_8eff,
                green: 0x9ece_6aff,
                blue: 0x7dcf_ffff,
                orange: 0xff9e_64ff,
            },
        )),
        "solarized" => Some(from_palette(
            "solarized",
            true,
            ThemePalette {
                base: 0x002b_36ff,
                surface: 0x0736_42ff,
                surface2: 0x1142_4fff,
                surface3: 0x2150_5dff,
                fg: 0xeee8_d5ff,
                muted: 0x93a1_a1ff,
                accent: 0x268b_d2ff,
                yellow: 0xb589_00ff,
                red: 0xdc32_2fff,
                green: 0x8599_00ff,
                blue: 0x2aa1_98ff,
                orange: 0xcb4b_16ff,
            },
        )),
        "riptide" => Some(from_palette(
            "riptide",
            true,
            ThemePalette {
                base: 0x1c1d_24ff,
                surface: 0x2426_30ff,
                surface2: 0x2e31_3eff,
                surface3: 0x3a3e_4eff,
                fg: 0xe6e9_f0ff,
                muted: 0x969d_adff,
                accent: 0x6c9e_f8ff,
                yellow: 0xe5c0_7bff,
                red: 0xe06c_75ff,
                green: 0x98c3_79ff,
                blue: 0x61af_efff,
                orange: 0xd19a_66ff,
            },
        )),
        "riptide-light" => Some(from_palette(
            "riptide-light",
            false,
            ThemePalette {
                base: 0xf5f5_f7ff,
                surface: 0xffff_ffff,
                surface2: 0xe8ea_efff,
                surface3: 0xd8dc_e4ff,
                fg: 0x2022_2aff,
                muted: 0x646a_78ff,
                accent: 0x2b6c_d6ff,
                yellow: 0xa674_10ff,
                red: 0xc23a_3aff,
                green: 0x2e7d_4bff,
                blue: 0x2268_b0ff,
                orange: 0xb85a_1cff,
            },
        )),
        _ => None,
    }
}

/// Loads a custom theme specification (`[palette]` and `[colors]`) from a TOML file.
pub fn load_theme_file(path: &Path) -> anyhow::Result<ThemeSpec> {
    let content = fs::read_to_string(path).with_context(|| format!("failed to read theme {}", path.display()))?;
    let spec: ThemeSpec =
        toml::from_str(&content).with_context(|| format!("failed to parse theme {}", path.display()))?;
    Ok(spec)
}

/// Loads all `*.toml` theme files from `dir`, keyed by filename stem.
pub fn load_themes_from_dir(dir: &Path) -> BTreeMap<String, ThemeSpec> {
    let mut out = BTreeMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if let Ok(spec) = load_theme_file(&path) {
            out.insert(stem.to_owned(), spec);
        }
    }
    out
}

fn palette_token(palette: &ThemePalette, token: &str) -> Option<u32> {
    match token.trim().to_ascii_lowercase().as_str() {
        "base" => Some(palette.base),
        "surface" => Some(palette.surface),
        "surface2" => Some(palette.surface2),
        "surface3" => Some(palette.surface3),
        "fg" => Some(palette.fg),
        "muted" => Some(palette.muted),
        "accent" => Some(palette.accent),
        "yellow" => Some(palette.yellow),
        "red" => Some(palette.red),
        "green" => Some(palette.green),
        "blue" => Some(palette.blue),
        "orange" => Some(palette.orange),
        _ => None,
    }
}

fn resolve_spec_color(palette: &ThemePalette, raw: &str) -> Option<u32> {
    parse_color(raw).or_else(|| palette_token(palette, raw))
}

fn apply_color_entry(theme: &mut ResolvedTheme, key: &str, color: u32) {
    let normalized = key.strip_prefix("colors.").unwrap_or(key);
    match normalized {
        "window_bg" => theme.window_bg = color,
        "page_bg" | "webpage.bg" => theme.page_bg = color,
        "frame_border" => theme.frame_border = color,
        "split_divider" => theme.split_divider = color,
        "split_active_border" => theme.split_active_border = color,
        "scrim" => theme.scrim = color,

        "tab_bar_bg" | "tabs.bar.bg" => theme.tab_bar_bg = color,
        "tab_bg" | "tabs.odd.bg" => theme.tab_bg = color,
        "tab_even_bg" | "tabs.even.bg" => theme.tab_even_bg = color,
        "tab_fg" | "tabs.even.fg" | "tabs.odd.fg" => theme.tab_fg = color,
        "tab_hover_bg" => theme.tab_hover_bg = color,
        "tab_selected_bg" | "tabs.selected.even.bg" | "tabs.selected.odd.bg" => theme.tab_selected_bg = color,
        "tab_selected_fg" | "tabs.selected.even.fg" | "tabs.selected.odd.fg" => theme.tab_selected_fg = color,
        "tab_selected_accent" | "tabs.selected.accent" => theme.tab_selected_accent = color,
        "tab_pinned_bg" | "tabs.pinned.even.bg" | "tabs.pinned.odd.bg" => theme.tab_pinned_bg = color,
        "tab_pinned_fg" | "tabs.pinned.even.fg" | "tabs.pinned.odd.fg" => theme.tab_pinned_fg = color,
        "tab_indicator_start" | "tabs.indicator.start" => theme.tab_indicator_start = color,
        "tab_indicator_error" | "tabs.indicator.error" => theme.tab_indicator_error = color,

        "toolbar_bg" => theme.toolbar_bg = color,
        "field_bg" => theme.field_bg = color,
        "field_border" => theme.field_border = color,
        "field_focus_border" => theme.field_focus_border = color,
        "text" => theme.text = color,
        "muted" => theme.muted = color,
        "icon" => theme.icon = color,
        "disabled" => theme.disabled = color,
        "hover" => theme.hover = color,
        "accent" => theme.accent = color,
        "accent_soft" => theme.accent_soft = color,

        "status_normal_bg" | "statusbar.normal.bg" => theme.status_normal_bg = color,
        "status_normal_fg" | "statusbar.normal.fg" => theme.status_normal_fg = color,
        "status_insert_bg" | "statusbar.insert.bg" => theme.status_insert_bg = color,
        "status_insert_fg" | "statusbar.insert.fg" => theme.status_insert_fg = color,
        "status_passthrough_bg" | "statusbar.passthrough.bg" => theme.status_passthrough_bg = color,
        "status_passthrough_fg" | "statusbar.passthrough.fg" => theme.status_passthrough_fg = color,
        "status_caret_bg" | "statusbar.caret.bg" => theme.status_caret_bg = color,
        "status_caret_fg" | "statusbar.caret.fg" => theme.status_caret_fg = color,
        "status_command_bg" | "statusbar.command.bg" => theme.status_command_bg = color,
        "status_command_fg" | "statusbar.command.fg" => theme.status_command_fg = color,
        "status_hint_bg" | "statusbar.hint.bg" => theme.status_hint_bg = color,
        "status_hint_fg" | "statusbar.hint.fg" => theme.status_hint_fg = color,
        "status_private_bg" | "statusbar.private.bg" => theme.status_private_bg = color,
        "status_private_fg" | "statusbar.private.fg" => theme.status_private_fg = color,
        "status_url_http" | "statusbar.url.success.http.fg" => theme.status_url_http = color,
        "status_url_https" | "statusbar.url.success.https.fg" => theme.status_url_https = color,
        "status_url_hover" | "statusbar.url.hover.fg" => theme.status_url_hover = color,
        "status_url_error" | "statusbar.url.error.fg" => theme.status_url_error = color,

        "msg_info_bg" | "messages.info.bg" => theme.msg_info_bg = color,
        "msg_info_fg" | "messages.info.fg" => theme.msg_info_fg = color,
        "msg_warning_bg" | "messages.warning.bg" => theme.msg_warning_bg = color,
        "msg_warning_fg" | "messages.warning.fg" => theme.msg_warning_fg = color,
        "msg_error_bg" | "messages.error.bg" => theme.msg_error_bg = color,
        "msg_error_fg" | "messages.error.fg" => theme.msg_error_fg = color,

        "overlay_bg" => theme.overlay_bg = color,
        "overlay_border" => theme.overlay_border = color,
        "completion_bg" | "completion.even.bg" => theme.completion_bg = color,
        "completion_odd_bg" | "completion.odd.bg" => theme.completion_odd_bg = color,
        "completion_fg" | "completion.fg" => theme.completion_fg = color,
        "completion_desc_fg" | "completion.description.fg" => theme.completion_desc_fg = color,
        "completion_match_fg" | "completion.match.fg" => theme.completion_match_fg = color,
        "completion_category_bg" | "completion.category.bg" => theme.completion_category_bg = color,
        "completion_category_fg" | "completion.category.fg" => theme.completion_category_fg = color,
        "completion_selected_bg" | "completion.item.selected.bg" => theme.completion_selected_bg = color,
        "completion_selected_fg" | "completion.item.selected.fg" => theme.completion_selected_fg = color,

        "hint_bg" | "hints.bg" => theme.hint_bg = color,
        "hint_fg" | "hints.fg" => theme.hint_fg = color,
        "hint_border" | "hints.border" => theme.hint_border = color,
        "hint_match_fg" | "hints.match.fg" => theme.hint_match_fg = color,

        "prompt_bg" | "prompts.bg" => theme.prompt_bg = color,
        "prompt_fg" | "prompts.fg" => theme.prompt_fg = color,
        "prompt_border" | "prompts.border" => theme.prompt_border = color,
        "prompt_key_bg" | "prompts.key.bg" => theme.prompt_key_bg = color,
        "keyhint_suffix_fg" | "keyhint.suffix.fg" => theme.keyhint_suffix_fg = color,

        "caret_cursor" => theme.caret_cursor = color,
        "caret_selection" => theme.caret_selection = color,
        _ => {}
    }
}

/// Converts a custom or Lua-defined [`ThemeSpec`] into a fully resolved theme.
pub fn resolve_theme_spec(name: &str, spec: &ThemeSpec) -> ResolvedTheme {
    let mut palette = ResolvedTheme::default().palette;
    for (key, raw) in &spec.palette {
        let Some(color) = parse_color(raw) else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "base" => palette.base = color,
            "surface" => palette.surface = color,
            "surface2" => palette.surface2 = color,
            "surface3" => palette.surface3 = color,
            "fg" => palette.fg = color,
            "muted" => palette.muted = color,
            "accent" => palette.accent = color,
            "yellow" => palette.yellow = color,
            "red" => palette.red = color,
            "green" => palette.green = color,
            "blue" => palette.blue = color,
            "orange" => palette.orange = color,
            _ => {}
        }
    }

    let is_dark = is_dark_color(palette.base);
    let mut theme = from_palette(name, is_dark, palette);
    for (key, raw) in &spec.colors {
        if let Some(color) = resolve_spec_color(&palette, raw) {
            apply_color_entry(&mut theme, key, color);
        }
    }
    theme
}

fn parse_font_size(raw: &str) -> Option<f32> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let value = if let Some(px) = trimmed.strip_suffix("px") {
        px.trim().parse::<f32>().ok()?
    } else if let Some(pt) = trimmed.strip_suffix("pt") {
        pt.trim().parse::<f32>().ok()? * 4.0 / 3.0
    } else {
        trimmed.parse::<f32>().ok()?
    };
    if value.is_finite() {
        Some(value.clamp(6.0, 72.0))
    } else {
        None
    }
}

/// Applies non-empty `colors.*`, `fonts.default_family`, `fonts.default_size`, and `hints.radius` overrides.
pub fn apply_setting_overrides(theme: &mut ResolvedTheme, values: &BTreeMap<String, SettingValue>) {
    // Apply even-row tab foreground before odd-row so odd-row remains authoritative when both are set.
    for key in [
        "colors.tabs.even.fg",
        "colors.tabs.pinned.even.fg",
        "colors.tabs.selected.even.fg",
    ] {
        if let Some(raw) = values.get(key).and_then(SettingValue::as_str)
            && !raw.is_empty()
            && let Some(color) = parse_color(raw)
        {
            apply_color_entry(theme, key, color);
        }
    }

    for (key, value) in values {
        if !key.starts_with("colors.")
            || matches!(
                key.as_str(),
                "colors.tabs.even.fg" | "colors.tabs.pinned.even.fg" | "colors.tabs.selected.even.fg"
            )
        {
            continue;
        }
        if let Some(raw) = value.as_str()
            && !raw.is_empty()
            && let Some(color) = parse_color(raw)
        {
            apply_color_entry(theme, key, color);
        }
    }

    if let Some(family) = values.get("fonts.default_family").and_then(SettingValue::as_str)
        && !family.trim().is_empty()
    {
        theme.font_family = family.trim().to_owned();
    }

    if let Some(size_str) = values.get("fonts.default_size").and_then(SettingValue::as_str)
        && let Some(size) = parse_font_size(size_str)
    {
        theme.font_size = size;
    }

    if let Some(radius) = values.get("hints.radius").and_then(SettingValue::as_int)
        && radius >= 0
    {
        theme.hint_radius = radius as f32;
    }
}

/// Resolves the active [`ResolvedTheme`] considering `auto`, custom themes, built-in themes, and `colors.*` overrides.
pub fn resolve_theme(
    theme_name: &str,
    auto_dark: &str,
    auto_light: &str,
    prefers_dark: bool,
    custom_themes: &BTreeMap<String, ThemeSpec>,
    values: &BTreeMap<String, SettingValue>,
) -> ResolvedTheme {
    let target = if theme_name.trim().eq_ignore_ascii_case("auto") {
        let candidate = if prefers_dark { auto_dark } else { auto_light };
        if candidate.trim().eq_ignore_ascii_case("auto") || candidate.trim().is_empty() {
            if prefers_dark { "coccinel" } else { "coccinel-light" }
        } else {
            candidate.trim()
        }
    } else {
        theme_name.trim()
    };

    let mut theme = if let Some(spec) = custom_themes.get(target) {
        resolve_theme_spec(target, spec)
    } else {
        builtin_theme(target).unwrap_or_default()
    };

    apply_setting_overrides(&mut theme, values);
    theme
}

#[cfg(test)]
#[path = "themes_tests.rs"]
mod themes_tests;
