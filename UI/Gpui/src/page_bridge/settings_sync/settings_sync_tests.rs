/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Ladybird settings sync: `content.blocking.*`, `colors.webpage.darkmode.enabled` globally, per host and in private
//! windows, color scheme, autoplay, JavaScript and pop-up settings, and the diffing between successive patches.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::contract::ResolvedTheme;

#[derive(Default)]
struct MockConfig(BTreeMap<String, SettingValue>);

impl MockConfig {
    fn with(pairs: &[(&str, SettingValue)]) -> Self {
        Self(pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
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

fn b(value: bool) -> SettingValue {
    SettingValue::Bool(value)
}

fn s(value: &str) -> SettingValue {
    SettingValue::String(value.to_owned())
}

fn list(values: &[&str]) -> SettingValue {
    SettingValue::StringList(values.iter().map(|v| (*v).to_owned()).collect())
}

fn json_of(patch: &EngineSettingsPatch) -> Value {
    serde_json::from_str(patch.settings_json_changes.as_deref().expect("patch has JSON changes")).unwrap()
}

fn no_hosts() -> BTreeMap<String, bool> {
    BTreeMap::new()
}

// --- Host canonicalization ---

#[test]
fn canonicalize_host_strips_schemes_wildcards_paths_and_case() {
    for (input, expected) in [
        ("example.com", "example.com"),
        ("  Example.COM  ", "example.com"),
        ("http://example.com", "example.com"),
        ("https://example.com/a/b?c", "example.com"),
        ("*://example.com/*", "example.com"),
        ("*.example.com", "example.com"),
        ("https://*.Sub.Example.com/", "sub.example.com"),
        ("example.com...", "example.com"),
        ("[::1]", "[::1]"),
    ] {
        assert_eq!(canonicalize_host(input).as_deref(), Some(expected), "{input}");
    }
}

#[test]
fn canonicalize_host_rejects_empty_ports_and_invalid_characters() {
    for input in [
        "",
        "   ",
        "https://",
        "...",
        "example.com:443",
        "user@example.com",
        "exa mple.com",
        "ex*ample.com",
        "ex%41.com",
        "a\\b",
        "a\u{7}b",
    ] {
        assert_eq!(canonicalize_host(input), None, "{input:?}");
    }
}

// --- Full patch ---

#[test]
fn empty_config_produces_an_empty_patch() {
    let mut sync = EngineSettingsSync::new();
    let patch = sync.build_full_patch(&MockConfig::default(), &no_hosts());
    assert!(patch.is_empty());
    assert_eq!(sync.change_id(), 0);
}

#[test]
fn full_patch_maps_content_blockers_and_canonical_sorted_whitelist() {
    let config = MockConfig::with(&[
        ("content.blocking.enabled", b(false)),
        (
            "content.blocking.whitelist",
            list(&[
                "https://Zeta.example/x",
                "*.alpha.example",
                "zeta.example",
                "bad host",
                "",
            ]),
        ),
    ]);
    let mut sync = EngineSettingsSync::new();
    let patch = sync.build_full_patch(&config, &no_hosts());
    assert_eq!(
        json_of(&patch),
        json!({ "contentBlockers": { "enabled": false, "disabledSites": ["alpha.example", "zeta.example"] } })
    );
    assert_eq!(sync.change_id(), 1);
}

#[test]
fn full_patch_maps_force_dark_globally_and_per_host() {
    let mut per_host = BTreeMap::new();
    per_host.insert("https://Docs.Example/".to_owned(), false);
    per_host.insert("*.dark.example".to_owned(), true);
    per_host.insert("not a host".to_owned(), true);
    let config = MockConfig::with(&[("colors.webpage.darkmode.enabled", s("on"))]);
    let patch = EngineSettingsSync::new().build_full_patch(&config, &per_host);
    assert_eq!(
        json_of(&patch),
        json!({ "content": {
            "enableForceDark": true,
            "forceDarkPerHost": { "dark.example": true, "docs.example": false },
        } })
    );
}

#[test]
fn per_host_map_with_only_invalid_hosts_adds_nothing() {
    let mut per_host = BTreeMap::new();
    per_host.insert("bad host".to_owned(), true);
    assert!(
        EngineSettingsSync::new()
            .build_full_patch(&MockConfig::default(), &per_host)
            .is_empty()
    );
}

#[test]
fn full_patch_maps_color_scheme_and_autoplay() {
    for (raw, scheme) in [("light", "light"), ("DARK", "dark"), ("auto", "system"), ("", "system")] {
        let config = MockConfig::with(&[("colors.webpage.preferred_color_scheme", s(raw))]);
        let patch = EngineSettingsSync::new().build_full_patch(&config, &no_hosts());
        assert_eq!(
            json_of(&patch),
            json!({ "appearance": { "websiteColorScheme": scheme } }),
            "{raw}"
        );
    }
    for (value, policy) in [
        (b(true), Some("allow-audio-and-video")),
        (b(false), Some("block-audio-and-video")),
        (s("allow"), Some("allow-audio-and-video")),
        (s("mute"), Some("block-audio")),
        (s("document-user-activation-required"), Some("block-audio")),
        (s("block"), Some("block-audio-and-video")),
        (s("sometimes"), None),
        (SettingValue::Int(1), None),
    ] {
        let config = MockConfig::with(&[("content.autoplay", value.clone())]);
        let patch = EngineSettingsSync::new().build_full_patch(&config, &no_hosts());
        match policy {
            Some(policy) => assert_eq!(
                json_of(&patch),
                json!({ "autoplay": { "policy": policy } }),
                "{value:?}"
            ),
            None => assert!(patch.is_empty(), "{value:?}"),
        }
    }
}

#[test]
fn full_patch_sends_javascript_and_pop_up_changes_once() {
    let config = MockConfig::with(&[
        ("content.javascript.enabled", s("no")),
        ("content.javascript.can_open_tabs_automatically", b(true)),
    ]);
    let mut sync = EngineSettingsSync::new();
    let first = sync.build_full_patch(&config, &no_hosts());
    assert_eq!(first.scripting_enabled, Some(false));
    assert_eq!(
        first.blocks_pop_ups,
        Some(false),
        "allowing automatic tabs means pop-ups are not blocked"
    );
    assert!(first.settings_json_changes.is_none());
    assert!(
        sync.build_full_patch(&config, &no_hosts()).is_empty(),
        "unchanged values are not resent"
    );
}

#[test]
fn can_open_tabs_automatically_takes_precedence_over_blocking_popups() {
    let both = MockConfig::with(&[
        ("content.javascript.can_open_tabs_automatically", b(false)),
        ("content.blocking.popups", b(false)),
    ]);
    assert_eq!(
        EngineSettingsSync::new()
            .build_full_patch(&both, &no_hosts())
            .blocks_pop_ups,
        Some(true)
    );
    let only_popups = MockConfig::with(&[("content.blocking.popups", s("off"))]);
    assert_eq!(
        EngineSettingsSync::new()
            .build_full_patch(&only_popups, &no_hosts())
            .blocks_pop_ups,
        Some(false)
    );
}

#[test]
fn successive_full_patches_send_only_differences_and_nulls_for_removals() {
    let mut sync = EngineSettingsSync::new();
    let mut per_host = BTreeMap::new();
    per_host.insert("a.example".to_owned(), true);
    let mut config = MockConfig::with(&[
        ("content.blocking.enabled", b(true)),
        ("colors.webpage.darkmode.enabled", b(false)),
    ]);
    sync.build_full_patch(&config, &per_host);
    assert_eq!(sync.change_id(), 1);

    assert!(sync.build_full_patch(&config, &per_host).is_empty());
    assert_eq!(sync.change_id(), 1, "an empty diff does not consume a change id");

    config.0.insert("colors.webpage.darkmode.enabled".to_owned(), b(true));
    per_host.insert("b.example".to_owned(), false);
    let patch = sync.build_full_patch(&config, &per_host);
    assert_eq!(
        json_of(&patch),
        json!({ "content": { "enableForceDark": true, "forceDarkPerHost": { "b.example": false } } })
    );
    assert_eq!(sync.change_id(), 2);

    config.0.remove("content.blocking.enabled");
    let patch = sync.build_full_patch(&config, &BTreeMap::new());
    assert_eq!(
        json_of(&patch),
        json!({ "contentBlockers": Value::Null, "backgroundNetworking": Value::Null, "content": { "forceDarkPerHost": Value::Null } })
    );
}

// --- Single setting patches ---

#[test]
fn single_patch_for_content_blocking_enabled_and_whitelist() {
    let mut sync = EngineSettingsSync::new();
    let patch = sync.build_single_setting_patch("content.blocking.enabled", &s("false"), None, false);
    assert_eq!(json_of(&patch), json!({ "contentBlockers": { "enabled": false } }));
    let patch = sync.build_single_setting_patch(
        "content.blocking.whitelist",
        &list(&["b.example", "https://A.example/", "b.example"]),
        None,
        false,
    );
    assert_eq!(
        json_of(&patch),
        json!({ "contentBlockers": { "disabledSites": ["a.example", "b.example"] } })
    );
    assert_eq!(sync.change_id(), 2);
}

#[test]
fn single_patch_for_global_force_dark() {
    let patch =
        EngineSettingsSync::new().build_single_setting_patch("colors.webpage.darkmode.enabled", &b(true), None, false);
    assert_eq!(json_of(&patch), json!({ "content": { "enableForceDark": true } }));
    assert!(patch.private_force_dark_overrides.is_empty());
}

#[test]
fn single_patch_for_per_host_force_dark_uses_the_canonical_host() {
    let patch = EngineSettingsSync::new().build_single_setting_patch(
        "colors.webpage.darkmode.enabled",
        &b(false),
        Some("*://*.Wiki.example/*"),
        false,
    );
    assert_eq!(
        json_of(&patch),
        json!({ "content": { "forceDarkPerHost": { "wiki.example": false } } })
    );
}

#[test]
fn private_per_host_force_dark_is_an_override_not_a_settings_change() {
    let mut sync = EngineSettingsSync::new();
    let patch =
        sync.build_single_setting_patch("colors.webpage.darkmode.enabled", &s("yes"), Some("news.example"), true);
    assert_eq!(
        patch.private_force_dark_overrides,
        vec![("news.example".to_owned(), Some(true))]
    );
    assert!(
        patch.settings_json_changes.is_none(),
        "private overrides never reach Settings.json"
    );
    assert_eq!(sync.change_id(), 0);
    let global_private = sync.build_single_setting_patch("colors.webpage.darkmode.enabled", &b(true), None, true);
    assert!(
        global_private.is_empty(),
        "a private window does not change the global setting"
    );
}

#[test]
fn single_patch_ignores_invalid_values_hosts_and_unknown_settings() {
    let mut sync = EngineSettingsSync::new();
    for (name, value, pattern) in [
        ("content.blocking.enabled", s("maybe"), None),
        ("content.blocking.whitelist", s("example.com"), None),
        ("colors.webpage.darkmode.enabled", SettingValue::Int(1), None),
        ("colors.webpage.preferred_color_scheme", b(true), None),
        ("content.autoplay", s("loud"), None),
        ("content.javascript.enabled", s("sometimes"), None),
        ("zoom.default", s("lots"), None),
    ] {
        assert!(
            sync.build_single_setting_patch(name, &value, pattern, false).is_empty(),
            "{name}"
        );
    }
    // An invalid host pattern falls back to the global setting.
    let patch = sync.build_single_setting_patch("colors.webpage.darkmode.enabled", &b(true), Some("bad host"), false);
    assert_eq!(json_of(&patch), json!({ "content": { "enableForceDark": true } }));
}

#[test]
fn single_patch_maps_scheme_autoplay_javascript_and_pop_ups() {
    let mut sync = EngineSettingsSync::new();
    let scheme = sync.build_single_setting_patch("colors.webpage.preferred_color_scheme", &s("dark"), None, false);
    assert_eq!(
        json_of(&scheme),
        json!({ "appearance": { "websiteColorScheme": "dark" } })
    );
    let autoplay = sync.build_single_setting_patch("content.autoplay", &b(false), None, false);
    assert_eq!(
        json_of(&autoplay),
        json!({ "autoplay": { "policy": "block-audio-and-video" } })
    );
    let js = sync.build_single_setting_patch("content.javascript.enabled", &s("0"), None, false);
    assert_eq!(js.scripting_enabled, Some(false));
    assert!(js.settings_json_changes.is_none());
    let tabs =
        sync.build_single_setting_patch("content.javascript.can_open_tabs_automatically", &b(false), None, false);
    assert_eq!(tabs.blocks_pop_ups, Some(true));
    let popups = sync.build_single_setting_patch("content.blocking.popups", &s("all"), None, false);
    assert_eq!(popups.blocks_pop_ups, Some(true));
}

#[test]
fn single_patches_update_the_baseline_used_by_full_patches() {
    let mut sync = EngineSettingsSync::new();
    sync.build_single_setting_patch("content.blocking.enabled", &b(false), None, false);
    sync.build_single_setting_patch("colors.webpage.darkmode.enabled", &b(true), Some("a.example"), false);
    sync.build_single_setting_patch("content.javascript.enabled", &b(true), None, false);
    sync.build_single_setting_patch("content.blocking.popups", &b(true), None, false);

    let config = MockConfig::with(&[
        ("content.blocking.enabled", b(false)),
        ("content.javascript.enabled", b(true)),
        ("content.blocking.popups", b(true)),
    ]);
    let mut per_host = BTreeMap::new();
    per_host.insert("a.example".to_owned(), true);
    assert!(
        sync.build_full_patch(&config, &per_host).is_empty(),
        "settings already pushed one at a time are not resent"
    );
}

#[test]
fn patch_is_empty_only_without_any_field() {
    assert!(EngineSettingsPatch::default().is_empty());
    for patch in [
        EngineSettingsPatch {
            settings_json_changes: Some("{}".to_owned()),
            ..EngineSettingsPatch::default()
        },
        EngineSettingsPatch {
            scripting_enabled: Some(true),
            ..EngineSettingsPatch::default()
        },
        EngineSettingsPatch {
            blocks_pop_ups: Some(false),
            ..EngineSettingsPatch::default()
        },
        EngineSettingsPatch {
            private_force_dark_overrides: vec![("a.example".to_owned(), None)],
            ..EngineSettingsPatch::default()
        },
    ] {
        assert!(!patch.is_empty(), "{patch:?}");
    }
}

#[test]
fn adblock_rules_become_the_custom_filters_of_the_engine() {
    let mut sync = EngineSettingsSync::new();
    let patch = sync.build_single_setting_patch(
        "content.blocking.adblock.rules",
        &list(&["example.com##.ad", "||ads.example^"]),
        None,
        false,
    );
    assert_eq!(
        json_of(&patch),
        json!({ "contentBlockers": { "customFilters": "example.com##.ad\n||ads.example^" } })
    );
}

#[test]
fn filter_lists_turn_on_the_engine_lists_and_subscribe_to_others() {
    let mut sync = EngineSettingsSync::new();
    let patch = sync.build_single_setting_patch(
        "content.blocking.adblock.lists",
        &list(&[
            "https://easylist.to/easylist/easylist.txt",
            "https://ublockorigin.github.io/uAssets/filters/filters.min.txt",
            "file:///not/a/subscription.txt",
        ]),
        None,
        false,
    );
    let json = json_of(&patch);
    let blockers = &json["contentBlockers"];
    assert_eq!(blockers["builtInLists"]["easyList"], json!(true));
    assert_eq!(blockers["builtInLists"]["easyPrivacy"], json!(false));
    let custom = blockers["customSubscriptions"].as_array().unwrap();
    assert_eq!(custom.len(), 1);
    assert_eq!(
        custom[0]["url"],
        json!("https://ublockorigin.github.io/uAssets/filters/filters.min.txt")
    );
    assert!(custom[0]["identifier"].as_str().unwrap().starts_with("list-"));
}

#[test]
fn enabling_content_blocking_enables_filter_list_updates() {
    let mut sync = EngineSettingsSync::new();
    let patch = sync.build_single_setting_patch("content.blocking.enabled", &b(true), None, false);
    assert_eq!(
        json_of(&patch),
        json!({
            "contentBlockers": { "enabled": true },
            "backgroundNetworking": {
                "enabled": true,
                "features": { "contentBlockerSubscriptionUpdates": true },
            },
        })
    );
}

#[test]
fn permissions_zoom_and_scrollbars_reach_the_engine() {
    let mut sync = EngineSettingsSync::new();
    let mut patch_of =
        |name: &str, value: SettingValue| json_of(&sync.build_single_setting_patch(name, &value, None, false));
    assert_eq!(
        patch_of("content.geolocation", SettingValue::Bool(false)),
        json!({ "geolocation": { "policy": "block" } })
    );
    assert_eq!(
        patch_of("content.media.video_capture", SettingValue::String("ask".into())),
        json!({ "camera": { "policy": "ask" } })
    );
    assert_eq!(
        patch_of("zoom.default", SettingValue::String("125%".into())),
        json!({ "content": { "defaultZoomLevelFactor": 1.25 } })
    );
    assert_eq!(
        patch_of("scrolling.bar", SettingValue::String("always".into())),
        json!({ "appearance": { "alwaysShowScrollbars": true } })
    );
}
