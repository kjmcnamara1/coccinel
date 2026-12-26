/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Recursive `c.*` configuration proxy userdata backed by `SharedState`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mlua::{MetaMethod, MultiValue, UserData, UserDataMethods, Value};

use crate::contract::{LuaAction, SettingValue};

use super::sandbox::PermissionKind;
use super::state::{
    SharedState, is_map_setting, lua_err, lua_scalar_to_string, lua_to_setting_value, setting_value_to_lua,
};

/// Recursive proxy table exposing `c.section.option` reads and writes.
#[derive(Clone)]
pub struct ConfigProxy {
    prefix: String,
    is_map: bool,
    plugin: Option<String>,
    state: Rc<RefCell<SharedState>>,
}

impl ConfigProxy {
    pub fn root(state: Rc<RefCell<SharedState>>, plugin: Option<String>) -> Self {
        Self {
            prefix: String::new(),
            is_map: false,
            plugin,
            state,
        }
    }

    fn child(&self, key: &str, is_map: bool) -> Self {
        let prefix = if self.prefix.is_empty() {
            key.to_owned()
        } else {
            format!("{}.{key}", self.prefix)
        };
        Self {
            prefix,
            is_map,
            plugin: self.plugin.clone(),
            state: Rc::clone(&self.state),
        }
    }
}

impl UserData for ConfigProxy {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            let state = this.state.borrow();
            state.check_permission(&this.plugin, PermissionKind::Settings)?;
            if this.is_map {
                let value = state
                    .settings_cache
                    .get(&this.prefix)
                    .and_then(SettingValue::as_string_map)
                    .and_then(|map| map.get(&key))
                    .cloned();
                return match value {
                    Some(text) => Ok(Value::String(lua.create_string(&text)?)),
                    None => Ok(Value::Nil),
                };
            }

            let full_key = if this.prefix.is_empty() {
                key.clone()
            } else {
                format!("{}.{key}", this.prefix)
            };

            match state.settings_cache.get(&full_key) {
                Some(SettingValue::StringMap(_)) => {
                    drop(state);
                    lua.create_userdata(this.child(&key, true)).map(Value::UserData)
                }
                Some(value) => setting_value_to_lua(lua, value),
                None if is_map_setting(&full_key) => {
                    drop(state);
                    lua.create_userdata(this.child(&key, true)).map(Value::UserData)
                }
                None => {
                    drop(state);
                    lua.create_userdata(this.child(&key, false)).map(Value::UserData)
                }
            }
        });

        methods.add_meta_method(MetaMethod::NewIndex, |_lua, this, (key, value): (String, Value)| {
            if this.prefix.is_empty() && key.is_empty() {
                return Err(lua_err("setting name cannot be empty"));
            }
            let mut state = this.state.borrow_mut();
            state.check_permission(&this.plugin, PermissionKind::Settings)?;

            if this.is_map {
                let mut map = state
                    .settings_cache
                    .get(&this.prefix)
                    .and_then(SettingValue::as_string_map)
                    .cloned()
                    .unwrap_or_else(BTreeMap::new);
                match value {
                    Value::Nil => {
                        map.remove(&key);
                    }
                    other => {
                        map.insert(key, lua_scalar_to_string(&other)?);
                    }
                }
                let updated = SettingValue::StringMap(map);
                state.settings_cache.insert(this.prefix.clone(), updated.clone());
                state.push_action(LuaAction::SetSetting {
                    name: this.prefix.clone(),
                    value: updated,
                    pattern: None,
                });
                return Ok(());
            }

            let full_key = if this.prefix.is_empty() {
                key
            } else {
                format!("{}.{key}", this.prefix)
            };
            let setting_value = lua_to_setting_value(&full_key, value)?;
            state.settings_cache.insert(full_key.clone(), setting_value.clone());
            state.push_action(LuaAction::SetSetting {
                name: full_key,
                value: setting_value,
                pattern: None,
            });
            Ok(())
        });

        methods.add_meta_method(MetaMethod::Pairs, |lua, this, ()| {
            this.state
                .borrow()
                .check_permission(&this.plugin, PermissionKind::Settings)?;
            let snapshot = lua.create_table()?;
            if this.is_map {
                let state = this.state.borrow();
                if let Some(map) = state
                    .settings_cache
                    .get(&this.prefix)
                    .and_then(SettingValue::as_string_map)
                {
                    for (k, v) in map {
                        snapshot.raw_set(k.as_str(), v.as_str())?;
                    }
                }
            }
            let next_fn: mlua::Function = lua.globals().get("next")?;
            let mut result = MultiValue::new();
            result.push_back(Value::Function(next_fn));
            result.push_back(Value::Table(snapshot));
            result.push_back(Value::Nil);
            Ok(result)
        });

        methods.add_meta_method(MetaMethod::ToString, |_lua, this, ()| {
            if this.prefix.is_empty() {
                Ok("c".to_owned())
            } else {
                Ok(format!("c.{}", this.prefix))
            }
        });
    }
}
