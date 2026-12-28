/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Translates Riptide configuration settings into Ladybird `Settings.json` patches and Hub IPC calls.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::contract::{ConfigAccess, SettingValue};
use crate::hub::Hub;

/// Canonicalizes a host or URL pattern to match `Web::canonical_content_blocking_host` in
/// `Libraries/LibWebCommon/Loader/ContentBlocking.cpp`.
/// The general filter lists that the engine knows by name, from `WebView::Settings`. It turns each off unless the list
/// of `content.blocking.adblock.lists` names it, and subscribes to the other lists of it.
const BUILT_IN_FILTER_LISTS: &[(&str, &str)] = &[
    ("easyList", "https://easylist.to/easylist/easylist.txt"),
    ("easyPrivacy", "https://easylist.to/easylist/easyprivacy.txt"),
    ("easyListCookie", "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt"),
    ("fanboyAnnoyances", "https://secure.fanboy.co.nz/fanboy-annoyance.txt"),
    ("fanboySocial", "https://easylist.to/easylist/fanboy-social.txt"),
    (
        "adblockWarningRemoval",
        "https://easylist-downloads.adblockplus.org/antiadblockfilters.txt",
    ),
];

fn filter_lists_json(urls: &[String]) -> (Value, Value) {
    let mut built_in = Map::new();
    for (identifier, url) in BUILT_IN_FILTER_LISTS {
        built_in.insert(
            (*identifier).to_owned(),
            json!(urls.iter().any(|entry| entry.trim() == *url)),
        );
    }
    let custom: Vec<Value> = urls
        .iter()
        .map(|url| url.trim())
        .filter(|url| !BUILT_IN_FILTER_LISTS.iter().any(|(_, known)| known == url))
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        .map(|url| {
            // An identifier of letters, digits and dashes that stays the same for the same address.
            let mut hash: u64 = 0xcbf29ce484222325;
            for byte in url.bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
            }
            json!({ "identifier": format!("list-{hash:016x}"), "url": url, "enabled": true })
        })
        .collect();
    (Value::Object(built_in), Value::Array(custom))
}

pub fn canonicalize_host(pattern: &str) -> Option<String> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .or_else(|| trimmed.strip_prefix("*://"))
        .unwrap_or(trimmed);
    let without_wild = without_scheme.strip_prefix("*.").unwrap_or(without_scheme);
    let host_part = without_wild.split('/').next().unwrap_or("");
    let host_trimmed = host_part.trim_end_matches('.');
    if host_trimmed.is_empty() {
        return None;
    }
    if host_trimmed.contains(':') && !(host_trimmed.starts_with('[') && host_trimmed.ends_with(']')) {
        return None;
    }
    if host_trimmed.chars().any(|c| c.is_control() || " /\\?#@*%".contains(c)) {
        return None;
    }
    Some(host_trimmed.to_ascii_lowercase())
}

fn map_preferred_color_scheme(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "light" => "light",
        "dark" => "dark",
        _ => "system",
    }
}

/// The settings that are one value of `Settings.json` each, as (section, key, value). The engine has no global "allow"
/// for a permission, so true asks, as the engine asks for a site that has not decided.
fn plain_engine_value(name: &str, value: &SettingValue) -> Option<(&'static str, &'static str, Value)> {
    let permission = |section| {
        let policy = match value {
            SettingValue::Bool(false) => "block",
            SettingValue::String(text) if text == "false" => "block",
            _ => "ask",
        };
        Some((section, "policy", json!(policy)))
    };
    match name {
        "content.geolocation" => permission("geolocation"),
        "content.notifications.enabled" => permission("notifications"),
        "content.media.video_capture" => permission("camera"),
        "content.media.audio_capture" => permission("microphone"),
        "zoom.default" => {
            let percent = value
                .as_str()?
                .trim()
                .trim_end_matches('%')
                .trim()
                .parse::<f64>()
                .ok()?;
            (percent > 0.0).then(|| ("content", "defaultZoomLevelFactor", json!(percent / 100.0)))
        }
        "scrolling.bar" => Some(("appearance", "alwaysShowScrollbars", json!(value.as_str()? == "always"))),
        _ => None,
    }
}

const PLAIN_ENGINE_SETTINGS: &[&str] = &[
    "content.geolocation",
    "content.notifications.enabled",
    "content.media.video_capture",
    "content.media.audio_capture",
    "zoom.default",
    "scrolling.bar",
];

fn map_autoplay_policy(value: &SettingValue) -> Option<&'static str> {
    match value {
        SettingValue::Bool(true) => Some("allow-audio-and-video"),
        SettingValue::Bool(false) => Some("block-audio-and-video"),
        SettingValue::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "allow" | "allow-audio-and-video" | "true" => Some("allow-audio-and-video"),
            "block-audio" | "mute" | "document-user-activation-required" => Some("block-audio"),
            "block" | "block-audio-and-video" | "false" => Some("block-audio-and-video"),
            _ => None,
        },
        _ => None,
    }
}

fn parse_bool_setting(value: &SettingValue) -> Option<bool> {
    match value {
        SettingValue::Bool(b) => Some(*b),
        SettingValue::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" | "all" => Some(true),
            "false" | "0" | "no" | "off" | "none" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn insert_nested(root: &mut Map<String, Value>, section: &str, key: &str, val: Value) {
    let obj = root
        .entry(section.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(map) = obj {
        map.insert(key.to_owned(), val);
    }
}

/// Recursive diff matching `WebView::Settings::changes_between` in `Libraries/LibWebView/Settings.cpp`.
fn diff_objects(from: &Map<String, Value>, to: &Map<String, Value>) -> Map<String, Value> {
    let mut changes = Map::new();
    for (key, value) in to {
        match from.get(key) {
            Some(prev) if prev == value => {}
            Some(Value::Object(prev_obj)) => {
                if let Value::Object(next_obj) = value {
                    let sub = diff_objects(prev_obj, next_obj);
                    if !sub.is_empty() {
                        changes.insert(key.clone(), Value::Object(sub));
                    }
                } else {
                    changes.insert(key.clone(), value.clone());
                }
            }
            _ => {
                changes.insert(key.clone(), value.clone());
            }
        }
    }
    for key in from.keys() {
        if !to.contains_key(key) {
            changes.insert(key.clone(), Value::Null);
        }
    }
    changes
}

/// Output of translating Riptide settings into Ladybird engine updates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineSettingsPatch {
    /// JSON object suitable for `Hub::update_settings(change_id, &json)`.
    pub settings_json_changes: Option<String>,
    pub scripting_enabled: Option<bool>,
    pub blocks_pop_ups: Option<bool>,
    pub private_force_dark_overrides: Vec<(String, Option<bool>)>,
}

impl EngineSettingsPatch {
    pub fn is_empty(&self) -> bool {
        self.settings_json_changes.is_none()
            && self.scripting_enabled.is_none()
            && self.blocks_pop_ups.is_none()
            && self.private_force_dark_overrides.is_empty()
    }
}

/// Tracks the last synced Ladybird engine settings so only changed keys are pushed over IPC.
#[derive(Clone, Debug, Default)]
pub struct EngineSettingsSync {
    last_json: Map<String, Value>,
    last_scripting_enabled: Option<bool>,
    last_blocks_pop_ups: Option<bool>,
    change_id: u64,
}

impl EngineSettingsSync {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn change_id(&self) -> u64 {
        self.change_id
    }

    /// Builds a full `Settings.json` state object from `config` and per-host dark-mode overrides, then diffs it
    /// against the last synced state.
    pub fn build_full_patch(
        &mut self,
        config: &dyn ConfigAccess,
        dark_mode_per_host: &BTreeMap<String, bool>,
    ) -> EngineSettingsPatch {
        let mut target = Map::new();

        if let Some(enabled) = config.get("content.blocking.enabled").and_then(|v| v.as_bool()) {
            insert_nested(&mut target, "contentBlockers", "enabled", json!(enabled));
            if enabled {
                insert_nested(&mut target, "backgroundNetworking", "enabled", json!(true));
                insert_nested(
                    &mut target,
                    "backgroundNetworking",
                    "features",
                    json!({ "contentBlockerSubscriptionUpdates": true }),
                );
            }
        }
        if let Some(rules) = config.get("content.blocking.adblock.rules")
            && let Some(list) = rules.as_string_list()
        {
            insert_nested(&mut target, "contentBlockers", "customFilters", json!(list.join("\n")));
        }
        for name in PLAIN_ENGINE_SETTINGS {
            if let Some((section, key, value)) = config.get(name).and_then(|value| plain_engine_value(name, &value)) {
                insert_nested(&mut target, section, key, value);
            }
        }
        if let Some(lists) = config.get("content.blocking.adblock.lists")
            && let Some(list) = lists.as_string_list()
        {
            let (built_in, custom) = filter_lists_json(list);
            insert_nested(&mut target, "contentBlockers", "builtInLists", built_in);
            insert_nested(&mut target, "contentBlockers", "customSubscriptions", custom);
        }
        if let Some(whitelist) = config.get("content.blocking.whitelist")
            && let Some(list) = whitelist.as_string_list()
        {
            let mut sites: Vec<String> = list.iter().filter_map(|entry| canonicalize_host(entry)).collect();
            sites.sort();
            sites.dedup();
            insert_nested(&mut target, "contentBlockers", "disabledSites", json!(sites));
        }
        if let Some(enabled) = config
            .get("colors.webpage.darkmode.enabled")
            .and_then(|v| parse_bool_setting(&v))
        {
            insert_nested(&mut target, "content", "enableForceDark", json!(enabled));
        }
        if !dark_mode_per_host.is_empty() {
            let mut per_host = Map::new();
            for (host, &enabled) in dark_mode_per_host {
                if let Some(canonical) = canonicalize_host(host) {
                    per_host.insert(canonical, json!(enabled));
                }
            }
            if !per_host.is_empty() {
                insert_nested(&mut target, "content", "forceDarkPerHost", Value::Object(per_host));
            }
        }
        if let Some(scheme) = config
            .get("colors.webpage.preferred_color_scheme")
            .and_then(|v| v.as_str().map(map_preferred_color_scheme))
        {
            insert_nested(&mut target, "appearance", "websiteColorScheme", json!(scheme));
        }
        if let Some(policy) = config.get("content.autoplay").and_then(|v| map_autoplay_policy(&v)) {
            insert_nested(&mut target, "autoplay", "policy", json!(policy));
        }
        if config.get("tabs.tooltips").and_then(|v| v.as_bool()) == Some(true)
            && config.get("tabs.tooltips.show_memory").and_then(|v| v.as_bool()) == Some(true)
        {
            insert_nested(
                &mut target,
                "configVariables",
                "debug.ui.show_tab_performance_monitor",
                json!(true),
            );
        }

        let diff = diff_objects(&self.last_json, &target);
        let settings_json_changes = if diff.is_empty() {
            None
        } else {
            self.last_json = target;
            self.change_id = self.change_id.wrapping_add(1);
            serde_json::to_string(&Value::Object(diff)).ok()
        };

        let scripting_enabled = config
            .get("content.javascript.enabled")
            .and_then(|v| parse_bool_setting(&v))
            .filter(|&next| self.last_scripting_enabled != Some(next));
        if let Some(next) = scripting_enabled {
            self.last_scripting_enabled = Some(next);
        }

        let blocks_pop_ups = config
            .get("content.javascript.can_open_tabs_automatically")
            .and_then(|v| parse_bool_setting(&v))
            .map(|allow| !allow)
            .or_else(|| {
                config
                    .get("content.blocking.popups")
                    .and_then(|v| parse_bool_setting(&v))
            })
            .filter(|&next| self.last_blocks_pop_ups != Some(next));
        if let Some(next) = blocks_pop_ups {
            self.last_blocks_pop_ups = Some(next);
        }

        EngineSettingsPatch {
            settings_json_changes,
            scripting_enabled,
            blocks_pop_ups,
            private_force_dark_overrides: Vec::new(),
        }
    }

    /// Translates a single Riptide setting change (optionally scoped to a domain/pattern and private mode).
    pub fn build_single_setting_patch(
        &mut self,
        name: &str,
        value: &SettingValue,
        pattern: Option<&str>,
        is_private: bool,
    ) -> EngineSettingsPatch {
        let mut patch = EngineSettingsPatch::default();
        let mut changes = Map::new();

        match name {
            "content.blocking.enabled" => {
                if let Some(enabled) = parse_bool_setting(value) {
                    insert_nested(&mut changes, "contentBlockers", "enabled", json!(enabled));
                    insert_nested(&mut self.last_json, "contentBlockers", "enabled", json!(enabled));
                    if enabled {
                        let features = json!({ "contentBlockerSubscriptionUpdates": true });
                        insert_nested(&mut changes, "backgroundNetworking", "enabled", json!(true));
                        insert_nested(&mut self.last_json, "backgroundNetworking", "enabled", json!(true));
                        insert_nested(&mut changes, "backgroundNetworking", "features", features.clone());
                        insert_nested(&mut self.last_json, "backgroundNetworking", "features", features);
                    }
                }
            }
            name if pattern.is_none() && PLAIN_ENGINE_SETTINGS.contains(&name) => {
                if let Some((section, key, value)) = plain_engine_value(name, value) {
                    insert_nested(&mut changes, section, key, value.clone());
                    insert_nested(&mut self.last_json, section, key, value);
                }
            }
            "content.blocking.adblock.lists" => {
                if let Some(list) = value.as_string_list() {
                    let (built_in, custom) = filter_lists_json(list);
                    for (key, value) in [("builtInLists", built_in), ("customSubscriptions", custom)] {
                        insert_nested(&mut changes, "contentBlockers", key, value.clone());
                        insert_nested(&mut self.last_json, "contentBlockers", key, value);
                    }
                }
            }
            "content.blocking.adblock.rules" => {
                if let Some(list) = value.as_string_list() {
                    let filters = json!(list.join("\n"));
                    insert_nested(&mut changes, "contentBlockers", "customFilters", filters.clone());
                    insert_nested(&mut self.last_json, "contentBlockers", "customFilters", filters);
                }
            }
            "content.blocking.whitelist" => {
                if let Some(list) = value.as_string_list() {
                    let mut sites: Vec<String> = list.iter().filter_map(|entry| canonicalize_host(entry)).collect();
                    sites.sort();
                    sites.dedup();
                    insert_nested(&mut changes, "contentBlockers", "disabledSites", json!(sites));
                    insert_nested(&mut self.last_json, "contentBlockers", "disabledSites", json!(sites));
                }
            }
            "colors.webpage.darkmode.enabled" => {
                if let Some(enabled) = parse_bool_setting(value) {
                    if let Some(host) = pattern.and_then(canonicalize_host) {
                        if is_private {
                            patch.private_force_dark_overrides.push((host, Some(enabled)));
                        } else {
                            insert_nested(&mut changes, "content", "forceDarkPerHost", json!({ &host: enabled }));
                            let content = self
                                .last_json
                                .entry("content".to_owned())
                                .or_insert_with(|| Value::Object(Map::new()));
                            if let Value::Object(content_map) = content {
                                let per_host = content_map
                                    .entry("forceDarkPerHost".to_owned())
                                    .or_insert_with(|| Value::Object(Map::new()));
                                if let Value::Object(map) = per_host {
                                    map.insert(host, json!(enabled));
                                }
                            }
                        }
                    } else if !is_private {
                        insert_nested(&mut changes, "content", "enableForceDark", json!(enabled));
                        insert_nested(&mut self.last_json, "content", "enableForceDark", json!(enabled));
                    }
                }
            }
            "colors.webpage.preferred_color_scheme" => {
                if let Some(raw) = value.as_str() {
                    let scheme = map_preferred_color_scheme(raw);
                    insert_nested(&mut changes, "appearance", "websiteColorScheme", json!(scheme));
                    insert_nested(&mut self.last_json, "appearance", "websiteColorScheme", json!(scheme));
                }
            }
            "content.autoplay" => {
                if let Some(policy) = map_autoplay_policy(value) {
                    insert_nested(&mut changes, "autoplay", "policy", json!(policy));
                    insert_nested(&mut self.last_json, "autoplay", "policy", json!(policy));
                }
            }
            "content.javascript.enabled" => {
                if let Some(enabled) = parse_bool_setting(value) {
                    self.last_scripting_enabled = Some(enabled);
                    patch.scripting_enabled = Some(enabled);
                }
            }
            "content.javascript.can_open_tabs_automatically" => {
                if let Some(allow) = parse_bool_setting(value) {
                    let blocks = !allow;
                    self.last_blocks_pop_ups = Some(blocks);
                    patch.blocks_pop_ups = Some(blocks);
                }
            }
            "content.blocking.popups" => {
                if let Some(blocks) = parse_bool_setting(value) {
                    self.last_blocks_pop_ups = Some(blocks);
                    patch.blocks_pop_ups = Some(blocks);
                }
            }
            _ => {}
        }

        if !changes.is_empty() {
            self.change_id = self.change_id.wrapping_add(1);
            patch.settings_json_changes = serde_json::to_string(&Value::Object(changes)).ok();
        }
        patch
    }

    /// Sends all fields of `patch` to the Hub.
    pub fn apply_to_hub(&self, hub: &Hub, patch: &EngineSettingsPatch) {
        if let Some(json_changes) = &patch.settings_json_changes {
            hub.update_settings(self.change_id, json_changes);
        }
        if let Some(enabled) = patch.scripting_enabled {
            hub.set_scripting_enabled(enabled);
        }
        if let Some(blocks) = patch.blocks_pop_ups {
            hub.set_blocks_pop_ups(blocks);
        }
        for (host, enabled) in &patch.private_force_dark_overrides {
            hub.set_private_force_dark_for_host(host, *enabled);
        }
    }
}

#[cfg(test)]
mod settings_sync_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ResolvedTheme;

    struct MockConfig(BTreeMap<String, SettingValue>);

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
    fn canonicalizes_hosts_safely() {
        assert_eq!(
            canonicalize_host("https://Example.COM./path"),
            Some("example.com".to_owned())
        );
        assert_eq!(canonicalize_host("*.sub.test"), Some("sub.test".to_owned()));
        assert_eq!(canonicalize_host("[::1]"), Some("[::1]".to_owned()));
        assert_eq!(canonicalize_host("bad host/path"), None);
        assert_eq!(canonicalize_host("example.com:8080"), None);
    }

    #[test]
    fn serializes_full_patch_with_exact_ladybird_keys_and_diffs() {
        let mut map = BTreeMap::new();
        map.insert("content.blocking.enabled".to_owned(), SettingValue::Bool(true));
        map.insert(
            "content.blocking.whitelist".to_owned(),
            SettingValue::StringList(vec!["Example.COM".to_owned(), "https://example.com/a".to_owned()]),
        );
        map.insert("colors.webpage.darkmode.enabled".to_owned(), SettingValue::Bool(true));
        map.insert(
            "colors.webpage.preferred_color_scheme".to_owned(),
            SettingValue::String("dark".to_owned()),
        );
        map.insert(
            "content.autoplay".to_owned(),
            SettingValue::String("block-audio".to_owned()),
        );
        map.insert("content.javascript.enabled".to_owned(), SettingValue::Bool(false));
        map.insert(
            "content.javascript.can_open_tabs_automatically".to_owned(),
            SettingValue::Bool(false),
        );
        let cfg = MockConfig(map);
        let mut per_host = BTreeMap::new();
        per_host.insert("docs.example".to_owned(), false);

        let mut sync = EngineSettingsSync::new();
        let patch = sync.build_full_patch(&cfg, &per_host);
        let parsed: Value = serde_json::from_str(patch.settings_json_changes.as_deref().unwrap()).unwrap();
        assert_eq!(
            parsed,
            json!({
                "contentBlockers": {
                    "enabled": true,
                    "disabledSites": ["example.com"],
                },
                "backgroundNetworking": {
                    "enabled": true,
                    "features": { "contentBlockerSubscriptionUpdates": true },
                },
                "content": {
                    "enableForceDark": true,
                    "forceDarkPerHost": { "docs.example": false },
                },
                "appearance": {
                    "websiteColorScheme": "dark",
                },
                "autoplay": {
                    "policy": "block-audio",
                },
            })
        );
        assert_eq!(patch.scripting_enabled, Some(false));
        assert_eq!(patch.blocks_pop_ups, Some(true));
        assert_eq!(sync.change_id(), 1);

        // Re-syncing identical config emits an empty patch.
        assert!(sync.build_full_patch(&cfg, &per_host).is_empty());
    }

    #[test]
    fn builds_single_setting_and_private_force_dark_patches() {
        let mut sync = EngineSettingsSync::new();
        let private_patch = sync.build_single_setting_patch(
            "colors.webpage.darkmode.enabled",
            &SettingValue::Bool(true),
            Some("https://Wiki.Example/page"),
            true,
        );
        assert!(private_patch.settings_json_changes.is_none());
        assert_eq!(
            private_patch.private_force_dark_overrides,
            vec![("wiki.example".to_owned(), Some(true))]
        );

        let public_patch = sync.build_single_setting_patch(
            "colors.webpage.darkmode.enabled",
            &SettingValue::Bool(false),
            Some("wiki.example"),
            false,
        );
        let parsed: Value = serde_json::from_str(public_patch.settings_json_changes.as_deref().unwrap()).unwrap();
        assert_eq!(
            parsed,
            json!({ "content": { "forceDarkPerHost": { "wiki.example": false } } })
        );
    }
}
