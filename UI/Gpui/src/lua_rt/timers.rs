/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! One-shot (`fret.defer`) and repeating (`fret.every`) timer scheduling.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Lua, RegistryKey, UserData, UserDataMethods};

use super::state::SharedState;

pub const MIN_EVERY_INTERVAL_MS: u64 = 10;

pub struct TimerEntry {
    pub id: u64,
    pub next_fire: Instant,
    pub interval: Option<Duration>,
    pub callback: Option<RegistryKey>,
    pub float_close_id: Option<u64>,
}

pub struct DueTimer {
    pub id: u64,
    pub callback: Option<RegistryKey>,
    pub one_shot: bool,
    pub float_close_id: Option<u64>,
}

pub struct TimerRegistry {
    entries: Vec<TimerEntry>,
}

impl TimerRegistry {
    pub fn new() -> Self {
        Self { entries: Vec::new() }
    }

    pub fn add_defer(&mut self, id: u64, delay: Duration, callback: RegistryKey) {
        self.entries.push(TimerEntry {
            id,
            next_fire: Instant::now() + delay,
            interval: None,
            callback: Some(callback),
            float_close_id: None,
        });
    }

    pub fn add_every(&mut self, id: u64, interval: Duration, callback: RegistryKey) {
        let clamped = interval.max(Duration::from_millis(MIN_EVERY_INTERVAL_MS));
        self.entries.push(TimerEntry {
            id,
            next_fire: Instant::now() + clamped,
            interval: Some(clamped),
            callback: Some(callback),
            float_close_id: None,
        });
    }

    pub fn add_float_timeout(&mut self, id: u64, delay: Duration, float_id: u64) {
        self.entries.push(TimerEntry {
            id,
            next_fire: Instant::now() + delay,
            interval: None,
            callback: None,
            float_close_id: Some(float_id),
        });
    }

    pub fn cancel(&mut self, lua: &Lua, id: u64) {
        if let Some(pos) = self.entries.iter().position(|entry| entry.id == id) {
            let entry = self.entries.remove(pos);
            if let Some(key) = entry.callback {
                let _ = lua.remove_registry_value(key);
            }
        }
    }

    pub fn cancel_float_timeouts(&mut self, float_id: u64) {
        self.entries.retain(|entry| entry.float_close_id != Some(float_id));
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.entries.iter().map(|entry| entry.next_fire).min()
    }

    /// Removes due one-shot timers and advances due repeating timers relative to `now`.
    pub fn take_due(&mut self, lua: &Lua, now: Instant) -> Vec<(DueTimer, Option<mlua::Function>)> {
        let mut due = Vec::new();
        let mut i = 0;
        while i < self.entries.len() {
            if self.entries[i].next_fire <= now {
                if let Some(interval) = self.entries[i].interval {
                    self.entries[i].next_fire = now + interval;
                    let func = self.entries[i]
                        .callback
                        .as_ref()
                        .and_then(|key| lua.registry_value::<mlua::Function>(key).ok());
                    due.push((
                        DueTimer {
                            id: self.entries[i].id,
                            callback: None,
                            one_shot: false,
                            float_close_id: self.entries[i].float_close_id,
                        },
                        func,
                    ));
                    i += 1;
                } else {
                    let entry = self.entries.remove(i);
                    let func = entry
                        .callback
                        .as_ref()
                        .and_then(|key| lua.registry_value::<mlua::Function>(key).ok());
                    due.push((
                        DueTimer {
                            id: entry.id,
                            callback: entry.callback,
                            one_shot: true,
                            float_close_id: entry.float_close_id,
                        },
                        func,
                    ));
                }
            } else {
                i += 1;
            }
        }
        due
    }
}

/// Handle returned by `fret.defer` and `fret.every`.
pub struct TimerHandle {
    pub id: u64,
    pub state: Rc<RefCell<SharedState>>,
}

impl UserData for TimerHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("stop", |lua, this, ()| {
            let mut state = this.state.borrow_mut();
            state.timers.cancel(lua, this.id);
            Ok(())
        });
    }
}
