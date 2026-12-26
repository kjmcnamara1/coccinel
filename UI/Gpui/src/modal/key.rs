/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Riptide key notation parsing, canonical normalization, GPUI conversion, and key remapping.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use gpui::Keystroke;

use crate::contract::ConfigAccess;

/// Modifier flags normalized for Riptide key notation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl KeyModifiers {
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        meta: false,
    };

    pub fn is_empty(&self) -> bool {
        !self.ctrl && !self.alt && !self.shift && !self.meta
    }

    pub fn has_non_shift(&self) -> bool {
        self.ctrl || self.alt || self.meta
    }
}

/// Logical key identity independent of platform scancodes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyCode {
    Char(char),
    Escape,
    Return,
    Space,
    Tab,
    BackTab,
    BackSpace,
    Delete,
    Insert,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u8),
    Named(String),
}

/// Canonical Riptide keystroke used in keymaps, macros, and modal dispatch.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RiptideKey {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl RiptideKey {
    pub fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        Self { code, modifiers }.normalized()
    }

    pub fn from_char(c: char) -> Self {
        if c == ' ' {
            Self::new(KeyCode::Space, KeyModifiers::NONE)
        } else {
            Self::new(KeyCode::Char(c), KeyModifiers::NONE)
        }
    }

    pub fn is_special_or_modified(&self) -> bool {
        self.modifiers.has_non_shift() || !matches!(self.code, KeyCode::Char(_) | KeyCode::Space)
    }

    /// Returns the typed character when this key represents unmodified text input.
    pub fn as_text_char(&self) -> Option<char> {
        if self.modifiers.has_non_shift() || self.modifiers.shift {
            return None;
        }
        match self.code {
            KeyCode::Char(c) => Some(c),
            KeyCode::Space => Some(' '),
            _ => None,
        }
    }

    /// Canonicalizes modifier/key combinations according to Riptide rules.
    pub fn normalized(mut self) -> Self {
        match &mut self.code {
            KeyCode::BackTab => {
                if self.modifiers.has_non_shift() {
                    self.code = KeyCode::Tab;
                    self.modifiers.shift = true;
                } else {
                    self.modifiers = KeyModifiers::NONE;
                }
            }
            KeyCode::Tab => {
                if self.modifiers.shift && !self.modifiers.has_non_shift() {
                    self.code = KeyCode::BackTab;
                    self.modifiers = KeyModifiers::NONE;
                }
            }
            KeyCode::Char(c) => {
                if *c == ' ' {
                    self.code = KeyCode::Space;
                } else if self.modifiers.has_non_shift() {
                    if c.is_ascii_alphabetic() {
                        if c.is_ascii_uppercase() {
                            self.modifiers.shift = true;
                        }
                        *c = c.to_ascii_lowercase();
                    } else if !c.is_ascii_digit() {
                        // Shifted non-alphanumeric symbols (e.g. `<Ctrl-^>`) carry Shift inside the symbol.
                        self.modifiers.shift = false;
                    }
                } else if self.modifiers.shift {
                    if c.is_ascii_lowercase() {
                        *c = c.to_ascii_uppercase();
                    } else if c.is_lowercase() {
                        let mut upper = c.to_uppercase();
                        if let (Some(u), None) = (upper.next(), upper.next()) {
                            *c = u;
                        }
                    }
                    self.modifiers.shift = false;
                }
            }
            _ => {}
        }
        self
    }
}

impl fmt::Display for RiptideKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&format_key(self))
    }
}

/// Errors produced when parsing Riptide key notation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyParseError {
    Empty,
    UnterminatedAngleBracket(String),
    UnknownKey(String),
}

impl fmt::Display for KeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty key sequence"),
            Self::UnterminatedAngleBracket(raw) => write!(f, "unterminated angle bracket in key '{raw}'"),
            Self::UnknownKey(raw) => write!(f, "unknown key '{raw}'"),
        }
    }
}

impl Error for KeyParseError {}

/// Parses a single Riptide key specification (e.g. `j`, `G`, `<Ctrl-d>`, `<Ctrl-Shift-Tab>`).
pub fn parse_key(input: &str) -> Result<RiptideKey, KeyParseError> {
    if input.is_empty() {
        return Err(KeyParseError::Empty);
    }
    if let Some(rest) = input.strip_prefix('<') {
        if rest.is_empty() {
            return Err(KeyParseError::UnterminatedAngleBracket(input.to_owned()));
        }
        if let Some(inner) = rest.strip_suffix('>') {
            return parse_angle_token(inner, input);
        }
        return Err(KeyParseError::UnterminatedAngleBracket(input.to_owned()));
    }
    let mut chars = input.chars();
    let first = chars.next().ok_or(KeyParseError::Empty)?;
    if chars.next().is_some() {
        return Err(KeyParseError::UnknownKey(input.to_owned()));
    }
    Ok(RiptideKey::from_char(first))
}

/// Parses a Riptide key sequence (e.g. `gg`, `;y`, `<Space>po`, `<Ctrl-Shift-Tab>`).
pub fn parse_key_sequence(input: &str) -> Result<Vec<RiptideKey>, KeyParseError> {
    if input.is_empty() {
        return Err(KeyParseError::Empty);
    }
    let mut keys = Vec::new();
    let mut rest = input;
    while !rest.is_empty() {
        if let Some(after_open) = rest.strip_prefix('<') {
            let Some(mut close_idx) = after_open.find('>') else {
                return Err(KeyParseError::UnterminatedAngleBracket(rest.to_owned()));
            };
            // Support literal `>` inside `<Ctrl->>` or `<>>`.
            let inner_candidate = &after_open[..close_idx];
            if (inner_candidate.is_empty() || inner_candidate.ends_with('-'))
                && after_open.as_bytes().get(close_idx + 1) == Some(&b'>')
            {
                close_idx += 1;
            }
            let inner = &after_open[..close_idx];
            let full = &rest[..close_idx + 2];
            keys.push(parse_angle_token(inner, full)?);
            rest = &after_open[close_idx + 1..];
        } else {
            let ch = rest.chars().next().ok_or(KeyParseError::Empty)?;
            keys.push(RiptideKey::from_char(ch));
            rest = &rest[ch.len_utf8()..];
        }
    }
    Ok(keys)
}

fn parse_angle_token(inner: &str, raw: &str) -> Result<RiptideKey, KeyParseError> {
    if inner.is_empty() {
        return Err(KeyParseError::UnknownKey(raw.to_owned()));
    }
    let mut modifiers = KeyModifiers::NONE;
    let mut remaining = inner;
    while let Some(dash) = remaining.find('-') {
        if dash == 0 || dash == remaining.len() - 1 {
            break;
        }
        let prefix = &remaining[..dash];
        match prefix.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "c" => modifiers.ctrl = true,
            "alt" | "a" => modifiers.alt = true,
            "shift" | "s" => modifiers.shift = true,
            "meta" | "super" | "cmd" | "command" => modifiers.meta = true,
            _ => break,
        }
        remaining = &remaining[dash + 1..];
    }
    let code = parse_key_name(remaining).ok_or_else(|| KeyParseError::UnknownKey(raw.to_owned()))?;
    Ok(RiptideKey::new(code, modifiers))
}

fn parse_key_name(name: &str) -> Option<KeyCode> {
    if name.is_empty() {
        return None;
    }
    let mut chars = name.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        return Some(if ch == ' ' { KeyCode::Space } else { KeyCode::Char(ch) });
    }
    let lower = name.to_ascii_lowercase();
    if let Some(num_str) = lower.strip_prefix('f')
        && let Ok(num) = num_str.parse::<u8>()
        && (1..=24).contains(&num)
    {
        return Some(KeyCode::Function(num));
    }
    Some(match lower.as_str() {
        "escape" | "esc" => KeyCode::Escape,
        "return" | "enter" | "cr" => KeyCode::Return,
        "space" | "spc" => KeyCode::Space,
        "tab" => KeyCode::Tab,
        "backtab" | "back-tab" => KeyCode::BackTab,
        "backspace" | "bs" => KeyCode::BackSpace,
        "delete" | "del" => KeyCode::Delete,
        "insert" | "ins" => KeyCode::Insert,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" | "page_up" | "prior" => KeyCode::PageUp,
        "pagedown" | "pgdown" | "pgdn" | "page_down" | "next" => KeyCode::PageDown,
        "less" | "lt" => KeyCode::Char('<'),
        "greater" | "gt" => KeyCode::Char('>'),
        "bar" => KeyCode::Char('|'),
        "minus" | "dash" => KeyCode::Char('-'),
        "plus" => KeyCode::Char('+'),
        _ => return None,
    })
}

/// Formats a canonical `RiptideKey` into Riptide notation.
pub fn format_key(key: &RiptideKey) -> String {
    let key = key.clone().normalized();
    if key.modifiers.is_empty() {
        return match &key.code {
            KeyCode::Char('<') => "<less>".to_owned(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Escape => "<Escape>".to_owned(),
            KeyCode::Return => "<Return>".to_owned(),
            KeyCode::Space => "<Space>".to_owned(),
            KeyCode::Tab => "<Tab>".to_owned(),
            KeyCode::BackTab => "<BackTab>".to_owned(),
            KeyCode::BackSpace => "<BackSpace>".to_owned(),
            KeyCode::Delete => "<Delete>".to_owned(),
            KeyCode::Insert => "<Insert>".to_owned(),
            KeyCode::Up => "<Up>".to_owned(),
            KeyCode::Down => "<Down>".to_owned(),
            KeyCode::Left => "<Left>".to_owned(),
            KeyCode::Right => "<Right>".to_owned(),
            KeyCode::Home => "<Home>".to_owned(),
            KeyCode::End => "<End>".to_owned(),
            KeyCode::PageUp => "<PageUp>".to_owned(),
            KeyCode::PageDown => "<PageDown>".to_owned(),
            KeyCode::Function(n) => format!("<F{n}>"),
            KeyCode::Named(name) => format!("<{name}>"),
        };
    }

    let mut out = String::from("<");
    if key.modifiers.ctrl {
        out.push_str("Ctrl-");
    }
    if key.modifiers.alt {
        out.push_str("Alt-");
    }
    if key.modifiers.meta {
        out.push_str("Meta-");
    }
    if key.modifiers.shift {
        out.push_str("Shift-");
    }
    match &key.code {
        KeyCode::Char(c) => out.push(*c),
        KeyCode::Escape => out.push_str("Escape"),
        KeyCode::Return => out.push_str("Return"),
        KeyCode::Space => out.push_str("Space"),
        KeyCode::Tab => out.push_str("Tab"),
        KeyCode::BackTab => out.push_str("BackTab"),
        KeyCode::BackSpace => out.push_str("BackSpace"),
        KeyCode::Delete => out.push_str("Delete"),
        KeyCode::Insert => out.push_str("Insert"),
        KeyCode::Up => out.push_str("Up"),
        KeyCode::Down => out.push_str("Down"),
        KeyCode::Left => out.push_str("Left"),
        KeyCode::Right => out.push_str("Right"),
        KeyCode::Home => out.push_str("Home"),
        KeyCode::End => out.push_str("End"),
        KeyCode::PageUp => out.push_str("PageUp"),
        KeyCode::PageDown => out.push_str("PageDown"),
        KeyCode::Function(n) => out.push_str(&format!("F{n}")),
        KeyCode::Named(name) => out.push_str(name),
    }
    out.push('>');
    out
}

/// Formats a sequence of canonical `RiptideKey` values into Riptide notation.
pub fn format_key_sequence(keys: &[RiptideKey]) -> String {
    let mut out = String::new();
    for key in keys {
        out.push_str(&format_key(key));
    }
    out
}

/// Converts a GPUI `Keystroke` and separately tracked Shift state into a canonical `RiptideKey`.
/// Returns `None` for bare modifier presses or unrecognized non-character keys.
pub fn from_gpui_keystroke(keystroke: &Keystroke, is_shift_held: bool) -> Option<RiptideKey> {
    let key_lower = keystroke.key.to_ascii_lowercase();
    if matches!(
        key_lower.as_str(),
        "shift" | "control" | "ctrl" | "alt" | "super" | "meta" | "platform" | "capslock" | "numlock" | "scrolllock"
    ) {
        return None;
    }

    let modifiers = KeyModifiers {
        ctrl: keystroke.modifiers.control,
        alt: keystroke.modifiers.alt,
        shift: is_shift_held || keystroke.modifiers.shift,
        meta: keystroke.modifiers.platform,
    };

    if let Some(code) = gpui_named_key(&key_lower) {
        return Some(RiptideKey::new(code, modifiers));
    }

    let single_key_char = single_char(&keystroke.key);
    let typed_char = keystroke
        .key_char
        .as_deref()
        .and_then(single_char)
        .filter(|c| !c.is_control());

    if modifiers.has_non_shift() {
        let ch = single_key_char.or(typed_char)?;
        let code = if ch == ' ' { KeyCode::Space } else { KeyCode::Char(ch) };
        return Some(RiptideKey::new(code, modifiers));
    }

    if let Some(ch) = typed_char {
        let code = if ch == ' ' { KeyCode::Space } else { KeyCode::Char(ch) };
        return Some(RiptideKey::new(code, KeyModifiers::NONE));
    }

    if let Some(ch) = single_key_char {
        let code = if ch == ' ' { KeyCode::Space } else { KeyCode::Char(ch) };
        return Some(RiptideKey::new(code, modifiers));
    }

    None
}

fn gpui_named_key(name: &str) -> Option<KeyCode> {
    if let Some(num_str) = name.strip_prefix('f')
        && let Ok(num) = num_str.parse::<u8>()
        && (1..=24).contains(&num)
    {
        return Some(KeyCode::Function(num));
    }
    Some(match name {
        "escape" | "esc" => KeyCode::Escape,
        "enter" | "return" => KeyCode::Return,
        "space" | " " => KeyCode::Space,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "backspace" => KeyCode::BackSpace,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdown" | "pgdn" => KeyCode::PageDown,
        _ => return None,
    })
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// Applies a single non-recursive pass of `bindings.key_mappings` remapping.
/// Map keys and values are parsed into canonical `RiptideKey`s so aliases like `<C-[>` and `<Ctrl-[>` both match.
pub fn remap_key_with_map(key: &RiptideKey, mappings: &BTreeMap<String, String>) -> RiptideKey {
    let canonical = key.clone().normalized();
    for (from_raw, to_raw) in mappings {
        if let Ok(from_key) = parse_key(from_raw)
            && from_key == canonical
            && let Ok(to_key) = parse_key(to_raw)
        {
            return to_key;
        }
    }
    canonical
}

/// Applies `bindings.key_mappings` from configuration (preferring URL-scoped values).
pub fn remap_key(key: &RiptideKey, config: &dyn ConfigAccess, url: &str) -> RiptideKey {
    let setting = config
        .get_for_url("bindings.key_mappings", url)
        .or_else(|| config.get("bindings.key_mappings"));
    if let Some(map) = setting.as_ref().and_then(|value| value.as_string_map()) {
        remap_key_with_map(key, map)
    } else {
        key.clone().normalized()
    }
}

#[cfg(test)]
mod tests {
    use gpui::Modifiers;

    use super::*;

    #[test]
    fn parse_and_format_single_and_special_keys() {
        let cases = [
            ("j", "j"),
            ("G", "G"),
            (":", ":"),
            ("/", "/"),
            ("?", "?"),
            (";", ";"),
            ("0", "0"),
            ("$", "$"),
            ("`", "`"),
            ("'", "'"),
            ("@", "@"),
            ("<Ctrl-d>", "<Ctrl-d>"),
            ("<C-x>", "<Ctrl-x>"),
            ("<Ctrl-Shift-Tab>", "<Ctrl-Shift-Tab>"),
            ("<Alt-1>", "<Alt-1>"),
            ("<Shift-Escape>", "<Shift-Escape>"),
            ("<Shift-g>", "G"),
            ("<Escape>", "<Escape>"),
            ("<Esc>", "<Escape>"),
            ("<Return>", "<Return>"),
            ("<CR>", "<Return>"),
            ("<Space>", "<Space>"),
            ("<Tab>", "<Tab>"),
            ("<BackTab>", "<BackTab>"),
            ("<Shift-Tab>", "<BackTab>"),
            ("<BackSpace>", "<BackSpace>"),
            ("<BS>", "<BackSpace>"),
            ("<Delete>", "<Delete>"),
            ("<Up>", "<Up>"),
            ("<Down>", "<Down>"),
            ("<Left>", "<Left>"),
            ("<Right>", "<Right>"),
            ("<Home>", "<Home>"),
            ("<End>", "<End>"),
            ("<PageUp>", "<PageUp>"),
            ("<PgUp>", "<PageUp>"),
            ("<PageDown>", "<PageDown>"),
            ("<PgDown>", "<PageDown>"),
            ("<Ctrl-->", "<Ctrl-->"),
            ("<Ctrl->>", "<Ctrl->>"),
            ("<Ctrl-^>", "<Ctrl-^>"),
            ("<Ctrl-[>", "<Ctrl-[>"),
            ("<less>", "<less>"),
            ("<Ctrl-B>", "<Ctrl-Shift-b>"),
        ];
        for (input, expected) in cases {
            let parsed = parse_key(input).unwrap_or_else(|e| panic!("failed to parse {input}: {e}"));
            let formatted = format_key(&parsed);
            assert_eq!(formatted, expected, "input={input}");
            let reparsed = parse_key(&formatted).unwrap_or_else(|e| panic!("failed to reparse {formatted}: {e}"));
            assert_eq!(reparsed, parsed, "round-trip mismatch for {input}");
        }
        for n in 1..=12 {
            let spec = format!("<F{n}>");
            let parsed = parse_key(&spec).unwrap();
            assert_eq!(format_key(&parsed), spec);
            assert_eq!(parsed.code, KeyCode::Function(n));
        }
    }

    #[test]
    fn parse_and_format_multi_key_sequences() {
        for seq in [
            "gg",
            "gt",
            "gT",
            "gi",
            "go",
            "gO",
            "yy",
            "yt",
            "yd",
            "ym",
            "ys",
            "pp",
            "pP",
            "sv",
            "ss",
            "sh",
            "sj",
            "sk",
            "sl",
            "sH",
            "sJ",
            "sK",
            "sL",
            "sc",
            "so",
            "sf",
            ";y",
            ";i",
            ";r",
            ";t",
            ";I",
            ";d",
            "]]",
            "[[",
            "<Space>po",
            "<Ctrl-w>j",
        ] {
            let parsed = parse_key_sequence(seq).unwrap_or_else(|e| panic!("failed on {seq}: {e}"));
            assert_eq!(format_key_sequence(&parsed), seq);
        }
        assert_eq!(parse_key_sequence("<Ctrl->>j").unwrap().len(), 2);
        assert!(parse_key_sequence("").is_err());
        assert!(parse_key_sequence("<Ctrl-").is_err());
    }

    #[test]
    fn gpui_keystroke_conversion() {
        let shift_colon = Keystroke {
            modifiers: Modifiers::default(),
            key: ":".to_owned(),
            key_char: Some(":".to_owned()),
        };
        assert_eq!(from_gpui_keystroke(&shift_colon, true).unwrap().to_string(), ":");

        let shift_g = Keystroke {
            modifiers: Modifiers::default(),
            key: "g".to_owned(),
            key_char: None,
        };
        assert_eq!(from_gpui_keystroke(&shift_g, true).unwrap().to_string(), "G");

        let ctrl_shift_tab = Keystroke {
            modifiers: Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            key: "tab".to_owned(),
            key_char: None,
        };
        assert_eq!(
            from_gpui_keystroke(&ctrl_shift_tab, false).unwrap().to_string(),
            "<Ctrl-Shift-Tab>"
        );

        let shift_esc = Keystroke {
            modifiers: Modifiers::default(),
            key: "escape".to_owned(),
            key_char: None,
        };
        assert_eq!(
            from_gpui_keystroke(&shift_esc, true).unwrap().to_string(),
            "<Shift-Escape>"
        );

        let ctrl_caret = Keystroke {
            modifiers: Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            key: "^".to_owned(),
            key_char: Some("^".to_owned()),
        };
        assert_eq!(from_gpui_keystroke(&ctrl_caret, true).unwrap().to_string(), "<Ctrl-^>");

        let bare_shift = Keystroke {
            modifiers: Modifiers::default(),
            key: "shift".to_owned(),
            key_char: None,
        };
        assert!(from_gpui_keystroke(&bare_shift, true).is_none());
    }

    #[test]
    fn remap_handles_aliases_without_chaining() {
        let mut map = BTreeMap::new();
        map.insert("<C-[>".to_owned(), "<Escape>".to_owned());
        map.insert("<Escape>".to_owned(), "j".to_owned());
        let ctrl_bracket = parse_key("<Ctrl-[>").unwrap();
        assert_eq!(remap_key_with_map(&ctrl_bracket, &map), parse_key("<Escape>").unwrap());
    }
}

#[cfg(test)]
mod key_tests;
