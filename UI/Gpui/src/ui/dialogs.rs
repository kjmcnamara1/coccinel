/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The dialogs and pickers that pages ask for. Nothing here yet: alerts and before-unload prompts are answered
//! without asking in `hub::messages::dialogs`.

use gpui::{AnyElement, App, Context, Div, Window};

use super::Shell;
use super::palette::Command;
use crate::hub::DialogsEvent;

pub(super) fn bind_keys(_: &mut App) {}

impl Shell {
    pub(super) fn handle_dialogs_event(&mut self, event: DialogsEvent, _: &mut Window, _: &mut Context<Self>) {
        match event {}
    }

    pub(super) fn on_dialogs_actions(&self, root: Div, _: &Context<Self>) -> Div {
        root
    }

    pub(super) fn dialogs_commands(&self) -> Vec<(&'static str, Command)> {
        Vec::new()
    }

    /// Above the panes, below the palette.
    pub(super) fn render_dialogs(&self, _: &mut Window, _: &mut Context<Self>) -> Vec<AnyElement> {
        Vec::new()
    }
}
