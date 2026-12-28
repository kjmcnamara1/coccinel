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
        ToggleCompact,
        FocusOtherPane,
        GoBack,
        GoForward,
        Reload,
        Quit,
        CommandConfirm,
        CommandDismiss,
        CommandNext,
        CommandPrev,
        CommandToggleMark,
        CommandHistoryPrev,
        CommandHistoryNext,
        InputConfirm,
        InputDismiss,
        FilterDone,
        FilterClose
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
    let browser = Some("Browser");
    let palette = Some("Palette");
    let location = Some("LocationField");
    let command = Some("CommandOverlay");
    let input = Some("InputOverlay");
    let filter = Some("BuiltinFilter");
    cx.bind_keys([
        // Non-conflicting browser shortcuts disabled in Passthrough mode.
        KeyBinding::new("ctrl-shift-p", TogglePalette, browser),
        KeyBinding::new("ctrl-shift-l", EditLocation, browser),
        KeyBinding::new("ctrl-\\", ToggleSplit, browser),
        KeyBinding::new("ctrl-shift-b", ToggleCompact, browser),
        KeyBinding::new("ctrl-`", FocusOtherPane, browser),
        KeyBinding::new("alt-left", GoBack, browser),
        KeyBinding::new("alt-right", GoForward, browser),
        KeyBinding::new("ctrl-r", Reload, browser),
        KeyBinding::new("ctrl-q", Quit, browser),
        // Palette text editing and navigation.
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
        // LocationField editing and suggestions.
        KeyBinding::new("backspace", Backspace, location),
        KeyBinding::new("delete", Delete, location),
        KeyBinding::new("left", Left, location),
        KeyBinding::new("right", Right, location),
        KeyBinding::new("home", Home, location),
        KeyBinding::new("end", End, location),
        KeyBinding::new("ctrl-a", SelectAll, location),
        KeyBinding::new("ctrl-c", Copy, location),
        KeyBinding::new("ctrl-x", Cut, location),
        KeyBinding::new("ctrl-v", Paste, location),
        KeyBinding::new("up", Previous, location),
        KeyBinding::new("down", Next, location),
        KeyBinding::new("enter", Confirm, location),
        KeyBinding::new("escape", Dismiss, location),
        // CommandOverlay editing and completion navigation.
        KeyBinding::new("backspace", Backspace, command),
        KeyBinding::new("delete", Delete, command),
        KeyBinding::new("left", Left, command),
        KeyBinding::new("right", Right, command),
        KeyBinding::new("home", Home, command),
        KeyBinding::new("end", End, command),
        KeyBinding::new("ctrl-a", SelectAll, command),
        KeyBinding::new("ctrl-c", Copy, command),
        KeyBinding::new("ctrl-x", Cut, command),
        KeyBinding::new("ctrl-v", Paste, command),
        KeyBinding::new("enter", CommandConfirm, command),
        KeyBinding::new("escape", CommandDismiss, command),
        KeyBinding::new("down", CommandNext, command),
        KeyBinding::new("tab", CommandNext, command),
        KeyBinding::new("ctrl-n", CommandNext, command),
        KeyBinding::new("ctrl-j", CommandNext, command),
        KeyBinding::new("up", CommandPrev, command),
        KeyBinding::new("shift-tab", CommandPrev, command),
        KeyBinding::new("ctrl-p", CommandPrev, command),
        KeyBinding::new("ctrl-k", CommandPrev, command),
        KeyBinding::new("ctrl-space", CommandToggleMark, command),
        KeyBinding::new("alt-p", CommandHistoryPrev, command),
        KeyBinding::new("alt-n", CommandHistoryNext, command),
        // InputOverlay editing and submit/cancel.
        KeyBinding::new("backspace", Backspace, input),
        KeyBinding::new("delete", Delete, input),
        KeyBinding::new("left", Left, input),
        KeyBinding::new("right", Right, input),
        KeyBinding::new("home", Home, input),
        KeyBinding::new("end", End, input),
        KeyBinding::new("ctrl-a", SelectAll, input),
        KeyBinding::new("ctrl-c", Copy, input),
        KeyBinding::new("ctrl-x", Cut, input),
        KeyBinding::new("ctrl-v", Paste, input),
        KeyBinding::new("enter", InputConfirm, input),
        KeyBinding::new("escape", InputDismiss, input),
        // The filter of the built-in views.
        KeyBinding::new("backspace", Backspace, filter),
        KeyBinding::new("delete", Delete, filter),
        KeyBinding::new("left", Left, filter),
        KeyBinding::new("right", Right, filter),
        KeyBinding::new("home", Home, filter),
        KeyBinding::new("end", End, filter),
        KeyBinding::new("ctrl-a", SelectAll, filter),
        KeyBinding::new("ctrl-c", Copy, filter),
        KeyBinding::new("ctrl-x", Cut, filter),
        KeyBinding::new("ctrl-v", Paste, filter),
        KeyBinding::new("enter", FilterDone, filter),
        KeyBinding::new("escape", FilterClose, filter),
    ]);
}
