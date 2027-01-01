/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Coverage of Fret command-line completion: per-command argument categories, the `completion.*` settings,
//! ranking, selection and marking, and command history.

use std::collections::HashMap;

use crate::contract::{ResolvedTheme, SettingValue};
use crate::modal::commands::CommandRegistry;

use super::*;

const URL: &str = "https://example.com/";

#[derive(Default)]
struct MockConfig(HashMap<String, SettingValue>);

impl MockConfig {
    fn with(mut self, name: &str, value: SettingValue) -> Self {
        self.0.insert(name.to_owned(), value);
        self
    }
}

impl ConfigAccess for MockConfig {
    fn get(&self, name: &str) -> Option<SettingValue> {
        self.0.get(name).cloned()
    }

    fn get_for_url(&self, name: &str, _url: &str) -> Option<SettingValue> {
        self.get(name)
    }

    fn set(&mut self, name: &str, value: SettingValue, _pattern: Option<&str>) -> anyhow::Result<()> {
        self.0.insert(name.to_owned(), value);
        Ok(())
    }

    fn theme(&self) -> ResolvedTheme {
        ResolvedTheme::default()
    }
}

fn list(items: &[&str]) -> SettingValue {
    SettingValue::StringList(items.iter().map(|s| (*s).to_owned()).collect())
}

fn data() -> CompletionData {
    CompletionData {
        commands: CommandRegistry::new().all_commands(),
        settings: vec![
            SettingEntry {
                name: "hints.chars".to_owned(),
                value: "asdfghjkl".to_owned(),
                desc: "Characters used for hint labels".to_owned(),
            },
            SettingEntry {
                name: "zoom.default".to_owned(),
                value: "100%".to_owned(),
                desc: "Default zoom level".to_owned(),
            },
        ],
        themes: vec!["fret".to_owned(), "gruvbox".to_owned(), "nord".to_owned()],
        tabs: vec![
            TabEntry {
                index: 1,
                title: "Rust Docs".to_owned(),
                url: "https://doc.rust-lang.org".to_owned(),
            },
            TabEntry {
                index: 2,
                title: "GitHub".to_owned(),
                url: "https://github.com".to_owned(),
            },
        ],
        other_windows: vec![WindowEntry {
            id: 2,
            tab_count: 2,
            active_title: "Inbox".to_owned(),
            is_private: false,
        }],
        other_window_tabs: vec![
            OtherWindowTabEntry {
                window_id: 2,
                tab_index: 1,
                title: "Inbox".to_owned(),
                url: "https://mail.example.com".to_owned(),
            },
            OtherWindowTabEntry {
                window_id: 2,
                tab_index: 2,
                title: "Calendar".to_owned(),
                url: "https://cal.example.com".to_owned(),
            },
        ],
        search_engines: vec![SearchEngineEntry {
            shortcut: "ddg".to_owned(),
            name: "DuckDuckGo".to_owned(),
            url_template: "https://duckduckgo.com/?q={}".to_owned(),
        }],
        quickmarks: vec![QuickmarkEntry {
            name: "gh".to_owned(),
            url: "https://github.com".to_owned(),
        }],
        bookmarks: vec![BookmarkEntry {
            url: "https://ladybird.org".to_owned(),
            title: "Ladybird".to_owned(),
        }],
        history: vec![
            HistoryEntry {
                url: "https://news.example.com/today".to_owned(),
                title: "News".to_owned(),
                timestamp: Some("2026-12-24 10:00".to_owned()),
            },
            HistoryEntry {
                url: "https://bank.example/account".to_owned(),
                title: "Bank".to_owned(),
                timestamp: None,
            },
        ],
        sessions: vec!["work".to_owned(), "weekend".to_owned()],
        filesystem: vec!["/home/user/notes.pdf".to_owned()],
        lua_items: Vec::new(),
    }
}

fn complete(input: &str) -> Vec<CompletionItem> {
    generate_completions(input, &data(), &MockConfig::default(), URL, false)
}

fn categories(items: &[CompletionItem]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for item in items {
        if out.last() != Some(&item.category.as_str()) {
            out.push(&item.category);
        }
    }
    out
}

fn values(items: &[CompletionItem]) -> Vec<&str> {
    items.iter().map(|item| item.value.as_str()).collect()
}

fn item(value: &str) -> CompletionItem {
    CompletionItem {
        category: "Test".to_owned(),
        label: value.to_owned(),
        value: value.to_owned(),
        ..CompletionItem::default()
    }
}

// --- Command names ---

#[test]
fn empty_line_lists_every_command() {
    let items = complete("");
    assert_eq!(items.len(), CommandRegistry::new().all_commands().len());
    assert!(items.iter().all(|item| item.category == "Commands"));
    assert_eq!(complete(":").len(), items.len());
}

#[test]
fn command_names_complete_by_name_and_description() {
    let items = complete(":zoom");
    assert_eq!(values(&items), ["zoom", "zoom-in", "zoom-out", "reset-zoom"]);
    let first = &items[0];
    assert_eq!(first.label, "zoom");
    assert!(!first.detail.is_empty(), "description shown as detail");
    // Description words match too.
    assert!(values(&complete(":clipboard")).contains(&"paste-open"));
}

#[test]
fn prefix_matches_rank_before_substring_matches() {
    let meta = |name: &str, desc: &str| CommandMeta {
        name: name.to_owned(),
        desc: desc.to_owned(),
        usage: format!(":{name}"),
        flags: Vec::new(),
        is_lua: false,
    };
    let data = CompletionData {
        commands: vec![
            meta("beta", "mentions alpha inside"),
            meta("gamma", "unrelated"),
            meta("alpha-two", "second"),
            meta("alpha", "first"),
        ],
        ..CompletionData::default()
    };
    let items = generate_completions("alp", &data, &MockConfig::default(), URL, false);
    // fzf ranking prefers tighter prefix matches (`alpha`), then longer prefix (`alpha-two`), then substring (`beta`).
    assert_eq!(values(&items), ["alpha", "alpha-two", "beta"]);
}

#[test]
fn all_query_terms_must_match_case_insensitively() {
    let items = complete("help TAB clo");
    assert!(values(&items).contains(&"tab-close"));
    assert!(!values(&items).contains(&"tab-new"));
    assert!(complete("qqqqqq").is_empty());
}

// --- completion.show / min_chars / explicit trigger ---

#[test]
fn show_never_disables_completion() {
    let cfg = MockConfig::default().with("completion.show", SettingValue::String("never".to_owned()));
    assert!(generate_completions(":open", &data(), &cfg, URL, true).is_empty());
}

#[test]
fn show_auto_waits_for_input_or_tab() {
    let cfg = MockConfig::default().with("completion.show", SettingValue::String("auto".to_owned()));
    assert!(generate_completions(":", &data(), &cfg, URL, false).is_empty());
    assert!(!generate_completions(":", &data(), &cfg, URL, true).is_empty());
    assert!(!generate_completions(":zo", &data(), &cfg, URL, false).is_empty());
}

#[test]
fn show_always_is_the_default() {
    assert!(!complete(":").is_empty());
    let cfg = MockConfig::default().with("completion.show", SettingValue::String("ALWAYS".to_owned()));
    assert!(!generate_completions(":", &data(), &cfg, URL, false).is_empty());
}

#[test]
fn min_chars_applies_to_command_names_and_arguments() {
    let cfg = MockConfig::default().with("completion.min_chars", SettingValue::Int(2));
    assert!(generate_completions(":z", &data(), &cfg, URL, false).is_empty());
    assert!(!generate_completions(":zo", &data(), &cfg, URL, false).is_empty());
    assert!(generate_completions(":theme n", &data(), &cfg, URL, false).is_empty());
    assert_eq!(
        values(&generate_completions(":theme no", &data(), &cfg, URL, false)),
        ["nord"]
    );
}

#[test]
fn explicit_trigger_ignores_min_chars() {
    let cfg = MockConfig::default().with("completion.min_chars", SettingValue::Int(5));
    assert!(!generate_completions(":z", &data(), &cfg, URL, true).is_empty());
    assert_eq!(
        values(&generate_completions(":theme ", &data(), &cfg, URL, true)),
        ["fret", "gruvbox", "nord"]
    );
}

#[test]
fn negative_min_chars_is_zero() {
    let cfg = MockConfig::default().with("completion.min_chars", SettingValue::Int(-3));
    assert!(!generate_completions(":", &data(), &cfg, URL, false).is_empty());
}

#[test]
fn search_lines_have_no_completion() {
    assert!(complete("/needle").is_empty());
    assert!(complete("?needle").is_empty());
    assert!(complete(":/needle").is_empty());
}

// --- :open and friends ---

#[test]
fn open_lists_default_categories_in_fret_order() {
    for cmd in ["open", "o", "tab-new", "split", "vsplit", "OPEN"] {
        let items = complete(&format!(":{cmd} "));
        assert_eq!(
            categories(&items),
            ["Search Engines", "Quickmarks", "Bookmarks", "History", "Filesystem"],
            "{cmd}"
        );
    }
}

#[test]
fn open_items_carry_values_details_and_timestamps() {
    let items = complete(":open ");
    let engine = items.iter().find(|i| i.category == "Search Engines").unwrap();
    assert_eq!((engine.value.as_str(), engine.detail.as_str()), ("ddg", "DuckDuckGo"));
    let quickmark = items.iter().find(|i| i.category == "Quickmarks").unwrap();
    assert_eq!(
        (quickmark.value.as_str(), quickmark.detail.as_str()),
        ("gh", "https://github.com")
    );
    let bookmark = items.iter().find(|i| i.category == "Bookmarks").unwrap();
    assert_eq!(
        (bookmark.value.as_str(), bookmark.detail.as_str()),
        ("https://ladybird.org", "Ladybird")
    );
    let news = items.iter().find(|i| i.value.contains("news")).unwrap();
    assert_eq!(news.category, "History");
    assert_eq!(news.detail, "News");
    assert_eq!(news.timestamp.as_deref(), Some("2026-12-24 10:00"));
}

#[test]
fn open_filters_every_category_by_query() {
    let items = complete(":open github");
    assert_eq!(categories(&items), ["Quickmarks"]);
    let items = complete(":open lady");
    assert_eq!(values(&items), ["https://ladybird.org"]);
    // Search engines match on their URL template as well.
    assert_eq!(values(&complete(":open duckduckgo.com")), ["ddg"]);
}

#[test]
fn open_skips_flags_before_the_query() {
    assert_eq!(values(&complete(":open -t lady")), ["https://ladybird.org"]);
    assert_eq!(values(&complete(":open -t -b lady")), ["https://ladybird.org"]);
    assert_eq!(values(&complete(":tab-new -p lady")), ["https://ladybird.org"]);
}

#[test]
fn open_categories_setting_orders_and_limits_sources() {
    let cfg = MockConfig::default().with("completion.open_categories", list(&["History", "bogus", " bookmarks "]));
    let items = generate_completions(":open ", &data(), &cfg, URL, false);
    assert_eq!(categories(&items), ["History", "Bookmarks"]);
    let cfg = MockConfig::default().with("completion.open_categories", list(&[]));
    assert!(generate_completions(":open ", &data(), &cfg, URL, false).is_empty());
}

#[test]
fn web_history_exclude_hides_matching_urls() {
    let cfg = MockConfig::default()
        .with("completion.open_categories", list(&["history"]))
        .with(
            "completion.web_history.exclude",
            list(&["*://*.bank.example/*", "*://bank.example/*"]),
        );
    let items = generate_completions(":open ", &data(), &cfg, URL, false);
    assert_eq!(values(&items), ["https://news.example.com/today"]);
}

// --- Per-command argument categories ---

#[test]
fn setting_commands_complete_setting_names() {
    for cmd in [
        "set",
        "config-cycle",
        "config-unset",
        "config-dict-add",
        "config-dict-remove",
        "config-list-add",
        "config-list-remove",
    ] {
        let items = complete(&format!(":{cmd} hints"));
        assert_eq!(values(&items), ["hints.chars"], "{cmd}");
        assert_eq!(items[0].category, "Settings");
    }
}

#[test]
fn setting_items_show_description_and_current_value() {
    let items = complete(":set zoom");
    assert_eq!(items[0].detail, "Default zoom level (100%)");
    // The current value is searchable.
    assert_eq!(values(&complete(":set asdfgh")), ["hints.chars"]);
}

#[test]
fn set_skips_pattern_flag_and_its_value() {
    assert_eq!(values(&complete(":set -u *.example.com zoom")), ["zoom.default"]);
    assert_eq!(values(&complete(":set --pattern x.test hints")), ["hints.chars"]);
}

#[test]
fn theme_completes_theme_names() {
    let items = complete(":theme gr");
    assert_eq!(values(&items), ["gruvbox"]);
    assert_eq!(items[0].category, "Themes");
}

#[test]
fn tab_commands_complete_open_tabs_by_index_title_or_url() {
    for cmd in ["tab-select", "tab-focus"] {
        let items = complete(&format!(":{cmd} rust"));
        assert_eq!(values(&items), ["1"], "{cmd}");
        assert_eq!(items[0].category, "Tabs");
        assert_eq!(items[0].label, "1: Rust Docs");
        assert_eq!(items[0].detail, "https://doc.rust-lang.org");
    }
    assert_eq!(values(&complete(":tab-select github.com")), ["2"]);
    assert_eq!(values(&complete(":tab-focus 2")), ["2"]);
}

#[test]
fn tab_give_and_take_complete_other_windows_and_tabs() {
    let give = generate_completions(":tab-give ", &data(), &MockConfig::default(), URL, true);
    assert_eq!(values(&give), ["2"]);
    assert_eq!(give[0].category, "Windows");
    assert_eq!(give[0].label, "Window 2: Inbox");
    assert_eq!(give[0].detail, "2 tabs");
    assert_eq!(values(&complete(":tab-give inbox")), ["2"]);

    let take = generate_completions(":tab-take ", &data(), &MockConfig::default(), URL, true);
    assert_eq!(values(&take), ["2/1", "2/2"]);
    assert_eq!(take[0].category, "Other Windows");
    assert_eq!(take[0].label, "2/1: Inbox");
    assert_eq!(values(&complete(":tab-take cal")), ["2/2"]);
    assert_eq!(values(&complete(":tab-take 2/1")), ["2/1"]);
}

#[test]
fn quickmark_commands_complete_quickmark_names() {
    for cmd in ["quickmark-load", "quickmark-del"] {
        let items = complete(&format!(":{cmd} g"));
        assert_eq!(values(&items), ["gh"], "{cmd}");
        assert_eq!(items[0].category, "Quickmarks");
    }
    assert_eq!(values(&complete(":quickmark-load -t gh")), ["gh"]);
}

#[test]
fn open_completion_hides_default_search_engine() {
    let mut data = data();
    data.search_engines.push(SearchEngineEntry {
        shortcut: "DEFAULT".to_owned(),
        name: "Default".to_owned(),
        url_template: "https://example.com/?q={}".to_owned(),
    });
    let cfg = MockConfig::default();
    let items = generate_completions(":open ", &data, &cfg, URL, true);
    assert!(!items.iter().any(|item| item.label.eq_ignore_ascii_case("DEFAULT")));
}

#[test]
fn bookmark_commands_complete_bookmarks_by_url_or_title() {
    for cmd in ["bookmark-load", "bookmark-del"] {
        let items = complete(&format!(":{cmd} ladybird"));
        assert_eq!(values(&items), ["https://ladybird.org"], "{cmd}");
        assert_eq!(items[0].category, "Bookmarks");
    }
}

#[test]
fn session_commands_complete_session_names() {
    for cmd in ["session-load", "session-save", "session-delete"] {
        let items = complete(&format!(":{cmd} w"));
        assert_eq!(values(&items), ["work", "weekend"], "{cmd}");
        assert_eq!(items[0].category, "Sessions");
    }
    assert_eq!(values(&complete(":session-load wee")), ["weekend"]);
}

#[test]
fn help_completes_command_names() {
    let items = complete(":help zoom-");
    assert_eq!(values(&items), ["zoom-in", "zoom-out"]);
    assert_eq!(items[0].category, "Commands");
}

#[test]
fn bind_and_unbind_complete_modes() {
    let items = complete(":bind ");
    assert_eq!(items.len(), Mode::ALL.len());
    assert!(items.iter().all(|i| i.category == "Modes"));
    // Fuzzy matching hits `caret` first, then `record_macro` (contains c...a...r).
    let car_items = complete(":unbind car");
    let car = values(&car_items);
    assert_eq!(car.first().copied(), Some("caret"));
    assert!(car.contains(&"record_macro"));
    let insert = &complete(":bind ins")[0];
    assert_eq!((insert.value.as_str(), insert.detail.as_str()), ("insert", "INSERT"));
}

#[test]
fn commands_without_argument_completion_return_nothing() {
    assert!(complete(":reload ").is_empty());
    assert!(complete(":unknown-cmd x").is_empty());
}

#[test]
fn lua_items_are_appended_and_filtered() {
    let mut data = data();
    data.lua_items = vec![
        CompletionItem {
            category: "Lua".to_owned(),
            label: "alpha".to_owned(),
            detail: "first".to_owned(),
            value: "alpha".to_owned(),
            ..CompletionItem::default()
        },
        CompletionItem {
            category: "Lua".to_owned(),
            label: "beta".to_owned(),
            detail: "second".to_owned(),
            value: "beta".to_owned(),
            ..CompletionItem::default()
        },
    ];
    let cfg = MockConfig::default();
    assert_eq!(
        values(&generate_completions(":greet ", &data, &cfg, URL, false)),
        ["alpha", "beta"]
    );
    assert_eq!(
        values(&generate_completions(":greet sec", &data, &cfg, URL, false)),
        ["beta"]
    );
    // Lua items follow built-in categories.
    let items = generate_completions(":theme a", &data, &cfg, URL, false);
    assert_eq!(categories(&items), ["Lua"]);
}

// --- Completion selection (completion-item-focus) ---

#[test]
fn focus_next_and_prev_wrap_around() {
    let mut state = CompletionState::default();
    state.set_items(vec![item("a"), item("b"), item("c")]);
    assert_eq!(state.focus_next(false, false).map(|i| i.value.as_str()), Some("a"));
    assert_eq!(state.focus_next(false, false).map(|i| i.value.as_str()), Some("b"));
    assert_eq!(state.focus_next(false, false).map(|i| i.value.as_str()), Some("c"));
    assert_eq!(state.focus_next(false, false).map(|i| i.value.as_str()), Some("a"));
    assert_eq!(state.focus_prev(false, false).map(|i| i.value.as_str()), Some("c"));
    assert_eq!(state.selected, Some(2));
}

#[test]
fn focus_prev_from_nothing_selects_last() {
    let mut state = CompletionState::default();
    state.set_items(vec![item("a"), item("b")]);
    assert_eq!(state.focus_prev(false, false).map(|i| i.value.as_str()), Some("b"));
}

#[test]
fn focus_on_empty_list_clears_selection() {
    let mut state = CompletionState {
        items: Vec::new(),
        selected: Some(3),
    };
    assert!(state.focus_next(true, false).is_none());
    assert_eq!(state.selected, None);
    assert!(state.focus_prev(true, false).is_none());
}

#[test]
fn set_items_resets_selection() {
    let mut state = CompletionState::default();
    state.set_items(vec![item("a")]);
    state.focus_next(false, false);
    state.set_items(vec![item("b")]);
    assert_eq!(state.selected, None);
}

#[test]
fn single_select_marking_follows_focus() {
    let mut state = CompletionState::default();
    state.set_items(vec![item("a"), item("b")]);
    state.focus_next(true, false);
    state.focus_next(true, false);
    assert_eq!(
        values(&state.marked_items().into_iter().cloned().collect::<Vec<_>>()),
        ["b"]
    );
    // Without mark, focus moves but the mark stays.
    state.focus_next(false, false);
    assert_eq!(state.selected, Some(0));
    assert_eq!(state.marked_items().len(), 1);
    assert_eq!(state.marked_items()[0].value, "b");
}

#[test]
fn multi_select_marking_accumulates_and_toggles() {
    let mut state = CompletionState::default();
    state.set_items(vec![item("a"), item("b"), item("c")]);
    state.focus_next(true, true);
    state.focus_next(true, true);
    assert_eq!(state.marked_items().len(), 2);
    state.toggle_mark(true);
    assert_eq!(state.marked_items().len(), 1);
    assert_eq!(state.marked_items()[0].value, "a");
    state.toggle_mark(true);
    assert_eq!(state.marked_items().len(), 2);
}

#[test]
fn toggle_mark_in_single_select_marks_only_the_focused_item() {
    let mut state = CompletionState::default();
    state.set_items(vec![item("a"), item("b")]);
    state.toggle_mark(false);
    assert!(state.marked_items().is_empty(), "nothing focused");
    state.focus_next(true, true);
    state.focus_next(false, false);
    state.toggle_mark(false);
    assert_eq!(state.marked_items().len(), 1);
    assert_eq!(state.marked_items()[0].value, "b");
}

#[test]
fn quick_accepts_the_only_item_by_default() {
    let mut state = CompletionState::default();
    let cfg = MockConfig::default();
    state.set_items(vec![item("only")]);
    assert_eq!(state.quick_accept_value(&cfg, URL), Some("only"));
    state.set_items(vec![item("a"), item("b")]);
    assert_eq!(state.quick_accept_value(&cfg, URL), None);
    state.set_items(Vec::new());
    assert_eq!(state.quick_accept_value(&cfg, URL), None);
}

#[test]
fn quick_disabled_never_accepts() {
    let mut state = CompletionState::default();
    let cfg = MockConfig::default().with("completion.quick", SettingValue::Bool(false));
    state.set_items(vec![item("only")]);
    assert_eq!(state.quick_accept_value(&cfg, URL), None);
}

// --- Command history ---

#[test]
fn history_max_items_from_config() {
    assert_eq!(CommandHistory::max_items_from_config(&MockConfig::default(), URL), 1000);
    let cfg = MockConfig::default().with("completion.cmd_history_max_items", SettingValue::Int(5));
    assert_eq!(CommandHistory::max_items_from_config(&cfg, URL), 5);
    let cfg = MockConfig::default().with("completion.cmd_history_max_items", SettingValue::Int(-1));
    assert_eq!(CommandHistory::max_items_from_config(&cfg, URL), 0);
}

#[test]
fn history_skips_blank_and_repeated_entries() {
    let mut hist = CommandHistory::new();
    hist.push("open a", 10);
    hist.push("open a", 10);
    hist.push("   ", 10);
    hist.push("", 10);
    hist.push("open b", 10);
    hist.push("open a", 10);
    assert_eq!(hist.entries(), ["open a", "open b", "open a"]);
    assert_eq!(hist.len(), 3);
    assert!(!hist.is_empty());
}

#[test]
fn history_with_zero_max_items_records_nothing() {
    let mut hist = CommandHistory::new();
    hist.push("open a", 0);
    assert!(hist.is_empty());
}

#[test]
fn history_drops_oldest_beyond_max_items() {
    let mut hist = CommandHistory::new();
    for n in 0..5 {
        hist.push(format!("cmd {n}"), 3);
    }
    assert_eq!(hist.entries(), ["cmd 2", "cmd 3", "cmd 4"]);
}

#[test]
fn history_prev_and_next_walk_entries_and_restore_input() {
    let mut hist = CommandHistory::new();
    for entry in ["one", "two", "three"] {
        hist.push(entry, 10);
    }
    assert_eq!(hist.prev(""), Some("three"));
    assert_eq!(hist.prev("ignored"), Some("two"));
    assert_eq!(hist.prev(""), Some("one"));
    assert_eq!(hist.prev(""), None, "stops at the oldest");
    assert_eq!(hist.next(), Some("two"));
    assert_eq!(hist.next(), Some("three"));
    assert_eq!(hist.next(), Some(""), "past the newest returns the typed text");
    assert_eq!(hist.next(), None);
}

#[test]
fn history_prev_filters_by_typed_prefix() {
    let mut hist = CommandHistory::new();
    for entry in ["open a", "set x 1", "open b", "set y 2"] {
        hist.push(entry, 10);
    }
    assert_eq!(hist.prev("open"), Some("open b"));
    assert_eq!(
        hist.prev("open b"),
        Some("open a"),
        "the first typed text stays the filter"
    );
    assert_eq!(hist.next(), Some("open b"));
    assert_eq!(hist.next(), Some("open"));
}

#[test]
fn history_push_and_reset_clear_navigation() {
    let mut hist = CommandHistory::new();
    hist.push("open a", 10);
    hist.push("set x", 10);
    assert_eq!(hist.prev("open"), Some("open a"));
    hist.reset_navigation();
    assert_eq!(hist.prev(""), Some("set x"));
    hist.push("reload", 10);
    assert_eq!(hist.prev(""), Some("reload"));
}

#[test]
fn history_on_empty_list_returns_nothing() {
    let mut hist = CommandHistory::new();
    assert_eq!(hist.prev(""), None);
    assert_eq!(hist.next(), None);
    assert_eq!(hist.reverse_search("x", None), None);
}

#[test]
fn history_reverse_search_is_case_insensitive_and_steps_back() {
    let mut hist = CommandHistory::new();
    for entry in ["open GitHub", "set x", "open gitlab"] {
        hist.push(entry, 10);
    }
    assert_eq!(hist.reverse_search("GIT", None), Some((2, "open gitlab")));
    assert_eq!(hist.reverse_search("git", Some(2)), Some((0, "open GitHub")));
    assert_eq!(hist.reverse_search("git", Some(0)), None);
    assert_eq!(hist.reverse_search("", None), Some((2, "open gitlab")));
    assert_eq!(hist.reverse_search("git", Some(99)), Some((2, "open gitlab")));
    assert_eq!(hist.reverse_search("nothing", None), None);
}
