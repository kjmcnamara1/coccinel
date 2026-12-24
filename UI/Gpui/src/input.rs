/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Translates what GPUI reports of the pointer and the keyboard into the events of pages, and typed text into URLs.

use std::fmt::Write as _;
use std::net::Ipv4Addr;

use gpui::{Keystroke, Modifiers, MouseButton, NavigationDirection, Pixels, Point, ScrollDelta};

use crate::types::{KeyEvent, MouseEvent, MouseEventType};

// Web::UIEvents::MouseButton
pub const BUTTON_NONE: u8 = 0;
pub const BUTTON_PRIMARY: u8 = 1;
pub const BUTTON_SECONDARY: u8 = 2;
pub const BUTTON_MIDDLE: u8 = 4;
pub const BUTTON_BACKWARD: u8 = 8;
pub const BUTTON_FORWARD: u8 = 16;

// Web::UIEvents::KeyModifier
pub const MOD_ALT: u8 = 1;
pub const MOD_CTRL: u8 = 2;
pub const MOD_SHIFT: u8 = 4;
pub const MOD_SUPER: u8 = 8;

// Web::UIEvents::KeyCode
const KEY_INVALID: u8 = 0x00;
const KEY_TAB: u8 = 0x09;
const KEY_RETURN: u8 = 0x0d;

pub fn button_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => BUTTON_PRIMARY,
        MouseButton::Right => BUTTON_SECONDARY,
        MouseButton::Middle => BUTTON_MIDDLE,
        MouseButton::Navigate(NavigationDirection::Back) => BUTTON_BACKWARD,
        MouseButton::Navigate(NavigationDirection::Forward) => BUTTON_FORWARD,
    }
}

fn modifier_bits(modifiers: &Modifiers) -> u8 {
    [
        (modifiers.alt, MOD_ALT),
        (modifiers.control, MOD_CTRL),
        (modifiers.shift, MOD_SHIFT),
        (modifiers.platform, MOD_SUPER),
    ]
    .into_iter()
    .filter_map(|(is_held, bit)| is_held.then_some(bit))
    .sum()
}

/// Where a point of the window is in a pane, in device pixels.
pub fn position_in_pane(position: Point<Pixels>, pane_origin: Point<Pixels>, scale: f32) -> (i32, i32) {
    let position = position - pane_origin;
    let to_device = |length: Pixels| (length.as_f32() * scale).floor() as i32;
    (to_device(position.x), to_device(position.y))
}

pub fn mouse_event(
    kind: MouseEventType,
    (x, y): (i32, i32),
    button: u8,
    buttons: u8,
    modifiers: &Modifiers,
    click_count: usize,
) -> MouseEvent {
    MouseEvent {
        kind,
        x,
        y,
        button,
        buttons,
        modifiers: modifier_bits(modifiers),
        wheel_delta_x: 0.0,
        wheel_delta_y: 0.0,
        wheel_tick_120ths_x: 0.0,
        wheel_tick_120ths_y: 0.0,
        is_precise: false,
        click_count: click_count as i32,
    }
}

/// Undoes what GPUI's Wayland client does to a scroll: it multiplies by 3 and negates, while pages count right and down
/// as positive. While Shift is held it also turns vertical scrolling sideways, which a page expects as well.
pub fn wheel_event(delta: ScrollDelta, position: (i32, i32), buttons: u8, modifiers: &Modifiers) -> MouseEvent {
    const GPUI_FACTOR: f64 = 3.0;
    // The rest matches UI/Qt/WheelInput.cpp.
    const TOUCHPAD_GAIN: f64 = 4.0;
    const TICK_120THS_PER_TOUCHPAD_PIXEL: f64 = 120.0 / 40.0;
    const PIXELS_PER_LINE: f64 = 40.0;
    const TICK_120THS_PER_LINE: f64 = 120.0 / GPUI_FACTOR;

    let (x, y, pixels, ticks, is_precise) = match delta {
        ScrollDelta::Pixels(delta) => {
            let pixels = TOUCHPAD_GAIN / GPUI_FACTOR;
            let ticks = pixels * TICK_120THS_PER_TOUCHPAD_PIXEL;
            (delta.x.to_f64(), delta.y.to_f64(), pixels, ticks, true)
        }
        ScrollDelta::Lines(delta) => (
            delta.x.into(),
            delta.y.into(),
            PIXELS_PER_LINE,
            TICK_120THS_PER_LINE,
            false,
        ),
    };
    MouseEvent {
        wheel_delta_x: -x * pixels,
        wheel_delta_y: -y * pixels,
        wheel_tick_120ths_x: -x * ticks,
        wheel_tick_120ths_y: -y * ticks,
        is_precise,
        ..mouse_event(MouseEventType::Wheel, position, BUTTON_NONE, buttons, modifiers, 0)
    }
}

/// GPUI leaves Shift out of the modifiers of a symbol that it took Shift to type, so `is_shift_held` comes separately.
/// Returns nothing for a key that a page could not tell from any other unknown key.
pub fn key_event(keystroke: &Keystroke, is_shift_held: bool, is_down: bool, repeat: bool) -> Option<KeyEvent> {
    let modifiers = Modifiers {
        shift: is_shift_held || keystroke.modifiers.shift,
        ..keystroke.modifiers
    };
    let is_shortcut = modifiers.control || modifiers.alt || modifiers.platform;
    let typed = keystroke.key_char.as_deref().and_then(|text| text.chars().next());
    let printed = single_character(&keystroke.key);

    let key = named_key(&keystroke.key)
        .or_else(|| printed.and_then(character_key))
        .or_else(|| typed.and_then(character_key))
        .unwrap_or(KEY_INVALID);
    let character = match key {
        KEY_RETURN => Some('\n'),
        KEY_TAB => Some('\t'),
        // Ctrl+A types a control character, which GPUI drops, but a page wants to know that it was an A.
        _ if is_shortcut => typed.or(printed.map(|key| if modifiers.shift { key.to_ascii_uppercase() } else { key })),
        _ => typed,
    };
    if key == KEY_INVALID && character.is_none() {
        return None;
    }
    Some(KeyEvent {
        is_down,
        key,
        modifiers: modifier_bits(&modifiers),
        code_point: character.map_or(0, u32::from),
        repeat,
        should_insert_text: is_down && !is_shortcut && character.is_some_and(|character| character != '\t'),
    })
}

fn single_character(text: &str) -> Option<char> {
    let mut characters = text.chars();
    characters.next().filter(|_| characters.next().is_none())
}

fn named_key(name: &str) -> Option<u8> {
    if let Some(number) = name.strip_prefix('f').and_then(|number| number.parse::<u8>().ok()) {
        return match number {
            1..=12 => Some(0x70 + number - 1),
            13..=19 => Some(0xb6 + number - 13),
            _ => None,
        };
    }
    Some(match name {
        "backspace" => 0x08,
        "tab" => KEY_TAB,
        "enter" => KEY_RETURN,
        "pause" => 0x13,
        "escape" => 0x1b,
        "space" => 0x20,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "print" => 0x2a,
        "delete" => 0x2e,
        "insert" => 0x7e,
        "back" => 0x97,
        "forward" => 0x98,
        "menu" => 0xab,
        "copy" => 0xb3,
        "cut" => 0xb4,
        "paste" => 0xb5,
        _ => return None,
    })
}

/// Web::UIEvents::code_point_to_key_code()
fn character_key(character: char) -> Option<u8> {
    let in_row = |row: &str, first: u8| row.find(character).map(|index| first + index as u8);
    match character {
        'a'..='z' | 'A'..='Z' | '0'..='9' | ' ' => Some(character.to_ascii_uppercase() as u8),
        '\n' | '\r' => Some(KEY_RETURN),
        '\t' => Some(KEY_TAB),
        _ => in_row(")!@#$%^&*(+-/,.:", 0x60)
            .or_else(|| in_row("\"'", 0x7c))
            .or_else(|| in_row(";<=>?[]\\_{}|~`", 0x7f)),
    }
}

/// The URL that the text stands for, unless it looks like something to search for.
pub fn url_from_text(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.contains(char::is_whitespace) {
        return None;
    }
    if text.contains("://")
        || ["about:", "data:", "view-source:"]
            .iter()
            .any(|scheme| text.starts_with(scheme))
    {
        return Some(text.to_owned());
    }
    let authority = text.split(['/', '?', '#']).next()?;
    let (host, port) = authority.rsplit_once(':').unwrap_or((authority, ""));
    let has_name_for_host = host
        .rsplit_once('.')
        .is_some_and(|(name, suffix)| !name.is_empty() && suffix.starts_with(char::is_alphabetic));
    let is_host = host == "localhost" || has_name_for_host || host.parse::<Ipv4Addr>().is_ok();
    (is_host && port.bytes().all(|byte| byte.is_ascii_digit())).then(|| format!("https://{text}"))
}

pub fn search_url(text: &str) -> String {
    let mut url = "https://duckduckgo.com/?q=".to_owned();
    for byte in text.trim().bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => url.push(byte.into()),
            b' ' => url.push('+'),
            _ => write!(url, "%{byte:02X}").expect("writing to a string does not fail"),
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};

    use super::*;

    fn press(key: &str, key_char: Option<&str>, modifiers: Modifiers, is_shift_held: bool) -> KeyEvent {
        let keystroke = Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: key_char.map(str::to_owned),
        };
        key_event(&keystroke, is_shift_held, true, false).unwrap()
    }

    #[test]
    fn typed_characters() {
        let a = press("a", Some("a"), Modifiers::default(), false);
        assert_eq!((a.key, a.modifiers, a.code_point), (0x41, 0, 'a' as u32));
        assert!(a.should_insert_text);

        // GPUI reports this one without Shift.
        let exclamation_point = press("!", Some("!"), Modifiers::default(), true);
        assert_eq!((exclamation_point.key, exclamation_point.modifiers), (0x61, MOD_SHIFT));

        // The result of a dead key, and a keypad key.
        let e_acute = press("eacute", Some("é"), Modifiers::default(), false);
        assert_eq!((e_acute.key, e_acute.code_point), (KEY_INVALID, 'é' as u32));
        assert_eq!(press("add", Some("+"), Modifiers::default(), false).key, 0x6a);

        // The key press that GPUI makes of an input method's commit of one byte.
        let space = press(" ", Some(" "), Modifiers::default(), false);
        assert_eq!((space.key, space.code_point), (0x20, ' ' as u32));
    }

    #[test]
    fn keys_that_type_nothing() {
        let enter = press("enter", None, Modifiers::default(), false);
        assert_eq!((enter.key, enter.code_point), (KEY_RETURN, '\n' as u32));
        assert!(enter.should_insert_text);

        let left = press("left", None, Modifiers::default(), false);
        assert_eq!((left.key, left.code_point, left.should_insert_text), (0x25, 0, false));
        assert!(!press("tab", None, Modifiers::default(), false).should_insert_text);
        assert_eq!(press("f12", None, Modifiers::default(), false).key, 0x7b);
        assert_eq!(press("f13", None, Modifiers::default(), false).key, 0xb6);

        let unknown = Keystroke {
            key: "xf86audiomute".to_owned(),
            ..Default::default()
        };
        assert!(key_event(&unknown, false, true, false).is_none());
    }

    #[test]
    fn shortcuts_insert_nothing() {
        let modifiers = Modifiers {
            control: true,
            ..Default::default()
        };
        let select_all = press("a", None, modifiers, false);
        assert_eq!((select_all.key, select_all.modifiers), (0x41, MOD_CTRL));
        assert_eq!(select_all.code_point, 'a' as u32);
        assert!(!select_all.should_insert_text);
        assert_eq!(press("a", None, modifiers, true).code_point, 'A' as u32);
    }

    #[test]
    fn punctuation_key_codes() {
        for (character, key) in [
            (')', 0x60),
            (':', 0x6f),
            ('"', 0x7c),
            ('\'', 0x7d),
            (';', 0x7f),
            ('\\', 0x86),
            ('`', 0x8c),
        ] {
            assert_eq!(character_key(character), Some(key), "{character}");
        }
    }

    #[test]
    fn wheel() {
        // A notch down: GPUI reports three lines, negated.
        let notch = wheel_event(
            ScrollDelta::Lines(point(0.0, -3.0)),
            (1, 2),
            BUTTON_NONE,
            &Modifiers::default(),
        );
        assert_eq!((notch.x, notch.y), (1, 2));
        assert_eq!((notch.wheel_delta_y, notch.wheel_tick_120ths_y), (120.0, 120.0));
        assert!(!notch.is_precise);

        // Ten units right on a touchpad.
        let swipe = wheel_event(
            ScrollDelta::Pixels(point(px(-30.0), px(0.0))),
            (0, 0),
            BUTTON_NONE,
            &Modifiers::default(),
        );
        assert!((swipe.wheel_delta_x - 40.0).abs() < 1e-9);
        assert!((swipe.wheel_tick_120ths_x - 120.0).abs() < 1e-9);
        assert!(swipe.is_precise);
    }

    #[test]
    fn positions() {
        let position = position_in_pane(point(px(110.0), px(41.0)), point(px(100.0), px(40.0)), 1.5);
        assert_eq!(position, (15, 1));
    }

    #[test]
    fn urls_and_searches() {
        for (text, url) in [
            (" example.com ", "https://example.com"),
            ("example.com/a?b", "https://example.com/a?b"),
            ("localhost:8000/a", "https://localhost:8000/a"),
            ("127.0.0.1", "https://127.0.0.1"),
            ("http://a", "http://a"),
            ("about:blank", "about:blank"),
        ] {
            assert_eq!(url_from_text(text).as_deref(), Some(url));
        }
        for text in [
            "",
            "ladybug",
            "what is example.com",
            "3.14",
            ".com",
            "std::fmt",
            "a.b:c",
        ] {
            assert_eq!(url_from_text(text), None, "{text}");
        }
        assert_eq!(search_url(" a+b é "), "https://duckduckgo.com/?q=a%2Bb+%C3%A9");
    }
}
