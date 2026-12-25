/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The actions of the window and the keys that are bound to them.

use gpui::{App, KeyBinding, actions};

actions!(
    coccinel,
    [
        TogglePalette,
        EditLocation,
        ToggleSplit,
        FocusOtherPane,
        GoBack,
        GoForward,
        Reload,
        Quit
    ]
);

actions!(
    palette,
    [
        Backspace, Delete, Left, Right, Home, End, SelectAll, Copy, Cut, Paste, Previous, Next, Confirm, Dismiss
    ]
);

pub(super) fn bind_keys(cx: &mut App) {
    super::tabs::bind_keys(cx);
    super::dialogs::bind_keys(cx);
    super::interaction::bind_keys(cx);
    super::omnibox::bind_keys(cx);
    let palette = Some("Palette");
    cx.bind_keys([
        KeyBinding::new("ctrl-k", TogglePalette, None),
        KeyBinding::new("ctrl-l", EditLocation, None),
        KeyBinding::new("ctrl-\\", ToggleSplit, None),
        KeyBinding::new("ctrl-tab", FocusOtherPane, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("alt-right", GoForward, None),
        KeyBinding::new("ctrl-r", Reload, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("backspace", Backspace, palette),
        KeyBinding::new("delete", Delete, palette),
        KeyBinding::new("left", Left, palette),
        KeyBinding::new("right", Right, palette),
        KeyBinding::new("home", Home, palette),
        KeyBinding::new("end", End, palette),
        KeyBinding::new("ctrl-a", SelectAll, palette),
        KeyBinding::new("ctrl-c", Copy, palette),
        KeyBinding::new("ctrl-x", Cut, palette),
        KeyBinding::new("ctrl-v", Paste, palette),
        KeyBinding::new("up", Previous, palette),
        KeyBinding::new("down", Next, palette),
        KeyBinding::new("enter", Confirm, palette),
        KeyBinding::new("escape", Dismiss, palette),
    ]);
}
