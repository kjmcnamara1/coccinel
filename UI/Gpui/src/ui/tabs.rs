/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tabs and windows. Nothing here yet: each pane shows one view, and pages that open others are refused in
//! `hub::messages::tabs`.

use gpui::{AnyElement, App, Context, Div, Window};

use super::Shell;
use super::palette::Command;
use crate::hub::TabsEvent;

pub(super) fn bind_keys(_: &mut App) {}

impl Shell {
    pub(super) fn handle_tabs_event(&mut self, event: TabsEvent, _: &mut Window, _: &mut Context<Self>) {
        match event {}
    }

    pub(super) fn on_tabs_actions(&self, root: Div, _: &Context<Self>) -> Div {
        root
    }

    pub(super) fn tabs_commands(&self) -> Vec<(&'static str, Command)> {
        Vec::new()
    }

    /// Above the toolbar.
    pub(super) fn render_tab_strip(&self, _: &mut Window, _: &mut Context<Self>) -> Option<AnyElement> {
        None
    }
}
