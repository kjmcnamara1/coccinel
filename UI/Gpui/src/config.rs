/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Configuration (`autoconfig.toml`, `config.toml`), themes, quickmarks, bookmarks, sessions, watcher, and CLI.

#![allow(dead_code)]

pub mod cli;
pub mod marks;
pub mod schema;
pub mod search_rules;
pub mod sessions;
pub mod themes;
pub mod toml_io;
pub mod watcher;

#[cfg(test)]
mod config_tests;
#[cfg(test)]
mod test_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};

use crate::contract::{
    ConfigAccess, Mode, OpenTarget, OverlayPosition, PromptPosition, ResolvedTheme, SettingValue, StatusbarPosition,
    StatusbarShow, TabPosition, TabShow, ThemeSpec,
};

#[allow(unused_imports)]
pub use cli::{CliOptions, USAGE};
#[allow(unused_imports)]
pub use marks::{PlainBookmarks, Quickmarks};
#[allow(unused_imports)]
pub use schema::{
    SettingMeta, SettingType, all_settings, default_values, lua_types_definitions, parse_color, parse_setting_value,
    setting_meta, setting_names, validate_and_coerce,
};
pub use search_rules::SearchEngine;
#[allow(unused_imports)]
pub use sessions::{Session, SessionSaveOutcome, SessionStore, SessionTab, SessionWindow};
#[allow(unused_imports)]
pub use themes::{
    BUILTIN_THEME_NAMES, apply_setting_overrides, builtin_theme, load_theme_file, load_themes_from_dir, resolve_theme,
    resolve_theme_spec,
};
#[allow(unused_imports)]
pub use toml_io::{
    AUTOCONFIG_HEADER, CONFIG_TOML_HEADER, ConfigPaths, ParsedConfigLayer, load_toml_file, parse_config_toml,
    render_toml_layer, render_toml_layer_with_engines, write_atomic,
};
#[allow(unused_imports)]
pub use watcher::{ConfigWatcher, WatchEvent, WatchKind};

fn split_scheme_authority_path(input: &str) -> (Option<&str>, &str, &str) {
    if let Some((scheme, rest)) = input.split_once("://") {
        match rest.split_once('/') {
            Some((authority, path)) => {
                let slash_index = rest.len() - path.len() - 1;
                (Some(scheme), authority, &rest[slash_index..])
            }
            None => (Some(scheme), rest, ""),
        }
    } else {
        match input.split_once('/') {
            Some((authority, path)) => {
                let slash_index = input.len() - path.len() - 1;
                (None, authority, &input[slash_index..])
            }
            None => (None, input, ""),
        }
    }
}

fn strip_port(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        if let Some((ipv6, _)) = rest.split_once(']') {
            return &authority[..ipv6.len() + 2];
        }
        return authority;
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    }
}

fn domain_matches(base_domain: &str, host: &str) -> bool {
    host == base_domain
        || host
            .strip_suffix(base_domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_idx = Some(pi);
            pi += 1;
            match_idx = ti;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// Computes match specificity `(tier, length)` for a per-domain URL pattern against `url`.
///
/// Higher tiers win:
/// - `4`: exact URL match (with non-root path)
/// - `3`: bare origin (`https://host` or `https://host/`) or exact host (`example.com`)
/// - `2`: scheme + host + wildcard path (`https://host/*`, `*://host/*`)
/// - `1`: wildcard subdomain (`*.example.com`, `*://*.example.com/*`)
/// - `0`: general glob fallback
pub fn pattern_specificity(pattern: &str, url: &str) -> Option<(u8, usize)> {
    let pat = pattern.trim();
    let target = url.trim();
    if pat.is_empty() || target.is_empty() {
        return None;
    }

    let (pat_scheme_raw, pat_auth_raw, pat_path) = split_scheme_authority_path(pat);
    let (url_scheme_raw, url_auth_raw, url_path) = split_scheme_authority_path(target);

    let pat_scheme = pat_scheme_raw.map(str::to_ascii_lowercase);
    let url_scheme = url_scheme_raw.map(str::to_ascii_lowercase);
    let pat_auth = pat_auth_raw.to_ascii_lowercase();
    let url_auth = url_auth_raw.to_ascii_lowercase();
    let url_host = strip_port(&url_auth);
    let url_path_or_slash = if url_path.is_empty() { "/" } else { url_path };

    let has_wildcard = pat.contains('*') || pat.contains('?');
    if !has_wildcard {
        if let Some(ps) = pat_scheme.as_deref() {
            if url_scheme.as_deref() != Some(ps) {
                return None;
            }
            if pat_path.is_empty() || pat_path == "/" {
                return (url_auth == pat_auth).then_some((3, pat.len()));
            }
            if url_auth == pat_auth && url_path == pat_path {
                return Some((4, pat.len()));
            }
            return None;
        }

        if pat_path.is_empty() {
            let pat_host = strip_port(&pat_auth);
            // An IPv6 literal such as `[::1]` contains colons but no port.
            if pat_host != pat_auth {
                return (url_auth == pat_auth).then_some((3, pat_auth.len()));
            }
            return (url_host == pat_host).then_some((3, pat_host.len()));
        }

        let pat_combo = format!("{pat_auth}{pat_path}");
        let url_combo = format!("{url_auth}{url_path}");
        return (pat_combo == url_combo).then_some((4, pat_combo.len()));
    }

    if let Some(ps) = pat_scheme.as_deref() {
        let scheme_ok = ps == "*" || url_scheme.as_deref().is_some_and(|us| wildcard_match(ps, us));
        if !scheme_ok {
            return None;
        }

        if let Some(base_domain) = pat_auth.strip_prefix("*.") {
            let base_domain = strip_port(base_domain);
            let path_ok = pat_path.is_empty() || pat_path == "/*" || wildcard_match(pat_path, url_path_or_slash);
            if domain_matches(base_domain, url_host) && path_ok {
                return Some((1, base_domain.len() + pat_path.len()));
            }
            return None;
        }

        let auth_ok = if strip_port(&pat_auth) != pat_auth {
            wildcard_match(&pat_auth, &url_auth)
        } else {
            wildcard_match(&pat_auth, url_host)
        };
        let path_ok = pat_path.is_empty() || wildcard_match(pat_path, url_path_or_slash);
        if auth_ok && path_ok {
            return Some((2, pat_auth.len() + pat_path.len()));
        }
        return None;
    }

    if pat_path.is_empty()
        && let Some(base_domain) = pat_auth.strip_prefix("*.")
    {
        let base_domain = strip_port(base_domain);
        if domain_matches(base_domain, url_host) {
            return Some((1, base_domain.len()));
        }
        return None;
    }

    let pat_lower = format!("{pat_auth}{pat_path}");
    let url_lower = if let Some(us) = url_scheme.as_deref() {
        format!("{us}://{url_auth}{url_path}")
    } else {
        format!("{url_auth}{url_path}")
    };
    if wildcard_match(&pat.to_ascii_lowercase(), &url_lower) || wildcard_match(&pat_lower, &url_lower) {
        return Some((0, pat.len()));
    }
    None
}

/// Returns whether `url` matches a per-domain pattern (exact URL, origin, `https://host/*`, `*.example.com`, `*://host/*`).
pub fn url_matches_pattern(pattern: &str, url: &str) -> bool {
    pattern_specificity(pattern, url).is_some()
}

/// Loaded browser configuration implementing [`ConfigAccess`] with Fret precedence:
/// defaults -> `autoconfig.toml` -> `config.toml`.
#[derive(Clone, Debug)]
pub struct Config {
    paths: ConfigPaths,
    values: BTreeMap<String, SettingValue>,
    autoconfig_values: BTreeMap<String, SettingValue>,
    per_domain: BTreeMap<String, BTreeMap<String, SettingValue>>,
    autoconfig_per_domain: BTreeMap<String, BTreeMap<String, SettingValue>>,
    bindings: BTreeMap<String, BTreeMap<String, Option<String>>>,
    autoconfig_bindings: BTreeMap<String, BTreeMap<String, Option<String>>>,
    custom_themes: BTreeMap<String, ThemeSpec>,
    structured_search_engines: Vec<SearchEngine>,
    autoconfig_search_engines: Vec<SearchEngine>,
    search_rules: Vec<SearchEngine>,
    system_prefers_dark: bool,
    dirty: bool,
    load_warnings: Vec<String>,
}

impl Config {
    /// Creates an in-memory configuration populated with schema defaults (without reading disk).
    pub fn new(paths: ConfigPaths) -> Self {
        Self {
            paths,
            values: default_values(),
            autoconfig_values: BTreeMap::new(),
            per_domain: BTreeMap::new(),
            autoconfig_per_domain: BTreeMap::new(),
            bindings: BTreeMap::new(),
            autoconfig_bindings: BTreeMap::new(),
            custom_themes: BTreeMap::new(),
            structured_search_engines: Vec::new(),
            autoconfig_search_engines: Vec::new(),
            search_rules: Vec::new(),
            system_prefers_dark: true,
            dirty: false,
            load_warnings: Vec::new(),
        }
    }

    /// Loads defaults, `autoconfig.toml`, `config.toml`, and custom `themes/*.toml` from `paths`.
    pub fn load(paths: ConfigPaths) -> anyhow::Result<Self> {
        let mut config = Self::new(paths);
        config.reload()?;
        Ok(config)
    }

    /// Reloads `autoconfig.toml`, `config.toml`, and `themes/*.toml` preserving `system_prefers_dark`.
    pub fn reload(&mut self) -> anyhow::Result<()> {
        let mut values = default_values();
        let mut autoconfig_values = BTreeMap::new();
        let mut per_domain: BTreeMap<String, BTreeMap<String, SettingValue>> = BTreeMap::new();
        let mut autoconfig_per_domain: BTreeMap<String, BTreeMap<String, SettingValue>> = BTreeMap::new();
        let mut bindings: BTreeMap<String, BTreeMap<String, Option<String>>> = BTreeMap::new();
        let mut autoconfig_bindings: BTreeMap<String, BTreeMap<String, Option<String>>> = BTreeMap::new();
        let mut structured_search_engines = Vec::new();
        let mut autoconfig_search_engines = Vec::new();
        let mut warnings = Vec::new();

        if let Some(layer) = load_toml_file(&self.paths.autoconfig_toml)? {
            warnings.extend(layer.warnings);
            for (key, value) in layer.settings {
                values.insert(key.clone(), value.clone());
                autoconfig_values.insert(key, value);
            }
            if !layer.search_engines.is_empty() {
                autoconfig_search_engines = layer.search_engines.clone();
                structured_search_engines = layer.search_engines;
            }
            for (pattern, overrides) in layer.per_domain {
                let effective_entry = per_domain.entry(pattern.clone()).or_default();
                let auto_entry = autoconfig_per_domain.entry(pattern).or_default();
                for (key, value) in overrides {
                    effective_entry.insert(key.clone(), value.clone());
                    auto_entry.insert(key, value);
                }
            }
            for (mode, mode_bindings) in layer.bindings {
                let effective_mode = bindings.entry(mode.clone()).or_default();
                let auto_mode = autoconfig_bindings.entry(mode).or_default();
                for (keys, cmd) in mode_bindings {
                    effective_mode.insert(keys.clone(), cmd.clone());
                    auto_mode.insert(keys, cmd);
                }
            }
        }

        if let Some(layer) = load_toml_file(&self.paths.config_toml)? {
            warnings.extend(layer.warnings);
            for (key, value) in layer.settings {
                values.insert(key, value);
            }
            if !layer.search_engines.is_empty() {
                structured_search_engines = layer.search_engines;
            }
            for (pattern, overrides) in layer.per_domain {
                let entry = per_domain.entry(pattern).or_default();
                for (key, value) in overrides {
                    entry.insert(key, value);
                }
            }
            for (mode, mode_bindings) in layer.bindings {
                let entry = bindings.entry(mode).or_default();
                for (keys, cmd) in mode_bindings {
                    entry.insert(keys, cmd);
                }
            }
        }

        self.values = values;
        self.autoconfig_values = autoconfig_values;
        self.per_domain = per_domain;
        self.autoconfig_per_domain = autoconfig_per_domain;
        self.bindings = bindings;
        self.autoconfig_bindings = autoconfig_bindings;
        self.structured_search_engines = structured_search_engines;
        self.autoconfig_search_engines = autoconfig_search_engines;
        self.custom_themes = load_themes_from_dir(&self.paths.themes_dir);
        self.search_rules = match std::fs::read_to_string(&self.paths.searchengines_file) {
            Ok(text) => search_rules::parse_rules(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                warnings.push(format!(
                    "could not read {}: {error}",
                    self.paths.searchengines_file.display()
                ));
                Vec::new()
            }
        };
        self.load_warnings = warnings;
        self.dirty = false;
        Ok(())
    }

    /// Writes only runtime-mutated settings, per-domain overrides, and bindings back to `autoconfig.toml`.
    /// Never modifies `config.toml`.
    pub fn save_autoconfig(&mut self) -> anyhow::Result<()> {
        let rendered = render_toml_layer_with_engines(
            AUTOCONFIG_HEADER,
            &self.autoconfig_values,
            &self.autoconfig_search_engines,
            &self.autoconfig_per_domain,
            &self.autoconfig_bindings,
        );
        write_atomic(&self.paths.autoconfig_toml, &rendered)?;
        self.dirty = false;
        Ok(())
    }

    /// Returns all effective settings whose values differ from schema defaults.
    pub fn effective_non_default_values(&self) -> BTreeMap<String, SettingValue> {
        let mut out = BTreeMap::new();
        for meta in all_settings() {
            if let Some(current) = self.values.get(meta.name)
                && *current != meta.default
            {
                out.insert(meta.name.to_owned(), current.clone());
            }
        }
        out
    }

    /// Renders effective non-default settings, per-domain overrides, and bindings as TOML.
    pub fn render_config_toml(&self) -> String {
        let non_default = self.effective_non_default_values();
        render_toml_layer_with_engines(
            CONFIG_TOML_HEADER,
            &non_default,
            &self.structured_search_engines,
            &self.per_domain,
            &self.bindings,
        )
    }

    /// Writes effective non-default settings to `config.toml` (`:config-write-toml`).
    pub fn write_config_toml(&self) -> anyhow::Result<PathBuf> {
        self.write_config_toml_to(&self.paths.config_toml)?;
        Ok(self.paths.config_toml.clone())
    }

    /// Writes effective non-default settings to an explicit path.
    pub fn write_config_toml_to(&self, path: &Path) -> anyhow::Result<()> {
        let rendered = self.render_config_toml();
        write_atomic(path, &rendered)
    }

    pub fn paths(&self) -> &ConfigPaths {
        &self.paths
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn load_warnings(&self) -> &[String] {
        &self.load_warnings
    }

    pub fn set_system_prefers_dark(&mut self, prefers_dark: bool) {
        self.system_prefers_dark = prefers_dark;
    }

    pub fn system_prefers_dark(&self) -> bool {
        self.system_prefers_dark
    }

    /// Sets a per-domain override for `pattern` and records it in the `autoconfig.toml` layer.
    pub fn set_for_pattern(&mut self, name: &str, value: SettingValue, pattern: &str) -> anyhow::Result<()> {
        let coerced = validate_and_coerce(name, value)?;
        self.per_domain
            .entry(pattern.to_owned())
            .or_default()
            .insert(name.to_owned(), coerced.clone());
        self.autoconfig_per_domain
            .entry(pattern.to_owned())
            .or_default()
            .insert(name.to_owned(), coerced);
        self.dirty = true;
        Ok(())
    }

    /// Parses `text` according to `name`'s schema and sets it globally or for `pattern`.
    pub fn set_from_str(&mut self, name: &str, text: &str, pattern: Option<&str>) -> anyhow::Result<SettingValue> {
        let parsed = parse_setting_value(name, text)?;
        self.set(name, parsed.clone(), pattern)?;
        Ok(parsed)
    }

    /// Resets a setting to its schema default (or removes a per-domain override) and updates the autoconfig layer.
    pub fn unset_setting(&mut self, name: &str, pattern: Option<&str>) -> anyhow::Result<()> {
        let Some(meta) = setting_meta(name) else {
            bail!("unknown setting '{name}'");
        };
        if let Some(pattern) = pattern {
            if let Some(map) = self.per_domain.get_mut(pattern) {
                map.remove(name);
                if map.is_empty() {
                    self.per_domain.remove(pattern);
                }
            }
            if let Some(map) = self.autoconfig_per_domain.get_mut(pattern) {
                map.remove(name);
                if map.is_empty() {
                    self.autoconfig_per_domain.remove(pattern);
                }
            }
        } else {
            self.values.insert(name.to_owned(), meta.default.clone());
            self.autoconfig_values.remove(name);
        }
        self.dirty = true;
        Ok(())
    }

    /// Cycles a setting through `choices` (`:config-cycle`), wrapping back to the first value.
    pub fn cycle_setting(
        &mut self,
        name: &str,
        choices: &[SettingValue],
        pattern: Option<&str>,
    ) -> anyhow::Result<SettingValue> {
        if choices.is_empty() {
            bail!("config-cycle requires at least one candidate value");
        }
        let mut validated = Vec::with_capacity(choices.len());
        for choice in choices {
            validated.push(validate_and_coerce(name, choice.clone())?);
        }
        let current = match pattern {
            Some(pat) => self
                .per_domain
                .get(pat)
                .and_then(|map| map.get(name))
                .or_else(|| self.values.get(name)),
            None => self.values.get(name),
        };
        let next_idx = current
            .and_then(|cur| validated.iter().position(|item| item == cur))
            .map(|idx| (idx + 1) % validated.len())
            .unwrap_or(0);
        let next = validated[next_idx].clone();
        self.set(name, next.clone(), pattern)?;
        Ok(next)
    }

    /// Parses string candidates and cycles `name` through them.
    pub fn cycle_setting_strs(
        &mut self,
        name: &str,
        choices: &[&str],
        pattern: Option<&str>,
    ) -> anyhow::Result<SettingValue> {
        let mut parsed = Vec::with_capacity(choices.len());
        for raw in choices {
            parsed.push(parse_setting_value(name, raw)?);
        }
        self.cycle_setting(name, &parsed, pattern)
    }

    /// Inserts or updates a key/value pair in a `StringMap` setting (`:config-dict-add`).
    pub fn dict_add(&mut self, name: &str, key: &str, value: &str, pattern: Option<&str>) -> anyhow::Result<()> {
        let Some(meta) = setting_meta(name) else {
            bail!("unknown setting '{name}'");
        };
        if meta.setting_type != SettingType::StringMap {
            bail!("setting '{name}' is not a dict");
        }
        let mut map = self
            .current_value_for_edit(name, pattern)
            .and_then(|v| v.as_string_map().cloned())
            .unwrap_or_default();
        map.insert(key.to_owned(), value.to_owned());
        self.set(name, SettingValue::StringMap(map), pattern)
    }

    /// Removes a key from a `StringMap` setting (`:config-dict-remove`).
    pub fn dict_remove(&mut self, name: &str, key: &str, pattern: Option<&str>) -> anyhow::Result<bool> {
        let Some(meta) = setting_meta(name) else {
            bail!("unknown setting '{name}'");
        };
        if meta.setting_type != SettingType::StringMap {
            bail!("setting '{name}' is not a dict");
        }
        let mut map = self
            .current_value_for_edit(name, pattern)
            .and_then(|v| v.as_string_map().cloned())
            .unwrap_or_default();
        let removed = map.remove(key).is_some();
        if removed {
            self.set(name, SettingValue::StringMap(map), pattern)?;
        }
        Ok(removed)
    }

    /// Appends a value to a `StringList` or `EnumList` setting (`:config-list-add`).
    pub fn list_add(&mut self, name: &str, item: &str, pattern: Option<&str>) -> anyhow::Result<()> {
        let Some(meta) = setting_meta(name) else {
            bail!("unknown setting '{name}'");
        };
        if !matches!(meta.setting_type, SettingType::StringList | SettingType::EnumList(_)) {
            bail!("setting '{name}' is not a list");
        }
        let mut items = self
            .current_value_for_edit(name, pattern)
            .and_then(|v| v.as_string_list().map(<[String]>::to_vec))
            .unwrap_or_default();
        items.push(item.to_owned());
        self.set(name, SettingValue::StringList(items), pattern)
    }

    /// Removes matching items from a `StringList` or `EnumList` setting (`:config-list-remove`).
    pub fn list_remove(&mut self, name: &str, item: &str, pattern: Option<&str>) -> anyhow::Result<bool> {
        let Some(meta) = setting_meta(name) else {
            bail!("unknown setting '{name}'");
        };
        if !matches!(meta.setting_type, SettingType::StringList | SettingType::EnumList(_)) {
            bail!("setting '{name}' is not a list");
        }
        let mut items = self
            .current_value_for_edit(name, pattern)
            .and_then(|v| v.as_string_list().map(<[String]>::to_vec))
            .unwrap_or_default();
        let before = items.len();
        items.retain(|existing| existing != item);
        let removed = items.len() != before;
        if removed {
            self.set(name, SettingValue::StringList(items), pattern)?;
        }
        Ok(removed)
    }

    fn current_value_for_edit(&self, name: &str, pattern: Option<&str>) -> Option<&SettingValue> {
        match pattern {
            Some(pat) => self
                .per_domain
                .get(pat)
                .and_then(|map| map.get(name))
                .or_else(|| self.values.get(name)),
            None => self.values.get(name),
        }
    }

    /// Records a keybinding override for `mode` and persists it to the `autoconfig.toml` layer.
    pub fn bind(&mut self, mode: Mode, keys: impl Into<String>, command: impl Into<String>) {
        let mode_key = mode.as_str().to_owned();
        let keys = keys.into();
        let command = command.into();
        self.bindings
            .entry(mode_key.clone())
            .or_default()
            .insert(keys.clone(), Some(command.clone()));
        self.autoconfig_bindings
            .entry(mode_key)
            .or_default()
            .insert(keys, Some(command));
        self.dirty = true;
    }

    /// Records an unbind (`false`) override for `mode` and persists it to the `autoconfig.toml` layer.
    pub fn unbind(&mut self, mode: Mode, keys: impl Into<String>) {
        let mode_key = mode.as_str().to_owned();
        let keys = keys.into();
        self.bindings
            .entry(mode_key.clone())
            .or_default()
            .insert(keys.clone(), None);
        self.autoconfig_bindings.entry(mode_key).or_default().insert(keys, None);
        self.dirty = true;
    }

    /// Returns effective keybinding overrides for `mode`.
    pub fn bindings(&self, mode: Mode) -> Option<&BTreeMap<String, Option<String>>> {
        self.bindings.get(mode.as_str())
    }

    /// Returns all effective per-mode keybinding overrides (keyed by [`Mode::as_str`]).
    pub fn all_bindings(&self) -> &BTreeMap<String, BTreeMap<String, Option<String>>> {
        &self.bindings
    }

    /// Returns all effective per-domain setting overrides.
    pub fn per_domain_overrides(&self) -> &BTreeMap<String, BTreeMap<String, SettingValue>> {
        &self.per_domain
    }

    /// Registers or replaces a runtime-defined custom theme (for example from Lua `fret.theme`).
    pub fn define_theme(&mut self, name: impl Into<String>, spec: ThemeSpec) {
        self.custom_themes.insert(name.into(), spec);
    }

    /// Returns the active theme before `colors.*` setting overrides are applied.
    pub fn base_theme(&self) -> ResolvedTheme {
        let empty = BTreeMap::new();
        resolve_theme(
            self.get_str("ui.theme"),
            self.get_str("ui.auto_theme.dark"),
            self.get_str("ui.auto_theme.light"),
            self.system_prefers_dark,
            &self.custom_themes,
            &empty,
        )
    }

    /// Returns all available theme names (built-ins, `"auto"`, and loaded/runtime custom themes).
    pub fn available_themes(&self) -> Vec<String> {
        let mut names: Vec<String> = BUILTIN_THEME_NAMES.iter().map(|s| (*s).to_owned()).collect();
        for custom in self.custom_themes.keys() {
            if !names.contains(custom) {
                names.push(custom.clone());
            }
        }
        names.sort();
        names
    }

    // Typed convenience accessors

    pub fn get_bool(&self, name: &str) -> bool {
        self.get(name).and_then(|v| v.as_bool()).unwrap_or(false)
    }

    pub fn get_int(&self, name: &str) -> i64 {
        self.get(name).and_then(|v| v.as_int()).unwrap_or(0)
    }

    pub fn get_str(&self, name: &str) -> &str {
        self.values.get(name).and_then(SettingValue::as_str).unwrap_or("")
    }

    pub fn get_string_list(&self, name: &str) -> &[String] {
        self.values
            .get(name)
            .and_then(SettingValue::as_string_list)
            .unwrap_or(&[])
    }

    pub fn get_string_map(&self, name: &str) -> Option<&BTreeMap<String, String>> {
        self.values.get(name).and_then(SettingValue::as_string_map)
    }

    pub fn get_bool_for_url(&self, name: &str, url: &str) -> bool {
        self.get_for_url(name, url).and_then(|v| v.as_bool()).unwrap_or(false)
    }

    pub fn get_str_for_url(&self, name: &str, url: &str) -> String {
        self.get_for_url(name, url)
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    pub fn tab_position(&self) -> TabPosition {
        match self.get_str("tabs.position") {
            "right" => TabPosition::Right,
            "top" => TabPosition::Top,
            "bottom" => TabPosition::Bottom,
            _ => TabPosition::Left,
        }
    }

    pub fn tab_show(&self) -> TabShow {
        match self.get_str("tabs.show") {
            "never" => TabShow::Never,
            "multiple" => TabShow::Multiple,
            "switching" => TabShow::Switching,
            _ => TabShow::Always,
        }
    }

    pub fn tab_width(&self) -> i64 {
        self.get_int("tabs.width")
    }

    pub fn tab_min_width(&self) -> i64 {
        self.get_int("tabs.min_width")
    }

    pub fn tab_max_width(&self) -> i64 {
        self.get_int("tabs.max_width")
    }

    pub fn tab_wrap(&self) -> bool {
        self.get_bool("tabs.wrap")
    }

    pub fn tab_favicons_show(&self) -> &str {
        self.get_str("tabs.favicons.show")
    }

    pub fn statusbar_position(&self) -> StatusbarPosition {
        match self.get_str("statusbar.position") {
            "top" => StatusbarPosition::Top,
            _ => StatusbarPosition::Bottom,
        }
    }

    pub fn statusbar_show(&self) -> StatusbarShow {
        match self.get_str("statusbar.show") {
            "never" => StatusbarShow::Never,
            "in-mode" => StatusbarShow::InMode,
            _ => StatusbarShow::Always,
        }
    }

    pub fn statusbar_widgets(&self) -> &[String] {
        self.get_string_list("statusbar.widgets")
    }

    pub fn overlay_position(&self) -> OverlayPosition {
        match self.get_str("ui.overlay.position") {
            "center" => OverlayPosition::Center,
            "docked" => OverlayPosition::Docked,
            _ => OverlayPosition::Floating,
        }
    }

    pub fn overlay_width(&self) -> i64 {
        self.get_int("ui.overlay.width")
    }

    pub fn prompt_position(&self) -> PromptPosition {
        match self.get_str("prompt.position") {
            "center" => PromptPosition::Center,
            "docked" => PromptPosition::Docked,
            _ => PromptPosition::Bottom,
        }
    }

    pub fn prompt_width(&self) -> i64 {
        self.get_int("prompt.width")
    }

    pub fn new_instance_open_target(&self) -> OpenTarget {
        match self.get_str("new_instance_open_target") {
            "tab-bg" | "tab-bg-silent" => OpenTarget::TabBg,
            "window" => OpenTarget::Window,
            "private-window" => OpenTarget::Private,
            _ => OpenTarget::Tab,
        }
    }

    pub fn scrolling_smooth(&self) -> bool {
        self.get_bool("scrolling.smooth")
    }

    pub fn hints_chars(&self) -> &str {
        self.get_str("hints.chars")
    }

    pub fn hints_min_chars(&self) -> i64 {
        self.get_int("hints.min_chars")
    }

    pub fn hints_radius(&self) -> i64 {
        self.get_int("hints.radius")
    }

    pub fn hints_uppercase(&self) -> bool {
        self.get_bool("hints.uppercase")
    }

    pub fn insert_auto_enter(&self) -> bool {
        self.get_bool("input.insert_mode.auto_enter")
    }

    pub fn insert_auto_leave(&self) -> bool {
        self.get_bool("input.insert_mode.auto_leave")
    }

    pub fn messages_timeout_ms(&self) -> i64 {
        self.get_int("messages.timeout")
    }

    pub fn config_watch(&self) -> bool {
        self.get_bool("config.watch")
    }

    pub fn auto_save_session(&self) -> bool {
        self.get_bool("session.auto_save")
    }

    pub fn auto_save_interval_ms(&self) -> i64 {
        self.get_int("session.auto_save_interval")
    }

    pub fn session_default_name(&self) -> &str {
        self.get_str("session.default_name")
    }

    pub fn session_lazy_restore(&self) -> bool {
        self.get_bool("session.lazy_restore")
    }

    pub fn default_page(&self) -> &str {
        self.get_str("url.default_page")
    }

    pub fn start_pages(&self) -> &[String] {
        self.get_string_list("url.start_pages")
    }

    pub fn search_engines(&self) -> Option<&BTreeMap<String, String>> {
        self.get_string_map("url.searchengines")
    }

    pub fn search_rules_text(&self) -> String {
        std::fs::read_to_string(&self.paths.searchengines_file).unwrap_or_default()
    }

    pub fn set_search_rules_text(&mut self, text: &str) -> anyhow::Result<()> {
        if let Some(parent) = self.paths.searchengines_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.paths.searchengines_file, text)?;
        self.search_rules = search_rules::parse_rules(text);
        Ok(())
    }

    /// Parses the `:settings` textarea format (`Display Name = url [blank] (kw1, kw2)`) and replaces the
    /// configured search engines, persisting structured `[url.searchengines]` tables to `autoconfig.toml`.
    pub fn set_search_engines_from_settings_text(&mut self, text: &str) -> anyhow::Result<Vec<SearchEngine>> {
        let parsed = search_rules::parse_settings_lines(text).map_err(anyhow::Error::msg)?;
        self.structured_search_engines = parsed.clone();
        self.autoconfig_search_engines = parsed.clone();
        self.values
            .insert("url.searchengines".to_owned(), SettingValue::StringMap(BTreeMap::new()));
        self.autoconfig_values.remove("url.searchengines");
        self.dirty = true;
        Ok(parsed)
    }

    pub fn clear_structured_search_engines(&mut self) {
        self.structured_search_engines.clear();
        self.autoconfig_search_engines.clear();
        self.dirty = true;
    }

    /// Every search engine: those of `url.searchengines` (map), then structured `[url.searchengines.*]` tables,
    /// then any rules from the `searchengines` file (later entries win on duplicate keywords).
    pub fn search_engine_list(&self) -> Vec<SearchEngine> {
        let from_setting = self
            .search_engines()
            .into_iter()
            .flatten()
            .filter_map(|(keyword, template)| {
                let normalized = template.replace("{}", "$s");
                search_rules::parse_entry(keyword, &normalized).or_else(|| {
                    Some(SearchEngine {
                        keywords: vec![keyword.clone()],
                        url: normalized,
                        blank: None,
                        name: keyword.clone(),
                    })
                })
            });
        from_setting
            .chain(self.structured_search_engines.iter().cloned())
            .chain(self.search_rules.iter().cloned())
            .collect()
    }

    /// The engine that `keyword` chooses; a later engine overrides an earlier one with the same keyword.
    pub fn search_engine(&self, keyword: &str) -> Option<SearchEngine> {
        self.search_engine_list()
            .into_iter()
            .rev()
            .find(|engine| engine.keywords.iter().any(|k| k == keyword))
    }

    pub fn aliases(&self) -> Option<&BTreeMap<String, String>> {
        self.get_string_map("aliases")
    }

    pub fn key_mappings(&self) -> Option<&BTreeMap<String, String>> {
        self.get_string_map("bindings.key_mappings")
    }

    pub fn theme_name(&self) -> &str {
        self.get_str("ui.theme")
    }

    pub fn window_hide_decoration(&self) -> bool {
        self.get_bool("window.hide_decoration")
    }

    pub fn window_title_format(&self) -> &str {
        self.get_str("window.title_format")
    }
}

impl ConfigAccess for Config {
    fn get(&self, name: &str) -> Option<SettingValue> {
        self.values.get(name).cloned()
    }

    fn get_for_url(&self, name: &str, url: &str) -> Option<SettingValue> {
        let mut best: Option<((u8, usize), &SettingValue)> = None;
        for (pattern, overrides) in &self.per_domain {
            let Some(value) = overrides.get(name) else {
                continue;
            };
            let Some(score) = pattern_specificity(pattern, url) else {
                continue;
            };
            if best.is_none_or(|(best_score, _)| score >= best_score) {
                best = Some((score, value));
            }
        }
        best.map(|(_, value)| value.clone()).or_else(|| self.get(name))
    }

    fn set(&mut self, name: &str, value: SettingValue, pattern: Option<&str>) -> anyhow::Result<()> {
        if let Some(pattern) = pattern {
            return self.set_for_pattern(name, value, pattern);
        }
        let coerced = validate_and_coerce(name, value).with_context(|| format!("failed to set '{name}'"))?;
        self.values.insert(name.to_owned(), coerced.clone());
        self.autoconfig_values.insert(name.to_owned(), coerced);
        self.dirty = true;
        Ok(())
    }

    fn theme(&self) -> ResolvedTheme {
        resolve_theme(
            self.get_str("ui.theme"),
            self.get_str("ui.auto_theme.dark"),
            self.get_str("ui.auto_theme.light"),
            self.system_prefers_dark,
            &self.custom_themes,
            &self.values,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::{Duration, SystemTime};

    use crate::contract::{SplitDirection, SplitNode, WorkspaceInfo};

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("fret-config-test-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn paths(&self) -> ConfigPaths {
            ConfigPaths::resolve(Some(&self.0))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn schema_defaults_and_required_groups() {
        let temp = TempDir::new("schema");
        let cfg = Config::new(temp.paths());

        // Zen/Ardia UX defaults
        assert_eq!(cfg.theme_name(), "fret");
        assert_eq!(cfg.tab_position(), TabPosition::Left);
        assert_eq!(cfg.tab_width(), 220);
        assert_eq!(cfg.overlay_position(), OverlayPosition::Floating);
        assert_eq!(cfg.statusbar_show(), StatusbarShow::Always);
        assert!(cfg.scrolling_smooth());
        assert_eq!(cfg.hints_chars(), "asdfghjkl");
        assert!(cfg.insert_auto_enter());
        assert!(cfg.insert_auto_leave());

        // No search engines until the user names some.
        assert!(cfg.search_engines().unwrap().is_empty());

        // Default aliases
        let aliases = cfg.aliases().unwrap();
        assert_eq!(aliases.get("q").map(String::as_str), Some("close"));
        assert_eq!(aliases.get("qa").map(String::as_str), Some("quit"));
        assert_eq!(aliases.get("w").map(String::as_str), Some("session-save"));
        assert_eq!(aliases.get("wq").map(String::as_str), Some("session-save ;; quit"));

        // Verify representative settings across every Fret section
        for name in [
            "aliases",
            "session.auto_save",
            "session.auto_save_interval",
            "bindings.key_mappings",
            "changelog_after_upgrade",
            "colors.completion.category.bg",
            "colors.completion.category.fg",
            "colors.completion.description.fg",
            "colors.completion.fg",
            "colors.completion.item.selected.bg",
            "colors.completion.item.selected.fg",
            "colors.completion.match.fg",
            "colors.completion.odd.bg",
            "colors.hints.bg",
            "colors.hints.border",
            "colors.hints.fg",
            "colors.hints.match.fg",
            "colors.keyhint.suffix.fg",
            "colors.messages.error.bg",
            "colors.messages.error.fg",
            "colors.messages.warning.bg",
            "colors.messages.warning.fg",
            "colors.prompts.bg",
            "colors.prompts.border",
            "colors.prompts.fg",
            "colors.prompts.key.bg",
            "colors.statusbar.insert.bg",
            "colors.statusbar.insert.fg",
            "colors.statusbar.normal.bg",
            "colors.statusbar.normal.fg",
            "colors.statusbar.passthrough.bg",
            "colors.statusbar.passthrough.fg",
            "colors.statusbar.private.bg",
            "colors.statusbar.private.fg",
            "colors.statusbar.url.error.fg",
            "colors.statusbar.url.hover.fg",
            "colors.statusbar.url.success.http.fg",
            "colors.statusbar.url.success.https.fg",
            "colors.tabs.bar.bg",
            "colors.tabs.even.bg",
            "colors.tabs.indicator.error",
            "colors.tabs.indicator.start",
            "colors.tabs.odd.bg",
            "colors.tabs.odd.fg",
            "colors.tabs.pinned.odd.bg",
            "colors.tabs.pinned.odd.fg",
            "colors.tabs.selected.accent",
            "colors.tabs.selected.odd.bg",
            "colors.tabs.selected.odd.fg",
            "colors.webpage.bg",
            "colors.webpage.darkmode.enabled",
            "colors.webpage.preferred_color_scheme",
            "completion.cmd_history_max_items",
            "completion.delay",
            "completion.favicons",
            "completion.height",
            "completion.marks_order",
            "completion.min_chars",
            "completion.multi_select",
            "completion.open_categories",
            "completion.quick",
            "completion.show",
            "completion.shrink",
            "completion.timestamp_format",
            "completion.use_best_match",
            "completion.web_history.exclude",
            "completion.web_history.max_items",
            "config.watch",
            "confirm_quit",
            "content.autoplay",
            "content.blocking.adblock.lists",
            "content.blocking.adblock.rules",
            "content.blocking.adblock.update_interval",
            "content.blocking.enabled",
            "content.blocking.whitelist",
            "content.cache.size",
            "content.call_mute_keys",
            "content.call_sites",
            "content.canvas_reading",
            "content.cookies.accept",
            "content.cookies.store",
            "content.desktop_capture",
            "content.dns_prefetch",
            "content.geolocation",
            "content.headers.accept_language",
            "content.headers.custom",
            "content.headers.do_not_track",
            "content.headers.referer",
            "content.headers.user_agent",
            "content.images",
            "content.javascript.can_close_tabs",
            "content.javascript.can_open_tabs_automatically",
            "content.javascript.clipboard",
            "content.javascript.enabled",
            "content.javascript.log_message.levels",
            "content.local_content_can_access_file_urls",
            "content.media.audio_capture",
            "content.media.blocked_codecs",
            "content.media.camera",
            "content.media.microphone",
            "content.media.speaker",
            "content.media.video_capture",
            "content.mouse_lock",
            "content.mute",
            "content.notifications.app_name",
            "content.notifications.enabled",
            "content.notifications.presenter",
            "content.notifications.show_origin",
            "content.notifications.site_icon",
            "content.notifications.timeout",
            "content.notifications.urgency",
            "content.pdf_viewer",
            "content.prefers_reduced_motion",
            "content.proxy",
            "content.register_protocol_handler",
            "content.tls.certificate_errors",
            "content.unknown_url_scheme_policy",
            "content.user_stylesheets",
            "content.webgl",
            "content.webrtc_ip_handling_policy",
            "content.widevine",
            "content.widevine_update_interval",
            "crash_report.email",
            "downloads.location.directory",
            "downloads.location.picker",
            "downloads.location.prompt",
            "downloads.location.remember",
            "downloads.location.suggestion",
            "downloads.open_dispatcher",
            "downloads.remove_finished",
            "editor.command",
            "editor.file_urls",
            "editor.remove_file",
            "editor.vim",
            "extensions.enabled",
            "fileselect.handler",
            "fonts.default_family",
            "fonts.default_size",
            "hints.auto_follow",
            "hints.auto_follow_timeout",
            "hints.chars",
            "hints.dictionary",
            "hints.hide_unmatched_rapid_hints",
            "hints.leave_on_load",
            "hints.min_chars",
            "hints.mode",
            "hints.next_regexes",
            "hints.padding",
            "hints.prev_regexes",
            "hints.radius",
            "hints.scatter",
            "hints.selectors",
            "hints.uppercase",
            "input.forward_unbound_keys",
            "input.insert_mode.auto_enter",
            "input.insert_mode.auto_leave",
            "input.insert_mode.auto_load",
            "input.insert_mode.leave_on_load",
            "input.match_counts",
            "input.media_keys",
            "input.mode_override",
            "input.mouse.rocker_gestures",
            "input.partial_timeout",
            "input.spatial_navigation",
            "keyhint.blacklist",
            "keyhint.delay",
            "messages.timeout",
            "new_instance_open_target",
            "new_instance_open_target_window",
            "plugins.catalog",
            "plugins.check_interval",
            "prompt.position",
            "prompt.width",
            "scrolling.bar",
            "scrolling.smooth",
            "search.ignore_case",
            "search.incremental",
            "search.wrap",
            "search.wrap_messages",
            "session.default_name",
            "session.lazy_restore",
            "spellcheck.languages",
            "statusbar.padding",
            "statusbar.position",
            "statusbar.show",
            "statusbar.widgets",
            "tabs.close_mouse_button",
            "tabs.close_mouse_button_on_bar",
            "tabs.favicons.show",
            "tabs.focus_stack_size",
            "tabs.indicator.width",
            "tabs.last_close",
            "tabs.max_width",
            "tabs.min_width",
            "tabs.mode_on_change",
            "tabs.mousewheel_switching",
            "tabs.new_position.related",
            "tabs.new_position.unrelated",
            "tabs.padding",
            "tabs.pinned.close",
            "tabs.pinned.frozen",
            "tabs.pinned.shrink",
            "tabs.position",
            "tabs.select_on_remove",
            "tabs.show",
            "tabs.show_switching_delay",
            "tabs.tabs_are_windows",
            "tabs.title.alignment",
            "tabs.title.format",
            "tabs.title.format_pinned",
            "tabs.tooltips",
            "tabs.undo_stack_size",
            "tabs.width",
            "tabs.wrap",
            "ui.auto_theme.dark",
            "ui.auto_theme.light",
            "ui.overlay.position",
            "ui.overlay.width",
            "ui.theme",
            "url.auto_search",
            "url.default_page",
            "url.incdec_segments",
            "url.searchengines",
            "url.start_pages",
            "url.yank_ignored_parameters",
            "window.hide_decoration",
            "window.title_format",
            "zoom.default",
            "zoom.levels",
        ] {
            assert!(setting_meta(name).is_some(), "missing setting '{name}'");
        }

        // Validation and :set parsing
        assert!(parse_setting_value("tabs.position", "right").is_ok());
        assert!(parse_setting_value("tabs.position", "diagonal").is_err());
        assert!(parse_setting_value("tabs.width", "0").is_err());
        assert_eq!(
            parse_setting_value("tabs.width", "260px").unwrap(),
            SettingValue::Int(260)
        );
        assert_eq!(
            parse_setting_value("content.notifications.enabled", "true").unwrap(),
            SettingValue::String("true".to_owned())
        );
        assert_eq!(
            parse_setting_value("content.notifications.enabled", "yes").unwrap(),
            SettingValue::String("true".to_owned())
        );
        assert!(parse_setting_value("hints.chars", "aaa").is_err());
        assert!(parse_setting_value("colors.hints.bg", "not-a-color").is_err());
        assert_eq!(
            parse_setting_value("colors.hints.bg", "#bf616a").unwrap(),
            SettingValue::String("#bf616a".to_owned())
        );
        assert_eq!(
            parse_setting_value("url.start_pages", "https://a.test, https://b.test").unwrap(),
            SettingValue::StringList(vec!["https://a.test".to_owned(), "https://b.test".to_owned()])
        );
        assert_eq!(
            parse_setting_value("aliases", "g=open https://example.com, x=close").unwrap(),
            SettingValue::StringMap(BTreeMap::from([
                ("g".to_owned(), "open https://example.com".to_owned()),
                ("x".to_owned(), "close".to_owned()),
            ]))
        );

        let lua_types = lua_types_definitions();
        assert!(lua_types.contains("---@meta"));
        assert!(lua_types.contains("c[\"tabs.position\"] = nil"));
        assert!(lua_types.contains("rt = {}"));
    }

    #[test]
    fn real_fret_autoconfig_fixture() {
        let fixture = r##"
"session.auto_save" = true
"colors.hints.match.fg" = "#bf616a"
"url.default_page" = "https://search.brave.com"

[per_domain."https://archlinux.org/"]
"colors.webpage.darkmode.enabled" = true

[per_domain."https://mail.proton.me"]
"content.notifications.enabled" = "true"

["url.searchengines"]
DEFAULT = "https://search.brave.com/search?q={}"
gh = "https://github.com/search?q={}"

[bindings.normal]
"<Ctrl-x>" = "reload"
"##;
        let temp = TempDir::new("fixture");
        let paths = temp.paths();
        paths.ensure_dirs().unwrap();
        fs::write(&paths.autoconfig_toml, fixture).unwrap();

        let cfg = Config::load(paths).unwrap();
        assert!(cfg.load_warnings().is_empty(), "warnings: {:?}", cfg.load_warnings());
        assert!(cfg.auto_save_session());
        assert_eq!(cfg.get_str("colors.hints.match.fg"), "#bf616a");
        assert_eq!(cfg.default_page(), "https://search.brave.com");
        assert!(cfg.get_bool_for_url("colors.webpage.darkmode.enabled", "https://archlinux.org/packages/"));
        assert!(!cfg.get_bool_for_url("colors.webpage.darkmode.enabled", "https://example.org/"));
        assert_eq!(
            cfg.get_str_for_url("content.notifications.enabled", "https://mail.proton.me/u/0/inbox"),
            "true"
        );
        assert_eq!(
            cfg.search_engines().unwrap().get("DEFAULT").map(String::as_str),
            Some("https://search.brave.com/search?q={}")
        );
        assert_eq!(
            cfg.bindings(Mode::Normal).unwrap().get("<Ctrl-x>"),
            Some(&Some("reload".to_owned()))
        );
    }

    #[test]
    fn precedence_dotted_and_nested_toml_and_autoconfig_isolation() {
        let temp = TempDir::new("precedence");
        let paths = temp.paths();
        paths.ensure_dirs().unwrap();

        fs::write(
            &paths.autoconfig_toml,
            r#"
"tabs.position" = "right"
"tabs.width" = 300
"session.auto_save" = true
"#,
        )
        .unwrap();

        let config_toml_content = r#"
[tabs]
position = "top"

[scrolling]
smooth = false

[bindings.key_mappings]
"<Ctrl-m>" = "<Return>"

[bindings.insert]
"<Ctrl-w>" = false
"#;
        fs::write(&paths.config_toml, config_toml_content).unwrap();

        let mut cfg = Config::load(paths.clone()).unwrap();
        assert!(cfg.load_warnings().is_empty(), "warnings: {:?}", cfg.load_warnings());
        assert_eq!(cfg.tab_position(), TabPosition::Top);
        assert_eq!(cfg.tab_width(), 300);
        assert!(cfg.auto_save_session());
        assert!(!cfg.scrolling_smooth());
        assert_eq!(
            cfg.key_mappings().unwrap().get("<Ctrl-m>").map(String::as_str),
            Some("<Return>")
        );
        assert_eq!(cfg.bindings(Mode::Insert).unwrap().get("<Ctrl-w>"), Some(&None));

        // Mutate one setting at runtime and save autoconfig.toml.
        cfg.set("hints.uppercase", SettingValue::Bool(true), None).unwrap();
        cfg.save_autoconfig().unwrap();

        // config.toml must never be modified.
        assert_eq!(fs::read_to_string(&paths.config_toml).unwrap(), config_toml_content);

        // autoconfig.toml must NOT absorb config.toml-only overrides.
        let saved = fs::read_to_string(&paths.autoconfig_toml).unwrap();
        assert!(saved.contains("Autogenerated by Fret"));
        assert!(saved.contains("[hints]\nuppercase = true"));
        assert!(saved.contains("[tabs]\nposition = \"right\"\nwidth = 300"));
        assert!(!saved.contains("[scrolling]"));
        assert!(!saved.contains("smooth = false"));
        assert!(!saved.contains("<Ctrl-m>"));
    }

    #[test]
    fn per_domain_glob_matching_and_specificity() {
        assert!(url_matches_pattern(
            "https://example.com/docs/intro",
            "https://example.com/docs/intro"
        ));
        assert!(!url_matches_pattern(
            "https://example.com/docs/intro",
            "https://example.com/docs/other"
        ));
        assert!(url_matches_pattern("https://example.com/*", "https://example.com/a/b"));
        assert!(url_matches_pattern("https://example.com/*", "https://example.com"));
        assert!(url_matches_pattern("*.example.com", "https://sub.example.com/page"));
        assert!(url_matches_pattern("*.example.com", "https://example.com/page"));
        assert!(!url_matches_pattern("*.example.com", "https://badexample.com/page"));
        assert!(url_matches_pattern("*://host.test/*", "http://host.test/path"));
        assert!(url_matches_pattern("*://host.test/*", "https://host.test/path"));

        let temp = TempDir::new("specificity");
        let mut cfg = Config::new(temp.paths());
        cfg.set_for_pattern("content.javascript.enabled", SettingValue::Bool(false), "*.example.com")
            .unwrap();
        cfg.set_for_pattern(
            "content.javascript.enabled",
            SettingValue::Bool(true),
            "https://app.example.com/*",
        )
        .unwrap();
        cfg.set_for_pattern(
            "content.javascript.enabled",
            SettingValue::Bool(false),
            "https://app.example.com/static",
        )
        .unwrap();

        assert!(!cfg.get_bool_for_url("content.javascript.enabled", "https://docs.example.com/"));
        assert!(cfg.get_bool_for_url("content.javascript.enabled", "https://app.example.com/home"));
        assert!(!cfg.get_bool_for_url("content.javascript.enabled", "https://app.example.com/static"));
        assert!(cfg.get_bool_for_url("content.javascript.enabled", "https://other.org/"));
    }

    #[test]
    fn config_mutations_and_autoconfig_round_trip() {
        let temp = TempDir::new("mutations");
        let paths = temp.paths();
        let mut cfg = Config::new(paths.clone());

        assert_eq!(
            cfg.cycle_setting_strs("tabs.position", &["left", "right", "top"], None)
                .unwrap(),
            SettingValue::String("right".to_owned())
        );
        assert_eq!(
            cfg.cycle_setting_strs("tabs.position", &["left", "right", "top"], None)
                .unwrap(),
            SettingValue::String("top".to_owned())
        );
        assert_eq!(
            cfg.cycle_setting_strs("tabs.position", &["left", "right", "top"], None)
                .unwrap(),
            SettingValue::String("left".to_owned())
        );

        cfg.dict_add("aliases", "gh", "open https://github.com", None).unwrap();
        assert!(cfg.dict_remove("aliases", "wq", None).unwrap());
        cfg.list_add("content.blocking.whitelist", "https://trusted.test/*", None)
            .unwrap();
        assert!(
            !cfg.list_remove("content.blocking.whitelist", "https://missing.test/*", None)
                .unwrap()
        );
        cfg.bind(Mode::Normal, "gn", "tab-next");
        cfg.unbind(Mode::Normal, "d");
        cfg.set_for_pattern(
            "zoom.default",
            SettingValue::String("125%".to_owned()),
            "https://read.test/*",
        )
        .unwrap();

        cfg.save_autoconfig().unwrap();
        assert!(!cfg.is_dirty());

        let reloaded = Config::load(paths).unwrap();
        assert!(reloaded.load_warnings().is_empty());
        assert_eq!(
            reloaded.aliases().unwrap().get("gh").map(String::as_str),
            Some("open https://github.com")
        );
        assert!(!reloaded.aliases().unwrap().contains_key("wq"));
        assert!(
            reloaded
                .get_string_list("content.blocking.whitelist")
                .contains(&"https://trusted.test/*".to_owned())
        );
        assert_eq!(
            reloaded.bindings(Mode::Normal).unwrap().get("gn"),
            Some(&Some("tab-next".to_owned()))
        );
        assert_eq!(reloaded.bindings(Mode::Normal).unwrap().get("d"), Some(&None));
        assert_eq!(
            reloaded.get_str_for_url("zoom.default", "https://read.test/article"),
            "125%"
        );

        let mut reloaded = reloaded;
        reloaded.unset_setting("aliases", None).unwrap();
        assert!(reloaded.aliases().unwrap().contains_key("wq"));
        reloaded
            .unset_setting("zoom.default", Some("https://read.test/*"))
            .unwrap();
        assert_eq!(
            reloaded.get_str_for_url("zoom.default", "https://read.test/article"),
            "100%"
        );
    }

    #[test]
    fn write_config_toml_dumps_non_defaults_only() {
        let temp = TempDir::new("write-toml");
        let paths = temp.paths();
        let mut cfg = Config::new(paths.clone());
        cfg.set("tabs.width", SettingValue::Int(280), None).unwrap();
        cfg.set("scrolling.smooth", SettingValue::Bool(false), None).unwrap();
        cfg.bind(Mode::Normal, "J", "tab-next");

        let written_path = cfg.write_config_toml().unwrap();
        assert_eq!(written_path, paths.config_toml);
        let content = fs::read_to_string(&written_path).unwrap();
        assert!(content.contains("[tabs]\nwidth = 280"));
        assert!(content.contains("[scrolling]\nsmooth = false"));
        assert!(!content.contains("hints.chars"));
        assert!(content.contains("[bindings.normal]"));

        let reloaded = Config::load(paths).unwrap();
        assert_eq!(reloaded.tab_width(), 280);
        assert!(!reloaded.scrolling_smooth());
        assert_eq!(
            reloaded.bindings(Mode::Normal).unwrap().get("J"),
            Some(&Some("tab-next".to_owned()))
        );
    }

    #[test]
    fn themes_builtins_auto_custom_and_overrides() {
        assert_eq!(builtin_theme("fret").unwrap(), ResolvedTheme::default());
        for name in [
            "fret",
            "fret-light",
            "nord",
            "catppuccin-mocha",
            "gruvbox-dark",
            "dracula",
            "tokyo-night",
            "solarized-dark",
            "riptide",
            "riptide-light",
        ] {
            let theme = builtin_theme(name).unwrap();
            assert_eq!(theme.name, name);
            let expected_dark = !matches!(name, "fret-light" | "riptide-light");
            assert_eq!(theme.is_dark, expected_dark, "{name}");
        }

        let temp = TempDir::new("themes");
        let paths = temp.paths();
        paths.ensure_dirs().unwrap();
        fs::write(
            paths.themes_dir.join("midnight.toml"),
            r##"
[palette]
base = "#0a0c10"
surface = "#11151d"
accent = "#ff7755"

[colors]
"tabs.bar.bg" = "#08090c"
hint_match_fg = "accent"
"##,
        )
        .unwrap();

        let mut cfg = Config::load(paths).unwrap();
        cfg.set("ui.theme", SettingValue::String("auto".to_owned()), None)
            .unwrap();
        cfg.set("ui.auto_theme.dark", SettingValue::String("nord".to_owned()), None)
            .unwrap();
        cfg.set(
            "ui.auto_theme.light",
            SettingValue::String("riptide-light".to_owned()),
            None,
        )
        .unwrap();
        cfg.set_system_prefers_dark(true);
        assert_eq!(cfg.theme().name, "nord");
        cfg.set_system_prefers_dark(false);
        assert_eq!(cfg.theme().name, "riptide-light");

        // Cycle guard when auto_theme points to "auto"
        cfg.set("ui.auto_theme.dark", SettingValue::String("auto".to_owned()), None)
            .unwrap();
        cfg.set_system_prefers_dark(true);
        assert_eq!(cfg.theme().name, "fret");

        // Custom file theme + colors.*/fonts.*/hints.radius overrides
        cfg.set("ui.theme", SettingValue::String("midnight".to_owned()), None)
            .unwrap();
        cfg.set("colors.hints.bg", SettingValue::String("#123456".to_owned()), None)
            .unwrap();
        cfg.set("fonts.default_family", SettingValue::String("Inter".to_owned()), None)
            .unwrap();
        cfg.set("fonts.default_size", SettingValue::String("15px".to_owned()), None)
            .unwrap();
        cfg.set("hints.radius", SettingValue::Int(8), None).unwrap();

        let resolved = cfg.theme();
        assert_eq!(resolved.name, "midnight");
        assert_eq!(resolved.tab_bar_bg, 0x0809_0cff);
        assert_eq!(resolved.hint_match_fg, 0xff77_55ff);
        assert_eq!(resolved.hint_bg, 0x1234_56ff);
        assert_eq!(resolved.font_family, "Inter");
        assert_eq!(resolved.font_size, 15.0);
        assert_eq!(resolved.hint_radius, 8.0);

        // Runtime-defined theme (fret.theme)
        let mut spec = ThemeSpec::default();
        spec.palette.insert("base".to_owned(), "#fafafa".to_owned());
        spec.palette.insert("accent".to_owned(), "#3366ff".to_owned());
        spec.colors
            .insert("tab_selected_accent".to_owned(), "accent".to_owned());
        cfg.define_theme("runtime-light", spec);
        cfg.set("ui.theme", SettingValue::String("runtime-light".to_owned()), None)
            .unwrap();
        let rt_theme = cfg.theme();
        assert_eq!(rt_theme.name, "runtime-light");
        assert!(!rt_theme.is_dark);
        assert_eq!(rt_theme.tab_selected_accent, 0x3366_ffff);
        assert!(cfg.available_themes().contains(&"runtime-light".to_owned()));
    }

    #[test]
    fn quickmarks_and_bookmarks_with_prev_backup() {
        let temp = TempDir::new("marks");
        let paths = temp.paths();

        let mut qm = Quickmarks::load(&paths.quickmarks_file).unwrap();
        qm.add("gh", "https://github.com").unwrap();
        qm.add("my docs", "https://doc.rust-lang.org").unwrap();
        assert_eq!(qm.get("gh"), Some("https://github.com"));
        assert_eq!(qm.get("my docs"), Some("https://doc.rust-lang.org"));

        qm.replace(vec![("arch".to_owned(), "https://archlinux.org".to_owned())])
            .unwrap();
        assert!(qm.backup_path().exists());
        let backup = fs::read_to_string(qm.backup_path()).unwrap();
        assert!(backup.contains("gh https://github.com"));
        assert!(backup.contains("my docs https://doc.rust-lang.org"));

        let qm_reloaded = Quickmarks::load(&paths.quickmarks_file).unwrap();
        assert_eq!(qm_reloaded.len(), 1);
        assert_eq!(qm_reloaded.get("arch"), Some("https://archlinux.org"));

        let mut qm_reloaded = qm_reloaded;
        assert!(qm_reloaded.delete("arch").unwrap());
        assert!(qm_reloaded.is_empty());

        let mut bm = PlainBookmarks::load(&paths.bookmarks_urls_file).unwrap();
        bm.add("https://example.com", "Example Site").unwrap();
        bm.add("https://minimal.test", "").unwrap();
        assert!(bm.contains("https://example.com"));
        assert_eq!(bm.get("https://example.com"), Some("Example Site"));
        assert_eq!(bm.get("https://minimal.test"), Some(""));

        bm.replace(vec![("https://fret.test".to_owned(), "Fret".to_owned())])
            .unwrap();
        assert!(bm.backup_path().exists());
        let bm_backup = fs::read_to_string(bm.backup_path()).unwrap();
        assert!(bm_backup.contains("https://example.com Example Site"));

        let mut bm_reloaded = PlainBookmarks::load(&paths.bookmarks_urls_file).unwrap();
        assert_eq!(
            bm_reloaded.list(),
            vec![("https://fret.test".to_owned(), "Fret".to_owned())]
        );
        assert!(bm_reloaded.delete("https://fret.test").unwrap());
        assert!(bm_reloaded.is_empty());
    }

    #[test]
    fn session_save_restore_and_empty_guard() {
        let temp = TempDir::new("sessions");
        let store = SessionStore::new(temp.paths().sessions_dir);

        assert!(store.session_path("../escape").is_err());
        assert!(store.session_path("bad/name").is_err());
        assert!(store.session_path("").is_err());

        let session = Session {
            version: 1,
            name: "work".to_owned(),
            windows: vec![SessionWindow {
                active_workspace_id: 2,
                private: false,
                tabs: vec![
                    SessionTab {
                        url: "https://example.com".to_owned(),
                        title: "Example".to_owned(),
                        pinned: true,
                        active: false,
                        workspace_id: 1,
                        scroll_y: 120.5,
                        view_id: 10,
                        private: false,
                        favicon_key: None,
                    },
                    SessionTab {
                        url: "https://docs.rs".to_owned(),
                        title: "Docs".to_owned(),
                        pinned: false,
                        active: true,
                        workspace_id: 2,
                        scroll_y: 0.0,
                        view_id: 11,
                        private: false,
                        favicon_key: None,
                    },
                    SessionTab {
                        url: "https://secret.test".to_owned(),
                        title: "Private".to_owned(),
                        pinned: false,
                        active: false,
                        workspace_id: 2,
                        scroll_y: 0.0,
                        view_id: 12,
                        private: true,
                        favicon_key: None,
                    },
                ],
                workspaces: vec![
                    WorkspaceInfo {
                        id: 1,
                        name: "Pinned".to_owned(),
                        icon: "pin".to_owned(),
                        accent: 0x7aa2_f7ff,
                    },
                    WorkspaceInfo {
                        id: 2,
                        name: "Dev".to_owned(),
                        icon: "code".to_owned(),
                        accent: 0x9ece_6aff,
                    },
                ],
                split_layout: Some(SplitNode::Split {
                    direction: SplitDirection::Horizontal,
                    ratio: 0.5,
                    first: Box::new(SplitNode::Leaf(10)),
                    second: Box::new(SplitNode::Leaf(11)),
                }),
            }],
        };

        let outcome = store.save("work", &session).unwrap();
        assert!(matches!(outcome, SessionSaveOutcome::Saved(_)));
        assert_eq!(store.list().unwrap(), vec!["work".to_owned()]);

        let loaded = store.load("work").unwrap();
        assert_eq!(loaded.tab_count(), 2);
        assert_eq!(loaded.windows[0].workspaces.len(), 2);
        assert_eq!(loaded.windows[0].tabs[0].scroll_y, 120.5);
        assert!(matches!(
            loaded.windows[0].split_layout,
            Some(SplitNode::Split {
                direction: SplitDirection::Horizontal,
                ..
            })
        ));

        // Guard against overwriting non-empty session with an empty/private-only session.
        let private_only = Session {
            version: 1,
            name: "work".to_owned(),
            windows: vec![SessionWindow {
                private: true,
                tabs: vec![SessionTab {
                    url: "https://private.only".to_owned(),
                    private: true,
                    ..Default::default()
                }],
                ..Default::default()
            }],
        };
        assert_eq!(
            store.save("work", &private_only).unwrap(),
            SessionSaveOutcome::SkippedEmptyOverwrite
        );
        assert_eq!(store.load("work").unwrap().tab_count(), 2);

        // Explicit force bypasses the guard.
        assert!(matches!(
            store.save_with_options("work", &private_only, true).unwrap(),
            SessionSaveOutcome::Saved(_)
        ));
        assert!(store.load("work").unwrap().is_empty());
        assert!(store.delete("work").unwrap());
        assert!(!store.exists("work"));
    }

    #[test]
    fn config_watcher_tracks_edits_themes_modules_and_symlinks() {
        let temp = TempDir::new("watcher");
        let paths = temp.paths();
        paths.ensure_dirs().unwrap();

        let real_lua = temp.path().join("dotfile_config.lua");
        fs::write(&real_lua, "fret.notify('v1')").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real_lua, &paths.config_lua).unwrap();
        #[cfg(not(unix))]
        fs::write(&paths.config_lua, "fret.notify('v1')").unwrap();

        let module_path = temp.path().join("helper.lua");
        fs::write(&module_path, "return 1").unwrap();

        let mut watcher = ConfigWatcher::new(&paths);
        watcher.add_lua_module(&module_path);
        assert!(watcher.poll().is_empty());

        // Ensure mtime advances even on filesystems with coarse timestamp resolution.
        thread::sleep(Duration::from_millis(20));
        let _ = SystemTime::now();

        fs::write(&paths.config_toml, "\"tabs.width\" = 260\n").unwrap();
        fs::write(&real_lua, "fret.notify('version 2')").unwrap();
        let theme_path = paths.themes_dir.join("ocean.toml");
        fs::write(&theme_path, "[palette]\nbase = \"#102030\"\n").unwrap();
        fs::write(&module_path, "return 42").unwrap();

        let events = watcher.poll();
        assert!(events.iter().any(|e| e.kind == WatchKind::ConfigToml));
        assert!(events.iter().any(|e| e.kind == WatchKind::ConfigLua));
        assert!(
            events
                .iter()
                .any(|e| e.kind == WatchKind::Theme && e.path == theme_path)
        );
        assert!(
            events
                .iter()
                .any(|e| e.kind == WatchKind::LuaModule && e.path == module_path)
        );

        // Second poll with no changes is quiet.
        assert!(watcher.poll().is_empty());

        // Deleting a theme file emits a Theme event.
        fs::remove_file(&theme_path).unwrap();
        let events = watcher.poll();
        assert!(
            events
                .iter()
                .any(|e| e.kind == WatchKind::Theme && e.path == theme_path)
        );
    }

    #[test]
    fn cli_options_parsing() {
        let parsed = CliOptions::parse_args([
            "--basedir",
            "/tmp/fret-test",
            "--paths",
            "--lua-types",
            "--hub=/opt/bin/Hub",
            "--profile",
            "work",
            "--cpu-frames",
            "--target",
            "tab-bg",
            ":set tabs.width 260",
            "https://example.com",
            "--",
            "--extra-flag",
            "value",
        ])
        .unwrap();

        assert_eq!(parsed.basedir, Some(PathBuf::from("/tmp/fret-test")));
        assert!(parsed.show_paths);
        assert!(parsed.show_lua_types);
        assert_eq!(parsed.hub_path, Some(PathBuf::from("/opt/bin/Hub")));
        assert!(parsed.has_profile_option);
        assert!(parsed.uses_cpu_frames);
        assert_eq!(parsed.target, Some(OpenTarget::TabBg));
        assert_eq!(parsed.commands, vec!["set tabs.width 260".to_owned()]);
        assert_eq!(parsed.urls, vec!["https://example.com".to_owned()]);
        assert_eq!(
            parsed.extra_hub_args,
            vec![
                "--profile=work".to_owned(),
                "--extra-flag".to_owned(),
                "value".to_owned()
            ]
        );

        let paths = parsed.config_paths();
        assert_eq!(paths.config_dir, PathBuf::from("/tmp/fret-test/config"));
        assert_eq!(paths.data_dir, PathBuf::from("/tmp/fret-test/data"));

        assert!(CliOptions::parse_args(["--unknown"]).is_err());
        assert!(CliOptions::parse_args(["--target", "mars"]).is_err());
        assert!(CliOptions::parse_args([":"]).is_err());
        assert!(CliOptions::parse_args(["--hub"]).is_err());
    }
}
