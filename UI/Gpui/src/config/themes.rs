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

use crate::contract::{FontSpec, ResolvedTheme, SettingValue, ThemePalette, ThemeSpec};

use super::schema::parse_color;

/// The built-in themes: a name, whether it is dark, and its palette. `fret` and `fret-light` use the
/// soundhole icon's ebony, rosewood, spruce, ivory, brass, and copper palette.
#[rustfmt::skip]
const PRESETS: &[(&str, bool, ThemePalette)] = &[
    ("fret", true, ThemePalette { base: 0x1e18_15ff, surface: 0x2820_1bff, surface2: 0x3327_20ff, surface3: 0x4332_27ff, fg: 0xf5ee_e2ff, muted: 0xb8b0_a4ff, accent: 0xd96b_38ff, yellow: 0xd9a0_5bff, red: 0xd971_66ff, green: 0x95ab_74ff, blue: 0x7ea1_a6ff, orange: 0xc981_4dff }),
    ("fret-light", false, ThemePalette { base: 0xf5ee_e2ff, surface: 0xe8df_d0ff, surface2: 0xddd0_b9ff, surface3: 0xd0bf_a2ff, fg: 0x1e18_15ff, muted: 0x523c_2dff, accent: 0x9641_1cff, yellow: 0x7852_18ff, red: 0x9633_29ff, green: 0x4360_31ff, blue: 0x3159_60ff, orange: 0x8e4a_1cff }),
    ("one-dark", true, ThemePalette { base: 0x282c_33ff, surface: 0x2f34_3eff, surface2: 0x363c_46ff, surface3: 0x454a_56ff, fg: 0xdce0_e5ff, muted: 0xa9af_bcff, accent: 0x74ad_e8ff, yellow: 0xdec1_84ff, red: 0xd072_77ff, green: 0xa1c1_81ff, blue: 0x74ad_e8ff, orange: 0xbf95_6aff }),
    ("one-light", false, ThemePalette { base: 0xfafa_faff, surface: 0xebeb_ecff, surface2: 0xdfdf_e0ff, surface3: 0xc9c9_caff, fg: 0x2425_29ff, muted: 0x5858_5aff, accent: 0x5c78_e2ff, yellow: 0xa488_19ff, red: 0xd361_51ff, green: 0x669f_59ff, blue: 0x5c78_e2ff, orange: 0xad6e_25ff }),
    ("nord", true, ThemePalette { base: 0x2e34_40ff, surface: 0x3b42_52ff, surface2: 0x434c_5eff, surface3: 0x4c56_6aff, fg: 0xecef_f4ff, muted: 0xa5b1_c5ff, accent: 0x88c0_d0ff, yellow: 0xebcb_8bff, red: 0xbf61_6aff, green: 0xa3be_8cff, blue: 0x81a1_c1ff, orange: 0xd087_70ff }),
    ("dracula", true, ThemePalette { base: 0x282a_36ff, surface: 0x2f31_40ff, surface2: 0x383b_4dff, surface3: 0x4447_5aff, fg: 0xf8f8_f2ff, muted: 0x9aa5_c9ff, accent: 0xbd93_f9ff, yellow: 0xf1fa_8cff, red: 0xff55_55ff, green: 0x50fa_7bff, blue: 0x8be9_fdff, orange: 0xffb8_6cff }),
    ("catppuccin-latte", false, ThemePalette { base: 0xeff1_f5ff, surface: 0xe6e9_efff, surface2: 0xccd0_daff, surface3: 0xbcc0_ccff, fg: 0x4c4f_69ff, muted: 0x6c6f_85ff, accent: 0x1e66_f5ff, yellow: 0xdf8e_1dff, red: 0xd20f_39ff, green: 0x40a0_2bff, blue: 0x209f_b5ff, orange: 0xfe64_0bff }),
    ("catppuccin-frappe", true, ThemePalette { base: 0x3034_46ff, surface: 0x373b_50ff, surface2: 0x4145_59ff, surface3: 0x5157_6dff, fg: 0xc6d0_f5ff, muted: 0xa5ad_ceff, accent: 0x8caa_eeff, yellow: 0xe5c8_90ff, red: 0xe782_84ff, green: 0xa6d1_89ff, blue: 0x85c1_dcff, orange: 0xef9f_76ff }),
    ("catppuccin-macchiato", true, ThemePalette { base: 0x2427_3aff, surface: 0x2b2f_45ff, surface2: 0x363a_4fff, surface3: 0x494d_64ff, fg: 0xcad3_f5ff, muted: 0xa5ad_cbff, accent: 0x8aad_f4ff, yellow: 0xeed4_9fff, red: 0xed87_96ff, green: 0xa6da_95ff, blue: 0x7dc4_e4ff, orange: 0xf5a9_7fff }),
    ("catppuccin-mocha", true, ThemePalette { base: 0x1e1e_2eff, surface: 0x2427_3aff, surface2: 0x3132_44ff, surface3: 0x4547_5aff, fg: 0xcdd6_f4ff, muted: 0xa6ad_c8ff, accent: 0x89b4_faff, yellow: 0xf9e2_afff, red: 0xf38b_a8ff, green: 0xa6e3_a1ff, blue: 0x74c7_ecff, orange: 0xfab3_87ff }),
    ("gruvbox-dark", true, ThemePalette { base: 0x2828_28ff, surface: 0x3230_2fff, surface2: 0x3c38_36ff, surface3: 0x5049_45ff, fg: 0xebdb_b2ff, muted: 0xa899_84ff, accent: 0x83a5_98ff, yellow: 0xfabd_2fff, red: 0xfb49_34ff, green: 0xb8bb_26ff, blue: 0x83a5_98ff, orange: 0xfe80_19ff }),
    ("gruvbox-light", false, ThemePalette { base: 0xfbf1_c7ff, surface: 0xf2e5_bcff, surface2: 0xebdb_b2ff, surface3: 0xd5c4_a1ff, fg: 0x3c38_36ff, muted: 0x7c6f_64ff, accent: 0x0766_78ff, yellow: 0xb576_14ff, red: 0x9d00_06ff, green: 0x7974_0eff, blue: 0x0766_78ff, orange: 0xaf3a_03ff }),
    ("tokyo-night", true, ThemePalette { base: 0x1a1b_26ff, surface: 0x2023_33ff, surface2: 0x292e_42ff, surface3: 0x3b42_61ff, fg: 0xc0ca_f5ff, muted: 0x8994_b8ff, accent: 0x7aa2_f7ff, yellow: 0xe0af_68ff, red: 0xf776_8eff, green: 0x9ece_6aff, blue: 0x7dcf_ffff, orange: 0xff9e_64ff }),
    ("tokyo-night-storm", true, ThemePalette { base: 0x2428_3bff, surface: 0x292e_42ff, surface2: 0x2f35_49ff, surface3: 0x3b42_61ff, fg: 0xc0ca_f5ff, muted: 0x9aa5_ceff, accent: 0x7aa2_f7ff, yellow: 0xe0af_68ff, red: 0xf776_8eff, green: 0x9ece_6aff, blue: 0x7dcf_ffff, orange: 0xff9e_64ff }),
    ("tokyo-night-day", false, ThemePalette { base: 0xe1e2_e7ff, surface: 0xd5d6_dbff, surface2: 0xc4c8_daff, surface3: 0xb4b5_c9ff, fg: 0x3760_bfff, muted: 0x6172_b0ff, accent: 0x2e7d_e9ff, yellow: 0x8c6c_3eff, red: 0xf52a_65ff, green: 0x5875_39ff, blue: 0x0071_97ff, orange: 0xb15c_00ff }),
    ("solarized-dark", true, ThemePalette { base: 0x002b_36ff, surface: 0x0736_42ff, surface2: 0x1142_4fff, surface3: 0x2150_5dff, fg: 0xeee8_d5ff, muted: 0x93a1_a1ff, accent: 0x268b_d2ff, yellow: 0xb589_00ff, red: 0xdc32_2fff, green: 0x8599_00ff, blue: 0x2aa1_98ff, orange: 0xcb4b_16ff }),
    ("solarized-light", false, ThemePalette { base: 0xfdf6_e3ff, surface: 0xeee8_d5ff, surface2: 0xe4dd_c8ff, surface3: 0xd3cb_b7ff, fg: 0x586e_75ff, muted: 0x7b8a_8bff, accent: 0x268b_d2ff, yellow: 0xb589_00ff, red: 0xdc32_2fff, green: 0x8599_00ff, blue: 0x2aa1_98ff, orange: 0xcb4b_16ff }),
    ("rose-pine", true, ThemePalette { base: 0x1917_24ff, surface: 0x1f1d_2eff, surface2: 0x2623_3aff, surface3: 0x403d_52ff, fg: 0xe0de_f4ff, muted: 0x908c_aaff, accent: 0xc4a7_e7ff, yellow: 0xf6c1_77ff, red: 0xeb6f_92ff, green: 0x9ccf_d8ff, blue: 0x3174_8fff, orange: 0xebbc_baff }),
    ("rose-pine-moon", true, ThemePalette { base: 0x2321_36ff, surface: 0x2a27_3fff, surface2: 0x3935_52ff, surface3: 0x4441_5aff, fg: 0xe0de_f4ff, muted: 0x908c_aaff, accent: 0xc4a7_e7ff, yellow: 0xf6c1_77ff, red: 0xeb6f_92ff, green: 0x9ccf_d8ff, blue: 0x3e8f_b0ff, orange: 0xea9a_97ff }),
    ("rose-pine-dawn", false, ThemePalette { base: 0xfaf4_edff, surface: 0xfffa_f3ff, surface2: 0xf2e9_e1ff, surface3: 0xdfda_d9ff, fg: 0x5752_79ff, muted: 0x7975_93ff, accent: 0x907a_a9ff, yellow: 0xea9d_34ff, red: 0xb463_7aff, green: 0x5694_9fff, blue: 0x2869_83ff, orange: 0xd782_7eff }),
    ("everforest-dark", true, ThemePalette { base: 0x2d35_3bff, surface: 0x343f_44ff, surface2: 0x3d48_4dff, surface3: 0x4752_58ff, fg: 0xd3c6_aaff, muted: 0x9da9_a0ff, accent: 0xa7c0_80ff, yellow: 0xdbbc_7fff, red: 0xe67e_80ff, green: 0xa7c0_80ff, blue: 0x7fbb_b3ff, orange: 0xe698_75ff }),
    ("kanagawa", true, ThemePalette { base: 0x1f1f_28ff, surface: 0x2a2a_37ff, surface2: 0x3636_46ff, surface3: 0x5454_6dff, fg: 0xdcd7_baff, muted: 0xa6a6_9cff, accent: 0x7e9c_d8ff, yellow: 0xe6c3_84ff, red: 0xe468_76ff, green: 0x98bb_6cff, blue: 0x7fb4_caff, orange: 0xffa0_66ff }),
    ("monokai", true, ThemePalette { base: 0x2728_22ff, surface: 0x3132_2cff, surface2: 0x3e3d_32ff, surface3: 0x4948_3eff, fg: 0xf8f8_f2ff, muted: 0xa59f_85ff, accent: 0x66d9_efff, yellow: 0xe6db_74ff, red: 0xf926_72ff, green: 0xa6e2_2eff, blue: 0x66d9_efff, orange: 0xfd97_1fff }),
    ("github-dark", true, ThemePalette { base: 0x0d11_17ff, surface: 0x161b_22ff, surface2: 0x2126_2dff, surface3: 0x3036_3dff, fg: 0xe6ed_f3ff, muted: 0x8b94_9eff, accent: 0x58a6_ffff, yellow: 0xd299_22ff, red: 0xf851_49ff, green: 0x3fb9_50ff, blue: 0x58a6_ffff, orange: 0xdb6d_28ff }),
    ("github-light", false, ThemePalette { base: 0xffff_ffff, surface: 0xf6f8_faff, surface2: 0xeaee_f2ff, surface3: 0xd0d7_deff, fg: 0x1f23_28ff, muted: 0x656d_76ff, accent: 0x0969_daff, yellow: 0x9a67_00ff, red: 0xcf22_2eff, green: 0x1a7f_37ff, blue: 0x0969_daff, orange: 0xbc4c_00ff }),
    ("ayu-dark", true, ThemePalette { base: 0x0b0e_14ff, surface: 0x1115_1cff, surface2: 0x1a1f_29ff, surface3: 0x2d36_40ff, fg: 0xbfbd_b6ff, muted: 0x8a91_99ff, accent: 0xe6b4_50ff, yellow: 0xe6b4_50ff, red: 0xf071_78ff, green: 0xaad9_4cff, blue: 0x59c2_ffff, orange: 0xff8f_40ff }),
    ("riptide", true, ThemePalette { base: 0x1c1d_24ff, surface: 0x2426_30ff, surface2: 0x2e31_3eff, surface3: 0x3a3e_4eff, fg: 0xe6e9_f0ff, muted: 0x969d_adff, accent: 0x6c9e_f8ff, yellow: 0xe5c0_7bff, red: 0xe06c_75ff, green: 0x98c3_79ff, blue: 0x61af_efff, orange: 0xd19a_66ff }),
    ("riptide-light", false, ThemePalette { base: 0xf5f5_f7ff, surface: 0xffff_ffff, surface2: 0xe8ea_efff, surface3: 0xd8dc_e4ff, fg: 0x2022_2aff, muted: 0x646a_78ff, accent: 0x2b6c_d6ff, yellow: 0xa674_10ff, red: 0xc23a_3aff, green: 0x2e7d_4bff, blue: 0x2268_b0ff, orange: 0xb85a_1cff }),
];

/// Older names of built-in themes.
const ALIASES: &[(&str, &str)] = &[
    ("catppuccin", "catppuccin-mocha"),
    ("gruvbox", "gruvbox-dark"),
    ("solarized", "solarized-dark"),
];

/// Names of all built-in themes plus the dynamic `"auto"` theme selector.
pub const BUILTIN_THEME_NAMES: &[&str] = &[
    "fret",
    "fret-light",
    "one-dark",
    "one-light",
    "nord",
    "dracula",
    "catppuccin-latte",
    "catppuccin-frappe",
    "catppuccin-macchiato",
    "catppuccin-mocha",
    "gruvbox-dark",
    "gruvbox-light",
    "tokyo-night",
    "tokyo-night-storm",
    "tokyo-night-day",
    "solarized-dark",
    "solarized-light",
    "rose-pine",
    "rose-pine-moon",
    "rose-pine-dawn",
    "everforest-dark",
    "kanagawa",
    "monokai",
    "github-dark",
    "github-light",
    "ayu-dark",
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

pub(crate) fn from_palette(name: &str, is_dark: bool, palette: ThemePalette) -> ResolvedTheme {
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
        frame_border: palette.surface2,
        split_divider: palette.surface2,
        split_active_border: rgba_with_alpha(palette.accent, 0xaa),
        scrim: if is_dark { 0x0000_0055 } else { 0x0000_0030 },

        tab_bar_bg: palette.surface,
        tab_bg: 0x0000_0000,
        tab_even_bg: 0x0000_0000,
        tab_fg: palette.muted,
        tab_hover_bg: palette.surface2,
        tab_selected_bg: palette.surface3,
        tab_selected_fg: palette.fg,
        tab_selected_accent: palette.accent,
        tab_pinned_bg: palette.surface2,
        tab_pinned_fg: palette.fg,
        tab_indicator_start: palette.accent,
        tab_indicator_error: palette.red,

        toolbar_bg: palette.surface,
        field_bg: palette.base,
        field_border: palette.surface2,
        field_focus_border: palette.accent,
        text: palette.fg,
        muted: palette.muted,
        icon: mix_rgb(palette.muted, palette.fg, 3, 5),
        disabled: mix_rgb(palette.surface3, palette.muted, 2, 5),
        hover: palette.surface2,
        accent: palette.accent,
        accent_soft: rgba_with_alpha(palette.accent, 0x29),

        status_normal_bg: palette.surface2,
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

        overlay_bg: palette.surface,
        overlay_border: palette.surface3,
        completion_bg: palette.surface,
        completion_odd_bg: palette.surface,
        completion_fg: palette.fg,
        completion_desc_fg: palette.muted,
        completion_match_fg: palette.accent,
        completion_category_bg: palette.surface,
        completion_category_fg: palette.muted,
        completion_selected_bg: palette.surface3,
        completion_selected_fg: palette.fg,

        hint_bg: rgba_with_alpha(palette.yellow, 0xf2),
        hint_fg: text_on_hint,
        hint_border: rgba_with_alpha(palette.base, 0xaa),
        hint_match_fg: palette.red,

        prompt_bg: palette.surface2,
        prompt_fg: palette.fg,
        prompt_border: palette.surface3,
        prompt_key_bg: palette.surface2,
        keyhint_suffix_fg: palette.accent,

        caret_cursor: palette.accent,
        caret_selection: rgba_with_alpha(palette.accent, 0x48),

        font_family: "sans-serif".to_owned(),
        font_size: 13.0,
        fonts: BTreeMap::new(),
        tab_radius: 4.0,
        overlay_radius: 6.0,
        hint_radius: 4.0,
        page_inset: 0.0,
    }
}

impl crate::contract::ResolvedTheme {
    /// Returns this theme with a purplish tint on chrome surfaces for private windows.
    ///
    /// Dark themes get a dark plum/violet shift; light themes get a soft lavender shift.
    pub fn with_private_tint(&self) -> Self {
        let mut tinted = self.clone();
        let purple = if self.is_dark { 0x7b4f_b5ff } else { 0x8b5c_f6ff };
        let (base_w, surface_w, elev_w, border_w) = if self.is_dark {
            (16, 18, 22, 24)
        } else {
            (8, 10, 13, 16)
        };
        let tint = |c: u32, w: u32| mix_rgb(c, purple, w, 100);
        tinted.window_bg = tint(self.window_bg, base_w);
        tinted.page_bg = tint(self.page_bg, base_w);
        tinted.tab_bar_bg = tint(self.tab_bar_bg, surface_w);
        tinted.toolbar_bg = tint(self.toolbar_bg, surface_w);
        tinted.field_bg = tint(self.field_bg, base_w);
        tinted.tab_hover_bg = tint(self.tab_hover_bg, elev_w);
        tinted.tab_selected_bg = tint(self.tab_selected_bg, elev_w + 2);
        tinted.tab_pinned_bg = tint(self.tab_pinned_bg, elev_w);
        tinted.hover = tint(self.hover, elev_w);
        tinted.frame_border = tint(self.frame_border, border_w);
        tinted.split_divider = tint(self.split_divider, elev_w);
        tinted.field_border = tint(self.field_border, border_w);
        tinted.status_normal_bg = tint(self.status_normal_bg, elev_w);
        tinted.overlay_bg = tint(self.overlay_bg, surface_w);
        tinted.overlay_border = tint(self.overlay_border, border_w);
        tinted.completion_bg = tint(self.completion_bg, surface_w);
        tinted.completion_odd_bg = tint(self.completion_odd_bg, surface_w);
        tinted.completion_category_bg = tint(self.completion_category_bg, surface_w);
        tinted.completion_selected_bg = tint(self.completion_selected_bg, elev_w + 2);
        tinted.prompt_bg = tint(self.prompt_bg, elev_w);
        tinted.prompt_border = tint(self.prompt_border, border_w);
        tinted.prompt_key_bg = tint(self.prompt_key_bg, elev_w);
        tinted.msg_info_bg = tint(self.msg_info_bg, elev_w);
        tinted
    }
}

/// Returns a built-in theme by name (excluding `"auto"`).
pub fn builtin_theme(name: &str) -> Option<ResolvedTheme> {
    let normalized = name.trim().to_ascii_lowercase();
    let name = ALIASES
        .iter()
        .find(|(alias, _)| *alias == normalized)
        .map_or(normalized.as_str(), |(_, name)| name);
    PRESETS
        .iter()
        .find(|(preset, ..)| *preset == name)
        .map(|(name, is_dark, palette)| from_palette(name, *is_dark, *palette))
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

/// Formats an `0xRRGGBBAA` color as `#rrggbb` when opaque or `#rrggbbaa` when translucent.
pub fn format_hex_color(color: u32) -> String {
    let alpha = color & 0xff;
    if alpha == 0xff {
        format!("#{:06x}", color >> 8)
    } else {
        format!("#{:08x}", color)
    }
}

macro_rules! color_slot {
    ($theme:expr, $key:expr) => {{
        let normalized = $key.strip_prefix("colors.").unwrap_or($key);
        match normalized {
            "window_bg" => Some(&$theme.window_bg),
            "page_bg" | "webpage.bg" => Some(&$theme.page_bg),
            "frame_border" => Some(&$theme.frame_border),
            "split_divider" => Some(&$theme.split_divider),
            "split_active_border" => Some(&$theme.split_active_border),
            "scrim" => Some(&$theme.scrim),

            "tab_bar_bg" | "tabs.bar.bg" => Some(&$theme.tab_bar_bg),
            "tab_bg" | "tabs.odd.bg" => Some(&$theme.tab_bg),
            "tab_even_bg" | "tabs.even.bg" => Some(&$theme.tab_even_bg),
            "tab_fg" | "tabs.even.fg" | "tabs.odd.fg" => Some(&$theme.tab_fg),
            "tab_hover_bg" => Some(&$theme.tab_hover_bg),
            "tab_selected_bg" | "tabs.selected.even.bg" | "tabs.selected.odd.bg" => Some(&$theme.tab_selected_bg),
            "tab_selected_fg" | "tabs.selected.even.fg" | "tabs.selected.odd.fg" => Some(&$theme.tab_selected_fg),
            "tab_selected_accent" | "tabs.selected.accent" => Some(&$theme.tab_selected_accent),
            "tab_pinned_bg" | "tabs.pinned.even.bg" | "tabs.pinned.odd.bg" => Some(&$theme.tab_pinned_bg),
            "tab_pinned_fg" | "tabs.pinned.even.fg" | "tabs.pinned.odd.fg" => Some(&$theme.tab_pinned_fg),
            "tab_indicator_start" | "tabs.indicator.start" => Some(&$theme.tab_indicator_start),
            "tab_indicator_error" | "tabs.indicator.error" => Some(&$theme.tab_indicator_error),

            "toolbar_bg" => Some(&$theme.toolbar_bg),
            "field_bg" => Some(&$theme.field_bg),
            "field_border" => Some(&$theme.field_border),
            "field_focus_border" => Some(&$theme.field_focus_border),
            "text" => Some(&$theme.text),
            "muted" => Some(&$theme.muted),
            "icon" => Some(&$theme.icon),
            "disabled" => Some(&$theme.disabled),
            "hover" => Some(&$theme.hover),
            "accent" => Some(&$theme.accent),
            "accent_soft" => Some(&$theme.accent_soft),

            "status_normal_bg" | "statusbar.normal.bg" => Some(&$theme.status_normal_bg),
            "status_normal_fg" | "statusbar.normal.fg" => Some(&$theme.status_normal_fg),
            "status_insert_bg" | "statusbar.insert.bg" => Some(&$theme.status_insert_bg),
            "status_insert_fg" | "statusbar.insert.fg" => Some(&$theme.status_insert_fg),
            "status_passthrough_bg" | "statusbar.passthrough.bg" => Some(&$theme.status_passthrough_bg),
            "status_passthrough_fg" | "statusbar.passthrough.fg" => Some(&$theme.status_passthrough_fg),
            "status_caret_bg" | "statusbar.caret.bg" => Some(&$theme.status_caret_bg),
            "status_caret_fg" | "statusbar.caret.fg" => Some(&$theme.status_caret_fg),
            "status_command_bg" | "statusbar.command.bg" => Some(&$theme.status_command_bg),
            "status_command_fg" | "statusbar.command.fg" => Some(&$theme.status_command_fg),
            "status_hint_bg" | "statusbar.hint.bg" => Some(&$theme.status_hint_bg),
            "status_hint_fg" | "statusbar.hint.fg" => Some(&$theme.status_hint_fg),
            "status_private_bg" | "statusbar.private.bg" => Some(&$theme.status_private_bg),
            "status_private_fg" | "statusbar.private.fg" => Some(&$theme.status_private_fg),
            "status_url_http" | "statusbar.url.success.http.fg" => Some(&$theme.status_url_http),
            "status_url_https" | "statusbar.url.success.https.fg" => Some(&$theme.status_url_https),
            "status_url_hover" | "statusbar.url.hover.fg" => Some(&$theme.status_url_hover),
            "status_url_error" | "statusbar.url.error.fg" => Some(&$theme.status_url_error),

            "msg_info_bg" | "messages.info.bg" => Some(&$theme.msg_info_bg),
            "msg_info_fg" | "messages.info.fg" => Some(&$theme.msg_info_fg),
            "msg_warning_bg" | "messages.warning.bg" => Some(&$theme.msg_warning_bg),
            "msg_warning_fg" | "messages.warning.fg" => Some(&$theme.msg_warning_fg),
            "msg_error_bg" | "messages.error.bg" => Some(&$theme.msg_error_bg),
            "msg_error_fg" | "messages.error.fg" => Some(&$theme.msg_error_fg),

            "overlay_bg" => Some(&$theme.overlay_bg),
            "overlay_border" => Some(&$theme.overlay_border),
            "completion_bg" | "completion.even.bg" => Some(&$theme.completion_bg),
            "completion_odd_bg" | "completion.odd.bg" => Some(&$theme.completion_odd_bg),
            "completion_fg" | "completion.fg" => Some(&$theme.completion_fg),
            "completion_desc_fg" | "completion.description.fg" => Some(&$theme.completion_desc_fg),
            "completion_match_fg" | "completion.match.fg" => Some(&$theme.completion_match_fg),
            "completion_category_bg" | "completion.category.bg" => Some(&$theme.completion_category_bg),
            "completion_category_fg" | "completion.category.fg" => Some(&$theme.completion_category_fg),
            "completion_selected_bg" | "completion.item.selected.bg" => Some(&$theme.completion_selected_bg),
            "completion_selected_fg" | "completion.item.selected.fg" => Some(&$theme.completion_selected_fg),

            "hint_bg" | "hints.bg" => Some(&$theme.hint_bg),
            "hint_fg" | "hints.fg" => Some(&$theme.hint_fg),
            "hint_border" | "hints.border" => Some(&$theme.hint_border),
            "hint_match_fg" | "hints.match.fg" => Some(&$theme.hint_match_fg),

            "prompt_bg" | "prompts.bg" => Some(&$theme.prompt_bg),
            "prompt_fg" | "prompts.fg" => Some(&$theme.prompt_fg),
            "prompt_border" | "prompts.border" => Some(&$theme.prompt_border),
            "prompt_key_bg" | "prompts.key.bg" => Some(&$theme.prompt_key_bg),
            "keyhint_suffix_fg" | "keyhint.suffix.fg" => Some(&$theme.keyhint_suffix_fg),

            "caret_cursor" => Some(&$theme.caret_cursor),
            "caret_selection" => Some(&$theme.caret_selection),
            _ => None,
        }
    }};
}

/// Returns the resolved `0xRRGGBBAA` color in `theme` corresponding to a `colors.*` setting key.
pub fn color_for_key(theme: &ResolvedTheme, key: &str) -> Option<u32> {
    color_slot!(theme, key).copied()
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

/// Parses a font as qutebrowser writes it: optional styles and weights, a size, then the family, as in
/// "bold 12px monospace". "default_size" and "default_family" stand for those of `fonts.default_*`.
pub fn parse_font_spec(text: &str, default_family: &str, default_size: f32) -> Option<FontSpec> {
    let mut spec = FontSpec {
        family: default_family.to_owned(),
        size: default_size,
        is_bold: false,
        is_italic: false,
    };
    let mut rest = text.trim();
    if rest.is_empty() {
        return None;
    }
    while let Some((word, after)) = rest.split_once(char::is_whitespace).or(Some((rest, ""))) {
        match word.to_ascii_lowercase().as_str() {
            "bold" | "600" | "700" | "800" | "900" => spec.is_bold = true,
            "italic" | "oblique" => spec.is_italic = true,
            "normal" | "400" => {}
            "default_size" => spec.size = default_size,
            word => match parse_font_size(word) {
                Some(size) => spec.size = size,
                None => break,
            },
        }
        rest = after.trim_start();
        if rest.is_empty() {
            break;
        }
    }
    let family = rest.trim().trim_matches(['"', '\'']);
    if !family.is_empty() && family != "default_family" {
        spec.family = family.to_owned();
    }
    Some(spec)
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

    // After the default font, which the others may name as default_family and default_size.
    for (key, value) in values {
        let Some(name) = key.strip_prefix("fonts.") else {
            continue;
        };
        if name.starts_with("default_") || name.starts_with("web.") {
            continue;
        }
        if let Some(spec) = value
            .as_str()
            .and_then(|text| parse_font_spec(text, &theme.font_family, theme.font_size))
        {
            theme.fonts.insert(name.to_owned(), spec);
        }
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
            if prefers_dark { "fret" } else { "fret-light" }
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
