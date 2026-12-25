/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Event hook registration, grouping, pattern matching, and dispatch support.

use mlua::{Function, Lua, RegistryKey};

use crate::contract::LuaEvent;

use super::state::url_matches_pattern;

pub struct EventHook {
    pub id: u64,
    pub event: LuaEvent,
    pub pattern: Option<String>,
    pub group: Option<String>,
    pub once: bool,
    pub callback: RegistryKey,
    pub plugin: Option<String>,
}

pub struct EventRegistry {
    hooks: Vec<EventHook>,
}

impl EventRegistry {
    pub fn new() -> Self {
        Self { hooks: Vec::new() }
    }

    pub fn register(&mut self, hook: EventHook) -> u64 {
        let id = hook.id;
        self.hooks.push(hook);
        id
    }

    pub fn remove_by_id(&mut self, lua: &Lua, id: u64) {
        if let Some(hook) = self.take_by_id(id) {
            let _ = lua.remove_registry_value(hook.callback);
        }
    }

    pub fn take_by_id(&mut self, id: u64) -> Option<EventHook> {
        let pos = self.hooks.iter().position(|hook| hook.id == id)?;
        Some(self.hooks.remove(pos))
    }

    pub fn remove_by_group(&mut self, lua: &Lua, group: &str) {
        let mut i = 0;
        while i < self.hooks.len() {
            if self.hooks[i].group.as_deref() == Some(group) {
                let hook = self.hooks.remove(i);
                let _ = lua.remove_registry_value(hook.callback);
            } else {
                i += 1;
            }
        }
    }

    pub fn matching_ids(&self, event: LuaEvent, url: &str) -> Vec<u64> {
        self.hooks
            .iter()
            .filter(|hook| {
                hook.event == event
                    && hook
                        .pattern
                        .as_deref()
                        .is_none_or(|pattern| url_matches_pattern(pattern, url))
            })
            .map(|hook| hook.id)
            .collect()
    }

    /// Returns a hook's callback function and removes the hook immediately if `once == true`.
    pub fn prepare_dispatch(&mut self, lua: &Lua, id: u64) -> mlua::Result<Option<(Function, Option<RegistryKey>)>> {
        let Some(pos) = self.hooks.iter().position(|hook| hook.id == id) else {
            return Ok(None);
        };
        if self.hooks[pos].once {
            let hook = self.hooks.remove(pos);
            let func: Function = lua.registry_value(&hook.callback)?;
            Ok(Some((func, Some(hook.callback))))
        } else {
            let func: Function = lua.registry_value(&self.hooks[pos].callback)?;
            Ok(Some((func, None)))
        }
    }
}

pub fn event_is_cancellable(event: LuaEvent) -> bool {
    matches!(event, LuaEvent::CommandBefore | LuaEvent::Key | LuaEvent::Fileselect)
}
