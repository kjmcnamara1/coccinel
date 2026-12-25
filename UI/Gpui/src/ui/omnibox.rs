/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The location of the page: the field in the toolbar, and what the palette offers to open when it edits it. History,
//! bookmarks, downloads and the about: pages go here too.

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Div, Stateful, Window, div, px, relative, rgb, rgba};

use super::Shell;
use super::palette::{Choice, Command};
use super::theme::{FIELD, MUTED};
use crate::hub::OmniboxEvent;
use crate::input;
use crate::types::ViewState;

pub(super) fn bind_keys(_: &mut App) {}

impl Shell {
    pub(super) fn handle_omnibox_event(&mut self, event: OmniboxEvent, _: &mut Window, _: &mut Context<Self>) {
        match event {}
    }

    pub(super) fn on_omnibox_actions(&self, root: Div, _: &Context<Self>) -> Div {
        root
    }

    pub(super) fn omnibox_commands(&self) -> Vec<(&'static str, Command)> {
        Vec::new()
    }

    pub(super) fn edit_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(self.active) {
            self.open_palette(pane.state.url.clone(), window, cx);
        }
    }

    /// Adds what there is to open for the text of the palette to the commands that match it.
    pub(super) fn add_location_choices(&self, text: &str, choices: &mut Vec<(String, Choice)>) {
        if let Some(url) = input::url_from_text(text) {
            choices.insert(0, (format!("Open {url}"), Choice::Open(url)));
        } else if choices.is_empty() {
            let label = format!("Search DuckDuckGo for {}", text.trim());
            choices.push((label, Choice::Open(input::search_url(text))));
        }
    }

    /// Above the panes, below the palette.
    pub(super) fn render_omnibox_overlays(&self, _: &mut Window, _: &mut Context<Self>) -> Vec<AnyElement> {
        Vec::new()
    }

    pub(super) fn render_location(&self, state: &ViewState, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("location")
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(10.0))
            .ml(px(6.0))
            .px(px(10.0))
            .h(px(28.0))
            .rounded(px(7.0))
            .bg(rgba(FIELD))
            .on_click(cx.listener(|shell, _, window, cx| shell.edit_location(window, cx)))
            .child(
                div()
                    .max_w(relative(0.6))
                    .truncate()
                    .child(if state.is_loading && state.title.is_empty() {
                        "Loading…".to_owned()
                    } else {
                        state.title.clone()
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(MUTED))
                    .child(state.url.clone()),
            )
            .children(self.render_page_indicators(state, cx))
    }
}
