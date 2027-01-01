/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Categorized completion engine and prefix-filtered command history ring buffer.

use crate::contract::{CompletionItem, ConfigAccess, Mode};
use crate::modal::commands::CommandMeta;
use crate::modal::keymap::glob_matches;

const DEFAULT_OPEN_CATEGORIES: [&str; 5] = ["searchengines", "quickmarks", "bookmarks", "history", "filesystem"];
const DEFAULT_CMD_HISTORY_MAX_ITEMS: usize = 1000;

/// Setting descriptor supplied to completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingEntry {
    pub name: String,
    pub value: String,
    pub desc: String,
}

/// Open tab descriptor supplied to completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabEntry {
    pub index: usize,
    pub title: String,
    pub url: String,
}

/// Open window descriptor supplied to completion (for `:tab-give`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowEntry {
    pub id: u64,
    pub tab_count: usize,
    pub active_title: String,
    pub is_private: bool,
}

/// Tab belonging to another open window supplied to completion (for `:tab-take`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherWindowTabEntry {
    pub window_id: u64,
    pub tab_index: usize,
    pub title: String,
    pub url: String,
}

/// Web history descriptor supplied to completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub timestamp: Option<String>,
}

/// Bookmark descriptor supplied to completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkEntry {
    pub url: String,
    pub title: String,
}

/// Quickmark descriptor supplied to completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickmarkEntry {
    pub name: String,
    pub url: String,
}

/// Search engine descriptor supplied to completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEngineEntry {
    pub shortcut: String,
    pub name: String,
    pub url_template: String,
}

/// Snapshot of browser data consumed by the completion engine.
#[derive(Clone, Debug, Default)]
pub struct CompletionData {
    pub commands: Vec<CommandMeta>,
    pub settings: Vec<SettingEntry>,
    pub themes: Vec<String>,
    pub tabs: Vec<TabEntry>,
    pub other_windows: Vec<WindowEntry>,
    pub other_window_tabs: Vec<OtherWindowTabEntry>,
    pub search_engines: Vec<SearchEngineEntry>,
    pub quickmarks: Vec<QuickmarkEntry>,
    pub bookmarks: Vec<BookmarkEntry>,
    pub history: Vec<HistoryEntry>,
    pub sessions: Vec<String>,
    pub filesystem: Vec<String>,
    pub lua_items: Vec<CompletionItem>,
}

/// Scores a fuzzy subsequence match of lowercase `pattern` inside `text` (fzf-style).
///
/// Prefers prefix matches, contiguous runs, word-boundary hits, and tighter spans. Returns `None` if not all
/// characters of `pattern` appear in order inside `text`.
pub fn fzf_score(pattern: &str, text: &str) -> Option<i32> {
    if pattern.is_empty() {
        return Some(0);
    }
    let pat: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let raw: Vec<char> = text.chars().collect();
    let lower: Vec<char> = raw.iter().map(|c| c.to_ascii_lowercase()).collect();

    let is_boundary = |idx: usize| {
        if idx == 0 {
            return true;
        }
        let prev = raw[idx - 1];
        let cur = raw[idx];
        matches!(prev, ' ' | '\t' | '/' | '\\' | '-' | '_' | '.' | ':' | '?' | '&' | '=' | '#')
            || (prev.is_ascii_lowercase() && cur.is_ascii_uppercase())
    };

    let lower_str: String = lower.iter().collect();
    let pat_str: String = pat.iter().collect();
    let mut best_bonus = 0;
    if lower_str.starts_with(&pat_str) {
        best_bonus = 30;
    } else if lower_str.contains(&pat_str) {
        best_bonus = 20;
    }

    // Greedy left-to-right pass preferring word-boundary matches when available.
    let mut score = best_bonus;
    let mut p = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut t = 0usize;
    while p < pat.len() && t < lower.len() {
        if lower[t] == pat[p] {
            // If this is not already at a boundary or consecutive run, look ahead for a boundary match that still fits.
            let mut chosen = t;
            if !is_boundary(t) && prev_match.is_none_or(|pm| t != pm + 1) {
                let mut probe = t + 1;
                while probe < lower.len() {
                    if lower[probe] == pat[p] && is_boundary(probe) {
                        // Confirm the remaining pattern still matches after `probe`.
                        let mut rem_p = p + 1;
                        let mut rem_t = probe + 1;
                        while rem_p < pat.len() && rem_t < lower.len() {
                            if lower[rem_t] == pat[rem_p] {
                                rem_p += 1;
                            }
                            rem_t += 1;
                        }
                        if rem_p == pat.len() {
                            chosen = probe;
                            break;
                        }
                    }
                    probe += 1;
                }
            }
            if chosen == 0 {
                score += 14;
            }
            if is_boundary(chosen) {
                score += 10;
            }
            if let Some(pm) = prev_match {
                if chosen == pm + 1 {
                    score += 12;
                } else {
                    score -= (chosen - pm - 1).min(20) as i32;
                }
            }
            score += 4;
            prev_match = Some(chosen);
            p += 1;
            t = chosen + 1;
        } else {
            t += 1;
        }
    }
    if p != pat.len() {
        return None;
    }
    // Slight preference for shorter/tighter candidates on ties.
    score -= (raw.len().min(120) / 8) as i32;
    Some(score)
}

fn matches_terms(query_terms: &[String], fields: &[&str]) -> Option<i32> {
    if query_terms.is_empty() {
        return Some(0);
    }
    let mut total = 0i32;
    for term in query_terms {
        let mut best: Option<i32> = None;
        for (field_idx, field) in fields.iter().enumerate() {
            if let Some(mut s) = fzf_score(term, field) {
                // Slightly prefer matching the primary field (label/url/name) over secondary details.
                if field_idx == 0 {
                    s += 6;
                }
                best = Some(best.map_or(s, |cur| cur.max(s)));
            }
        }
        total += best?;
    }
    Some(total)
}

fn rank_push(out: &mut Vec<(i32, CompletionItem)>, query_terms: &[String], fields: &[&str], item: CompletionItem) {
    if let Some(score) = matches_terms(query_terms, fields) {
        out.push((score, item));
    }
}

fn finalize_ranked(mut items: Vec<(i32, CompletionItem)>) -> Vec<CompletionItem> {
    items.sort_by(|(a, _), (b, _)| b.cmp(a));
    items.into_iter().map(|(_, item)| item).collect()
}

fn query_terms_from(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(|s| s.to_ascii_lowercase()).collect()
}

fn skip_leading_flags(rest: &str) -> &str {
    let mut current = rest;
    loop {
        let trimmed = current.trim_start();
        if !trimmed.starts_with('-') {
            return trimmed;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let flag = parts.next().unwrap_or("");
        let after = parts.next().unwrap_or("");
        if flag == "-u" || flag == "--mode" || flag == "--pattern" {
            let after_val = after.trim_start();
            let mut val_parts = after_val.splitn(2, char::is_whitespace);
            val_parts.next();
            current = val_parts.next().unwrap_or("");
        } else {
            current = after;
        }
    }
}

/// Generates categorized completion items obeying Fret completion settings.
pub fn generate_completions(
    input: &str,
    data: &CompletionData,
    config: &dyn ConfigAccess,
    url: &str,
    explicit_trigger: bool,
) -> Vec<CompletionItem> {
    let show = config
        .get_for_url("completion.show", url)
        .or_else(|| config.get("completion.show"))
        .and_then(|v| v.as_str().map(str::to_ascii_lowercase))
        .unwrap_or_else(|| "always".to_owned());
    match show.as_str() {
        "never" => return Vec::new(),
        "auto" if !explicit_trigger && input.trim_start_matches(':').is_empty() => return Vec::new(),
        _ => {}
    }

    let trimmed = input.strip_prefix(':').unwrap_or(input);
    if trimmed.starts_with('/') || trimmed.starts_with('?') {
        return Vec::new();
    }

    let min_chars = config
        .get_for_url("completion.min_chars", url)
        .or_else(|| config.get("completion.min_chars"))
        .and_then(|v| v.as_int())
        .unwrap_or(0)
        .max(0) as usize;

    let Some((raw_cmd, raw_rest)) = trimmed.split_once(char::is_whitespace) else {
        let query = trimmed.trim();
        if !explicit_trigger && query.chars().count() < min_chars {
            return Vec::new();
        }
        return complete_commands(query, data);
    };

    let cmd = raw_cmd.to_ascii_lowercase();
    let arg_query = skip_leading_flags(raw_rest).trim();
    if !explicit_trigger && arg_query.chars().count() < min_chars {
        return Vec::new();
    }

    let mut out = match cmd.as_str() {
        "open" | "o" | "tab-new" | "split" | "vsplit" => complete_open(arg_query, data, config, url),
        "set" | "config-cycle" | "config-unset" | "config-dict-add" | "config-dict-remove" | "config-list-add"
        | "config-list-remove" => complete_settings(arg_query, data),
        "theme" => complete_themes(arg_query, data),
        "tab-select" | "tab-focus" => complete_tabs(arg_query, data),
        "tab-give" => complete_windows(arg_query, data),
        "tab-take" => complete_other_window_tabs(arg_query, data),
        "quickmark-load" | "quickmark-del" => complete_quickmarks(arg_query, data),
        "bookmark-load" | "bookmark-del" => complete_bookmarks(arg_query, data),
        "session-load" | "session-save" | "session-delete" => complete_sessions(arg_query, data),
        "help" => complete_commands(arg_query, data),
        "bind" | "unbind" => complete_modes(arg_query),
        _ => Vec::new(),
    };

    let terms = query_terms_from(arg_query);
    for item in &data.lua_items {
        if matches_terms(&terms, &[&item.label, &item.detail, &item.value]).is_some() {
            out.push(item.clone());
        }
    }
    out
}

fn complete_commands(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for meta in &data.commands {
        let item = CompletionItem {
            category: "Commands".to_owned(),
            label: meta.name.clone(),
            detail: meta.desc.clone(),
            value: meta.name.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[&meta.name, &meta.desc], item);
    }
    finalize_ranked(ranked)
}

fn complete_open(query: &str, data: &CompletionData, config: &dyn ConfigAccess, url: &str) -> Vec<CompletionItem> {
    let categories: Vec<String> = config
        .get_for_url("completion.open_categories", url)
        .or_else(|| config.get("completion.open_categories"))
        .and_then(|v| v.as_string_list().map(|list| list.to_vec()))
        .unwrap_or_else(|| DEFAULT_OPEN_CATEGORIES.iter().map(|s| (*s).to_owned()).collect());

    let excludes: Vec<String> = config
        .get_for_url("completion.web_history.exclude", url)
        .or_else(|| config.get("completion.web_history.exclude"))
        .and_then(|v| v.as_string_list().map(|list| list.to_vec()))
        .unwrap_or_default();

    let terms = query_terms_from(query);
    let mut out = Vec::new();

    for category in categories {
        match category.trim().to_ascii_lowercase().as_str() {
            "searchengines" => {
                let mut ranked = Vec::new();
                for engine in &data.search_engines {
                    if engine.shortcut.eq_ignore_ascii_case("DEFAULT") {
                        continue;
                    }
                    let item = CompletionItem {
                        category: "Search Engines".to_owned(),
                        label: engine.shortcut.clone(),
                        // An engine without a name of its own is named by its keyword already.
                        detail: if engine.name == engine.shortcut {
                            engine.url_template.clone()
                        } else {
                            engine.name.clone()
                        },
                        value: engine.shortcut.clone(),
                        timestamp: None,
                        marked: false,
                    };
                    rank_push(
                        &mut ranked,
                        &terms,
                        &[&engine.shortcut, &engine.name, &engine.url_template],
                        item,
                    );
                }
                out.extend(finalize_ranked(ranked));
            }
            "quickmarks" => out.extend(complete_quickmarks(query, data)),
            "bookmarks" => out.extend(complete_bookmarks(query, data)),
            "history" => {
                let mut ranked = Vec::new();
                for entry in &data.history {
                    if excludes.iter().any(|pat| glob_matches(pat, &entry.url)) {
                        continue;
                    }
                    let item = CompletionItem {
                        category: "History".to_owned(),
                        label: entry.url.clone(),
                        detail: entry.title.clone(),
                        value: entry.url.clone(),
                        timestamp: entry.timestamp.clone(),
                        marked: false,
                    };
                    rank_push(&mut ranked, &terms, &[&entry.url, &entry.title], item);
                }
                out.extend(finalize_ranked(ranked));
            }
            "filesystem" => {
                let mut ranked = Vec::new();
                for path in &data.filesystem {
                    let item = CompletionItem {
                        category: "Filesystem".to_owned(),
                        label: path.clone(),
                        detail: String::new(),
                        value: path.clone(),
                        timestamp: None,
                        marked: false,
                    };
                    rank_push(&mut ranked, &terms, &[path], item);
                }
                out.extend(finalize_ranked(ranked));
            }
            _ => {}
        }
    }
    out
}

fn complete_settings(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for setting in &data.settings {
        let item = CompletionItem {
            category: "Settings".to_owned(),
            label: setting.name.clone(),
            detail: format!("{} ({})", setting.desc, setting.value),
            value: setting.name.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(
            &mut ranked,
            &terms,
            &[&setting.name, &setting.desc, &setting.value],
            item,
        );
    }
    finalize_ranked(ranked)
}

fn complete_themes(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for theme in &data.themes {
        let item = CompletionItem {
            category: "Themes".to_owned(),
            label: theme.clone(),
            detail: String::new(),
            value: theme.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[theme], item);
    }
    finalize_ranked(ranked)
}

pub fn complete_tabs(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for tab in &data.tabs {
        let index_str = tab.index.to_string();
        let item = CompletionItem {
            category: "Tabs".to_owned(),
            label: format!("{}: {}", tab.index, tab.title),
            detail: tab.url.clone(),
            value: index_str.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[&index_str, &tab.title, &tab.url], item);
    }
    finalize_ranked(ranked)
}

pub fn complete_windows(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for win in &data.other_windows {
        let id_str = win.id.to_string();
        let private_suffix = if win.is_private { " (private)" } else { "" };
        let detail = if win.tab_count == 1 {
            "1 tab".to_owned()
        } else {
            format!("{} tabs", win.tab_count)
        };
        let label = if win.active_title.is_empty() {
            format!("Window {}{private_suffix}", win.id)
        } else {
            format!("Window {}: {}{private_suffix}", win.id, win.active_title)
        };
        let item = CompletionItem {
            category: "Windows".to_owned(),
            label,
            detail,
            value: id_str.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[&id_str, &win.active_title], item);
    }
    finalize_ranked(ranked)
}

pub fn complete_other_window_tabs(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for tab in &data.other_window_tabs {
        let target = format!("{}/{}", tab.window_id, tab.tab_index);
        let item = CompletionItem {
            category: "Other Windows".to_owned(),
            label: format!("{target}: {}", tab.title),
            detail: tab.url.clone(),
            value: target.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[&target, &tab.title, &tab.url], item);
    }
    finalize_ranked(ranked)
}

fn complete_quickmarks(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for qm in &data.quickmarks {
        let item = CompletionItem {
            category: "Quickmarks".to_owned(),
            label: qm.name.clone(),
            detail: qm.url.clone(),
            value: qm.name.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[&qm.name, &qm.url], item);
    }
    finalize_ranked(ranked)
}

fn complete_bookmarks(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for bm in &data.bookmarks {
        let item = CompletionItem {
            category: "Bookmarks".to_owned(),
            label: bm.url.clone(),
            detail: bm.title.clone(),
            value: bm.url.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[&bm.url, &bm.title], item);
    }
    finalize_ranked(ranked)
}

fn complete_sessions(query: &str, data: &CompletionData) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for session in &data.sessions {
        let item = CompletionItem {
            category: "Sessions".to_owned(),
            label: session.clone(),
            detail: String::new(),
            value: session.clone(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[session], item);
    }
    finalize_ranked(ranked)
}

fn complete_modes(query: &str) -> Vec<CompletionItem> {
    let terms = query_terms_from(query);
    let mut ranked = Vec::new();
    for mode in Mode::ALL {
        let name = mode.as_str();
        let item = CompletionItem {
            category: "Modes".to_owned(),
            label: name.to_owned(),
            detail: mode.display_label().to_owned(),
            value: name.to_owned(),
            timestamp: None,
            marked: false,
        };
        rank_push(&mut ranked, &terms, &[name, mode.display_label()], item);
    }
    finalize_ranked(ranked)
}

/// Interactive completion list selection and multi-select state.
#[derive(Clone, Debug, Default)]
pub struct CompletionState {
    pub items: Vec<CompletionItem>,
    pub selected: Option<usize>,
}

impl CompletionState {
    pub fn set_items(&mut self, items: Vec<CompletionItem>) {
        self.items = items;
        self.selected = None;
    }

    pub fn focus_next(&mut self, mark: bool, multi_select: bool) -> Option<&CompletionItem> {
        if self.items.is_empty() {
            self.selected = None;
            return None;
        }
        let next = match self.selected {
            Some(idx) => (idx + 1) % self.items.len(),
            None => 0,
        };
        self.selected = Some(next);
        if mark {
            self.apply_mark(next, multi_select);
        }
        self.items.get(next)
    }

    pub fn focus_prev(&mut self, mark: bool, multi_select: bool) -> Option<&CompletionItem> {
        if self.items.is_empty() {
            self.selected = None;
            return None;
        }
        let prev = match self.selected {
            Some(0) | None => self.items.len() - 1,
            Some(idx) => idx - 1,
        };
        self.selected = Some(prev);
        if mark {
            self.apply_mark(prev, multi_select);
        }
        self.items.get(prev)
    }

    pub fn toggle_mark(&mut self, multi_select: bool) {
        if let Some(idx) = self.selected {
            if multi_select {
                if let Some(item) = self.items.get_mut(idx) {
                    item.marked = !item.marked;
                }
            } else {
                self.apply_mark(idx, false);
            }
        }
    }

    fn apply_mark(&mut self, active: usize, multi_select: bool) {
        if !multi_select {
            for (idx, item) in self.items.iter_mut().enumerate() {
                item.marked = idx == active;
            }
        } else if let Some(item) = self.items.get_mut(active) {
            item.marked = true;
        }
    }

    /// Returns the sole completion's value when `completion.quick` is enabled and exactly one item matches.
    pub fn quick_accept_value(&self, config: &dyn ConfigAccess, url: &str) -> Option<&str> {
        let quick = config
            .get_for_url("completion.quick", url)
            .or_else(|| config.get("completion.quick"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if quick && self.items.len() == 1 {
            Some(self.items[0].value.as_str())
        } else {
            None
        }
    }

    pub fn marked_items(&self) -> Vec<&CompletionItem> {
        self.items.iter().filter(|item| item.marked).collect()
    }
}

/// Bounded command history supporting prefix-filtered Up/Down traversal and reverse search.
#[derive(Clone, Debug, Default)]
pub struct CommandHistory {
    entries: Vec<String>,
    cursor: Option<usize>,
    prefix_filter: Option<String>,
}

impl CommandHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn max_items_from_config(config: &dyn ConfigAccess, url: &str) -> usize {
        config
            .get_for_url("completion.cmd_history_max_items", url)
            .or_else(|| config.get("completion.cmd_history_max_items"))
            .and_then(|v| v.as_int())
            .map(|n| n.max(0) as usize)
            .unwrap_or(DEFAULT_CMD_HISTORY_MAX_ITEMS)
    }

    pub fn push(&mut self, entry: impl Into<String>, max_items: usize) {
        let entry = entry.into();
        if entry.trim().is_empty() || max_items == 0 {
            self.reset_navigation();
            return;
        }
        if self.entries.last().is_some_and(|last| last == &entry) {
            self.reset_navigation();
            return;
        }
        self.entries.push(entry);
        if self.entries.len() > max_items {
            let overflow = self.entries.len() - max_items;
            self.entries.drain(0..overflow);
        }
        self.reset_navigation();
    }

    pub fn prev(&mut self, current_input: &str) -> Option<&str> {
        if self.entries.is_empty() {
            return None;
        }
        if self.prefix_filter.is_none() {
            self.prefix_filter = Some(current_input.to_owned());
        }
        let prefix = self.prefix_filter.as_deref().unwrap_or("");
        let start = self.cursor.unwrap_or(self.entries.len());
        for idx in (0..start).rev() {
            if self.entries[idx].starts_with(prefix) {
                self.cursor = Some(idx);
                return Some(self.entries[idx].as_str());
            }
        }
        None
    }

    pub fn next(&mut self) -> Option<&str> {
        let cursor = self.cursor?;
        let prefix = self.prefix_filter.as_deref().unwrap_or("");
        for idx in (cursor + 1)..self.entries.len() {
            if self.entries[idx].starts_with(prefix) {
                self.cursor = Some(idx);
                return Some(self.entries[idx].as_str());
            }
        }
        self.cursor = None;
        self.prefix_filter.as_deref()
    }

    pub fn reverse_search(&self, query: &str, before_index: Option<usize>) -> Option<(usize, &str)> {
        if self.entries.is_empty() {
            return None;
        }
        let lower_query = query.to_ascii_lowercase();
        let end = before_index.unwrap_or(self.entries.len()).min(self.entries.len());
        for idx in (0..end).rev() {
            if lower_query.is_empty() || self.entries[idx].to_ascii_lowercase().contains(&lower_query) {
                return Some((idx, self.entries[idx].as_str()));
            }
        }
        None
    }

    pub fn reset_navigation(&mut self) {
        self.cursor = None;
        self.prefix_filter = None;
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
#[path = "completions_tests.rs"]
mod completions_tests;

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::contract::{ResolvedTheme, SettingValue};
    use crate::modal::commands::CommandRegistry;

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

    fn sample_data() -> CompletionData {
        CompletionData {
            commands: CommandRegistry::new().all_commands(),
            settings: vec![SettingEntry {
                name: "search.wrap".to_owned(),
                value: "true".to_owned(),
                desc: "Wrap search".to_owned(),
            }],
            themes: vec!["fret".to_owned(), "gruvbox".to_owned()],
            tabs: vec![TabEntry {
                index: 1,
                title: "Docs".to_owned(),
                url: "https://docs.rs".to_owned(),
            }],
            other_windows: Vec::new(),
            other_window_tabs: Vec::new(),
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
                url: "https://rust-lang.org".to_owned(),
                title: "Rust".to_owned(),
            }],
            history: vec![
                HistoryEntry {
                    url: "https://example.com/public".to_owned(),
                    title: "Public".to_owned(),
                    timestamp: Some("2026-12-25".to_owned()),
                },
                HistoryEntry {
                    url: "https://private.local/secret".to_owned(),
                    title: "Secret".to_owned(),
                    timestamp: None,
                },
            ],
            sessions: vec!["work".to_owned()],
            filesystem: vec!["/tmp/test.html".to_owned()],
            lua_items: vec![CompletionItem {
                category: "Lua".to_owned(),
                label: "custom-item".to_owned(),
                detail: "From plugin".to_owned(),
                value: "custom-item".to_owned(),
                timestamp: None,
                marked: false,
            }],
        }
    }

    #[test]
    fn open_categories_and_history_exclude() {
        let mut cfg = MockConfig::default();
        cfg.0.insert(
            "completion.open_categories".to_owned(),
            SettingValue::StringList(vec!["bookmarks".to_owned(), "history".to_owned()]),
        );
        cfg.0.insert(
            "completion.web_history.exclude".to_owned(),
            SettingValue::StringList(vec!["*://private.local/*".to_owned()]),
        );
        let items = generate_completions(":open ", &sample_data(), &cfg, "https://example.com", false);
        assert!(items.iter().any(|i| i.category == "Bookmarks"));
        assert!(items.iter().any(|i| i.value == "https://example.com/public"));
        assert!(!items.iter().any(|i| i.value == "https://private.local/secret"));
        assert!(!items.iter().any(|i| i.category == "Quickmarks"));
        let first_bm = items.iter().position(|i| i.category == "Bookmarks").unwrap();
        let first_hist = items.iter().position(|i| i.category == "History").unwrap();
        assert!(first_bm < first_hist);
    }

    #[test]
    fn show_min_chars_quick_and_multi_select() {
        let mut cfg = MockConfig::default();
        let data = sample_data();

        cfg.0
            .insert("completion.show".to_owned(), SettingValue::String("never".to_owned()));
        assert!(generate_completions(":open ", &data, &cfg, "https://example.com", true).is_empty());

        cfg.0
            .insert("completion.show".to_owned(), SettingValue::String("auto".to_owned()));
        assert!(generate_completions(":", &data, &cfg, "https://example.com", false).is_empty());
        assert!(!generate_completions(":", &data, &cfg, "https://example.com", true).is_empty());

        cfg.0
            .insert("completion.show".to_owned(), SettingValue::String("always".to_owned()));
        cfg.0.insert("completion.min_chars".to_owned(), SettingValue::Int(3));
        assert!(generate_completions(":op", &data, &cfg, "https://example.com", false).is_empty());
        assert!(!generate_completions(":ope", &data, &cfg, "https://example.com", false).is_empty());

        let mut state = CompletionState::default();
        state.set_items(vec![CompletionItem {
            value: "only".to_owned(),
            ..Default::default()
        }]);
        cfg.0.insert("completion.quick".to_owned(), SettingValue::Bool(true));
        assert_eq!(state.quick_accept_value(&cfg, "https://example.com"), Some("only"));
        cfg.0.insert("completion.quick".to_owned(), SettingValue::Bool(false));
        assert_eq!(state.quick_accept_value(&cfg, "https://example.com"), None);

        state.set_items(vec![
            CompletionItem {
                value: "a".to_owned(),
                ..Default::default()
            },
            CompletionItem {
                value: "b".to_owned(),
                ..Default::default()
            },
        ]);
        state.focus_next(true, true);
        state.focus_next(true, true);
        assert_eq!(state.marked_items().len(), 2);
        state.focus_next(true, false);
        assert_eq!(state.marked_items().len(), 1);
    }

    #[test]
    fn command_history_ring_buffer_and_prefix_filter() {
        let mut hist = CommandHistory::new();
        hist.push(":open https://a.test", 3);
        hist.push(":reload", 3);
        hist.push(":open https://b.test", 3);
        hist.push(":open https://b.test", 3); // consecutive dup ignored
        hist.push(":tab-close", 3);
        assert_eq!(hist.len(), 3);
        assert_eq!(hist.entries()[0], ":reload");

        assert_eq!(hist.prev(":open"), Some(":open https://b.test"));
        assert_eq!(hist.prev(":open"), None);
        assert_eq!(hist.next(), Some(":open"));
        assert_eq!(hist.reverse_search("rel", None), Some((0, ":reload")));
    }
}
