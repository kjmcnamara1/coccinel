/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Marks (local `a..=z`, global `A..=Z`, previous `''`) and macro registers.

use super::*;

fn local(url: &str, x: f64, y: f64) -> MarkTarget {
    MarkTarget::Local(LocalMark {
        url: url.to_owned(),
        scroll_x: x,
        scroll_y: y,
    })
}

// Marks

#[test]
fn register_validity_for_set_and_jump() {
    for reg in ('a'..='z').chain('A'..='Z') {
        assert!(Marks::is_valid_set_register(reg), "{reg}");
        assert!(Marks::is_valid_jump_register(reg), "{reg}");
    }
    assert!(!Marks::is_valid_set_register('\''));
    assert!(Marks::is_valid_jump_register('\''));
    for reg in ['0', '9', '`', '!', ' ', 'é', '@'] {
        assert!(!Marks::is_valid_set_register(reg), "{reg}");
        assert!(!Marks::is_valid_jump_register(reg), "{reg}");
    }
}

#[test]
fn local_marks_are_per_tab_and_overwrite() {
    let mut marks = Marks::new();
    marks.set(1, 'a', "https://a.test/", 1.0, 2.0).unwrap();
    marks.set(1, 'a', "https://a.test/", 3.0, 4.0).unwrap();
    assert_eq!(marks.get(1, 'a'), Some(local("https://a.test/", 3.0, 4.0)));
    assert_eq!(marks.get(2, 'a'), None);
}

#[test]
fn global_marks_are_shared_across_tabs_and_overwrite() {
    let mut marks = Marks::new();
    marks.set(1, 'A', "https://one.test/", 5.0, 5.0).unwrap();
    marks.set(2, 'A', "https://two.test/", 0.0, 0.0).unwrap();
    for tab in [1, 2, 99] {
        assert_eq!(
            marks.get(tab, 'A'),
            Some(MarkTarget::Global(GlobalMark {
                url: "https://two.test/".to_owned()
            }))
        );
    }
}

#[test]
fn lowercase_and_uppercase_registers_are_distinct() {
    let mut marks = Marks::new();
    marks.set(1, 'a', "https://lower.test/", 0.0, 1.0).unwrap();
    marks.set(1, 'A', "https://upper.test/", 0.0, 0.0).unwrap();
    assert!(matches!(marks.get(1, 'a'), Some(MarkTarget::Local(_))));
    assert!(matches!(marks.get(1, 'A'), Some(MarkTarget::Global(_))));
}

#[test]
fn set_rejects_invalid_and_special_registers() {
    let mut marks = Marks::new();
    for reg in ['\'', '1', '`', ' '] {
        assert_eq!(
            marks.set(1, reg, "https://x.test/", 0.0, 0.0),
            Err(MarkError::InvalidRegister(reg))
        );
    }
    assert!(marks.list_local(1).is_empty());
    assert!(marks.list_global().is_empty());
}

#[test]
fn jump_to_unset_mark_is_not_found_and_does_not_record_previous() {
    let mut marks = Marks::new();
    assert_eq!(
        marks.jump(1, 'b', "https://here.test/", 0.0, 0.0),
        Err(MarkError::NotFound('b'))
    );
    assert_eq!(
        marks.jump(1, 'B', "https://here.test/", 0.0, 0.0),
        Err(MarkError::NotFound('B'))
    );
    assert_eq!(
        marks.jump(1, '\'', "https://here.test/", 0.0, 0.0),
        Err(MarkError::NotFound('\''))
    );
    assert_eq!(
        marks.jump(1, '1', "https://here.test/", 0.0, 0.0),
        Err(MarkError::InvalidRegister('1'))
    );
    assert_eq!(marks.get(1, '\''), None);
}

#[test]
fn jump_records_the_starting_position_as_previous_mark() {
    let mut marks = Marks::new();
    marks.set(1, 'a', "https://a.test/", 0.0, 100.0).unwrap();
    marks.jump(1, 'a', "https://start.test/", 1.0, 2.0).unwrap();
    assert_eq!(marks.get(1, '\''), Some(local("https://start.test/", 1.0, 2.0)));
    // Previous mark is per tab.
    assert_eq!(marks.get(2, '\''), None);
}

#[test]
fn jump_to_global_mark_also_records_previous() {
    let mut marks = Marks::new();
    marks.set(1, 'G', "https://global.test/", 0.0, 0.0).unwrap();
    assert_eq!(
        marks.jump(3, 'G', "https://from.test/", 0.0, 9.0),
        Ok(MarkTarget::Global(GlobalMark {
            url: "https://global.test/".to_owned()
        }))
    );
    assert_eq!(marks.get(3, '\''), Some(local("https://from.test/", 0.0, 9.0)));
}

#[test]
fn remove_tab_drops_local_and_previous_marks_but_keeps_global() {
    let mut marks = Marks::new();
    marks.set(1, 'a', "https://a.test/", 0.0, 0.0).unwrap();
    marks.set(1, 'Z', "https://z.test/", 0.0, 0.0).unwrap();
    marks.jump(1, 'a', "https://a.test/", 0.0, 50.0).unwrap();
    marks.set(2, 'a', "https://b.test/", 0.0, 0.0).unwrap();
    marks.remove_tab(1);
    assert_eq!(marks.get(1, 'a'), None);
    assert_eq!(marks.get(1, '\''), None);
    assert!(marks.get(1, 'Z').is_some());
    assert!(marks.get(2, 'a').is_some());
}

#[test]
fn list_marks_is_sorted_by_register() {
    let mut marks = Marks::new();
    for reg in ['c', 'a', 'b'] {
        marks.set(7, reg, format!("https://{reg}.test/"), 0.0, 0.0).unwrap();
    }
    for reg in ['Y', 'X'] {
        marks.set(7, reg, format!("https://{reg}.test/"), 0.0, 0.0).unwrap();
    }
    let local: Vec<char> = marks.list_local(7).into_iter().map(|(reg, _)| reg).collect();
    assert_eq!(local, vec!['a', 'b', 'c']);
    let global: Vec<char> = marks.list_global().into_iter().map(|(reg, _)| reg).collect();
    assert_eq!(global, vec!['X', 'Y']);
    assert!(marks.list_local(8).is_empty());
}

#[test]
fn mark_error_messages() {
    assert_eq!(MarkError::InvalidRegister('!').to_string(), "invalid mark register '!'");
    assert_eq!(MarkError::NotFound('a').to_string(), "mark 'a' is not set");
}

// Macros

#[test]
fn macro_register_validity() {
    for reg in 'a'..='z' {
        assert!(Macros::is_valid_register(reg), "{reg}");
    }
    for reg in ['!', ' ', '@', '\''] {
        assert!(!Macros::is_valid_register(reg), "{reg}");
    }
}

#[test]
fn start_recording_rejects_invalid_registers() {
    let mut macros = Macros::new();
    assert_eq!(macros.start_recording('!'), Err(MacroError::InvalidRegister('!')));
    assert_eq!(macros.start_recording('@'), Err(MacroError::InvalidRegister('@')));
    assert!(!macros.is_recording());
}

#[test]
fn recording_replaces_previous_register_contents() {
    let mut macros = Macros::new();
    macros.start_recording('a').unwrap();
    macros.record_key(RiptideKey::from_char('j'));
    macros.stop_recording();
    macros.start_recording('a').unwrap();
    macros.record_key(RiptideKey::from_char('k'));
    macros.stop_recording();
    assert_eq!(macros.get('a'), Some(&[RiptideKey::from_char('k')][..]));
}

#[test]
fn record_key_without_recording_is_ignored_and_stop_returns_none() {
    let mut macros = Macros::new();
    macros.record_key(RiptideKey::from_char('j'));
    assert_eq!(macros.stop_recording(), None);
    assert_eq!(macros.get('a'), None);
    assert_eq!(macros.recording_register(), None);
}

#[test]
fn starting_a_new_recording_discards_the_unfinished_one() {
    let mut macros = Macros::new();
    macros.start_recording('a').unwrap();
    macros.record_key(RiptideKey::from_char('j'));
    macros.start_recording('b').unwrap();
    macros.record_key(RiptideKey::from_char('k'));
    assert_eq!(macros.stop_recording(), Some(('b', vec![RiptideKey::from_char('k')])));
    assert_eq!(macros.get('a'), None);
}

#[test]
fn begin_replay_errors_and_last_executed_tracking() {
    let mut macros = Macros::new();
    assert_eq!(macros.begin_replay('a'), Err(MacroError::EmptyRegister('a')));
    assert_eq!(macros.begin_replay('!'), Err(MacroError::InvalidRegister('!')));
    assert_eq!(macros.last_executed(), None);
    // Failed replays do not change depth.
    assert_eq!(macros.replay_depth(), 0);

    macros.start_recording('b').unwrap();
    macros.record_key(RiptideKey::from_char('j'));
    macros.stop_recording();
    macros.begin_replay('b').unwrap();
    macros.end_replay();
    assert_eq!(macros.last_executed(), Some('b'));
    // A failed replay keeps the last executed register.
    assert!(macros.begin_replay('c').is_err());
    assert_eq!(macros.last_executed(), Some('b'));
    assert_eq!(macros.begin_replay('@').map(|(reg, _)| reg), Ok('b'));
    macros.end_replay();
}

#[test]
fn end_replay_never_underflows() {
    let mut macros = Macros::new();
    macros.end_replay();
    macros.end_replay();
    assert_eq!(macros.replay_depth(), 0);
}

#[test]
fn macro_error_messages() {
    assert_eq!(
        MacroError::InvalidRegister('!').to_string(),
        "invalid macro register '!'"
    );
    assert_eq!(
        MacroError::EmptyRegister('a').to_string(),
        "macro register 'a' is empty"
    );
    assert_eq!(MacroError::NoPreviousMacro.to_string(), "no previous macro executed");
    assert_eq!(
        MacroError::RecursionLimitExceeded { max: 8 }.to_string(),
        "macro recursion depth exceeded maximum of 8"
    );
}
