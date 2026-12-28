/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Link hint badge overlay positioned absolutely over the active pane.

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, MouseButton, div, px};

use super::{ActionHandler, ChromeAction};
use crate::contract::{HintBadge, ResolvedTheme};
use crate::ui::theme::{color, meta_font_size};

/// Splits a hint badge label into `(matched_prefix, remainder)` safely on a UTF-8 char boundary.
pub fn split_hint_label(label: &str, matched_len: usize) -> (&str, &str) {
    let clamped = matched_len.min(label.len());
    let mut boundary = clamped;
    while boundary > 0 && !label.is_char_boundary(boundary) {
        boundary -= 1;
    }
    (&label[..boundary], &label[boundary..])
}

/// Renders all active hint badges positioned at their viewport-relative `(x, y)` coordinates.
pub fn render_hints_overlay<S: 'static>(
    badges: &[HintBadge],
    padding: (f32, f32, f32, f32),
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> Option<AnyElement> {
    if badges.is_empty() {
        return None;
    }

    let font = theme.font("hints");
    let radius = theme.hint_radius.max(2.0);

    let elements = badges.iter().enumerate().map(|(index, badge)| {
        let (matched, rest) = split_hint_label(&badge.label, badge.matched_len);
        let node_id = badge.node_id;
        let handler = on_action.clone();
        let x = badge.rect.x.max(0.0);
        let y = badge.rect.y.max(0.0);

        div()
            .id(("hint-badge", index))
            .absolute()
            .left(px(x))
            .top(px(y))
            .flex()
            .items_center()
            .pt(px(padding.0))
            .pr(px(padding.1))
            .pb(px(padding.2))
            .pl(px(padding.3))
            .rounded(px(radius))
            .bg(color(theme.hint_bg))
            .border_1()
            .border_color(color(theme.hint_border))
            .shadow_sm()
            .map(|el| crate::ui::theme::with_font(el, &font))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |state, _, window, cx| {
                cx.stop_propagation();
                handler(state, ChromeAction::ActivateHint(node_id), window, cx);
            }))
            .when(!matched.is_empty(), |el| {
                el.child(div().text_color(color(theme.hint_match_fg)).child(matched.to_owned()))
            })
            .when(!rest.is_empty(), |el| {
                el.child(div().text_color(color(theme.hint_fg)).child(rest.to_owned()))
            })
    });

    Some(
        div()
            .id("hints-overlay")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .children(elements)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_hint_label_respects_bounds_and_utf8() {
        assert_eq!(split_hint_label("asf", 0), ("", "asf"));
        assert_eq!(split_hint_label("asf", 2), ("as", "f"));
        assert_eq!(split_hint_label("asf", 99), ("asf", ""));
        assert_eq!(split_hint_label("éa", 1), ("", "éa"));
        assert_eq!(split_hint_label("éa", 2), ("é", "a"));
    }
}
