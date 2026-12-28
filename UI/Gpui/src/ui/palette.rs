/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The command palette, which also edits the location.

use gpui::prelude::*;
use gpui::{Context, Div, Entity, MouseButton, Window, div, px, rgb, rgba};

use super::Shell;
use super::keys::{Confirm, Dismiss, Next, Previous};
use super::text_field::TextField;
use super::theme::*;

pub(super) type Command = fn(&mut Shell, &mut Window, &mut Context<Shell>);

pub(super) enum Choice {
    Open(String),
    Run(Command),
}

pub(super) struct Palette {
    pub(super) field: Entity<TextField>,
    pub(super) selected: usize,
}

impl Shell {
    pub(super) fn open_palette(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_composition();
        let field = cx.new(|cx| TextField::new(text, cx));
        cx.observe(&field, |shell, _, cx| {
            if let Some(palette) = &mut shell.palette {
                palette.selected = 0;
            }
            cx.notify();
        })
        .detach();
        window.focus(&field.read(cx).focus.clone(), cx);
        self.palette = Some(Palette { field, selected: 0 });
        self.sync_views(window);
        cx.notify();
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.focus_pane(self.active, window, cx);
    }

    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
        } else {
            self.open_palette(String::new(), window, cx);
        }
    }

    pub(super) fn choices(&self, text: &str) -> Vec<(String, Choice)> {
        let commands: [(&str, Command); 6] = [
            (if self.is_split { "Close split" } else { "Split" }, Self::toggle_split),
            ("Focus other pane", Self::focus_other_pane),
            ("Back", Self::go_back),
            ("Forward", Self::go_forward),
            ("Reload", Self::reload),
            ("Quit", Self::quit),
        ];
        let commands = commands
            .into_iter()
            .chain(self.tabs_commands())
            .chain(self.dialogs_commands())
            .chain(self.interaction_commands())
            .chain(self.omnibox_commands());
        let query = text.trim().to_lowercase();
        let mut choices: Vec<_> = commands
            .filter(|(label, _)| label.to_lowercase().contains(&query))
            .map(|(label, command)| (label.to_owned(), Choice::Run(command)))
            .collect();
        self.add_location_choices(text, &mut choices);
        choices
    }

    pub(super) fn move_selection(&mut self, distance: isize, cx: &mut Context<Self>) {
        let Some(palette) = &self.palette else {
            return;
        };
        let count = self.choices(&palette.field.read(cx).text).len() as isize;
        let selected = (palette.selected as isize + distance).rem_euclid(count) as usize;
        if let Some(palette) = &mut self.palette {
            palette.selected = selected;
        }
        cx.notify();
    }

    pub(super) fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = &self.palette else {
            return;
        };
        let choice = self.choices(&palette.field.read(cx).text).into_iter().nth(index);
        self.close_palette(window, cx);
        match choice {
            Some((_, Choice::Open(url))) => {
                if let Some(view) = self.panes.get(self.active).map(|pane| pane.view) {
                    self.load_url(view, &url);
                }
            }
            Some((_, Choice::Run(command))) => command(self, window, cx),
            None => {}
        }
    }

    pub(super) fn render_palette(&self, palette: &Palette, cx: &Context<Self>) -> Div {
        let choices = self.choices(&palette.field.read(cx).text);
        let rows = choices.into_iter().enumerate().map(|(index, (label, _))| {
            div()
                .id(index)
                .flex()
                .items_center()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .when(index == palette.selected, |row| row.bg(rgb(SELECTED_ROW)))
                .when(index != palette.selected, |row| {
                    row.hover(|style| style.bg(rgba(HOVER)))
                })
                .on_click(cx.listener(move |shell, _, window, cx| shell.choose(index, window, cx)))
                .child(div().truncate().child(label))
        });
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(96.0))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|shell, _, window, cx| shell.close_palette(window, cx)),
            )
            .child(
                div()
                    .key_context("Palette")
                    .on_action(cx.listener(|shell, _: &Previous, _, cx| shell.move_selection(-1, cx)))
                    .on_action(cx.listener(|shell, _: &Next, _, cx| shell.move_selection(1, cx)))
                    .on_action(cx.listener(|shell, _: &Confirm, window, cx| {
                        if let Some(selected) = shell.palette.as_ref().map(|palette| palette.selected) {
                            shell.choose(selected, window, cx);
                        }
                    }))
                    .on_action(cx.listener(|shell, _: &Dismiss, window, cx| shell.close_palette(window, cx)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .w(px(560.0))
                    .max_w_full()
                    .p(px(6.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(rgba(EDGE))
                    .bg(rgba(PALETTE))
                    .shadow_lg()
                    .child(palette.field.clone())
                    .children(rows),
            )
    }
}
