/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Shared contracts between the config, modal, page-bridge, Lua runtime, and chrome modules.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::types::ViewId;

/// All twelve modal interaction modes supported by Riptide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Command,
    Passthrough,
    Hint,
    Prompt,
    YesNo,
    SetMark,
    JumpMark,
    RecordMacro,
    RunMacro,
    Caret,
}

impl Mode {
    pub const ALL: [Self; 12] = [
        Self::Normal,
        Self::Insert,
        Self::Command,
        Self::Passthrough,
        Self::Hint,
        Self::Prompt,
        Self::YesNo,
        Self::SetMark,
        Self::JumpMark,
        Self::RecordMacro,
        Self::RunMacro,
        Self::Caret,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Insert => "insert",
            Self::Command => "command",
            Self::Passthrough => "passthrough",
            Self::Hint => "hint",
            Self::Prompt => "prompt",
            Self::YesNo => "yesno",
            Self::SetMark => "set_mark",
            Self::JumpMark => "jump_mark",
            Self::RecordMacro => "record_macro",
            Self::RunMacro => "run_macro",
            Self::Caret => "caret",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "insert" => Some(Self::Insert),
            "command" | "cmdline" => Some(Self::Command),
            "passthrough" => Some(Self::Passthrough),
            "hint" | "hints" => Some(Self::Hint),
            "prompt" => Some(Self::Prompt),
            "yesno" | "yes_no" => Some(Self::YesNo),
            "set_mark" | "set-mark" => Some(Self::SetMark),
            "jump_mark" | "jump-mark" => Some(Self::JumpMark),
            "record_macro" | "record-macro" => Some(Self::RecordMacro),
            "run_macro" | "run-macro" => Some(Self::RunMacro),
            "caret" => Some(Self::Caret),
            _ => None,
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Insert => "INSERT",
            Self::Command => "COMMAND",
            Self::Passthrough => "PASSTHROUGH",
            Self::Hint => "HINT",
            Self::Prompt => "PROMPT",
            Self::YesNo => "CONFIRM",
            Self::SetMark => "SET MARK",
            Self::JumpMark => "JUMP MARK",
            Self::RecordMacro => "REC MACRO",
            Self::RunMacro => "RUN MACRO",
            Self::Caret => "CARET",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed value stored for any Riptide-compatible configuration setting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    StringList(Vec<String>),
    StringMap(BTreeMap<String, String>),
}

impl SettingValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(value) => Some(*value),
            Self::Int(value) => Some(*value as f64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value.as_str()),
            _ => None,
        }
    }

    pub fn as_string_list(&self) -> Option<&[String]> {
        match self {
            Self::StringList(value) => Some(value.as_slice()),
            _ => None,
        }
    }

    pub fn as_string_map(&self) -> Option<&BTreeMap<String, String>> {
        match self {
            Self::StringMap(value) => Some(value),
            _ => None,
        }
    }

    pub fn to_display_string(&self) -> String {
        match self {
            Self::Bool(value) => value.to_string(),
            Self::Int(value) => value.to_string(),
            Self::Float(value) => value.to_string(),
            Self::String(value) => value.clone(),
            Self::StringList(values) => {
                let items: Vec<&str> = values.iter().map(String::as_str).collect();
                format!("[{}]", items.join(", "))
            }
            Self::StringMap(map) => {
                let pairs: Vec<String> = map.iter().map(|(k, v)| format!("{k}={v}")).collect();
                format!("{{{}}}", pairs.join(", "))
            }
        }
    }
}

/// Parses `#rgb`, `#rrggbb`, `#rrggbbaa`, `"white"`, `"black"`, or `"transparent"` into `0xRRGGBBAA`.
pub fn parse_hex_color(input: &str) -> Option<u32> {
    let text = input.trim().to_ascii_lowercase();
    match text.as_str() {
        "white" => return Some(0xffff_ffff),
        "black" => return Some(0x0000_00ff),
        "transparent" => return Some(0x0000_0000),
        _ => {}
    }
    let hex = text.strip_prefix('#')?;
    // `from_str_radix` accepts a leading `+`, and byte slicing below panics on multibyte input.
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let expand = |digit: &str| u32::from_str_radix(digit, 16).ok().map(|v| (v << 4) | v);
            let r = expand(&hex[0..1])?;
            let g = expand(&hex[1..2])?;
            let b = expand(&hex[2..3])?;
            Some((r << 24) | (g << 16) | (b << 8) | 0xff)
        }
        6 => {
            let rgb = u32::from_str_radix(hex, 16).ok()?;
            Some((rgb << 8) | 0xff)
        }
        8 => u32::from_str_radix(hex, 16).ok(),
        _ => None,
    }
}

/// Core named palette of a theme, with all colors encoded as `0xRRGGBBAA`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub base: u32,
    pub surface: u32,
    pub surface2: u32,
    pub surface3: u32,
    pub fg: u32,
    pub muted: u32,
    pub accent: u32,
    pub yellow: u32,
    pub red: u32,
    pub green: u32,
    pub blue: u32,
    pub orange: u32,
}

/// Fully resolved chrome theme colors (all `0xRRGGBBAA` for `gpui::rgba`) and layout metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedTheme {
    pub name: String,
    pub is_dark: bool,
    pub palette: ThemePalette,

    pub window_bg: u32,
    pub page_bg: u32,
    pub frame_border: u32,
    pub split_divider: u32,
    pub split_active_border: u32,
    pub scrim: u32,

    pub tab_bar_bg: u32,
    pub tab_bg: u32,
    pub tab_even_bg: u32,
    pub tab_fg: u32,
    pub tab_hover_bg: u32,
    pub tab_selected_bg: u32,
    pub tab_selected_fg: u32,
    pub tab_selected_accent: u32,
    pub tab_pinned_bg: u32,
    pub tab_pinned_fg: u32,
    pub tab_indicator_start: u32,
    pub tab_indicator_error: u32,

    pub toolbar_bg: u32,
    pub field_bg: u32,
    pub field_border: u32,
    pub field_focus_border: u32,
    pub text: u32,
    pub muted: u32,
    pub icon: u32,
    pub disabled: u32,
    pub hover: u32,
    pub accent: u32,
    pub accent_soft: u32,

    pub status_normal_bg: u32,
    pub status_normal_fg: u32,
    pub status_insert_bg: u32,
    pub status_insert_fg: u32,
    pub status_passthrough_bg: u32,
    pub status_passthrough_fg: u32,
    pub status_caret_bg: u32,
    pub status_caret_fg: u32,
    pub status_command_bg: u32,
    pub status_command_fg: u32,
    pub status_hint_bg: u32,
    pub status_hint_fg: u32,
    pub status_private_bg: u32,
    pub status_private_fg: u32,
    pub status_url_http: u32,
    pub status_url_https: u32,
    pub status_url_hover: u32,
    pub status_url_error: u32,

    pub msg_info_bg: u32,
    pub msg_info_fg: u32,
    pub msg_warning_bg: u32,
    pub msg_warning_fg: u32,
    pub msg_error_bg: u32,
    pub msg_error_fg: u32,

    pub overlay_bg: u32,
    pub overlay_border: u32,
    pub completion_bg: u32,
    pub completion_odd_bg: u32,
    pub completion_fg: u32,
    pub completion_desc_fg: u32,
    pub completion_match_fg: u32,
    pub completion_category_bg: u32,
    pub completion_category_fg: u32,
    pub completion_selected_bg: u32,
    pub completion_selected_fg: u32,

    pub hint_bg: u32,
    pub hint_fg: u32,
    pub hint_border: u32,
    pub hint_match_fg: u32,

    pub prompt_bg: u32,
    pub prompt_fg: u32,
    pub prompt_border: u32,
    pub prompt_key_bg: u32,
    pub keyhint_suffix_fg: u32,

    pub caret_cursor: u32,
    pub caret_selection: u32,

    pub font_family: String,
    pub font_size: f32,
    pub tab_radius: f32,
    pub overlay_radius: f32,
    pub hint_radius: f32,
    pub page_inset: f32,
}

impl Default for ResolvedTheme {
    fn default() -> Self {
        let palette = ThemePalette {
            base: 0x1112_16ff,
            surface: 0x181a_20ff,
            surface2: 0x2225_2eff,
            surface3: 0x2c30_3cff,
            fg: 0xedef_f5ff,
            muted: 0x9aa2_b5ff,
            accent: 0x7aa2_f7ff,
            yellow: 0xe0af_68ff,
            red: 0xf776_8eff,
            green: 0x9ece_6aff,
            blue: 0x7dcf_ffff,
            orange: 0xff9e_64ff,
        };
        Self {
            name: "coccinel".to_owned(),
            is_dark: true,
            palette,

            window_bg: palette.base,
            page_bg: 0x1618_1eff,
            frame_border: 0xffff_ff18,
            split_divider: 0x1112_16ff,
            split_active_border: 0x7aa2_f7aa,
            scrim: 0x0000_0055,

            tab_bar_bg: 0x1416_1bff,
            tab_bg: 0x0000_0000,
            tab_even_bg: 0xffff_ff05,
            tab_fg: 0xb0b8_caff,
            tab_hover_bg: 0xffff_ff10,
            tab_selected_bg: 0x262b_38ff,
            tab_selected_fg: palette.fg,
            tab_selected_accent: palette.accent,
            tab_pinned_bg: 0x1f23_2dff,
            tab_pinned_fg: 0xd0d6_e5ff,
            tab_indicator_start: palette.accent,
            tab_indicator_error: palette.red,

            toolbar_bg: 0x181a_20ff,
            field_bg: 0xffff_ff0d,
            field_border: 0xffff_ff16,
            field_focus_border: 0x7aa2_f7cc,
            text: palette.fg,
            muted: palette.muted,
            icon: 0xd2d8_e6ff,
            disabled: 0x565d_6eff,
            hover: 0xffff_ff12,
            accent: palette.accent,
            accent_soft: 0x7aa2_f729,

            status_normal_bg: 0x181a_20ff,
            status_normal_fg: 0xc8cf_deff,
            status_insert_bg: 0x9ece_6aff,
            status_insert_fg: 0x1112_16ff,
            status_passthrough_bg: 0xff9e_64ff,
            status_passthrough_fg: 0x1112_16ff,
            status_caret_bg: 0xbb9a_f7ff,
            status_caret_fg: 0x1112_16ff,
            status_command_bg: 0x7aa2_f7ff,
            status_command_fg: 0x1112_16ff,
            status_hint_bg: 0xe0af_68ff,
            status_hint_fg: 0x1112_16ff,
            status_private_bg: 0xb48e_adff,
            status_private_fg: 0x1e1f_26ff,
            status_url_http: palette.orange,
            status_url_https: palette.green,
            status_url_hover: palette.blue,
            status_url_error: palette.red,

            msg_info_bg: 0x2227_36ff,
            msg_info_fg: palette.fg,
            msg_warning_bg: 0x3b2f_1eff,
            msg_warning_fg: palette.yellow,
            msg_error_bg: 0x3d20_28ff,
            msg_error_fg: palette.red,

            overlay_bg: 0x1b1e_26ee,
            overlay_border: 0xffff_ff22,
            completion_bg: 0x1b1e_26ff,
            completion_odd_bg: 0x1f23_2cff,
            completion_fg: palette.fg,
            completion_desc_fg: palette.muted,
            completion_match_fg: palette.accent,
            completion_category_bg: 0x2529_36ff,
            completion_category_fg: 0xbac3_d8ff,
            completion_selected_bg: 0x2e3e_66ff,
            completion_selected_fg: 0xffff_ffff,

            hint_bg: 0xe0af_68f2,
            hint_fg: 0x1112_16ff,
            hint_border: 0x1112_16aa,
            hint_match_fg: 0xb91c_1cff,

            prompt_bg: 0x1e21_2bff,
            prompt_fg: palette.fg,
            prompt_border: 0xffff_ff26,
            prompt_key_bg: 0x2d33_44ff,
            keyhint_suffix_fg: palette.accent,

            caret_cursor: palette.accent,
            caret_selection: 0x7aa2_f748,

            font_family: "sans-serif".to_owned(),
            font_size: 13.0,
            tab_radius: 9.0,
            overlay_radius: 14.0,
            hint_radius: 4.0,
            page_inset: 6.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabPosition {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabShow {
    #[default]
    Always,
    Never,
    Multiple,
    Switching,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatusbarPosition {
    Top,
    #[default]
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatusbarShow {
    #[default]
    Always,
    Never,
    InMode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayPosition {
    #[default]
    Floating,
    Center,
    Docked,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PromptPosition {
    #[default]
    Bottom,
    Center,
    Docked,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OpenTarget {
    #[default]
    Current,
    Tab,
    TabBg,
    Window,
    Private,
}

/// Decoded favicon image in BGRA8888 pixel order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaviconBitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Workspace grouping tabs in the sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub accent: u32,
}

/// Summary of one tab passed from shell state to the chrome renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabSummary {
    pub index: usize,
    pub view: ViewId,
    pub title: String,
    pub url: String,
    pub is_active: bool,
    pub is_pinned: bool,
    pub is_loading: bool,
    pub is_muted: bool,
    pub is_playing_audio: bool,
    pub is_private: bool,
    pub has_error: bool,
    pub is_asking: bool,
    pub blocked_count: usize,
    pub zoom_percent: u32,
    pub workspace_id: u64,
    pub favicon: Option<FaviconBitmap>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitDirection {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SplitNode {
    Leaf(ViewId),
    Split {
        direction: SplitDirection,
        ratio: f32,
        first: Box<SplitNode>,
        second: Box<SplitNode>,
    },
}

/// Rectangle in viewport-relative CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CssRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HintGroup {
    #[default]
    All,
    Links,
    Inputs,
    Images,
    Media,
    Custom(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HintTarget {
    #[default]
    Normal,
    Tab,
    TabBg,
    TabFg,
    Window,
    Private,
    Yank,
    YankPrimary,
    Download,
    Hover,
    RightClick,
    Delete,
    LuaCallback(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct HintBadge {
    pub node_id: i64,
    pub label: String,
    pub matched_len: usize,
    pub rect: CssRect,
    pub text: String,
    pub url: Option<String>,
    pub is_editable: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CaretOverlay {
    pub caret_rect: CssRect,
    pub selection_rects: Vec<CssRect>,
    pub is_selecting: bool,
    pub is_line_mode: bool,
    pub current_text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageLevel {
    #[default]
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusMessage {
    pub level: MessageLevel,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionItem {
    pub category: String,
    pub label: String,
    pub detail: String,
    pub value: String,
    pub timestamp: Option<String>,
    pub marked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyhintEntry {
    pub suffix: String,
    pub desc: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HighlightKind {
    #[default]
    Normal,
    Title,
    Muted,
    Accent,
    Match,
    Url,
    Key,
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyledSpan {
    pub text: String,
    pub highlight: HighlightKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FloatPosition {
    #[default]
    Center,
    Top,
    Bottom,
    TopRight,
    BottomRight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelSide {
    #[default]
    Left,
    Right,
    Bottom,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FloatOverlay {
    pub id: u64,
    pub plugin: Option<String>,
    pub title: Option<String>,
    pub lines: Vec<Vec<StyledSpan>>,
    pub width_chars: usize,
    pub position: FloatPosition,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PanelOverlay {
    pub id: u64,
    pub plugin: Option<String>,
    pub title: Option<String>,
    pub lines: Vec<Vec<StyledSpan>>,
    pub side: PanelSide,
    pub size_px: f32,
    pub cursor_line: usize,
    pub is_focused: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectOverlay {
    pub id: u64,
    pub prompt: String,
    pub items: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputOverlay {
    pub id: u64,
    pub prompt: String,
    pub text: String,
    pub secret: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilePickerOverlay {
    pub id: u64,
    pub prompt: String,
    pub dir: String,
    pub multiple: bool,
    pub folder: bool,
    pub entries: Vec<String>,
    pub marked: Vec<usize>,
    pub selected: usize,
}

/// All events exposed to Lua via `rt.on(event, ...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LuaEvent {
    Startup,
    Quit,
    LoadStarted,
    LoadFinished,
    UrlChanged,
    TitleChanged,
    PageError,
    TabOpened,
    TabClosed,
    TabMoved,
    TabSelected,
    WindowOpened,
    WindowClosed,
    FocusGained,
    FocusLost,
    ModeChanged,
    InsertEntered,
    Command,
    CommandBefore,
    Key,
    SettingChanged,
    ThemeChanged,
    PromptShown,
    PermissionAnswered,
    DownloadStarted,
    DownloadFinished,
    Fileselect,
}

impl LuaEvent {
    pub const ALL: [Self; 27] = [
        Self::Startup,
        Self::Quit,
        Self::LoadStarted,
        Self::LoadFinished,
        Self::UrlChanged,
        Self::TitleChanged,
        Self::PageError,
        Self::TabOpened,
        Self::TabClosed,
        Self::TabMoved,
        Self::TabSelected,
        Self::WindowOpened,
        Self::WindowClosed,
        Self::FocusGained,
        Self::FocusLost,
        Self::ModeChanged,
        Self::InsertEntered,
        Self::Command,
        Self::CommandBefore,
        Self::Key,
        Self::SettingChanged,
        Self::ThemeChanged,
        Self::PromptShown,
        Self::PermissionAnswered,
        Self::DownloadStarted,
        Self::DownloadFinished,
        Self::Fileselect,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Quit => "quit",
            Self::LoadStarted => "load_started",
            Self::LoadFinished => "load_finished",
            Self::UrlChanged => "url_changed",
            Self::TitleChanged => "title_changed",
            Self::PageError => "page_error",
            Self::TabOpened => "tab_opened",
            Self::TabClosed => "tab_closed",
            Self::TabMoved => "tab_moved",
            Self::TabSelected => "tab_selected",
            Self::WindowOpened => "window_opened",
            Self::WindowClosed => "window_closed",
            Self::FocusGained => "focus_gained",
            Self::FocusLost => "focus_lost",
            Self::ModeChanged => "mode_changed",
            Self::InsertEntered => "insert_entered",
            Self::Command => "command",
            Self::CommandBefore => "command_before",
            Self::Key => "key",
            Self::SettingChanged => "setting_changed",
            Self::ThemeChanged => "theme_changed",
            Self::PromptShown => "prompt_shown",
            Self::PermissionAnswered => "permission_answered",
            Self::DownloadStarted => "download_started",
            Self::DownloadFinished => "download_finished",
            Self::Fileselect => "fileselect",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|event| event.as_str() == name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LuaTabInfo {
    pub index: usize,
    pub title: String,
    pub url: String,
    pub current: bool,
    pub pinned: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LuaHostSnapshot {
    pub url: String,
    pub title: String,
    pub mode: Mode,
    pub count: Option<u32>,
    pub tabs: Vec<LuaTabInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeSpec {
    #[serde(default)]
    pub palette: BTreeMap<String, String>,
    #[serde(default)]
    pub colors: BTreeMap<String, String>,
}

/// Actions emitted by the Lua runtime to be executed by the browser host.
#[derive(Clone, Debug, PartialEq)]
pub enum LuaAction {
    SetSetting {
        name: String,
        value: SettingValue,
        pattern: Option<String>,
    },
    DefineTheme {
        name: String,
        spec: ThemeSpec,
    },
    BindKey {
        mode: Mode,
        keys: String,
        command: String,
        desc: Option<String>,
        pattern: Option<String>,
    },
    UnbindKey {
        mode: Mode,
        keys: String,
    },
    RegisterCommand {
        name: String,
        desc: String,
    },
    RunCommand(String),
    OpenUrl {
        url: String,
        target: OpenTarget,
    },
    EnterMode {
        mode: Mode,
        frame: Option<String>,
    },
    SelectTab(usize),
    CloseTab(usize),
    MoveTab {
        from: usize,
        to: usize,
    },
    Notify {
        text: String,
        level: MessageLevel,
    },
    AnswerFileselect {
        id: String,
        paths: Option<Vec<String>>,
    },
    UiSelect {
        id: u64,
        prompt: String,
        items: Vec<String>,
    },
    UiInput {
        id: u64,
        prompt: String,
        default: String,
        secret: bool,
    },
    UiPickFiles {
        id: u64,
        prompt: String,
        dir: Option<String>,
        multiple: bool,
        folder: bool,
        extensions: Vec<String>,
    },
    UiFloatOpen(FloatOverlay),
    UiFloatUpdate(FloatOverlay),
    UiFloatClose(u64),
    UiPanelOpen(PanelOverlay),
    UiPanelUpdate(PanelOverlay),
    UiPanelFocus(u64),
    UiPanelClose(u64),
    UiPageOpen {
        id: u64,
        plugin: String,
        path: String,
        where_at: String,
        side: PanelSide,
        size_px: f32,
        width: Option<u32>,
        height: Option<u32>,
        position: String,
    },
    UiPageSend {
        id: u64,
        name: String,
        data_json: String,
    },
    UiPageResize {
        id: u64,
        width: u32,
        height: u32,
    },
    UiPageClose(u64),
    UiCss {
        plugin: String,
        css: Option<String>,
    },
    PageType(String),
    PageKey(String),
    PageFillLogin {
        host: String,
        username: Option<String>,
        password: Option<String>,
        submit: bool,
    },
    PageEval {
        request_id: u64,
        code: String,
        frame: Option<String>,
    },
    PageCss(String),
    PageSelection {
        request_id: u64,
    },
    PageHint {
        request_id: u64,
        selector: String,
    },
    QueryHistory {
        request_id: u64,
        pattern: String,
    },
    QueryBookmarks {
        request_id: u64,
    },
    QueryQuickmarks {
        request_id: u64,
    },
    SetBookmarks {
        request_id: Option<u64>,
        items: Vec<(String, String)>,
    },
    SetQuickmarks {
        request_id: Option<u64>,
        items: Vec<(String, String)>,
    },
}

/// Decoupled read/write access to browser configuration for modal, Lua, and chrome modules.
pub trait ConfigAccess {
    fn get(&self, name: &str) -> Option<SettingValue>;
    fn get_for_url(&self, name: &str, url: &str) -> Option<SettingValue>;
    fn set(&mut self, name: &str, value: SettingValue, pattern: Option<&str>) -> anyhow::Result<()>;
    fn theme(&self) -> ResolvedTheme;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_round_trip() {
        for mode in Mode::ALL {
            assert_eq!(Mode::from_name(mode.as_str()), Some(mode));
        }
        assert_eq!(Mode::from_name("cmdline"), Some(Mode::Command));
        assert_eq!(Mode::from_name("nonexistent"), None);
    }

    #[test]
    fn hex_color_parsing() {
        assert_eq!(parse_hex_color("#fff"), Some(0xffff_ffff));
        assert_eq!(parse_hex_color("#7aa2f7"), Some(0x7aa2_f7ff));
        assert_eq!(parse_hex_color("#7aa2f780"), Some(0x7aa2_f780));
        assert_eq!(parse_hex_color("white"), Some(0xffff_ffff));
        assert_eq!(parse_hex_color("black"), Some(0x0000_00ff));
        assert_eq!(parse_hex_color("transparent"), Some(0x0000_0000));
        assert_eq!(parse_hex_color("not-a-color"), None);
    }

    #[test]
    fn lua_event_round_trip() {
        for event in LuaEvent::ALL {
            assert_eq!(LuaEvent::from_name(event.as_str()), Some(event));
        }
        assert_eq!(LuaEvent::from_name("unknown"), None);
    }
}
