/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests of the `:help`, `:map`, `:settings`, `:plugins` and `:messages` view models.

use super::*;

#[test]
fn every_view_has_a_label_and_command() {
    let names: Vec<(&str, &str)> = BuiltinView::ALL
        .iter()
        .map(|view| (view.label(), view.command_name()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("Help", ":help"),
            ("Keymaps", ":map"),
            ("Settings", ":settings"),
            ("Plugins", ":plugins"),
            ("Messages", ":messages"),
        ]
    );
    assert_eq!(BuiltinViewState::default().active, BuiltinView::Help);
}

#[test]
fn filter_matches_any_field_ignoring_case_and_padding() {
    assert!(matches_filter("", &[]));
    assert!(matches_filter("   ", &["anything"]));
    assert!(matches_filter(" TAB ", &["normal", "tab-close"]));
    assert!(matches_filter("close", &["normal", "tab-close"]));
    assert!(!matches_filter("open", &["normal", "tab-close"]));
    assert!(!matches_filter("x", &[]));
}

#[test]
fn entry_count_follows_the_active_view() {
    let mut state = BuiltinViewState {
        help_entries: vec![HelpCommandEntry {
            category: "Tabs".to_owned(),
            command: "tab-close".to_owned(),
            desc: "Close the tab".to_owned(),
            shortcut: Some("d".to_owned()),
        }],
        keybindings: vec![
            KeyBindingEntry {
                mode: Mode::Normal,
                keys: "d".to_owned(),
                command: "tab-close".to_owned(),
                desc: None,
            };
            2
        ],
        messages: vec![
            LogMessageEntry {
                level: MessageLevel::Info,
                timestamp: "00:00".to_owned(),
                source: "lua".to_owned(),
                text: "hi".to_owned(),
            };
            3
        ],
        ..BuiltinViewState::default()
    };
    let counts: Vec<usize> = BuiltinView::ALL
        .iter()
        .map(|&view| {
            state.active = view;
            entry_count(&state)
        })
        .collect();
    assert_eq!(counts, vec![1, 2, 0, 0, 3]);
}
