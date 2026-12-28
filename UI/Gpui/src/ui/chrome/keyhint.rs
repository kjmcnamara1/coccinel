/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Floating bottom-right which-key popup showing pending key suffix continuations.

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, MouseButton, div, px};

use super::{ActionHandler, ChromeAction};
use crate::contract::{KeyhintEntry, ResolvedTheme};
use crate::ui::theme::{color, color_with_alpha, meta_font_size, ui_font_size};

/// Renders the floating keyhint card when pending key continuations exist.
pub fn render_keyhint_popup<S: 'static>(
    prefix: &str,
    entries: &[KeyhintEntry],
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> Option<AnyElement> {
    if entries.is_empty() {
        return None;
    }

    let font_meta = meta_font_size(theme);
    let font_ui = ui_font_size(theme);
    let radius = (theme.overlay_radius - 2.0).max(8.0);

    let rows = entries.iter().enumerate().map(|(index, entry)| {
        let handler = on_action.clone();
        let suffix = entry.suffix.clone();
        div()
            .id(("keyhint-entry", index))
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(24.0))
            .px(px(6.0))
            .rounded(px(5.0))
            .hover(|style| style.bg(color(theme.hover)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |state, _, window, cx| {
                handler(state, ChromeAction::TriggerKeyhint(suffix.clone()), window, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .min_w(px(28.0))
                    .h(px(18.0))
                    .px(px(5.0))
                    .rounded(px(4.0))
                    .bg(color(theme.prompt_key_bg))
                    .border_1()
                    .border_color(color_with_alpha(theme.keyhint_suffix_fg, 0.35))
                    .font_family("monospace")
                    .text_size(px(font_meta))
                    .font_weight(FontWeight::SEMIBOLD)
                    .map(|el| crate::ui::theme::with_font(el, &theme.font("keyhint")))
                    .text_color(color(theme.keyhint_suffix_fg))
                    .child(entry.suffix.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(font_ui - 1.0))
                    .text_color(color(theme.prompt_fg))
                    .child(entry.desc.clone()),
            )
    });

    Some(
        div()
            .id("keyhint-popup")
            .absolute()
            .right(px(14.0))
            .bottom(px(38.0))
            .w(px(280.0))
            .max_h(px(360.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(8.0))
            .rounded(px(radius))
            .bg(color(theme.prompt_bg))
            .border_1()
            .border_color(color(theme.prompt_border))
            .shadow_lg()
            .occlude()
            .when(!prefix.is_empty(), |card| {
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(6.0))
                        .pb(px(4.0))
                        .border_b_1()
                        .border_color(color_with_alpha(theme.frame_border, 0.7))
                        .child(
                            div()
                                .text_size(px(font_meta))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(theme.muted))
                                .child("Keys"),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(color_with_alpha(theme.accent, 0.18))
                                .font_family("monospace")
                                .text_size(px(font_meta))
                                .text_color(color(theme.accent))
                                .child(prefix.to_owned()),
                        ),
                )
            })
            .child(div().flex().flex_col().gap(px(2.0)).overflow_hidden().children(rows))
            .into_any_element(),
    )
}
