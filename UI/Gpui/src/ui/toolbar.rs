/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The bar above the panes.

use gpui::prelude::*;
use gpui::{Context, Div, Role, Stateful, div, px, rgb, rgba};

use super::Shell;
use super::palette::Command;
use super::theme::*;
use crate::types::ViewState;

impl Shell {
    pub(super) fn render_button(
        &self,
        label: &'static str,
        glyph: &'static str,
        is_enabled: bool,
        command: Command,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(label)
            .role(Role::Button)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(32.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .text_size(px(18.0))
            .text_color(rgb(if is_enabled { ICON } else { DISABLED }))
            .when(is_enabled, |button| {
                button
                    .hover(|style| style.bg(rgba(HOVER)))
                    .on_click(cx.listener(move |shell, _, window, cx| command(shell, window, cx)))
            })
            .child(glyph)
    }

    pub(super) fn render_toolbar(&self, state: &ViewState, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .px(px(8.0))
            .h(px(TOOLBAR_HEIGHT))
            .bg(rgb(TOOLBAR))
            .child(self.render_button("Back", "←", state.can_navigate_back, Self::go_back, cx))
            .child(self.render_button("Forward", "→", state.can_navigate_forward, Self::go_forward, cx))
            .child(self.render_button("Reload", "↻", true, Self::reload, cx))
            .child(self.render_location(state, cx))
    }
}
