/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! In-page search direction, smart-case rules, incremental preview, and wrap configuration.

use crate::contract::ConfigAccess;

/// Direction for find-in-page operations (`/` forward, `?` backward).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SearchDirection {
    #[default]
    Forward,
    Backward,
}

impl SearchDirection {
    pub fn opposite(self) -> Self {
        match self {
            Self::Forward => Self::Backward,
            Self::Backward => Self::Forward,
        }
    }
}

/// Strategy matching Riptide's `search.ignore_case` setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IgnoreCaseMode {
    #[default]
    Smart,
    Always,
    Never,
}

impl IgnoreCaseMode {
    pub fn from_config(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "always" | "true" => Self::Always,
            "never" | "false" => Self::Never,
            _ => Self::Smart,
        }
    }
}

/// Resolved search request emitted to the page bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchQuery {
    pub pattern: String,
    pub direction: SearchDirection,
    pub case_sensitive: bool,
    pub wrap: bool,
    pub incremental: bool,
}

/// Persistent find-in-page state tracking last query and direction for `n`/`N`.
#[derive(Clone, Debug, Default)]
pub struct SearchState {
    last_pattern: Option<String>,
    last_direction: SearchDirection,
}

impl SearchState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ignore_case_mode(config: &dyn ConfigAccess, url: &str) -> IgnoreCaseMode {
        config
            .get_for_url("search.ignore_case", url)
            .or_else(|| config.get("search.ignore_case"))
            .and_then(|value| match value {
                crate::contract::SettingValue::String(s) => Some(IgnoreCaseMode::from_config(&s)),
                crate::contract::SettingValue::Bool(true) => Some(IgnoreCaseMode::Always),
                crate::contract::SettingValue::Bool(false) => Some(IgnoreCaseMode::Never),
                _ => None,
            })
            .unwrap_or(IgnoreCaseMode::Smart)
    }

    pub fn is_incremental(config: &dyn ConfigAccess, url: &str) -> bool {
        config
            .get_for_url("search.incremental", url)
            .or_else(|| config.get("search.incremental"))
            .and_then(|value| value.as_bool())
            .unwrap_or(true)
    }

    pub fn should_wrap(config: &dyn ConfigAccess, url: &str) -> bool {
        config
            .get_for_url("search.wrap", url)
            .or_else(|| config.get("search.wrap"))
            .and_then(|value| value.as_bool())
            .unwrap_or(true)
    }

    pub fn is_case_sensitive(pattern: &str, mode: IgnoreCaseMode) -> bool {
        match mode {
            IgnoreCaseMode::Always => false,
            IgnoreCaseMode::Never => true,
            IgnoreCaseMode::Smart => pattern.chars().any(char::is_uppercase),
        }
    }

    /// Commits a search query and records it as the active pattern for `n`/`N`.
    pub fn start(
        &mut self,
        pattern: impl Into<String>,
        direction: SearchDirection,
        config: &dyn ConfigAccess,
        url: &str,
    ) -> SearchQuery {
        let pattern = pattern.into();
        let mode = Self::ignore_case_mode(config, url);
        let query = SearchQuery {
            case_sensitive: Self::is_case_sensitive(&pattern, mode),
            wrap: Self::should_wrap(config, url),
            incremental: Self::is_incremental(config, url),
            pattern: pattern.clone(),
            direction,
        };
        if !pattern.is_empty() {
            self.last_pattern = Some(pattern);
            self.last_direction = direction;
        }
        query
    }

    /// Returns a live incremental search query when `search.incremental` is enabled.
    pub fn incremental_preview(
        &self,
        pattern: &str,
        direction: SearchDirection,
        config: &dyn ConfigAccess,
        url: &str,
    ) -> Option<SearchQuery> {
        if !Self::is_incremental(config, url) || pattern.is_empty() {
            return None;
        }
        let mode = Self::ignore_case_mode(config, url);
        Some(SearchQuery {
            pattern: pattern.to_owned(),
            direction,
            case_sensitive: Self::is_case_sensitive(pattern, mode),
            wrap: Self::should_wrap(config, url),
            incremental: true,
        })
    }

    /// Repeats the last search in its original direction (`n`).
    pub fn next(&self, config: &dyn ConfigAccess, url: &str) -> Option<SearchQuery> {
        self.repeat_in(self.last_direction, config, url)
    }

    /// Repeats the last search in the opposite direction (`N`).
    pub fn prev(&self, config: &dyn ConfigAccess, url: &str) -> Option<SearchQuery> {
        self.repeat_in(self.last_direction.opposite(), config, url)
    }

    fn repeat_in(&self, direction: SearchDirection, config: &dyn ConfigAccess, url: &str) -> Option<SearchQuery> {
        let pattern = self.last_pattern.clone()?;
        let mode = Self::ignore_case_mode(config, url);
        Some(SearchQuery {
            case_sensitive: Self::is_case_sensitive(&pattern, mode),
            wrap: Self::should_wrap(config, url),
            incremental: Self::is_incremental(config, url),
            pattern,
            direction,
        })
    }

    pub fn clear(&mut self) {
        self.last_pattern = None;
        self.last_direction = SearchDirection::Forward;
    }

    pub fn last_pattern(&self) -> Option<&str> {
        self.last_pattern.as_deref()
    }

    pub fn last_direction(&self) -> SearchDirection {
        self.last_direction
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::contract::{ResolvedTheme, SettingValue};

    use super::*;

    #[derive(Default)]
    struct MockConfig(HashMap<String, SettingValue>);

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

    #[test]
    fn smart_always_and_never_case_modes() {
        let mut cfg = MockConfig::default();
        let mut search = SearchState::new();
        let url = "https://example.com";

        let lower = search.start("hello", SearchDirection::Forward, &cfg, url);
        assert!(!lower.case_sensitive);
        let upper = search.start("Hello", SearchDirection::Forward, &cfg, url);
        assert!(upper.case_sensitive);

        cfg.0.insert(
            "search.ignore_case".to_owned(),
            SettingValue::String("always".to_owned()),
        );
        assert!(!search.next(&cfg, url).unwrap().case_sensitive);

        cfg.0.insert(
            "search.ignore_case".to_owned(),
            SettingValue::String("never".to_owned()),
        );
        assert!(
            search
                .start("hello", SearchDirection::Forward, &cfg, url)
                .case_sensitive
        );
    }

    #[test]
    fn next_prev_respect_original_direction_and_flags() {
        let mut cfg = MockConfig::default();
        cfg.0.insert("search.wrap".to_owned(), SettingValue::Bool(false));
        cfg.0.insert("search.incremental".to_owned(), SettingValue::Bool(false));

        let mut search = SearchState::new();
        let url = "https://example.com";
        assert!(
            search
                .incremental_preview("foo", SearchDirection::Forward, &cfg, url)
                .is_none()
        );

        let q = search.start("needle", SearchDirection::Backward, &cfg, url);
        assert_eq!(q.direction, SearchDirection::Backward);
        assert!(!q.wrap);
        assert_eq!(search.next(&cfg, url).unwrap().direction, SearchDirection::Backward);
        assert_eq!(search.prev(&cfg, url).unwrap().direction, SearchDirection::Forward);
    }
}

#[cfg(test)]
mod search_tests;
