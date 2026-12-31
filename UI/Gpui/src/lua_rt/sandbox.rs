/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Plugin permission model, approval store, and sandboxed Lua environment builder.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use mlua::{Function, Lua, Table, Value};
use serde::{Deserialize, Serialize};

use super::config_proxy::ConfigProxy;
use super::state::{is_internal_url, lua_err, url_matches_pattern};

/// Capabilities a plugin can request in `plugin.toml` and receive via approval.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginPermissions {
    pub ui: bool,
    pub spawn: bool,
    pub pages: Vec<String>,
    pub keys: bool,
    pub history: bool,
    pub marks: bool,
    pub files: bool,
    pub settings: bool,
    pub secrets: bool,
}

impl PluginPermissions {
    pub fn has_any(&self) -> bool {
        self.ui
            || self.spawn
            || !self.pages.is_empty()
            || self.keys
            || self.history
            || self.marks
            || self.files
            || self.settings
            || self.secrets
    }
}

/// Runtime permission check performed before executing sensitive APIs on behalf of a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionKind {
    Ui,
    Spawn,
    Pages(String),
    Keys,
    History,
    Marks,
    Files,
    Settings,
    Secrets,
}

/// Persistent approval store located at `<data_dir>/plugin-permissions.json`.
pub struct PermissionStore {
    path: PathBuf,
    approved: BTreeMap<String, PluginPermissions>,
    read_only: bool,
}

impl PermissionStore {
    pub fn load_or_default(path: PathBuf) -> Self {
        let (approved, read_only) = load_permissions_file(&path);
        Self {
            path,
            approved,
            read_only,
        }
    }

    pub fn approved_for(&self, plugin: &str) -> PluginPermissions {
        self.approved.get(plugin).cloned().unwrap_or_default()
    }

    pub fn set_approved(&mut self, plugin: &str, perms: PluginPermissions) -> anyhow::Result<()> {
        self.approved.insert(plugin.to_owned(), perms);
        self.save()
    }

    pub fn revoke(&mut self, plugin: &str) -> anyhow::Result<()> {
        self.approved.remove(plugin);
        self.save()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.read_only,
            "refusing to overwrite unreadable permissions file {}",
            self.path.display()
        );
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&self.approved)?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn is_allowed(&self, plugin: &str, requested: &PluginPermissions, kind: &PermissionKind) -> bool {
        let Some(approved) = self.approved.get(plugin) else {
            return false;
        };
        match kind {
            PermissionKind::Ui => requested.ui && approved.ui,
            PermissionKind::Spawn => requested.spawn && approved.spawn,
            PermissionKind::Pages(url) => {
                if is_internal_url(url) {
                    return false;
                }
                let requested_ok = requested.pages.iter().any(|pat| url_matches_pattern(pat, url));
                let approved_ok = approved.pages.iter().any(|pat| url_matches_pattern(pat, url));
                requested_ok && approved_ok
            }
            PermissionKind::Keys => requested.keys && approved.keys,
            PermissionKind::History => requested.history && approved.history,
            PermissionKind::Marks => requested.marks && approved.marks,
            PermissionKind::Files => requested.files && approved.files,
            PermissionKind::Settings => requested.settings && approved.settings,
            PermissionKind::Secrets => requested.secrets && approved.secrets,
        }
    }
}

fn load_permissions_file(path: &Path) -> (BTreeMap<String, PluginPermissions>, bool) {
    if !path.exists() {
        return (BTreeMap::new(), false);
    }
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) => {
            eprintln!("Could not read plugin permissions {}: {err}", path.display());
            return (BTreeMap::new(), true);
        }
    };
    match serde_json::from_str(&raw) {
        Ok(parsed) => (parsed, false),
        Err(err) => {
            eprintln!("Could not parse plugin permissions {}: {err}", path.display());
            (BTreeMap::new(), true)
        }
    }
}

fn copy_table_shallow(lua: &Lua, src: &Table, omit: &[&str]) -> mlua::Result<Table> {
    let dst = lua.create_table()?;
    for pair in src.pairs::<Value, Value>() {
        let (k, v) = pair?;
        if let Value::String(s) = &k
            && let Ok(name) = s.to_str()
            && omit.contains(&&*name)
        {
            continue;
        }
        dst.raw_set(k, v)?;
    }
    Ok(dst)
}

/// Builds a Lua execution environment for a plugin.
///
/// Untrusted plugins receive a restricted stdlib without `io`, `package`, `debug`, `dofile`,
/// `loadfile`, `os.execute`, `os.getenv`, `os.remove`, `os.rename`, `os.exit`, `os.tmpname`,
/// `collectgarbage`, or `string.dump`. Trusted plugins inherit the full global table.
pub fn create_plugin_env(
    lua: &Lua,
    plugin_name: &str,
    fret_table: Table,
    c_proxy: ConfigProxy,
    require_fn: Function,
    trusted: bool,
) -> mlua::Result<Table> {
    let globals = lua.globals();
    let env = lua.create_table()?;
    let c_value = lua.create_userdata(c_proxy)?;

    if trusted {
        let meta = lua.create_table()?;
        meta.raw_set("__index", globals)?;
        env.set_metatable(Some(meta));
    } else {
        const SAFE_GLOBALS: &[&str] = &[
            "assert",
            "error",
            "ipairs",
            "next",
            "pairs",
            "pcall",
            "xpcall",
            "select",
            "tonumber",
            "tostring",
            "type",
            "rawget",
            "rawset",
            "rawequal",
            "rawlen",
            "setmetatable",
            "print",
            "_VERSION",
        ];
        for name in SAFE_GLOBALS {
            let value: Value = globals.raw_get(*name)?;
            env.raw_set(*name, value)?;
        }
        // Hide the shared Lua string metatable so untrusted plugins cannot reach the global `string` table or `string.dump`.
        let real_getmetatable: Function = globals.raw_get("getmetatable")?;
        env.raw_set(
            "getmetatable",
            lua.create_function(move |_lua, value: Value| {
                if matches!(value, Value::String(_)) {
                    return Ok(Value::Nil);
                }
                real_getmetatable.call::<Value>(value)
            })?,
        )?;

        if let Value::Table(math_tbl) = globals.raw_get::<Value>("math")? {
            env.raw_set("math", copy_table_shallow(lua, &math_tbl, &[])?)?;
        }
        if let Value::Table(table_tbl) = globals.raw_get::<Value>("table")? {
            env.raw_set("table", copy_table_shallow(lua, &table_tbl, &[])?)?;
        }
        if let Value::Table(utf8_tbl) = globals.raw_get::<Value>("utf8")? {
            env.raw_set("utf8", copy_table_shallow(lua, &utf8_tbl, &[])?)?;
        }
        if let Value::Table(string_tbl) = globals.raw_get::<Value>("string")? {
            env.raw_set("string", copy_table_shallow(lua, &string_tbl, &["dump"])?)?;
        }
        if let Value::Table(os_tbl) = globals.raw_get::<Value>("os")? {
            let safe_os = lua.create_table()?;
            for field in ["clock", "date", "difftime", "time"] {
                let value: Value = os_tbl.raw_get(field)?;
                safe_os.raw_set(field, value)?;
            }
            env.raw_set("os", safe_os)?;
        }

        // Safe text-only load() defaulting its environment to the plugin sandbox.
        let default_env = env.clone();
        let plugin_label = plugin_name.to_owned();
        env.raw_set(
            "load",
            lua.create_function(
                move |lua,
                      (chunk, chunk_name, mode, custom_env): (
                    mlua::String,
                    Option<String>,
                    Option<String>,
                    Option<Table>,
                )| {
                    let bytes = chunk.as_bytes();
                    if bytes.starts_with(b"\x1bLua") {
                        return Err(lua_err(format!(
                            "plugin '{plugin_label}': binary Lua chunks are disallowed"
                        )));
                    }
                    if let Some(m) = mode.as_deref()
                        && m != "t"
                    {
                        return Err(lua_err(format!(
                            "plugin '{plugin_label}': only text chunks are allowed"
                        )));
                    }
                    let target_env = custom_env.unwrap_or_else(|| default_env.clone());
                    let label = chunk_name.unwrap_or_else(|| format!("@plugin:{plugin_label}:load"));
                    match lua
                        .load(bytes.as_ref())
                        .set_mode(mlua::ChunkMode::Text)
                        .set_name(label)
                        .set_environment(target_env)
                        .into_function()
                    {
                        Ok(func) => Ok((Value::Function(func), Value::Nil)),
                        Err(err) => Ok((Value::Nil, Value::String(lua.create_string(err.to_string())?))),
                    }
                },
            )?,
        )?;
    }

    env.raw_set("_G", env.clone())?;
    env.raw_set("require", require_fn)?;
    env.raw_set("fret", fret_table)?;
    env.raw_set("c", c_value)?;
    Ok(env)
}
