/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Shared mutable state and value conversion helpers for the Lua 5.4 runtime.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc;

use mlua::{Lua, RegistryKey, Table, Value};
use serde_json::{Map as JsonMap, Value as JsonValue};

use crate::contract::{
    FloatOverlay, FloatPosition, HighlightKind, LuaAction, LuaHostSnapshot, MessageLevel, Mode, OpenTarget,
    PanelOverlay, PanelSide, SettingValue, StyledSpan,
};

use super::events::EventRegistry;
use super::pack::PluginManager;
use super::sandbox::{PermissionKind, PermissionStore};
use super::spawn::AsyncCompletion;
use super::timers::TimerRegistry;

/// Settings whose values are always string-to-string maps, even when initialized with `{}`.
pub const MAP_SETTINGS: &[&str] = &[
    "aliases",
    "bindings.key_mappings",
    "content.call_mute_keys",
    "content.headers.custom",
    "hints.selectors",
    "url.searchengines",
];

const MAX_JSON_DEPTH: usize = 64;

/// Configuration used when constructing a [`super::LuaRuntime`].
#[derive(Clone, Debug)]
pub struct LuaRuntimeConfig {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub version: String,
    pub fret_commit: Option<String>,
    pub platform: String,
}

impl LuaRuntimeConfig {
    pub fn new(config_dir: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            config_dir,
            data_dir,
            version: "0.27.1".to_owned(),
            fret_commit: None,
            platform: current_platform().to_owned(),
        }
    }
}

fn current_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

pub struct LuaCallEntry {
    pub callback: RegistryKey,
    pub plugin: Option<String>,
}

pub struct RegisteredCommand {
    pub desc: String,
    pub handler: RegistryKey,
    pub complete: Option<RegistryKey>,
    pub plugin: Option<String>,
}

pub struct StatusbarWidget {
    pub callback: RegistryKey,
    pub plugin: Option<String>,
}

pub struct FloatState {
    pub overlay: FloatOverlay,
    pub is_open: bool,
    pub keys: BTreeMap<String, RegistryKey>,
    pub on_close: Option<RegistryKey>,
    pub plugin: Option<String>,
}

pub struct PanelState {
    pub overlay: PanelOverlay,
    pub is_open: bool,
    pub keys: BTreeMap<String, RegistryKey>,
    pub on_close: Option<RegistryKey>,
    pub plugin: Option<String>,
}

pub struct PageState {
    pub is_open: bool,
    pub on_message: Option<RegistryKey>,
    pub on_move: Option<RegistryKey>,
    pub plugin: String,
}

pub struct SelectCallbackState {
    pub items: RegistryKey,
    pub callback: RegistryKey,
    pub plugin: Option<String>,
}

pub struct CallbackEntry {
    pub callback: RegistryKey,
    pub plugin: Option<String>,
}

/// Interior state shared between `LuaRuntime` and Lua closures/userdata.
///
/// Invariant: never hold a `RefCell` borrow across any call into Lua.
pub struct SharedState {
    pub config: LuaRuntimeConfig,
    pub host_snapshot: LuaHostSnapshot,
    pub settings_cache: BTreeMap<String, SettingValue>,
    pub actions: Vec<LuaAction>,
    pub next_id: u64,
    pub lua_calls: BTreeMap<u64, LuaCallEntry>,
    pub commands: BTreeMap<String, RegisteredCommand>,
    pub events: EventRegistry,
    pub timers: TimerRegistry,
    pub statusbar_widgets: BTreeMap<String, StatusbarWidget>,
    pub floats: BTreeMap<u64, FloatState>,
    pub panels: BTreeMap<u64, PanelState>,
    pub pages: BTreeMap<u64, PageState>,
    pub ui_select_callbacks: BTreeMap<u64, SelectCallbackState>,
    pub ui_input_callbacks: BTreeMap<u64, CallbackEntry>,
    pub ui_pick_files_callbacks: BTreeMap<u64, CallbackEntry>,
    pub page_eval_callbacks: BTreeMap<u64, CallbackEntry>,
    pub page_selection_callbacks: BTreeMap<u64, CallbackEntry>,
    pub page_hint_callbacks: BTreeMap<u64, CallbackEntry>,
    pub history_callbacks: BTreeMap<u64, CallbackEntry>,
    pub bookmarks_callbacks: BTreeMap<u64, CallbackEntry>,
    pub quickmarks_callbacks: BTreeMap<u64, CallbackEntry>,
    pub set_marks_callbacks: BTreeMap<u64, CallbackEntry>,
    pub async_callbacks: BTreeMap<u64, CallbackEntry>,
    pub async_tx: mpsc::Sender<AsyncCompletion>,
    pub async_rx: mpsc::Receiver<AsyncCompletion>,
    pub plugins: PluginManager,
    pub permissions: PermissionStore,
}

impl SharedState {
    pub fn new(config: LuaRuntimeConfig) -> Self {
        let permissions_path = config.data_dir.join("plugin-permissions.json");
        let lock_path = config.data_dir.join("fret-pack-lock.json");
        let (async_tx, async_rx) = mpsc::channel();
        Self {
            config,
            host_snapshot: LuaHostSnapshot::default(),
            settings_cache: BTreeMap::new(),
            actions: Vec::new(),
            next_id: 1,
            lua_calls: BTreeMap::new(),
            commands: BTreeMap::new(),
            events: EventRegistry::new(),
            timers: TimerRegistry::new(),
            statusbar_widgets: BTreeMap::new(),
            floats: BTreeMap::new(),
            panels: BTreeMap::new(),
            pages: BTreeMap::new(),
            ui_select_callbacks: BTreeMap::new(),
            ui_input_callbacks: BTreeMap::new(),
            ui_pick_files_callbacks: BTreeMap::new(),
            page_eval_callbacks: BTreeMap::new(),
            page_selection_callbacks: BTreeMap::new(),
            page_hint_callbacks: BTreeMap::new(),
            history_callbacks: BTreeMap::new(),
            bookmarks_callbacks: BTreeMap::new(),
            quickmarks_callbacks: BTreeMap::new(),
            set_marks_callbacks: BTreeMap::new(),
            async_callbacks: BTreeMap::new(),
            async_tx,
            async_rx,
            plugins: PluginManager::new(lock_path),
            permissions: PermissionStore::load_or_default(permissions_path),
        }
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    pub fn push_action(&mut self, action: LuaAction) {
        self.actions.push(action);
    }

    pub fn drain_actions(&mut self) -> Vec<LuaAction> {
        std::mem::take(&mut self.actions)
    }

    /// Verifies that the calling plugin (if any and untrusted) holds `kind`.
    pub fn check_permission(&self, plugin: &Option<String>, kind: PermissionKind) -> mlua::Result<()> {
        let Some(plugin_name) = plugin.as_deref() else {
            return Ok(());
        };
        let (trusted, requested) = self.plugins.permission_context(plugin_name);
        if trusted {
            return Ok(());
        }
        if self.permissions.is_allowed(plugin_name, &requested, &kind) {
            return Ok(());
        }
        let reason = match kind {
            PermissionKind::Ui => format!("plugin '{plugin_name}' lacks 'ui' permission"),
            PermissionKind::Spawn => format!("plugin '{plugin_name}' lacks 'spawn' permission"),
            PermissionKind::Pages(url) => {
                format!("plugin '{plugin_name}' lacks 'pages' permission for '{url}'")
            }
            PermissionKind::Keys => format!("plugin '{plugin_name}' lacks 'keys' permission"),
            PermissionKind::History => format!("plugin '{plugin_name}' lacks 'history' permission"),
            PermissionKind::Marks => format!("plugin '{plugin_name}' lacks 'marks' permission"),
            PermissionKind::Files => format!("plugin '{plugin_name}' lacks 'files' permission"),
            PermissionKind::Settings => format!("plugin '{plugin_name}' lacks 'settings' permission"),
            PermissionKind::Secrets => format!("plugin '{plugin_name}' lacks 'secrets' permission"),
        };
        Err(mlua::Error::runtime(reason))
    }
}

pub fn lua_err(message: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(message.into())
}

pub fn is_map_setting(name: &str) -> bool {
    MAP_SETTINGS.contains(&name)
}

pub fn lua_to_setting_value(name: &str, value: Value) -> mlua::Result<SettingValue> {
    match value {
        Value::Boolean(b) => Ok(SettingValue::Bool(b)),
        Value::Integer(i) => Ok(SettingValue::Int(i)),
        Value::Number(n) => {
            if n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
                Ok(SettingValue::Int(n as i64))
            } else {
                Ok(SettingValue::Float(n))
            }
        }
        Value::String(s) => Ok(SettingValue::String(s.to_str()?.to_owned())),
        Value::Table(table) => table_to_setting_value(name, &table),
        other => Err(lua_err(format!(
            "setting '{name}': unsupported Lua value type '{}'",
            other.type_name()
        ))),
    }
}

fn table_to_setting_value(name: &str, table: &Table) -> mlua::Result<SettingValue> {
    let mut entries = Vec::new();
    let mut all_consecutive_ints = true;
    let mut max_int_key: i64 = 0;

    for pair in table.pairs::<Value, Value>() {
        let (key, val) = pair?;
        match &key {
            Value::Integer(i) if *i >= 1 => {
                max_int_key = max_int_key.max(*i);
            }
            _ => {
                all_consecutive_ints = false;
            }
        }
        entries.push((key, val));
    }

    if entries.is_empty() {
        return if is_map_setting(name) {
            Ok(SettingValue::StringMap(BTreeMap::new()))
        } else {
            Ok(SettingValue::StringList(Vec::new()))
        };
    }

    let is_sequence = all_consecutive_ints && max_int_key as usize == entries.len();
    if is_sequence {
        let mut indexed: Vec<(i64, String)> = Vec::with_capacity(entries.len());
        for (key, val) in entries {
            let idx = match key {
                Value::Integer(i) => i,
                _ => unreachable!("checked above"),
            };
            indexed.push((idx, lua_scalar_to_string(&val)?));
        }
        indexed.sort_by_key(|(idx, _)| *idx);
        Ok(SettingValue::StringList(indexed.into_iter().map(|(_, s)| s).collect()))
    } else {
        let mut map = BTreeMap::new();
        for (key, val) in entries {
            let k = lua_scalar_to_string(&key)?;
            let v = lua_scalar_to_string(&val)?;
            map.insert(k, v);
        }
        Ok(SettingValue::StringMap(map))
    }
}

pub fn lua_scalar_to_string(value: &Value) -> mlua::Result<String> {
    match value {
        Value::String(s) => Ok(s.to_str()?.to_owned()),
        Value::Integer(i) => Ok(i.to_string()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Boolean(b) => Ok(b.to_string()),
        other => Err(lua_err(format!("expected scalar value, got '{}'", other.type_name()))),
    }
}

pub fn setting_value_to_lua(lua: &Lua, value: &SettingValue) -> mlua::Result<Value> {
    match value {
        SettingValue::Bool(b) => Ok(Value::Boolean(*b)),
        SettingValue::Int(i) => Ok(Value::Integer(*i)),
        SettingValue::Float(f) => Ok(Value::Number(*f)),
        SettingValue::String(s) => Ok(Value::String(lua.create_string(s)?)),
        SettingValue::StringList(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (index, item) in items.iter().enumerate() {
                table.raw_set(index + 1, item.as_str())?;
            }
            Ok(Value::Table(table))
        }
        SettingValue::StringMap(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (key, val) in map {
                table.raw_set(key.as_str(), val.as_str())?;
            }
            Ok(Value::Table(table))
        }
    }
}

pub fn lua_to_json(value: Value, depth: usize) -> mlua::Result<JsonValue> {
    if depth > MAX_JSON_DEPTH {
        return Err(lua_err("JSON encoding exceeded maximum nesting depth"));
    }
    match value {
        Value::Nil => Ok(JsonValue::Null),
        Value::Boolean(b) => Ok(JsonValue::Bool(b)),
        Value::Integer(i) => Ok(JsonValue::Number(i.into())),
        Value::Number(n) => serde_json::Number::from_f64(n)
            .map(JsonValue::Number)
            .ok_or_else(|| lua_err("cannot encode NaN or infinite number as JSON")),
        Value::String(s) => Ok(JsonValue::String(s.to_str()?.to_owned())),
        Value::Table(table) => {
            let mut entries = Vec::new();
            let mut all_consecutive_ints = true;
            let mut max_int_key: i64 = 0;

            for pair in table.pairs::<Value, Value>() {
                let (k, v) = pair?;
                match &k {
                    Value::Integer(i) if *i >= 1 => {
                        max_int_key = max_int_key.max(*i);
                    }
                    _ => {
                        all_consecutive_ints = false;
                    }
                }
                entries.push((k, v));
            }

            if entries.is_empty() {
                return Ok(JsonValue::Object(JsonMap::new()));
            }

            if all_consecutive_ints && max_int_key as usize == entries.len() {
                let mut indexed = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let idx = match k {
                        Value::Integer(i) => i,
                        _ => unreachable!("checked above"),
                    };
                    indexed.push((idx, lua_to_json(v, depth + 1)?));
                }
                indexed.sort_by_key(|(idx, _)| *idx);
                Ok(JsonValue::Array(indexed.into_iter().map(|(_, v)| v).collect()))
            } else {
                let mut map = JsonMap::with_capacity(entries.len());
                for (k, v) in entries {
                    let key_str = lua_scalar_to_string(&k)?;
                    map.insert(key_str, lua_to_json(v, depth + 1)?);
                }
                Ok(JsonValue::Object(map))
            }
        }
        other => Err(lua_err(format!("cannot encode Lua '{}' as JSON", other.type_name()))),
    }
}

pub fn json_to_lua(lua: &Lua, value: &JsonValue) -> mlua::Result<Value> {
    match value {
        JsonValue::Null => Ok(Value::Nil),
        JsonValue::Bool(b) => Ok(Value::Boolean(*b)),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(Value::Integer(i))
            } else if let Some(u) = n.as_u64() {
                if u <= i64::MAX as u64 {
                    Ok(Value::Integer(u as i64))
                } else {
                    Ok(Value::Number(u as f64))
                }
            } else if let Some(f) = n.as_f64() {
                Ok(Value::Number(f))
            } else {
                Ok(Value::Nil)
            }
        }
        JsonValue::String(s) => Ok(Value::String(lua.create_string(s)?)),
        JsonValue::Array(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (idx, item) in items.iter().enumerate() {
                table.raw_set(idx + 1, json_to_lua(lua, item)?)?;
            }
            Ok(Value::Table(table))
        }
        JsonValue::Object(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (k, v) in map {
                table.raw_set(k.as_str(), json_to_lua(lua, v)?)?;
            }
            Ok(Value::Table(table))
        }
    }
}

pub fn parse_highlight_kind(name: &str) -> HighlightKind {
    match name.trim().to_ascii_lowercase().as_str() {
        "title" => HighlightKind::Title,
        "muted" => HighlightKind::Muted,
        "accent" => HighlightKind::Accent,
        "match" => HighlightKind::Match,
        "url" => HighlightKind::Url,
        "key" => HighlightKind::Key,
        "info" => HighlightKind::Info,
        "warning" => HighlightKind::Warning,
        "error" => HighlightKind::Error,
        _ => HighlightKind::Normal,
    }
}

/// Parses `lines` from `fret.ui.float` / `fret.ui.panel` options.
///
/// Accepts plain strings or arrays of strings / `{ text, highlight }` tuples.
pub fn parse_styled_lines(value: Value) -> mlua::Result<Vec<Vec<StyledSpan>>> {
    let table = match value {
        Value::Table(table) => table,
        Value::Nil => return Ok(Vec::new()),
        Value::String(s) => {
            return Ok(vec![vec![StyledSpan {
                text: s.to_str()?.to_owned(),
                highlight: HighlightKind::Normal,
            }]]);
        }
        other => {
            return Err(lua_err(format!(
                "lines must be a table of strings or span lists, got '{}'",
                other.type_name()
            )));
        }
    };

    let mut lines = Vec::new();
    for entry in table.sequence_values::<Value>() {
        match entry? {
            Value::String(s) => {
                lines.push(vec![StyledSpan {
                    text: s.to_str()?.to_owned(),
                    highlight: HighlightKind::Normal,
                }]);
            }
            Value::Table(chunks) => {
                let mut spans = Vec::new();
                for chunk in chunks.sequence_values::<Value>() {
                    match chunk? {
                        Value::String(s) => spans.push(StyledSpan {
                            text: s.to_str()?.to_owned(),
                            highlight: HighlightKind::Normal,
                        }),
                        Value::Table(pair) => {
                            let text: String = pair.raw_get(1)?;
                            let highlight_name: Option<String> = pair.raw_get(2)?;
                            let highlight = highlight_name
                                .as_deref()
                                .map(parse_highlight_kind)
                                .unwrap_or(HighlightKind::Normal);
                            spans.push(StyledSpan { text, highlight });
                        }
                        other => {
                            return Err(lua_err(format!(
                                "line chunk must be a string or {{text, highlight}}, got '{}'",
                                other.type_name()
                            )));
                        }
                    }
                }
                lines.push(spans);
            }
            other => {
                return Err(lua_err(format!(
                    "line entry must be a string or span list, got '{}'",
                    other.type_name()
                )));
            }
        }
    }
    Ok(lines)
}

pub fn parse_float_position(name: Option<&str>) -> mlua::Result<FloatPosition> {
    match name.unwrap_or("center") {
        "center" => Ok(FloatPosition::Center),
        "top" => Ok(FloatPosition::Top),
        "bottom" => Ok(FloatPosition::Bottom),
        "top-right" | "top_right" => Ok(FloatPosition::TopRight),
        "bottom-right" | "bottom_right" => Ok(FloatPosition::BottomRight),
        other => Err(lua_err(format!("invalid float position '{other}'"))),
    }
}

pub fn parse_panel_side(name: Option<&str>, default: PanelSide) -> mlua::Result<PanelSide> {
    match name {
        None => Ok(default),
        Some("left") => Ok(PanelSide::Left),
        Some("right") => Ok(PanelSide::Right),
        Some("bottom") => Ok(PanelSide::Bottom),
        Some(other) => Err(lua_err(format!("invalid panel side '{other}'"))),
    }
}

pub fn parse_open_target(name: Option<&str>) -> mlua::Result<OpenTarget> {
    match name.unwrap_or("current") {
        "current" => Ok(OpenTarget::Current),
        "tab" => Ok(OpenTarget::Tab),
        "tab-bg" | "tab_bg" => Ok(OpenTarget::TabBg),
        "window" => Ok(OpenTarget::Window),
        "private" => Ok(OpenTarget::Private),
        other => Err(lua_err(format!("invalid open target '{other}'"))),
    }
}

pub fn parse_message_level(name: Option<&str>) -> mlua::Result<MessageLevel> {
    match name.unwrap_or("info") {
        "info" => Ok(MessageLevel::Info),
        "warning" | "warn" => Ok(MessageLevel::Warning),
        "error" | "err" => Ok(MessageLevel::Error),
        other => Err(lua_err(format!("invalid message level '{other}'"))),
    }
}

pub fn parse_mode(name: &str) -> mlua::Result<Mode> {
    Mode::from_name(name).ok_or_else(|| lua_err(format!("unknown mode '{name}'")))
}

pub fn parse_mode_list(value: Value) -> mlua::Result<Vec<Mode>> {
    match value {
        Value::String(s) => Ok(vec![parse_mode(&s.to_str()?)?]),
        Value::Table(table) => {
            let mut modes = Vec::new();
            for entry in table.sequence_values::<String>() {
                modes.push(parse_mode(&entry?)?);
            }
            if modes.is_empty() {
                return Err(lua_err("mode list cannot be empty"));
            }
            Ok(modes)
        }
        other => Err(lua_err(format!(
            "mode must be a string or list of strings, got '{}'",
            other.type_name()
        ))),
    }
}

pub fn parse_string_list(value: Value) -> mlua::Result<Vec<String>> {
    match value {
        Value::String(s) => Ok(vec![s.to_str()?.to_owned()]),
        Value::Table(table) => {
            let mut items = Vec::new();
            for entry in table.sequence_values::<String>() {
                items.push(entry?);
            }
            Ok(items)
        }
        Value::Nil => Ok(Vec::new()),
        other => Err(lua_err(format!(
            "expected string or list of strings, got '{}'",
            other.type_name()
        ))),
    }
}

pub fn validate_identifier(name: &str, kind: &str) -> mlua::Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(lua_err(format!(
            "invalid {kind} '{name}': only ASCII letters, digits, '-', and '_' are allowed"
        )));
    }
    Ok(())
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if path == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home);
    }
    if let Some(rest) = path.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

pub fn is_internal_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    ["fret://", "about:", "file:", "data:", "javascript:"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

pub fn extract_host(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    let idx = trimmed.find("://")?;
    let after_scheme = &trimmed[idx + 3..];
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or(after_scheme);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_port.starts_with('[') {
        let end = host_port.find(']')?;
        return Some(&host_port[..=end]);
    }
    let host = host_port.split(':').next().unwrap_or(host_port);
    if host.is_empty() { None } else { Some(host) }
}

/// Matches a Fret URL pattern against a URL.
///
/// Supports `"*"`, host globs like `"*.example.com"` (matches apex and subdomains),
/// bare hosts like `"example.com"`, scheme+host patterns like `"https://meet.example.com"`,
/// and general `*`/`?` globs against the full URL.
pub fn url_matches_pattern(pattern: &str, url: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() {
        return false;
    }
    if pat == "*" || pat == "*://*/*" || pat == "<all_urls>" {
        return true;
    }

    let pat_lower = pat.to_ascii_lowercase();
    let url_lower = url.trim().to_ascii_lowercase();

    if pat_lower.contains("://") {
        if glob_match(&pat_lower, &url_lower) {
            return true;
        }
        // Treat scheme+host without path (e.g. "https://meet.example.com") as matching any path.
        if let Some(after) = pat_lower.split_once("://").map(|(_, rest)| rest)
            && !after.contains('/')
        {
            let with_slash = format!("{pat_lower}/*");
            if glob_match(&with_slash, &url_lower) {
                return true;
            }
        }
        return false;
    }

    if let Some(host) = extract_host(&url_lower) {
        if let Some(domain) = pat_lower.strip_prefix("*.")
            && !domain.contains(['/', '*', '?'])
        {
            return host == domain || host.ends_with(&format!(".{domain}"));
        }
        if !pat_lower.contains(['/', '*', '?']) {
            return host == pat_lower;
        }
        if !pat_lower.contains('/') && glob_match(&pat_lower, host) {
            return true;
        }
    }

    glob_match(&pat_lower, &url_lower)
}

/// Simple `*` and `?` glob matcher with no regex dependencies.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(s) = star_idx {
            pi = s + 1;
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
