/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Caret browsing cursor bar and translucent selection rectangle overlay.

use gpui::prelude::*;
use gpui::{AnyElement, FontWeight, div, px};

use crate::contract::{CaretOverlay, ResolvedTheme};
use crate::ui::theme::{color, meta_font_size};

/// Renders the caret cursor bar and selection highlight rects over the active pane.
pub fn render_caret_overlay(caret: &CaretOverlay, theme: &ResolvedTheme) -> AnyElement {
    let selection_quads = caret
        .selection_rects
        .iter()
        .enumerate()
        .filter(|(_, rect)| rect.width > 0.0 && rect.height > 0.0)
        .map(|(index, rect)| {
            div()
                .id(("caret-sel", index))
                .absolute()
                .left(px(rect.x.max(0.0)))
                .top(px(rect.y.max(0.0)))
                .w(px(rect.width))
                .h(px(rect.height))
                .rounded(px(2.0))
                .bg(color(theme.caret_selection))
        });

    let caret_h = caret.caret_rect.height.max(14.0);
    let caret_bar = div()
        .id("caret-cursor")
        .absolute()
        .left(px(caret.caret_rect.x.max(0.0)))
        .top(px(caret.caret_rect.y.max(0.0)))
        .w(px(2.0))
        .h(px(caret_h))
        .rounded_full()
        .bg(color(theme.caret_cursor));

    let badge_text = if caret.is_selecting {
        if caret.is_line_mode {
            Some("VISUAL LINE")
        } else {
            Some("VISUAL")
        }
    } else {
        None
    };

    div()
        .id("caret-overlay")
        .absolute()
        .inset_0()
        .overflow_hidden()
        .children(selection_quads)
        .child(caret_bar)
        .children(badge_text.map(|label| {
            div()
                .absolute()
                .right(px(12.0))
                .top(px(12.0))
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(color(theme.status_caret_bg))
                .text_size(px(meta_font_size(theme) - 0.5))
                .font_weight(FontWeight::BOLD)
                .text_color(color(theme.status_caret_fg))
                .child(label)
        }))
        .into_any_element()
}
