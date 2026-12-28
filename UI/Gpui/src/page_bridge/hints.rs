/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Link-hint extraction, `letter`/`number`/`word` label generation, rapid mode, paging links, `gi`, and URL cleanup.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::contract::{ConfigAccess, CssRect, HintBadge, HintGroup, HintTarget, OpenTarget};
use crate::page_bridge::a11y::{A11yElement, A11yTree};

pub const DEFAULT_HINT_CHARS: &str = "asdfghjkl";
pub const DEFAULT_NEXT_REGEXES: &[&str] = &[
    r"\bnext\b",
    r"\bmore\b",
    r"\bnewer\b",
    r"\bolder\b",
    r"\bweiter\b",
    r"\bsuivant\b",
    r"\bsiguiente\b",
    r"\bprossimo\b",
    r"→",
    r"»",
    r"›",
    r">>",
];
pub const DEFAULT_PREV_REGEXES: &[&str] = &[
    r"\bprev\b",
    r"\bprevious\b",
    r"\bback\b",
    r"\bzurück\b",
    r"\bprécédent\b",
    r"\banterior\b",
    r"\bprecedente\b",
    r"←",
    r"«",
    r"‹",
    r"<<",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HintMode {
    #[default]
    Letter,
    Number,
    Word,
}

impl HintMode {
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "number" | "numeric" => Self::Number,
            "word" | "words" => Self::Word,
            _ => Self::Letter,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoFollow {
    #[default]
    Always,
    UniqueMatch,
    FullMatch,
    Never,
}

impl AutoFollow {
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "unique-match" | "unique_match" | "unique" => Self::UniqueMatch,
            "full-match" | "full_match" | "full" => Self::FullMatch,
            "never" | "false" => Self::Never,
            _ => Self::Always,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HintsConfig {
    pub mode: HintMode,
    pub chars: String,
    pub min_chars: usize,
    pub scatter: bool,
    pub uppercase: bool,
    pub auto_follow: AutoFollow,
    pub auto_follow_timeout_ms: u64,
    pub hide_unmatched_rapid_hints: bool,
    pub dictionary: Vec<String>,
    pub next_regexes: Vec<String>,
    pub prev_regexes: Vec<String>,
    pub yank_ignored_parameters: Vec<String>,
}

impl Default for HintsConfig {
    fn default() -> Self {
        Self {
            mode: HintMode::Letter,
            chars: DEFAULT_HINT_CHARS.to_owned(),
            min_chars: 1,
            scatter: true,
            uppercase: false,
            auto_follow: AutoFollow::Always,
            auto_follow_timeout_ms: 0,
            hide_unmatched_rapid_hints: true,
            dictionary: Vec::new(),
            next_regexes: DEFAULT_NEXT_REGEXES.iter().map(|s| (*s).to_owned()).collect(),
            prev_regexes: DEFAULT_PREV_REGEXES.iter().map(|s| (*s).to_owned()).collect(),
            yank_ignored_parameters: Vec::new(),
        }
    }
}

impl HintsConfig {
    pub fn from_config(config: &dyn ConfigAccess, url: Option<&str>) -> Self {
        let get = |key: &str| match url {
            Some(page_url) => config.get_for_url(key, page_url).or_else(|| config.get(key)),
            None => config.get(key),
        };
        let mut out = Self::default();
        if let Some(mode) = get("hints.mode").and_then(|v| v.as_str().map(str::to_owned)) {
            out.mode = HintMode::from_name(&mode);
        }
        if let Some(chars) = get("hints.chars").and_then(|v| v.as_str().map(str::to_owned))
            && !chars.is_empty()
        {
            out.chars = chars;
        }
        if let Some(min_chars) = get("hints.min_chars").and_then(|v| v.as_int()) {
            out.min_chars = min_chars.max(1) as usize;
        }
        if let Some(scatter) = get("hints.scatter").and_then(|v| v.as_bool()) {
            out.scatter = scatter;
        }
        if let Some(uppercase) = get("hints.uppercase").and_then(|v| v.as_bool()) {
            out.uppercase = uppercase;
        }
        if let Some(auto_follow) = get("hints.auto_follow").and_then(|v| v.as_str().map(str::to_owned)) {
            out.auto_follow = AutoFollow::from_name(&auto_follow);
        }
        if let Some(timeout) = get("hints.auto_follow_timeout").and_then(|v| v.as_int()) {
            out.auto_follow_timeout_ms = timeout.max(0) as u64;
        }
        if let Some(hide) = get("hints.hide_unmatched_rapid_hints").and_then(|v| v.as_bool()) {
            out.hide_unmatched_rapid_hints = hide;
        }
        if let Some(list) = get("hints.dictionary").and_then(|v| v.as_string_list().map(<[String]>::to_vec)) {
            out.dictionary = list;
        }
        if let Some(list) = get("hints.next_regexes").and_then(|v| v.as_string_list().map(<[String]>::to_vec)) {
            out.next_regexes = list;
        }
        if let Some(list) = get("hints.prev_regexes").and_then(|v| v.as_string_list().map(<[String]>::to_vec)) {
            out.prev_regexes = list;
        }
        if let Some(list) = get("url.yank_ignored_parameters").and_then(|v| v.as_string_list().map(<[String]>::to_vec))
        {
            out.yank_ignored_parameters = list;
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HintResolution {
    ClickAt(CssRect),
    FocusNode(i64),
    OpenUrl(String, OpenTarget),
    Yank(String, bool),
    Download(String),
    HoverAt(CssRect),
    RightClickAt(CssRect),
    DeleteNode(i64),
    HideNode(i64),
    InspectNode(i64),
    LuaPicked {
        request_id: u64,
        url: Option<String>,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum HintKeyOutcome {
    Updated,
    Resolved(HintResolution),
    Cancelled,
    NoMatch,
}

#[derive(Clone, Debug, PartialEq)]
struct HintCandidate {
    node_id: i64,
    rect: CssRect,
    text: String,
    url: Option<String>,
    is_editable: bool,
    base_label: String,
    label: String,
}

fn rects_intersect(a: CssRect, b: CssRect) -> bool {
    if a.width <= 0.0 || a.height <= 0.0 || b.width <= 0.0 || b.height <= 0.0 {
        return false;
    }
    a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y
}

fn rect_key(rect: CssRect) -> (i32, i32, i32, i32) {
    (
        rect.x.round() as i32,
        rect.y.round() as i32,
        rect.width.round() as i32,
        rect.height.round() as i32,
    )
}

fn deduplicate_candidates(elements: Vec<A11yElement>, viewport: CssRect) -> Vec<HintCandidate> {
    let mut seen_rects: HashSet<(i32, i32, i32, i32)> = HashSet::new();
    let mut seen_url_near: HashSet<(String, i32, i32)> = HashSet::new();
    let mut candidates = Vec::new();
    for element in elements {
        if element.is_disabled || !rects_intersect(element.bounds, viewport) {
            continue;
        }
        let rk = rect_key(element.bounds);
        if !seen_rects.insert(rk) {
            continue;
        }
        if let Some(url) = &element.url {
            let bucket = (url.clone(), rk.0 / 8, rk.1 / 8);
            if !seen_url_near.insert(bucket) {
                continue;
            }
        }
        candidates.push(HintCandidate {
            node_id: element.node_id,
            rect: element.bounds,
            text: element.name,
            url: element.url,
            is_editable: element.is_editable,
            base_label: String::new(),
            label: String::new(),
        });
    }
    candidates
}

fn extract_candidates(tree: &A11yTree, viewport: CssRect, group: &HintGroup) -> Vec<HintCandidate> {
    let elements = match group {
        HintGroup::All => tree.clickable_elements(),
        HintGroup::Links => tree.links(),
        HintGroup::Inputs => tree.editable_inputs(),
        HintGroup::Images => tree.images(),
        HintGroup::Media => tree.media(),
        HintGroup::Custom(selector) => {
            let needle = selector.trim().to_ascii_lowercase();
            let role_filter = match needle.as_str() {
                "a" | "link" | "links" => Some("link"),
                "button" | "buttons" => Some("button"),
                "img" | "image" | "images" => Some("image"),
                "input" | "inputs" | "textarea" => Some("textbox"),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "heading" => Some("heading"),
                // The boxes that pages fill with ads and banners, as Riptide's blocks group picks them.
                "blocks" => Some("blocks"),
                _ => None,
            };
            tree.nodes_in_dfs_order()
                .into_iter()
                .filter_map(|id| {
                    let node = tree.node(id)?;
                    let matches = match role_filter {
                        Some("image") => matches!(node.role.as_str(), "image" | "img"),
                        Some("textbox") => node.is_editable || node.role == "textbox" || node.role == "searchbox",
                        Some("blocks") => matches!(
                            node.role.as_str(),
                            "generic"
                                | "image"
                                | "img"
                                | "iframe"
                                | "complementary"
                                | "banner"
                                | "region"
                                | "article"
                                | "figure"
                                | "navigation"
                                | "contentinfo"
                                | "group"
                                | "section"
                        ),
                        Some(role) => node.role == role,
                        None => {
                            needle.is_empty()
                                || node.role.to_ascii_lowercase().contains(&needle)
                                || node.name.to_ascii_lowercase().contains(&needle)
                                || node
                                    .details
                                    .as_ref()
                                    .is_some_and(|d| d.url.to_ascii_lowercase().contains(&needle))
                        }
                    };
                    if !matches {
                        return None;
                    }
                    Some(A11yElement {
                        node_id: id,
                        role: node.role.clone(),
                        name: if node.name.is_empty() {
                            tree.accessible_text(id)
                        } else {
                            node.name.clone()
                        },
                        url: node
                            .details
                            .as_ref()
                            .map(|d| d.url.clone())
                            .filter(|u| !u.is_empty())
                            .or_else(|| tree.enclosing_link_url(node.parent_id)),
                        bounds: tree.bounds_in_viewport_of(node),
                        is_editable: node.is_editable,
                        is_disabled: node.is_disabled,
                        heading_level: node.heading_level,
                    })
                })
                .collect()
        }
    };
    deduplicate_candidates(elements, viewport)
}

fn unique_alphabet(chars: &str, uppercase: bool) -> Vec<char> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for ch in chars.chars() {
        let normalized = if uppercase {
            ch.to_uppercase().next().unwrap_or(ch)
        } else {
            ch.to_lowercase().next().unwrap_or(ch)
        };
        if seen.insert(normalized) {
            out.push(normalized);
        }
    }
    if out.is_empty() {
        for ch in DEFAULT_HINT_CHARS.chars() {
            let normalized = if uppercase { ch.to_ascii_uppercase() } else { ch };
            out.push(normalized);
        }
    }
    out
}

/// Generates strictly prefix-free labels for `letter` hint mode using BFS expansion.
pub fn generate_letter_labels(
    count: usize,
    chars: &str,
    min_chars: usize,
    scatter: bool,
    uppercase: bool,
) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let alphabet = unique_alphabet(chars, uppercase);
    let min_len = min_chars.max(1);

    if alphabet.len() == 1 {
        // A single-character alphabet cannot form multiple distinct prefix-free strings without appending digits.
        let ch = alphabet[0];
        // Equal-width numbers keep "1" from being a prefix of "10".
        let width = count.to_string().len();
        return (0..count)
            .map(|idx| {
                if count == 1 {
                    std::iter::repeat_n(ch, min_len).collect()
                } else {
                    format!(
                        "{}{:0width$}",
                        std::iter::repeat_n(ch, min_len.saturating_sub(1)).collect::<String>(),
                        idx + 1
                    )
                }
            })
            .collect();
    }

    let mut queue: VecDeque<String> = alphabet.iter().map(|ch| ch.to_string()).collect();

    // Expand every node below `min_len` first so all emitted labels honor `min_chars` and remain prefix-free.
    while queue.front().is_some_and(|label| label.chars().count() < min_len) {
        let Some(prefix) = queue.pop_front() else {
            break;
        };
        for &ch in &alphabet {
            let mut next = prefix.clone();
            next.push(ch);
            queue.push_back(next);
        }
    }

    while queue.len() < count {
        let Some(prefix) = queue.pop_front() else {
            break;
        };
        for &ch in &alphabet {
            let mut next = prefix.clone();
            next.push(ch);
            queue.push_back(next);
        }
    }

    let mut labels: Vec<String> = queue.into_iter().take(count).collect();
    if scatter && labels.len() > 1 {
        labels = scatter_by_first_char(labels);
    }
    labels
}

fn scatter_by_first_char(labels: Vec<String>) -> Vec<String> {
    let mut order: Vec<char> = Vec::new();
    let mut buckets: HashMap<char, VecDeque<String>> = HashMap::new();
    for label in labels {
        let Some(first) = label.chars().next() else {
            continue;
        };
        if !buckets.contains_key(&first) {
            order.push(first);
        }
        buckets.entry(first).or_default().push_back(label);
    }
    let mut scattered = Vec::new();
    loop {
        let mut progressed = false;
        for &key in &order {
            if let Some(label) = buckets.get_mut(&key).and_then(VecDeque::pop_front) {
                scattered.push(label);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    scattered
}

/// Generates numeric labels (`"1"`, `"2"`, ..., `count`).
pub fn generate_number_labels(count: usize) -> Vec<String> {
    (1..=count).map(|i| i.to_string()).collect()
}

fn extract_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn is_prefix_free_with(candidate: &str, existing: &[String]) -> bool {
    existing
        .iter()
        .all(|other| !candidate.starts_with(other.as_str()) && !other.starts_with(candidate))
}

/// Generates unique, prefix-free word labels derived from candidate text, URL tokens, and an optional dictionary.
pub fn generate_word_labels(
    texts: &[(&str, Option<&str>)],
    dictionary: &[String],
    min_chars: usize,
    uppercase: bool,
) -> Vec<String> {
    let min_len = min_chars.max(2);
    let mut used: Vec<String> = Vec::with_capacity(texts.len());
    let mut used_set: HashSet<String> = HashSet::new();
    let dict_clean: Vec<String> = dictionary
        .iter()
        .flat_map(|entry| extract_words(entry))
        .filter(|word| word.chars().count() >= min_len)
        .collect();
    let mut dict_cursor = 0usize;
    let mut fallback_index = 1usize;

    let format_case = |word: &str| {
        if uppercase {
            word.to_uppercase()
        } else {
            word.to_owned()
        }
    };

    for &(text, url) in texts {
        let mut pool = extract_words(text);
        if let Some(u) = url {
            pool.extend(extract_words(u));
        }
        let mut chosen: Option<String> = None;

        for word in pool {
            if word.chars().count() < min_len {
                continue;
            }
            let short: String = word.chars().take(6).collect();
            let formatted = format_case(&short);
            if !used_set.contains(&formatted) && is_prefix_free_with(&formatted, &used) {
                chosen = Some(formatted);
                break;
            }
        }

        if chosen.is_none() {
            while dict_cursor < dict_clean.len() {
                let word = &dict_clean[dict_cursor];
                dict_cursor += 1;
                let formatted = format_case(word);
                if !used_set.contains(&formatted) && is_prefix_free_with(&formatted, &used) {
                    chosen = Some(formatted);
                    break;
                }
            }
        }

        // Fallback: generate deterministic alphabetic tags so labels stay prefix-free even without a dictionary.
        if chosen.is_none() {
            loop {
                let mut n = fallback_index;
                fallback_index += 1;
                let mut raw = String::new();
                while n > 0 {
                    let rem = (n - 1) % 26;
                    raw.push((b'a' + rem as u8) as char);
                    n = (n - 1) / 26;
                }
                while raw.chars().count() < min_len {
                    raw.push('a');
                }
                let formatted = format_case(&raw);
                if !used_set.contains(&formatted) && is_prefix_free_with(&formatted, &used) {
                    chosen = Some(formatted);
                    break;
                }
            }
        }

        let label = chosen.unwrap_or_default();
        used_set.insert(label.clone());
        used.push(label);
    }

    used
}

/// Active link-hinting session state machine.
#[derive(Clone, Debug)]
pub struct HintsSession {
    active: bool,
    group: HintGroup,
    target: HintTarget,
    rapid: bool,
    config: HintsConfig,
    candidates: Vec<HintCandidate>,
    label_filter: String,
    text_filter: String,
    pending_deadline_ms: Option<u64>,
    pending_candidate_index: Option<usize>,
}

impl Default for HintsSession {
    fn default() -> Self {
        Self {
            active: false,
            group: HintGroup::All,
            target: HintTarget::Normal,
            rapid: false,
            config: HintsConfig::default(),
            candidates: Vec::new(),
            label_filter: String::new(),
            text_filter: String::new(),
            pending_deadline_ms: None,
            pending_candidate_index: None,
        }
    }
}

impl HintsSession {
    pub fn start(
        tree: &A11yTree,
        viewport: CssRect,
        group: HintGroup,
        target: HintTarget,
        rapid: bool,
        config: HintsConfig,
    ) -> Self {
        let mut candidates = extract_candidates(tree, viewport, &group);
        let labels = match config.mode {
            HintMode::Letter => generate_letter_labels(
                candidates.len(),
                &config.chars,
                config.min_chars,
                config.scatter,
                config.uppercase,
            ),
            HintMode::Number => generate_number_labels(candidates.len()),
            HintMode::Word => {
                let pairs: Vec<(&str, Option<&str>)> =
                    candidates.iter().map(|c| (c.text.as_str(), c.url.as_deref())).collect();
                generate_word_labels(&pairs, &config.dictionary, config.min_chars, config.uppercase)
            }
        };
        for (candidate, label) in candidates.iter_mut().zip(labels) {
            candidate.base_label = label.clone();
            candidate.label = label;
        }
        let active = !candidates.is_empty();
        Self {
            active,
            group,
            target,
            rapid,
            config,
            candidates,
            label_filter: String::new(),
            text_filter: String::new(),
            pending_deadline_ms: None,
            pending_candidate_index: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn group(&self) -> &HintGroup {
        &self.group
    }

    pub fn target(&self) -> HintTarget {
        self.target
    }

    pub fn is_rapid(&self) -> bool {
        self.rapid
    }

    pub fn filter(&self) -> &str {
        if self.config.mode == HintMode::Number && !self.text_filter.is_empty() && self.label_filter.is_empty() {
            &self.text_filter
        } else {
            &self.label_filter
        }
    }

    pub fn pending_deadline_ms(&self) -> Option<u64> {
        self.pending_deadline_ms
    }

    pub fn cancel(&mut self) {
        self.active = false;
        self.label_filter.clear();
        self.text_filter.clear();
        self.pending_deadline_ms = None;
        self.pending_candidate_index = None;
    }

    pub fn handle_char(&mut self, ch: char, now_ms: u64) -> HintKeyOutcome {
        if !self.active {
            return HintKeyOutcome::Cancelled;
        }
        self.pending_deadline_ms = None;
        self.pending_candidate_index = None;

        match self.config.mode {
            HintMode::Number => {
                if ch.is_ascii_digit() {
                    self.label_filter.push(ch);
                } else if ch.is_alphanumeric() || ch == ' ' || ch == '-' || ch == '_' || ch == '.' || ch == '/' {
                    self.label_filter.clear();
                    for lower in ch.to_lowercase() {
                        self.text_filter.push(lower);
                    }
                    self.renumber_filtered();
                } else {
                    return HintKeyOutcome::NoMatch;
                }
            }
            HintMode::Letter | HintMode::Word => {
                let normalized = if self.config.uppercase {
                    ch.to_uppercase().next().unwrap_or(ch)
                } else {
                    ch.to_lowercase().next().unwrap_or(ch)
                };
                self.label_filter.push(normalized);
            }
        }

        let matches = self.matching_indices();
        if matches.is_empty() {
            // Undo the invalid keystroke so users do not lose their partial match.
            if self.config.mode == HintMode::Number && !ch.is_ascii_digit() {
                self.text_filter.pop();
                self.renumber_filtered();
            } else {
                self.label_filter.pop();
            }
            return HintKeyOutcome::NoMatch;
        }

        let exact = matches
            .iter()
            .copied()
            .find(|&idx| self.candidates[idx].label == self.label_filter && !self.label_filter.is_empty());

        let selected = match self.config.auto_follow {
            AutoFollow::Never => None,
            AutoFollow::UniqueMatch => (matches.len() == 1).then_some(matches[0]),
            AutoFollow::FullMatch => exact.filter(|_| matches.len() == 1),
            AutoFollow::Always => exact.or_else(|| (matches.len() == 1).then_some(matches[0])),
        };

        if let Some(idx) = selected {
            if self.config.auto_follow_timeout_ms > 0 {
                self.pending_deadline_ms = Some(now_ms.saturating_add(self.config.auto_follow_timeout_ms));
                self.pending_candidate_index = Some(idx);
                return HintKeyOutcome::Updated;
            }
            return HintKeyOutcome::Resolved(self.resolve_index(idx));
        }

        HintKeyOutcome::Updated
    }

    pub fn poll_timeout(&mut self, now_ms: u64) -> Option<HintKeyOutcome> {
        let deadline = self.pending_deadline_ms?;
        if now_ms < deadline {
            return None;
        }
        let idx = self.pending_candidate_index.take()?;
        self.pending_deadline_ms = None;
        Some(HintKeyOutcome::Resolved(self.resolve_index(idx)))
    }

    pub fn handle_backspace(&mut self) -> HintKeyOutcome {
        if !self.active {
            return HintKeyOutcome::Cancelled;
        }
        self.pending_deadline_ms = None;
        self.pending_candidate_index = None;
        if !self.label_filter.is_empty() {
            self.label_filter.pop();
            HintKeyOutcome::Updated
        } else if !self.text_filter.is_empty() {
            self.text_filter.pop();
            self.renumber_filtered();
            HintKeyOutcome::Updated
        } else {
            self.cancel();
            HintKeyOutcome::Cancelled
        }
    }

    pub fn confirm(&mut self) -> HintKeyOutcome {
        if !self.active {
            return HintKeyOutcome::Cancelled;
        }
        self.pending_deadline_ms = None;
        self.pending_candidate_index = None;
        let matches = self.matching_indices();
        if matches.is_empty() {
            return HintKeyOutcome::NoMatch;
        }
        let exact = matches
            .iter()
            .copied()
            .find(|&idx| !self.label_filter.is_empty() && self.candidates[idx].label == self.label_filter);
        let idx = exact.unwrap_or(matches[0]);
        HintKeyOutcome::Resolved(self.resolve_index(idx))
    }

    pub fn badges(&self) -> Vec<HintBadge> {
        if !self.active {
            return Vec::new();
        }
        let matches: HashSet<usize> = self.matching_indices().into_iter().collect();
        let has_filter = !self.label_filter.is_empty() || !self.text_filter.is_empty();
        let hide_unmatched = if self.rapid {
            self.config.hide_unmatched_rapid_hints
        } else {
            has_filter
        };

        let mut badges = Vec::new();
        for (idx, candidate) in self.candidates.iter().enumerate() {
            let is_match = matches.contains(&idx);
            if hide_unmatched && has_filter && !is_match {
                continue;
            }
            if !self.matches_text(candidate) {
                continue;
            }
            let matched_len = if is_match { self.label_filter.chars().count() } else { 0 };
            badges.push(HintBadge {
                node_id: candidate.node_id,
                label: candidate.label.clone(),
                matched_len,
                rect: candidate.rect,
                text: candidate.text.clone(),
                url: candidate.url.clone(),
                is_editable: candidate.is_editable,
            });
        }
        badges
    }

    fn resolve_index(&mut self, index: usize) -> HintResolution {
        let candidate = self.candidates[index].clone();
        if self.rapid {
            self.label_filter.clear();
            self.text_filter.clear();
            if self.config.mode == HintMode::Number {
                self.renumber_filtered();
            }
        } else {
            self.cancel();
        }
        self.build_resolution(&candidate)
    }

    fn build_resolution(&self, candidate: &HintCandidate) -> HintResolution {
        let cleaned_url = candidate
            .url
            .as_deref()
            .map(|url| strip_ignored_params(url, &self.config.yank_ignored_parameters));
        match self.target {
            HintTarget::Normal => {
                if candidate.is_editable {
                    HintResolution::FocusNode(candidate.node_id)
                } else {
                    HintResolution::ClickAt(candidate.rect)
                }
            }
            HintTarget::Tab | HintTarget::TabFg => match cleaned_url {
                Some(url) => HintResolution::OpenUrl(url, OpenTarget::Tab),
                None => HintResolution::ClickAt(candidate.rect),
            },
            HintTarget::TabBg => match cleaned_url {
                Some(url) => HintResolution::OpenUrl(url, OpenTarget::TabBg),
                None => HintResolution::ClickAt(candidate.rect),
            },
            HintTarget::Window => match cleaned_url {
                Some(url) => HintResolution::OpenUrl(url, OpenTarget::Window),
                None => HintResolution::ClickAt(candidate.rect),
            },
            HintTarget::Private => match cleaned_url {
                Some(url) => HintResolution::OpenUrl(url, OpenTarget::Private),
                None => HintResolution::ClickAt(candidate.rect),
            },
            HintTarget::Yank => HintResolution::Yank(cleaned_url.unwrap_or_else(|| candidate.text.clone()), false),
            HintTarget::YankPrimary => {
                HintResolution::Yank(cleaned_url.unwrap_or_else(|| candidate.text.clone()), true)
            }
            HintTarget::Download => HintResolution::Download(cleaned_url.unwrap_or_else(|| candidate.text.clone())),
            HintTarget::Hover => HintResolution::HoverAt(candidate.rect),
            HintTarget::RightClick => HintResolution::RightClickAt(candidate.rect),
            HintTarget::Delete => HintResolution::DeleteNode(candidate.node_id),
            HintTarget::Hide => HintResolution::HideNode(candidate.node_id),
            HintTarget::Inspect => HintResolution::InspectNode(candidate.node_id),
            HintTarget::LuaCallback(request_id) => HintResolution::LuaPicked {
                request_id,
                url: cleaned_url,
                text: candidate.text.clone(),
            },
        }
    }

    fn matches_text(&self, candidate: &HintCandidate) -> bool {
        if self.config.mode != HintMode::Number || self.text_filter.is_empty() {
            return true;
        }
        let haystack_text = candidate.text.to_lowercase();
        let haystack_url = candidate.url.as_deref().unwrap_or("").to_lowercase();
        self.text_filter
            .split_whitespace()
            .all(|token| haystack_text.contains(token) || haystack_url.contains(token))
    }

    fn renumber_filtered(&mut self) {
        let mut counter = 1usize;
        for idx in 0..self.candidates.len() {
            let matches = self.matches_text(&self.candidates[idx]);
            if matches {
                self.candidates[idx].label = counter.to_string();
                counter += 1;
            }
        }
    }

    fn matching_indices(&self) -> Vec<usize> {
        self.candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| self.matches_text(c) && c.label.starts_with(&self.label_filter))
            .map(|(idx, _)| idx)
            .collect()
    }
}

/// Finds the first link matching any regex in `regexes` (for `]]` / `[[` paging navigation).
pub fn find_paging_link(tree: &A11yTree, regexes: &[String]) -> Option<String> {
    let compiled: Vec<MiniRegex> = regexes
        .iter()
        .filter_map(|pattern| MiniRegex::compile(pattern))
        .collect();
    if compiled.is_empty() {
        return None;
    }
    let links = tree.links();
    for regex in &compiled {
        for link in &links {
            if link.is_disabled {
                continue;
            }
            if let Some(url) = &link.url
                && regex.is_match(&link.name)
            {
                return Some(url.clone());
            }
        }
    }
    None
}

/// Returns the `count`-th (1-based) visible editable input in the viewport (for `gi`).
pub fn nth_editable_input(tree: &A11yTree, count: usize, viewport: CssRect) -> Option<i64> {
    let inputs: Vec<A11yElement> = tree
        .editable_inputs()
        .into_iter()
        .filter(|el| rects_intersect(el.bounds, viewport))
        .collect();
    let index = count.saturating_sub(1);
    inputs.get(index).map(|el| el.node_id)
}

/// Strips tracking query parameters listed in `ignored_params` (exact names or `*` wildcard suffixes such as `utm_*`).
pub fn strip_ignored_params(url: &str, ignored_params: &[String]) -> String {
    if ignored_params.is_empty() {
        return url.to_owned();
    }
    let (without_fragment, fragment) = match url.split_once('#') {
        Some((head, frag)) => (head, Some(frag)),
        None => (url, None),
    };
    let Some((base, query)) = without_fragment.split_once('?') else {
        return url.to_owned();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            if pair.is_empty() {
                return false;
            }
            let key = pair.split_once('=').map_or(*pair, |(k, _)| k);
            !ignored_params.iter().any(|pattern| param_matches(pattern, key))
        })
        .collect();

    let mut out = base.to_owned();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(frag) = fragment {
        out.push('#');
        out.push_str(frag);
    }
    out
}

fn param_matches(pattern: &str, key: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        key.starts_with(prefix)
    } else if pattern.contains('*') {
        let mut parts = pattern.split('*');
        let Some(first) = parts.next() else {
            return false;
        };
        if !key.starts_with(first) {
            return false;
        }
        let mut rest = &key[first.len()..];
        let mut last = "";
        for part in parts {
            last = part;
            if let Some(pos) = rest.find(part) {
                rest = &rest[pos + part.len()..];
            } else {
                return false;
            }
        }
        pattern.ends_with('*') || key.ends_with(last)
    } else {
        key == pattern
    }
}

// ---------------------------------------------------------------------------
// Compact Thompson NFA regex engine (case-insensitive Unicode, O(N * M)).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum CharMatcher {
    Any,
    Literal(char),
    Class { negated: bool, items: Vec<ClassItem> },
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

#[derive(Clone, Debug)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

fn fold_lower(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl ClassItem {
    fn matches(&self, ch: char) -> bool {
        match *self {
            Self::Single(target) => fold_lower(ch) == fold_lower(target),
            Self::Range(start, end) => {
                let c = fold_lower(ch);
                c >= fold_lower(start) && c <= fold_lower(end)
            }
            Self::Digit => ch.is_ascii_digit(),
            Self::NonDigit => !ch.is_ascii_digit(),
            Self::Word => is_word_char(ch),
            Self::NonWord => !is_word_char(ch),
            Self::Space => ch.is_whitespace(),
            Self::NonSpace => !ch.is_whitespace(),
        }
    }
}

impl CharMatcher {
    fn matches(&self, ch: char) -> bool {
        match self {
            Self::Any => ch != '\n',
            Self::Literal(target) => fold_lower(ch) == fold_lower(*target),
            Self::Class { negated, items } => {
                let hit = items.iter().any(|item| item.matches(ch));
                if *negated { !hit } else { hit }
            }
            Self::Digit => ch.is_ascii_digit(),
            Self::NonDigit => !ch.is_ascii_digit(),
            Self::Word => is_word_char(ch),
            Self::NonWord => !is_word_char(ch),
            Self::Space => ch.is_whitespace(),
            Self::NonSpace => !ch.is_whitespace(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Assertion {
    Start,
    End,
    WordBoundary,
    NonWordBoundary,
}

#[derive(Clone, Debug)]
enum NfaState {
    Match,
    Char(CharMatcher, usize),
    Assert(Assertion, usize),
    Split(usize, usize),
}

#[derive(Clone, Debug)]
struct Frag {
    start: usize,
    outs: Vec<usize>,
}

#[derive(Clone, Debug)]
struct MiniRegex {
    states: Vec<NfaState>,
    start: usize,
}

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
    states: Vec<NfaState>,
}

impl RegexParser {
    fn new(pattern: &str) -> Self {
        Self {
            chars: pattern.chars().collect(),
            pos: 0,
            states: Vec::new(),
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn push_state(&mut self, state: NfaState) -> usize {
        let id = self.states.len();
        self.states.push(state);
        id
    }

    fn patch(&mut self, outs: Vec<usize>, target: usize) {
        for out in outs {
            match &mut self.states[out] {
                NfaState::Char(_, next) | NfaState::Assert(_, next) => *next = target,
                NfaState::Split(_, next) => {
                    if *next == usize::MAX {
                        *next = target;
                    }
                }
                NfaState::Match => {}
            }
        }
    }

    fn parse_alternation(&mut self) -> Option<Frag> {
        let mut current = self.parse_concat()?;
        while self.peek() == Some('|') {
            self.pos += 1;
            let rhs = self.parse_concat()?;
            let split = self.push_state(NfaState::Split(current.start, rhs.start));
            let mut outs = current.outs;
            outs.extend(rhs.outs);
            current = Frag { start: split, outs };
        }
        Some(current)
    }

    fn parse_concat(&mut self) -> Option<Frag> {
        let mut parts = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            parts.push(self.parse_quantified()?);
        }
        if parts.is_empty() {
            let id = self.push_state(NfaState::Assert(Assertion::NonWordBoundary, usize::MAX));
            // Empty branch always matches immediately via split to self-out.
            self.states[id] = NfaState::Split(usize::MAX, usize::MAX);
            return Some(Frag {
                start: id,
                outs: vec![id],
            });
        }
        let mut acc = parts.remove(0);
        for part in parts {
            self.patch(acc.outs, part.start);
            acc.outs = part.outs;
        }
        Some(acc)
    }

    fn parse_quantified(&mut self) -> Option<Frag> {
        let start_pos = self.pos;
        let atom = self.parse_atom()?;
        let (min, max) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => match self.try_parse_braces() {
                Some(bounds) => bounds,
                None => return Some(atom),
            },
            _ => return Some(atom),
        };
        // Consume optional lazy marker (`*?`, `+?`, `??`, `{m,n}?`).
        if self.peek() == Some('?') {
            self.pos += 1;
        }
        let end_pos = self.pos;
        let clone_atom = |parser: &mut RegexParser| -> Option<Frag> {
            let saved = parser.pos;
            parser.pos = start_pos;
            let frag = parser.parse_atom()?;
            parser.pos = saved;
            let _ = end_pos;
            Some(frag)
        };

        // Handle standard `*`, `+`, `?` directly on `atom` without re-parsing.
        if min == 0 && max == Some(1) {
            let split = self.push_state(NfaState::Split(atom.start, usize::MAX));
            let mut outs = atom.outs;
            outs.push(split);
            return Some(Frag { start: split, outs });
        }
        if min == 0 && max.is_none() {
            let split = self.push_state(NfaState::Split(atom.start, usize::MAX));
            self.patch(atom.outs, split);
            return Some(Frag {
                start: split,
                outs: vec![split],
            });
        }
        if min == 1 && max.is_none() {
            let split = self.push_state(NfaState::Split(atom.start, usize::MAX));
            self.patch(atom.outs, split);
            return Some(Frag {
                start: atom.start,
                outs: vec![split],
            });
        }

        // General `{m,n}` (bounded to prevent excessive expansion).
        let capped_min = min.min(32);
        let mut acc: Option<Frag> = None;
        for i in 0..capped_min {
            let copy = if i == 0 { atom.clone() } else { clone_atom(self)? };
            acc = Some(match acc {
                None => copy,
                Some(mut prev) => {
                    self.patch(prev.outs, copy.start);
                    prev.outs = copy.outs;
                    prev
                }
            });
        }
        match max {
            None => {
                let tail = if capped_min == 0 { atom } else { clone_atom(self)? };
                let split = self.push_state(NfaState::Split(tail.start, usize::MAX));
                self.patch(tail.outs, split);
                let tail_frag = Frag {
                    start: split,
                    outs: vec![split],
                };
                Some(match acc {
                    None => tail_frag,
                    Some(mut prev) => {
                        self.patch(prev.outs, tail_frag.start);
                        prev.outs = tail_frag.outs;
                        prev
                    }
                })
            }
            Some(max_val) => {
                let extra = max_val.min(32).saturating_sub(capped_min);
                for _ in 0..extra {
                    let copy = clone_atom(self)?;
                    let split = self.push_state(NfaState::Split(copy.start, usize::MAX));
                    let mut outs = copy.outs;
                    outs.push(split);
                    let opt_frag = Frag { start: split, outs };
                    acc = Some(match acc {
                        None => opt_frag,
                        Some(mut prev) => {
                            self.patch(prev.outs, opt_frag.start);
                            prev.outs = opt_frag.outs;
                            prev
                        }
                    });
                }
                acc.or_else(|| {
                    let split = self.push_state(NfaState::Split(usize::MAX, usize::MAX));
                    Some(Frag {
                        start: split,
                        outs: vec![split],
                    })
                })
            }
        }
    }

    fn try_parse_braces(&mut self) -> Option<(usize, Option<usize>)> {
        let saved = self.pos;
        self.next()?; // '{'
        let min = self.parse_decimal()?;
        match self.next() {
            Some('}') => Some((min, Some(min))),
            Some(',') => {
                if self.peek() == Some('}') {
                    self.next();
                    Some((min, None))
                } else {
                    let max = self.parse_decimal()?;
                    if self.next() == Some('}') && max >= min {
                        Some((min, Some(max)))
                    } else {
                        self.pos = saved;
                        None
                    }
                }
            }
            _ => {
                self.pos = saved;
                None
            }
        }
    }

    fn parse_decimal(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut value = 0usize;
        while let Some(ch) = self.peek() {
            if let Some(digit) = ch.to_digit(10) {
                value = value.saturating_mul(10).saturating_add(digit as usize);
                self.pos += 1;
            } else {
                break;
            }
        }
        (self.pos > start).then_some(value)
    }

    fn parse_atom(&mut self) -> Option<Frag> {
        let ch = self.next()?;
        match ch {
            '^' => {
                let id = self.push_state(NfaState::Assert(Assertion::Start, usize::MAX));
                Some(Frag {
                    start: id,
                    outs: vec![id],
                })
            }
            '$' => {
                let id = self.push_state(NfaState::Assert(Assertion::End, usize::MAX));
                Some(Frag {
                    start: id,
                    outs: vec![id],
                })
            }
            '.' => {
                let id = self.push_state(NfaState::Char(CharMatcher::Any, usize::MAX));
                Some(Frag {
                    start: id,
                    outs: vec![id],
                })
            }
            '(' => {
                if self.peek() == Some('?') {
                    self.pos += 1;
                    if self.peek() == Some(':') {
                        self.pos += 1;
                    } else if self.peek() == Some('i') {
                        self.pos += 1;
                        if self.peek() == Some(')') {
                            self.pos += 1;
                            let id = self.push_state(NfaState::Split(usize::MAX, usize::MAX));
                            return Some(Frag {
                                start: id,
                                outs: vec![id],
                            });
                        }
                    }
                }
                let inner = self.parse_alternation()?;
                if self.next() != Some(')') {
                    return None;
                }
                Some(inner)
            }
            '[' => {
                let matcher = self.parse_class()?;
                let id = self.push_state(NfaState::Char(matcher, usize::MAX));
                Some(Frag {
                    start: id,
                    outs: vec![id],
                })
            }
            '\\' => {
                let escaped = self.next()?;
                match escaped {
                    'b' => {
                        let id = self.push_state(NfaState::Assert(Assertion::WordBoundary, usize::MAX));
                        Some(Frag {
                            start: id,
                            outs: vec![id],
                        })
                    }
                    'B' => {
                        let id = self.push_state(NfaState::Assert(Assertion::NonWordBoundary, usize::MAX));
                        Some(Frag {
                            start: id,
                            outs: vec![id],
                        })
                    }
                    'd' => Some(self.char_frag(CharMatcher::Digit)),
                    'D' => Some(self.char_frag(CharMatcher::NonDigit)),
                    'w' => Some(self.char_frag(CharMatcher::Word)),
                    'W' => Some(self.char_frag(CharMatcher::NonWord)),
                    's' => Some(self.char_frag(CharMatcher::Space)),
                    'S' => Some(self.char_frag(CharMatcher::NonSpace)),
                    'n' => Some(self.char_frag(CharMatcher::Literal('\n'))),
                    'r' => Some(self.char_frag(CharMatcher::Literal('\r'))),
                    't' => Some(self.char_frag(CharMatcher::Literal('\t'))),
                    other => Some(self.char_frag(CharMatcher::Literal(other))),
                }
            }
            other => Some(self.char_frag(CharMatcher::Literal(other))),
        }
    }

    fn char_frag(&mut self, matcher: CharMatcher) -> Frag {
        let id = self.push_state(NfaState::Char(matcher, usize::MAX));
        Frag {
            start: id,
            outs: vec![id],
        }
    }

    fn parse_class(&mut self) -> Option<CharMatcher> {
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        while let Some(ch) = self.next() {
            if ch == ']' && !first {
                return Some(CharMatcher::Class { negated, items });
            }
            first = false;
            if ch == '\\' {
                let esc = self.next()?;
                match esc {
                    'd' => items.push(ClassItem::Digit),
                    'D' => items.push(ClassItem::NonDigit),
                    'w' => items.push(ClassItem::Word),
                    'W' => items.push(ClassItem::NonWord),
                    's' => items.push(ClassItem::Space),
                    'S' => items.push(ClassItem::NonSpace),
                    'n' => items.push(ClassItem::Single('\n')),
                    'r' => items.push(ClassItem::Single('\r')),
                    't' => items.push(ClassItem::Single('\t')),
                    other => items.push(ClassItem::Single(other)),
                }
                continue;
            }
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&c| c != ']') {
                self.pos += 1;
                let end = self.next()?;
                items.push(ClassItem::Range(ch, end));
            } else {
                items.push(ClassItem::Single(ch));
            }
        }
        None
    }
}

impl MiniRegex {
    fn compile(pattern: &str) -> Option<Self> {
        let mut parser = RegexParser::new(pattern);
        let frag = parser.parse_alternation()?;
        if parser.pos != parser.chars.len() {
            return None;
        }
        let match_state = parser.push_state(NfaState::Match);
        parser.patch(frag.outs, match_state);
        Some(Self {
            states: parser.states,
            start: frag.start,
        })
    }

    fn is_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let mut current = vec![false; self.states.len()];
        let mut next = vec![false; self.states.len()];
        let mut stack = Vec::new();

        for pos in 0..=chars.len() {
            self.add_state(&mut current, &mut stack, self.start, &chars, pos);
            if current
                .iter()
                .enumerate()
                .any(|(id, &active)| active && matches!(self.states[id], NfaState::Match))
            {
                return true;
            }
            let Some(&ch) = chars.get(pos) else {
                break;
            };
            next.fill(false);
            for (id, &active) in current.iter().enumerate() {
                if !active {
                    continue;
                }
                if let NfaState::Char(ref matcher, target) = self.states[id]
                    && target != usize::MAX
                    && matcher.matches(ch)
                {
                    self.add_state(&mut next, &mut stack, target, &chars, pos + 1);
                }
            }
            std::mem::swap(&mut current, &mut next);
        }
        false
    }

    fn add_state(&self, set: &mut [bool], stack: &mut Vec<usize>, start: usize, chars: &[char], pos: usize) {
        if start == usize::MAX || set[start] {
            return;
        }
        stack.push(start);
        while let Some(id) = stack.pop() {
            if id == usize::MAX || set[id] {
                continue;
            }
            set[id] = true;
            match self.states[id] {
                NfaState::Split(a, b) => {
                    if a != usize::MAX {
                        stack.push(a);
                    }
                    if b != usize::MAX && b != a {
                        stack.push(b);
                    }
                }
                NfaState::Assert(assertion, target) => {
                    let prev_word = pos
                        .checked_sub(1)
                        .and_then(|i| chars.get(i))
                        .is_some_and(|&c| is_word_char(c));
                    let next_word = chars.get(pos).is_some_and(|&c| is_word_char(c));
                    let ok = match assertion {
                        Assertion::Start => pos == 0,
                        Assertion::End => pos == chars.len(),
                        Assertion::WordBoundary => prev_word != next_word,
                        Assertion::NonWordBoundary => prev_word == next_word,
                    };
                    if ok && target != usize::MAX {
                        stack.push(target);
                    }
                }
                NfaState::Char(..) | NfaState::Match => {}
            }
        }
    }
}

#[cfg(test)]
mod hints_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page_bridge::a11y::{AccessibilityNodeData, AccessibilityNodeDetails};
    use crate::types::Rect;

    fn viewport() -> CssRect {
        CssRect {
            x: 0.0,
            y: 0.0,
            width: 1200.0,
            height: 800.0,
        }
    }

    fn sample_tree() -> A11yTree {
        let mut tree = A11yTree::new();
        let nodes = vec![
            AccessibilityNodeData {
                id: 1,
                parent_id: -1,
                child_ids: vec![2, 3, 4, 5, 6, 7],
                role: "document".to_owned(),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: 1200,
                    height: 800,
                },
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 2,
                parent_id: 1,
                role: "link".to_owned(),
                name: "Home Page".to_owned(),
                bounds: Rect {
                    x: 10,
                    y: 10,
                    width: 80,
                    height: 24,
                },
                details: Some(AccessibilityNodeDetails {
                    url: "https://example.com/home".to_owned(),
                    ..AccessibilityNodeDetails::default()
                }),
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 3,
                parent_id: 1,
                role: "link".to_owned(),
                name: "Next Page".to_owned(),
                bounds: Rect {
                    x: 100,
                    y: 10,
                    width: 80,
                    height: 24,
                },
                details: Some(AccessibilityNodeDetails {
                    url: "https://example.com/page/2?utm_source=x&page=2#top".to_owned(),
                    ..AccessibilityNodeDetails::default()
                }),
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 4,
                parent_id: 1,
                role: "link".to_owned(),
                name: "Previous".to_owned(),
                bounds: Rect {
                    x: 200,
                    y: 10,
                    width: 80,
                    height: 24,
                },
                details: Some(AccessibilityNodeDetails {
                    url: "https://example.com/page/0".to_owned(),
                    ..AccessibilityNodeDetails::default()
                }),
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 5,
                parent_id: 1,
                role: "textbox".to_owned(),
                name: "Search".to_owned(),
                is_editable: true,
                bounds: Rect {
                    x: 10,
                    y: 60,
                    width: 200,
                    height: 28,
                },
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 6,
                parent_id: 1,
                role: "textbox".to_owned(),
                name: "Email".to_owned(),
                is_editable: true,
                bounds: Rect {
                    x: 10,
                    y: 100,
                    width: 200,
                    height: 28,
                },
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 7,
                parent_id: 1,
                role: "link".to_owned(),
                name: "Offscreen".to_owned(),
                bounds: Rect {
                    x: 10,
                    y: 1500,
                    width: 80,
                    height: 24,
                },
                details: Some(AccessibilityNodeDetails {
                    url: "https://example.com/off".to_owned(),
                    ..AccessibilityNodeDetails::default()
                }),
                ..AccessibilityNodeData::default()
            },
        ];
        tree.update_tree(nodes, 1);
        tree
    }

    #[test]
    fn letter_labels_are_prefix_free_unique_and_respect_options() {
        for count in [1, 5, 9, 10, 50, 200] {
            let labels = generate_letter_labels(count, "asdf", 2, true, false);
            assert_eq!(labels.len(), count);
            for (i, a) in labels.iter().enumerate() {
                assert!(a.len() >= 2, "min_chars violated: {a}");
                for (j, b) in labels.iter().enumerate() {
                    if i != j {
                        assert!(!a.starts_with(b.as_str()), "prefix collision between {a} and {b}");
                    }
                }
            }
        }
        let upper = generate_letter_labels(4, "as", 1, true, true);
        assert!(upper.iter().all(|l| l.chars().all(|c| c.is_ascii_uppercase())));
        let ordered = generate_letter_labels(6, "abc", 1, false, false);
        assert_eq!(ordered[1].chars().next(), ordered[2].chars().next());
        let scattered = generate_letter_labels(6, "abc", 1, true, false);
        let first_three: HashSet<char> = scattered[..3].iter().filter_map(|l| l.chars().next()).collect();
        assert_eq!(first_three.len(), 3);
        assert!(scattered.windows(2).all(|w| w[0].chars().next() != w[1].chars().next()));
    }

    #[test]
    fn word_labels_are_unique_and_prefix_free() {
        let texts = [
            ("Home Page", Some("https://example.com/home")),
            ("Home Settings", Some("https://example.com/settings")),
            ("Next", None),
            ("Next", None),
        ];
        let dict = vec!["alpha".to_owned(), "bravo".to_owned()];
        let labels = generate_word_labels(&texts, &dict, 2, false);
        assert_eq!(labels.len(), 4);
        assert_eq!(labels[0], "home");
        assert_eq!(labels[1], "settin");
        assert_eq!(labels[2], "next");
        assert_eq!(labels[3], "alpha");
        for (i, a) in labels.iter().enumerate() {
            for (j, b) in labels.iter().enumerate() {
                if i != j {
                    assert!(!a.starts_with(b.as_str()), "prefix collision: {a} vs {b}");
                }
            }
        }
    }

    #[test]
    fn number_mode_filters_by_text_and_selects_by_digit() {
        let tree = sample_tree();
        let cfg = HintsConfig {
            mode: HintMode::Number,
            auto_follow: AutoFollow::FullMatch,
            ..HintsConfig::default()
        };
        let mut session = HintsSession::start(&tree, viewport(), HintGroup::Links, HintTarget::Yank, false, cfg);
        assert_eq!(session.badges().len(), 3);
        assert_eq!(session.handle_char('n', 0), HintKeyOutcome::Updated);
        assert_eq!(session.handle_char('e', 10), HintKeyOutcome::Updated);
        let badges = session.badges();
        assert_eq!(badges.len(), 1);
        assert_eq!(badges[0].label, "1");
        assert_eq!(badges[0].text, "Next Page");
        match session.handle_char('1', 20) {
            HintKeyOutcome::Resolved(HintResolution::Yank(url, false)) => {
                assert!(url.contains("/page/2"));
            }
            other => panic!("expected resolved yank, got {other:?}"),
        }
    }

    #[test]
    fn rapid_mode_timeout_and_auto_follow_modes() {
        let tree = sample_tree();
        let cfg = HintsConfig {
            mode: HintMode::Letter,
            chars: "asdf".to_owned(),
            min_chars: 1,
            auto_follow: AutoFollow::Always,
            auto_follow_timeout_ms: 100,
            hide_unmatched_rapid_hints: true,
            yank_ignored_parameters: vec!["utm_*".to_owned()],
            ..HintsConfig::default()
        };
        let mut session = HintsSession::start(&tree, viewport(), HintGroup::Links, HintTarget::TabBg, true, cfg);
        let first_label = session.badges()[0].label.clone();
        let mut last = HintKeyOutcome::Updated;
        for ch in first_label.chars() {
            last = session.handle_char(ch, 500);
        }
        assert_eq!(last, HintKeyOutcome::Updated);
        assert!(session.poll_timeout(550).is_none());
        match session.poll_timeout(600) {
            Some(HintKeyOutcome::Resolved(HintResolution::OpenUrl(url, OpenTarget::TabBg))) => {
                assert!(!url.contains("utm_source"));
            }
            other => panic!("expected delayed tab-bg open, got {other:?}"),
        }
        assert!(session.is_active(), "rapid session stays active");
        assert_eq!(session.badges().len(), 3);
    }

    #[test]
    fn paging_links_gi_and_tracking_param_stripping() {
        let tree = sample_tree();
        let next_patterns: Vec<String> = DEFAULT_NEXT_REGEXES.iter().map(|s| (*s).to_owned()).collect();
        let prev_patterns: Vec<String> = DEFAULT_PREV_REGEXES.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(
            find_paging_link(&tree, &next_patterns).as_deref(),
            Some("https://example.com/page/2?utm_source=x&page=2#top")
        );
        assert_eq!(
            find_paging_link(&tree, &prev_patterns).as_deref(),
            Some("https://example.com/page/0")
        );

        assert_eq!(nth_editable_input(&tree, 1, viewport()), Some(5));
        assert_eq!(nth_editable_input(&tree, 2, viewport()), Some(6));
        assert_eq!(nth_editable_input(&tree, 3, viewport()), None);

        let ignored = vec!["utm_*".to_owned(), "fbclid".to_owned()];
        assert_eq!(
            strip_ignored_params("https://example.com/p?utm_source=a&keep=1&fbclid=xyz#sec", &ignored),
            "https://example.com/p?keep=1#sec"
        );
        assert_eq!(
            strip_ignored_params("https://example.com/p?utm_campaign=z#top", &ignored),
            "https://example.com/p#top"
        );
        assert_eq!(
            strip_ignored_params("https://example.com/plain", &ignored),
            "https://example.com/plain"
        );
    }
}
