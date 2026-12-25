/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the page does to the window while it is used: its cursor so far.

use std::mem::replace;

use gpui::{AnyElement, App, Context, CursorStyle, Div, Window};

use super::Shell;
use super::palette::Command;
use crate::hub::{Cursor, InteractionEvent};
use crate::types::ViewState;

pub(super) fn bind_keys(_: &mut App) {}

pub(super) fn cursor_style(cursor: Cursor) -> CursorStyle {
    match cursor {
        // GPUI cannot hide the cursor over an element.
        Cursor::Arrow | Cursor::Hidden => CursorStyle::Arrow,
        Cursor::Text => CursorStyle::IBeam,
        Cursor::Pointer => CursorStyle::PointingHand,
        Cursor::ResizeHorizontal => CursorStyle::ResizeLeftRight,
        Cursor::ResizeVertical => CursorStyle::ResizeUpDown,
        Cursor::NotAllowed => CursorStyle::OperationNotAllowed,
    }
}

impl Shell {
    pub(super) fn handle_interaction_event(&mut self, event: InteractionEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event {
            InteractionEvent::Cursor(view, cursor) => {
                let Some(index) = self.pane_of(view) else {
                    return;
                };
                if replace(&mut self.panes[index].cursor, cursor) != cursor {
                    cx.notify();
                }
                self.check_import(index);
            }
        }
    }

    pub(super) fn on_interaction_actions(&self, root: Div, _: &Context<Self>) -> Div {
        root
    }

    pub(super) fn interaction_commands(&self) -> Vec<(&'static str, Command)> {
        Vec::new()
    }

    /// At the end of the location field, for indicators such as the zoom level.
    pub(super) fn render_page_indicators(&self, _: &ViewState, _: &Context<Self>) -> Vec<AnyElement> {
        Vec::new()
    }

    /// Above the panes, below the palette: the find bar, the link status, menus.
    pub(super) fn render_interaction_overlays(&self, _: &mut Window, _: &mut Context<Self>) -> Vec<AnyElement> {
        Vec::new()
    }
}
