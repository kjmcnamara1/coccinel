/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Plugin manager, `plugins.toml`, `plugin.toml`, `fret-pack-lock.json`, and scoped `require`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use mlua::{Function, Lua, RegistryKey, Table, Value};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::contract::{LuaEvent, Mode};

use super::api::build_fret_table;
use super::config_proxy::ConfigProxy;
use super::sandbox::{PermissionStore, PluginPermissions, create_plugin_env};
use super::state::{SharedState, expand_tilde, json_to_lua, lua_err, parse_mode, parse_string_list};

/// Lazy key trigger declared in a plugin spec.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LazyKeyTrigger {
    pub mode: Mode,
    pub keys: String,
}

/// Plugin options passed via `opts` in `fret.pack.add` or `[plugin.opts]` in `plugins.toml`.
pub enum PluginOpts {
    LuaTable(RegistryKey),
    Json(JsonValue),
}

/// Normalized plugin specification from `fret.pack.add` or `plugins.toml`.
pub struct PluginSpec {
    pub src: Option<String>,
    pub dir: Option<PathBuf>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub subdir: Option<String>,
    pub fret: Option<String>,
    pub trusted: bool,
    pub opts: Option<PluginOpts>,
    pub config: Option<RegistryKey>,
    pub event: Vec<LuaEvent>,
    pub cmd: Vec<String>,
    pub keys: Vec<LazyKeyTrigger>,
}

/// Top-level `plugins.toml` document.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct PluginsToml {
    #[serde(default)]
    pub plugin: Vec<TomlPluginSpec>,
}

/// One `[[plugin]]` entry in `plugins.toml`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct TomlPluginSpec {
    pub src: Option<String>,
    pub dir: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub subdir: Option<String>,
    pub fret: Option<String>,
    #[serde(default)]
    pub trusted: bool,
    pub opts: Option<toml::Value>,
    #[serde(default)]
    pub event: Vec<String>,
    #[serde(default)]
    pub cmd: Vec<String>,
    #[serde(default)]
    pub keys: Vec<String>,
}

/// One `[[option]]` declaration in `plugin.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct PluginOption {
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub description: String,
}

/// Parsed `plugin.toml` plugin manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct PluginManifest {
    pub name: Option<String>,
    #[serde(default)]
    pub description: String,
    pub fret: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub permissions: PluginPermissions,
    #[serde(default)]
    pub option: Vec<PluginOption>,
}

/// Lockfile pinning git commits for installed plugins (`fret-pack-lock.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct PackLock {
    #[serde(default)]
    pub plugins: BTreeMap<String, PackLockEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct PackLockEntry {
    pub src: String,
    pub commit: String,
    pub version: Option<String>,
    pub subdir: Option<String>,
}

impl PackLock {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }
}

fn validate_plugin_segment(value: &str, label: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !value.is_empty() && value != "." && value != ".." && !value.contains(['/', '\\', '\0']),
        "invalid {label} '{value}'"
    );
    Ok(())
}

fn validate_plugin_subdir(subdir: &str) -> anyhow::Result<()> {
    let path = Path::new(subdir);
    anyhow::ensure!(
        !subdir.is_empty()
            && !subdir.contains('\0')
            && !path.is_absolute()
            && path
                .components()
                .all(|component| matches!(component, Component::Normal(_) | Component::CurDir)),
        "invalid plugin subdir '{subdir}'"
    );
    Ok(())
}

/// Lifecycle state of a registered plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginStatus {
    Pending,
    Lazy,
    Loaded,
    Error(String),
}

/// Read-only snapshot exposed to the `:plugins` UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInfo {
    pub name: String,
    pub description: String,
    pub source: String,
    pub trusted: bool,
    pub status: PluginStatus,
    pub dependencies: Vec<String>,
    pub requested_permissions: PluginPermissions,
    pub approved_permissions: PluginPermissions,
    pub lazy_events: Vec<LuaEvent>,
    pub lazy_commands: Vec<String>,
    pub lazy_keys: Vec<(Mode, String)>,
}

struct RegisteredPlugin {
    name: String,
    source: String,
    effective_dir: PathBuf,
    trusted: bool,
    fret_override: Option<String>,
    manifest: PluginManifest,
    opts: Option<PluginOpts>,
    config: Option<RegistryKey>,
    event: Vec<LuaEvent>,
    cmd: Vec<String>,
    keys: Vec<LazyKeyTrigger>,
    status: PluginStatus,
}

impl RegisteredPlugin {
    fn is_lazy(&self) -> bool {
        !self.event.is_empty() || !self.cmd.is_empty() || !self.keys.is_empty()
    }
}

pub struct PluginManager {
    lock_path: PathBuf,
    lock: PackLock,
    lock_read_only: bool,
    plugins: BTreeMap<String, RegisteredPlugin>,
    order: Vec<String>,
    plugin_envs: BTreeMap<String, RegistryKey>,
    module_cache: BTreeMap<(String, String), RegistryKey>,
}

impl PluginManager {
    pub fn new(lock_path: PathBuf) -> Self {
        let (lock, lock_read_only) = match PackLock::load(&lock_path) {
            Ok(lock) => (lock, false),
            Err(err) => {
                eprintln!("Could not read plugin lockfile {}: {err}", lock_path.display());
                (PackLock::default(), true)
            }
        };
        Self {
            lock_path,
            lock,
            lock_read_only,
            plugins: BTreeMap::new(),
            order: Vec::new(),
            plugin_envs: BTreeMap::new(),
            module_cache: BTreeMap::new(),
        }
    }

    pub fn lock(&self) -> &PackLock {
        &self.lock
    }

    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    #[allow(dead_code)]
    pub fn save_lock(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.lock_read_only,
            "refusing to overwrite unreadable plugin lockfile {}",
            self.lock_path.display()
        );
        self.lock.save(&self.lock_path)
    }

    pub fn permission_context(&self, plugin_name: &str) -> (bool, PluginPermissions) {
        match self.plugins.get(plugin_name) {
            Some(plugin) => (plugin.trusted, plugin.manifest.permissions.clone()),
            None => (false, PluginPermissions::default()),
        }
    }

    pub fn register_spec(&mut self, spec: PluginSpec, data_dir: &Path) -> anyhow::Result<String> {
        let (base_dir, source) = if let Some(dir) = &spec.dir {
            (dir.clone(), dir.to_string_lossy().into_owned())
        } else if let Some(src) = &spec.src {
            let repo_name = derive_name_from_source(src);
            validate_plugin_segment(&repo_name, "plugin repository name")?;
            (data_dir.join("plugins").join(repo_name), src.clone())
        } else {
            anyhow::bail!("plugin spec must specify 'src' or 'dir'");
        };

        let effective_dir = if let Some(subdir) = &spec.subdir {
            validate_plugin_subdir(subdir)?;
            base_dir.join(subdir)
        } else {
            base_dir
        };

        let manifest_path = effective_dir.join("plugin.toml");
        let manifest = if manifest_path.is_file() {
            let raw = fs::read_to_string(&manifest_path)?;
            parse_plugin_manifest(&raw)?
        } else {
            PluginManifest::default()
        };

        let name = spec
            .name
            .clone()
            .or_else(|| manifest.name.clone())
            .or_else(|| spec.subdir.as_deref().map(str::to_owned))
            .or_else(|| {
                spec.dir
                    .as_ref()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .or_else(|| spec.src.as_deref().map(derive_name_from_source))
            .ok_or_else(|| anyhow::anyhow!("unable to determine plugin name"))?;
        validate_plugin_segment(&name, "plugin name")?;

        let status = if !spec.event.is_empty() || !spec.cmd.is_empty() || !spec.keys.is_empty() {
            PluginStatus::Lazy
        } else {
            PluginStatus::Pending
        };

        let entry = RegisteredPlugin {
            name: name.clone(),
            source,
            effective_dir,
            trusted: spec.trusted,
            fret_override: spec.fret,
            manifest,
            opts: spec.opts,
            config: spec.config,
            event: spec.event,
            cmd: spec.cmd,
            keys: spec.keys,
            status,
        };

        if !self.plugins.contains_key(&name) {
            self.order.push(name.clone());
        }
        self.plugins.insert(name.clone(), entry);
        Ok(name)
    }

    pub fn eager_plugin_names(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|name| {
                self.plugins
                    .get(*name)
                    .is_some_and(|p| p.status == PluginStatus::Pending && !p.is_lazy())
            })
            .cloned()
            .collect()
    }

    pub fn lazy_plugins_for_event(&self, event: LuaEvent) -> Vec<String> {
        self.order
            .iter()
            .filter(|name| {
                self.plugins
                    .get(*name)
                    .is_some_and(|p| p.status == PluginStatus::Lazy && p.event.contains(&event))
            })
            .cloned()
            .collect()
    }

    pub fn lazy_plugins_for_command(&self, cmd: &str) -> Vec<String> {
        self.order
            .iter()
            .filter(|name| {
                self.plugins
                    .get(*name)
                    .is_some_and(|p| p.status == PluginStatus::Lazy && p.cmd.iter().any(|c| c == cmd))
            })
            .cloned()
            .collect()
    }

    pub fn lazy_plugins_for_key(&self, mode: Mode, keys: &str) -> Vec<String> {
        self.order
            .iter()
            .filter(|name| {
                self.plugins.get(*name).is_some_and(|p| {
                    p.status == PluginStatus::Lazy
                        && p.keys
                            .iter()
                            .any(|trigger| trigger.mode == mode && trigger.keys == keys)
                })
            })
            .cloned()
            .collect()
    }

    pub fn has_lazy_key(&self, mode: Mode, keys: &str) -> bool {
        !self.lazy_plugins_for_key(mode, keys).is_empty()
    }

    pub fn reset_plugin_for_reload(&mut self, lua: &Lua, name: &str) -> anyhow::Result<()> {
        let Some(plugin) = self.plugins.get_mut(name) else {
            anyhow::bail!("unknown plugin '{name}'");
        };
        plugin.status = PluginStatus::Pending;
        if let Some(env_key) = self.plugin_envs.remove(name) {
            let _ = lua.remove_registry_value(env_key);
        }
        let keys_to_remove: Vec<(String, String)> = self
            .module_cache
            .keys()
            .filter(|(owner, _)| owner == name)
            .cloned()
            .collect();
        for key in keys_to_remove {
            if let Some(reg_key) = self.module_cache.remove(&key) {
                let _ = lua.remove_registry_value(reg_key);
            }
        }
        Ok(())
    }

    /// Returns `targets` and all their transitive dependencies in topological load order.
    pub fn topo_sort(&self, targets: &[String]) -> anyhow::Result<Vec<String>> {
        let mut result = Vec::new();
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();

        for name in targets {
            self.visit_topo(name, &mut visiting, &mut visited, &mut result)?;
        }
        Ok(result)
    }

    fn visit_topo(
        &self,
        name: &str,
        visiting: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
        result: &mut Vec<String>,
    ) -> anyhow::Result<()> {
        if visited.contains(name) {
            return Ok(());
        }
        if !visiting.insert(name.to_owned()) {
            anyhow::bail!("cyclic plugin dependency involving '{name}'");
        }
        if let Some(plugin) = self.plugins.get(name) {
            for dep in &plugin.manifest.dependencies {
                if self.plugins.contains_key(dep) {
                    self.visit_topo(dep, visiting, visited, result)?;
                }
            }
        }
        visiting.remove(name);
        visited.insert(name.to_owned());
        result.push(name.to_owned());
        Ok(())
    }

    /// Collects the ordered list of `(owner_plugin, module_file)` candidates for `modname`.
    fn resolve_module_file(&self, caller_plugin: &str, modname: &str) -> mlua::Result<Option<(String, PathBuf)>> {
        if modname.is_empty()
            || modname.starts_with('/')
            || modname.contains("..")
            || modname.contains('\0')
            || modname.contains('\\')
        {
            return Err(lua_err(format!("invalid module name '{modname}'")));
        }

        let rel = modname.replace('.', "/");
        let mut search_order = Vec::new();
        let mut seen = BTreeSet::new();
        self.collect_search_order(caller_plugin, &mut seen, &mut search_order);

        for owner in search_order {
            let Some(plugin) = self.plugins.get(&owner) else {
                continue;
            };
            let lua_dir = plugin.effective_dir.join("lua");
            let file_candidate = lua_dir.join(format!("{rel}.lua"));
            if file_candidate.is_file() {
                return Ok(Some((owner, file_candidate)));
            }
            let init_candidate = lua_dir.join(&rel).join("init.lua");
            if init_candidate.is_file() {
                return Ok(Some((owner, init_candidate)));
            }
        }
        Ok(None)
    }

    fn collect_search_order(&self, name: &str, seen: &mut BTreeSet<String>, out: &mut Vec<String>) {
        if !seen.insert(name.to_owned()) {
            return;
        }
        out.push(name.to_owned());
        if let Some(plugin) = self.plugins.get(name) {
            for dep in &plugin.manifest.dependencies {
                self.collect_search_order(dep, seen, out);
            }
        }
    }

    pub fn list_plugins(&self, permissions: &PermissionStore) -> Vec<PluginInfo> {
        self.order
            .iter()
            .filter_map(|name| {
                let p = self.plugins.get(name)?;
                Some(PluginInfo {
                    name: p.name.clone(),
                    description: p.manifest.description.clone(),
                    source: p.source.clone(),
                    trusted: p.trusted,
                    status: p.status.clone(),
                    dependencies: p.manifest.dependencies.clone(),
                    requested_permissions: p.manifest.permissions.clone(),
                    approved_permissions: permissions.approved_for(&p.name),
                    lazy_events: p.event.clone(),
                    lazy_commands: p.cmd.clone(),
                    lazy_keys: p.keys.iter().map(|k| (k.mode, k.keys.clone())).collect(),
                })
            })
            .collect()
    }

    pub fn requested_permissions(&self, name: &str) -> Option<PluginPermissions> {
        self.plugins.get(name).map(|p| p.manifest.permissions.clone())
    }
}

/// Parses `plugins.toml` contents into a [`PluginsToml`] struct.
pub fn parse_plugins_toml(content: &str) -> anyhow::Result<PluginsToml> {
    Ok(toml::from_str(content)?)
}

/// Parses `plugin.toml` contents into a [`PluginManifest`] struct.
pub fn parse_plugin_manifest(content: &str) -> anyhow::Result<PluginManifest> {
    Ok(toml::from_str(content)?)
}

pub fn toml_plugin_to_spec(entry: TomlPluginSpec) -> anyhow::Result<PluginSpec> {
    let dir = entry.dir.as_deref().map(expand_tilde);
    let opts = match entry.opts {
        Some(value) => Some(PluginOpts::Json(serde_json::to_value(value)?)),
        None => None,
    };
    let mut events = Vec::new();
    for ev_name in entry.event {
        let ev = LuaEvent::from_name(&ev_name).ok_or_else(|| anyhow::anyhow!("unknown plugin event '{ev_name}'"))?;
        events.push(ev);
    }
    let keys = entry
        .keys
        .into_iter()
        .map(|k| LazyKeyTrigger {
            mode: Mode::Normal,
            keys: k,
        })
        .collect();

    Ok(PluginSpec {
        src: entry.src,
        dir,
        name: entry.name,
        version: entry.version,
        subdir: entry.subdir,
        fret: entry.fret,
        trusted: entry.trusted,
        opts,
        config: None,
        event: events,
        cmd: entry.cmd,
        keys,
    })
}

pub fn parse_lua_pack_specs(lua: &Lua, value: Value) -> mlua::Result<Vec<PluginSpec>> {
    match value {
        Value::String(s) => Ok(vec![PluginSpec {
            src: Some(s.to_str()?.to_owned()),
            dir: None,
            name: None,
            version: None,
            subdir: None,
            fret: None,
            trusted: false,
            opts: None,
            config: None,
            event: Vec::new(),
            cmd: Vec::new(),
            keys: Vec::new(),
        }]),
        Value::Table(table) => {
            if is_spec_list_table(&table)? {
                let mut specs = Vec::new();
                for entry in table.sequence_values::<Value>() {
                    specs.push(parse_single_lua_spec(lua, entry?)?);
                }
                Ok(specs)
            } else {
                Ok(vec![parse_single_lua_spec(lua, Value::Table(table))?])
            }
        }
        other => Err(lua_err(format!(
            "fret.pack.add expects a URL string, spec table, or list of specs, got '{}'",
            other.type_name()
        ))),
    }
}

fn is_spec_list_table(table: &Table) -> mlua::Result<bool> {
    let mut count = 0usize;
    let mut max_idx = 0usize;
    for pair in table.pairs::<Value, Value>() {
        let (k, _) = pair?;
        match k {
            Value::Integer(i) if i >= 1 => {
                count += 1;
                max_idx = max_idx.max(i as usize);
            }
            _ => return Ok(false),
        }
    }
    Ok(count > 0 && count == max_idx)
}

fn parse_single_lua_spec(lua: &Lua, value: Value) -> mlua::Result<PluginSpec> {
    match value {
        Value::String(s) => Ok(PluginSpec {
            src: Some(s.to_str()?.to_owned()),
            dir: None,
            name: None,
            version: None,
            subdir: None,
            fret: None,
            trusted: false,
            opts: None,
            config: None,
            event: Vec::new(),
            cmd: Vec::new(),
            keys: Vec::new(),
        }),
        Value::Table(table) => {
            let positional_src: Option<String> = table.raw_get(1)?;
            let named_src: Option<String> = table.raw_get("src")?;
            let dir_str: Option<String> = table.raw_get("dir")?;
            let name: Option<String> = table.raw_get("name")?;
            let version: Option<String> = table.raw_get("version")?;
            let subdir: Option<String> = table.raw_get("subdir")?;
            let fret: Option<String> = table.raw_get("fret")?;
            let trusted: bool = table.raw_get::<Option<bool>>("trusted")?.unwrap_or(false);

            let opts = match table.raw_get::<Value>("opts")? {
                Value::Nil => None,
                Value::Table(opts_tbl) => Some(PluginOpts::LuaTable(lua.create_registry_value(opts_tbl)?)),
                other => {
                    return Err(lua_err(format!(
                        "plugin spec 'opts' must be a table, got '{}'",
                        other.type_name()
                    )));
                }
            };

            let config = match table.raw_get::<Value>("config")? {
                Value::Nil => None,
                Value::Function(func) => Some(lua.create_registry_value(func)?),
                other => {
                    return Err(lua_err(format!(
                        "plugin spec 'config' must be a function, got '{}'",
                        other.type_name()
                    )));
                }
            };

            let event_names = parse_string_list(table.raw_get::<Value>("event")?)?;
            let mut event = Vec::with_capacity(event_names.len());
            for ev_name in event_names {
                let ev = LuaEvent::from_name(&ev_name).ok_or_else(|| lua_err(format!("unknown event '{ev_name}'")))?;
                event.push(ev);
            }

            let cmd = parse_string_list(table.raw_get::<Value>("cmd")?)?;
            let keys = parse_lazy_keys(table.raw_get::<Value>("keys")?)?;

            Ok(PluginSpec {
                src: named_src.or(positional_src),
                dir: dir_str.as_deref().map(expand_tilde),
                name,
                version,
                subdir,
                fret,
                trusted,
                opts,
                config,
                event,
                cmd,
                keys,
            })
        }
        other => Err(lua_err(format!(
            "plugin spec must be a string or table, got '{}'",
            other.type_name()
        ))),
    }
}

fn parse_lazy_keys(value: Value) -> mlua::Result<Vec<LazyKeyTrigger>> {
    match value {
        Value::Nil => Ok(Vec::new()),
        Value::String(s) => Ok(vec![LazyKeyTrigger {
            mode: Mode::Normal,
            keys: s.to_str()?.to_owned(),
        }]),
        Value::Table(table) => {
            let mut triggers = Vec::new();
            for entry in table.sequence_values::<Value>() {
                match entry? {
                    Value::String(s) => triggers.push(LazyKeyTrigger {
                        mode: Mode::Normal,
                        keys: s.to_str()?.to_owned(),
                    }),
                    Value::Table(spec) => {
                        let keys: String = spec.raw_get(1)?;
                        let mode_name: Option<String> = spec.raw_get("mode")?;
                        let mode = match mode_name.as_deref() {
                            Some(name) => parse_mode(name)?,
                            None => Mode::Normal,
                        };
                        triggers.push(LazyKeyTrigger { mode, keys });
                    }
                    other => {
                        return Err(lua_err(format!(
                            "lazy key spec must be a string or {{keys, mode=...}}, got '{}'",
                            other.type_name()
                        )));
                    }
                }
            }
            Ok(triggers)
        }
        other => Err(lua_err(format!(
            "plugin spec 'keys' must be a string or list, got '{}'",
            other.type_name()
        ))),
    }
}

fn derive_name_from_source(src: &str) -> String {
    let trimmed = src.trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or(trimmed);
    last.strip_suffix(".git").unwrap_or(last).to_owned()
}

fn parse_version_tuple(version: &str) -> Option<(u64, u64, u64)> {
    let clean = version.trim().trim_start_matches('v');
    let core = clean.split(['-', '+', ' ']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn satisfies_fret_version(current: &str, requirement: &str) -> bool {
    let Some(cur) = parse_version_tuple(current) else {
        return true;
    };
    for clause in requirement.split(',') {
        let clause = clause.trim();
        if clause.is_empty() {
            continue;
        }
        let ok = if let Some(rest) = clause.strip_prefix(">=") {
            parse_version_tuple(rest).is_none_or(|req| cur >= req)
        } else if let Some(rest) = clause.strip_prefix("<=") {
            parse_version_tuple(rest).is_none_or(|req| cur <= req)
        } else if let Some(rest) = clause.strip_prefix('>') {
            parse_version_tuple(rest).is_none_or(|req| cur > req)
        } else if let Some(rest) = clause.strip_prefix('<') {
            parse_version_tuple(rest).is_none_or(|req| cur < req)
        } else if let Some(rest) = clause.strip_prefix("==") {
            parse_version_tuple(rest).is_none_or(|req| cur == req)
        } else if let Some(rest) = clause.strip_prefix('=') {
            parse_version_tuple(rest).is_none_or(|req| cur == req)
        } else {
            parse_version_tuple(clause).is_none_or(|req| cur >= req)
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Ensures `plugin_name` has a Lua environment and returns it without holding a `RefCell` borrow.
fn ensure_plugin_env(lua: &Lua, state: Rc<RefCell<SharedState>>, plugin_name: &str) -> mlua::Result<Table> {
    let (existing_env, trusted) = {
        let st = state.borrow();
        let existing = st
            .plugins
            .plugin_envs
            .get(plugin_name)
            .and_then(|key| lua.registry_value::<Table>(key).ok());
        let trusted = st.plugins.plugins.get(plugin_name).is_some_and(|p| p.trusted);
        (existing, trusted)
    };
    if let Some(env) = existing_env {
        return Ok(env);
    }

    let fret_table = build_fret_table(lua, Rc::clone(&state), Some(plugin_name.to_owned()))?;
    let c_proxy = ConfigProxy::root(Rc::clone(&state), Some(plugin_name.to_owned()));
    let require_fn = build_plugin_require(lua, Rc::clone(&state), plugin_name.to_owned())?;
    let env = create_plugin_env(lua, plugin_name, fret_table, c_proxy, require_fn, trusted)?;
    let env_key = lua.create_registry_value(env.clone())?;
    state
        .borrow_mut()
        .plugins
        .plugin_envs
        .insert(plugin_name.to_owned(), env_key);
    Ok(env)
}

fn build_plugin_require(lua: &Lua, state: Rc<RefCell<SharedState>>, caller_plugin: String) -> mlua::Result<Function> {
    lua.create_function(move |lua, modname: String| require_module(lua, Rc::clone(&state), &caller_plugin, &modname))
}

fn require_module(
    lua: &Lua,
    state: Rc<RefCell<SharedState>>,
    caller_plugin: &str,
    modname: &str,
) -> mlua::Result<Value> {
    let resolved = {
        let st = state.borrow();
        st.plugins.resolve_module_file(caller_plugin, modname)?
    };
    let Some((owner, path)) = resolved else {
        return Err(lua_err(format!(
            "plugin '{caller_plugin}': module '{modname}' not found"
        )));
    };

    let cache_key = (owner.clone(), modname.to_owned());
    let cached = {
        let st = state.borrow();
        st.plugins
            .module_cache
            .get(&cache_key)
            .and_then(|key| lua.registry_value::<Value>(key).ok())
    };
    if let Some(value) = cached {
        return Ok(value);
    }

    let source = fs::read_to_string(&path)
        .map_err(|err| lua_err(format!("failed to read module '{}': {err}", path.display())))?;
    let owner_env = ensure_plugin_env(lua, Rc::clone(&state), &owner)?;
    let result: Value = lua
        .load(&source)
        .set_name(format!("@{}", path.display()))
        .set_environment(owner_env)
        .eval()?;

    let stored = match result {
        Value::Nil => Value::Boolean(true),
        other => other,
    };
    let reg_key = lua.create_registry_value(stored.clone())?;
    state.borrow_mut().plugins.module_cache.insert(cache_key, reg_key);
    Ok(stored)
}

/// Loads `targets` (and their declared dependencies) in topological order.
pub fn load_plugins_with_deps(lua: &Lua, state: Rc<RefCell<SharedState>>, targets: &[String]) -> anyhow::Result<()> {
    if targets.is_empty() {
        return Ok(());
    }
    let ordered = state.borrow().plugins.topo_sort(targets)?;
    for name in ordered {
        load_single_plugin(lua, Rc::clone(&state), &name)?;
    }
    Ok(())
}

fn load_single_plugin(lua: &Lua, state: Rc<RefCell<SharedState>>, name: &str) -> anyhow::Result<()> {
    let (already_loaded, effective_dir, req_version, fret_override, current_version, current_commit) = {
        let st = state.borrow();
        let Some(plugin) = st.plugins.plugins.get(name) else {
            return Ok(());
        };
        (
            plugin.status == PluginStatus::Loaded,
            plugin.effective_dir.clone(),
            plugin.manifest.fret.clone(),
            plugin.fret_override.clone(),
            st.config.version.clone(),
            st.config.fret_commit.clone(),
        )
    };
    if already_loaded {
        return Ok(());
    }

    if let Some(requirement) = req_version {
        let overridden = fret_override.is_some() && fret_override == current_commit;
        if !overridden && !satisfies_fret_version(&current_version, &requirement) {
            let msg = format!("plugin '{name}' requires fret '{requirement}', running '{current_version}'");
            if let Some(plugin) = state.borrow_mut().plugins.plugins.get_mut(name) {
                plugin.status = PluginStatus::Error(msg.clone());
            }
            anyhow::bail!(msg);
        }
    }

    let result = (|| -> anyhow::Result<()> {
        let env = ensure_plugin_env(lua, Rc::clone(&state), name)
            .map_err(|err| anyhow::anyhow!("plugin '{name}' env error: {err}"))?;

        let plugin_dir = effective_dir.join("plugin");
        if plugin_dir.is_dir() {
            let mut scripts = Vec::new();
            for entry in fs::read_dir(&plugin_dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("lua") {
                    scripts.push(path);
                }
            }
            scripts.sort();
            for script in scripts {
                let source = fs::read_to_string(&script)?;
                lua.load(&source)
                    .set_name(format!("@{}", script.display()))
                    .set_environment(env.clone())
                    .exec()
                    .map_err(|err| anyhow::anyhow!("plugin '{name}' failed in {}: {err}", script.display()))?;
            }
        }

        let (config_fn, opts_value, has_main_module) = {
            let st = state.borrow();
            let Some(plugin) = st.plugins.plugins.get(name) else {
                return Ok(());
            };
            let config_fn = plugin
                .config
                .as_ref()
                .and_then(|key| lua.registry_value::<Function>(key).ok());
            let opts_value = match &plugin.opts {
                Some(PluginOpts::LuaTable(key)) => lua.registry_value::<Value>(key).ok(),
                Some(PluginOpts::Json(val)) => json_to_lua(lua, val).ok(),
                None => None,
            };
            let has_main = plugin.effective_dir.join("lua").join(format!("{name}.lua")).is_file()
                || plugin.effective_dir.join("lua").join(name).join("init.lua").is_file();
            (config_fn, opts_value, has_main)
        };

        if let Some(func) = config_fn {
            func.call::<()>(())
                .map_err(|err| anyhow::anyhow!("plugin '{name}' config() error: {err}"))?;
        } else if has_main_module {
            let module = require_module(lua, Rc::clone(&state), name, name)
                .map_err(|err| anyhow::anyhow!("plugin '{name}' require error: {err}"))?;
            if let Value::Table(mod_tbl) = module
                && let Value::Function(setup_fn) = mod_tbl
                    .get::<Value>("setup")
                    .map_err(|err| anyhow::anyhow!("plugin '{name}' setup lookup error: {err}"))?
            {
                let arg = match opts_value {
                    Some(v) => v,
                    None => Value::Table(
                        lua.create_table()
                            .map_err(|err| anyhow::anyhow!("plugin '{name}' opts table error: {err}"))?,
                    ),
                };
                setup_fn
                    .call::<()>(arg)
                    .map_err(|err| anyhow::anyhow!("plugin '{name}' setup() error: {err}"))?;
            }
        }

        Ok(())
    })();

    if let Some(plugin) = state.borrow_mut().plugins.plugins.get_mut(name) {
        match &result {
            Ok(()) => plugin.status = PluginStatus::Loaded,
            Err(err) => plugin.status = PluginStatus::Error(err.to_string()),
        }
    }
    result
}

/// Clones a git plugin repository with `--depth 1` and optionally checks out `version`.
pub fn git_install_plugin(src: &str, dest_dir: &Path, version: Option<&str>) -> anyhow::Result<String> {
    anyhow::ensure!(
        !src.is_empty() && !src.starts_with('-'),
        "invalid plugin git source '{src}'"
    );
    if let Some(parent) = dest_dir.parent() {
        fs::create_dir_all(parent)?;
    }
    let status = Command::new("git")
        .args(["clone", "--depth", "1", "--", src])
        .arg(dest_dir)
        .status()?;
    if !status.success() {
        anyhow::bail!("git clone failed for '{src}' with status {status}");
    }
    if let Some(ver) = version {
        anyhow::ensure!(
            !ver.is_empty() && !ver.starts_with('-'),
            "invalid plugin git ref '{ver}'"
        );
        let fetch = Command::new("git")
            .current_dir(dest_dir)
            .args(["fetch", "--depth", "1", "origin", "--", ver])
            .status()?;
        if !fetch.success() {
            anyhow::bail!("git fetch failed for '{src}' ref '{ver}'");
        }
        let checkout = Command::new("git")
            .current_dir(dest_dir)
            .args(["checkout", "FETCH_HEAD"])
            .status()?;
        if !checkout.success() {
            anyhow::bail!("git checkout failed for '{src}' ref '{ver}'");
        }
    }
    git_head_commit(dest_dir)
}

/// Updates an existing git plugin checkout via `git fetch` and `git checkout`.
pub fn git_update_plugin(repo_dir: &Path, version: Option<&str>) -> anyhow::Result<String> {
    let target = version.unwrap_or("HEAD");
    anyhow::ensure!(
        !target.is_empty() && !target.starts_with('-'),
        "invalid plugin git ref '{target}'"
    );
    let fetch = Command::new("git")
        .current_dir(repo_dir)
        .args(["fetch", "--depth", "1", "origin", "--", target])
        .status()?;
    if !fetch.success() {
        anyhow::bail!("git fetch failed in '{}' for '{target}'", repo_dir.display());
    }
    let checkout = Command::new("git")
        .current_dir(repo_dir)
        .args(["checkout", "FETCH_HEAD"])
        .status()?;
    if !checkout.success() {
        anyhow::bail!("git checkout failed in '{}' for '{target}'", repo_dir.display());
    }
    git_head_commit(repo_dir)
}

/// Returns the current `HEAD` commit hash of `repo_dir`.
pub fn git_head_commit(repo_dir: &Path) -> anyhow::Result<String> {
    let output = Command::new("git")
        .current_dir(repo_dir)
        .args(["rev-parse", "HEAD"])
        .output()?;
    if !output.status.success() {
        anyhow::bail!("git rev-parse HEAD failed in '{}'", repo_dir.display());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
