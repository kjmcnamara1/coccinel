/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Search state: direction, `search.ignore_case`, `search.incremental`, `search.wrap`, and `n`/`N`.

use std::collections::HashMap;

use super::*;
use crate::contract::{ResolvedTheme, SettingValue};

const URL: &str = "https://example.com/";

#[derive(Default)]
struct Cfg {
    global: HashMap<String, SettingValue>,
    scoped: HashMap<(String, String), SettingValue>,
}

impl Cfg {
    fn with(mut self, name: &str, value: SettingValue) -> Self {
        self.global.insert(name.to_owned(), value);
        self
    }

    fn with_for(mut self, url: &str, name: &str, value: SettingValue) -> Self {
        self.scoped.insert((url.to_owned(), name.to_owned()), value);
        self
    }
}

impl ConfigAccess for Cfg {
    fn get(&self, name: &str) -> Option<SettingValue> {
        self.global.get(name).cloned()
    }

    fn get_for_url(&self, name: &str, url: &str) -> Option<SettingValue> {
        self.scoped
            .get(&(url.to_owned(), name.to_owned()))
            .cloned()
            .or_else(|| self.get(name))
    }

    fn set(&mut self, name: &str, value: SettingValue, _pattern: Option<&str>) -> anyhow::Result<()> {
        self.global.insert(name.to_owned(), value);
        Ok(())
    }

    fn theme(&self) -> ResolvedTheme {
        ResolvedTheme::default()
    }
}

#[test]
fn defaults_are_smart_case_incremental_and_wrapping() {
    let cfg = Cfg::default();
    assert_eq!(SearchState::ignore_case_mode(&cfg, URL), IgnoreCaseMode::Smart);
    assert!(SearchState::is_incremental(&cfg, URL));
    assert!(SearchState::should_wrap(&cfg, URL));
    assert_eq!(SearchDirection::default(), SearchDirection::Forward);
    let state = SearchState::new();
    assert_eq!(state.last_pattern(), None);
    assert_eq!(state.last_direction(), SearchDirection::Forward);
}

#[test]
fn direction_opposite_round_trips() {
    assert_eq!(SearchDirection::Forward.opposite(), SearchDirection::Backward);
    assert_eq!(SearchDirection::Backward.opposite(), SearchDirection::Forward);
    assert_eq!(SearchDirection::Forward.opposite().opposite(), SearchDirection::Forward);
}

#[test]
fn ignore_case_values_parse_case_insensitively() {
    for (value, mode) in [
        ("smart", IgnoreCaseMode::Smart),
        ("SMART", IgnoreCaseMode::Smart),
        ("always", IgnoreCaseMode::Always),
        (" Always ", IgnoreCaseMode::Always),
        ("never", IgnoreCaseMode::Never),
        ("Never", IgnoreCaseMode::Never),
        ("true", IgnoreCaseMode::Always),
        ("false", IgnoreCaseMode::Never),
        ("bogus", IgnoreCaseMode::Smart),
        ("", IgnoreCaseMode::Smart),
    ] {
        assert_eq!(IgnoreCaseMode::from_config(value), mode, "value {value:?}");
    }
}

#[test]
fn ignore_case_setting_accepts_strings_and_booleans() {
    let cfg = Cfg::default().with("search.ignore_case", SettingValue::String("never".to_owned()));
    assert_eq!(SearchState::ignore_case_mode(&cfg, URL), IgnoreCaseMode::Never);
    let cfg = Cfg::default().with("search.ignore_case", SettingValue::Bool(true));
    assert_eq!(SearchState::ignore_case_mode(&cfg, URL), IgnoreCaseMode::Always);
    let cfg = Cfg::default().with("search.ignore_case", SettingValue::Bool(false));
    assert_eq!(SearchState::ignore_case_mode(&cfg, URL), IgnoreCaseMode::Never);
    // A wrong type falls back to smart.
    let cfg = Cfg::default().with("search.ignore_case", SettingValue::Int(1));
    assert_eq!(SearchState::ignore_case_mode(&cfg, URL), IgnoreCaseMode::Smart);
}

#[test]
fn smart_case_is_sensitive_only_with_an_uppercase_letter() {
    let smart = IgnoreCaseMode::Smart;
    assert!(!SearchState::is_case_sensitive("hello", smart));
    assert!(!SearchState::is_case_sensitive("hello 123 !?", smart));
    assert!(!SearchState::is_case_sensitive("", smart));
    assert!(SearchState::is_case_sensitive("Hello", smart));
    assert!(SearchState::is_case_sensitive("helLo", smart));
    // Non-ASCII uppercase counts too.
    assert!(SearchState::is_case_sensitive("Évian", smart));
    assert!(!SearchState::is_case_sensitive("évian", smart));
}

#[test]
fn always_and_never_ignore_the_pattern_case() {
    for pattern in ["hello", "Hello", "HELLO", ""] {
        assert!(!SearchState::is_case_sensitive(pattern, IgnoreCaseMode::Always));
        assert!(SearchState::is_case_sensitive(pattern, IgnoreCaseMode::Never));
    }
}

#[test]
fn start_builds_query_with_current_settings() {
    let cfg = Cfg::default()
        .with("search.wrap", SettingValue::Bool(false))
        .with("search.incremental", SettingValue::Bool(true));
    let mut state = SearchState::new();
    assert_eq!(
        state.start("Needle", SearchDirection::Backward, &cfg, URL),
        SearchQuery {
            pattern: "Needle".to_owned(),
            direction: SearchDirection::Backward,
            case_sensitive: true,
            wrap: false,
            incremental: true,
        }
    );
    assert_eq!(state.last_pattern(), Some("Needle"));
    assert_eq!(state.last_direction(), SearchDirection::Backward);
}

#[test]
fn empty_search_does_not_replace_the_last_pattern() {
    let cfg = Cfg::default();
    let mut state = SearchState::new();
    state.start("first", SearchDirection::Backward, &cfg, URL);
    let empty = state.start("", SearchDirection::Forward, &cfg, URL);
    assert_eq!(empty.pattern, "");
    assert_eq!(state.last_pattern(), Some("first"));
    assert_eq!(state.last_direction(), SearchDirection::Backward);
}

#[test]
fn next_and_prev_without_a_search_return_none() {
    let cfg = Cfg::default();
    let state = SearchState::new();
    assert_eq!(state.next(&cfg, URL), None);
    assert_eq!(state.prev(&cfg, URL), None);
}

#[test]
fn forward_search_next_is_forward_and_prev_is_backward() {
    let cfg = Cfg::default();
    let mut state = SearchState::new();
    state.start("x", SearchDirection::Forward, &cfg, URL);
    assert_eq!(state.next(&cfg, URL).unwrap().direction, SearchDirection::Forward);
    assert_eq!(state.prev(&cfg, URL).unwrap().direction, SearchDirection::Backward);
    // Repeating does not change the stored direction.
    assert_eq!(state.last_direction(), SearchDirection::Forward);
    assert_eq!(state.next(&cfg, URL).unwrap().pattern, "x");
}

#[test]
fn repeat_uses_settings_at_repeat_time() {
    let mut state = SearchState::new();
    state.start("abc", SearchDirection::Forward, &Cfg::default(), URL);
    let cfg = Cfg::default()
        .with("search.wrap", SettingValue::Bool(false))
        .with("search.incremental", SettingValue::Bool(false))
        .with("search.ignore_case", SettingValue::String("never".to_owned()));
    let query = state.next(&cfg, URL).unwrap();
    assert!(!query.wrap);
    assert!(!query.incremental);
    assert!(query.case_sensitive);
}

#[test]
fn incremental_preview_does_not_change_state() {
    let cfg = Cfg::default();
    let mut state = SearchState::new();
    state.start("committed", SearchDirection::Forward, &cfg, URL);
    let preview = state
        .incremental_preview("Typ", SearchDirection::Backward, &cfg, URL)
        .unwrap();
    assert_eq!(
        preview,
        SearchQuery {
            pattern: "Typ".to_owned(),
            direction: SearchDirection::Backward,
            case_sensitive: true,
            wrap: true,
            incremental: true,
        }
    );
    assert_eq!(state.last_pattern(), Some("committed"));
    assert_eq!(state.last_direction(), SearchDirection::Forward);
}

#[test]
fn incremental_preview_is_none_for_empty_pattern_or_when_disabled() {
    let state = SearchState::new();
    assert_eq!(
        state.incremental_preview("", SearchDirection::Forward, &Cfg::default(), URL),
        None
    );
    let off = Cfg::default().with("search.incremental", SettingValue::Bool(false));
    assert_eq!(
        state.incremental_preview("a", SearchDirection::Forward, &off, URL),
        None
    );
}

#[test]
fn clear_forgets_pattern_and_resets_direction() {
    let cfg = Cfg::default();
    let mut state = SearchState::new();
    state.start("x", SearchDirection::Backward, &cfg, URL);
    state.clear();
    assert_eq!(state.last_pattern(), None);
    assert_eq!(state.last_direction(), SearchDirection::Forward);
    assert_eq!(state.next(&cfg, URL), None);
}

#[test]
fn settings_honor_url_scoped_overrides() {
    let site = "https://site.test/";
    let cfg = Cfg::default()
        .with_for(site, "search.wrap", SettingValue::Bool(false))
        .with_for(site, "search.incremental", SettingValue::Bool(false))
        .with_for(site, "search.ignore_case", SettingValue::String("always".to_owned()));
    assert!(!SearchState::should_wrap(&cfg, site));
    assert!(!SearchState::is_incremental(&cfg, site));
    assert_eq!(SearchState::ignore_case_mode(&cfg, site), IgnoreCaseMode::Always);
    assert!(SearchState::should_wrap(&cfg, URL));
    assert!(SearchState::is_incremental(&cfg, URL));
    assert_eq!(SearchState::ignore_case_mode(&cfg, URL), IgnoreCaseMode::Smart);
}

#[test]
fn non_boolean_wrap_and_incremental_fall_back_to_true() {
    let cfg = Cfg::default()
        .with("search.wrap", SettingValue::String("no".to_owned()))
        .with("search.incremental", SettingValue::Int(0));
    assert!(SearchState::should_wrap(&cfg, URL));
    assert!(SearchState::is_incremental(&cfg, URL));
}
