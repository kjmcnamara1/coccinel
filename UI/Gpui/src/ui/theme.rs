/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The dark tokens of Documentation/UI/QuietDesign.md, and the metrics of the chrome.

pub const STRIP: u32 = 0x141416;
pub const TOOLBAR: u32 = 0x2e2e31;
pub const FIELD: u32 = 0xffffff14;
pub const TEXT: u32 = 0xf2f2f5;
pub const MUTED: u32 = 0xacacb4;
pub const ICON: u32 = 0xdcdce1;
pub const DISABLED: u32 = 0x5b5b61;
pub const HOVER: u32 = 0xffffff0f;
pub const PAGE: u32 = 0x1c1c1e;
pub const EDGE: u32 = 0xffffff1f;
pub const SELECTED_ROW: u32 = 0x2463b8;
pub const ACCENT: u32 = 0x3d8bff;
/// The `pop` token, of menus and popovers.
pub const POP: u32 = 0x333336;
/// The text of the find bar when nothing matches.
pub const NO_MATCHES: u32 = 0xff9a8f;
/// The `pop` token at 80% opacity.
pub const PALETTE: u32 = 0x333336cc;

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

#[cfg(test)]
mod theme_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{HighlightKind, MessageLevel, Mode, ResolvedTheme};

    #[test]
    fn legacy_constants_remain_intact() {
        assert_eq!(STRIP, 0x141416);
        assert_eq!(TOOLBAR, 0x2e2e31);
        assert_eq!(FIELD, 0xffffff14);
        assert_eq!(TEXT, 0xf2f2f5);
        assert_eq!(MUTED, 0xacacb4);
        assert_eq!(ICON, 0xdcdce1);
        assert_eq!(DISABLED, 0x5b5b61);
        assert_eq!(HOVER, 0xffffff0f);
        assert_eq!(PAGE, 0x1c1c1e);
        assert_eq!(EDGE, 0xffffff1f);
        assert_eq!(SELECTED_ROW, 0x2463b8);
        assert_eq!(ACCENT, 0x3d8bff);
        assert_eq!(POP, 0x333336);
        assert_eq!(NO_MATCHES, 0xff9a8f);
        assert_eq!(PALETTE, 0x333336cc);
        assert_eq!(TOOLBAR_HEIGHT, 40.0);
        assert_eq!(PANE_GAP, 6.0);
        assert_eq!(SCRIM, 0x00000038);
    }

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
}
