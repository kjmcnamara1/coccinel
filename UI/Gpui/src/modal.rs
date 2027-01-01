/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Fret-compatible modal input engine, keymaps, commands, completions, marks, macros, and search.

#![allow(dead_code)]

pub mod commands;
pub mod completions;
pub mod engine;
pub mod key;
pub mod keymap;
pub mod marks_macros;
pub mod search;

#[allow(unused_imports)]
pub use commands::{
    BrowserCommand, CaretCommand, CommandMeta, CommandParseError, CommandRegistry, FocusDirection, ScrollDirection,
    TabFocusTarget, TabMoveTarget, YankTarget, split_chained_commands, tokenize_command,
};
#[allow(unused_imports)]
pub use completions::{
    BookmarkEntry, CommandHistory, CompletionData, CompletionState, HistoryEntry, OtherWindowTabEntry, QuickmarkEntry,
    SearchEngineEntry, SettingEntry, TabEntry, WindowEntry, complete_tabs, fzf_score, generate_completions,
};
#[allow(unused_imports)]
pub use engine::{HintKeyAction, ModalEngine, ModalOutcome, PromptKeyAction};
#[allow(unused_imports)]
pub use key::{
    KeyCode, KeyModifiers, KeyParseError, FretKey, format_key, format_key_sequence, from_gpui_keystroke, parse_key,
    parse_key_sequence, remap_key, remap_key_with_map,
};
#[allow(unused_imports)]
pub use keymap::{BindingOrigin, KeyBinding, Keymap, LookupResult, glob_matches};
#[allow(unused_imports)]
pub use marks_macros::{
    GlobalMark, LocalMark, MAX_MACRO_RECURSION_DEPTH, MacroError, Macros, MarkError, MarkTarget, Marks,
};
#[allow(unused_imports)]
pub use search::{IgnoreCaseMode, SearchDirection, SearchQuery, SearchState};
