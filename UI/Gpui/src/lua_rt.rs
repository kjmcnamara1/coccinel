/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Embedded Lua 5.4 runtime, `rt.*` / `hb` / `c.*` API, and sandboxed Riptide plugin system.

#![allow(dead_code)]

mod api;
mod config_proxy;
mod events;
mod lua_types;
mod pack;
mod sandbox;
mod spawn;
mod state;
mod store;
mod timers;

#[cfg(test)]
mod riptide_tests;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, Table, Value, VmState};
use serde_json::Value as JsonValue;

use crate::contract::{ConfigAccess, LuaAction, LuaEvent, LuaHostSnapshot, Mode, SettingValue};

use self::api::{build_rt_table, make_float_handle, make_page_handle, make_panel_handle};
use self::config_proxy::ConfigProxy;
use self::events::event_is_cancellable;
use self::pack::{load_plugins_with_deps, toml_plugin_to_spec};
use self::spawn::AsyncCompletion;
use self::state::{SharedState, json_to_lua, lua_err};

#[allow(unused_imports)]
pub use self::lua_types::generate_lua_types;
#[allow(unused_imports)]
pub use self::pack::{
    PackLock, PackLockEntry, PluginInfo, PluginManifest, PluginOption, PluginStatus, PluginsToml, git_head_commit,
    git_install_plugin, git_update_plugin, parse_plugin_manifest, parse_plugins_toml,
};
#[allow(unused_imports)]
pub use self::sandbox::PluginPermissions;
#[allow(unused_imports)]
pub use self::spawn::SpawnResult;
pub use self::state::LuaRuntimeConfig;

const STATUSBAR_WIDGET_TIMEOUT: Duration = Duration::from_millis(50);

fn map_lua_err(err: mlua::Error) -> anyhow::Error {
    anyhow::anyhow!("{err}")
}

/// Embedded Lua 5.4 runtime implementing the Riptide configuration and plugin API.
pub struct LuaRuntime {
    lua: Lua,
    state: Rc<RefCell<SharedState>>,
}

impl LuaRuntime {
    pub fn new(config: LuaRuntimeConfig) -> anyhow::Result<Self> {
        let lua = Lua::new();
        let state = Rc::new(RefCell::new(SharedState::new(config)));

        let rt = build_rt_table(&lua, Rc::clone(&state), None).map_err(map_lua_err)?;
        let c_proxy = lua
            .create_userdata(ConfigProxy::root(Rc::clone(&state), None))
            .map_err(map_lua_err)?;
        let globals = lua.globals();
        globals.set("rt", rt.clone()).map_err(map_lua_err)?;
        globals.set("hb", rt).map_err(map_lua_err)?;
        globals.set("c", c_proxy).map_err(map_lua_err)?;

        Ok(Self { lua, state })
    }

    pub fn seed_settings(&mut self, settings: BTreeMap<String, SettingValue>) {
        self.state.borrow_mut().settings_cache.extend(settings);
    }

    pub fn set_cached_setting(&mut self, name: impl Into<String>, value: SettingValue) {
        self.state.borrow_mut().settings_cache.insert(name.into(), value);
    }

    pub fn sync_from_config(&mut self, config: &dyn ConfigAccess, setting_names: &[&str]) {
        let mut st = self.state.borrow_mut();
        for name in setting_names {
            if let Some(value) = config.get(name) {
                st.settings_cache.insert((*name).to_owned(), value);
            }
        }
    }

    pub fn update_snapshot(&mut self, snapshot: LuaHostSnapshot) {
        self.state.borrow_mut().host_snapshot = snapshot;
    }

    /// Configures `package.path`, loads sibling `plugins.toml`, runs `config.lua`, and loads eager plugins.
    pub fn load_config_lua(&mut self, path: &Path) -> anyhow::Result<Vec<LuaAction>> {
        let config_dir = self.state.borrow().config.config_dir.clone();
        self.extend_package_path(&config_dir)?;

        // Registered before config.lua runs so that a config.lua spec for the same plugin replaces it.
        let plugins_toml = config_dir.join("plugins.toml");
        if plugins_toml.is_file() {
            self.load_plugins_toml(&plugins_toml)?;
        }

        if path.is_file() {
            let source = fs::read_to_string(path)?;
            self.lua
                .load(&source)
                .set_name(format!("@{}", path.display()))
                .exec()
                .map_err(|err| anyhow::anyhow!("error loading {}: {err}", path.display()))?;
        }

        let mut actions = self.drain_actions();
        actions.extend(self.load_eager_plugins()?);
        Ok(actions)
    }

    fn extend_package_path(&self, config_dir: &Path) -> anyhow::Result<()> {
        let package: Table = self.lua.globals().get("package").map_err(map_lua_err)?;
        let current: String = package.get("path").map_err(map_lua_err)?;
        let base = config_dir.to_string_lossy();
        let additions = format!("{base}/?.lua;{base}/?/init.lua;{base}/lua/?.lua;{base}/lua/?/init.lua");
        package
            .set("path", format!("{additions};{current}"))
            .map_err(map_lua_err)?;
        Ok(())
    }

    /// Parses and registers all `[[plugin]]` entries from a `plugins.toml` file.
    pub fn load_plugins_toml(&mut self, path: &Path) -> anyhow::Result<usize> {
        let raw = fs::read_to_string(path)?;
        let parsed = parse_plugins_toml(&raw)?;
        let count = parsed.plugin.len();
        let mut st = self.state.borrow_mut();
        let data_dir = st.config.data_dir.clone();
        for entry in parsed.plugin {
            let spec = toml_plugin_to_spec(entry)?;
            st.plugins.register_spec(spec, &data_dir)?;
        }
        Ok(count)
    }

    pub fn load_eager_plugins(&mut self) -> anyhow::Result<Vec<LuaAction>> {
        let names = self.state.borrow().plugins.eager_plugin_names();
        load_plugins_with_deps(&self.lua, Rc::clone(&self.state), &names)?;
        Ok(self.drain_actions())
    }

    pub fn reload_plugin(&mut self, name: &str) -> anyhow::Result<Vec<LuaAction>> {
        self.state
            .borrow_mut()
            .plugins
            .reset_plugin_for_reload(&self.lua, name)?;
        load_plugins_with_deps(&self.lua, Rc::clone(&self.state), &[name.to_owned()])?;
        Ok(self.drain_actions())
    }

    pub fn eval_chunk(&mut self, name: &str, source: &str) -> anyhow::Result<Vec<LuaAction>> {
        self.lua
            .load(source)
            .set_name(name)
            .exec()
            .map_err(|err| anyhow::anyhow!("Lua error in {name}: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn drain_actions(&mut self) -> Vec<LuaAction> {
        self.state.borrow_mut().drain_actions()
    }

    pub fn invoke_lua_call(&mut self, id: u64) -> anyhow::Result<Vec<LuaAction>> {
        let func = {
            let st = self.state.borrow();
            let Some(entry) = st.lua_calls.get(&id) else {
                anyhow::bail!("unknown lua-call id {id}");
            };
            self.lua
                .registry_value::<Function>(&entry.callback)
                .map_err(map_lua_err)?
        };
        func.call::<()>(())
            .map_err(|err| anyhow::anyhow!("lua-call {id} error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn invoke_command(&mut self, name: &str, args: &str) -> anyhow::Result<Vec<LuaAction>> {
        let lazy = self.state.borrow().plugins.lazy_plugins_for_command(name);
        if !lazy.is_empty() {
            load_plugins_with_deps(&self.lua, Rc::clone(&self.state), &lazy)?;
        }

        let func = {
            let st = self.state.borrow();
            let Some(cmd) = st.commands.get(name) else {
                anyhow::bail!("unknown Lua command '{name}'");
            };
            self.lua.registry_value::<Function>(&cmd.handler).map_err(map_lua_err)?
        };
        func.call::<()>(args.to_owned())
            .map_err(|err| anyhow::anyhow!("command '{name}' error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn complete_command(&mut self, name: &str, arglead: &str) -> anyhow::Result<Vec<(String, Option<String>)>> {
        let lazy = self.state.borrow().plugins.lazy_plugins_for_command(name);
        if !lazy.is_empty() {
            load_plugins_with_deps(&self.lua, Rc::clone(&self.state), &lazy)?;
        }

        let complete_fn = {
            let st = self.state.borrow();
            let Some(cmd) = st.commands.get(name) else {
                return Ok(Vec::new());
            };
            match &cmd.complete {
                Some(key) => Some(self.lua.registry_value::<Function>(key).map_err(map_lua_err)?),
                None => None,
            }
        };
        let Some(func) = complete_fn else {
            return Ok(Vec::new());
        };
        let value: Value = func
            .call(arglead.to_owned())
            .map_err(|err| anyhow::anyhow!("command '{name}' completion error: {err}"))?;
        let mut results = Vec::new();
        if let Value::Table(tbl) = value {
            for entry in tbl.sequence_values::<Value>() {
                match entry.map_err(map_lua_err)? {
                    Value::String(s) => results.push((s.to_str().map_err(map_lua_err)?.to_owned(), None)),
                    Value::Table(item) => {
                        let item_name: String = item.raw_get("name").map_err(map_lua_err)?;
                        let desc: Option<String> = item.raw_get("desc").map_err(map_lua_err)?;
                        results.push((item_name, desc));
                    }
                    _ => {}
                }
            }
        }
        Ok(results)
    }

    pub fn has_command(&self, name: &str) -> bool {
        let st = self.state.borrow();
        st.commands.contains_key(name) || !st.plugins.lazy_plugins_for_command(name).is_empty()
    }

    pub fn list_commands(&self) -> Vec<(String, String)> {
        self.state
            .borrow()
            .commands
            .iter()
            .map(|(name, cmd)| (name.clone(), cmd.desc.clone()))
            .collect()
    }

    /// Emits an event to matching hooks, loading any lazy plugins triggered by `event`.
    ///
    /// Returns `(cancelled, actions)`. Returning `true` from a hook cancels `command_before`,
    /// `key`, and `fileselect`.
    pub fn emit_event(&mut self, event: LuaEvent, fields: BTreeMap<String, String>) -> (bool, Vec<LuaAction>) {
        let lazy = self.state.borrow().plugins.lazy_plugins_for_event(event);
        if !lazy.is_empty() {
            let _ = load_plugins_with_deps(&self.lua, Rc::clone(&self.state), &lazy);
        }

        let url = fields
            .get("url")
            .cloned()
            .unwrap_or_else(|| self.state.borrow().host_snapshot.url.clone());
        let ids = self.state.borrow().events.matching_ids(event, &url);
        let cancellable = event_is_cancellable(event);
        let mut cancelled = false;

        for id in ids {
            let prepared = self.state.borrow_mut().events.prepare_dispatch(&self.lua, id);
            let Ok(Some((func, once_key))) = prepared else {
                continue;
            };
            let payload = match self.lua.create_table_with_capacity(0, fields.len()) {
                Ok(tbl) => {
                    for (k, v) in &fields {
                        let _ = tbl.raw_set(k.as_str(), v.as_str());
                    }
                    tbl
                }
                Err(_) => continue,
            };
            let call_result = func.call::<Value>(payload);
            if let Some(key) = once_key {
                let _ = self.lua.remove_registry_value(key);
            }
            if cancellable && matches!(call_result, Ok(Value::Boolean(true))) {
                cancelled = true;
                break;
            }
        }

        (cancelled, self.drain_actions())
    }

    pub fn has_lazy_key(&self, mode: Mode, keys: &str) -> bool {
        self.state.borrow().plugins.has_lazy_key(mode, keys)
    }

    pub fn trigger_lazy_key(&mut self, mode: Mode, keys: &str) -> anyhow::Result<Vec<LuaAction>> {
        let lazy = self.state.borrow().plugins.lazy_plugins_for_key(mode, keys);
        if !lazy.is_empty() {
            load_plugins_with_deps(&self.lua, Rc::clone(&self.state), &lazy)?;
        }
        Ok(self.drain_actions())
    }

    pub fn poll_timers(&mut self, now: Instant) -> Vec<LuaAction> {
        let due = self.state.borrow_mut().timers.take_due(&self.lua, now);
        let mut actions = Vec::new();
        for (timer, func) in due {
            if let Some(float_id) = timer.float_close_id {
                // close_float drains the queue, so keep what it returns.
                actions.extend(self.close_float(float_id).unwrap_or_default());
            }
            if let Some(callback) = func {
                let _ = callback.call::<()>(());
            }
            if timer.one_shot
                && let Some(key) = timer.callback
            {
                let _ = self.lua.remove_registry_value(key);
            }
        }
        actions.extend(self.drain_actions());
        actions
    }

    pub fn next_timer_deadline(&self) -> Option<Instant> {
        self.state.borrow().timers.next_deadline()
    }

    pub fn pending_async_count(&self) -> usize {
        self.state.borrow().async_callbacks.len()
    }

    pub fn poll_async(&mut self) -> Vec<LuaAction> {
        let completions = {
            let st = self.state.borrow();
            let mut batch = Vec::new();
            while let Ok(item) = st.async_rx.try_recv() {
                batch.push(item);
            }
            batch
        };

        for completion in completions {
            match completion {
                AsyncCompletion::Spawn { id, result } => {
                    let entry = self.state.borrow_mut().async_callbacks.remove(&id);
                    if let Some(entry) = entry {
                        if let Ok(func) = self.lua.registry_value::<Function>(&entry.callback)
                            && let Ok(tbl) = self.lua.create_table()
                        {
                            let _ = tbl.raw_set("code", result.code);
                            let _ = tbl.raw_set("stdout", result.stdout);
                            let _ = tbl.raw_set("stderr", result.stderr);
                            let _ = tbl.raw_set("error", result.error);
                            let _ = func.call::<()>(tbl);
                        }
                        let _ = self.lua.remove_registry_value(entry.callback);
                    }
                }
                AsyncCompletion::Secret { id, value, error } => {
                    let entry = self.state.borrow_mut().async_callbacks.remove(&id);
                    if let Some(entry) = entry {
                        if let Ok(func) = self.lua.registry_value::<Function>(&entry.callback) {
                            let val = match value {
                                Some(s) => self.lua.create_string(&s).map(Value::String).unwrap_or(Value::Nil),
                                None => Value::Nil,
                            };
                            let err = match error {
                                Some(s) => self.lua.create_string(&s).map(Value::String).unwrap_or(Value::Nil),
                                None => Value::Nil,
                            };
                            let _ = func.call::<()>((val, err));
                        }
                        let _ = self.lua.remove_registry_value(entry.callback);
                    }
                }
            }
        }

        self.drain_actions()
    }

    /// Evaluates a statusbar widget with a 50ms instruction-hook timeout.
    ///
    /// Widgets that throw an error or exceed 50ms are automatically removed.
    pub fn eval_statusbar_widget(&mut self, name: &str) -> Option<String> {
        let func = {
            let st = self.state.borrow();
            let widget = st.statusbar_widgets.get(name)?;
            match self.lua.registry_value::<Function>(&widget.callback) {
                Ok(f) => f,
                Err(_) => return None,
            }
        };

        let deadline = Instant::now() + STATUSBAR_WIDGET_TIMEOUT;
        self.lua.set_hook(
            HookTriggers {
                every_nth_instruction: Some(1000),
                ..HookTriggers::new()
            },
            move |_lua, _debug| {
                if Instant::now() >= deadline {
                    Err(lua_err("statusbar widget exceeded 50ms timeout"))
                } else {
                    Ok(VmState::Continue)
                }
            },
        );
        // Riptide ignores widget side effects such as rt.notify, so drop anything the widget queued.
        let queued = self.state.borrow().actions.len();
        let result = func.call::<Value>(());
        self.lua.remove_hook();
        self.state.borrow_mut().actions.truncate(queued);

        match result {
            Ok(Value::Nil) => None,
            Ok(Value::String(s)) => s.to_str().ok().map(|v| v.to_owned()),
            Ok(Value::Integer(i)) => Some(i.to_string()),
            Ok(Value::Number(n)) => Some(n.to_string()),
            Ok(Value::Boolean(b)) => Some(b.to_string()),
            Ok(_) => None,
            Err(_) => {
                if let Some(removed) = self.state.borrow_mut().statusbar_widgets.remove(name) {
                    let _ = self.lua.remove_registry_value(removed.callback);
                }
                None
            }
        }
    }

    pub fn has_statusbar_widget(&self, name: &str) -> bool {
        self.state.borrow().statusbar_widgets.contains_key(name)
    }

    pub fn resolve_ui_select(&mut self, id: u64, index_0based: Option<usize>) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().ui_select_callbacks.remove(&id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let items: Table = self.lua.registry_value(&entry.items).map_err(map_lua_err)?;
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let res = match index_0based {
            Some(idx) => {
                let lua_idx = idx + 1;
                let item: Value = items.raw_get(lua_idx).map_err(map_lua_err)?;
                callback.call::<()>((item, lua_idx))
            }
            None => callback.call::<()>((Value::Nil, Value::Nil)),
        };
        let _ = self.lua.remove_registry_value(entry.items);
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|err| anyhow::anyhow!("rt.ui.select callback error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_ui_input(&mut self, id: u64, text: Option<String>) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().ui_input_callbacks.remove(&id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let res = callback.call::<()>(text);
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|err| anyhow::anyhow!("rt.ui.input callback error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_ui_pick_files(&mut self, id: u64, paths: Option<Vec<String>>) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().ui_pick_files_callbacks.remove(&id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let arg = match paths {
            Some(list) => {
                let tbl = self
                    .lua
                    .create_table_with_capacity(list.len(), 0)
                    .map_err(map_lua_err)?;
                for (i, path) in list.into_iter().enumerate() {
                    tbl.raw_set(i + 1, path).map_err(map_lua_err)?;
                }
                Value::Table(tbl)
            }
            None => Value::Nil,
        };
        let res = callback.call::<()>(arg);
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|err| anyhow::anyhow!("rt.ui.pick_files callback error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn float_has_key(&self, id: u64, key: &str) -> bool {
        self.state
            .borrow()
            .floats
            .get(&id)
            .is_some_and(|f| f.is_open && f.keys.contains_key(key))
    }

    pub fn invoke_float_key(&mut self, id: u64, key: &str) -> anyhow::Result<Vec<LuaAction>> {
        let func = {
            let st = self.state.borrow();
            let Some(float) = st.floats.get(&id) else {
                return Ok(Vec::new());
            };
            if !float.is_open {
                return Ok(Vec::new());
            }
            let Some(reg_key) = float.keys.get(key) else {
                return Ok(Vec::new());
            };
            self.lua.registry_value::<Function>(reg_key).map_err(map_lua_err)?
        };
        let handle = make_float_handle(&self.lua, Rc::clone(&self.state), id).map_err(map_lua_err)?;
        func.call::<()>(handle)
            .map_err(|err| anyhow::anyhow!("float {id} key '{key}' error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn close_float(&mut self, id: u64) -> anyhow::Result<Vec<LuaAction>> {
        let on_close_fn = {
            let mut st = self.state.borrow_mut();
            let Some(float) = st.floats.get_mut(&id) else {
                return Ok(Vec::new());
            };
            if !float.is_open {
                return Ok(Vec::new());
            }
            float.is_open = false;
            let key = float.on_close.take();
            st.timers.cancel_float_timeouts(id);
            st.push_action(LuaAction::UiFloatClose(id));
            let func = key.as_ref().and_then(|k| self.lua.registry_value::<Function>(k).ok());
            (func, key)
        };
        if let Some(func) = on_close_fn.0 {
            let res = func.call::<()>(());
            if let Some(key) = on_close_fn.1 {
                let _ = self.lua.remove_registry_value(key);
            }
            res.map_err(|err| anyhow::anyhow!("float {id} on_close error: {err}"))?;
        } else if let Some(key) = on_close_fn.1 {
            let _ = self.lua.remove_registry_value(key);
        }
        Ok(self.drain_actions())
    }

    pub fn panel_has_key(&self, id: u64, key: &str) -> bool {
        self.state
            .borrow()
            .panels
            .get(&id)
            .is_some_and(|p| p.is_open && p.keys.contains_key(key))
    }

    pub fn invoke_panel_key(&mut self, id: u64, key: &str, line: usize) -> anyhow::Result<Vec<LuaAction>> {
        let func = {
            let mut st = self.state.borrow_mut();
            let Some(panel) = st.panels.get_mut(&id) else {
                return Ok(Vec::new());
            };
            if !panel.is_open {
                return Ok(Vec::new());
            }
            panel.overlay.cursor_line = line;
            let Some(reg_key) = panel.keys.get(key) else {
                return Ok(Vec::new());
            };
            self.lua.registry_value::<Function>(reg_key).map_err(map_lua_err)?
        };
        let handle = make_panel_handle(&self.lua, Rc::clone(&self.state), id).map_err(map_lua_err)?;
        func.call::<()>((handle, line))
            .map_err(|err| anyhow::anyhow!("panel {id} key '{key}' error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn close_panel(&mut self, id: u64) -> anyhow::Result<Vec<LuaAction>> {
        let on_close_fn = {
            let mut st = self.state.borrow_mut();
            let Some(panel) = st.panels.get_mut(&id) else {
                return Ok(Vec::new());
            };
            if !panel.is_open {
                return Ok(Vec::new());
            }
            panel.is_open = false;
            panel.overlay.is_focused = false;
            let key = panel.on_close.take();
            st.push_action(LuaAction::UiPanelClose(id));
            let func = key.as_ref().and_then(|k| self.lua.registry_value::<Function>(k).ok());
            (func, key)
        };
        if let Some(func) = on_close_fn.0 {
            let res = func.call::<()>(());
            if let Some(key) = on_close_fn.1 {
                let _ = self.lua.remove_registry_value(key);
            }
            res.map_err(|err| anyhow::anyhow!("panel {id} on_close error: {err}"))?;
        } else if let Some(key) = on_close_fn.1 {
            let _ = self.lua.remove_registry_value(key);
        }
        Ok(self.drain_actions())
    }

    pub fn deliver_page_message(&mut self, id: u64, name: &str, data_json: &str) -> anyhow::Result<Vec<LuaAction>> {
        let func = {
            let st = self.state.borrow();
            let Some(page) = st.pages.get(&id) else {
                return Ok(Vec::new());
            };
            let Some(key) = &page.on_message else {
                return Ok(Vec::new());
            };
            self.lua.registry_value::<Function>(key).map_err(map_lua_err)?
        };
        let parsed: JsonValue = serde_json::from_str(data_json)?;
        let data = json_to_lua(&self.lua, &parsed).map_err(map_lua_err)?;
        let handle = make_page_handle(&self.lua, Rc::clone(&self.state), id).map_err(map_lua_err)?;
        func.call::<()>((name.to_owned(), data, handle))
            .map_err(|err| anyhow::anyhow!("page {id} on_message error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn deliver_page_move(&mut self, id: u64, x: f64, y: f64) -> anyhow::Result<Vec<LuaAction>> {
        let func = {
            let st = self.state.borrow();
            let Some(page) = st.pages.get(&id) else {
                return Ok(Vec::new());
            };
            let Some(key) = &page.on_move else {
                return Ok(Vec::new());
            };
            self.lua.registry_value::<Function>(key).map_err(map_lua_err)?
        };
        let handle = make_page_handle(&self.lua, Rc::clone(&self.state), id).map_err(map_lua_err)?;
        func.call::<()>((x, y, handle))
            .map_err(|err| anyhow::anyhow!("page {id} on_move error: {err}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_page_eval(
        &mut self,
        request_id: u64,
        value_json: Option<&str>,
        err: Option<&str>,
        frame: Option<&str>,
    ) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().page_eval_callbacks.remove(&request_id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let val = match value_json {
            Some(raw) => {
                let parsed: JsonValue = serde_json::from_str(raw)?;
                json_to_lua(&self.lua, &parsed).map_err(map_lua_err)?
            }
            None => Value::Nil,
        };
        let err_val = match err {
            Some(s) => Value::String(self.lua.create_string(s).map_err(map_lua_err)?),
            None => Value::Nil,
        };
        let frame_val = match frame {
            Some(s) => Value::String(self.lua.create_string(s).map_err(map_lua_err)?),
            None => Value::Nil,
        };
        let res = callback.call::<()>((val, err_val, frame_val));
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|e| anyhow::anyhow!("rt.page.eval callback error: {e}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_page_selection(
        &mut self,
        request_id: u64,
        text: Option<&str>,
        err: Option<&str>,
    ) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().page_selection_callbacks.remove(&request_id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let res = callback.call::<()>((text.map(str::to_owned), err.map(str::to_owned)));
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|e| anyhow::anyhow!("rt.page.selection callback error: {e}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_page_hint(
        &mut self,
        request_id: u64,
        url: Option<&str>,
        text: Option<&str>,
        err: Option<&str>,
    ) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().page_hint_callbacks.remove(&request_id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let res = if let Some(err_msg) = err {
            callback.call::<()>((Value::Nil, err_msg.to_owned()))
        } else {
            let tbl = self.lua.create_table().map_err(map_lua_err)?;
            tbl.raw_set("url", url.map(str::to_owned)).map_err(map_lua_err)?;
            tbl.raw_set("text", text.unwrap_or_default().to_owned())
                .map_err(map_lua_err)?;
            callback.call::<()>((tbl, Value::Nil))
        };
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|e| anyhow::anyhow!("rt.page.hint callback error: {e}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_history(
        &mut self,
        request_id: u64,
        entries: Option<Vec<(String, String, i64)>>,
        err: Option<&str>,
    ) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().history_callbacks.remove(&request_id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let arg = match entries {
            Some(list) => {
                let tbl = self
                    .lua
                    .create_table_with_capacity(list.len(), 0)
                    .map_err(map_lua_err)?;
                for (i, (url, title, last_visit)) in list.into_iter().enumerate() {
                    let row = self.lua.create_table_with_capacity(0, 3).map_err(map_lua_err)?;
                    row.raw_set("url", url).map_err(map_lua_err)?;
                    row.raw_set("title", title).map_err(map_lua_err)?;
                    row.raw_set("last_visit", last_visit).map_err(map_lua_err)?;
                    tbl.raw_set(i + 1, row).map_err(map_lua_err)?;
                }
                Value::Table(tbl)
            }
            None => Value::Nil,
        };
        let res = callback.call::<()>((arg, err.map(str::to_owned)));
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|e| anyhow::anyhow!("rt.history callback error: {e}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_bookmarks(
        &mut self,
        request_id: u64,
        items: Option<Vec<(String, String)>>,
        err: Option<&str>,
    ) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().bookmarks_callbacks.remove(&request_id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let arg = match items {
            Some(list) => {
                let tbl = self
                    .lua
                    .create_table_with_capacity(list.len(), 0)
                    .map_err(map_lua_err)?;
                for (i, (url, title)) in list.into_iter().enumerate() {
                    let row = self.lua.create_table_with_capacity(0, 2).map_err(map_lua_err)?;
                    row.raw_set("url", url).map_err(map_lua_err)?;
                    row.raw_set("title", title).map_err(map_lua_err)?;
                    tbl.raw_set(i + 1, row).map_err(map_lua_err)?;
                }
                Value::Table(tbl)
            }
            None => Value::Nil,
        };
        let res = callback.call::<()>((arg, err.map(str::to_owned)));
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|e| anyhow::anyhow!("rt.bookmarks callback error: {e}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_quickmarks(
        &mut self,
        request_id: u64,
        items: Option<Vec<(String, String)>>,
        err: Option<&str>,
    ) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().quickmarks_callbacks.remove(&request_id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let arg = match items {
            Some(list) => {
                let tbl = self
                    .lua
                    .create_table_with_capacity(list.len(), 0)
                    .map_err(map_lua_err)?;
                for (i, (name, url)) in list.into_iter().enumerate() {
                    let row = self.lua.create_table_with_capacity(0, 2).map_err(map_lua_err)?;
                    row.raw_set("name", name).map_err(map_lua_err)?;
                    row.raw_set("url", url).map_err(map_lua_err)?;
                    tbl.raw_set(i + 1, row).map_err(map_lua_err)?;
                }
                Value::Table(tbl)
            }
            None => Value::Nil,
        };
        let res = callback.call::<()>((arg, err.map(str::to_owned)));
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|e| anyhow::anyhow!("rt.quickmarks callback error: {e}"))?;
        Ok(self.drain_actions())
    }

    pub fn resolve_set_marks(
        &mut self,
        request_id: u64,
        ok: bool,
        err: Option<&str>,
    ) -> anyhow::Result<Vec<LuaAction>> {
        let entry = self.state.borrow_mut().set_marks_callbacks.remove(&request_id);
        let Some(entry) = entry else {
            return Ok(Vec::new());
        };
        let callback: Function = self.lua.registry_value(&entry.callback).map_err(map_lua_err)?;
        let first = if ok { Value::Boolean(true) } else { Value::Nil };
        let res = callback.call::<()>((first, err.map(str::to_owned)));
        let _ = self.lua.remove_registry_value(entry.callback);
        res.map_err(|e| anyhow::anyhow!("set marks callback error: {e}"))?;
        Ok(self.drain_actions())
    }

    pub fn approve_plugin_permissions(&mut self, plugin_name: &str, perms: PluginPermissions) -> anyhow::Result<()> {
        self.state.borrow_mut().permissions.set_approved(plugin_name, perms)
    }

    pub fn approve_requested_permissions(&mut self, plugin_name: &str) -> anyhow::Result<()> {
        let requested = self
            .state
            .borrow()
            .plugins
            .requested_permissions(plugin_name)
            .ok_or_else(|| anyhow::anyhow!("unknown plugin '{plugin_name}'"))?;
        self.approve_plugin_permissions(plugin_name, requested)
    }

    pub fn revoke_plugin_permissions(&mut self, plugin_name: &str) -> anyhow::Result<()> {
        self.state.borrow_mut().permissions.revoke(plugin_name)
    }

    pub fn list_plugins(&self) -> Vec<PluginInfo> {
        let st = self.state.borrow();
        st.plugins.list_plugins(&st.permissions)
    }
}
