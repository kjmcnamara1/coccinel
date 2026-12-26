/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Riptide modal engine coverage: every mode, every transition, counts, timeouts, keyhints, command line
//! editing and history, marks, macros, URL-scoped bindings, and key remapping.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use super::*;
use crate::contract::{HintGroup, HintTarget, ResolvedTheme, SettingValue};
use crate::modal::commands::ScrollDirection;
use crate::modal::key::parse_key;
use crate::modal::keymap::{BindingOrigin, glob_matches};

const URL: &str = "https://example.com/page";

/// Config mock with global values and glob-scoped per-URL overrides (last matching pattern wins).
#[derive(Default)]
struct Cfg {
    global: HashMap<String, SettingValue>,
    scoped: Vec<(String, String, SettingValue)>,
}

impl Cfg {
    fn with(mut self, name: &str, value: SettingValue) -> Self {
        self.global.insert(name.to_owned(), value);
        self
    }

    fn with_for(mut self, pattern: &str, name: &str, value: SettingValue) -> Self {
        self.scoped.push((pattern.to_owned(), name.to_owned(), value));
        self
    }
}

impl ConfigAccess for Cfg {
    fn get(&self, name: &str) -> Option<SettingValue> {
        self.global.get(name).cloned()
    }

    fn get_for_url(&self, name: &str, url: &str) -> Option<SettingValue> {
        self.scoped
            .iter()
            .rev()
            .find(|(pattern, setting, _)| setting == name && glob_matches(pattern, url))
            .map(|(_, _, value)| value.clone())
            .or_else(|| self.get(name))
    }

    fn set(&mut self, name: &str, value: SettingValue, _pattern: Option<&str>) -> anyhow::Result<()> {
        self.global.insert(name.to_owned(), value);
        Ok(())
    }

    fn theme(&self) -> ResolvedTheme {
        ResolvedTheme::default()
    }
}

fn key(spec: &str) -> RiptideKey {
    parse_key(spec).unwrap_or_else(|e| panic!("bad key {spec}: {e}"))
}

fn press(engine: &mut ModalEngine, spec: &str, cfg: &Cfg) -> ModalOutcome {
    engine.handle_key(key(spec), URL, cfg)
}

/// Presses each key of a Riptide key sequence and returns every outcome.
fn type_seq(engine: &mut ModalEngine, seq: &str, cfg: &Cfg) -> Vec<ModalOutcome> {
    parse_key_sequence(seq)
        .unwrap()
        .into_iter()
        .map(|k| engine.handle_key(k, URL, cfg))
        .collect()
}

fn changed(from: Mode, to: Mode) -> ModalOutcome {
    ModalOutcome::ModeChanged { from, to }
}

fn scroll(direction: ScrollDirection, count: u32) -> ModalOutcome {
    ModalOutcome::Run(vec![BrowserCommand::Scroll { direction, count }])
}

use crate::modal::key::parse_key_sequence;

// Modes and transitions

#[test]
fn engine_starts_in_normal_mode_with_no_pending_state() {
    let engine = ModalEngine::new();
    assert_eq!(engine.mode(), Mode::Normal);
    assert_eq!(engine.pending_keypress_display(), "");
    assert!(engine.keyhint_entries().is_empty());
    assert!(!engine.is_recording_macro());
    assert_eq!(ModalEngine::default().mode(), Mode::Normal);
}

#[test]
fn enter_mode_reaches_all_twelve_modes_and_leave_mode_returns_to_normal() {
    for mode in Mode::ALL {
        let mut engine = ModalEngine::new();
        let outcome = engine.enter_mode(mode);
        assert_eq!(outcome, changed(Mode::Normal, mode), "enter {mode:?}");
        assert_eq!(engine.mode(), mode);
        assert_eq!(engine.leave_mode(), changed(mode, Mode::Normal), "leave {mode:?}");
        assert_eq!(engine.mode(), Mode::Normal);
    }
}

#[test]
fn escape_returns_to_normal_from_every_mode_except_passthrough() {
    let cfg = Cfg::default();
    for mode in Mode::ALL {
        if matches!(mode, Mode::Normal | Mode::Passthrough) {
            continue;
        }
        let mut engine = ModalEngine::new();
        engine.enter_mode(mode);
        let outcome = press(&mut engine, "<Escape>", &cfg);
        assert_eq!(engine.mode(), Mode::Normal, "escape from {mode:?} gave {outcome:?}");
        assert_eq!(outcome, changed(mode, Mode::Normal), "escape from {mode:?}");
    }
}

#[test]
fn normal_mode_keys_enter_each_mode() {
    let cfg = Cfg::default();
    let cases: [(&str, Mode); 8] = [
        ("i", Mode::Insert),
        ("<Ctrl-v>", Mode::Passthrough),
        ("v", Mode::Caret),
        ("V", Mode::Caret),
        ("`", Mode::SetMark),
        ("'", Mode::JumpMark),
        ("q", Mode::RecordMacro),
        ("@", Mode::RunMacro),
    ];
    for (spec, mode) in cases {
        let mut engine = ModalEngine::new();
        assert_eq!(
            press(&mut engine, spec, &cfg),
            changed(Mode::Normal, mode),
            "key {spec}"
        );
        assert_eq!(engine.mode(), mode);
    }
}

#[test]
fn command_entry_keys_set_the_prefix_and_enter_command_mode() {
    let cfg = Cfg::default();
    for (spec, prefix) in [
        (":", ":"),
        ("/", "/"),
        ("?", "?"),
        ("o", ":open "),
        ("O", ":open -t "),
        ("T", ":tab-select "),
        ("b", ":quickmark-load "),
        ("B", ":quickmark-load -t "),
        ("gb", ":bookmark-load "),
        ("gB", ":bookmark-load -t "),
    ] {
        let mut engine = ModalEngine::new();
        let outcomes = type_seq(&mut engine, spec, &cfg);
        assert_eq!(
            outcomes.last().unwrap(),
            &ModalOutcome::EnterCommand {
                prefix: prefix.to_owned()
            },
            "key {spec}"
        );
        assert_eq!(engine.mode(), Mode::Command);
        assert_eq!(engine.active_command_text(), prefix);
        assert_eq!(engine.command_cursor(), prefix.len());
    }
}

#[test]
fn hint_keys_enter_hint_mode_and_emit_the_hint_command() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert_eq!(
        press(&mut engine, "f", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::Hint {
            group: HintGroup::All,
            target: HintTarget::Normal,
            rapid: false,
        }])
    );
    assert_eq!(engine.mode(), Mode::Hint);

    let mut engine = ModalEngine::new();
    assert_eq!(
        press(&mut engine, "F", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::Hint {
            group: HintGroup::All,
            target: HintTarget::Tab,
            rapid: false,
        }])
    );
    assert_eq!(engine.mode(), Mode::Hint);

    let mut engine = ModalEngine::new();
    assert_eq!(press(&mut engine, ";", &cfg), ModalOutcome::Pending);
    assert!(matches!(
        press(&mut engine, "y", &cfg),
        ModalOutcome::Run(ref cmds) if matches!(cmds.as_slice(), [BrowserCommand::Hint { .. }])
    ));
    assert_eq!(engine.mode(), Mode::Hint);
}

#[test]
fn insert_mode_forwards_text_and_unbound_keys_to_the_page() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    engine.enter_mode(Mode::Insert);
    for spec in [
        "a",
        "j",
        ":",
        "<Space>",
        "<Return>",
        "<Ctrl-a>",
        "<BackSpace>",
        "<Tab>",
        "1",
    ] {
        assert_eq!(
            press(&mut engine, spec, &cfg),
            ModalOutcome::ForwardToPage,
            "key {spec}"
        );
        assert_eq!(engine.mode(), Mode::Insert);
    }
    assert_eq!(
        press(&mut engine, "<Ctrl-e>", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::OpenEditor])
    );
    assert_eq!(engine.mode(), Mode::Insert);
    assert_eq!(
        press(&mut engine, "<Escape>", &cfg),
        changed(Mode::Insert, Mode::Normal)
    );
}

#[test]
fn passthrough_forwards_everything_including_plain_escape_and_leaves_on_shift_escape() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert_eq!(
        press(&mut engine, "<Ctrl-v>", &cfg),
        changed(Mode::Normal, Mode::Passthrough)
    );
    for spec in ["<Escape>", "j", ":", "i", "<Ctrl-v>", "<Ctrl-w>", "q", "@", "<F1>", "3"] {
        assert_eq!(
            press(&mut engine, spec, &cfg),
            ModalOutcome::ForwardToPage,
            "key {spec}"
        );
        assert_eq!(engine.mode(), Mode::Passthrough, "key {spec}");
    }
    assert_eq!(
        press(&mut engine, "<Shift-Escape>", &cfg),
        changed(Mode::Passthrough, Mode::Normal)
    );
}

#[test]
fn passthrough_has_no_multi_key_prefix_state() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    engine
        .keymap_mut()
        .bind(
            Mode::Passthrough,
            "<Ctrl-x>j",
            "zoom-in",
            None,
            None,
            BindingOrigin::Config,
        )
        .unwrap();
    engine.enter_mode(Mode::Passthrough);
    // Passthrough only resolves single keys; a prefix is forwarded, not held.
    assert_eq!(press(&mut engine, "<Ctrl-x>", &cfg), ModalOutcome::ForwardToPage);
    assert_eq!(press(&mut engine, "j", &cfg), ModalOutcome::ForwardToPage);
}

#[test]
fn caret_mode_motions_selection_and_escape_order() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "v", &cfg);
    let motions: [(&str, CaretCommand); 13] = [
        ("h", CaretCommand::MoveLeft { count: 1 }),
        ("j", CaretCommand::MoveDown { count: 1 }),
        ("k", CaretCommand::MoveUp { count: 1 }),
        ("l", CaretCommand::MoveRight { count: 1 }),
        ("w", CaretCommand::MoveWordNext { count: 1 }),
        ("b", CaretCommand::MoveWordPrev { count: 1 }),
        ("e", CaretCommand::MoveWordEnd { count: 1 }),
        ("0", CaretCommand::MoveLineStart),
        ("$", CaretCommand::MoveLineEnd),
        ("gg", CaretCommand::MoveDocStart),
        ("G", CaretCommand::MoveDocEnd),
        ("y", CaretCommand::YankSelection),
        ("V", CaretCommand::ToggleSelection { line: true }),
    ];
    for (seq, expected) in motions {
        let outcomes = type_seq(&mut engine, seq, &cfg);
        assert_eq!(outcomes.last().unwrap(), &ModalOutcome::Caret(expected), "caret {seq}");
        assert_eq!(engine.mode(), Mode::Caret);
    }
    // A selection is active (from `V`): first Escape clears it, second leaves.
    assert_eq!(
        press(&mut engine, "<Escape>", &cfg),
        ModalOutcome::Caret(CaretCommand::ClearSelectionOrLeave)
    );
    assert_eq!(press(&mut engine, "<Escape>", &cfg), changed(Mode::Caret, Mode::Normal));
}

#[test]
fn caret_counts_multiply_motions() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "v", &cfg);
    assert_eq!(press(&mut engine, "4", &cfg), ModalOutcome::Pending);
    assert_eq!(engine.pending_keypress_display(), "4");
    assert_eq!(
        press(&mut engine, "w", &cfg),
        ModalOutcome::Caret(CaretCommand::MoveWordNext { count: 4 })
    );
    // `0` after a count is a digit; without a count it is a motion.
    type_seq(&mut engine, "1", &cfg);
    assert_eq!(press(&mut engine, "0", &cfg), ModalOutcome::Pending);
    assert_eq!(
        press(&mut engine, "j", &cfg),
        ModalOutcome::Caret(CaretCommand::MoveDown { count: 10 })
    );
}

#[test]
fn line_caret_mode_starts_with_line_selection() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "V", &cfg);
    // `V` entered with a line selection, so the first Escape clears it.
    assert_eq!(
        press(&mut engine, "<Escape>", &cfg),
        ModalOutcome::Caret(CaretCommand::ClearSelectionOrLeave)
    );
    assert_eq!(engine.mode(), Mode::Caret);
    // Toggling `v` twice leaves no selection, so Escape leaves.
    press(&mut engine, "v", &cfg);
    press(&mut engine, "v", &cfg);
    assert_eq!(press(&mut engine, "<Escape>", &cfg), changed(Mode::Caret, Mode::Normal));
}

#[test]
fn caret_unbound_keys_are_swallowed_and_return_follows_link() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "v", &cfg);
    assert_eq!(press(&mut engine, "z", &cfg), ModalOutcome::Swallow);
    assert_eq!(
        press(&mut engine, "<Return>", &cfg),
        ModalOutcome::Caret(CaretCommand::FollowLink)
    );
    assert_eq!(engine.mode(), Mode::Caret);
}

#[test]
fn entering_another_mode_clears_caret_selection() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "V", &cfg);
    engine.enter_mode(Mode::Normal);
    engine.enter_mode(Mode::Caret);
    assert_eq!(press(&mut engine, "<Escape>", &cfg), changed(Mode::Caret, Mode::Normal));
}

#[test]
fn hint_mode_keys_filter_pop_follow_and_cancel() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "f", &cfg);
    assert_eq!(
        press(&mut engine, "a", &cfg),
        ModalOutcome::HintInput(HintKeyAction::PushChar('a'))
    );
    // Normal-mode bindings do not apply inside hint mode.
    assert_eq!(
        press(&mut engine, "j", &cfg),
        ModalOutcome::HintInput(HintKeyAction::PushChar('j'))
    );
    assert_eq!(
        press(&mut engine, "<Space>", &cfg),
        ModalOutcome::HintInput(HintKeyAction::PushChar(' '))
    );
    assert_eq!(
        press(&mut engine, "<BackSpace>", &cfg),
        ModalOutcome::HintInput(HintKeyAction::PopChar)
    );
    assert_eq!(
        press(&mut engine, "<Return>", &cfg),
        ModalOutcome::HintInput(HintKeyAction::FollowActive)
    );
    assert_eq!(press(&mut engine, "<Ctrl-a>", &cfg), ModalOutcome::Swallow);
    assert_eq!(press(&mut engine, "<F2>", &cfg), ModalOutcome::Swallow);
    assert_eq!(engine.mode(), Mode::Hint);
    assert_eq!(press(&mut engine, "<Escape>", &cfg), changed(Mode::Hint, Mode::Normal));
}

#[test]
fn prompt_mode_edits_text_and_accepts_or_cancels() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    engine.enter_mode(Mode::Prompt);
    let cases = [
        ("x", PromptKeyAction::InputChar('x')),
        ("Y", PromptKeyAction::InputChar('Y')),
        ("<Space>", PromptKeyAction::InputChar(' ')),
        ("<BackSpace>", PromptKeyAction::Backspace),
        ("<Delete>", PromptKeyAction::Delete),
        ("<Left>", PromptKeyAction::CursorLeft),
        ("<Right>", PromptKeyAction::CursorRight),
        ("<Home>", PromptKeyAction::CursorHome),
        ("<End>", PromptKeyAction::CursorEnd),
    ];
    for (spec, action) in cases {
        assert_eq!(
            press(&mut engine, spec, &cfg),
            ModalOutcome::Prompt(action),
            "key {spec}"
        );
        assert_eq!(engine.mode(), Mode::Prompt);
    }
    assert_eq!(press(&mut engine, "<Ctrl-z>", &cfg), ModalOutcome::Swallow);
    assert_eq!(
        press(&mut engine, "<Return>", &cfg),
        ModalOutcome::Prompt(PromptKeyAction::Accept)
    );
    assert_eq!(engine.mode(), Mode::Normal);

    engine.enter_mode(Mode::Prompt);
    assert_eq!(
        press(&mut engine, "<Escape>", &cfg),
        changed(Mode::Prompt, Mode::Normal)
    );
}

#[test]
fn yesno_mode_answers_and_ignores_other_keys() {
    let cfg = Cfg::default();
    for (spec, action) in [
        ("y", PromptKeyAction::Yes),
        ("n", PromptKeyAction::No),
        ("<Return>", PromptKeyAction::Accept),
    ] {
        let mut engine = ModalEngine::new();
        engine.enter_mode(Mode::YesNo);
        assert_eq!(press(&mut engine, "x", &cfg), ModalOutcome::Swallow);
        assert_eq!(press(&mut engine, "<BackSpace>", &cfg), ModalOutcome::Swallow);
        assert_eq!(engine.mode(), Mode::YesNo);
        assert_eq!(
            press(&mut engine, spec, &cfg),
            ModalOutcome::Prompt(action),
            "key {spec}"
        );
        assert_eq!(engine.mode(), Mode::Normal);
    }
}

// Normal mode lookups, unbound keys, chords

#[test]
fn normal_mode_default_bindings_run_their_commands() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Down, 1));
    assert_eq!(press(&mut engine, "k", &cfg), scroll(ScrollDirection::Up, 1));
    assert_eq!(press(&mut engine, "h", &cfg), scroll(ScrollDirection::Left, 1));
    assert_eq!(press(&mut engine, "l", &cfg), scroll(ScrollDirection::Right, 1));
    assert_eq!(
        press(&mut engine, "H", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::Back { count: 1 }])
    );
    assert_eq!(
        press(&mut engine, "L", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::Forward { count: 1 }])
    );
    assert_eq!(
        press(&mut engine, "r", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::Reload { force: false }])
    );
    assert_eq!(
        press(&mut engine, "R", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::Reload { force: true }])
    );
    assert_eq!(
        press(&mut engine, "n", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::SearchNext { count: 1 }])
    );
    assert_eq!(
        press(&mut engine, "N", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::SearchPrev { count: 1 }])
    );
    assert_eq!(
        press(&mut engine, "+", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::ZoomIn { count: 1 }])
    );
    assert_eq!(
        press(&mut engine, "-", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::ZoomOut { count: 1 }])
    );
    assert_eq!(
        type_seq(&mut engine, "gg", &cfg),
        vec![
            ModalOutcome::Pending,
            ModalOutcome::Run(vec![BrowserCommand::ScrollToPerc {
                perc: 0.0,
                horizontal: false,
            }])
        ]
    );
    assert_eq!(
        press(&mut engine, "0", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::ScrollToPerc {
            perc: 0.0,
            horizontal: true,
        }])
    );
    assert_eq!(
        press(&mut engine, "$", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::ScrollToPerc {
            perc: 100.0,
            horizontal: true,
        }])
    );
    assert_eq!(engine.mode(), Mode::Normal);
}

#[test]
fn normal_mode_bindings_with_modifiers_and_special_keys_resolve() {
    let cfg = Cfg::default();
    for spec in [
        "<Ctrl-d>",
        "<Ctrl-u>",
        "<Ctrl-f>",
        "<Ctrl-b>",
        "<Ctrl-w>",
        "<Ctrl-p>",
        "<Ctrl-PgDown>",
        "<Ctrl-PgUp>",
        "<Ctrl-^>",
        "<Ctrl-h>",
        "<Ctrl-j>",
        "<Ctrl-k>",
        "<Ctrl-l>",
        "<Alt-1>",
        "<Alt-8>",
        "<F1>",
    ] {
        let mut engine = ModalEngine::new();
        let outcome = press(&mut engine, spec, &cfg);
        assert!(
            matches!(outcome, ModalOutcome::Run(ref cmds) if cmds.len() == 1),
            "key {spec} gave {outcome:?}"
        );
    }
}

#[test]
fn unbound_chord_continuation_is_swallowed_and_resets() {
    let cfg = Cfg::default().with("input.forward_unbound_keys", SettingValue::String("all".to_owned()));
    let mut engine = ModalEngine::new();
    assert_eq!(press(&mut engine, "g", &cfg), ModalOutcome::Pending);
    assert_eq!(engine.pending_keypress_display(), "g");
    // Even with `all`, a broken chain is not forwarded to the page.
    assert_eq!(press(&mut engine, "<Ctrl-z>", &cfg), ModalOutcome::Swallow);
    assert_eq!(engine.pending_keypress_display(), "");
    // The next key starts a fresh lookup.
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Down, 1));
}

#[test]
fn forward_unbound_keys_auto_forwards_special_and_modified_keys() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    for spec in ["<Ctrl-z>", "<Alt-z>", "<Meta-z>", "<Insert>", "<F12>", "<Ctrl-Shift-z>"] {
        assert_eq!(
            press(&mut engine, spec, &cfg),
            ModalOutcome::ForwardToPage,
            "key {spec}"
        );
    }
    // Plain letters and digits (Riptide: all except plain letters and digits) are swallowed.
    let cfg = cfg.with("input.match_counts", SettingValue::Bool(false));
    for spec in ["z", "X", "7", "Q"] {
        assert_eq!(press(&mut engine, spec, &cfg), ModalOutcome::Swallow, "key {spec}");
    }
}

#[test]
fn forward_unbound_keys_auto_forwards_unbound_plain_symbols() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    for spec in [",", "!", "#", "<Space>", "%", "&", "*", "|", "~"] {
        assert_eq!(
            press(&mut engine, spec, &cfg),
            ModalOutcome::ForwardToPage,
            "key {spec}"
        );
    }
}

#[test]
fn forward_unbound_keys_policy_is_case_insensitive_and_unknown_means_auto() {
    let mut engine = ModalEngine::new();
    let all = Cfg::default().with("input.forward_unbound_keys", SettingValue::String("ALL".to_owned()));
    assert_eq!(press(&mut engine, "z", &all), ModalOutcome::ForwardToPage);
    let none = Cfg::default().with("input.forward_unbound_keys", SettingValue::String("None".to_owned()));
    assert_eq!(press(&mut engine, "<F12>", &none), ModalOutcome::Swallow);
    let bogus = Cfg::default().with("input.forward_unbound_keys", SettingValue::String("bogus".to_owned()));
    assert_eq!(press(&mut engine, "z", &bogus), ModalOutcome::Swallow);
    assert_eq!(press(&mut engine, "<F12>", &bogus), ModalOutcome::ForwardToPage);
}

#[test]
fn forward_unbound_keys_honors_url_scoped_override() {
    let cfg = Cfg::default().with_for(
        "*://game.example/*",
        "input.forward_unbound_keys",
        SettingValue::String("all".to_owned()),
    );
    let mut engine = ModalEngine::new();
    assert_eq!(
        engine.handle_key(key("z"), "https://game.example/play", &cfg),
        ModalOutcome::ForwardToPage
    );
    assert_eq!(engine.handle_key(key("z"), URL, &cfg), ModalOutcome::Swallow);
}

#[test]
fn bound_keys_are_never_forwarded_even_with_forward_all() {
    let cfg = Cfg::default().with("input.forward_unbound_keys", SettingValue::String("all".to_owned()));
    let mut engine = ModalEngine::new();
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Down, 1));
}

// Counts

#[test]
fn counts_accumulate_display_and_apply_to_the_command() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert_eq!(type_seq(&mut engine, "12", &cfg), vec![ModalOutcome::Pending; 2]);
    assert_eq!(engine.pending_keypress_display(), "12");
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Down, 12));
    assert_eq!(engine.pending_keypress_display(), "");
    // Count is consumed: next command has count 1.
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Down, 1));
}

#[test]
fn zero_is_a_binding_unless_it_continues_a_count() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert!(matches!(press(&mut engine, "0", &cfg), ModalOutcome::Run(_)));
    assert_eq!(type_seq(&mut engine, "10", &cfg), vec![ModalOutcome::Pending; 2]);
    assert_eq!(press(&mut engine, "k", &cfg), scroll(ScrollDirection::Up, 10));
}

#[test]
fn count_is_kept_across_a_multi_key_chain() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "3g", &cfg);
    assert_eq!(engine.pending_keypress_display(), "3g");
    // Digits inside a chain are keys, not counts.
    assert_eq!(
        press(&mut engine, "0", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::TabFocus {
            target: crate::modal::commands::TabFocusTarget::Index(1),
        }])
    );
}

#[test]
fn count_is_dropped_by_an_unbound_key() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "5", &cfg);
    assert_eq!(press(&mut engine, "z", &cfg), ModalOutcome::Swallow);
    assert_eq!(engine.pending_keypress_display(), "");
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Down, 1));
}

#[test]
fn huge_counts_saturate_instead_of_overflowing() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "99999999999999", &cfg);
    assert_eq!(engine.take_count(), Some(u32::MAX));
    assert_eq!(engine.take_count(), None);
}

#[test]
fn match_counts_false_makes_digits_ordinary_keys() {
    let cfg = Cfg::default().with("input.match_counts", SettingValue::Bool(false));
    let mut engine = ModalEngine::new();
    engine
        .keymap_mut()
        .bind(Mode::Normal, "5", "zoom-in", None, None, BindingOrigin::Config)
        .unwrap();
    assert_eq!(
        press(&mut engine, "5", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::ZoomIn { count: 1 }])
    );
    assert_eq!(press(&mut engine, "3", &cfg), ModalOutcome::Swallow);
    assert_eq!(engine.pending_keypress_display(), "");
}

#[test]
fn match_counts_honors_url_scoped_override() {
    let cfg = Cfg::default().with_for("*://nocount.example/*", "input.match_counts", SettingValue::Bool(false));
    let mut engine = ModalEngine::new();
    assert_eq!(
        engine.handle_key(key("3"), "https://nocount.example/", &cfg),
        ModalOutcome::Swallow
    );
    assert_eq!(engine.handle_key(key("3"), URL, &cfg), ModalOutcome::Pending);
}

#[test]
fn enter_mode_clears_pending_count_and_keys() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "4g", &cfg);
    engine.enter_mode(Mode::Insert);
    engine.enter_mode(Mode::Normal);
    assert_eq!(engine.pending_keypress_display(), "");
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Down, 1));
}

// Timeouts and keyhints

#[test]
fn partial_timeout_expires_pending_chain_and_count() {
    let cfg = Cfg::default().with("input.partial_timeout", SettingValue::Int(100));
    let mut engine = ModalEngine::new();
    let t0 = Instant::now();
    engine.handle_key_at(key("2"), URL, &cfg, t0);
    engine.handle_key_at(key("g"), URL, &cfg, t0);
    assert!(!engine.tick_timeout(t0 + Duration::from_millis(99), &cfg, URL));
    assert_eq!(engine.pending_keypress_display(), "2g");
    assert!(engine.tick_timeout(t0 + Duration::from_millis(100), &cfg, URL));
    assert_eq!(engine.pending_keypress_display(), "");
    // After expiry, `g` starts over and `j` is a fresh command with no count.
    assert_eq!(
        engine.handle_key_at(key("j"), URL, &cfg, t0 + Duration::from_millis(101)),
        scroll(ScrollDirection::Down, 1)
    );
    // Nothing pending: ticking reports no change.
    assert!(!engine.tick_timeout(t0 + Duration::from_secs(60), &cfg, URL));
}

#[test]
fn partial_timeout_zero_waits_forever() {
    let cfg = Cfg::default().with("input.partial_timeout", SettingValue::Int(0));
    let mut engine = ModalEngine::new();
    let t0 = Instant::now();
    engine.handle_key_at(key("g"), URL, &cfg, t0);
    // A tick may only refresh keyhints (delay elapsed); it never clears the chain.
    engine.tick_timeout(t0 + Duration::from_secs(3600), &cfg, URL);
    assert_eq!(engine.pending_keypress_display(), "g");
    assert_eq!(
        engine
            .handle_key_at(key("g"), URL, &cfg, t0 + Duration::from_secs(3600))
            .clone(),
        ModalOutcome::Run(vec![BrowserCommand::ScrollToPerc {
            perc: 0.0,
            horizontal: false,
        }])
    );
}

#[test]
fn partial_timeout_resets_with_each_key_in_the_chain() {
    let cfg = Cfg::default().with("input.partial_timeout", SettingValue::Int(100));
    let mut engine = ModalEngine::new();
    let t0 = Instant::now();
    engine.handle_key_at(key("1"), URL, &cfg, t0);
    engine.handle_key_at(key("s"), URL, &cfg, t0 + Duration::from_millis(80));
    assert!(!engine.tick_timeout(t0 + Duration::from_millis(150), &cfg, URL));
    assert_eq!(engine.pending_keypress_display(), "1s");
}

#[test]
fn keyhints_appear_after_delay_and_list_continuations() {
    let cfg = Cfg::default()
        .with("keyhint.delay", SettingValue::Int(200))
        .with("input.partial_timeout", SettingValue::Int(0));
    let mut engine = ModalEngine::new();
    let t0 = Instant::now();
    assert_eq!(engine.handle_key_at(key("y"), URL, &cfg, t0), ModalOutcome::Pending);
    assert!(engine.keyhint_entries().is_empty());
    assert!(!engine.tick_timeout(t0 + Duration::from_millis(199), &cfg, URL));
    assert!(engine.tick_timeout(t0 + Duration::from_millis(200), &cfg, URL));
    let suffixes: Vec<&str> = engine.keyhint_entries().iter().map(|e| e.suffix.as_str()).collect();
    assert_eq!(suffixes, vec!["d", "m", "s", "t", "y"]);
    let yy = engine.keyhint_entries().iter().find(|e| e.suffix == "y").unwrap();
    assert_eq!(yy.desc, "Yank URL");
    // Unchanged on the next tick.
    assert!(!engine.tick_timeout(t0 + Duration::from_millis(300), &cfg, URL));
    // Completing the chain hides them.
    engine.handle_key_at(key("y"), URL, &cfg, t0 + Duration::from_millis(301));
    assert!(engine.keyhint_entries().is_empty());
}

#[test]
fn keyhint_delay_zero_shows_hints_immediately() {
    let cfg = Cfg::default().with("keyhint.delay", SettingValue::Int(0));
    let mut engine = ModalEngine::new();
    press(&mut engine, "s", &cfg);
    assert!(engine.keyhint_entries().iter().any(|e| e.suffix == "v"));
}

#[test]
fn keyhint_blacklist_globs_hide_matching_chains() {
    let cfg = Cfg::default()
        .with("keyhint.delay", SettingValue::Int(0))
        .with("keyhint.blacklist", SettingValue::StringList(vec!["g*".to_owned()]));
    let mut engine = ModalEngine::new();
    press(&mut engine, "g", &cfg);
    assert_eq!(engine.mode(), Mode::Normal);
    assert!(engine.keyhint_entries().is_empty(), "{:?}", engine.keyhint_entries());

    let cfg = Cfg::default()
        .with("keyhint.delay", SettingValue::Int(0))
        .with("keyhint.blacklist", SettingValue::StringList(vec!["yy".to_owned()]));
    let mut engine = ModalEngine::new();
    press(&mut engine, "y", &cfg);
    let suffixes: Vec<&str> = engine.keyhint_entries().iter().map(|e| e.suffix.as_str()).collect();
    assert!(!suffixes.contains(&"y"));
    assert!(suffixes.contains(&"t"));
}

#[test]
fn keyhints_use_url_scoped_bindings() {
    let cfg = Cfg::default().with("keyhint.delay", SettingValue::Int(0));
    let mut engine = ModalEngine::new();
    engine
        .keymap_mut()
        .bind(
            Mode::Normal,
            "yz",
            "zoom-in",
            Some("Site zoom".to_owned()),
            Some("*://site.example/*".to_owned()),
            BindingOrigin::Lua,
        )
        .unwrap();
    engine.handle_key(key("y"), "https://site.example/a", &cfg);
    assert!(
        engine
            .keyhint_entries()
            .iter()
            .any(|e| e.suffix == "z" && e.desc == "Site zoom")
    );
    engine.enter_mode(Mode::Normal);
    engine.handle_key(key("y"), URL, &cfg);
    assert!(!engine.keyhint_entries().iter().any(|e| e.suffix == "z"));
}

// Command line editing and history

#[test]
fn command_line_typing_and_accept() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, ":", &cfg);
    assert_eq!(
        press(&mut engine, "o", &cfg),
        ModalOutcome::CommandChanged {
            text: ":o".to_owned(),
            cursor: 2
        }
    );
    // Normal-mode bindings do not fire while typing a command.
    press(&mut engine, "j", &cfg);
    press(&mut engine, "<Space>", &cfg);
    press(&mut engine, "G", &cfg);
    assert_eq!(engine.active_command_text(), ":oj G");
    assert_eq!(
        press(&mut engine, "<Return>", &cfg),
        ModalOutcome::CommandSubmit {
            text: ":oj G".to_owned()
        }
    );
    assert_eq!(engine.mode(), Mode::Normal);
    assert_eq!(engine.active_command_text(), "");
}

#[test]
fn command_line_cursor_never_moves_before_the_prefix() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "/", &cfg);
    type_seq(&mut engine, "ab", &cfg);
    for _ in 0..5 {
        press(&mut engine, "<Left>", &cfg);
    }
    assert_eq!(engine.command_cursor(), 1);
    press(&mut engine, "<Home>", &cfg);
    assert_eq!(engine.command_cursor(), 1);
    // Backspace at the prefix boundary with text present does nothing.
    assert_eq!(press(&mut engine, "<BackSpace>", &cfg), ModalOutcome::Swallow);
    assert_eq!(engine.active_command_text(), "/ab");
    press(&mut engine, "x", &cfg);
    assert_eq!(engine.active_command_text(), "/xab");
    press(&mut engine, "<End>", &cfg);
    assert_eq!(engine.command_cursor(), 4);
    press(&mut engine, "<Right>", &cfg);
    assert_eq!(engine.command_cursor(), 4);
}

#[test]
fn command_line_delete_and_backspace_edit_at_the_cursor() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, ":", &cfg);
    type_seq(&mut engine, "abc", &cfg);
    press(&mut engine, "<Left>", &cfg);
    assert_eq!(
        press(&mut engine, "<BackSpace>", &cfg),
        ModalOutcome::CommandChanged {
            text: ":ac".to_owned(),
            cursor: 2
        }
    );
    assert_eq!(
        press(&mut engine, "<Delete>", &cfg),
        ModalOutcome::CommandChanged {
            text: ":a".to_owned(),
            cursor: 2
        }
    );
    // Delete at the end is a no-op.
    assert_eq!(press(&mut engine, "<Delete>", &cfg), ModalOutcome::Swallow);
}

#[test]
fn command_line_handles_multibyte_characters() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, ":", &cfg);
    type_seq(&mut engine, "é€", &cfg);
    assert_eq!(engine.active_command_text(), ":é€");
    assert_eq!(engine.command_cursor(), ":é€".len());
    press(&mut engine, "<Left>", &cfg);
    assert_eq!(engine.command_cursor(), ":é".len());
    press(&mut engine, "<BackSpace>", &cfg);
    assert_eq!(engine.active_command_text(), ":€");
    assert_eq!(engine.command_cursor(), 1);
}

#[test]
fn backspace_on_empty_command_line_leaves_command_mode() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, ":", &cfg);
    press(&mut engine, "a", &cfg);
    press(&mut engine, "<BackSpace>", &cfg);
    assert_eq!(engine.mode(), Mode::Command);
    assert_eq!(
        press(&mut engine, "<BackSpace>", &cfg),
        changed(Mode::Command, Mode::Normal)
    );
    assert_eq!(engine.active_command_text(), "");
}

#[test]
fn escape_in_command_mode_discards_text() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "o", &cfg);
    type_seq(&mut engine, "foo", &cfg);
    assert_eq!(
        press(&mut engine, "<Escape>", &cfg),
        changed(Mode::Command, Mode::Normal)
    );
    assert_eq!(engine.active_command_text(), "");
    // The cancelled text is not in history.
    press(&mut engine, ":", &cfg);
    assert_eq!(press(&mut engine, "<Up>", &cfg), ModalOutcome::Swallow);
}

#[test]
fn command_mode_non_text_unbound_keys_are_swallowed() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, ":", &cfg);
    assert_eq!(press(&mut engine, "<Ctrl-z>", &cfg), ModalOutcome::Swallow);
    assert_eq!(press(&mut engine, "<F5>", &cfg), ModalOutcome::Swallow);
    assert_eq!(engine.active_command_text(), ":");
}

#[test]
fn command_mode_completion_keys_emit_completion_focus() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, ":", &cfg);
    for spec in ["<Tab>", "<Shift-Tab>", "<BackTab>"] {
        let outcome = press(&mut engine, spec, &cfg);
        assert!(
            matches!(outcome, ModalOutcome::Run(ref cmds) if matches!(cmds.as_slice(), [BrowserCommand::CompletionFocus { .. }])),
            "key {spec} gave {outcome:?}"
        );
        assert_eq!(engine.mode(), Mode::Command);
    }
}

#[test]
fn command_history_up_down_walks_submitted_commands() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    for text in ["first", "second"] {
        press(&mut engine, ":", &cfg);
        type_seq(&mut engine, text, &cfg);
        press(&mut engine, "<Return>", &cfg);
    }
    press(&mut engine, ":", &cfg);
    assert_eq!(
        press(&mut engine, "<Up>", &cfg),
        ModalOutcome::CommandChanged {
            text: ":second".to_owned(),
            cursor: 7
        }
    );
    assert_eq!(
        press(&mut engine, "<Up>", &cfg),
        ModalOutcome::CommandChanged {
            text: ":first".to_owned(),
            cursor: 6
        }
    );
    assert_eq!(
        press(&mut engine, "<Down>", &cfg),
        ModalOutcome::CommandChanged {
            text: ":second".to_owned(),
            cursor: 7
        }
    );
}

#[test]
fn command_history_reverse_search_finds_matches_and_reports_misses() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    for text in ["open alpha", "set beta", "open gamma"] {
        press(&mut engine, ":", &cfg);
        type_seq(&mut engine, text, &cfg);
        press(&mut engine, "<Return>", &cfg);
    }
    press(&mut engine, ":", &cfg);
    type_seq(&mut engine, "open", &cfg);
    assert_eq!(
        press(&mut engine, "<Ctrl-r>", &cfg),
        ModalOutcome::CommandChanged {
            text: ":open gamma".to_owned(),
            cursor: 11
        }
    );
    assert_eq!(
        press(&mut engine, "<Ctrl-r>", &cfg),
        ModalOutcome::CommandChanged {
            text: ":open alpha".to_owned(),
            cursor: 11
        }
    );
    engine.enter_mode(Mode::Normal);
    press(&mut engine, ":", &cfg);
    type_seq(&mut engine, "zzz", &cfg);
    assert_eq!(
        press(&mut engine, "<Ctrl-r>", &cfg),
        ModalOutcome::Message {
            text: "No matching history entry".to_owned()
        }
    );
}

// Bindings: user config, Lua-style bind/unbind, URL patterns

#[test]
fn user_binding_overrides_default_and_unbind_removes_it() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    let mut user = BTreeMap::new();
    user.insert("j".to_owned(), "scroll up".to_owned());
    user.insert("<Space>z".to_owned(), "zoom-in".to_owned());
    user.insert("d".to_owned(), String::new());
    engine
        .keymap_mut()
        .apply_config_bindings(Mode::Normal, &user, BindingOrigin::Config);
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Up, 1));
    assert_eq!(
        type_seq(&mut engine, "<Space>z", &cfg),
        vec![
            ModalOutcome::Pending,
            ModalOutcome::Run(vec![BrowserCommand::ZoomIn { count: 1 }])
        ]
    );
    // `d` was unbound with an empty command, so it is now an unbound plain letter.
    assert_eq!(press(&mut engine, "d", &cfg), ModalOutcome::Swallow);
}

#[test]
fn bound_command_chains_run_all_commands() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    engine
        .keymap_mut()
        .bind(Mode::Normal, "zz", "zoom-in ;; zoom-in", None, None, BindingOrigin::Lua)
        .unwrap();
    assert_eq!(
        type_seq(&mut engine, "zz", &cfg).last().unwrap(),
        &ModalOutcome::Run(vec![
            BrowserCommand::ZoomIn { count: 1 },
            BrowserCommand::ZoomIn { count: 1 }
        ])
    );
}

#[test]
fn invalid_bound_command_reports_a_message() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    engine
        .keymap_mut()
        .bind(Mode::Normal, "Q", "no-such-command", None, None, BindingOrigin::Config)
        .unwrap();
    assert!(matches!(press(&mut engine, "Q", &cfg), ModalOutcome::Message { .. }));
    assert_eq!(engine.mode(), Mode::Normal);
}

#[test]
fn bindings_in_non_normal_modes_are_honored() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    let km = engine.keymap_mut();
    km.bind(Mode::Insert, "<Ctrl-z>", "zoom-in", None, None, BindingOrigin::Lua)
        .unwrap();
    km.bind(
        Mode::Passthrough,
        "<Ctrl-z>",
        "mode-leave",
        None,
        None,
        BindingOrigin::Lua,
    )
    .unwrap();
    km.bind(Mode::Command, "<Ctrl-z>", "mode-leave", None, None, BindingOrigin::Lua)
        .unwrap();
    km.bind(Mode::Caret, "z", "caret-move doc-end", None, None, BindingOrigin::Lua)
        .unwrap();
    km.bind(Mode::Hint, "<Ctrl-j>", "hint-follow", None, None, BindingOrigin::Lua)
        .unwrap();

    engine.enter_mode(Mode::Insert);
    assert_eq!(
        press(&mut engine, "<Ctrl-z>", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::ZoomIn { count: 1 }])
    );
    engine.enter_mode(Mode::Passthrough);
    assert_eq!(
        press(&mut engine, "<Ctrl-z>", &cfg),
        changed(Mode::Passthrough, Mode::Normal)
    );
    engine.enter_mode(Mode::Command);
    assert_eq!(
        press(&mut engine, "<Ctrl-z>", &cfg),
        changed(Mode::Command, Mode::Normal)
    );
    engine.enter_mode(Mode::Caret);
    assert_eq!(
        press(&mut engine, "z", &cfg),
        ModalOutcome::Caret(CaretCommand::MoveDocEnd)
    );
    engine.enter_mode(Mode::Hint);
    assert_eq!(
        press(&mut engine, "<Ctrl-j>", &cfg),
        ModalOutcome::HintInput(HintKeyAction::FollowActive)
    );
}

#[test]
fn insert_mode_chords_wait_for_the_next_key() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    engine
        .keymap_mut()
        .bind(Mode::Insert, "jk", "mode-leave", None, None, BindingOrigin::Lua)
        .unwrap();
    engine.enter_mode(Mode::Insert);
    assert_eq!(press(&mut engine, "j", &cfg), ModalOutcome::Pending);
    assert_eq!(press(&mut engine, "k", &cfg), changed(Mode::Insert, Mode::Normal));
}

#[test]
fn url_scoped_binding_applies_only_on_matching_pages() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    engine
        .keymap_mut()
        .bind(
            Mode::Normal,
            "j",
            "zoom-in",
            None,
            Some("*://docs.example/*".to_owned()),
            BindingOrigin::Lua,
        )
        .unwrap();
    assert_eq!(
        engine.handle_key(key("j"), "https://docs.example/x", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::ZoomIn { count: 1 }])
    );
    assert_eq!(engine.handle_key(key("j"), URL, &cfg), scroll(ScrollDirection::Down, 1));
}

// Key remapping

#[test]
fn riptide_default_key_mappings_remap_before_lookup() {
    let mut map = BTreeMap::new();
    for (from, to) in [
        ("<Ctrl-6>", "<Ctrl-^>"),
        ("<Ctrl-[>", "<Escape>"),
        ("<Ctrl-i>", "<Tab>"),
        ("<Ctrl-m>", "<Return>"),
        ("<Shift-Return>", "<Return>"),
    ] {
        map.insert(from.to_owned(), to.to_owned());
    }
    let cfg = Cfg::default().with("bindings.key_mappings", SettingValue::StringMap(map));
    let mut engine = ModalEngine::new();
    assert_eq!(
        press(&mut engine, "<Ctrl-6>", &cfg),
        ModalOutcome::Run(vec![BrowserCommand::TabFocus {
            target: crate::modal::commands::TabFocusTarget::Last,
        }])
    );
    engine.enter_mode(Mode::Insert);
    assert_eq!(
        press(&mut engine, "<Ctrl-[>", &cfg),
        changed(Mode::Insert, Mode::Normal)
    );
    press(&mut engine, ":", &cfg);
    type_seq(&mut engine, "x", &cfg);
    assert!(matches!(
        press(&mut engine, "<Ctrl-i>", &cfg),
        ModalOutcome::Run(ref cmds) if matches!(cmds.as_slice(), [BrowserCommand::CompletionFocus { .. }])
    ));
    assert_eq!(
        press(&mut engine, "<Ctrl-m>", &cfg),
        ModalOutcome::CommandSubmit { text: ":x".to_owned() }
    );
    press(&mut engine, ":", &cfg);
    assert_eq!(
        press(&mut engine, "<Shift-Return>", &cfg),
        ModalOutcome::CommandSubmit { text: ":".to_owned() }
    );
}

#[test]
fn key_mappings_apply_in_hint_prompt_and_register_modes() {
    let mut map = BTreeMap::new();
    map.insert("<Ctrl-[>".to_owned(), "<Escape>".to_owned());
    map.insert("<Ctrl-m>".to_owned(), "<Return>".to_owned());
    let cfg = Cfg::default().with("bindings.key_mappings", SettingValue::StringMap(map));
    for mode in [
        Mode::Hint,
        Mode::Prompt,
        Mode::YesNo,
        Mode::SetMark,
        Mode::JumpMark,
        Mode::RecordMacro,
        Mode::RunMacro,
        Mode::Caret,
        Mode::Command,
    ] {
        let mut engine = ModalEngine::new();
        engine.enter_mode(mode);
        assert_eq!(
            press(&mut engine, "<Ctrl-[>", &cfg),
            changed(mode, Mode::Normal),
            "mode {mode:?}"
        );
    }
    let mut engine = ModalEngine::new();
    engine.enter_mode(Mode::Prompt);
    assert_eq!(
        press(&mut engine, "<Ctrl-m>", &cfg),
        ModalOutcome::Prompt(PromptKeyAction::Accept)
    );
}

#[test]
fn key_mappings_honor_url_scoped_override() {
    let mut map = BTreeMap::new();
    map.insert("j".to_owned(), "k".to_owned());
    let cfg = Cfg::default().with_for(
        "*://swap.example/*",
        "bindings.key_mappings",
        SettingValue::StringMap(map),
    );
    let mut engine = ModalEngine::new();
    assert_eq!(
        engine.handle_key(key("j"), "https://swap.example/", &cfg),
        scroll(ScrollDirection::Up, 1)
    );
    assert_eq!(engine.handle_key(key("j"), URL, &cfg), scroll(ScrollDirection::Down, 1));
}

#[test]
fn gpui_keystrokes_drive_the_engine_and_bare_modifiers_are_swallowed() {
    use gpui::{Keystroke, Modifiers};
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    let j = Keystroke {
        modifiers: Modifiers::default(),
        key: "j".to_owned(),
        key_char: Some("j".to_owned()),
    };
    assert_eq!(
        engine.handle_gpui_keystroke(&j, false, URL, &cfg),
        scroll(ScrollDirection::Down, 1)
    );
    let shift = Keystroke {
        modifiers: Modifiers::default(),
        key: "shift".to_owned(),
        key_char: None,
    };
    assert_eq!(
        engine.handle_gpui_keystroke(&shift, true, URL, &cfg),
        ModalOutcome::Swallow
    );
}

// Marks

#[test]
fn set_mark_accepts_local_and_global_registers() {
    let cfg = Cfg::default();
    for reg in ['a', 'z', 'A', 'Z'] {
        let mut engine = ModalEngine::new();
        press(&mut engine, "`", &cfg);
        assert_eq!(
            engine.handle_key(RiptideKey::from_char(reg), URL, &cfg),
            ModalOutcome::MarkSet(reg)
        );
        assert_eq!(engine.mode(), Mode::Normal);
    }
}

#[test]
fn set_mark_rejects_invalid_registers_and_returns_to_normal() {
    let cfg = Cfg::default();
    for spec in ["1", "'", "!", "<Ctrl-a>", "<F1>", "<Space>"] {
        let mut engine = ModalEngine::new();
        press(&mut engine, "`", &cfg);
        assert!(
            matches!(press(&mut engine, spec, &cfg), ModalOutcome::Message { ref text } if text.starts_with("Invalid mark register")),
            "key {spec}"
        );
        assert_eq!(engine.mode(), Mode::Normal);
    }
}

#[test]
fn jump_mark_accepts_letters_and_previous_position_mark() {
    let cfg = Cfg::default();
    for reg in ['a', 'q', 'A', 'Q', '\''] {
        let mut engine = ModalEngine::new();
        press(&mut engine, "'", &cfg);
        assert_eq!(
            engine.handle_key(RiptideKey::from_char(reg), URL, &cfg),
            ModalOutcome::MarkJump(reg)
        );
        assert_eq!(engine.mode(), Mode::Normal);
    }
    for spec in ["5", "`", "<Return>"] {
        let mut engine = ModalEngine::new();
        press(&mut engine, "'", &cfg);
        assert!(
            matches!(press(&mut engine, spec, &cfg), ModalOutcome::Message { .. }),
            "key {spec}"
        );
        assert_eq!(engine.mode(), Mode::Normal);
    }
}

// Macros

#[test]
fn record_macro_records_keys_between_register_and_q() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert_eq!(
        type_seq(&mut engine, "qa", &cfg).last().unwrap(),
        &ModalOutcome::MacroStart('a')
    );
    assert!(engine.is_recording_macro());
    assert_eq!(engine.recording_register(), Some('a'));
    type_seq(&mut engine, "2jgg", &cfg);
    assert_eq!(press(&mut engine, "q", &cfg), ModalOutcome::MacroStop('a'));
    assert!(!engine.is_recording_macro());
    let recorded = engine.macros().get('a').unwrap().to_vec();
    assert_eq!(recorded, parse_key_sequence("2jgg").unwrap());
}

#[test]
fn q_inside_a_chain_or_other_mode_is_recorded_not_a_stop() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "qa", &cfg);
    // `q` typed in insert mode is text for the page.
    press(&mut engine, "i", &cfg);
    assert_eq!(press(&mut engine, "q", &cfg), ModalOutcome::ForwardToPage);
    assert!(engine.is_recording_macro());
    press(&mut engine, "<Escape>", &cfg);
    assert_eq!(press(&mut engine, "q", &cfg), ModalOutcome::MacroStop('a'));
    assert_eq!(
        engine.macros().get('a').unwrap(),
        parse_key_sequence("iq<Escape>").unwrap().as_slice()
    );
}

#[test]
fn record_macro_rejects_invalid_register_and_escape_cancels() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    press(&mut engine, "q", &cfg);
    assert!(matches!(
        press(&mut engine, "!", &cfg),
        ModalOutcome::Message { ref text } if text.starts_with("Invalid macro register")
    ));
    assert_eq!(engine.mode(), Mode::Normal);
    assert!(!engine.is_recording_macro());

    press(&mut engine, "q", &cfg);
    assert_eq!(
        press(&mut engine, "<Escape>", &cfg),
        changed(Mode::RecordMacro, Mode::Normal)
    );
    assert!(!engine.is_recording_macro());
}

#[test]
fn run_macro_accepts_registers_and_repeat_last() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert_eq!(
        type_seq(&mut engine, "@a", &cfg).last().unwrap(),
        &ModalOutcome::MacroRun('a')
    );
    assert_eq!(engine.mode(), Mode::Normal);
    assert_eq!(
        type_seq(&mut engine, "@@", &cfg).last().unwrap(),
        &ModalOutcome::MacroRun('@')
    );
    press(&mut engine, "@", &cfg);
    assert!(matches!(press(&mut engine, "!", &cfg), ModalOutcome::Message { .. }));
    assert_eq!(engine.mode(), Mode::Normal);
}

#[test]
fn replay_macro_replays_recorded_keys_and_at_at_repeats_last() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "qa", &cfg);
    type_seq(&mut engine, "3jk", &cfg);
    press(&mut engine, "q", &cfg);

    let outcomes = engine.replay_macro('a', URL, &cfg).unwrap();
    assert_eq!(
        outcomes,
        vec![
            ModalOutcome::Pending,
            scroll(ScrollDirection::Down, 3),
            scroll(ScrollDirection::Up, 1)
        ]
    );
    assert_eq!(engine.macros().last_executed(), Some('a'));
    assert_eq!(engine.replay_macro('@', URL, &cfg).unwrap(), outcomes);
    assert_eq!(engine.macros().replay_depth(), 0);
}

#[test]
fn replay_macro_replays_keys_typed_into_pages() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "qa", &cfg);
    type_seq(&mut engine, "ihi<Escape>", &cfg);
    press(&mut engine, "q", &cfg);
    let outcomes = engine.replay_macro('a', URL, &cfg).unwrap();
    assert_eq!(
        outcomes,
        vec![
            changed(Mode::Normal, Mode::Insert),
            ModalOutcome::ForwardToPage,
            ModalOutcome::ForwardToPage,
            changed(Mode::Insert, Mode::Normal),
        ]
    );
}

#[test]
fn replayed_keys_are_not_recorded_again_while_recording() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "qaj", &cfg);
    press(&mut engine, "q", &cfg);
    type_seq(&mut engine, "qb", &cfg);
    // `@a` is recorded into `b` as the two keys `@`, `a`; the replayed `j` is not.
    let run = type_seq(&mut engine, "@a", &cfg);
    assert_eq!(run.last().unwrap(), &ModalOutcome::MacroRun('a'));
    engine.replay_macro('a', URL, &cfg).unwrap();
    press(&mut engine, "q", &cfg);
    assert_eq!(
        engine.macros().get('b').unwrap(),
        parse_key_sequence("@a").unwrap().as_slice()
    );
}

#[test]
fn nested_macros_replay_inline() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "qbkq", &cfg);
    type_seq(&mut engine, "qaj@bq", &cfg);
    let outcomes = engine.replay_macro('a', URL, &cfg).unwrap();
    assert_eq!(
        outcomes,
        vec![
            scroll(ScrollDirection::Down, 1),
            changed(Mode::Normal, Mode::RunMacro),
            scroll(ScrollDirection::Up, 1),
        ]
    );
}

#[test]
fn replay_macro_errors_for_empty_or_invalid_registers() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert_eq!(engine.replay_macro('a', URL, &cfg), Err(MacroError::EmptyRegister('a')));
    assert_eq!(engine.replay_macro('@', URL, &cfg), Err(MacroError::NoPreviousMacro));
    assert_eq!(
        engine.replay_macro('!', URL, &cfg),
        Err(MacroError::InvalidRegister('!'))
    );
    // An empty recording is also an empty register.
    type_seq(&mut engine, "qcq", &cfg);
    assert_eq!(engine.replay_macro('c', URL, &cfg), Err(MacroError::EmptyRegister('c')));
}

#[test]
fn self_recursive_macro_stops_at_the_depth_limit_and_recovers() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "qa@aq", &cfg);
    assert!(matches!(
        engine.replay_macro('a', URL, &cfg),
        Err(MacroError::RecursionLimitExceeded { .. })
    ));
    assert_eq!(engine.macros().replay_depth(), 0);
    assert_eq!(engine.mode(), Mode::Normal);
    // Engine still works normally afterwards.
    assert_eq!(press(&mut engine, "j", &cfg), scroll(ScrollDirection::Down, 1));
}

#[test]
fn macro_run_keys_replay_one_pass_per_replay_call() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "qajq", &cfg);
    // Counted replay through `BrowserCommand::MacroRun` is done by the host; the engine replays once per call.
    assert_eq!(
        type_seq(&mut engine, "@a", &cfg).last().unwrap(),
        &ModalOutcome::MacroRun('a')
    );
    assert_eq!(
        engine.replay_macro('a', URL, &cfg).unwrap(),
        vec![scroll(ScrollDirection::Down, 1)]
    );
    assert_eq!(engine.replay_macro('@', URL, &cfg).unwrap().len(), 1);
}

#[test]
fn cancelled_or_invalid_counted_macro_run_drops_the_count() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    type_seq(&mut engine, "qajq", &cfg);
    type_seq(&mut engine, "3@<Escape>", &cfg);
    assert_eq!(engine.replay_macro('a', URL, &cfg).unwrap().len(), 1);
    type_seq(&mut engine, "4@!", &cfg);
    assert_eq!(engine.replay_macro('a', URL, &cfg).unwrap().len(), 1);
}

#[test]
fn counted_macro_run_carries_the_count_to_the_host() {
    let cfg = Cfg::default();
    let mut engine = ModalEngine::new();
    assert_eq!(
        type_seq(&mut engine, "3@a", &cfg).last().unwrap(),
        &ModalOutcome::Run(vec![BrowserCommand::MacroRun {
            register: 'a',
            count: 3
        }])
    );
    assert_eq!(engine.mode(), Mode::Normal);
    // The count does not leak into the next run.
    assert_eq!(
        type_seq(&mut engine, "@a", &cfg).last().unwrap(),
        &ModalOutcome::MacroRun('a')
    );
    type_seq(&mut engine, "3@<Escape>", &cfg);
    assert_eq!(
        type_seq(&mut engine, "@a", &cfg).last().unwrap(),
        &ModalOutcome::MacroRun('a')
    );
}

// Accessors

#[test]
fn set_command_text_and_search_state_are_reachable() {
    let mut engine = ModalEngine::new();
    engine.set_command_text(":open x", 99);
    assert_eq!(engine.active_command_text(), ":open x");
    // The cursor is clamped to the text length.
    assert_eq!(engine.command_cursor(), 7);
    let cfg = Cfg::default();
    engine
        .search_mut()
        .start("needle", crate::modal::search::SearchDirection::Forward, &cfg, URL);
    assert_eq!(engine.search().last_pattern(), Some("needle"));
    engine.marks_mut().set(1, 'a', URL, 0.0, 10.0).unwrap();
    assert!(engine.marks().get(1, 'a').is_some());
}
