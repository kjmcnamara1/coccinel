/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Pure, GPUI-window-independent modal input state machine driving all 12 Riptide modes.

use std::time::{Duration, Instant};

use gpui::Keystroke;

use crate::contract::{ConfigAccess, KeyhintEntry, Mode};
pub use crate::modal::commands::CaretCommand;
use crate::modal::commands::{BrowserCommand, CommandParseError, CommandRegistry};
use crate::modal::completions::CommandHistory;
use crate::modal::key::{KeyCode, RiptideKey, format_key_sequence, from_gpui_keystroke, remap_key};
use crate::modal::keymap::{Keymap, LookupResult};
use crate::modal::marks_macros::{MacroError, Macros, Marks};
use crate::modal::search::SearchState;

const DEFAULT_PARTIAL_TIMEOUT_MS: i64 = 5000;
const DEFAULT_KEYHINT_DELAY_MS: i64 = 500;

/// Actions emitted while typing inside Hint mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HintKeyAction {
    PushChar(char),
    PopChar,
    FollowActive,
    Cancel,
}

/// Actions emitted while interacting with Prompt or YesNo modes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptKeyAction {
    Accept,
    Cancel,
    Yes,
    No,
    InputChar(char),
    Backspace,
    Delete,
    CursorLeft,
    CursorRight,
    CursorHome,
    CursorEnd,
}

/// Outcome returned from `ModalEngine::handle_key` for the host shell to execute.
#[derive(Clone, Debug, PartialEq)]
pub enum ModalOutcome {
    Run(Vec<BrowserCommand>),
    ForwardToPage,
    Swallow,
    EnterCommand { prefix: String },
    CommandChanged { text: String, cursor: usize },
    CommandSubmit { text: String },
    HintInput(HintKeyAction),
    Caret(CaretCommand),
    Prompt(PromptKeyAction),
    MarkSet(char),
    MarkJump(char),
    MacroStart(char),
    MacroStop(char),
    MacroRun(char),
    ModeChanged { from: Mode, to: Mode },
    Message { text: String },
    Pending,
}

/// Pure modal input engine coordinating keymaps, counts, keyhints, commands, marks, macros, and search.
pub struct ModalEngine {
    mode: Mode,
    keymap: Keymap,
    commands: CommandRegistry,
    marks: Marks,
    macros: Macros,
    search: SearchState,
    command_history: CommandHistory,
    pending_keys: Vec<RiptideKey>,
    pending_since: Option<Instant>,
    count: Option<u32>,
    pending_command_count: Option<u32>,
    cached_keyhints: Vec<KeyhintEntry>,
    command_text: String,
    command_cursor: usize,
    reverse_search_index: Option<usize>,
    reverse_search_query: Option<String>,
    caret_selecting: bool,
    caret_line_mode: bool,
}

impl Default for ModalEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ModalEngine {
    pub fn new() -> Self {
        Self {
            mode: Mode::Normal,
            keymap: Keymap::with_defaults(),
            commands: CommandRegistry::new(),
            marks: Marks::new(),
            macros: Macros::new(),
            search: SearchState::new(),
            command_history: CommandHistory::new(),
            pending_keys: Vec::new(),
            pending_since: None,
            count: None,
            pending_command_count: None,
            cached_keyhints: Vec::new(),
            command_text: String::new(),
            command_cursor: 0,
            reverse_search_index: None,
            reverse_search_query: None,
            caret_selecting: false,
            caret_line_mode: false,
        }
    }

    pub fn handle_key(&mut self, key: RiptideKey, url: &str, config: &dyn ConfigAccess) -> ModalOutcome {
        self.handle_key_at(key, url, config, Instant::now())
    }

    pub fn take_pending_command_count(&mut self) -> Option<u32> {
        self.pending_command_count.take()
    }

    pub fn handle_gpui_keystroke(
        &mut self,
        keystroke: &Keystroke,
        is_shift_held: bool,
        url: &str,
        config: &dyn ConfigAccess,
    ) -> ModalOutcome {
        let Some(key) = from_gpui_keystroke(keystroke, is_shift_held) else {
            return ModalOutcome::Swallow;
        };
        self.handle_key_at(key, url, config, Instant::now())
    }

    pub fn handle_key_at(
        &mut self,
        raw_key: RiptideKey,
        url: &str,
        config: &dyn ConfigAccess,
        now: Instant,
    ) -> ModalOutcome {
        // Apply `bindings.key_mappings` remapping before binding lookup in every mode.
        let key = remap_key(&raw_key, config, url);

        // Pressing `q` in Normal mode stops an active macro recording without recording `q`.
        if self.mode == Mode::Normal
            && self.macros.is_recording()
            && self.macros.replay_depth() == 0
            && self.pending_keys.is_empty()
            && key == RiptideKey::from_char('q')
            && let Some((reg, _)) = self.macros.stop_recording()
        {
            return ModalOutcome::MacroStop(reg);
        }

        if self.macros.is_recording() && self.macros.replay_depth() == 0 && self.mode != Mode::RecordMacro {
            self.macros.record_key(key.clone());
        }

        match self.mode {
            Mode::Normal => self.handle_normal(key, url, config, now),
            Mode::Insert => self.handle_insert(key, url, config, now),
            Mode::Passthrough => self.handle_passthrough(key, url, config),
            Mode::Caret => self.handle_caret(key, url, config, now),
            Mode::Command => self.handle_command(key, url, config),
            Mode::Hint => self.handle_hint(key, url, config),
            Mode::Prompt => self.handle_prompt(key, url, config, false),
            Mode::YesNo => self.handle_prompt(key, url, config, true),
            Mode::SetMark => self.handle_set_mark(key, url, config),
            Mode::JumpMark => self.handle_jump_mark(key, url, config),
            Mode::RecordMacro => self.handle_record_macro(key, url, config),
            Mode::RunMacro => self.handle_run_macro(key, url, config),
        }
    }

    fn match_counts_enabled(config: &dyn ConfigAccess, url: &str) -> bool {
        config
            .get_for_url("input.match_counts", url)
            .or_else(|| config.get("input.match_counts"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
    }

    fn try_accumulate_count(&mut self, key: &RiptideKey, url: &str, config: &dyn ConfigAccess) -> bool {
        if !self.pending_keys.is_empty() || !Self::match_counts_enabled(config, url) {
            return false;
        }
        let Some(ch) = key.as_text_char() else {
            return false;
        };
        if ('1'..='9').contains(&ch) || (ch == '0' && self.count.is_some()) {
            let digit = (ch as u8 - b'0') as u32;
            self.count = Some(self.count.unwrap_or(0).saturating_mul(10).saturating_add(digit));
            true
        } else {
            false
        }
    }

    fn handle_normal(&mut self, key: RiptideKey, url: &str, config: &dyn ConfigAccess, now: Instant) -> ModalOutcome {
        if self.try_accumulate_count(&key, url, config) {
            self.pending_since = Some(now);
            return ModalOutcome::Pending;
        }

        self.pending_keys.push(key.clone());
        match self.keymap.lookup(Mode::Normal, &self.pending_keys, url) {
            LookupResult::Prefix => {
                self.pending_since = Some(now);
                self.refresh_keyhints(now, url, config);
                ModalOutcome::Pending
            }
            LookupResult::Exact(binding) => {
                let command_str = binding.command.clone();
                let count = self.count.take();
                self.clear_pending();
                self.dispatch_bound_command(Mode::Normal, &command_str, count, url, config)
            }
            LookupResult::Unbound => {
                let was_chord = self.pending_keys.len() > 1;
                self.clear_pending();
                self.count = None;
                if was_chord {
                    return ModalOutcome::Swallow;
                }
                let policy = config
                    .get_for_url("input.forward_unbound_keys", url)
                    .or_else(|| config.get("input.forward_unbound_keys"))
                    .and_then(|v| v.as_str().map(str::to_ascii_lowercase))
                    .unwrap_or_else(|| "auto".to_owned());
                match policy.as_str() {
                    "all" => ModalOutcome::ForwardToPage,
                    "none" => ModalOutcome::Swallow,
                    _ => {
                        // Riptide `auto`: forward everything except plain letters and digits.
                        if key.is_special_or_modified() || !key.as_text_char().is_some_and(char::is_alphanumeric) {
                            ModalOutcome::ForwardToPage
                        } else {
                            ModalOutcome::Swallow
                        }
                    }
                }
            }
        }
    }

    fn handle_insert(&mut self, key: RiptideKey, url: &str, config: &dyn ConfigAccess, now: Instant) -> ModalOutcome {
        self.pending_keys.push(key);
        match self.keymap.lookup(Mode::Insert, &self.pending_keys, url) {
            LookupResult::Prefix => {
                self.pending_since = Some(now);
                self.refresh_keyhints(now, url, config);
                ModalOutcome::Pending
            }
            LookupResult::Exact(binding) => {
                let command_str = binding.command.clone();
                self.clear_pending();
                self.dispatch_bound_command(Mode::Insert, &command_str, None, url, config)
            }
            LookupResult::Unbound => {
                self.clear_pending();
                ModalOutcome::ForwardToPage
            }
        }
    }

    fn handle_passthrough(&mut self, key: RiptideKey, url: &str, config: &dyn ConfigAccess) -> ModalOutcome {
        match self.keymap.lookup(Mode::Passthrough, &[key], url) {
            LookupResult::Exact(binding) => {
                let command_str = binding.command.clone();
                self.dispatch_bound_command(Mode::Passthrough, &command_str, None, url, config)
            }
            _ => ModalOutcome::ForwardToPage,
        }
    }

    fn handle_caret(&mut self, key: RiptideKey, url: &str, config: &dyn ConfigAccess, now: Instant) -> ModalOutcome {
        if self.try_accumulate_count(&key, url, config) {
            self.pending_since = Some(now);
            return ModalOutcome::Pending;
        }
        self.pending_keys.push(key);
        match self.keymap.lookup(Mode::Caret, &self.pending_keys, url) {
            LookupResult::Prefix => {
                self.pending_since = Some(now);
                self.refresh_keyhints(now, url, config);
                ModalOutcome::Pending
            }
            LookupResult::Exact(binding) => {
                let command_str = binding.command.clone();
                let count = self.count.take();
                self.clear_pending();
                self.dispatch_bound_command(Mode::Caret, &command_str, count, url, config)
            }
            LookupResult::Unbound => {
                self.clear_pending();
                self.count = None;
                ModalOutcome::Swallow
            }
        }
    }

    fn handle_command(&mut self, key: RiptideKey, url: &str, config: &dyn ConfigAccess) -> ModalOutcome {
        if let LookupResult::Exact(binding) = self.keymap.lookup(Mode::Command, std::slice::from_ref(&key), url) {
            let bound_command = binding.command.clone();
            match bound_command.as_str() {
                "command-accept" => {
                    let text = std::mem::take(&mut self.command_text);
                    self.command_cursor = 0;
                    self.reset_reverse_search();
                    let max_items = CommandHistory::max_items_from_config(config, url);
                    self.command_history.push(text.clone(), max_items);
                    self.mode = Mode::Normal;
                    return ModalOutcome::CommandSubmit { text };
                }
                "mode-leave" => {
                    self.command_text.clear();
                    self.command_cursor = 0;
                    self.reset_reverse_search();
                    self.command_history.reset_navigation();
                    return self.transition_to(Mode::Normal);
                }
                "command-history-prev" => {
                    self.reset_reverse_search();
                    if let Some(entry) = self.command_history.prev(&self.command_text).map(str::to_owned) {
                        self.command_cursor = entry.len();
                        self.command_text = entry.clone();
                        return ModalOutcome::CommandChanged {
                            text: entry,
                            cursor: self.command_cursor,
                        };
                    }
                    return ModalOutcome::Swallow;
                }
                "command-history-next" => {
                    self.reset_reverse_search();
                    if let Some(entry) = self.command_history.next().map(str::to_owned) {
                        self.command_cursor = entry.len();
                        self.command_text = entry.clone();
                        return ModalOutcome::CommandChanged {
                            text: entry,
                            cursor: self.command_cursor,
                        };
                    }
                    return ModalOutcome::Swallow;
                }
                "command-history-search" => {
                    let query = self.reverse_search_query.clone().unwrap_or_else(|| {
                        let q = self
                            .command_text
                            .strip_prefix(':')
                            .or_else(|| self.command_text.strip_prefix('/'))
                            .or_else(|| self.command_text.strip_prefix('?'))
                            .unwrap_or(&self.command_text)
                            .to_owned();
                        self.reverse_search_query = Some(q.clone());
                        q
                    });
                    if let Some((idx, entry)) = self.command_history.reverse_search(&query, self.reverse_search_index) {
                        let entry = entry.to_owned();
                        self.reverse_search_index = Some(idx);
                        self.command_cursor = entry.len();
                        self.command_text = entry.clone();
                        return ModalOutcome::CommandChanged {
                            text: entry,
                            cursor: self.command_cursor,
                        };
                    }
                    return ModalOutcome::Message {
                        text: "No matching history entry".to_owned(),
                    };
                }
                cmd => {
                    return self.dispatch_bound_command(Mode::Command, cmd, None, url, config);
                }
            }
        }

        // Standard UTF-8 safe command-line editing; keep prefix char (`:`, `/`, `?`) at index 0.
        let min_cursor = self.command_text.chars().next().map_or(0, char::len_utf8);
        match key.code {
            KeyCode::BackSpace => {
                if self.command_cursor <= min_cursor && self.command_text.len() <= min_cursor {
                    self.command_text.clear();
                    self.command_cursor = 0;
                    self.reset_reverse_search();
                    self.command_history.reset_navigation();
                    return self.transition_to(Mode::Normal);
                }
                if self.command_cursor > min_cursor {
                    let prev_idx = prev_char_boundary(&self.command_text, self.command_cursor);
                    self.command_text.drain(prev_idx..self.command_cursor);
                    self.command_cursor = prev_idx;
                    self.command_history.reset_navigation();
                    self.reset_reverse_search();
                    return ModalOutcome::CommandChanged {
                        text: self.command_text.clone(),
                        cursor: self.command_cursor,
                    };
                }
                ModalOutcome::Swallow
            }
            KeyCode::Delete => {
                if self.command_cursor < self.command_text.len() {
                    let next_idx = next_char_boundary(&self.command_text, self.command_cursor);
                    self.command_text.drain(self.command_cursor..next_idx);
                    self.command_history.reset_navigation();
                    self.reset_reverse_search();
                    return ModalOutcome::CommandChanged {
                        text: self.command_text.clone(),
                        cursor: self.command_cursor,
                    };
                }
                ModalOutcome::Swallow
            }
            KeyCode::Left => {
                self.command_cursor = prev_char_boundary(&self.command_text, self.command_cursor).max(min_cursor);
                ModalOutcome::CommandChanged {
                    text: self.command_text.clone(),
                    cursor: self.command_cursor,
                }
            }
            KeyCode::Right => {
                self.command_cursor = next_char_boundary(&self.command_text, self.command_cursor);
                ModalOutcome::CommandChanged {
                    text: self.command_text.clone(),
                    cursor: self.command_cursor,
                }
            }
            KeyCode::Home => {
                self.command_cursor = min_cursor;
                ModalOutcome::CommandChanged {
                    text: self.command_text.clone(),
                    cursor: self.command_cursor,
                }
            }
            KeyCode::End => {
                self.command_cursor = self.command_text.len();
                ModalOutcome::CommandChanged {
                    text: self.command_text.clone(),
                    cursor: self.command_cursor,
                }
            }
            _ => {
                if let Some(ch) = key.as_text_char() {
                    let insert_at = self.command_cursor.clamp(0, self.command_text.len());
                    self.command_text.insert(insert_at, ch);
                    self.command_cursor = insert_at + ch.len_utf8();
                    self.command_history.reset_navigation();
                    self.reset_reverse_search();
                    ModalOutcome::CommandChanged {
                        text: self.command_text.clone(),
                        cursor: self.command_cursor,
                    }
                } else {
                    ModalOutcome::Swallow
                }
            }
        }
    }

    fn handle_hint(&mut self, key: RiptideKey, url: &str, _config: &dyn ConfigAccess) -> ModalOutcome {
        if let LookupResult::Exact(binding) = self.keymap.lookup(Mode::Hint, std::slice::from_ref(&key), url) {
            return match binding.command.as_str() {
                "mode-leave" => self.transition_to(Mode::Normal),
                "hint-pop" => ModalOutcome::HintInput(HintKeyAction::PopChar),
                "hint-follow" => ModalOutcome::HintInput(HintKeyAction::FollowActive),
                _ => ModalOutcome::Swallow,
            };
        }
        if let Some(ch) = key.as_text_char() {
            ModalOutcome::HintInput(HintKeyAction::PushChar(ch))
        } else {
            ModalOutcome::Swallow
        }
    }

    fn handle_prompt(
        &mut self,
        key: RiptideKey,
        url: &str,
        _config: &dyn ConfigAccess,
        is_yesno: bool,
    ) -> ModalOutcome {
        let mode = if is_yesno { Mode::YesNo } else { Mode::Prompt };
        if let LookupResult::Exact(binding) = self.keymap.lookup(mode, std::slice::from_ref(&key), url) {
            return match binding.command.as_str() {
                "mode-leave" => self.transition_to(Mode::Normal),
                "prompt-accept yes" => {
                    self.mode = Mode::Normal;
                    ModalOutcome::Prompt(PromptKeyAction::Yes)
                }
                "prompt-accept no" => {
                    self.mode = Mode::Normal;
                    ModalOutcome::Prompt(PromptKeyAction::No)
                }
                "prompt-accept" => {
                    self.mode = Mode::Normal;
                    ModalOutcome::Prompt(PromptKeyAction::Accept)
                }
                _ => ModalOutcome::Swallow,
            };
        }
        if is_yesno {
            return ModalOutcome::Swallow;
        }
        match key.code {
            KeyCode::BackSpace => ModalOutcome::Prompt(PromptKeyAction::Backspace),
            KeyCode::Delete => ModalOutcome::Prompt(PromptKeyAction::Delete),
            KeyCode::Left => ModalOutcome::Prompt(PromptKeyAction::CursorLeft),
            KeyCode::Right => ModalOutcome::Prompt(PromptKeyAction::CursorRight),
            KeyCode::Home => ModalOutcome::Prompt(PromptKeyAction::CursorHome),
            KeyCode::End => ModalOutcome::Prompt(PromptKeyAction::CursorEnd),
            _ => {
                if let Some(ch) = key.as_text_char() {
                    ModalOutcome::Prompt(PromptKeyAction::InputChar(ch))
                } else {
                    ModalOutcome::Swallow
                }
            }
        }
    }

    fn handle_set_mark(&mut self, key: RiptideKey, url: &str, _config: &dyn ConfigAccess) -> ModalOutcome {
        if let LookupResult::Exact(binding) = self.keymap.lookup(Mode::SetMark, std::slice::from_ref(&key), url)
            && binding.command == "mode-leave"
        {
            return self.transition_to(Mode::Normal);
        }
        self.mode = Mode::Normal;
        if let Some(ch) = key.as_text_char()
            && Marks::is_valid_set_register(ch)
        {
            ModalOutcome::MarkSet(ch)
        } else {
            ModalOutcome::Message {
                text: format!("Invalid mark register '{key}'"),
            }
        }
    }

    fn handle_jump_mark(&mut self, key: RiptideKey, url: &str, _config: &dyn ConfigAccess) -> ModalOutcome {
        if let LookupResult::Exact(binding) = self.keymap.lookup(Mode::JumpMark, std::slice::from_ref(&key), url)
            && binding.command == "mode-leave"
        {
            return self.transition_to(Mode::Normal);
        }
        self.mode = Mode::Normal;
        if let Some(ch) = key.as_text_char()
            && Marks::is_valid_jump_register(ch)
        {
            ModalOutcome::MarkJump(ch)
        } else {
            ModalOutcome::Message {
                text: format!("Invalid mark register '{key}'"),
            }
        }
    }

    fn handle_record_macro(&mut self, key: RiptideKey, url: &str, _config: &dyn ConfigAccess) -> ModalOutcome {
        if let LookupResult::Exact(binding) = self.keymap.lookup(Mode::RecordMacro, std::slice::from_ref(&key), url)
            && binding.command == "mode-leave"
        {
            return self.transition_to(Mode::Normal);
        }
        self.mode = Mode::Normal;
        if let Some(ch) = key.as_text_char()
            && self.macros.start_recording(ch).is_ok()
        {
            ModalOutcome::MacroStart(ch)
        } else {
            ModalOutcome::Message {
                text: format!("Invalid macro register '{key}'"),
            }
        }
    }

    fn handle_run_macro(&mut self, key: RiptideKey, url: &str, _config: &dyn ConfigAccess) -> ModalOutcome {
        let count = self.count.take().unwrap_or(1);
        if let LookupResult::Exact(binding) = self.keymap.lookup(Mode::RunMacro, std::slice::from_ref(&key), url)
            && binding.command == "mode-leave"
        {
            return self.transition_to(Mode::Normal);
        }
        self.mode = Mode::Normal;
        if let Some(ch) = key.as_text_char()
            && (Macros::is_valid_register(ch) || ch == '@')
        {
            if count > 1 {
                ModalOutcome::Run(vec![BrowserCommand::MacroRun { register: ch, count }])
            } else {
                ModalOutcome::MacroRun(ch)
            }
        } else {
            ModalOutcome::Message {
                text: format!("Invalid macro register '{key}'"),
            }
        }
    }

    fn dispatch_bound_command(
        &mut self,
        from: Mode,
        command_str: &str,
        count: Option<u32>,
        url: &str,
        config: &dyn ConfigAccess,
    ) -> ModalOutcome {
        let cmds = match self.commands.parse(command_str, count, url, config) {
            Ok(cmds) => cmds,
            Err(err) => {
                return ModalOutcome::Message { text: err.to_string() };
            }
        };

        if cmds.len() == 1 {
            match &cmds[0] {
                BrowserCommand::ModeEnter { mode, line } => {
                    let target = *mode;
                    if target == Mode::Caret {
                        self.caret_selecting = *line;
                        self.caret_line_mode = *line;
                    }
                    if target == Mode::RunMacro {
                        // `3@a` runs the macro three times, so the count waits for the register key.
                        self.count = count;
                    }
                    return self.transition_from(from, target);
                }
                BrowserCommand::ModeLeave => {
                    if from == Mode::Caret {
                        self.caret_selecting = false;
                        self.caret_line_mode = false;
                    }
                    return self.transition_from(from, Mode::Normal);
                }
                BrowserCommand::CmdSetText { text, append_space } => {
                    let mut prefix = text.clone();
                    if *append_space && !prefix.ends_with(' ') {
                        prefix.push(' ');
                    }
                    self.pending_command_count = count;
                    self.command_text = prefix.clone();
                    self.command_cursor = prefix.len();
                    self.command_history.reset_navigation();
                    self.reset_reverse_search();
                    self.mode = Mode::Command;
                    return ModalOutcome::EnterCommand { prefix };
                }
                BrowserCommand::Hint { .. } => {
                    self.mode = Mode::Hint;
                    return ModalOutcome::Run(cmds);
                }
                BrowserCommand::CaretAction(action) => {
                    return match action {
                        CaretCommand::ToggleSelection { line } => {
                            if self.caret_selecting && self.caret_line_mode == *line {
                                self.caret_selecting = false;
                                self.caret_line_mode = false;
                            } else {
                                self.caret_selecting = true;
                                self.caret_line_mode = *line;
                            }
                            ModalOutcome::Caret(action.clone())
                        }
                        CaretCommand::ClearSelectionOrLeave => {
                            if self.caret_selecting {
                                self.caret_selecting = false;
                                self.caret_line_mode = false;
                                ModalOutcome::Caret(CaretCommand::ClearSelectionOrLeave)
                            } else {
                                self.transition_from(from, Mode::Normal)
                            }
                        }
                        other => ModalOutcome::Caret(other.clone()),
                    };
                }
                _ => {}
            }
        }
        ModalOutcome::Run(cmds)
    }

    /// Expires stale pending sequences (`input.partial_timeout`) and refreshes delayed keyhints (`keyhint.delay`).
    /// Returns `true` when pending state or keyhint visibility changed.
    pub fn tick_timeout(&mut self, now: Instant, config: &dyn ConfigAccess, url: &str) -> bool {
        let Some(since) = self.pending_since else {
            return false;
        };
        if self.pending_keys.is_empty() && self.count.is_none() {
            self.pending_since = None;
            return false;
        }
        let elapsed = now.saturating_duration_since(since);
        let timeout_ms = config
            .get_for_url("input.partial_timeout", url)
            .or_else(|| config.get("input.partial_timeout"))
            .and_then(|v| v.as_int())
            .unwrap_or(DEFAULT_PARTIAL_TIMEOUT_MS);
        if timeout_ms > 0 && elapsed >= Duration::from_millis(timeout_ms as u64) {
            self.clear_pending();
            self.count = None;
            return true;
        }
        let before = self.cached_keyhints.clone();
        self.refresh_keyhints(now, url, config);
        self.cached_keyhints != before
    }

    /// Updates cached keyhint continuations if `keyhint.delay` has elapsed for the current prefix.
    pub fn refresh_keyhints(&mut self, now: Instant, url: &str, config: &dyn ConfigAccess) {
        if self.pending_keys.is_empty() {
            self.cached_keyhints.clear();
            return;
        }
        let delay_ms = config
            .get_for_url("keyhint.delay", url)
            .or_else(|| config.get("keyhint.delay"))
            .and_then(|v| v.as_int())
            .unwrap_or(DEFAULT_KEYHINT_DELAY_MS)
            .max(0) as u64;
        let elapsed = self
            .pending_since
            .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        if elapsed < Duration::from_millis(delay_ms) {
            self.cached_keyhints.clear();
            return;
        }
        let blacklist = config
            .get_for_url("keyhint.blacklist", url)
            .or_else(|| config.get("keyhint.blacklist"))
            .and_then(|v| v.as_string_list().map(|items| items.to_vec()))
            .unwrap_or_default();
        self.cached_keyhints = self
            .keymap
            .continuations(self.mode, &self.pending_keys, url, &blacklist);
    }

    /// Replays a recorded macro register through this engine with recursion-depth protection.
    pub fn replay_macro(
        &mut self,
        register: char,
        url: &str,
        config: &dyn ConfigAccess,
    ) -> Result<Vec<ModalOutcome>, MacroError> {
        let (_resolved, keys) = self.macros.begin_replay(register)?;
        let mut outcomes = Vec::new();
        let result = (|| -> Result<(), MacroError> {
            for key in keys {
                let outcome = self.handle_key_at(key, url, config, Instant::now());
                if let ModalOutcome::MacroRun(nested) = outcome {
                    let nested_outcomes = self.replay_macro(nested, url, config)?;
                    outcomes.extend(nested_outcomes);
                } else {
                    outcomes.push(outcome);
                }
            }
            Ok(())
        })();
        self.macros.end_replay();
        result?;
        Ok(outcomes)
    }

    pub fn parse_command_line(
        &self,
        input: &str,
        count: Option<u32>,
        url: &str,
        config: &dyn ConfigAccess,
    ) -> Result<Vec<BrowserCommand>, CommandParseError> {
        self.commands.parse(input, count, url, config)
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn enter_mode(&mut self, mode: Mode) -> ModalOutcome {
        self.clear_pending();
        self.count = None;
        if mode != Mode::Caret {
            self.caret_selecting = false;
            self.caret_line_mode = false;
        }
        self.transition_to(mode)
    }

    pub fn leave_mode(&mut self) -> ModalOutcome {
        self.enter_mode(Mode::Normal)
    }

    pub fn pending_keypress_display(&self) -> String {
        let mut out = String::new();
        if let Some(count) = self.count {
            out.push_str(&count.to_string());
        }
        out.push_str(&format_key_sequence(&self.pending_keys));
        out
    }

    pub fn keyhint_entries(&self) -> &[KeyhintEntry] {
        &self.cached_keyhints
    }

    pub fn is_recording_macro(&self) -> bool {
        self.macros.is_recording()
    }

    pub fn recording_register(&self) -> Option<char> {
        self.macros.recording_register()
    }

    pub fn take_count(&mut self) -> Option<u32> {
        self.count.take()
    }

    pub fn active_command_text(&self) -> &str {
        &self.command_text
    }

    pub fn command_cursor(&self) -> usize {
        self.command_cursor
    }

    pub fn set_command_text(&mut self, text: impl Into<String>, cursor: usize) {
        self.command_text = text.into();
        self.command_cursor = cursor.min(self.command_text.len());
    }

    pub fn command_history(&self) -> &CommandHistory {
        &self.command_history
    }

    pub fn command_history_mut(&mut self) -> &mut CommandHistory {
        &mut self.command_history
    }

    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    pub fn keymap_mut(&mut self) -> &mut Keymap {
        &mut self.keymap
    }

    pub fn commands(&self) -> &CommandRegistry {
        &self.commands
    }

    pub fn commands_mut(&mut self) -> &mut CommandRegistry {
        &mut self.commands
    }

    pub fn marks(&self) -> &Marks {
        &self.marks
    }

    pub fn marks_mut(&mut self) -> &mut Marks {
        &mut self.marks
    }

    pub fn macros(&self) -> &Macros {
        &self.macros
    }

    pub fn macros_mut(&mut self) -> &mut Macros {
        &mut self.macros
    }

    pub fn search(&self) -> &SearchState {
        &self.search
    }

    pub fn search_mut(&mut self) -> &mut SearchState {
        &mut self.search
    }

    fn clear_pending(&mut self) {
        self.pending_keys.clear();
        self.pending_since = None;
        self.cached_keyhints.clear();
    }

    fn reset_reverse_search(&mut self) {
        self.reverse_search_index = None;
        self.reverse_search_query = None;
    }

    fn transition_to(&mut self, to: Mode) -> ModalOutcome {
        let from = self.mode;
        self.mode = to;
        ModalOutcome::ModeChanged { from, to }
    }

    fn transition_from(&mut self, from: Mode, to: Mode) -> ModalOutcome {
        self.mode = to;
        ModalOutcome::ModeChanged { from, to }
    }
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    if idx == 0 {
        return 0;
    }
    let mut i = idx.min(s.len()) - 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    let mut i = idx + 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use crate::contract::{HintGroup, HintTarget, ResolvedTheme, SettingValue};
    use crate::modal::commands::ScrollDirection;
    use crate::modal::key::parse_key;
    use crate::modal::marks_macros::MAX_MACRO_RECURSION_DEPTH;

    use super::*;

    #[derive(Default)]
    struct MockConfig(HashMap<String, SettingValue>);

    impl ConfigAccess for MockConfig {
        fn get(&self, name: &str) -> Option<SettingValue> {
            self.0.get(name).cloned()
        }

        fn get_for_url(&self, name: &str, _url: &str) -> Option<SettingValue> {
            self.get(name)
        }

        fn set(&mut self, name: &str, value: SettingValue, _pattern: Option<&str>) -> anyhow::Result<()> {
            self.0.insert(name.to_owned(), value);
            Ok(())
        }

        fn theme(&self) -> ResolvedTheme {
            ResolvedTheme::default()
        }
    }

    fn key(spec: &str) -> RiptideKey {
        parse_key(spec).unwrap()
    }

    #[test]
    fn counts_multi_key_trie_and_partial_timeout() {
        let mut engine = ModalEngine::new();
        let mut cfg = MockConfig::default();
        cfg.0.insert("input.partial_timeout".to_owned(), SettingValue::Int(200));
        cfg.0.insert("keyhint.delay".to_owned(), SettingValue::Int(50));
        let url = "https://example.com";
        let t0 = Instant::now();

        // 3j
        assert_eq!(engine.handle_key_at(key("3"), url, &cfg, t0), ModalOutcome::Pending);
        assert_eq!(engine.pending_keypress_display(), "3");
        assert_eq!(
            engine.handle_key_at(key("j"), url, &cfg, t0),
            ModalOutcome::Run(vec![BrowserCommand::Scroll {
                direction: ScrollDirection::Down,
                count: 3,
            }])
        );

        // 50G
        assert_eq!(engine.handle_key_at(key("5"), url, &cfg, t0), ModalOutcome::Pending);
        assert_eq!(engine.handle_key_at(key("0"), url, &cfg, t0), ModalOutcome::Pending);
        assert_eq!(engine.pending_keypress_display(), "50");
        assert_eq!(
            engine.handle_key_at(key("G"), url, &cfg, t0),
            ModalOutcome::Run(vec![BrowserCommand::ScrollToPerc {
                perc: 50.0,
                horizontal: false,
            }])
        );

        // Bare 0 scrolls left
        assert_eq!(
            engine.handle_key_at(key("0"), url, &cfg, t0),
            ModalOutcome::Run(vec![BrowserCommand::ScrollToPerc {
                perc: 0.0,
                horizontal: true,
            }])
        );

        // gg
        assert_eq!(engine.handle_key_at(key("g"), url, &cfg, t0), ModalOutcome::Pending);
        assert!(engine.keyhint_entries().is_empty());
        assert!(engine.tick_timeout(t0 + Duration::from_millis(60), &cfg, url));
        assert!(engine.keyhint_entries().iter().any(|e| e.suffix == "g"));
        assert_eq!(
            engine.handle_key_at(key("g"), url, &cfg, t0 + Duration::from_millis(60)),
            ModalOutcome::Run(vec![BrowserCommand::ScrollToPerc {
                perc: 0.0,
                horizontal: false,
            }])
        );

        // Timeout clears pending chain
        assert_eq!(engine.handle_key_at(key("g"), url, &cfg, t0), ModalOutcome::Pending);
        assert!(engine.tick_timeout(t0 + Duration::from_millis(250), &cfg, url));
        assert_eq!(engine.pending_keypress_display(), "");
        assert!(engine.keyhint_entries().is_empty());
    }

    #[test]
    fn forward_unbound_keys_policies() {
        let mut engine = ModalEngine::new();
        let mut cfg = MockConfig::default();
        let url = "https://example.com";

        // auto (default): bare char swallowed, modified/special forwarded
        assert_eq!(engine.handle_key(key("z"), url, &cfg), ModalOutcome::Swallow);
        assert_eq!(
            engine.handle_key(key("<Ctrl-z>"), url, &cfg),
            ModalOutcome::ForwardToPage
        );

        // all
        cfg.0.insert(
            "input.forward_unbound_keys".to_owned(),
            SettingValue::String("all".to_owned()),
        );
        assert_eq!(engine.handle_key(key("z"), url, &cfg), ModalOutcome::ForwardToPage);

        // none
        cfg.0.insert(
            "input.forward_unbound_keys".to_owned(),
            SettingValue::String("none".to_owned()),
        );
        assert_eq!(engine.handle_key(key("<Ctrl-z>"), url, &cfg), ModalOutcome::Swallow);
    }

    #[test]
    fn key_mappings_remap_before_lookup_in_all_modes() {
        let mut engine = ModalEngine::new();
        let mut cfg = MockConfig::default();
        let mut map = BTreeMap::new();
        map.insert("<Ctrl-[>".to_owned(), "<Escape>".to_owned());
        cfg.0
            .insert("bindings.key_mappings".to_owned(), SettingValue::StringMap(map));
        let url = "https://example.com";

        engine.enter_mode(Mode::Insert);
        assert_eq!(
            engine.handle_key(key("<Ctrl-[>"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Insert,
                to: Mode::Normal,
            }
        );

        engine.enter_mode(Mode::Command);
        assert_eq!(
            engine.handle_key(key("<Ctrl-[>"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Command,
                to: Mode::Normal,
            }
        );
    }

    #[test]
    fn all_twelve_mode_transitions_and_passthrough_escape() {
        let mut engine = ModalEngine::new();
        let cfg = MockConfig::default();
        let url = "https://example.com";

        // Insert
        assert_eq!(
            engine.handle_key(key("i"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::Insert,
            }
        );
        assert_eq!(engine.handle_key(key("a"), url, &cfg), ModalOutcome::ForwardToPage);
        assert_eq!(
            engine.handle_key(key("<Escape>"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Insert,
                to: Mode::Normal,
            }
        );

        // Passthrough only exits on Shift-Escape
        assert_eq!(
            engine.handle_key(key("<Ctrl-v>"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::Passthrough,
            }
        );
        assert_eq!(
            engine.handle_key(key("<Escape>"), url, &cfg),
            ModalOutcome::ForwardToPage
        );
        assert_eq!(engine.mode(), Mode::Passthrough);
        assert_eq!(
            engine.handle_key(key("<Shift-Escape>"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Passthrough,
                to: Mode::Normal,
            }
        );

        // Command
        assert_eq!(
            engine.handle_key(key(":"), url, &cfg),
            ModalOutcome::EnterCommand { prefix: ":".to_owned() }
        );
        assert_eq!(
            engine.handle_key(key("q"), url, &cfg),
            ModalOutcome::CommandChanged {
                text: ":q".to_owned(),
                cursor: 2,
            }
        );
        assert_eq!(
            engine.handle_key(key("<Return>"), url, &cfg),
            ModalOutcome::CommandSubmit { text: ":q".to_owned() }
        );
        assert_eq!(engine.mode(), Mode::Normal);

        // Hint
        assert_eq!(
            engine.handle_key(key("f"), url, &cfg),
            ModalOutcome::Run(vec![BrowserCommand::Hint {
                group: HintGroup::All,
                target: HintTarget::Normal,
                rapid: false,
            }])
        );
        assert_eq!(engine.mode(), Mode::Hint);
        assert_eq!(
            engine.handle_key(key("a"), url, &cfg),
            ModalOutcome::HintInput(HintKeyAction::PushChar('a'))
        );
        assert_eq!(
            engine.handle_key(key("<BackSpace>"), url, &cfg),
            ModalOutcome::HintInput(HintKeyAction::PopChar)
        );
        assert_eq!(
            engine.handle_key(key("<Escape>"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Hint,
                to: Mode::Normal,
            }
        );

        // Caret (Escape clears selection first, then leaves mode)
        assert_eq!(
            engine.handle_key(key("v"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::Caret,
            }
        );
        assert_eq!(
            engine.handle_key(key("v"), url, &cfg),
            ModalOutcome::Caret(CaretCommand::ToggleSelection { line: false })
        );
        assert_eq!(
            engine.handle_key(key("<Escape>"), url, &cfg),
            ModalOutcome::Caret(CaretCommand::ClearSelectionOrLeave)
        );
        assert_eq!(engine.mode(), Mode::Caret);
        assert_eq!(
            engine.handle_key(key("<Escape>"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Caret,
                to: Mode::Normal,
            }
        );

        // Prompt & YesNo
        engine.enter_mode(Mode::Prompt);
        assert_eq!(
            engine.handle_key(key("x"), url, &cfg),
            ModalOutcome::Prompt(PromptKeyAction::InputChar('x'))
        );
        assert_eq!(
            engine.handle_key(key("<Return>"), url, &cfg),
            ModalOutcome::Prompt(PromptKeyAction::Accept)
        );
        engine.enter_mode(Mode::YesNo);
        assert_eq!(
            engine.handle_key(key("y"), url, &cfg),
            ModalOutcome::Prompt(PromptKeyAction::Yes)
        );

        // SetMark, JumpMark, RecordMacro, RunMacro
        assert_eq!(
            engine.handle_key(key("`"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::SetMark,
            }
        );
        assert_eq!(engine.handle_key(key("a"), url, &cfg), ModalOutcome::MarkSet('a'));

        assert_eq!(
            engine.handle_key(key("'"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::JumpMark,
            }
        );
        assert_eq!(engine.handle_key(key("'"), url, &cfg), ModalOutcome::MarkJump('\''));

        assert_eq!(
            engine.handle_key(key("q"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::RecordMacro,
            }
        );
        assert_eq!(engine.handle_key(key("a"), url, &cfg), ModalOutcome::MacroStart('a'));
        assert!(engine.is_recording_macro());
        assert_eq!(
            engine.handle_key(key("j"), url, &cfg),
            ModalOutcome::Run(vec![BrowserCommand::Scroll {
                direction: ScrollDirection::Down,
                count: 1,
            }])
        );
        assert_eq!(engine.handle_key(key("q"), url, &cfg), ModalOutcome::MacroStop('a'));
        assert!(!engine.is_recording_macro());

        assert_eq!(
            engine.handle_key(key("@"), url, &cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::RunMacro,
            }
        );
        assert_eq!(engine.handle_key(key("a"), url, &cfg), ModalOutcome::MacroRun('a'));
    }

    #[test]
    fn replay_macro_enforces_recursion_limit() {
        let mut engine = ModalEngine::new();
        let cfg = MockConfig::default();
        let url = "https://example.com";

        engine.handle_key(key("q"), url, &cfg);
        engine.handle_key(key("a"), url, &cfg);
        engine.handle_key(key("@"), url, &cfg);
        engine.handle_key(key("a"), url, &cfg);
        engine.handle_key(key("q"), url, &cfg);

        assert_eq!(
            engine.replay_macro('a', url, &cfg),
            Err(MacroError::RecursionLimitExceeded {
                max: MAX_MACRO_RECURSION_DEPTH
            })
        );
        assert_eq!(engine.macros().replay_depth(), 0);
    }
}

#[cfg(test)]
mod engine_tests;
