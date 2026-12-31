/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! JSON-backed persistent key-value stores (`fret.store`) with per-plugin isolation.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{Lua, MultiValue, Table, Value};
use serde_json::{Map as JsonMap, Value as JsonValue};

use super::state::{SharedState, json_to_lua, lua_err, lua_to_json, validate_identifier};

fn store_path(data_dir: &Path, plugin: Option<&str>, name: &str) -> PathBuf {
    match plugin {
        Some(plugin_name) => data_dir
            .join("stores")
            .join("plugins")
            .join(plugin_name)
            .join(format!("{name}.json")),
        None => data_dir.join("stores").join(format!("{name}.json")),
    }
}

fn load_store_map(path: &Path) -> (JsonMap<String, JsonValue>, bool) {
    if !path.exists() {
        return (JsonMap::new(), false);
    }
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) => {
            eprintln!("Could not read store '{}': {err}", path.display());
            return (JsonMap::new(), true);
        }
    };
    match serde_json::from_str::<JsonValue>(&raw) {
        Ok(JsonValue::Object(map)) => (map, false),
        Ok(_) => {
            eprintln!("Could not parse store '{}': expected JSON object", path.display());
            (JsonMap::new(), true)
        }
        Err(err) => {
            eprintln!("Could not parse store '{}': {err}", path.display());
            (JsonMap::new(), true)
        }
    }
}

fn save_store_map(path: &Path, map: &JsonMap<String, JsonValue>, read_only: bool) -> mlua::Result<()> {
    if read_only {
        return Err(lua_err(format!(
            "refusing to overwrite unreadable store '{}'",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            lua_err(format!(
                "failed to create store directory '{}': {err}",
                parent.display()
            ))
        })?;
    }
    let json = serde_json::to_string_pretty(&JsonValue::Object(map.clone()))
        .map_err(|err| lua_err(format!("failed to serialize store '{}': {err}", path.display())))?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json)
        .map_err(|err| lua_err(format!("failed to write store '{}': {err}", tmp_path.display())))?;
    fs::rename(&tmp_path, path)
        .map_err(|err| lua_err(format!("failed to replace store '{}': {err}", path.display())))?;
    Ok(())
}

/// Extracts `(key, value)` from either `store.set(k, v)` or `store:set(k, v)`.
fn strip_self(store_table: &Table, args: MultiValue) -> Vec<Value> {
    let mut vec: Vec<Value> = args.into_iter().collect();
    if let Some(Value::Table(first)) = vec.first()
        && first == store_table
    {
        vec.remove(0);
    }
    vec
}

pub fn create_store_table(
    lua: &Lua,
    state: Rc<RefCell<SharedState>>,
    plugin: Option<String>,
    name: Option<String>,
) -> mlua::Result<Table> {
    let store_name = match (plugin.as_deref(), name) {
        (Some(_), None) => "data".to_owned(),
        (None, None) => return Err(lua_err("fret.store(name): name is required in config.lua")),
        (_, Some(n)) => n,
    };
    validate_identifier(&store_name, "store name")?;

    if let Some(plugin_name) = plugin.as_deref()
        && (plugin_name.is_empty()
            || plugin_name == "."
            || plugin_name == ".."
            || plugin_name.contains(['/', '\\', '\0']))
    {
        return Err(lua_err(format!("invalid plugin name '{plugin_name}' for store")));
    }

    let path = {
        let state_ref = state.borrow();
        store_path(&state_ref.config.data_dir, plugin.as_deref(), &store_name)
    };
    let (initial_map, read_only) = load_store_map(&path);
    let backing = Rc::new(RefCell::new(initial_map));
    let table = lua.create_table()?;

    {
        let backing_get = Rc::clone(&backing);
        let self_ref = table.clone();
        table.raw_set(
            "get",
            lua.create_function(move |lua, args: MultiValue| {
                let args = strip_self(&self_ref, args);
                let Some(Value::String(key)) = args.first() else {
                    return Err(lua_err("store.get(key): expected string key"));
                };
                let key_str = key.to_str()?;
                let map = backing_get.borrow();
                match map.get(&*key_str) {
                    Some(value) => json_to_lua(lua, value),
                    None => Ok(Value::Nil),
                }
            })?,
        )?;
    }

    {
        let backing_set = Rc::clone(&backing);
        let path_set = path.clone();
        let self_ref = table.clone();
        table.raw_set(
            "set",
            lua.create_function(move |_lua, args: MultiValue| {
                let args = strip_self(&self_ref, args);
                let Some(Value::String(key)) = args.first() else {
                    return Err(lua_err("store.set(key, value): expected string key"));
                };
                let key_str = key.to_str()?.to_owned();
                let value = args.get(1).cloned().unwrap_or(Value::Nil);
                let mut map = backing_set.borrow_mut();
                if matches!(value, Value::Nil) {
                    map.remove(&key_str);
                } else {
                    map.insert(key_str, lua_to_json(value, 0)?);
                }
                save_store_map(&path_set, &map, read_only)?;
                Ok(())
            })?,
        )?;
    }

    {
        let backing_all = Rc::clone(&backing);
        table.raw_set(
            "all",
            lua.create_function(move |lua, ()| {
                let map = backing_all.borrow();
                json_to_lua(lua, &JsonValue::Object(map.clone()))
            })?,
        )?;
    }

    {
        let backing_clear = Rc::clone(&backing);
        let path_clear = path;
        table.raw_set(
            "clear",
            lua.create_function(move |_lua, ()| {
                let mut map = backing_clear.borrow_mut();
                map.clear();
                save_store_map(&path_clear, &map, read_only)?;
                Ok(())
            })?,
        )?;
    }

    Ok(table)
}
