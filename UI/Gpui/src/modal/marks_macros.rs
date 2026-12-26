/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Local/global page marks and keyboard macro recording/replay state.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;

use crate::modal::key::RiptideKey;

/// Maximum nested macro replay depth before aborting to prevent infinite recursion.
pub const MAX_MACRO_RECURSION_DEPTH: usize = 8;

/// Per-tab scroll position mark stored in registers `a..=z` and `''`.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalMark {
    pub url: String,
    pub scroll_x: f64,
    pub scroll_y: f64,
}

/// Cross-tab URL mark stored in registers `A..=Z`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalMark {
    pub url: String,
}

/// Resolved target of a mark jump.
#[derive(Clone, Debug, PartialEq)]
pub enum MarkTarget {
    Local(LocalMark),
    Global(GlobalMark),
}

/// Errors produced by mark operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkError {
    InvalidRegister(char),
    NotFound(char),
}

impl fmt::Display for MarkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRegister(reg) => write!(f, "invalid mark register '{reg}'"),
            Self::NotFound(reg) => write!(f, "mark '{reg}' is not set"),
        }
    }
}

impl Error for MarkError {}

/// Tracks per-tab local scroll marks (`a..=z`), global URL marks (`A..=Z`), and previous jump mark (`''`).
#[derive(Clone, Debug, Default)]
pub struct Marks {
    local: HashMap<u64, BTreeMap<char, LocalMark>>,
    previous: HashMap<u64, LocalMark>,
    global: BTreeMap<char, GlobalMark>,
}

impl Marks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_valid_set_register(reg: char) -> bool {
        reg.is_ascii_alphabetic()
    }

    pub fn is_valid_jump_register(reg: char) -> bool {
        reg.is_ascii_alphabetic() || reg == '\''
    }

    /// Sets a local mark (`a..=z`) on `tab_id` or a global mark (`A..=Z`) across all tabs.
    pub fn set(
        &mut self,
        tab_id: u64,
        reg: char,
        url: impl Into<String>,
        scroll_x: f64,
        scroll_y: f64,
    ) -> Result<(), MarkError> {
        let url = url.into();
        if reg.is_ascii_lowercase() {
            self.local.entry(tab_id).or_default().insert(
                reg,
                LocalMark {
                    url,
                    scroll_x,
                    scroll_y,
                },
            );
            Ok(())
        } else if reg.is_ascii_uppercase() {
            self.global.insert(reg, GlobalMark { url });
            Ok(())
        } else {
            Err(MarkError::InvalidRegister(reg))
        }
    }

    /// Jumps to `reg`, updating the previous jump mark (`''`) for `tab_id` so repeated `''` toggles back and forth.
    pub fn jump(
        &mut self,
        tab_id: u64,
        reg: char,
        current_url: &str,
        current_x: f64,
        current_y: f64,
    ) -> Result<MarkTarget, MarkError> {
        let target = if reg == '\'' {
            self.previous
                .get(&tab_id)
                .cloned()
                .map(MarkTarget::Local)
                .ok_or(MarkError::NotFound('\''))?
        } else {
            self.get(tab_id, reg).ok_or_else(|| {
                if Self::is_valid_jump_register(reg) {
                    MarkError::NotFound(reg)
                } else {
                    MarkError::InvalidRegister(reg)
                }
            })?
        };
        self.previous.insert(
            tab_id,
            LocalMark {
                url: current_url.to_owned(),
                scroll_x: current_x,
                scroll_y: current_y,
            },
        );
        Ok(target)
    }

    pub fn get(&self, tab_id: u64, reg: char) -> Option<MarkTarget> {
        if reg == '\'' {
            self.previous.get(&tab_id).cloned().map(MarkTarget::Local)
        } else if reg.is_ascii_lowercase() {
            self.local
                .get(&tab_id)
                .and_then(|map| map.get(&reg))
                .cloned()
                .map(MarkTarget::Local)
        } else if reg.is_ascii_uppercase() {
            self.global.get(&reg).cloned().map(MarkTarget::Global)
        } else {
            None
        }
    }

    pub fn remove_tab(&mut self, tab_id: u64) {
        self.local.remove(&tab_id);
        self.previous.remove(&tab_id);
    }

    pub fn list_local(&self, tab_id: u64) -> Vec<(char, &LocalMark)> {
        self.local
            .get(&tab_id)
            .map(|map| map.iter().map(|(c, m)| (*c, m)).collect())
            .unwrap_or_default()
    }

    pub fn list_global(&self) -> Vec<(char, &GlobalMark)> {
        self.global.iter().map(|(c, m)| (*c, m)).collect()
    }
}

/// Errors produced by macro recording and replay operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacroError {
    InvalidRegister(char),
    EmptyRegister(char),
    NoPreviousMacro,
    RecursionLimitExceeded { max: usize },
}

impl fmt::Display for MacroError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRegister(reg) => write!(f, "invalid macro register '{reg}'"),
            Self::EmptyRegister(reg) => write!(f, "macro register '{reg}' is empty"),
            Self::NoPreviousMacro => f.write_str("no previous macro executed"),
            Self::RecursionLimitExceeded { max } => {
                write!(f, "macro recursion depth exceeded maximum of {max}")
            }
        }
    }
}

impl Error for MacroError {}

/// Tracks keyboard macro recording, named registers, `@@` last macro, and replay recursion guard.
#[derive(Clone, Debug, Default)]
pub struct Macros {
    registers: BTreeMap<char, Vec<RiptideKey>>,
    recording: Option<(char, Vec<RiptideKey>)>,
    last_executed: Option<char>,
    replay_depth: usize,
}

impl Macros {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_valid_register(reg: char) -> bool {
        reg.is_ascii_lowercase() || reg.is_ascii_digit()
    }

    pub fn start_recording(&mut self, reg: char) -> Result<(), MacroError> {
        if !Self::is_valid_register(reg) {
            return Err(MacroError::InvalidRegister(reg));
        }
        self.recording = Some((reg, Vec::new()));
        Ok(())
    }

    pub fn stop_recording(&mut self) -> Option<(char, Vec<RiptideKey>)> {
        let (reg, keys) = self.recording.take()?;
        self.registers.insert(reg, keys.clone());
        Some((reg, keys))
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn recording_register(&self) -> Option<char> {
        self.recording.as_ref().map(|(reg, _)| *reg)
    }

    pub fn record_key(&mut self, key: RiptideKey) {
        if let Some((_, buffer)) = &mut self.recording {
            buffer.push(key);
        }
    }

    pub fn get(&self, reg: char) -> Option<&[RiptideKey]> {
        self.registers.get(&reg).map(Vec::as_slice)
    }

    pub fn last_executed(&self) -> Option<char> {
        self.last_executed
    }

    pub fn replay_depth(&self) -> usize {
        self.replay_depth
    }

    /// Resolves `reg` (including `'@'` for the last executed macro) and enters a recursion-guarded replay frame.
    pub fn begin_replay(&mut self, reg: char) -> Result<(char, Vec<RiptideKey>), MacroError> {
        if self.replay_depth >= MAX_MACRO_RECURSION_DEPTH {
            return Err(MacroError::RecursionLimitExceeded {
                max: MAX_MACRO_RECURSION_DEPTH,
            });
        }
        let target_reg = if reg == '@' {
            self.last_executed.ok_or(MacroError::NoPreviousMacro)?
        } else if Self::is_valid_register(reg) {
            reg
        } else {
            return Err(MacroError::InvalidRegister(reg));
        };
        let keys = self
            .registers
            .get(&target_reg)
            .filter(|keys| !keys.is_empty())
            .cloned()
            .ok_or(MacroError::EmptyRegister(target_reg))?;
        self.last_executed = Some(target_reg);
        self.replay_depth += 1;
        Ok((target_reg, keys))
    }

    pub fn end_replay(&mut self) {
        self.replay_depth = self.replay_depth.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_global_and_previous_marks() {
        let mut marks = Marks::new();
        marks.set(1, 'a', "https://example.com/1", 10.0, 200.0).unwrap();
        marks.set(2, 'a', "https://example.com/2", 0.0, 50.0).unwrap();
        marks.set(1, 'G', "https://github.com/", 0.0, 0.0).unwrap();

        let jumped = marks.jump(1, 'a', "https://example.com/start", 5.0, 6.0).unwrap();
        assert_eq!(
            jumped,
            MarkTarget::Local(LocalMark {
                url: "https://example.com/1".to_owned(),
                scroll_x: 10.0,
                scroll_y: 200.0,
            })
        );
        // Tab 2 has its own local mark.
        assert_eq!(
            marks.get(2, 'a'),
            Some(MarkTarget::Local(LocalMark {
                url: "https://example.com/2".to_owned(),
                scroll_x: 0.0,
                scroll_y: 50.0,
            }))
        );
        // Global mark is visible across tabs.
        assert_eq!(
            marks.get(2, 'G'),
            Some(MarkTarget::Global(GlobalMark {
                url: "https://github.com/".to_owned(),
            }))
        );
        // Repeated `''` toggles back and forth.
        let back = marks.jump(1, '\'', "https://example.com/1", 10.0, 200.0).unwrap();
        assert_eq!(
            back,
            MarkTarget::Local(LocalMark {
                url: "https://example.com/start".to_owned(),
                scroll_x: 5.0,
                scroll_y: 6.0,
            })
        );
        let forward = marks.jump(1, '\'', "https://example.com/start", 5.0, 6.0).unwrap();
        assert_eq!(
            forward,
            MarkTarget::Local(LocalMark {
                url: "https://example.com/1".to_owned(),
                scroll_x: 10.0,
                scroll_y: 200.0,
            })
        );
        assert_eq!(
            marks.set(1, '!', "https://x.test", 0.0, 0.0),
            Err(MarkError::InvalidRegister('!'))
        );
    }

    #[test]
    fn macros_record_repeat_and_recursion_guard() {
        let mut macros = Macros::new();
        assert_eq!(macros.begin_replay('@'), Err(MacroError::NoPreviousMacro));

        macros.start_recording('a').unwrap();
        assert!(macros.is_recording());
        assert_eq!(macros.recording_register(), Some('a'));
        macros.record_key(RiptideKey::from_char('j'));
        macros.record_key(RiptideKey::from_char('k'));
        let (reg, keys) = macros.stop_recording().unwrap();
        assert_eq!(reg, 'a');
        assert_eq!(keys.len(), 2);
        assert!(!macros.is_recording());

        let (resolved, replayed) = macros.begin_replay('a').unwrap();
        assert_eq!(resolved, 'a');
        assert_eq!(replayed.len(), 2);
        macros.end_replay();

        let (repeat_reg, _) = macros.begin_replay('@').unwrap();
        assert_eq!(repeat_reg, 'a');
        macros.end_replay();

        for _ in 0..MAX_MACRO_RECURSION_DEPTH {
            macros.begin_replay('a').unwrap();
        }
        assert_eq!(
            macros.begin_replay('a'),
            Err(MacroError::RecursionLimitExceeded {
                max: MAX_MACRO_RECURSION_DEPTH
            })
        );
        for _ in 0..MAX_MACRO_RECURSION_DEPTH {
            macros.end_replay();
        }
        assert_eq!(macros.replay_depth(), 0);
    }
}

#[cfg(test)]
mod marks_macros_tests;
