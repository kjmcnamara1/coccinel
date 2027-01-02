/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests of the pure chrome models: tabs, workspaces, splits, statusbar, overlays and hints.

use std::collections::BTreeMap;

use super::favicon::monogram_letter;
use super::hints_overlay::split_hint_label;
use super::overlay::highlight_match_spans;
use super::plugin_ui::select_shortcut_badge;
use super::sidebar::{
    active_workspace_info, extract_host, filter_workspace_tabs, format_tab_title, should_show_tabs, split_url_parts,
};
use super::splits::{
    DividerRect, FocusDir, LayoutRect, all_views, close_pane, compute_layout, contains_view, focus_direction,
    leaf_count, resize_pane, split_pane,
};
use super::statusbar::{
    RenderedWidget, StatusbarData, WidgetTone, format_local_timestamp, format_unix_timestamp, local_utc_offset_secs,
    mode_pill_label, resolve_statusbar_widgets, should_show_statusbar,
};
use super::{ChromeConfig, ChromeModel};
use crate::contract::{
    Mode, SplitDirection, SplitNode, StatusbarShow, TabPosition, TabShow, TabSummary, WorkspaceInfo,
};
use crate::types::ViewId;

fn tab(index: usize, view: ViewId, title: &str, url: &str) -> TabSummary {
    TabSummary {
        index,
        view,
        title: title.to_owned(),
        url: url.to_owned(),
        is_active: false,
        is_pinned: false,
        is_loading: false,
        is_unloaded: false,
        is_muted: false,
        is_playing_audio: false,
        is_picture_in_picture: false,
        is_private: false,
        has_error: false,
        is_asking: false,
        blocked_count: 0,
        zoom_percent: 100,
        memory_bytes: None,
        workspace_id: 1,
        group_id: None,
        favicon: None,
    }
}

fn model(workspaces: Vec<WorkspaceInfo>, active_workspace_id: Option<u64>) -> ChromeModel {
    ChromeModel {
        config: ChromeConfig::default(),
        mode: Mode::Normal,
        is_private: false,
        can_go_back: false,
        can_go_forward: false,
        adblock_enabled: false,
        force_dark: false,
        workspaces,
        active_workspace_id,
        groups: Vec::new(),
        tabs: Vec::new(),
        extension_actions: Vec::new(),
        tab_bar_focus: None,
        tab_bar_focus_handle: None,
        tab_bar_scroll: None,
        workspace_bar_scroll: None,
        favicon_cache: BTreeMap::new(),
        preview_cache: BTreeMap::new(),
        location_field: None,
        location_bounds: None,
        split_root: SplitNode::Leaf(1),
        active_view: 1,
        page_bounds: None,
        statusbar: StatusbarData::default(),
        command_overlay: None,
        keyhint_prefix: String::new(),
        keyhints: Vec::new(),
        hint_badges: Vec::new(),
        caret: None,
        floats: Vec::new(),
        panels: Vec::new(),
        select_overlay: None,
        input_overlay: None,
        input_field: None,
        file_picker: None,
        context_menu: None,
        picker_overlay: None,
    }
}

// Tab bar visibility, position and titles

#[test]
fn tab_bar_visibility_covers_every_show_value_with_compact_and_fullscreen() {
    for show in [TabShow::Always, TabShow::Never, TabShow::Multiple, TabShow::Switching] {
        for count in [0, 1, 2] {
            for switching in [false, true] {
                assert!(
                    !should_show_tabs(show, count, true, switching, false),
                    "compact hides {show:?}"
                );
                assert!(
                    !should_show_tabs(show, count, false, switching, true),
                    "fullscreen hides {show:?}"
                );
                let expected = match show {
                    TabShow::Always => true,
                    TabShow::Never => false,
                    TabShow::Multiple => count > 1,
                    TabShow::Switching => switching,
                };
                assert_eq!(
                    should_show_tabs(show, count, false, switching, false),
                    expected,
                    "{show:?} {count}"
                );
            }
        }
    }
}

#[test]
fn chrome_defaults_put_the_tabs_in_a_left_sidebar() {
    let config = ChromeConfig::default();
    assert_eq!(config.tab_position, TabPosition::Left);
    assert_eq!(config.tab_show, TabShow::Always);
    assert_eq!(config.tab_title_format, "{current_title}");
    assert!(!config.sidebar_collapsed);
}

#[test]
fn tab_title_aligned_index_pads_to_the_tab_count() {
    let t = tab(4, 5, "T", "https://a.example/");
    assert_eq!(format_tab_title("{aligned_index}", &t, 9), "5");
    assert_eq!(format_tab_title("{aligned_index}", &t, 10), "05");
    assert_eq!(format_tab_title("{aligned_index}", &t, 100), "005");
    assert_eq!(format_tab_title("{aligned_index}", &t, 0), "5");
    assert_eq!(format_tab_title("{index}", &t, 100), "5");
}

#[test]
fn tab_title_keeps_unknown_fields_and_stray_braces() {
    let t = tab(0, 1, "Docs", "https://docs.example/");
    assert_eq!(format_tab_title("{nope} {current_title}", &t, 1), "{nope} Docs");
    assert_eq!(format_tab_title("{current_title} {", &t, 1), "Docs {");
    assert_eq!(format_tab_title("a { {host}", &t, 1), "a { docs.example");
    assert_eq!(format_tab_title("}{current_title}", &t, 1), "}Docs");
}

#[test]
fn tab_title_collapses_whitespace_left_by_empty_fields() {
    let t = tab(0, 1, "  Docs\tPage  ", "https://docs.example/");
    assert_eq!(
        format_tab_title("{private} {audio} {current_title} {perc}", &t, 1),
        "Docs Page"
    );
    assert_eq!(format_tab_title("   ", &t, 1), "1: Docs Page");
}

#[test]
fn tab_title_without_a_title_uses_the_host_or_new_tab() {
    assert_eq!(format_tab_title("{current_title}", &tab(0, 1, " ", ""), 1), "New tab");
    assert_eq!(
        format_tab_title("{current_title}", &tab(0, 1, "", "about:blank"), 1),
        "New tab"
    );
    assert_eq!(
        format_tab_title("{current_title}", &tab(0, 1, "", "http://localhost:3000/x"), 1),
        "localhost"
    );
    assert_eq!(
        format_tab_title("{current_url}", &tab(0, 1, "", "https://a.example/p?q"), 1),
        "https://a.example/p?q"
    );
}

#[test]
fn tab_title_audio_and_media_fields_follow_playback_and_mute() {
    let mut t = tab(0, 1, "Song", "https://music.example/");
    assert_eq!(format_tab_title("{audio}|{media}", &t, 1), "|");
    t.is_playing_audio = true;
    assert_eq!(format_tab_title("{audio}|{media}", &t, 1), "♪|♪");
    t.is_muted = true;
    assert_eq!(format_tab_title("{audio}|{media}", &t, 1), "[M]|[M]");
    t.is_playing_audio = false;
    assert_eq!(format_tab_title("{audio}|{media}", &t, 1), "[M]|");
}

#[test]
fn hosts_come_from_any_url_form() {
    assert_eq!(extract_host("  https://Example.com:443/a  "), "Example.com");
    assert_eq!(extract_host("localhost:8080"), "localhost");
    assert_eq!(extract_host("example.com"), "example.com");
    assert_eq!(extract_host("file:///tmp/a.pdf"), "");
    assert_eq!(extract_host("https://u:p@h.example?x"), "h.example");
    assert_eq!(extract_host("https://[2001:db8::1]/"), "[2001:db8::1]");
    assert_eq!(extract_host(""), "");
}

#[test]
fn url_parts_separate_scheme_and_credentials_from_the_host() {
    assert_eq!(
        split_url_parts("https://user@host.example/a?b"),
        ("https://user@", "host.example", "/a?b")
    );
    assert_eq!(
        split_url_parts("http://h.example:8080"),
        ("http://", "h.example:8080", "")
    );
    assert_eq!(split_url_parts("example.com/x"), ("", "example.com", "/x"));
    assert_eq!(split_url_parts("about:blank"), ("", "about:blank", ""));
}

// Pinned tabs and workspaces

#[test]
fn pinned_tabs_keep_their_order_ahead_of_regular_tabs() {
    let mut tabs: Vec<TabSummary> = (0..5).map(|i| tab(i, i as ViewId + 10, "t", "https://x/")).collect();
    tabs[1].is_pinned = true;
    tabs[3].is_pinned = true;
    tabs[4].workspace_id = 2;
    tabs[4].is_pinned = true;

    let (pinned, regular) = filter_workspace_tabs(&tabs, Some(1));
    assert_eq!(pinned.iter().map(|t| t.view).collect::<Vec<_>>(), vec![11, 13]);
    assert_eq!(regular.iter().map(|t| t.view).collect::<Vec<_>>(), vec![10, 12]);

    let (pinned, regular) = filter_workspace_tabs(&tabs, Some(2));
    assert_eq!(pinned.iter().map(|t| t.view).collect::<Vec<_>>(), vec![14]);
    assert!(regular.is_empty());

    let (pinned, regular) = filter_workspace_tabs(&tabs, Some(99));
    assert!(pinned.is_empty() && regular.is_empty());
    assert_eq!(filter_workspace_tabs(&[], None), (vec![], vec![]));
}

#[test]
fn active_workspace_is_found_by_id() {
    let workspace = |id: u64, name: &str| WorkspaceInfo {
        id,
        name: name.to_owned(),
        icon: String::new(),
        accent: 0,
    };
    let m = model(vec![workspace(1, "Home"), workspace(2, "Work")], Some(2));
    assert_eq!(active_workspace_info(&m).map(|ws| ws.name.as_str()), Some("Work"));
    let m = model(vec![workspace(1, "Home")], Some(7));
    assert!(active_workspace_info(&m).is_none());
    let m = model(vec![workspace(1, "Home")], None);
    assert!(active_workspace_info(&m).is_none());
}

// Split tree

fn split(direction: SplitDirection, ratio: f32, first: SplitNode, second: SplitNode) -> SplitNode {
    SplitNode::Split {
        direction,
        ratio,
        first: Box::new(first),
        second: Box::new(second),
    }
}

fn ratio_of(node: &SplitNode) -> f32 {
    match node {
        SplitNode::Split { ratio, .. } => *ratio,
        SplitNode::Leaf(_) => panic!("expected a split"),
    }
}

#[test]
fn split_insert_puts_the_new_view_after_its_target() {
    let root = split_pane(SplitNode::Leaf(1), 1, 2, SplitDirection::Horizontal);
    let root = split_pane(root, 2, 3, SplitDirection::Vertical);
    assert_eq!(
        root,
        split(
            SplitDirection::Horizontal,
            0.5,
            SplitNode::Leaf(1),
            split(SplitDirection::Vertical, 0.5, SplitNode::Leaf(2), SplitNode::Leaf(3)),
        )
    );
    assert_eq!(all_views(&root), vec![1, 2, 3]);
    assert_eq!(leaf_count(&root), 3);
    assert!(contains_view(&root, 3) && !contains_view(&root, 4));
    // An unknown target leaves the tree as it was.
    assert_eq!(split_pane(root.clone(), 9, 4, SplitDirection::Vertical), root);
}

#[test]
fn split_remove_collapses_to_the_sibling_and_keeps_ratios() {
    let root = split(
        SplitDirection::Horizontal,
        0.3,
        SplitNode::Leaf(1),
        split(SplitDirection::Vertical, 0.7, SplitNode::Leaf(2), SplitNode::Leaf(3)),
    );
    assert_eq!(
        close_pane(root.clone(), 2),
        Some(split(
            SplitDirection::Horizontal,
            0.3,
            SplitNode::Leaf(1),
            SplitNode::Leaf(3)
        ))
    );
    assert_eq!(
        close_pane(root.clone(), 1),
        Some(split(
            SplitDirection::Vertical,
            0.7,
            SplitNode::Leaf(2),
            SplitNode::Leaf(3)
        ))
    );
    assert_eq!(close_pane(root.clone(), 9), Some(root));
    assert_eq!(close_pane(SplitNode::Leaf(1), 1), None);
}

#[test]
fn split_resize_changes_only_the_innermost_split_of_the_target() {
    let root = split(
        SplitDirection::Horizontal,
        0.5,
        SplitNode::Leaf(1),
        split(SplitDirection::Vertical, 0.5, SplitNode::Leaf(2), SplitNode::Leaf(3)),
    );
    let grown = resize_pane(root.clone(), 3, 0.2);
    assert!((ratio_of(&grown) - 0.5).abs() < 1e-6);
    match &grown {
        SplitNode::Split { second, .. } => assert!((ratio_of(second) - 0.3).abs() < 1e-6),
        SplitNode::Leaf(_) => unreachable!(),
    }
    let shrunk = resize_pane(root.clone(), 1, -0.25);
    assert!((ratio_of(&shrunk) - 0.25).abs() < 1e-6);
    assert!((ratio_of(&resize_pane(root.clone(), 1, -5.0)) - 0.1).abs() < 1e-6);
    assert_eq!(resize_pane(root.clone(), 9, 0.2), root);
    assert_eq!(resize_pane(SplitNode::Leaf(1), 1, 0.2), SplitNode::Leaf(1));
}

#[test]
fn split_layout_is_exact_in_pixels_with_gaps() {
    let root = split(SplitDirection::Horizontal, 0.5, SplitNode::Leaf(1), SplitNode::Leaf(2));
    let (panes, dividers) = compute_layout(&root, LayoutRect::new(10, 20, 1001, 600), 6.0);
    assert_eq!(
        panes,
        vec![
            (1, LayoutRect::new(10, 20, 497, 600)),
            (2, LayoutRect::new(513, 20, 498, 600))
        ]
    );
    assert_eq!(
        dividers,
        vec![DividerRect {
            rect: LayoutRect::new(507, 20, 6, 600),
            direction: SplitDirection::Horizontal,
        }]
    );

    let root = split(SplitDirection::Vertical, 0.25, SplitNode::Leaf(1), SplitNode::Leaf(2));
    let (panes, dividers) = compute_layout(&root, LayoutRect::new(0, 0, 800, 403), 2.6);
    assert_eq!(
        panes,
        vec![
            (1, LayoutRect::new(0, 0, 800, 100)),
            (2, LayoutRect::new(0, 103, 800, 300))
        ]
    );
    assert_eq!(dividers[0].rect, LayoutRect::new(0, 100, 800, 3));
}

#[test]
fn split_layout_clamps_ratios_and_tiny_bounds() {
    let root = split(SplitDirection::Horizontal, 0.99, SplitNode::Leaf(1), SplitNode::Leaf(2));
    let (panes, _) = compute_layout(&root, LayoutRect::new(0, 0, 1000, 10), 0.0);
    assert_eq!(panes[0].1.width, 900);
    assert_eq!(panes[1].1, LayoutRect::new(900, 0, 100, 10));

    let (panes, dividers) = compute_layout(&root, LayoutRect::new(0, 0, 4, 10), 10.0);
    assert_eq!(dividers[0].rect.width, 4);
    assert!(panes.iter().all(|(_, rect)| rect.width == 0));
    assert_eq!(compute_layout(&root, LayoutRect::new(0, 0, 100, 10), -3.0).1, vec![]);
}

#[test]
fn layout_rect_helpers() {
    let rect = LayoutRect::from_f32_floor(1.9, 2.1, 10.7, -4.0);
    assert_eq!(rect, LayoutRect::new(1, 2, 10, 0));
    assert_eq!((rect.right(), rect.bottom(), rect.area()), (11, 2, 0));
    assert_eq!(LayoutRect::new(0, 0, 3, 5).center(), (1.5, 2.5));
    assert_eq!(LayoutRect::new(0, 0, -3, 5).area(), 0);
}

#[test]
fn focus_moves_to_the_neighbor_that_shares_the_most_edge() {
    // 1 on the left, 2 (short) above 3 (tall) on the right.
    let root = split(
        SplitDirection::Horizontal,
        0.5,
        SplitNode::Leaf(1),
        split(SplitDirection::Vertical, 0.3, SplitNode::Leaf(2), SplitNode::Leaf(3)),
    );
    let (layout, _) = compute_layout(&root, LayoutRect::new(0, 0, 1000, 800), 0.0);
    assert_eq!(focus_direction(&layout, 1, FocusDir::Right), Some(3));
    assert_eq!(focus_direction(&layout, 2, FocusDir::Left), Some(1));
    assert_eq!(focus_direction(&layout, 3, FocusDir::Left), Some(1));
    assert_eq!(focus_direction(&layout, 2, FocusDir::Down), Some(3));
    assert_eq!(focus_direction(&layout, 3, FocusDir::Up), Some(2));
    assert_eq!(focus_direction(&layout, 1, FocusDir::Left), None);
    assert_eq!(focus_direction(&layout, 2, FocusDir::Up), None);
    assert_eq!(focus_direction(&layout, 9, FocusDir::Up), None);
}

#[test]
fn focus_falls_back_to_the_nearest_pane_without_a_shared_edge() {
    let layout = [
        (1, LayoutRect::new(0, 0, 100, 100)),
        (2, LayoutRect::new(200, 200, 100, 100)),
        (3, LayoutRect::new(500, 500, 100, 100)),
    ];
    assert_eq!(focus_direction(&layout, 1, FocusDir::Right), Some(2));
    assert_eq!(focus_direction(&layout, 1, FocusDir::Down), Some(2));
    assert_eq!(focus_direction(&layout, 3, FocusDir::Left), Some(2));
    assert_eq!(focus_direction(&layout, 3, FocusDir::Up), Some(2));
    assert_eq!(
        focus_direction(&[(1, LayoutRect::new(0, 0, 10, 10))], 1, FocusDir::Right),
        None
    );
}

// Statusbar

#[test]
fn statusbar_visibility_for_every_mode() {
    for mode in Mode::ALL {
        for has_message in [false, true] {
            assert!(should_show_statusbar(StatusbarShow::Always, mode, has_message, false));
            assert!(!should_show_statusbar(StatusbarShow::Never, mode, has_message, false));
            assert_eq!(
                should_show_statusbar(StatusbarShow::InMode, mode, has_message, false),
                mode != Mode::Normal || has_message
            );
            for show in [StatusbarShow::Always, StatusbarShow::Never, StatusbarShow::InMode] {
                assert!(!should_show_statusbar(show, mode, has_message, true));
            }
        }
    }
}

#[test]
fn mode_labels_for_every_mode() {
    let expected = [
        (Mode::Normal, "NORMAL"),
        (Mode::Insert, "INSERT"),
        (Mode::Command, "COMMAND"),
        (Mode::Passthrough, "PASSTHROUGH"),
        (Mode::Hint, "HINT"),
        (Mode::Prompt, "PROMPT"),
        (Mode::YesNo, "CONFIRM"),
        (Mode::SetMark, "SET MARK"),
        (Mode::JumpMark, "JUMP MARK"),
        (Mode::RecordMacro, "REC MACRO"),
        (Mode::RunMacro, "RUN MACRO"),
        (Mode::Caret, "CARET"),
    ];
    for (mode, label) in expected {
        assert_eq!(mode_pill_label(mode, false, None), label);
        let private = if mode == Mode::Normal { "PRIVATE" } else { label };
        assert_eq!(mode_pill_label(mode, true, None), private);
        assert_eq!(mode_pill_label(mode, true, Some('q')), "REC @q");
    }
}

fn widgets(specs: &[&str], data: &StatusbarData) -> Vec<RenderedWidget> {
    let specs: Vec<String> = specs.iter().map(|spec| (*spec).to_owned()).collect();
    resolve_statusbar_widgets(&specs, data)
}

fn widget(specs: &[&str], data: &StatusbarData) -> Option<(String, WidgetTone)> {
    let mut out = widgets(specs, data);
    assert!(out.len() <= 1);
    out.pop().map(|w| (w.text, w.tone))
}

#[test]
fn empty_state_shows_only_the_always_present_widgets() {
    let data = StatusbarData {
        clock_override: Some("12:00".to_owned()),
        ..StatusbarData::default()
    };
    let all = [
        "keypress",
        "downloads",
        "blocked",
        "muted",
        "media",
        "sharing",
        "zoom",
        "search_match",
        "url",
        "scroll",
        "scroll_raw",
        "history",
        "tabs",
        "progress",
        "clock",
        "text:",
        "lua:none",
        "bogus",
    ];
    let ids: Vec<String> = widgets(&all, &data).into_iter().map(|w| w.id).collect();
    assert_eq!(ids, vec!["scroll", "clock"]);
}

#[test]
fn keypress_widget_shows_count_and_pending_keys() {
    let mut data = StatusbarData {
        count: Some(12),
        ..StatusbarData::default()
    };
    assert_eq!(
        widget(&["keypress"], &data),
        Some(("12".to_owned(), WidgetTone::Accent))
    );
    data.partial_keys = "g".to_owned();
    assert_eq!(widget(&["keypress"], &data).unwrap().0, "12g");
    data.count = None;
    assert_eq!(widget(&[" keypress "], &data).unwrap().0, "g");
}

#[test]
fn page_state_widgets() {
    let data = StatusbarData {
        downloads_text: Some("↓ 2".to_owned()),
        blocked_count: 3,
        is_muted: true,
        is_playing_audio: true,
        is_sharing: true,
        zoom_percent: 110,
        can_go_back: true,
        active_tab_index: 1,
        total_tabs: 4,
        ..StatusbarData::default()
    };
    assert_eq!(
        widget(&["downloads"], &data),
        Some(("↓ 2".to_owned(), WidgetTone::Accent))
    );
    assert_eq!(
        widget(&["blocked"], &data),
        Some(("🛡 3".to_owned(), WidgetTone::Success))
    );
    assert_eq!(widget(&["muted"], &data), Some(("[M]".to_owned(), WidgetTone::Warning)));
    assert_eq!(
        widget(&["media"], &data),
        Some(("♪ muted".to_owned(), WidgetTone::Muted))
    );
    assert_eq!(
        widget(&["sharing"], &data),
        Some(("● SHARING".to_owned(), WidgetTone::Error))
    );
    assert_eq!(widget(&["zoom"], &data), Some(("110%".to_owned(), WidgetTone::Normal)));
    assert_eq!(widget(&["history"], &data).unwrap().0, "←");
    assert_eq!(widget(&["tabs"], &data), Some(("[2/4]".to_owned(), WidgetTone::Normal)));

    let playing = StatusbarData {
        is_playing_audio: true,
        can_go_forward: true,
        can_go_back: true,
        downloads_text: Some(String::new()),
        ..StatusbarData::default()
    };
    assert_eq!(
        widget(&["media"], &playing),
        Some(("♪ playing".to_owned(), WidgetTone::Accent))
    );
    assert_eq!(widget(&["history"], &playing).unwrap().0, "←→");
    assert_eq!(widget(&["downloads"], &playing), None);
    let zoom_zero = StatusbarData::default();
    assert_eq!(widget(&["zoom"], &zoom_zero), None);
}

#[test]
fn search_match_widget_marks_no_matches_as_an_error() {
    let mut data = StatusbarData {
        search_match: Some((2, 7)),
        ..StatusbarData::default()
    };
    assert_eq!(
        widget(&["search_match"], &data),
        Some(("[2/7]".to_owned(), WidgetTone::Accent))
    );
    data.search_match = Some((0, 0));
    assert_eq!(
        widget(&["search_match"], &data),
        Some(("[0/0]".to_owned(), WidgetTone::Error))
    );
}

#[test]
fn url_widget_uses_the_error_tone_for_failed_loads() {
    let mut data = StatusbarData {
        active_url: "https://a.example/".to_owned(),
        ..StatusbarData::default()
    };
    assert_eq!(
        widget(&["url"], &data),
        Some(("https://a.example/".to_owned(), WidgetTone::Muted))
    );
    data.has_error = true;
    assert_eq!(widget(&["url"], &data).unwrap().1, WidgetTone::Error);
}

#[test]
fn scroll_widgets_name_top_bottom_and_percent() {
    let at = |p: Option<u8>| StatusbarData {
        scroll_percent: p,
        ..StatusbarData::default()
    };
    assert_eq!(widget(&["scroll"], &at(None)).unwrap().0, "all");
    assert_eq!(widget(&["scroll"], &at(Some(0))).unwrap().0, "top");
    assert_eq!(widget(&["scroll"], &at(Some(100))).unwrap().0, "bot");
    assert_eq!(widget(&["scroll"], &at(Some(42))).unwrap().0, "42%");
    assert_eq!(widget(&["scroll_raw"], &at(Some(0))).unwrap().0, "0%");
    assert_eq!(widget(&["scroll_raw"], &at(Some(100))).unwrap().0, "100%");
    assert_eq!(widget(&["scroll_raw"], &at(None)), None);
}

#[test]
fn progress_widget_shows_percent_then_dots_while_loading() {
    let state = |progress: Option<u8>, loading: bool| StatusbarData {
        load_progress: progress,
        is_loading: loading,
        ..StatusbarData::default()
    };
    assert_eq!(widget(&["progress"], &state(Some(40), true)).unwrap().0, "[40%]");
    assert_eq!(widget(&["progress"], &state(Some(0), false)).unwrap().0, "[0%]");
    assert_eq!(widget(&["progress"], &state(Some(100), true)).unwrap().0, "[...]");
    assert_eq!(widget(&["progress"], &state(None, true)).unwrap().0, "[...]");
    assert_eq!(widget(&["progress"], &state(Some(100), false)), None);
    assert_eq!(widget(&["progress"], &state(None, false)), None);
}

#[test]
fn text_lua_and_clock_widgets() {
    let mut lua_widgets = BTreeMap::new();
    lua_widgets.insert("git".to_owned(), "main".to_owned());
    lua_widgets.insert("empty".to_owned(), String::new());
    let data = StatusbarData {
        lua_widgets,
        clock_override: Some("fixed".to_owned()),
        ..StatusbarData::default()
    };
    assert_eq!(
        widget(&["text:hello world"], &data),
        Some(("hello world".to_owned(), WidgetTone::Normal))
    );
    assert_eq!(
        widget(&["lua:git"], &data),
        Some(("main".to_owned(), WidgetTone::Accent))
    );
    assert_eq!(widget(&["lua:empty"], &data), None);
    assert_eq!(widget(&["lua:"], &data), None);
    assert_eq!(widget(&["clock"], &data), Some(("fixed".to_owned(), WidgetTone::Muted)));
    assert_eq!(widget(&["clock:%Y"], &data).unwrap().0, "fixed");
    let ids: Vec<String> = widgets(&["text:a", "lua:git", "text:a"], &data)
        .into_iter()
        .map(|w| w.id)
        .collect();
    assert_eq!(ids, vec!["text:a", "lua:git", "text:a"]);
}

#[test]
fn timestamp_formatter_edges() {
    assert_eq!(format_unix_timestamp(-1, "%Y-%m-%d %H:%M:%S"), "1969-12-31 23:59:59");
    assert_eq!(format_unix_timestamp(12 * 3_600, "%I %p"), "12 PM");
    assert_eq!(format_unix_timestamp(13 * 3_600 + 5 * 60, "%I:%M %p"), "01:05 PM");
    assert_eq!(format_unix_timestamp(0, "100%% %q %"), "100% %q %");
    // 2000-03-01, after a leap day in a year divisible by 400.
    assert_eq!(format_unix_timestamp(951_868_800, "%Y-%m-%d"), "2000-03-01");
    assert_eq!(format_unix_timestamp(0, "é%H"), "é00");
}

// Command overlay, select overlay and hints

#[test]
fn completion_highlights_every_occurrence_of_each_token() {
    assert_eq!(
        highlight_match_spans("abcabc", "b"),
        vec![
            ("a".to_owned(), false),
            ("b".to_owned(), true),
            ("ca".to_owned(), false),
            ("b".to_owned(), true),
            ("c".to_owned(), false),
        ]
    );
    assert_eq!(highlight_match_spans("", "x"), Vec::<(String, bool)>::new());
    assert_eq!(highlight_match_spans("abc", "zz"), vec![("abc".to_owned(), false)]);
    assert_eq!(highlight_match_spans("ABC", "abc"), vec![("ABC".to_owned(), true)]);
    assert_eq!(highlight_match_spans("abc", "   "), vec![("abc".to_owned(), false)]);
}

#[test]
fn select_shortcuts_run_one_to_nine_then_a_to_z() {
    let badges: Vec<Option<String>> = [0, 8, 9, 34, 35, 1000]
        .iter()
        .map(|&i| select_shortcut_badge(i))
        .collect();
    assert_eq!(
        badges,
        vec![
            Some("1".to_owned()),
            Some("9".to_owned()),
            Some("a".to_owned()),
            Some("z".to_owned()),
            None,
            None
        ]
    );
}

#[test]
fn hint_labels_split_at_the_typed_prefix() {
    assert_eq!(split_hint_label("sad", 2), ("sa", "d"));
    assert_eq!(split_hint_label("sad", 3), ("sad", ""));
    assert_eq!(split_hint_label("sad", 99), ("sad", ""));
    assert_eq!(split_hint_label("", 1), ("", ""));
    assert_eq!(split_hint_label("日本", 1), ("", "日本"));
    assert_eq!(split_hint_label("日本", 3), ("日", "本"));
}

#[test]
fn monogram_falls_back_to_a_dot() {
    assert_eq!(monogram_letter("  — ?"), "•");
    assert_eq!(monogram_letter("ßeta"), "SS");
    assert_eq!(monogram_letter("9gag"), "9");
}

#[test]
fn local_timestamps_follow_the_system_time_zone() {
    let now = 1_798_416_000;
    let offset = local_utc_offset_secs(now);
    assert_eq!(
        format_local_timestamp(now, "%H:%M"),
        format_unix_timestamp(now + offset, "%H:%M")
    );
}
