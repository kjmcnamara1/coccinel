/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Riptide hint coverage: label generation, filtering, auto-follow, rapid mode, targets, paging, `gi`, URL cleanup.

use std::collections::{BTreeMap, HashSet};

use super::*;
use crate::config::{Config, ConfigPaths};
use crate::contract::{ResolvedTheme, SettingValue};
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

struct Spec {
    id: i64,
    role: &'static str,
    name: &'static str,
    y: i32,
    url: Option<&'static str>,
    editable: bool,
    disabled: bool,
}

fn spec(id: i64, role: &'static str, name: &'static str, y: i32, url: Option<&'static str>) -> Spec {
    Spec {
        id,
        role,
        name,
        y,
        url,
        editable: false,
        disabled: false,
    }
}

fn build_tree(specs: &[Spec]) -> A11yTree {
    let mut nodes = vec![AccessibilityNodeData {
        id: 1,
        parent_id: -1,
        child_ids: specs.iter().map(|s| s.id).collect(),
        role: "document".to_owned(),
        bounds: Rect {
            x: 0,
            y: 0,
            width: 1200,
            height: 10000,
        },
        ..AccessibilityNodeData::default()
    }];
    for s in specs {
        nodes.push(AccessibilityNodeData {
            id: s.id,
            parent_id: 1,
            role: s.role.to_owned(),
            name: s.name.to_owned(),
            bounds: Rect {
                x: 10,
                y: s.y,
                width: 100,
                height: 20,
            },
            is_editable: s.editable,
            is_disabled: s.disabled,
            details: s.url.map(|url| AccessibilityNodeDetails {
                url: url.to_owned(),
                ..AccessibilityNodeDetails::default()
            }),
            ..AccessibilityNodeData::default()
        });
    }
    let mut tree = A11yTree::new();
    tree.update_tree(nodes, 1);
    tree
}

/// Links 2..=4, inputs 5 and 6, an image, a video, a button, plus an off-screen and a disabled link.
fn page() -> A11yTree {
    build_tree(&[
        spec(
            2,
            "link",
            "Home Page",
            10,
            Some("https://example.com/?utm_source=feed&id=1#top"),
        ),
        spec(3, "link", "Next Page", 40, Some("https://example.com/page/2")),
        spec(4, "link", "Previous", 70, Some("https://example.com/page/0")),
        Spec {
            editable: true,
            ..spec(5, "textbox", "Search", 100, None)
        },
        Spec {
            editable: true,
            ..spec(6, "textbox", "Email", 130, None)
        },
        spec(7, "image", "Logo", 160, None),
        spec(8, "video", "Clip", 190, None),
        spec(9, "button", "Submit", 220, None),
        spec(10, "link", "Far Away", 5000, Some("https://example.com/far")),
        Spec {
            disabled: true,
            ..spec(11, "link", "Disabled", 250, Some("https://example.com/disabled"))
        },
    ])
}

fn many_links(count: i64) -> A11yTree {
    let specs: Vec<Spec> = (0..count)
        .map(|i| {
            spec(
                100 + i,
                "link",
                "Item",
                (i * 30) as i32,
                Some("https://example.com/item"),
            )
        })
        .collect();
    // Distinct URLs are not needed: the URL dedupe bucket uses the position, which differs per link.
    build_tree(&specs)
}

fn config(mode: HintMode, auto_follow: AutoFollow) -> HintsConfig {
    HintsConfig {
        mode,
        auto_follow,
        ..HintsConfig::default()
    }
}

fn start(tree: &A11yTree, group: HintGroup, target: HintTarget, rapid: bool, cfg: HintsConfig) -> HintsSession {
    HintsSession::start(tree, viewport(), group, target, rapid, cfg)
}

fn labels(session: &HintsSession) -> Vec<String> {
    session.badges().into_iter().map(|b| b.label).collect()
}

fn node_ids(session: &HintsSession) -> Vec<i64> {
    session.badges().into_iter().map(|b| b.node_id).collect()
}

fn type_label(session: &mut HintsSession, label: &str) -> HintKeyOutcome {
    let mut last = HintKeyOutcome::Updated;
    for ch in label.chars() {
        last = session.handle_char(ch, 0);
    }
    last
}

fn label_of(session: &HintsSession, node_id: i64) -> String {
    session
        .badges()
        .into_iter()
        .find(|b| b.node_id == node_id)
        .map(|b| b.label)
        .expect("node has a badge")
}

fn label_node(session: &HintsSession, label: &str) -> i64 {
    session
        .badges()
        .into_iter()
        .find(|b| b.label == label)
        .map(|b| b.node_id)
        .expect("label has a badge")
}

fn assert_prefix_free_and_unique(labels: &[String]) {
    let unique: HashSet<&String> = labels.iter().collect();
    assert_eq!(unique.len(), labels.len(), "labels are not unique: {labels:?}");
    for (i, a) in labels.iter().enumerate() {
        for (j, b) in labels.iter().enumerate() {
            if i != j {
                assert!(!b.starts_with(a.as_str()), "{a:?} is a prefix of {b:?}");
            }
        }
    }
}

struct MockConfig {
    global: BTreeMap<String, SettingValue>,
    per_url: BTreeMap<String, SettingValue>,
}

impl MockConfig {
    fn new(global: &[(&str, SettingValue)]) -> Self {
        Self {
            global: global.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect(),
            per_url: BTreeMap::new(),
        }
    }
}

impl ConfigAccess for MockConfig {
    fn get(&self, name: &str) -> Option<SettingValue> {
        self.global.get(name).cloned()
    }

    fn get_for_url(&self, name: &str, _url: &str) -> Option<SettingValue> {
        self.per_url.get(name).cloned()
    }

    fn set(&mut self, name: &str, value: SettingValue, _pattern: Option<&str>) -> anyhow::Result<()> {
        self.global.insert(name.to_owned(), value);
        Ok(())
    }

    fn theme(&self) -> ResolvedTheme {
        ResolvedTheme::default()
    }
}

fn s(value: &str) -> SettingValue {
    SettingValue::String(value.to_owned())
}

fn list(values: &[&str]) -> SettingValue {
    SettingValue::StringList(values.iter().map(|v| (*v).to_owned()).collect())
}

// --- Setting names and configuration ---

#[test]
fn hint_mode_names_parse_with_aliases_and_fall_back_to_letter() {
    assert_eq!(HintMode::from_name("letter"), HintMode::Letter);
    assert_eq!(HintMode::from_name(" Number "), HintMode::Number);
    assert_eq!(HintMode::from_name("numeric"), HintMode::Number);
    assert_eq!(HintMode::from_name("WORD"), HintMode::Word);
    assert_eq!(HintMode::from_name("words"), HintMode::Word);
    assert_eq!(HintMode::from_name("bogus"), HintMode::Letter);
    assert_eq!(HintMode::from_name(""), HintMode::Letter);
}

#[test]
fn auto_follow_names_parse_with_aliases_and_fall_back_to_always() {
    assert_eq!(AutoFollow::from_name("always"), AutoFollow::Always);
    assert_eq!(AutoFollow::from_name("unique-match"), AutoFollow::UniqueMatch);
    assert_eq!(AutoFollow::from_name("unique_match"), AutoFollow::UniqueMatch);
    assert_eq!(AutoFollow::from_name("Unique"), AutoFollow::UniqueMatch);
    assert_eq!(AutoFollow::from_name("full-match"), AutoFollow::FullMatch);
    assert_eq!(AutoFollow::from_name("full"), AutoFollow::FullMatch);
    assert_eq!(AutoFollow::from_name("never"), AutoFollow::Never);
    assert_eq!(AutoFollow::from_name("false"), AutoFollow::Never);
    assert_eq!(AutoFollow::from_name("nonsense"), AutoFollow::Always);
}

#[test]
fn hints_config_from_schema_defaults_matches_riptide_defaults() {
    // `Config::new` does not touch the disk; the paths only need to be unique.
    let dir = std::env::temp_dir().join(format!("coccinel-hints-tests-{}", std::process::id()));
    let config = Config::new(ConfigPaths::from_dirs(dir.clone(), dir));
    let cfg = HintsConfig::from_config(&config, None);
    assert_eq!(cfg.mode, HintMode::Letter);
    assert_eq!(cfg.chars, "asdfghjkl");
    assert_eq!(cfg.min_chars, 1);
    assert!(cfg.scatter);
    assert!(!cfg.uppercase);
    assert_eq!(cfg.auto_follow, AutoFollow::UniqueMatch);
    assert_eq!(cfg.auto_follow_timeout_ms, 0);
    assert!(cfg.hide_unmatched_rapid_hints);
    assert!(cfg.next_regexes.iter().any(|r| r == r"\bnext\b"));
    assert!(cfg.prev_regexes.iter().any(|r| r == r"\bprev(ious)?\b"));
    assert!(cfg.yank_ignored_parameters.iter().any(|p| p == "utm_source"));
    assert!(cfg.yank_ignored_parameters.iter().any(|p| p == "ref"));
}

#[test]
fn hints_config_reads_every_setting_and_clamps_bad_values() {
    let config = MockConfig::new(&[
        ("hints.mode", s("word")),
        ("hints.chars", s("qwer")),
        ("hints.min_chars", SettingValue::Int(0)),
        ("hints.scatter", SettingValue::Bool(false)),
        ("hints.uppercase", SettingValue::Bool(true)),
        ("hints.auto_follow", s("never")),
        ("hints.auto_follow_timeout", SettingValue::Int(-50)),
        ("hints.hide_unmatched_rapid_hints", SettingValue::Bool(false)),
        ("hints.dictionary", list(&["alpha", "beta"])),
        ("hints.next_regexes", list(&["forward"])),
        ("hints.prev_regexes", list(&["backward"])),
        ("url.yank_ignored_parameters", list(&["fbclid"])),
    ]);
    let cfg = HintsConfig::from_config(&config, None);
    assert_eq!(cfg.mode, HintMode::Word);
    assert_eq!(cfg.chars, "qwer");
    assert_eq!(cfg.min_chars, 1, "min_chars is clamped to at least 1");
    assert!(!cfg.scatter);
    assert!(cfg.uppercase);
    assert_eq!(cfg.auto_follow, AutoFollow::Never);
    assert_eq!(cfg.auto_follow_timeout_ms, 0, "negative timeouts clamp to zero");
    assert!(!cfg.hide_unmatched_rapid_hints);
    assert_eq!(cfg.dictionary, vec!["alpha".to_owned(), "beta".to_owned()]);
    assert_eq!(cfg.next_regexes, vec!["forward".to_owned()]);
    assert_eq!(cfg.prev_regexes, vec!["backward".to_owned()]);
    assert_eq!(cfg.yank_ignored_parameters, vec!["fbclid".to_owned()]);
}

#[test]
fn hints_config_keeps_default_chars_when_setting_is_empty_or_wrong_type() {
    let config = MockConfig::new(&[
        ("hints.chars", s("")),
        ("hints.mode", SettingValue::Int(3)),
        ("hints.min_chars", s("five")),
    ]);
    let cfg = HintsConfig::from_config(&config, None);
    assert_eq!(cfg, HintsConfig::default());
}

#[test]
fn hints_config_per_url_value_wins_over_global() {
    let mut config = MockConfig::new(&[("hints.mode", s("letter")), ("hints.chars", s("asdf"))]);
    config.per_url.insert("hints.mode".to_owned(), s("number"));
    let scoped = HintsConfig::from_config(&config, Some("https://example.com/"));
    assert_eq!(scoped.mode, HintMode::Number);
    assert_eq!(scoped.chars, "asdf", "unscoped settings fall back to the global value");
    assert_eq!(HintsConfig::from_config(&config, None).mode, HintMode::Letter);
}

// --- Letter labels ---

#[test]
fn letter_labels_with_zero_count_are_empty() {
    assert!(generate_letter_labels(0, "asdf", 1, true, false).is_empty());
}

#[test]
fn letter_labels_use_single_characters_while_they_suffice() {
    assert_eq!(
        generate_letter_labels(4, "asdfghjkl", 1, false, false),
        vec!["a", "s", "d", "f"]
    );
    assert_eq!(generate_letter_labels(9, "asdfghjkl", 1, true, false).len(), 9);
    assert!(
        generate_letter_labels(9, "asdfghjkl", 1, true, false)
            .iter()
            .all(|l| l.chars().count() == 1)
    );
}

#[test]
fn letter_labels_grow_only_as_long_as_needed() {
    let labels = generate_letter_labels(10, "asdfghjkl", 1, false, false);
    assert_eq!(labels.len(), 10);
    assert!(labels.iter().all(|l| l.chars().count() <= 2));
    // 81 two-character labels fit a nine-character alphabet; the 82nd needs a third character.
    assert!(
        generate_letter_labels(81, "asdfghjkl", 2, false, false)
            .iter()
            .all(|l| l.chars().count() == 2)
    );
    assert!(
        generate_letter_labels(82, "asdfghjkl", 1, false, false)
            .iter()
            .any(|l| l.chars().count() == 3)
    );
}

#[test]
fn letter_labels_are_unique_prefix_free_and_from_the_alphabet_for_many_counts() {
    for chars in ["asdfghjkl", "ab", "abc", "qwertyuiop"] {
        for count in [1, 2, 3, 5, 9, 10, 26, 27, 100, 250] {
            for scatter in [false, true] {
                let labels = generate_letter_labels(count, chars, 1, scatter, false);
                assert_eq!(labels.len(), count, "{chars} {count}");
                assert_prefix_free_and_unique(&labels);
                assert!(labels.iter().all(|l| l.chars().all(|c| chars.contains(c))));
            }
        }
    }
}

#[test]
fn letter_labels_honor_min_chars() {
    let labels = generate_letter_labels(5, "asdf", 3, true, false);
    assert_eq!(labels.len(), 5);
    assert!(labels.iter().all(|l| l.chars().count() == 3));
    assert_prefix_free_and_unique(&labels);
}

#[test]
fn letter_labels_uppercase_option_uppercases_labels() {
    let labels = generate_letter_labels(12, "asdf", 1, true, true);
    assert!(labels.iter().all(|l| l.chars().all(|c| c.is_ascii_uppercase())));
    assert_prefix_free_and_unique(&labels);
}

#[test]
fn letter_labels_ignore_repeated_alphabet_characters() {
    let labels = generate_letter_labels(3, "aabb", 1, false, false);
    assert_prefix_free_and_unique(&labels);
    assert!(labels.iter().all(|l| l.chars().all(|c| c == 'a' || c == 'b')));
    assert_eq!(generate_letter_labels(2, "aAbB", 1, false, false), vec!["a", "b"]);
}

#[test]
fn letter_labels_fall_back_to_default_alphabet_when_empty() {
    assert_eq!(generate_letter_labels(3, "", 1, false, false), vec!["a", "s", "d"]);
}

#[test]
fn letter_labels_from_single_effective_character_stay_prefix_free() {
    // "aA" passes the two-distinct-characters validation but folds to a single character.
    for count in [2, 9, 10, 12, 100] {
        let labels = generate_letter_labels(count, "aA", 1, true, false);
        assert_eq!(labels.len(), count);
        assert_prefix_free_and_unique(&labels);
    }
    assert_eq!(generate_letter_labels(1, "a", 2, true, false), vec!["aa"]);
}

#[test]
fn scatter_spreads_first_characters_and_disabled_scatter_keeps_order() {
    let ordered = generate_letter_labels(6, "abc", 1, false, false);
    assert_eq!(ordered, vec!["c", "aa", "ab", "ac", "ba", "bb"]);
    let scattered = generate_letter_labels(6, "abc", 1, true, false);
    let mut sorted_a = ordered.clone();
    let mut sorted_b = scattered.clone();
    sorted_a.sort();
    sorted_b.sort();
    assert_eq!(sorted_a, sorted_b, "scatter only reorders labels");
    let first_three: HashSet<char> = scattered[..3].iter().filter_map(|l| l.chars().next()).collect();
    assert_eq!(
        first_three.len(),
        3,
        "the first labels start with distinct characters: {scattered:?}"
    );
}

// --- Number and word labels ---

#[test]
fn number_labels_count_from_one() {
    assert!(generate_number_labels(0).is_empty());
    assert_eq!(generate_number_labels(3), vec!["1", "2", "3"]);
    assert_eq!(generate_number_labels(12).last().map(String::as_str), Some("12"));
}

#[test]
fn word_labels_prefer_words_from_text_then_url_and_truncate_to_six_chars() {
    let labels = generate_word_labels(
        &[
            ("Documentation", None),
            ("", Some("https://news.example/")),
            ("a b", Some("https://x.y/zz")),
        ],
        &[],
        2,
        false,
    );
    assert_eq!(labels[0], "docume");
    assert_eq!(labels[1], "https");
    // "a" and "b" are below min_chars, so the URL words are tried.
    assert!(!labels[2].is_empty());
    assert_prefix_free_and_unique(&labels);
}

#[test]
fn word_labels_fall_back_to_dictionary_then_generated_tags() {
    let dictionary = vec!["zebra".to_owned(), "yak".to_owned(), "x".to_owned()];
    let labels = generate_word_labels(&[("", None), ("", None), ("", None), ("", None)], &dictionary, 2, false);
    assert_eq!(&labels[..2], &["zebra".to_owned(), "yak".to_owned()]);
    // "x" is shorter than the minimum, so generated tags follow.
    assert!(labels[2..].iter().all(|l| l.chars().count() >= 2));
    assert_prefix_free_and_unique(&labels);
}

#[test]
fn word_labels_stay_unique_and_prefix_free_for_repeated_text() {
    let texts: Vec<(&str, Option<&str>)> = (0..60).map(|_| ("Read more", None)).collect();
    let labels = generate_word_labels(&texts, &[], 1, false);
    assert_eq!(labels.len(), 60);
    assert_prefix_free_and_unique(&labels);
    assert!(
        labels.iter().all(|l| l.chars().count() >= 2),
        "word labels are at least two characters"
    );
}

#[test]
fn word_labels_respect_min_chars_and_uppercase() {
    let labels = generate_word_labels(&[("go to top", None), ("hi", None)], &[], 3, true);
    assert_eq!(labels[0], "TOP");
    assert!(labels.iter().all(|l| l.chars().count() >= 3));
    assert!(labels.iter().all(|l| l.chars().all(|c| !c.is_lowercase())));
}

// --- Targets, groups and viewport filtering ---

#[test]
fn all_group_hints_clickable_visible_enabled_elements_in_document_order() {
    let tree = page();
    let session = start(&tree, HintGroup::All, HintTarget::Normal, false, HintsConfig::default());
    assert!(session.is_active());
    // Image and video are not clickable; the off-screen and disabled links are skipped.
    assert_eq!(node_ids(&session), vec![2, 3, 4, 5, 6, 9]);
    assert_prefix_free_and_unique(&labels(&session));
}

#[test]
fn group_filters_select_links_inputs_images_and_media() {
    let tree = page();
    let ids = |group| node_ids(&start(&tree, group, HintTarget::Normal, false, HintsConfig::default()));
    assert_eq!(ids(HintGroup::Links), vec![2, 3, 4]);
    assert_eq!(ids(HintGroup::Inputs), vec![5, 6]);
    assert_eq!(ids(HintGroup::Images), vec![7]);
    assert_eq!(ids(HintGroup::Media), vec![8]);
}

#[test]
fn custom_group_matches_role_aliases_and_free_text() {
    let tree = page();
    let ids = |sel: &str| {
        node_ids(&start(
            &tree,
            HintGroup::Custom(sel.to_owned()),
            HintTarget::Normal,
            false,
            HintsConfig::default(),
        ))
    };
    assert_eq!(ids("a"), vec![2, 3, 4]);
    assert_eq!(ids("button"), vec![9]);
    assert_eq!(ids("img"), vec![7]);
    assert_eq!(ids("input"), vec![5, 6]);
    assert_eq!(
        ids("blocks"),
        vec![7],
        "blocks are boxes such as images, not links or inputs"
    );
    assert_eq!(ids("page/2"), vec![3], "free text matches URLs");
    assert_eq!(ids("EMAIL"), vec![6], "free text matching ignores case");
    assert!(ids("no-such-thing").is_empty());
}

#[test]
fn session_without_candidates_is_inactive_and_cancels_keys() {
    let tree = build_tree(&[spec(2, "link", "Hidden", 9000, Some("https://example.com/"))]);
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Normal,
        false,
        HintsConfig::default(),
    );
    assert!(!session.is_active());
    assert!(session.badges().is_empty());
    assert_eq!(session.handle_char('a', 0), HintKeyOutcome::Cancelled);
    assert_eq!(session.confirm(), HintKeyOutcome::Cancelled);
    assert_eq!(session.handle_backspace(), HintKeyOutcome::Cancelled);
}

#[test]
fn viewport_filtering_follows_the_viewport_rect() {
    let tree = page();
    let scrolled = CssRect {
        x: 0.0,
        y: 4990.0,
        width: 1200.0,
        height: 800.0,
    };
    let session = HintsSession::start(
        &tree,
        scrolled,
        HintGroup::Links,
        HintTarget::Normal,
        false,
        HintsConfig::default(),
    );
    assert_eq!(node_ids(&session), vec![10]);
}

#[test]
fn elements_sharing_a_rect_get_one_hint() {
    let mut tree_specs = vec![spec(2, "link", "One", 10, Some("https://example.com/a"))];
    tree_specs.push(spec(3, "link", "Two", 10, Some("https://example.com/b")));
    let tree = build_tree(&tree_specs);
    let session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Normal,
        false,
        HintsConfig::default(),
    );
    assert_eq!(node_ids(&session), vec![2]);
}

fn resolve(target: HintTarget, node_id: i64) -> HintResolution {
    let tree = page();
    let cfg = HintsConfig {
        yank_ignored_parameters: vec!["utm_*".to_owned()],
        ..HintsConfig::default()
    };
    let mut session = start(&tree, HintGroup::All, target, false, cfg);
    let label = label_of(&session, node_id);
    match type_label(&mut session, &label) {
        HintKeyOutcome::Resolved(resolution) => {
            assert!(!session.is_active(), "non-rapid sessions end after following a hint");
            resolution
        }
        other => panic!("expected a resolution, got {other:?}"),
    }
}

#[test]
fn every_hint_target_produces_its_action() {
    let link = "https://example.com/?id=1#top";
    let rect = CssRect {
        x: 10.0,
        y: 10.0,
        width: 100.0,
        height: 20.0,
    };
    assert_eq!(resolve(HintTarget::Normal, 2), HintResolution::ClickAt(rect));
    assert_eq!(resolve(HintTarget::Normal, 5), HintResolution::FocusNode(5));
    assert_eq!(
        resolve(HintTarget::Tab, 2),
        HintResolution::OpenUrl(link.to_owned(), OpenTarget::Tab)
    );
    assert_eq!(
        resolve(HintTarget::TabFg, 2),
        HintResolution::OpenUrl(link.to_owned(), OpenTarget::Tab)
    );
    assert_eq!(
        resolve(HintTarget::TabBg, 2),
        HintResolution::OpenUrl(link.to_owned(), OpenTarget::TabBg)
    );
    assert_eq!(
        resolve(HintTarget::Window, 2),
        HintResolution::OpenUrl(link.to_owned(), OpenTarget::Window)
    );
    assert_eq!(
        resolve(HintTarget::Private, 2),
        HintResolution::OpenUrl(link.to_owned(), OpenTarget::Private)
    );
    assert_eq!(
        resolve(HintTarget::Yank, 2),
        HintResolution::Yank(link.to_owned(), false)
    );
    assert_eq!(
        resolve(HintTarget::YankPrimary, 2),
        HintResolution::Yank(link.to_owned(), true)
    );
    assert_eq!(
        resolve(HintTarget::Download, 2),
        HintResolution::Download(link.to_owned())
    );
    assert_eq!(resolve(HintTarget::Hover, 2), HintResolution::HoverAt(rect));
    assert_eq!(resolve(HintTarget::RightClick, 2), HintResolution::RightClickAt(rect));
    assert_eq!(resolve(HintTarget::Delete, 2), HintResolution::DeleteNode(2));
    assert_eq!(
        resolve(HintTarget::LuaCallback(42), 2),
        HintResolution::LuaPicked {
            request_id: 42,
            url: Some(link.to_owned()),
            text: "Home Page".to_owned(),
        }
    );
}

#[test]
fn url_targets_on_elements_without_url_click_instead() {
    let rect = CssRect {
        x: 10.0,
        y: 220.0,
        width: 100.0,
        height: 20.0,
    };
    for target in [
        HintTarget::Tab,
        HintTarget::TabFg,
        HintTarget::TabBg,
        HintTarget::Window,
        HintTarget::Private,
    ] {
        assert_eq!(resolve(target, 9), HintResolution::ClickAt(rect), "{target:?}");
    }
    assert_eq!(
        resolve(HintTarget::Yank, 9),
        HintResolution::Yank("Submit".to_owned(), false),
        "yanking an element without a URL yanks its text"
    );
    assert_eq!(
        resolve(HintTarget::Download, 9),
        HintResolution::Download("Submit".to_owned())
    );
}

#[test]
fn session_reports_group_target_and_rapid_flag() {
    let tree = page();
    let session = start(&tree, HintGroup::Links, HintTarget::Yank, true, HintsConfig::default());
    assert_eq!(session.group(), &HintGroup::Links);
    assert_eq!(session.target(), HintTarget::Yank);
    assert!(session.is_rapid());
}

// --- Filtering as keys are typed ---

#[test]
fn typing_a_label_prefix_narrows_badges_and_marks_matched_length() {
    let tree = many_links(20);
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Normal,
        false,
        config(HintMode::Letter, AutoFollow::UniqueMatch),
    );
    let all = labels(&session);
    assert_eq!(all.len(), 20);
    let first = all.iter().find(|l| l.chars().count() == 2).unwrap().clone();
    let prefix = first.chars().next().unwrap();
    assert_eq!(session.handle_char(prefix, 0), HintKeyOutcome::Updated);
    assert_eq!(session.filter(), prefix.to_string());
    let visible = session.badges();
    assert!(!visible.is_empty());
    assert!(
        visible
            .iter()
            .all(|b| b.label.starts_with(prefix) && b.matched_len == 1)
    );
    assert!(visible.len() < all.len());
}

#[test]
fn typing_a_char_with_no_match_is_rejected_and_keeps_the_filter() {
    let tree = page();
    let mut session = start(&tree, HintGroup::All, HintTarget::Normal, false, HintsConfig::default());
    assert_eq!(session.handle_char('z', 0), HintKeyOutcome::NoMatch);
    assert_eq!(session.filter(), "");
    assert!(session.is_active());
}

#[test]
fn uppercase_labels_accept_lowercase_input() {
    let tree = page();
    let cfg = HintsConfig {
        uppercase: true,
        ..HintsConfig::default()
    };
    let mut session = start(&tree, HintGroup::Links, HintTarget::Yank, false, cfg);
    let label = label_of(&session, 3);
    assert!(label.chars().all(|c| c.is_ascii_uppercase()));
    assert!(matches!(
        type_label(&mut session, &label.to_lowercase()),
        HintKeyOutcome::Resolved(HintResolution::Yank(url, false)) if url == "https://example.com/page/2"
    ));
}

#[test]
fn backspace_removes_the_last_char_then_cancels_when_empty() {
    let tree = many_links(20);
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Normal,
        false,
        config(HintMode::Letter, AutoFollow::UniqueMatch),
    );
    let total = session.badges().len();
    session.handle_char('a', 0);
    assert!(session.badges().len() < total);
    assert_eq!(session.handle_backspace(), HintKeyOutcome::Updated);
    assert_eq!(session.badges().len(), total);
    assert_eq!(session.handle_backspace(), HintKeyOutcome::Cancelled);
    assert!(!session.is_active());
}

#[test]
fn confirm_follows_exact_or_first_match() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Yank,
        false,
        config(HintMode::Letter, AutoFollow::Never),
    );
    // With no filter, Return follows the first hint.
    assert_eq!(
        session.confirm(),
        HintKeyOutcome::Resolved(HintResolution::Yank(
            "https://example.com/?utm_source=feed&id=1#top".to_owned(),
            false
        ))
    );
}

#[test]
fn cancel_deactivates_and_clears_filters() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Normal,
        false,
        HintsConfig::default(),
    );
    session.cancel();
    assert!(!session.is_active());
    assert_eq!(session.filter(), "");
    assert_eq!(session.handle_char('a', 0), HintKeyOutcome::Cancelled);
}

// --- Auto-follow modes and timeout ---

#[test]
fn auto_follow_never_waits_for_return_even_on_full_label() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Yank,
        false,
        config(HintMode::Letter, AutoFollow::Never),
    );
    let label = label_of(&session, 4);
    assert_eq!(type_label(&mut session, &label), HintKeyOutcome::Updated);
    assert_eq!(
        session.confirm(),
        HintKeyOutcome::Resolved(HintResolution::Yank("https://example.com/page/0".to_owned(), false))
    );
}

#[test]
fn auto_follow_unique_and_full_match_follow_complete_letter_labels() {
    for mode in [AutoFollow::UniqueMatch, AutoFollow::FullMatch, AutoFollow::Always] {
        let tree = many_links(20);
        let mut session = start(
            &tree,
            HintGroup::Links,
            HintTarget::Delete,
            false,
            config(HintMode::Letter, mode),
        );
        let label = labels(&session).into_iter().find(|l| l.chars().count() == 2).unwrap();
        let node = label_node(&session, &label);
        let mut chars = label.chars();
        assert_eq!(
            session.handle_char(chars.next().unwrap(), 0),
            HintKeyOutcome::Updated,
            "{mode:?}"
        );
        assert_eq!(
            session.handle_char(chars.next().unwrap(), 0),
            HintKeyOutcome::Resolved(HintResolution::DeleteNode(node)),
            "{mode:?}"
        );
    }
}

#[test]
fn auto_follow_timeout_defers_the_follow_until_the_deadline() {
    let tree = page();
    let cfg = HintsConfig {
        auto_follow_timeout_ms: 200,
        ..config(HintMode::Letter, AutoFollow::UniqueMatch)
    };
    let mut session = start(&tree, HintGroup::Links, HintTarget::Delete, false, cfg);
    let label = label_of(&session, 3);
    assert_eq!(
        session.handle_char(label.chars().next().unwrap(), 1000),
        HintKeyOutcome::Updated
    );
    assert_eq!(session.pending_deadline_ms(), Some(1200));
    assert_eq!(session.poll_timeout(1199), None);
    assert_eq!(
        session.poll_timeout(1200),
        Some(HintKeyOutcome::Resolved(HintResolution::DeleteNode(3)))
    );
    assert_eq!(session.pending_deadline_ms(), None);
    assert_eq!(session.poll_timeout(5000), None);
}

#[test]
fn further_input_or_backspace_cancels_a_pending_follow() {
    let tree = page();
    let cfg = HintsConfig {
        auto_follow_timeout_ms: 200,
        ..config(HintMode::Letter, AutoFollow::UniqueMatch)
    };
    let mut session = start(&tree, HintGroup::Links, HintTarget::Delete, false, cfg);
    let label = label_of(&session, 3);
    session.handle_char(label.chars().next().unwrap(), 0);
    assert!(session.pending_deadline_ms().is_some());
    session.handle_backspace();
    assert_eq!(session.pending_deadline_ms(), None);
    assert_eq!(session.poll_timeout(10_000), None);
}

// --- Number mode ---

#[test]
fn number_mode_needs_more_digits_when_a_label_is_a_prefix_of_others() {
    let tree = many_links(12);
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Delete,
        false,
        config(HintMode::Number, AutoFollow::UniqueMatch),
    );
    assert_eq!(labels(&session), generate_number_labels(12));
    assert_eq!(
        session.handle_char('1', 0),
        HintKeyOutcome::Updated,
        "1, 10, 11 and 12 still match"
    );
    assert_eq!(session.badges().len(), 4);
    assert_eq!(
        session.handle_char('2', 0),
        HintKeyOutcome::Resolved(HintResolution::DeleteNode(111))
    );
}

#[test]
fn number_mode_return_follows_the_exact_short_label() {
    let tree = many_links(12);
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Delete,
        false,
        config(HintMode::Number, AutoFollow::UniqueMatch),
    );
    session.handle_char('1', 0);
    assert_eq!(
        session.confirm(),
        HintKeyOutcome::Resolved(HintResolution::DeleteNode(100))
    );
}

#[test]
fn number_mode_text_filter_narrows_and_renumbers_from_one() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Yank,
        false,
        config(HintMode::Number, AutoFollow::Never),
    );
    assert_eq!(labels(&session), vec!["1", "2", "3"]);
    // Only "Previous" contains a "v", in its text or its URL.
    assert_eq!(session.handle_char('v', 0), HintKeyOutcome::Updated);
    assert_eq!(session.filter(), "v");
    assert_eq!(node_ids(&session), vec![4]);
    assert_eq!(labels(&session), vec!["1"]);
    assert_eq!(session.handle_char('1', 0), HintKeyOutcome::Updated);
    assert!(matches!(
        session.confirm(),
        HintKeyOutcome::Resolved(HintResolution::Yank(url, false)) if url == "https://example.com/page/0"
    ));
}

#[test]
fn number_mode_unique_match_follows_when_text_leaves_one_element() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Delete,
        false,
        config(HintMode::Number, AutoFollow::UniqueMatch),
    );
    assert_eq!(
        session.handle_char('v', 0),
        HintKeyOutcome::Resolved(HintResolution::DeleteNode(4))
    );
}

#[test]
fn number_mode_text_filter_matches_urls_and_every_space_separated_token() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Delete,
        false,
        config(HintMode::Number, AutoFollow::Never),
    );
    type_label(&mut session, "utm");
    assert_eq!(node_ids(&session), vec![2], "text filter searches URLs");
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Delete,
        false,
        config(HintMode::Number, AutoFollow::Never),
    );
    type_label(&mut session, "page ne");
    assert_eq!(node_ids(&session), vec![3]);
}

#[test]
fn number_mode_unmatched_text_is_undone_and_backspace_restores_numbering() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Delete,
        false,
        config(HintMode::Number, AutoFollow::Never),
    );
    session.handle_char('n', 0);
    assert_eq!(node_ids(&session), vec![3]);
    assert_eq!(session.handle_char('q', 0), HintKeyOutcome::NoMatch);
    assert_eq!(session.filter(), "n");
    assert_eq!(
        session.handle_char('!', 0),
        HintKeyOutcome::NoMatch,
        "punctuation is not a filter key"
    );
    assert_eq!(session.handle_backspace(), HintKeyOutcome::Updated);
    assert_eq!(labels(&session), vec!["1", "2", "3"]);
}

// --- Rapid mode ---

#[test]
fn rapid_mode_stays_active_and_resets_filters_after_each_follow() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::TabBg,
        true,
        config(HintMode::Letter, AutoFollow::UniqueMatch),
    );
    for (node, url) in [
        (3, "https://example.com/page/2"),
        (4, "https://example.com/page/0"),
        (3, "https://example.com/page/2"),
    ] {
        let label = label_of(&session, node);
        assert_eq!(
            type_label(&mut session, &label),
            HintKeyOutcome::Resolved(HintResolution::OpenUrl(url.to_owned(), OpenTarget::TabBg))
        );
        assert!(session.is_active());
        assert_eq!(session.filter(), "");
        assert_eq!(session.badges().len(), 3);
    }
}

#[test]
fn rapid_mode_hide_unmatched_setting_controls_unmatched_badges() {
    let tree = many_links(20);
    for hide in [true, false] {
        let cfg = HintsConfig {
            hide_unmatched_rapid_hints: hide,
            ..config(HintMode::Letter, AutoFollow::UniqueMatch)
        };
        let mut session = start(&tree, HintGroup::Links, HintTarget::TabBg, true, cfg);
        let two_char = labels(&session).into_iter().find(|l| l.chars().count() == 2).unwrap();
        session.handle_char(two_char.chars().next().unwrap(), 0);
        let badges = session.badges();
        if hide {
            assert!(badges.len() < 20);
        } else {
            assert_eq!(badges.len(), 20);
            assert!(badges.iter().any(|b| b.matched_len == 0));
        }
    }
}

#[test]
fn rapid_number_mode_renumbers_after_text_filter_is_cleared() {
    let tree = page();
    let mut session = start(
        &tree,
        HintGroup::Links,
        HintTarget::Yank,
        true,
        config(HintMode::Number, AutoFollow::UniqueMatch),
    );
    // Only "Next Page" contains an "n" in its text or URL.
    assert!(matches!(
        session.handle_char('n', 0),
        HintKeyOutcome::Resolved(HintResolution::Yank(url, false)) if url == "https://example.com/page/2"
    ));
    assert!(session.is_active());
    assert_eq!(labels(&session), vec!["1", "2", "3"]);
}

// --- Paging links (`]]` / `[[`) ---

fn defaults(patterns: &[&str]) -> Vec<String> {
    patterns.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn paging_finds_next_and_previous_links_with_default_patterns() {
    let tree = page();
    assert_eq!(
        find_paging_link(&tree, &defaults(DEFAULT_NEXT_REGEXES)).as_deref(),
        Some("https://example.com/page/2")
    );
    assert_eq!(
        find_paging_link(&tree, &defaults(DEFAULT_PREV_REGEXES)).as_deref(),
        Some("https://example.com/page/0")
    );
}

#[test]
fn paging_patterns_match_case_insensitively_on_word_boundaries() {
    let tree = build_tree(&[
        spec(2, "link", "Nextcloud", 10, Some("https://example.com/cloud")),
        spec(3, "link", "Preview", 40, Some("https://example.com/preview")),
        spec(4, "link", "NEXT »", 70, Some("https://example.com/2")),
        spec(5, "link", "« previous", 100, Some("https://example.com/0")),
    ]);
    assert_eq!(
        find_paging_link(&tree, &defaults(&[r"\bnext\b"])).as_deref(),
        Some("https://example.com/2")
    );
    assert_eq!(
        find_paging_link(&tree, &defaults(&[r"\bprev(ious)?\b"])).as_deref(),
        Some("https://example.com/0")
    );
}

#[test]
fn paging_tries_patterns_in_order_before_document_order() {
    let tree = build_tree(&[
        spec(2, "link", "More stories", 10, Some("https://example.com/more")),
        spec(3, "link", "Next", 40, Some("https://example.com/next")),
    ]);
    assert_eq!(
        find_paging_link(&tree, &defaults(&[r"\bnext\b", r"\bmore\b"])).as_deref(),
        Some("https://example.com/next")
    );
    assert_eq!(
        find_paging_link(&tree, &defaults(&[r"\bmore\b", r"\bnext\b"])).as_deref(),
        Some("https://example.com/more")
    );
}

#[test]
fn paging_skips_disabled_links_invalid_patterns_and_returns_none_without_match() {
    let tree = build_tree(&[
        Spec {
            disabled: true,
            ..spec(2, "link", "Next", 10, Some("https://example.com/disabled"))
        },
        spec(3, "link", "Next", 40, Some("https://example.com/enabled")),
    ]);
    assert_eq!(
        find_paging_link(&tree, &defaults(&["(unbalanced", r"\bnext\b"])).as_deref(),
        Some("https://example.com/enabled")
    );
    assert_eq!(find_paging_link(&tree, &[]), None);
    assert_eq!(find_paging_link(&tree, &defaults(&["("])), None);
    assert_eq!(find_paging_link(&tree, &defaults(&[r"\bolder\b"])), None);
}

#[test]
fn mini_regex_supports_the_syntax_used_by_paging_patterns() {
    let m = |pattern: &str, text: &str| MiniRegex::compile(pattern).expect("pattern compiles").is_match(text);
    assert!(m("next|more", "load more"));
    assert!(m("^next$", "Next"));
    assert!(!m("^next$", "next page"));
    assert!(m("colou?r", "color"));
    assert!(m("colou?r", "colour"));
    assert!(m("ab+c", "abbbc"));
    assert!(!m("ab+c", "ac"));
    assert!(m("ab*c", "ac"));
    assert!(m(r"\d{2,3}", "page 42"));
    assert!(!m(r"^\d{2,3}$", "4"));
    assert!(m("[a-c]x", "bx"));
    assert!(!m("[^a-c]x", "bx"));
    assert!(m(r"\.", "a.b"));
    assert!(!m(r"\.", "ab"));
    assert!(m(r"(?:pre|ne)xt", "next"));
    // `\b` follows standard semantics: there is no boundary between a space and a non-word character.
    assert!(!m(r"\b[<←«]", "« back"));
    assert!(m(r"\b[<←«]", "a«"));
    assert!(m("»", "Next »"));
    assert!(MiniRegex::compile("[abc").is_none());
    assert!(MiniRegex::compile("a)").is_none());
}

// --- `gi` focus input ---

#[test]
fn nth_editable_input_counts_visible_enabled_inputs() {
    let tree = build_tree(&[
        Spec {
            editable: true,
            ..spec(2, "textbox", "First", 10, None)
        },
        Spec {
            editable: true,
            disabled: true,
            ..spec(3, "textbox", "Disabled", 40, None)
        },
        Spec {
            editable: true,
            ..spec(4, "textbox", "Off screen", 4000, None)
        },
        Spec {
            editable: true,
            ..spec(5, "textbox", "Second", 70, None)
        },
    ]);
    assert_eq!(nth_editable_input(&tree, 1, viewport()), Some(2));
    assert_eq!(
        nth_editable_input(&tree, 0, viewport()),
        Some(2),
        "a zero count means the first input"
    );
    assert_eq!(nth_editable_input(&tree, 2, viewport()), Some(5));
    assert_eq!(nth_editable_input(&tree, 3, viewport()), None);
    assert_eq!(nth_editable_input(&build_tree(&[]), 1, viewport()), None);
}

// --- `url.yank_ignored_parameters` ---

fn params(patterns: &[&str]) -> Vec<String> {
    patterns.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn strip_params_removes_exact_and_wildcard_names_and_keeps_order_and_fragment() {
    let url = "https://e.x/p?utm_source=a&id=7&fbclid=z&utm_medium=b&q=1#frag";
    assert_eq!(
        strip_ignored_params(url, &params(&["utm_*", "fbclid"])),
        "https://e.x/p?id=7&q=1#frag"
    );
}

#[test]
fn strip_params_drops_the_question_mark_when_nothing_is_left() {
    assert_eq!(
        strip_ignored_params("https://e.x/?ref=home#x", &params(&["ref"])),
        "https://e.x/#x"
    );
    assert_eq!(
        strip_ignored_params("https://e.x/?ref=1", &params(&["ref"])),
        "https://e.x/"
    );
}

#[test]
fn strip_params_leaves_urls_without_query_or_patterns_unchanged() {
    assert_eq!(
        strip_ignored_params("https://e.x/a#b", &params(&["ref"])),
        "https://e.x/a#b"
    );
    assert_eq!(
        strip_ignored_params("https://e.x/?ref=1&&", &[]),
        "https://e.x/?ref=1&&"
    );
}

#[test]
fn strip_params_matches_whole_names_and_inner_wildcards() {
    assert_eq!(
        strip_ignored_params("https://e.x/?reference=1&ref=2", &params(&["ref"])),
        "https://e.x/?reference=1"
    );
    assert_eq!(
        strip_ignored_params("https://e.x/?mc_eid=1&mc_cid=2&mcx=3", &params(&["mc_*id"])),
        "https://e.x/?mcx=3"
    );
    assert_eq!(
        strip_ignored_params("https://e.x/?a=1&&b=2&flag", &params(&["flag"])),
        "https://e.x/?a=1&b=2"
    );
}
