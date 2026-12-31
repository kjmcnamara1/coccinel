/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Construction of the `fret` Lua API table and UI handle userdata.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use mlua::{Function, Lua, Table, UserData, UserDataFields, UserDataMethods, Value};
use serde_json::Value as JsonValue;

use crate::contract::{FloatOverlay, LuaAction, LuaEvent, Mode, PanelOverlay, PanelSide, ThemeSpec};

use super::events::EventHook;
use super::pack::parse_lua_pack_specs;
use super::sandbox::PermissionKind;
use super::spawn::{secret_tool_lookup_background, spawn_background, split_command_line, which_program};
use super::state::{
    CallbackEntry, FloatState, LuaCallEntry, PageState, PanelState, RegisteredCommand, SelectCallbackState,
    SharedState, StatusbarWidget, expand_tilde, json_to_lua, lua_err, lua_to_json, lua_to_setting_value,
    parse_float_position, parse_message_level, parse_mode, parse_mode_list, parse_open_target, parse_panel_side,
    parse_styled_lines, setting_value_to_lua, validate_identifier,
};
use super::store::create_store_table;
use super::timers::TimerHandle;

struct FloatHandle {
    id: u64,
    state: Rc<RefCell<SharedState>>,
}

impl UserData for FloatHandle {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_lua, this| Ok(this.id));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("update", |lua, this, changes: Table| {
            let mut st = this.state.borrow_mut();
            let Some(float) = st.floats.get_mut(&this.id) else {
                return Ok(());
            };
            if let Some(title) = changes.raw_get::<Option<String>>("title")? {
                float.overlay.title = Some(title);
            }
            let lines_val: Value = changes.raw_get("lines")?;
            if !matches!(lines_val, Value::Nil) {
                float.overlay.lines = parse_styled_lines(lines_val)?;
            }
            if let Some(width) = changes.raw_get::<Option<usize>>("width")? {
                float.overlay.width_chars = width.clamp(10, 200);
            }
            if let Some(pos) = changes.raw_get::<Option<String>>("position")? {
                float.overlay.position = parse_float_position(Some(&pos))?;
            }
            if let Value::Table(keys_tbl) = changes.raw_get::<Value>("keys")? {
                for old_key in std::mem::take(&mut float.keys).into_values() {
                    let _ = lua.remove_registry_value(old_key);
                }
                for pair in keys_tbl.pairs::<String, Function>() {
                    let (k, func) = pair?;
                    float.keys.insert(k, lua.create_registry_value(func)?);
                }
            }
            if let Value::Function(on_close_fn) = changes.raw_get::<Value>("on_close")? {
                if let Some(old) = float.on_close.take() {
                    let _ = lua.remove_registry_value(old);
                }
                float.on_close = Some(lua.create_registry_value(on_close_fn)?);
            }
            let snapshot = float.overlay.clone();
            st.push_action(LuaAction::UiFloatUpdate(snapshot));
            Ok(())
        });

        methods.add_method("close", |_lua, this, ()| {
            let mut st = this.state.borrow_mut();
            if let Some(float) = st.floats.get_mut(&this.id)
                && float.is_open
            {
                float.is_open = false;
                st.timers.cancel_float_timeouts(this.id);
                st.push_action(LuaAction::UiFloatClose(this.id));
            }
            Ok(())
        });

        methods.add_method("is_open", |_lua, this, ()| {
            let st = this.state.borrow();
            Ok(st.floats.get(&this.id).is_some_and(|f| f.is_open))
        });
    }
}

struct PanelHandle {
    id: u64,
    state: Rc<RefCell<SharedState>>,
}

impl UserData for PanelHandle {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_lua, this| Ok(this.id));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("update", |lua, this, changes: Table| {
            let mut st = this.state.borrow_mut();
            let Some(panel) = st.panels.get_mut(&this.id) else {
                return Ok(());
            };
            if let Some(title) = changes.raw_get::<Option<String>>("title")? {
                panel.overlay.title = Some(title);
            }
            let lines_val: Value = changes.raw_get("lines")?;
            if !matches!(lines_val, Value::Nil) {
                panel.overlay.lines = parse_styled_lines(lines_val)?;
            }
            if let Some(side) = changes.raw_get::<Option<String>>("side")? {
                panel.overlay.side = parse_panel_side(Some(&side), panel.overlay.side)?;
            }
            if let Some(size) = changes.raw_get::<Option<f32>>("size")? {
                panel.overlay.size_px = size.max(40.0);
            }
            if let Value::Table(keys_tbl) = changes.raw_get::<Value>("keys")? {
                for old_key in std::mem::take(&mut panel.keys).into_values() {
                    let _ = lua.remove_registry_value(old_key);
                }
                for pair in keys_tbl.pairs::<String, Function>() {
                    let (k, func) = pair?;
                    panel.keys.insert(k, lua.create_registry_value(func)?);
                }
            }
            if let Value::Function(on_close_fn) = changes.raw_get::<Value>("on_close")? {
                if let Some(old) = panel.on_close.take() {
                    let _ = lua.remove_registry_value(old);
                }
                panel.on_close = Some(lua.create_registry_value(on_close_fn)?);
            }
            let snapshot = panel.overlay.clone();
            st.push_action(LuaAction::UiPanelUpdate(snapshot));
            Ok(())
        });

        methods.add_method("close", |_lua, this, ()| {
            let mut st = this.state.borrow_mut();
            if let Some(panel) = st.panels.get_mut(&this.id)
                && panel.is_open
            {
                panel.is_open = false;
                st.push_action(LuaAction::UiPanelClose(this.id));
            }
            Ok(())
        });

        methods.add_method("focus", |_lua, this, ()| {
            let mut st = this.state.borrow_mut();
            if let Some(panel) = st.panels.get_mut(&this.id)
                && panel.is_open
            {
                panel.overlay.is_focused = true;
                st.push_action(LuaAction::UiPanelFocus(this.id));
            }
            Ok(())
        });

        methods.add_method("is_open", |_lua, this, ()| {
            let st = this.state.borrow();
            Ok(st.panels.get(&this.id).is_some_and(|p| p.is_open))
        });
    }
}

struct PageHandle {
    id: u64,
    state: Rc<RefCell<SharedState>>,
}

impl UserData for PageHandle {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_lua, this| Ok(this.id));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("send", |_lua, this, (name, data): (String, Value)| {
            let json = lua_to_json(data, 0)?;
            let data_json = serde_json::to_string(&json).map_err(|err| lua_err(err.to_string()))?;
            let mut st = this.state.borrow_mut();
            st.push_action(LuaAction::UiPageSend {
                id: this.id,
                name,
                data_json,
            });
            Ok(())
        });

        methods.add_method("resize", |_lua, this, (width, height): (u32, u32)| {
            let mut st = this.state.borrow_mut();
            st.push_action(LuaAction::UiPageResize {
                id: this.id,
                width,
                height,
            });
            Ok(())
        });

        methods.add_method("close", |_lua, this, ()| {
            let mut st = this.state.borrow_mut();
            if let Some(page) = st.pages.get_mut(&this.id)
                && page.is_open
            {
                page.is_open = false;
                st.push_action(LuaAction::UiPageClose(this.id));
            }
            Ok(())
        });
    }
}

fn register_binding(
    lua: &Lua,
    state: &Rc<RefCell<SharedState>>,
    plugin: &Option<String>,
    mode: Mode,
    keys: String,
    rhs: Value,
) -> mlua::Result<String> {
    let command = match rhs {
        Value::String(s) => s.to_str()?.to_owned(),
        Value::Function(func) => {
            let key = lua.create_registry_value(func)?;
            let mut st = state.borrow_mut();
            let id = st.alloc_id();
            st.lua_calls.insert(
                id,
                LuaCallEntry {
                    callback: key,
                    plugin: plugin.clone(),
                },
            );
            format!("lua-call {id}")
        }
        other => {
            return Err(lua_err(format!(
                "binding rhs must be a command string or function, got '{}'",
                other.type_name()
            )));
        }
    };
    state.borrow_mut().push_action(LuaAction::BindKey {
        mode,
        keys,
        command: command.clone(),
        desc: None,
        pattern: None,
    });
    Ok(command)
}

fn parse_string_map(table: &Table) -> mlua::Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for pair in table.pairs::<String, String>() {
        let (k, v) = pair?;
        map.insert(k, v);
    }
    Ok(map)
}

fn parse_bookmark_items(table: &Table) -> mlua::Result<Vec<(String, String)>> {
    let mut items = Vec::new();
    for entry in table.sequence_values::<Table>() {
        let row = entry?;
        let url: String = row.raw_get("url")?;
        let title: String = row.raw_get::<Option<String>>("title")?.unwrap_or_default();
        items.push((url, title));
    }
    Ok(items)
}

fn parse_quickmark_items(table: &Table) -> mlua::Result<Vec<(String, String)>> {
    let mut items = Vec::new();
    for entry in table.sequence_values::<Table>() {
        let row = entry?;
        let name: String = row.raw_get("name")?;
        let url: String = row.raw_get("url")?;
        items.push((name, url));
    }
    Ok(items)
}

/// Builds the full `fret` table scoped to `plugin` (`None` for root `config.lua`).
pub fn build_fret_table(lua: &Lua, state: Rc<RefCell<SharedState>>, plugin: Option<String>) -> mlua::Result<Table> {
    let fret = lua.create_table()?;
    {
        let st = state.borrow();
        fret.raw_set("platform", st.config.platform.as_str())?;
        fret.raw_set("version", st.config.version.as_str())?;
        fret.raw_set("config_dir", st.config.config_dir.to_string_lossy().into_owned())?;
        fret.raw_set("data_dir", st.config.data_dir.to_string_lossy().into_owned())?;
    }

    // fret.set / fret.get / fret.theme
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "set",
            lua.create_function(move |_lua, (name, value, pattern): (String, Value, Option<String>)| {
                let mut st = st.borrow_mut();
                st.check_permission(&plug, PermissionKind::Settings)?;
                let setting_value = lua_to_setting_value(&name, value)?;
                if pattern.is_none() {
                    st.settings_cache.insert(name.clone(), setting_value.clone());
                }
                st.push_action(LuaAction::SetSetting {
                    name,
                    value: setting_value,
                    pattern,
                });
                Ok(())
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "get",
            lua.create_function(move |lua, name: String| {
                st.borrow().check_permission(&plug, PermissionKind::Settings)?;
                let val = st.borrow().settings_cache.get(&name).cloned();
                match val {
                    Some(v) => setting_value_to_lua(lua, &v),
                    None => Ok(Value::Nil),
                }
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "theme",
            lua.create_function(move |_lua, (name, spec_tbl): (String, Table)| {
                validate_identifier(&name, "theme name")?;
                let palette_tbl: Table = spec_tbl.raw_get("palette")?;
                let palette = parse_string_map(&palette_tbl)?;
                let colors = match spec_tbl.raw_get::<Value>("colors")? {
                    Value::Table(tbl) => parse_string_map(&tbl)?,
                    Value::Nil => BTreeMap::new(),
                    other => {
                        return Err(lua_err(format!(
                            "theme 'colors' must be a table, got '{}'",
                            other.type_name()
                        )));
                    }
                };
                st.borrow_mut().push_action(LuaAction::DefineTheme {
                    name,
                    spec: ThemeSpec { palette, colors },
                });
                Ok(())
            })?,
        )?;
    }

    // fret.bind / fret.unbind / fret.keymap.{set,del}
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "bind",
            lua.create_function(move |lua, (keys, rhs, mode_name): (String, Value, Option<String>)| {
                let mode = match mode_name.as_deref() {
                    Some(name) => parse_mode(name)?,
                    None => Mode::Normal,
                };
                register_binding(lua, &st, &plug, mode, keys, rhs)
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "unbind",
            lua.create_function(move |_lua, (keys, mode_name): (String, Option<String>)| {
                let mode = match mode_name.as_deref() {
                    Some(name) => parse_mode(name)?,
                    None => Mode::Normal,
                };
                st.borrow_mut().push_action(LuaAction::UnbindKey { mode, keys });
                Ok(())
            })?,
        )?;
    }

    let keymap = lua.create_table()?;
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        keymap.raw_set(
            "set",
            lua.create_function(
                move |lua, (modes_val, keys, rhs, opts): (Value, String, Value, Option<Table>)| {
                    let modes = parse_mode_list(modes_val)?;
                    let (desc, pattern) = if let Some(opts_tbl) = opts {
                        (
                            opts_tbl.raw_get::<Option<String>>("desc")?,
                            opts_tbl.raw_get::<Option<String>>("pattern")?,
                        )
                    } else {
                        (None, None)
                    };

                    // Register a single lua-call id when binding a closure across multiple modes.
                    let shared_cmd = match rhs {
                        Value::String(s) => s.to_str()?.to_owned(),
                        Value::Function(func) => {
                            let key = lua.create_registry_value(func)?;
                            let mut st_ref = st.borrow_mut();
                            let id = st_ref.alloc_id();
                            st_ref.lua_calls.insert(
                                id,
                                LuaCallEntry {
                                    callback: key,
                                    plugin: plug.clone(),
                                },
                            );
                            format!("lua-call {id}")
                        }
                        other => {
                            return Err(lua_err(format!(
                                "keymap rhs must be a command string or function, got '{}'",
                                other.type_name()
                            )));
                        }
                    };
                    let mut st_ref = st.borrow_mut();
                    for mode in modes {
                        st_ref.push_action(LuaAction::BindKey {
                            mode,
                            keys: keys.clone(),
                            command: shared_cmd.clone(),
                            desc: desc.clone(),
                            pattern: pattern.clone(),
                        });
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        keymap.raw_set(
            "del",
            lua.create_function(move |_lua, (modes_val, keys): (Value, String)| {
                let modes = parse_mode_list(modes_val)?;
                let mut st_ref = st.borrow_mut();
                for mode in modes {
                    st_ref.push_action(LuaAction::UnbindKey {
                        mode,
                        keys: keys.clone(),
                    });
                }
                Ok(())
            })?,
        )?;
    }
    fret.raw_set("keymap", keymap)?;

    // fret.command
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "command",
            lua.create_function(move |lua, (name, func, opts): (String, Function, Option<Value>)| {
                validate_identifier(&name, "command name")?;
                let (desc, complete) = match opts {
                    None | Some(Value::Nil) => (String::new(), None),
                    Some(Value::String(s)) => (s.to_str()?.to_owned(), None),
                    Some(Value::Table(tbl)) => {
                        let desc = tbl.raw_get::<Option<String>>("desc")?.unwrap_or_default();
                        let complete = match tbl.raw_get::<Value>("complete")? {
                            Value::Nil => None,
                            Value::Function(f) => Some(lua.create_registry_value(f)?),
                            other => {
                                return Err(lua_err(format!(
                                    "command 'complete' must be a function, got '{}'",
                                    other.type_name()
                                )));
                            }
                        };
                        (desc, complete)
                    }
                    Some(other) => {
                        return Err(lua_err(format!(
                            "command opts must be a string or table, got '{}'",
                            other.type_name()
                        )));
                    }
                };
                let handler = lua.create_registry_value(func)?;
                let mut st_ref = st.borrow_mut();
                if let Some(old) = st_ref.commands.remove(&name) {
                    let _ = lua.remove_registry_value(old.handler);
                    if let Some(old_complete) = old.complete {
                        let _ = lua.remove_registry_value(old_complete);
                    }
                }
                st_ref.commands.insert(
                    name.clone(),
                    RegisteredCommand {
                        desc: desc.clone(),
                        handler,
                        complete,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::RegisterCommand { name, desc });
                Ok(())
            })?,
        )?;
    }

    // fret.on / fret.off / fret.group
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "on",
            lua.create_function(
                move |lua, (event_name, opts_or_fn, maybe_fn): (String, Value, Option<Function>)| {
                    let event = LuaEvent::from_name(&event_name)
                        .ok_or_else(|| lua_err(format!("unknown event '{event_name}'")))?;
                    let (pattern, group, once, func) = match opts_or_fn {
                        Value::Function(f) => (None, None, false, f),
                        Value::Table(opts) => {
                            let pattern: Option<String> = opts.raw_get("pattern")?;
                            let group: Option<String> = opts.raw_get("group")?;
                            let once: bool = opts.raw_get::<Option<bool>>("once")?.unwrap_or(false);
                            let f = maybe_fn.ok_or_else(|| lua_err("fret.on(event, opts, fn): missing callback"))?;
                            (pattern, group, once, f)
                        }
                        other => {
                            return Err(lua_err(format!(
                                "fret.on expects a callback or options table, got '{}'",
                                other.type_name()
                            )));
                        }
                    };
                    let key = lua.create_registry_value(func)?;
                    let mut st_ref = st.borrow_mut();
                    let id = st_ref.alloc_id();
                    st_ref.events.register(EventHook {
                        id,
                        event,
                        pattern,
                        group,
                        once,
                        callback: key,
                        plugin: plug.clone(),
                    });
                    Ok(id)
                },
            )?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "off",
            lua.create_function(move |lua, target: Value| {
                let mut st_ref = st.borrow_mut();
                match target {
                    Value::Integer(id) if id >= 0 => st_ref.events.remove_by_id(lua, id as u64),
                    Value::Number(n) if n >= 0.0 => st_ref.events.remove_by_id(lua, n as u64),
                    Value::String(group) => st_ref.events.remove_by_group(lua, &group.to_str()?),
                    other => {
                        return Err(lua_err(format!(
                            "fret.off expects a hook id or group name, got '{}'",
                            other.type_name()
                        )));
                    }
                }
                Ok(())
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "group",
            lua.create_function(move |lua, (name, opts): (String, Option<Table>)| {
                let should_clear = if let Some(opts_tbl) = opts {
                    opts_tbl.raw_get::<Option<bool>>("clear")?.unwrap_or(false)
                } else {
                    false
                };
                if should_clear {
                    st.borrow_mut().events.remove_by_group(lua, &name);
                }
                Ok(name)
            })?,
        )?;
    }

    // fret.defer / fret.every
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "defer",
            lua.create_function(move |lua, (ms, func): (i64, Function)| {
                let key = lua.create_registry_value(func)?;
                let id = {
                    let mut st_ref = st.borrow_mut();
                    let id = st_ref.alloc_id();
                    st_ref
                        .timers
                        .add_defer(id, Duration::from_millis(ms.max(0) as u64), key);
                    id
                };
                Ok(TimerHandle {
                    id,
                    state: Rc::clone(&st),
                })
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "every",
            lua.create_function(move |lua, (ms, func): (i64, Function)| {
                let key = lua.create_registry_value(func)?;
                let id = {
                    let mut st_ref = st.borrow_mut();
                    let id = st_ref.alloc_id();
                    st_ref
                        .timers
                        .add_every(id, Duration::from_millis(ms.max(0) as u64), key);
                    id
                };
                Ok(TimerHandle {
                    id,
                    state: Rc::clone(&st),
                })
            })?,
        )?;
    }

    // fret.notify / fret.message / fret.store
    {
        let st = Rc::clone(&state);
        let notify_fn = lua.create_function(move |_lua, (text, level): (String, Option<String>)| {
            let level = parse_message_level(level.as_deref())?;
            st.borrow_mut().push_action(LuaAction::Notify { text, level });
            Ok(())
        })?;
        fret.raw_set("notify", notify_fn.clone())?;
        fret.raw_set("message", notify_fn)?;
    }

    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "store",
            lua.create_function(move |lua, name: Option<String>| {
                create_store_table(lua, Rc::clone(&st), plug.clone(), name)
            })?,
        )?;
    }

    // fret.statusbar.widget
    let statusbar = lua.create_table()?;
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        statusbar.raw_set(
            "widget",
            lua.create_function(move |lua, (name, func): (String, Option<Function>)| {
                validate_identifier(&name, "widget name")?;
                let mut st_ref = st.borrow_mut();
                if let Some(old) = st_ref.statusbar_widgets.remove(&name) {
                    let _ = lua.remove_registry_value(old.callback);
                }
                if let Some(f) = func {
                    let key = lua.create_registry_value(f)?;
                    st_ref.statusbar_widgets.insert(
                        name,
                        StatusbarWidget {
                            callback: key,
                            plugin: plug.clone(),
                        },
                    );
                }
                Ok(())
            })?,
        )?;
    }
    fret.raw_set("statusbar", statusbar)?;

    // fret.pack.add
    let pack = lua.create_table()?;
    {
        let st = Rc::clone(&state);
        pack.raw_set(
            "add",
            lua.create_function(move |lua, specs_val: Value| {
                let specs = parse_lua_pack_specs(lua, specs_val)?;
                let mut st_ref = st.borrow_mut();
                let data_dir = st_ref.config.data_dir.clone();
                for spec in specs {
                    st_ref
                        .plugins
                        .register_spec(spec, &data_dir)
                        .map_err(|err| lua_err(err.to_string()))?;
                }
                Ok(())
            })?,
        )?;
    }
    fret.raw_set("pack", pack)?;

    // Host queries
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "url",
            lua.create_function(move |_lua, ()| Ok(st.borrow().host_snapshot.url.clone()))?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "title",
            lua.create_function(move |_lua, ()| Ok(st.borrow().host_snapshot.title.clone()))?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "mode",
            lua.create_function(move |_lua, ()| Ok(st.borrow().host_snapshot.mode.as_str().to_owned()))?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "tabs",
            lua.create_function(move |lua, ()| {
                let st_ref = st.borrow();
                let list = lua.create_table_with_capacity(st_ref.host_snapshot.tabs.len(), 0)?;
                for (pos, tab) in st_ref.host_snapshot.tabs.iter().enumerate() {
                    let row = lua.create_table_with_capacity(0, 5)?;
                    row.raw_set("index", tab.index.max(pos + 1))?;
                    row.raw_set("title", tab.title.as_str())?;
                    row.raw_set("url", tab.url.as_str())?;
                    row.raw_set("current", tab.current)?;
                    row.raw_set("pinned", tab.pinned)?;
                    list.raw_set(pos + 1, row)?;
                }
                Ok(list)
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "count",
            lua.create_function(move |_lua, ()| Ok(st.borrow().host_snapshot.count))?,
        )?;
    }

    // Host actions
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "enter_mode",
            lua.create_function(move |_lua, (mode_name, opts): (String, Option<Table>)| {
                let mode = parse_mode(&mode_name)?;
                let mut st_ref = st.borrow_mut();
                if mode == Mode::Passthrough {
                    st_ref.check_permission(&plug, PermissionKind::Keys)?;
                }
                let frame = if let Some(opts_tbl) = opts {
                    opts_tbl.raw_get::<Option<String>>("frame")?
                } else {
                    None
                };
                st_ref.push_action(LuaAction::EnterMode { mode, frame });
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "select_tab",
            lua.create_function(move |_lua, index: usize| {
                st.borrow_mut().push_action(LuaAction::SelectTab(index));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "close_tab",
            lua.create_function(move |_lua, index: usize| {
                st.borrow_mut().push_action(LuaAction::CloseTab(index));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "move_tab",
            lua.create_function(move |_lua, (from, to): (usize, usize)| {
                st.borrow_mut().push_action(LuaAction::MoveTab { from, to });
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "run",
            lua.create_function(move |_lua, line: String| {
                st.borrow_mut().push_action(LuaAction::RunCommand(line));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        fret.raw_set(
            "open",
            lua.create_function(move |_lua, (url, target): (String, Option<String>)| {
                let target = parse_open_target(target.as_deref())?;
                st.borrow_mut().push_action(LuaAction::OpenUrl { url, target });
                Ok(())
            })?,
        )?;
    }

    // History, bookmarks, quickmarks, fileselect
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "history",
            lua.create_function(move |lua, (pattern, func): (String, Function)| {
                let mut st_ref = st.borrow_mut();
                st_ref.check_permission(&plug, PermissionKind::History)?;
                let request_id = st_ref.alloc_id();
                let key = lua.create_registry_value(func)?;
                st_ref.history_callbacks.insert(
                    request_id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::QueryHistory { request_id, pattern });
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "bookmarks",
            lua.create_function(move |lua, func: Function| {
                let mut st_ref = st.borrow_mut();
                st_ref.check_permission(&plug, PermissionKind::History)?;
                let request_id = st_ref.alloc_id();
                let key = lua.create_registry_value(func)?;
                st_ref.bookmarks_callbacks.insert(
                    request_id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::QueryBookmarks { request_id });
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "quickmarks",
            lua.create_function(move |lua, func: Function| {
                let mut st_ref = st.borrow_mut();
                st_ref.check_permission(&plug, PermissionKind::History)?;
                let request_id = st_ref.alloc_id();
                let key = lua.create_registry_value(func)?;
                st_ref.quickmarks_callbacks.insert(
                    request_id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::QueryQuickmarks { request_id });
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "set_bookmarks",
            lua.create_function(move |lua, (items_tbl, func): (Table, Option<Function>)| {
                let items = parse_bookmark_items(&items_tbl)?;
                let mut st_ref = st.borrow_mut();
                st_ref.check_permission(&plug, PermissionKind::Marks)?;
                let request_id = if let Some(f) = func {
                    let id = st_ref.alloc_id();
                    let key = lua.create_registry_value(f)?;
                    st_ref.set_marks_callbacks.insert(
                        id,
                        CallbackEntry {
                            callback: key,
                            plugin: plug.clone(),
                        },
                    );
                    Some(id)
                } else {
                    None
                };
                st_ref.push_action(LuaAction::SetBookmarks { request_id, items });
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "set_quickmarks",
            lua.create_function(move |lua, (items_tbl, func): (Table, Option<Function>)| {
                let items = parse_quickmark_items(&items_tbl)?;
                let mut st_ref = st.borrow_mut();
                st_ref.check_permission(&plug, PermissionKind::Marks)?;
                let request_id = if let Some(f) = func {
                    let id = st_ref.alloc_id();
                    let key = lua.create_registry_value(f)?;
                    st_ref.set_marks_callbacks.insert(
                        id,
                        CallbackEntry {
                            callback: key,
                            plugin: plug.clone(),
                        },
                    );
                    Some(id)
                } else {
                    None
                };
                st_ref.push_action(LuaAction::SetQuickmarks { request_id, items });
                Ok(())
            })?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "answer_fileselect",
            lua.create_function(move |_lua, (id_val, paths_val): (Value, Option<Table>)| {
                let id = match id_val {
                    Value::String(s) => s.to_str()?.to_owned(),
                    Value::Integer(i) => i.to_string(),
                    other => {
                        return Err(lua_err(format!(
                            "answer_fileselect id must be string or integer, got '{}'",
                            other.type_name()
                        )));
                    }
                };
                let paths = match paths_val {
                    Some(tbl) => {
                        let mut list = Vec::new();
                        for entry in tbl.sequence_values::<String>() {
                            list.push(entry?);
                        }
                        Some(list)
                    }
                    None => None,
                };
                let mut st_ref = st.borrow_mut();
                st_ref.check_permission(&plug, PermissionKind::Files)?;
                st_ref.push_action(LuaAction::AnswerFileselect { id, paths });
                Ok(())
            })?,
        )?;
    }

    // fret.spawn / fret.which
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "spawn",
            lua.create_function(
                move |lua, (argv_val, opts_or_cb, maybe_cb): (Value, Option<Value>, Option<Function>)| {
                    let st_ref = st.borrow();
                    st_ref.check_permission(&plug, PermissionKind::Spawn)?;
                    drop(st_ref);

                    let argv = match argv_val {
                        Value::String(line) => split_command_line(&line.to_str()?).map_err(lua_err)?,
                        Value::Table(tbl) => {
                            let mut list = Vec::new();
                            for item in tbl.sequence_values::<String>() {
                                list.push(item?);
                            }
                            list
                        }
                        other => {
                            return Err(lua_err(format!(
                                "fret.spawn argv must be a string or list of strings, got '{}'",
                                other.type_name()
                            )));
                        }
                    };

                    let (stdin, cwd, env, cb) = match opts_or_cb {
                        None | Some(Value::Nil) => (None, None, BTreeMap::new(), maybe_cb),
                        Some(Value::Function(f)) => (None, None, BTreeMap::new(), Some(f)),
                        Some(Value::Table(opts)) => {
                            let stdin: Option<String> = opts.raw_get("stdin")?;
                            let cwd = opts.raw_get::<Option<String>>("cwd")?.as_deref().map(expand_tilde);
                            let env = match opts.raw_get::<Value>("env")? {
                                Value::Table(env_tbl) => parse_string_map(&env_tbl)?,
                                _ => BTreeMap::new(),
                            };
                            (stdin, cwd, env, maybe_cb)
                        }
                        Some(other) => {
                            return Err(lua_err(format!(
                                "fret.spawn opts must be a table or callback, got '{}'",
                                other.type_name()
                            )));
                        }
                    };

                    let mut st_ref = st.borrow_mut();
                    let id = st_ref.alloc_id();
                    if let Some(callback) = cb {
                        let key = lua.create_registry_value(callback)?;
                        st_ref.async_callbacks.insert(
                            id,
                            CallbackEntry {
                                callback: key,
                                plugin: plug.clone(),
                            },
                        );
                    }
                    let tx = st_ref.async_tx.clone();
                    drop(st_ref);
                    spawn_background(id, argv, stdin, cwd, env, tx);
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        fret.raw_set(
            "which",
            lua.create_function(move |_lua, program: String| {
                st.borrow().check_permission(&plug, PermissionKind::Spawn)?;
                Ok(which_program(&program))
            })?,
        )?;
    }

    // fret.json.{encode,decode}
    let json_tbl = lua.create_table()?;
    json_tbl.raw_set(
        "encode",
        lua.create_function(|_lua, value: Value| {
            let json = lua_to_json(value, 0)?;
            serde_json::to_string(&json).map_err(|err| lua_err(err.to_string()))
        })?,
    )?;
    json_tbl.raw_set(
        "decode",
        lua.create_function(|lua, text: String| {
            let parsed: JsonValue = serde_json::from_str(&text).map_err(|err| lua_err(err.to_string()))?;
            json_to_lua(lua, &parsed)
        })?,
    )?;
    fret.raw_set("json", json_tbl)?;

    // fret.secret.get
    let secret = lua.create_table()?;
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        secret.raw_set(
            "get",
            lua.create_function(move |lua, (option, callback): (String, Function)| {
                let mut st_ref = st.borrow_mut();
                st_ref.check_permission(&plug, PermissionKind::Secrets)?;
                let id = st_ref.alloc_id();
                let key = lua.create_registry_value(callback)?;
                st_ref.async_callbacks.insert(
                    id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                let scope = plug.clone().unwrap_or_else(|| "config".to_owned());
                let tx = st_ref.async_tx.clone();
                drop(st_ref);
                secret_tool_lookup_background(id, scope, option, tx);
                Ok(())
            })?,
        )?;
    }
    fret.raw_set("secret", secret)?;

    // fret.ui.*
    let ui = build_ui_table(lua, Rc::clone(&state), plugin.clone())?;
    fret.raw_set("ui", ui)?;

    // fret.page.*
    let page = build_page_table(lua, state, plugin)?;
    fret.raw_set("page", page)?;

    Ok(fret)
}

fn build_ui_table(lua: &Lua, state: Rc<RefCell<SharedState>>, plugin: Option<String>) -> mlua::Result<Table> {
    let ui = lua.create_table()?;

    // fret.ui.select
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        ui.raw_set(
            "select",
            lua.create_function(
                move |lua, (items_tbl, opts_val, cb_val): (Table, Value, Option<Function>)| {
                    let (opts, on_choice) = match opts_val {
                        Value::Function(f) => (None, f),
                        Value::Table(tbl) => {
                            let cb = cb_val.ok_or_else(|| lua_err("fret.ui.select: missing on_choice callback"))?;
                            (Some(tbl), cb)
                        }
                        Value::Nil => {
                            let cb = cb_val.ok_or_else(|| lua_err("fret.ui.select: missing on_choice callback"))?;
                            (None, cb)
                        }
                        other => {
                            return Err(lua_err(format!(
                                "fret.ui.select opts must be a table or nil, got '{}'",
                                other.type_name()
                            )));
                        }
                    };

                    let prompt = if let Some(opts_tbl) = &opts {
                        opts_tbl.raw_get::<Option<String>>("prompt")?.unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let format_fn = if let Some(opts_tbl) = &opts {
                        match opts_tbl.raw_get::<Value>("format")? {
                            Value::Function(f) => Some(f),
                            _ => None,
                        }
                    } else {
                        None
                    };

                    let tostring_fn: Function = lua.globals().get("tostring")?;
                    let mut labels = Vec::new();
                    for entry in items_tbl.sequence_values::<Value>() {
                        let item = entry?;
                        let label: String = if let Some(fmt) = &format_fn {
                            fmt.call(item)?
                        } else {
                            tostring_fn.call(item)?
                        };
                        labels.push(label);
                    }

                    let items_key = lua.create_registry_value(items_tbl)?;
                    let cb_key = lua.create_registry_value(on_choice)?;
                    let mut st_ref = st.borrow_mut();
                    let id = st_ref.alloc_id();
                    st_ref.ui_select_callbacks.insert(
                        id,
                        SelectCallbackState {
                            items: items_key,
                            callback: cb_key,
                            plugin: plug.clone(),
                        },
                    );
                    st_ref.push_action(LuaAction::UiSelect {
                        id,
                        prompt,
                        items: labels,
                    });
                    Ok(())
                },
            )?,
        )?;
    }

    // fret.ui.input
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        ui.raw_set(
            "input",
            lua.create_function(move |lua, (opts_val, cb_val): (Value, Option<Function>)| {
                let (opts, on_confirm) = match opts_val {
                    Value::Function(f) => (None, f),
                    Value::Table(tbl) => {
                        let cb = cb_val.ok_or_else(|| lua_err("fret.ui.input: missing on_confirm callback"))?;
                        (Some(tbl), cb)
                    }
                    Value::Nil => {
                        let cb = cb_val.ok_or_else(|| lua_err("fret.ui.input: missing on_confirm callback"))?;
                        (None, cb)
                    }
                    other => {
                        return Err(lua_err(format!(
                            "fret.ui.input opts must be a table or nil, got '{}'",
                            other.type_name()
                        )));
                    }
                };
                let (prompt, default, secret) = if let Some(opts_tbl) = opts {
                    (
                        opts_tbl.raw_get::<Option<String>>("prompt")?.unwrap_or_default(),
                        opts_tbl.raw_get::<Option<String>>("default")?.unwrap_or_default(),
                        opts_tbl.raw_get::<Option<bool>>("secret")?.unwrap_or(false),
                    )
                } else {
                    (String::new(), String::new(), false)
                };
                let key = lua.create_registry_value(on_confirm)?;
                let mut st_ref = st.borrow_mut();
                let id = st_ref.alloc_id();
                st_ref.ui_input_callbacks.insert(
                    id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::UiInput {
                    id,
                    prompt,
                    default,
                    secret,
                });
                Ok(())
            })?,
        )?;
    }

    // fret.ui.pick_files
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        ui.raw_set(
            "pick_files",
            lua.create_function(move |lua, (opts_val, cb_val): (Value, Option<Function>)| {
                let (opts, on_choice) = match opts_val {
                    Value::Function(f) => (None, f),
                    Value::Table(tbl) => {
                        let cb = cb_val.ok_or_else(|| lua_err("fret.ui.pick_files: missing on_choice callback"))?;
                        (Some(tbl), cb)
                    }
                    Value::Nil => {
                        let cb = cb_val.ok_or_else(|| lua_err("fret.ui.pick_files: missing on_choice callback"))?;
                        (None, cb)
                    }
                    other => {
                        return Err(lua_err(format!(
                            "fret.ui.pick_files opts must be a table or nil, got '{}'",
                            other.type_name()
                        )));
                    }
                };
                let (prompt, dir, multiple, folder, extensions) = if let Some(opts_tbl) = opts {
                    let ext = match opts_tbl.raw_get::<Value>("extensions")? {
                        Value::Table(tbl) => {
                            let mut list = Vec::new();
                            for item in tbl.sequence_values::<String>() {
                                list.push(item?);
                            }
                            list
                        }
                        _ => Vec::new(),
                    };
                    (
                        opts_tbl.raw_get::<Option<String>>("prompt")?.unwrap_or_default(),
                        opts_tbl
                            .raw_get::<Option<String>>("dir")?
                            .map(|d| expand_tilde(&d).to_string_lossy().into_owned()),
                        opts_tbl.raw_get::<Option<bool>>("multiple")?.unwrap_or(false),
                        opts_tbl.raw_get::<Option<bool>>("folder")?.unwrap_or(false),
                        ext,
                    )
                } else {
                    (String::new(), None, false, false, Vec::new())
                };
                let key = lua.create_registry_value(on_choice)?;
                let mut st_ref = st.borrow_mut();
                let id = st_ref.alloc_id();
                st_ref.ui_pick_files_callbacks.insert(
                    id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::UiPickFiles {
                    id,
                    prompt,
                    dir,
                    multiple,
                    folder,
                    extensions,
                });
                Ok(())
            })?,
        )?;
    }

    // fret.ui.float
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        ui.raw_set(
            "float",
            lua.create_function(move |lua, opts: Table| {
                let title: Option<String> = opts.raw_get("title")?;
                let lines = parse_styled_lines(opts.raw_get("lines")?)?;
                let width_chars = opts.raw_get::<Option<usize>>("width")?.unwrap_or(60).clamp(10, 200);
                let position = parse_float_position(opts.raw_get::<Option<String>>("position")?.as_deref())?;
                let timeout_ms: Option<i64> = opts.raw_get("timeout")?;

                let mut keys = BTreeMap::new();
                if let Value::Table(keys_tbl) = opts.raw_get::<Value>("keys")? {
                    for pair in keys_tbl.pairs::<String, Function>() {
                        let (k, f) = pair?;
                        keys.insert(k, lua.create_registry_value(f)?);
                    }
                }
                let on_close = match opts.raw_get::<Value>("on_close")? {
                    Value::Function(f) => Some(lua.create_registry_value(f)?),
                    _ => None,
                };

                let mut st_ref = st.borrow_mut();
                let id = st_ref.alloc_id();
                let overlay = FloatOverlay {
                    id,
                    plugin: plug.clone(),
                    title,
                    lines,
                    width_chars,
                    position,
                };
                if let Some(ms) = timeout_ms
                    && ms > 0
                {
                    let timer_id = st_ref.alloc_id();
                    st_ref
                        .timers
                        .add_float_timeout(timer_id, Duration::from_millis(ms as u64), id);
                }
                st_ref.floats.insert(
                    id,
                    FloatState {
                        overlay: overlay.clone(),
                        is_open: true,
                        keys,
                        on_close,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::UiFloatOpen(overlay));
                drop(st_ref);
                Ok(FloatHandle {
                    id,
                    state: Rc::clone(&st),
                })
            })?,
        )?;
    }

    // fret.ui.panel
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        ui.raw_set(
            "panel",
            lua.create_function(move |lua, opts: Table| {
                let title: Option<String> = opts.raw_get("title")?;
                let lines = parse_styled_lines(opts.raw_get("lines")?)?;
                let side = parse_panel_side(opts.raw_get::<Option<String>>("side")?.as_deref(), PanelSide::Left)?;
                let default_size = if side == PanelSide::Bottom { 200.0 } else { 300.0 };
                let size_px = opts.raw_get::<Option<f32>>("size")?.unwrap_or(default_size).max(40.0);

                let mut keys = BTreeMap::new();
                if let Value::Table(keys_tbl) = opts.raw_get::<Value>("keys")? {
                    for pair in keys_tbl.pairs::<String, Function>() {
                        let (k, f) = pair?;
                        keys.insert(k, lua.create_registry_value(f)?);
                    }
                }
                let on_close = match opts.raw_get::<Value>("on_close")? {
                    Value::Function(f) => Some(lua.create_registry_value(f)?),
                    _ => None,
                };

                let mut st_ref = st.borrow_mut();
                let id = st_ref.alloc_id();
                let overlay = PanelOverlay {
                    id,
                    plugin: plug.clone(),
                    title,
                    lines,
                    side,
                    size_px,
                    cursor_line: 0,
                    is_focused: false,
                };
                st_ref.panels.insert(
                    id,
                    PanelState {
                        overlay: overlay.clone(),
                        is_open: true,
                        keys,
                        on_close,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::UiPanelOpen(overlay));
                drop(st_ref);
                Ok(PanelHandle {
                    id,
                    state: Rc::clone(&st),
                })
            })?,
        )?;
    }

    // fret.ui.page
    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        ui.raw_set(
            "page",
            lua.create_function(move |lua, opts: Option<Table>| {
                let (path, where_at, side, size_px, width, height, position, on_message, on_move) = if let Some(tbl) =
                    opts
                {
                    let path = tbl
                        .raw_get::<Option<String>>("path")?
                        .unwrap_or_else(|| "index.html".to_owned());
                    let where_at = tbl
                        .raw_get::<Option<String>>("where")?
                        .unwrap_or_else(|| "tab".to_owned());
                    let side = parse_panel_side(tbl.raw_get::<Option<String>>("side")?.as_deref(), PanelSide::Right)?;
                    let size_px = tbl.raw_get::<Option<f32>>("size")?.unwrap_or(400.0).max(40.0);
                    let width: Option<u32> = tbl.raw_get("width")?;
                    let height: Option<u32> = tbl.raw_get("height")?;
                    let position = tbl
                        .raw_get::<Option<String>>("position")?
                        .unwrap_or_else(|| "top-right".to_owned());
                    let on_message = match tbl.raw_get::<Value>("on_message")? {
                        Value::Function(f) => Some(lua.create_registry_value(f)?),
                        _ => None,
                    };
                    let on_move = match tbl.raw_get::<Value>("on_move")? {
                        Value::Function(f) => Some(lua.create_registry_value(f)?),
                        _ => None,
                    };
                    (
                        path, where_at, side, size_px, width, height, position, on_message, on_move,
                    )
                } else {
                    (
                        "index.html".to_owned(),
                        "tab".to_owned(),
                        PanelSide::Right,
                        400.0,
                        None,
                        None,
                        "top-right".to_owned(),
                        None,
                        None,
                    )
                };
                let owner = plug.clone().unwrap_or_else(|| "config".to_owned());
                let mut st_ref = st.borrow_mut();
                let id = st_ref.alloc_id();
                st_ref.pages.insert(
                    id,
                    PageState {
                        is_open: true,
                        on_message,
                        on_move,
                        plugin: owner.clone(),
                    },
                );
                st_ref.push_action(LuaAction::UiPageOpen {
                    id,
                    plugin: owner,
                    path,
                    where_at,
                    side,
                    size_px,
                    width,
                    height,
                    position,
                });
                drop(st_ref);
                Ok(PageHandle {
                    id,
                    state: Rc::clone(&st),
                })
            })?,
        )?;
    }

    // fret.ui.css
    {
        let st = Rc::clone(&state);
        let plug = plugin;
        ui.raw_set(
            "css",
            lua.create_function(move |_lua, css: Option<String>| {
                let mut st_ref = st.borrow_mut();
                st_ref.check_permission(&plug, PermissionKind::Ui)?;
                let normalized = css.filter(|s| !s.is_empty());
                let owner = plug.clone().unwrap_or_else(|| "config".to_owned());
                st_ref.push_action(LuaAction::UiCss {
                    plugin: owner,
                    css: normalized,
                });
                Ok(())
            })?,
        )?;
    }

    Ok(ui)
}

fn check_page_permission(st: &SharedState, plugin: &Option<String>) -> mlua::Result<()> {
    let url = st.host_snapshot.url.clone();
    st.check_permission(plugin, PermissionKind::Pages(url))
}

fn build_page_table(lua: &Lua, state: Rc<RefCell<SharedState>>, plugin: Option<String>) -> mlua::Result<Table> {
    let page = lua.create_table()?;

    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        page.raw_set(
            "type",
            lua.create_function(move |_lua, text: String| {
                let mut st_ref = st.borrow_mut();
                check_page_permission(&st_ref, &plug)?;
                st_ref.push_action(LuaAction::PageType(text));
                Ok(())
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        page.raw_set(
            "key",
            lua.create_function(move |_lua, keys: String| {
                let mut st_ref = st.borrow_mut();
                check_page_permission(&st_ref, &plug)?;
                st_ref.push_action(LuaAction::PageKey(keys));
                Ok(())
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        page.raw_set(
            "fill_login",
            lua.create_function(move |_lua, login: Table| {
                let host: String = login.raw_get("host")?;
                let username: Option<String> = login.raw_get("username")?;
                let password: Option<String> = login.raw_get("password")?;
                let submit = login.raw_get::<Option<bool>>("submit")?.unwrap_or(false);
                let mut st_ref = st.borrow_mut();
                check_page_permission(&st_ref, &plug)?;
                st_ref.push_action(LuaAction::PageFillLogin {
                    host,
                    username,
                    password,
                    submit,
                });
                Ok(())
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        page.raw_set(
            "eval",
            lua.create_function(move |lua, (code, func, opts): (String, Function, Option<Table>)| {
                let frame = if let Some(opts_tbl) = opts {
                    opts_tbl.raw_get::<Option<String>>("frame")?
                } else {
                    None
                };
                let mut st_ref = st.borrow_mut();
                check_page_permission(&st_ref, &plug)?;
                let request_id = st_ref.alloc_id();
                let key = lua.create_registry_value(func)?;
                st_ref.page_eval_callbacks.insert(
                    request_id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::PageEval {
                    request_id,
                    code,
                    frame,
                });
                Ok(())
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        page.raw_set(
            "css",
            lua.create_function(move |_lua, css: String| {
                let mut st_ref = st.borrow_mut();
                check_page_permission(&st_ref, &plug)?;
                st_ref.push_action(LuaAction::PageCss(css));
                Ok(())
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        let plug = plugin.clone();
        page.raw_set(
            "selection",
            lua.create_function(move |lua, func: Function| {
                let mut st_ref = st.borrow_mut();
                check_page_permission(&st_ref, &plug)?;
                let request_id = st_ref.alloc_id();
                let key = lua.create_registry_value(func)?;
                st_ref.page_selection_callbacks.insert(
                    request_id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::PageSelection { request_id });
                Ok(())
            })?,
        )?;
    }

    {
        let st = Rc::clone(&state);
        let plug = plugin;
        page.raw_set(
            "hint",
            lua.create_function(move |lua, opts: Table| {
                let selector: String = opts.raw_get("selector")?;
                let action: Function = opts.raw_get("action")?;
                let mut st_ref = st.borrow_mut();
                check_page_permission(&st_ref, &plug)?;
                let request_id = st_ref.alloc_id();
                let key = lua.create_registry_value(action)?;
                st_ref.page_hint_callbacks.insert(
                    request_id,
                    CallbackEntry {
                        callback: key,
                        plugin: plug.clone(),
                    },
                );
                st_ref.push_action(LuaAction::PageHint { request_id, selector });
                Ok(())
            })?,
        )?;
    }

    Ok(page)
}

/// Helper exposed to `LuaRuntime` for constructing float/panel handle arguments in callbacks.
pub fn make_float_handle(lua: &Lua, state: Rc<RefCell<SharedState>>, id: u64) -> mlua::Result<Value> {
    lua.create_userdata(FloatHandle { id, state }).map(Value::UserData)
}

pub fn make_panel_handle(lua: &Lua, state: Rc<RefCell<SharedState>>, id: u64) -> mlua::Result<Value> {
    lua.create_userdata(PanelHandle { id, state }).map(Value::UserData)
}

pub fn make_page_handle(lua: &Lua, state: Rc<RefCell<SharedState>>, id: u64) -> mlua::Result<Value> {
    lua.create_userdata(PageHandle { id, state }).map(Value::UserData)
}
