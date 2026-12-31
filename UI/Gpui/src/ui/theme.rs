/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Default dark palette tokens matching the `fret` theme, and the metrics of the chrome.

pub const STRIP: u32 = 0x28201b;
pub const TOOLBAR: u32 = 0x28201b;
pub const FIELD: u32 = 0x1e1815ff;
pub const TEXT: u32 = 0xf5eee2;
pub const MUTED: u32 = 0xb8b0a4;
pub const ICON: u32 = 0xdcd5c9;
pub const DISABLED: u32 = 0x716459;
pub const HOVER: u32 = 0x332720ff;
pub const PAGE: u32 = 0x1e1815;
pub const EDGE: u32 = 0x433227ff;
pub const SELECTED_ROW: u32 = 0x433227;
pub const ACCENT: u32 = 0xd96b38;
/// The `pop` token, of menus and popovers.
pub const POP: u32 = 0x28201b;
/// The text of the find bar when nothing matches.
pub const NO_MATCHES: u32 = 0xd97166;
/// The `pop` token, opaque so that text over a page stays readable.
pub const PALETTE: u32 = 0x28201bff;

pub const TOOLBAR_HEIGHT: f32 = 40.0;
pub const PANE_GAP: f32 = 6.0;

/// Over a page while a dialog of its own is open.
pub const SCRIM: u32 = 0x00000038;

#[allow(dead_code)]
pub fn color(rgba_hex: u32) -> gpui::Rgba {
    gpui::rgba(rgba_hex)
}

#[allow(dead_code)]
pub fn color_with_alpha(rgba_hex: u32, alpha: f32) -> gpui::Rgba {
    gpui::rgba(rgba_hex).alpha(alpha.clamp(0.0, 1.0))
}

#[allow(dead_code)]
pub fn with_alpha_u32(rgba_hex: u32, alpha: u8) -> u32 {
    (rgba_hex & 0xffff_ff00) | u32::from(alpha)
}

#[allow(dead_code)]
pub fn blend_colors(base: u32, overlay: u32, factor: f32) -> gpui::Rgba {
    gpui::rgba(base).blend(gpui::rgba(overlay).alpha(factor.clamp(0.0, 1.0)))
}

#[allow(dead_code)]
pub fn mode_colors(
    theme: &crate::contract::ResolvedTheme,
    mode: crate::contract::Mode,
    is_private: bool,
) -> (gpui::Rgba, gpui::Rgba) {
    use crate::contract::Mode;
    let (bg, fg) = match mode {
        Mode::Normal if is_private => (theme.status_private_bg, theme.status_private_fg),
        Mode::Normal => (theme.status_normal_bg, theme.status_normal_fg),
        Mode::Insert => (theme.status_insert_bg, theme.status_insert_fg),
        Mode::Passthrough => (theme.status_passthrough_bg, theme.status_passthrough_fg),
        Mode::Caret => (theme.status_caret_bg, theme.status_caret_fg),
        Mode::Command | Mode::Prompt | Mode::YesNo => (theme.status_command_bg, theme.status_command_fg),
        Mode::Hint => (theme.status_hint_bg, theme.status_hint_fg),
        Mode::SetMark | Mode::JumpMark => (theme.palette.blue, theme.palette.base),
        Mode::RecordMacro | Mode::RunMacro => (theme.palette.red, theme.palette.base),
    };
    (color(bg), color(fg))
}

#[allow(dead_code)]
pub fn message_colors(
    theme: &crate::contract::ResolvedTheme,
    level: crate::contract::MessageLevel,
) -> (gpui::Rgba, gpui::Rgba) {
    use crate::contract::MessageLevel;
    let (bg, fg) = match level {
        MessageLevel::Info => (theme.msg_info_bg, theme.msg_info_fg),
        MessageLevel::Warning => (theme.msg_warning_bg, theme.msg_warning_fg),
        MessageLevel::Error => (theme.msg_error_bg, theme.msg_error_fg),
    };
    (color(bg), color(fg))
}

#[allow(dead_code)]
pub fn highlight_color(theme: &crate::contract::ResolvedTheme, kind: crate::contract::HighlightKind) -> gpui::Rgba {
    use crate::contract::HighlightKind;
    let hex = match kind {
        HighlightKind::Normal => theme.text,
        HighlightKind::Title => theme.tab_selected_fg,
        HighlightKind::Muted => theme.muted,
        HighlightKind::Accent => theme.accent,
        HighlightKind::Match => theme.completion_match_fg,
        HighlightKind::Url => theme.status_url_https,
        HighlightKind::Key => theme.keyhint_suffix_fg,
        HighlightKind::Info => theme.msg_info_fg,
        HighlightKind::Warning => theme.msg_warning_fg,
        HighlightKind::Error => theme.msg_error_fg,
    };
    color(hex)
}

#[allow(dead_code)]
pub fn url_color(theme: &crate::contract::ResolvedTheme, url: &str, has_error: bool) -> gpui::Rgba {
    if has_error {
        return color(theme.status_url_error);
    }
    let lowered = url.trim().to_ascii_lowercase();
    if lowered.starts_with("https://") {
        color(theme.status_url_https)
    } else if lowered.starts_with("http://") {
        color(theme.status_url_http)
    } else {
        color(theme.muted)
    }
}

#[allow(dead_code)]
pub fn effective_accent(
    theme: &crate::contract::ResolvedTheme,
    workspace_accent: Option<u32>,
    is_private: bool,
) -> u32 {
    if is_private {
        theme.status_private_bg
    } else if let Some(ws) = workspace_accent.filter(|&c| c != 0) {
        ws
    } else {
        theme.accent
    }
}

#[allow(dead_code)]
pub fn ui_font_size(theme: &crate::contract::ResolvedTheme) -> f32 {
    theme.font_size.clamp(10.0, 24.0)
}

#[allow(dead_code)]
pub fn meta_font_size(theme: &crate::contract::ResolvedTheme) -> f32 {
    (ui_font_size(theme) - 2.0).max(9.0)
}

#[allow(dead_code)]
pub fn title_font_size(theme: &crate::contract::ResolvedTheme) -> f32 {
    ui_font_size(theme) + 2.0
}

#[allow(dead_code)]
pub fn effective_page_inset(theme: &crate::contract::ResolvedTheme, compact: bool, fullscreen: bool) -> f32 {
    if compact || fullscreen {
        0.0
    } else {
        theme.page_inset.max(0.0)
    }
}

/// Resolves CSS generic font family names (for example `"sans-serif"`) to a concrete installed
/// family name on Linux so GPUI's `fontdb` lookup matches all weights and italic faces instead of
/// dropping `font_style`/`font_weight` onto the default fallback stack.
pub fn resolve_font_family(family: &str) -> String {
    use std::sync::OnceLock;

    let trimmed = family.trim();
    match trimmed {
        "sans-serif" | "ui-sans-serif" | "system-ui" => {
            static CACHE: OnceLock<String> = OnceLock::new();
            CACHE.get_or_init(|| match_generic_font("sans-serif")).clone()
        }
        "serif" | "ui-serif" => {
            static CACHE: OnceLock<String> = OnceLock::new();
            CACHE.get_or_init(|| match_generic_font("serif")).clone()
        }
        "monospace" | "ui-monospace" => {
            static CACHE: OnceLock<String> = OnceLock::new();
            CACHE.get_or_init(|| match_generic_font("monospace")).clone()
        }
        _ => trimmed.to_owned(),
    }
}

fn match_generic_font(generic: &str) -> String {
    #[cfg(target_os = "linux")]
    if let Ok(output) = std::process::Command::new("fc-match")
        .args([generic, "--format=%{family}"])
        .output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(first) = text.split(',').next().map(str::trim).filter(|s| !s.is_empty()) {
            return first.to_owned();
        }
    }
    generic.to_owned()
}

/// Gives an element the family, size and style of a font of `fonts.*`.
pub fn with_font<E: gpui::Styled>(element: E, font: &crate::contract::FontSpec) -> E {
    let element = element
        .font_family(resolve_font_family(&font.family))
        .text_size(gpui::px(font.size));
    let element = if font.is_bold {
        element.font_weight(gpui::FontWeight::BOLD)
    } else {
        element
    };
    if font.is_italic { element.italic() } else { element }
}

/// The font of a tab's title, by whether the tab is the current one.
pub fn tab_font<E: gpui::Styled>(element: E, theme: &crate::contract::ResolvedTheme, is_selected: bool) -> E {
    with_font(
        element,
        &theme.font(if is_selected {
            "tabs.selected"
        } else {
            "tabs.unselected"
        }),
    )
}

#[cfg(test)]
mod theme_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{HighlightKind, MessageLevel, Mode, ResolvedTheme};

    #[test]
    fn rgba_and_alpha_helpers() {
        assert_eq!(color(0x7aa2_f7ff), gpui::rgba(0x7aa2_f7ff));
        let faded = color_with_alpha(0x7aa2_f7ff, 0.5);
        assert!((faded.a - 0.5).abs() < 1e-6);
        assert_eq!(color_with_alpha(0x7aa2_f7ff, 2.0).a, 1.0);
        assert_eq!(color_with_alpha(0x7aa2_f7ff, -1.0).a, 0.0);
        assert_eq!(with_alpha_u32(0x7aa2_f7ff, 0x20), 0x7aa2_f720);

        let blended = blend_colors(0x0000_00ff, 0xffff_ffff, 0.5);
        assert!((blended.r - 0.5).abs() < 0.01);
        assert!((blended.g - 0.5).abs() < 0.01);
        assert!((blended.b - 0.5).abs() < 0.01);
    }

    #[test]
    fn mode_and_message_colors_follow_theme() {
        let theme = ResolvedTheme::default();
        assert_eq!(
            mode_colors(&theme, Mode::Normal, false),
            (color(theme.status_normal_bg), color(theme.status_normal_fg))
        );
        assert_eq!(
            mode_colors(&theme, Mode::Normal, true),
            (color(theme.status_private_bg), color(theme.status_private_fg))
        );
        assert_eq!(
            mode_colors(&theme, Mode::Insert, false),
            (color(theme.status_insert_bg), color(theme.status_insert_fg))
        );
        assert_eq!(
            mode_colors(&theme, Mode::Command, false),
            (color(theme.status_command_bg), color(theme.status_command_fg))
        );
        assert_eq!(
            mode_colors(&theme, Mode::Hint, false),
            (color(theme.status_hint_bg), color(theme.status_hint_fg))
        );
        assert_eq!(
            mode_colors(&theme, Mode::Caret, false),
            (color(theme.status_caret_bg), color(theme.status_caret_fg))
        );
        assert_eq!(
            mode_colors(&theme, Mode::Passthrough, false),
            (color(theme.status_passthrough_bg), color(theme.status_passthrough_fg))
        );
        assert_eq!(
            mode_colors(&theme, Mode::SetMark, false),
            (color(theme.palette.blue), color(theme.palette.base))
        );
        assert_eq!(
            mode_colors(&theme, Mode::RecordMacro, false),
            (color(theme.palette.red), color(theme.palette.base))
        );
        assert_eq!(
            message_colors(&theme, MessageLevel::Error),
            (color(theme.msg_error_bg), color(theme.msg_error_fg))
        );
        assert_eq!(
            message_colors(&theme, MessageLevel::Warning),
            (color(theme.msg_warning_bg), color(theme.msg_warning_fg))
        );
        assert_eq!(
            message_colors(&theme, MessageLevel::Info),
            (color(theme.msg_info_bg), color(theme.msg_info_fg))
        );
    }

    #[test]
    fn highlight_url_accent_and_metrics_helpers() {
        let theme = ResolvedTheme::default();
        assert_eq!(highlight_color(&theme, HighlightKind::Accent), color(theme.accent));
        assert_eq!(highlight_color(&theme, HighlightKind::Error), color(theme.msg_error_fg));
        assert_eq!(
            highlight_color(&theme, HighlightKind::Key),
            color(theme.keyhint_suffix_fg)
        );
        assert_eq!(
            url_color(&theme, "https://example.com", false),
            color(theme.status_url_https)
        );
        assert_eq!(
            url_color(&theme, "http://example.com", false),
            color(theme.status_url_http)
        );
        assert_eq!(
            url_color(&theme, "https://example.com", true),
            color(theme.status_url_error)
        );
        assert_eq!(url_color(&theme, "about:blank", false), color(theme.muted));

        assert_eq!(
            effective_accent(&theme, Some(0x1122_33ff), true),
            theme.status_private_bg
        );
        assert_eq!(effective_accent(&theme, Some(0x1122_33ff), false), 0x1122_33ff);
        assert_eq!(effective_accent(&theme, Some(0), false), theme.accent);
        assert_eq!(effective_accent(&theme, None, false), theme.accent);

        assert_eq!(ui_font_size(&theme), 13.0);
        assert_eq!(meta_font_size(&theme), 11.0);
        assert_eq!(title_font_size(&theme), 15.0);
        assert_eq!(effective_page_inset(&theme, false, false), theme.page_inset);
        assert_eq!(effective_page_inset(&theme, true, false), 0.0);
        assert_eq!(effective_page_inset(&theme, false, true), 0.0);
    }

    #[test]
    fn resolve_font_family_preserves_concrete_names_and_resolves_generics() {
        assert_eq!(resolve_font_family("Inter"), "Inter");
        assert_eq!(resolve_font_family("  JetBrainsMono Nerd Font  "), "JetBrainsMono Nerd Font");
        let resolved = resolve_font_family("sans-serif");
        assert!(!resolved.is_empty());
        assert!(!resolved.contains(','));
    }
}
