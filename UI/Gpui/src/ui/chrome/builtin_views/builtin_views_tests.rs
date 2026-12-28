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
            ("Settings", ":settings"),
            ("History", ":history"),
            ("Bookmarks", ":bookmarks"),
            ("Downloads", ":download-list"),
            ("Keymaps", ":map"),
            ("Help", ":help"),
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
    assert!(matches_filter("tab clo", &["normal", "tab-close"]));
    assert!(!matches_filter("tab open", &["normal", "tab-close"]));
}

#[test]
fn settings_rows_filter_by_every_word() {
    let setting = |name: &str, description: &str| SettingEntry {
        group: "tabs".to_owned(),
        name: name.to_owned(),
        value: "1".to_owned(),
        default_value: "1".to_owned(),
        description: description.to_owned(),
        is_modified: false,
    };
    let state = BuiltinViewState {
        active: BuiltinView::Settings,
        settings: vec![
            setting("tabs.width", "Width of the sidebar."),
            setting("tabs.position", "Where tabs go."),
        ],
        ..BuiltinViewState::default()
    };
    let rows = rows_of(&state);
    let names: Vec<&str> = rows
        .iter()
        .filter(|row| row.matches("sidebar width"))
        .map(|row| row.title.as_str())
        .collect();
    assert_eq!(names, ["tabs.width"]);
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
    assert_eq!(counts, vec![0, 0, 0, 0, 2, 1, 0, 3]);
}

#[test]
fn ladybird_page_addresses_open_the_views() {
    assert_eq!(BuiltinView::for_url("about:settings"), Some(BuiltinView::Settings));
    assert_eq!(BuiltinView::for_url(" About:History/ "), Some(BuiltinView::History));
    assert_eq!(BuiltinView::for_url("about:bookmarks#x"), Some(BuiltinView::Bookmarks));
    assert_eq!(BuiltinView::for_url("about:downloads?a"), Some(BuiltinView::Downloads));
    for url in ["about:blank", "about:settings-old", "https://a.test/about:settings", ""] {
        assert_eq!(BuiltinView::for_url(url), None, "{url}");
    }
}
