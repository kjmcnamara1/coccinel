/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Fret modal status bar with configurable widget ordering and pure clock formatting.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyElement, Bounds, Context, Entity, FontWeight, ObjectFit, Pixels, div, img, px};

use super::favicon::monogram_letter;
use super::{ActionHandler, ChromeAction, ExtensionActionChip};
use crate::contract::{MessageLevel, Mode, ResolvedTheme, StatusMessage, StatusbarPosition, StatusbarShow};
use crate::ui::text_field::TextField;
use crate::ui::theme::{color, color_with_alpha, message_colors, meta_font_size, mode_colors, url_color};

/// Dynamic state consumed by the modal status bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusbarData {
    pub status_message: Option<StatusMessage>,
    pub hovered_url: Option<String>,
    pub active_url: String,
    pub active_title: String,
    pub has_error: bool,
    pub recording_macro: Option<char>,
    pub count: Option<u32>,
    pub partial_keys: String,
    pub downloads_text: Option<String>,
    pub blocked_count: usize,
    pub is_muted: bool,
    pub is_playing_audio: bool,
    pub is_sharing: bool,
    pub zoom_percent: u32,
    pub search_match: Option<(usize, usize)>,
    pub scroll_percent: Option<u8>,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub active_tab_index: usize,
    pub total_tabs: usize,
    pub load_progress: Option<u8>,
    pub is_loading: bool,
    pub clock_override: Option<String>,
    /// The clock's offset from UTC; the system time zone if none.
    pub tz_offset_secs: Option<i32>,
    pub lua_widgets: BTreeMap<String, String>,
}

/// Visual tone for a rendered statusbar widget chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetTone {
    Muted,
    Normal,
    Accent,
    Success,
    Warning,
    Error,
}

/// Resolved widget ready to render on the right side of the statusbar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedWidget {
    pub id: String,
    pub text: String,
    pub tone: WidgetTone,
}

/// Returns whether the statusbar should be shown for the current mode and visibility setting.
pub fn should_show_statusbar(show: StatusbarShow, mode: Mode, has_message: bool, is_fullscreen: bool) -> bool {
    if is_fullscreen {
        return false;
    }
    match show {
        StatusbarShow::Always => true,
        StatusbarShow::Never => false,
        StatusbarShow::InMode => mode != Mode::Normal || has_message,
    }
}

/// Formats the mode pill label, honoring private mode and macro recording registers.
pub fn mode_pill_label(mode: Mode, is_private: bool, recording_macro: Option<char>) -> String {
    if let Some(reg) = recording_macro {
        return format!("REC @{reg}");
    }
    if mode == Mode::Normal && is_private {
        return "PRIVATE".to_owned();
    }
    mode.display_label().to_owned()
}

/// Resolves the ordered list of statusbar widget specs into display chips.
///
/// Supported specs: `mode`, `keypress`, `search_match`, `url`, `history`, `refresh`, `block`,
/// `blocked`, `extensions`, `close`, `downloads`, `muted`, `media`, `sharing`, `zoom`, `scroll`,
/// `scroll_raw`, `tabs`, `progress`, `clock`, `clock:<fmt>`, `text:<literal>`, and `lua:<name>`.
pub fn resolve_statusbar_widgets(widgets: &[String], data: &StatusbarData) -> Vec<RenderedWidget> {
    let mut out = Vec::new();
    for spec in widgets {
        let trimmed = spec.trim();
        let resolved = if let Some(literal) = trimmed.strip_prefix("text:") {
            (!literal.is_empty()).then(|| RenderedWidget {
                id: trimmed.to_owned(),
                text: literal.to_owned(),
                tone: WidgetTone::Normal,
            })
        } else if let Some(name) = trimmed.strip_prefix("lua:") {
            data.lua_widgets
                .get(name)
                .filter(|val| !val.is_empty())
                .map(|val| RenderedWidget {
                    id: trimmed.to_owned(),
                    text: val.clone(),
                    tone: WidgetTone::Accent,
                })
        } else if let Some(fmt) = trimmed.strip_prefix("clock:") {
            Some(RenderedWidget {
                id: trimmed.to_owned(),
                text: current_clock_string(fmt, data),
                tone: WidgetTone::Muted,
            })
        } else {
            match trimmed {
                "keypress" => {
                    let mut text = String::new();
                    if let Some(count) = data.count {
                        text.push_str(&count.to_string());
                    }
                    text.push_str(&data.partial_keys);
                    (!text.is_empty()).then_some(RenderedWidget {
                        id: "keypress".to_owned(),
                        text,
                        tone: WidgetTone::Accent,
                    })
                }
                "downloads" => data
                    .downloads_text
                    .as_ref()
                    .filter(|s| !s.is_empty())
                    .map(|text| RenderedWidget {
                        id: "downloads".to_owned(),
                        text: text.clone(),
                        tone: WidgetTone::Accent,
                    }),
                "blocked" => (data.blocked_count > 0).then(|| RenderedWidget {
                    id: "blocked".to_owned(),
                    text: format!("🛡 {}", data.blocked_count),
                    tone: WidgetTone::Success,
                }),
                "muted" => data.is_muted.then(|| RenderedWidget {
                    id: "muted".to_owned(),
                    text: "[M]".to_owned(),
                    tone: WidgetTone::Warning,
                }),
                "media" => data.is_playing_audio.then(|| RenderedWidget {
                    id: "media".to_owned(),
                    text: if data.is_muted { "♪ muted" } else { "♪ playing" }.to_owned(),
                    tone: if data.is_muted {
                        WidgetTone::Muted
                    } else {
                        WidgetTone::Accent
                    },
                }),
                "sharing" => data.is_sharing.then(|| RenderedWidget {
                    id: "sharing".to_owned(),
                    text: "● SHARING".to_owned(),
                    tone: WidgetTone::Error,
                }),
                "zoom" => (data.zoom_percent != 0 && data.zoom_percent != 100).then(|| RenderedWidget {
                    id: "zoom".to_owned(),
                    text: format!("{}%", data.zoom_percent),
                    tone: WidgetTone::Normal,
                }),
                "search_match" => data.search_match.map(|(cur, total)| RenderedWidget {
                    id: "search_match".to_owned(),
                    text: format!("[{cur}/{total}]"),
                    tone: if total == 0 {
                        WidgetTone::Error
                    } else {
                        WidgetTone::Accent
                    },
                }),
                "url" => (!data.active_url.is_empty()).then(|| RenderedWidget {
                    id: "url".to_owned(),
                    text: data.active_url.clone(),
                    tone: if data.has_error {
                        WidgetTone::Error
                    } else {
                        WidgetTone::Muted
                    },
                }),
                "scroll" => {
                    let text = match data.scroll_percent {
                        Some(0) => "top".to_owned(),
                        Some(100) => "bot".to_owned(),
                        Some(p) => format!("{p}%"),
                        None => "all".to_owned(),
                    };
                    Some(RenderedWidget {
                        id: "scroll".to_owned(),
                        text,
                        tone: WidgetTone::Muted,
                    })
                }
                "scroll_raw" => data.scroll_percent.map(|p| RenderedWidget {
                    id: "scroll_raw".to_owned(),
                    text: format!("{p}%"),
                    tone: WidgetTone::Muted,
                }),
                "history" => {
                    let mut marks = String::new();
                    if data.can_go_back {
                        marks.push('←');
                    }
                    if data.can_go_forward {
                        marks.push('→');
                    }
                    (!marks.is_empty()).then_some(RenderedWidget {
                        id: "history".to_owned(),
                        text: marks,
                        tone: WidgetTone::Muted,
                    })
                }
                "tabs" => (data.total_tabs > 0).then(|| RenderedWidget {
                    id: "tabs".to_owned(),
                    text: format!("[{}/{}]", data.active_tab_index + 1, data.total_tabs),
                    tone: WidgetTone::Normal,
                }),
                "progress" => {
                    if let Some(perc) = data.load_progress.filter(|&p| p < 100) {
                        Some(RenderedWidget {
                            id: "progress".to_owned(),
                            text: format!("[{perc}%]"),
                            tone: WidgetTone::Accent,
                        })
                    } else if data.is_loading {
                        Some(RenderedWidget {
                            id: "progress".to_owned(),
                            text: "[...]".to_owned(),
                            tone: WidgetTone::Accent,
                        })
                    } else {
                        None
                    }
                }
                "clock" => Some(RenderedWidget {
                    id: "clock".to_owned(),
                    text: current_clock_string("%H:%M", data),
                    tone: WidgetTone::Muted,
                }),
                _ => None,
            }
        };
        if let Some(widget) = resolved {
            out.push(widget);
        }
    }
    out
}

fn current_clock_string(fmt: &str, data: &StatusbarData) -> String {
    if let Some(override_text) = &data.clock_override {
        return override_text.clone();
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64);
    format_unix_timestamp(
        secs + data
            .tz_offset_secs
            .map_or_else(|| local_utc_offset_secs(secs), i64::from),
        fmt,
    )
}

/// How far local time is ahead of UTC at `unix_secs`, from the system time zone.
pub fn local_utc_offset_secs(unix_secs: i64) -> i64 {
    let time = unix_secs as libc::time_t;
    // SAFETY: localtime_r only writes the tm it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&time, &mut tm) }.is_null() {
        return 0;
    }
    tm.tm_gmtoff
}

/// `format_unix_timestamp` in the system time zone.
pub fn format_local_timestamp(unix_secs: i64, fmt: &str) -> String {
    format_unix_timestamp(unix_secs + local_utc_offset_secs(unix_secs), fmt)
}

/// Formats a past Unix timestamp relative to `now_secs` (such as `"yesterday"`, `"3 days ago"`, `"last week"`).
pub fn format_relative_timestamp(visited_secs: i64, now_secs: i64) -> String {
    let diff = (now_secs - visited_secs).max(0);
    if diff < 60 {
        return "just now".to_owned();
    }
    if diff < 3_600 {
        return format!("{}m ago", diff / 60);
    }
    let visited_day = (visited_secs + local_utc_offset_secs(visited_secs)).div_euclid(86_400);
    let today = (now_secs + local_utc_offset_secs(now_secs)).div_euclid(86_400);
    let day_diff = (today - visited_day).max(0);
    if day_diff == 0 {
        return format!("{}h ago", diff / 3_600);
    }
    match day_diff {
        1 => "yesterday".to_owned(),
        2..=6 => format!("{day_diff} days ago"),
        7..=13 => "last week".to_owned(),
        14..=29 => format!("{} weeks ago", day_diff / 7),
        30..=59 => "last month".to_owned(),
        60..=364 => format!("{} months ago", day_diff / 30),
        365..=729 => "last year".to_owned(),
        _ => format!("{} years ago", day_diff / 365),
    }
}

/// Pure safe Rust timestamp formatter supporting `%H`, `%M`, `%S`, `%Y`, `%m`, `%d`, `%I`, `%p`.
pub fn format_unix_timestamp(unix_secs: i64, fmt: &str) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);
    let hour24 = (secs_of_day / 3_600) as u32;
    let minute = ((secs_of_day % 3_600) / 60) as u32;
    let second = (secs_of_day % 60) as u32;
    let (year, month, day) = civil_from_days(days);
    let hour12 = match hour24 % 12 {
        0 => 12,
        h => h,
    };
    let ampm = if hour24 < 12 { "AM" } else { "PM" };

    let mut out = String::with_capacity(fmt.len() + 8);
    let mut chars = fmt.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            match chars.next() {
                Some('H') => out.push_str(&format!("{hour24:02}")),
                Some('M') => out.push_str(&format!("{minute:02}")),
                Some('S') => out.push_str(&format!("{second:02}")),
                Some('Y') => out.push_str(&format!("{year:04}")),
                Some('m') => out.push_str(&format!("{month:02}")),
                Some('d') => out.push_str(&format!("{day:02}")),
                Some('I') => out.push_str(&format!("{hour12:02}")),
                Some('p') => out.push_str(ampm),
                Some('%') => out.push('%'),
                Some(other) => {
                    out.push('%');
                    out.push(other);
                }
                None => out.push('%'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Converts days since Unix epoch (1970-01-01) into proleptic Gregorian `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Where the location field was painted, for the suggestions under it.
pub type LocationBounds = Rc<Cell<Bounds<Pixels>>>;

/// Renders the Fret modal status bar. It holds the page address, which a click or `EditLocation` edits in place,
/// so the chrome needs no separate address bar.
#[allow(clippy::too_many_arguments)]
pub fn render_statusbar<S: 'static>(
    mode: Mode,
    is_private: bool,
    adblock_enabled: bool,
    progress_height: f32,
    hide_inactive_nav: bool,
    position: StatusbarPosition,
    widgets: &[String],
    padding: (f32, f32, f32, f32),
    data: &StatusbarData,
    extension_actions: &[ExtensionActionChip],
    location: Option<(&Entity<TextField>, Option<LocationBounds>)>,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let (pill_bg, pill_fg) = if data.recording_macro.is_some() {
        mode_colors(theme, Mode::RecordMacro, is_private)
    } else {
        mode_colors(theme, mode, is_private)
    };
    let pill_label = mode_pill_label(mode, is_private, data.recording_macro);

    let mut mode_pill = Some(
        div()
            .flex_none()
            .px(px(6.0))
            .rounded(px(3.0))
            .bg(pill_bg)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(pill_fg)
            .child(pill_label),
    );

    let nav_button = |id: &'static str, glyph: &'static str, enabled: bool, action: ChromeAction| {
        let handler = on_action.clone();
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.0))
            .rounded(px(5.0))
            .text_size(px(15.0))
            .pb(px(1.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color(if enabled { theme.text } else { theme.muted }))
            .when(enabled, |btn| {
                btn.cursor_pointer()
                    .hover(|s| s.bg(color(theme.hover)))
                    .on_click(cx.listener(move |state, _, window, cx| {
                        handler(state, action.clone(), window, cx);
                    }))
            })
            .when(!enabled, |btn| btn.opacity(0.32))
            .child(glyph)
    };
    let mut history_btns: Vec<AnyElement> = Vec::new();
    if data.can_go_back || !hide_inactive_nav {
        history_btns.push(
            nav_button("statusbar-back", "‹", data.can_go_back, ChromeAction::GoBack).into_any_element(),
        );
    }
    if data.can_go_forward || !hide_inactive_nav {
        history_btns.push(
            nav_button("statusbar-forward", "›", data.can_go_forward, ChromeAction::GoForward).into_any_element(),
        );
    }
    let mut history_controls = (!history_btns.is_empty()).then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .children(history_btns)
    });

    let reload_handler = on_action.clone();
    let mut refresh_btn = Some(
        div()
            .id("statusbar-reload")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .text_size(px(13.0))
            .text_color(color(theme.text))
            .hover(|s| s.bg(color(theme.hover)))
            .on_click(cx.listener(move |state, _, window, cx| {
                reload_handler(state, ChromeAction::Reload, window, cx);
            }))
            .child("↻"),
    );

    let shows_url = widgets.iter().any(|widget| widget.trim() == "url");
    let force_main = location.is_some() || data.status_message.is_some();
    let mut main: Option<AnyElement> = Some(if let Some((field, bounds)) = location {
        div()
            .key_context("LocationField")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(bounds.map(|cell| {
                gpui::canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| ())
                    .absolute()
                    .size_full()
            }))
            .child(field.clone())
            .into_any_element()
    } else if let Some(msg) = &data.status_message {
        let (_, msg_fg) = message_colors(theme, msg.level);
        let font = match msg.level {
            MessageLevel::Error => "messages.error",
            MessageLevel::Warning => "messages.warning",
            _ => "messages.info",
        };
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .map(|el| crate::ui::theme::with_font(el, &theme.font(font)))
            .text_color(msg_fg)
            .child(msg.text.clone())
            .into_any_element()
    } else {
        let (text, fg) = match data.hovered_url.as_ref().filter(|url| !url.is_empty()) {
            Some(hover) => (hover.clone(), color(theme.status_url_hover)),
            None if shows_url => (
                data.active_url.clone(),
                url_color(theme, &data.active_url, data.has_error),
            ),
            None => (String::new(), color(theme.muted)),
        };
        let handler = on_action.clone();
        div()
            .id("statusbar-url")
            .flex_1()
            .min_w_0()
            .truncate()
            .cursor_pointer()
            .text_color(fg)
            .child(text)
            .on_click(cx.listener(move |state, _, window, cx| {
                handler(state, ChromeAction::EditLocation, window, cx);
            }))
            .into_any_element()
    });

    let adblock_handler = on_action.clone();
    let adblock_label = if !adblock_enabled {
        "🛡 off".to_owned()
    } else if data.blocked_count > 0 {
        format!("🛡 {}", data.blocked_count)
    } else {
        "🛡".to_owned()
    };
    let adblock_fg = if adblock_enabled {
        theme.status_url_https
    } else {
        theme.muted
    };
    let mut adblock_btn = Some(
        div()
            .id("statusbar-adblock")
            .flex()
            .flex_none()
            .items_center()
            .h(px(20.0))
            .px(px(6.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .bg(color_with_alpha(adblock_fg, if adblock_enabled { 0.14 } else { 0.08 }))
            .hover(|s| s.bg(color(theme.hover)))
            .text_size(px(meta_font_size(theme).max(10.0)))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color(adblock_fg))
            .on_click(cx.listener(move |state, _, window, cx| {
                adblock_handler(state, ChromeAction::ToggleAdblock, window, cx);
            }))
            .child(adblock_label),
    );

    let close_handler = on_action.clone();
    let mut close_btn = Some(
        div()
            .id("statusbar-close-window")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .text_size(px(14.0))
            .text_color(color(theme.muted))
            .hover(|s| s.bg(color(theme.palette.red)).text_color(color(theme.window_bg)))
            .on_click(cx.listener(move |state, _, window, cx| {
                close_handler(state, ChromeAction::CloseWindow, window, cx);
            }))
            .child("×"),
    );

    let show_loading_bar =
        progress_height > 0.0 && (data.is_loading || data.load_progress.is_some_and(|p| p < 100));
    let loading_bar = show_loading_bar.then(|| {
        let bar_h = progress_height.clamp(1.0, 12.0);
        let fill = if let Some(perc) = data.load_progress.filter(|&p| p < 100) {
            div()
                .h_full()
                .w(gpui::relative(perc as f32 / 100.0))
                .bg(color(theme.accent))
        } else {
            let phase_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() % 1200) as f32;
            let progress = phase_ms / 1200.0;
            let left = -0.35 + progress * 1.35;
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(gpui::relative(left))
                .w(gpui::relative(0.35))
                .bg(color(theme.accent))
        };
        div()
            .id("statusbar-progress")
            .absolute()
            .left_0()
            .right_0()
            .when(position == StatusbarPosition::Bottom, |el| el.top_0())
            .when(position == StatusbarPosition::Top, |el| el.bottom_0())
            .h(px(bar_h))
            .bg(color_with_alpha(theme.accent, 0.22))
            .overflow_hidden()
            .child(fill)
    });

    let ext_buttons = extension_actions.iter().map(|ext| {
        let handler = on_action.clone();
        let ext_id = ext.extension_id.clone();
        let is_sidebar = ext.is_sidebar;
        let label = if ext.title.is_empty() {
            ext.display_name.clone()
        } else {
            ext.title.clone()
        };
        let badge_bg = ext.badge_bg.unwrap_or(theme.accent);
        let badge_fg = ext.badge_fg.unwrap_or(theme.window_bg);
        div()
            .id(gpui::SharedString::from(format!("ext-btn-{ext_id}")))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.0))
            .rounded(px(4.0))
            .aria_label(label)
            .when(ext.enabled, |btn| {
                btn.hover(|s| s.bg(color(theme.hover)))
                    .on_click(cx.listener(move |state, _, window, cx| {
                        handler(
                            state,
                            ChromeAction::ClickExtensionAction {
                                extension_id: ext_id.clone(),
                                is_sidebar,
                            },
                            window,
                            cx,
                        );
                    }))
            })
            .when(!ext.enabled, |btn| btn.opacity(0.45))
            .when_some(ext.icon.clone(), |btn, icon| {
                btn.child(img(icon).size(px(15.0)).object_fit(ObjectFit::Contain))
            })
            .when(ext.icon.is_none(), |btn| {
                btn.text_size(px(meta_font_size(theme).max(9.0)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme.accent))
                    .child(monogram_letter(&ext.display_name).to_string())
            })
            .when(!ext.badge_text.is_empty(), |btn| {
                btn.child(
                    div()
                        .absolute()
                        .bottom(px(-2.0))
                        .right(px(-3.0))
                        .px(px(2.0))
                        .rounded(px(3.0))
                        .bg(color(badge_bg))
                        .text_size(px(8.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color(badge_fg))
                        .child(ext.badge_text.clone()),
                )
            })
    });

    let mut ext_group = (!extension_actions.is_empty()).then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .children(ext_buttons)
    });

    let mut items: Vec<AnyElement> = Vec::new();
    for spec in widgets {
        match spec.trim() {
            "mode" => {
                if let Some(el) = mode_pill.take() {
                    items.push(el.into_any_element());
                }
            }
            "url" => {
                if let Some(el) = main.take() {
                    items.push(el);
                }
            }
            "history" => {
                if let Some(el) = history_controls.take() {
                    items.push(el.into_any_element());
                }
            }
            "refresh" => {
                if let Some(el) = refresh_btn.take() {
                    items.push(el.into_any_element());
                }
            }
            "block" | "blocked" => {
                if let Some(el) = adblock_btn.take() {
                    items.push(el.into_any_element());
                }
            }
            "extensions" => {
                if let Some(el) = ext_group.take() {
                    items.push(el.into_any_element());
                }
            }
            "close" => {
                if let Some(el) = close_btn.take() {
                    items.push(el.into_any_element());
                }
            }
            "search_match" => {
                if let Some((cur, total)) = data.search_match {
                    let is_empty = total == 0;
                    let pill_fg = if is_empty {
                        theme.msg_error_fg
                    } else {
                        theme.accent
                    };
                    items.push(
                        div()
                            .id("statusbar-search-match")
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(2.0))
                            .h(px(20.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .bg(color_with_alpha(pill_fg, 0.14))
                            .border_1()
                            .border_color(color_with_alpha(pill_fg, if is_empty { 0.30 } else { 0.24 }))
                            .text_size(px(meta_font_size(theme).max(10.0)))
                            .text_color(color(pill_fg))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{cur}")))
                            .child(div().text_color(color_with_alpha(pill_fg, 0.6)).child("/"))
                            .child(div().text_color(color_with_alpha(pill_fg, 0.8)).child(format!("{total}")))
                            .into_any_element(),
                    );
                }
            }
            "progress" => {}
            other => {
                for widget in resolve_statusbar_widgets(&[other.to_owned()], data) {
                    let fg = match widget.tone {
                        WidgetTone::Muted => theme.muted,
                        WidgetTone::Normal => theme.text,
                        WidgetTone::Accent => theme.accent,
                        WidgetTone::Success => theme.status_url_https,
                        WidgetTone::Warning => theme.msg_warning_fg,
                        WidgetTone::Error => theme.msg_error_fg,
                    };
                    items.push(
                        div()
                            .flex_none()
                            .max_w(px(220.0))
                            .truncate()
                            .text_color(color(fg))
                            .child(widget.text)
                            .into_any_element(),
                    );
                }
            }
        }
    }
    if force_main
        && let Some(el) = main.take()
    {
        let insert_at = usize::from(
            widgets
                .first()
                .is_some_and(|w| w.trim() == "mode"),
        );
        items.insert(insert_at.min(items.len()), el);
    }

    let border_col = color(theme.frame_border);
    div()
        .id(match position {
            StatusbarPosition::Top => "statusbar-top",
            StatusbarPosition::Bottom => "statusbar-bottom",
        })
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .min_h(px(26.0))
        .pt(px(padding.0))
        .pr(px(padding.1))
        .pb(px(padding.2))
        .pl(px(padding.3))
        .w_full()
        .overflow_hidden()
        .bg(color(theme.tab_bar_bg))
        .map(|el| crate::ui::theme::with_font(el, &theme.font("statusbar")))
        .text_color(color(theme.text))
        .when(position == StatusbarPosition::Top, |el| {
            el.border_b_1().border_color(border_col)
        })
        .when(position == StatusbarPosition::Bottom, |el| {
            el.border_t_1().border_color(border_col)
        })
        .children(loading_bar)
        .children(items)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_matches_all_show_modes() {
        assert!(should_show_statusbar(StatusbarShow::Always, Mode::Normal, false, false));
        assert!(!should_show_statusbar(StatusbarShow::Always, Mode::Normal, false, true));
        assert!(!should_show_statusbar(StatusbarShow::Never, Mode::Insert, true, false));
        assert!(!should_show_statusbar(
            StatusbarShow::InMode,
            Mode::Normal,
            false,
            false
        ));
        assert!(should_show_statusbar(StatusbarShow::InMode, Mode::Normal, true, false));
        assert!(should_show_statusbar(StatusbarShow::InMode, Mode::Caret, false, false));
        assert!(!should_show_statusbar(StatusbarShow::InMode, Mode::Insert, true, true));
    }

    #[test]
    fn mode_pill_label_handles_private_and_macro() {
        assert_eq!(mode_pill_label(Mode::Normal, false, None), "NORMAL");
        assert_eq!(mode_pill_label(Mode::Normal, true, None), "PRIVATE");
        assert_eq!(mode_pill_label(Mode::Insert, true, None), "INSERT");
        assert_eq!(mode_pill_label(Mode::Normal, false, Some('a')), "REC @a");
    }

    #[test]
    fn widgets_preserve_order_and_format_all_types() {
        let mut lua_widgets = BTreeMap::new();
        lua_widgets.insert("git".to_owned(), "main*".to_owned());
        let data = StatusbarData {
            active_url: "https://example.com".to_owned(),
            count: Some(3),
            partial_keys: "g".to_owned(),
            downloads_text: Some("↓ 50%".to_owned()),
            blocked_count: 14,
            is_muted: true,
            is_playing_audio: true,
            is_sharing: true,
            zoom_percent: 125,
            search_match: Some((2, 7)),
            scroll_percent: Some(42),
            can_go_back: true,
            can_go_forward: true,
            active_tab_index: 1,
            total_tabs: 5,
            load_progress: Some(80),
            is_loading: true,
            clock_override: Some("14:30".to_owned()),
            lua_widgets,
            ..Default::default()
        };

        let specs = vec![
            "keypress",
            "downloads",
            "blocked",
            "muted",
            "media",
            "sharing",
            "zoom",
            "search_match",
            "url",
            "scroll",
            "scroll_raw",
            "history",
            "tabs",
            "progress",
            "clock",
            "clock:%H:%M:%S",
            "text:SEP",
            "lua:git",
            "lua:missing",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();

        let rendered = resolve_statusbar_widgets(&specs, &data);
        let texts: Vec<&str> = rendered.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "3g",
                "↓ 50%",
                "🛡 14",
                "[M]",
                "♪ muted",
                "● SHARING",
                "125%",
                "[2/7]",
                "https://example.com",
                "42%",
                "42%",
                "←→",
                "[2/5]",
                "[80%]",
                "14:30",
                "14:30",
                "SEP",
                "main*",
            ]
        );
    }

    #[test]
    fn unix_timestamp_formatter_handles_epoch_and_leap_day() {
        assert_eq!(
            format_unix_timestamp(0, "%Y-%m-%d %H:%M:%S %p"),
            "1970-01-01 00:00:00 AM"
        );
        // 2024-02-29 15:04:05 UTC = 1709219045.
        assert_eq!(
            format_unix_timestamp(1_709_219_045, "%Y-%m-%d %I:%M:%S %p"),
            "2024-02-29 03:04:05 PM"
        );
    }

    #[test]
    fn relative_timestamp_formatter_buckets_ages() {
        let now = 1_709_219_045;
        assert_eq!(format_relative_timestamp(now - 10, now), "just now");
        assert_eq!(format_relative_timestamp(now - 300, now), "5m ago");
        assert_eq!(format_relative_timestamp(now - 86_400, now), "yesterday");
        assert_eq!(format_relative_timestamp(now - 3 * 86_400, now), "3 days ago");
        assert_eq!(format_relative_timestamp(now - 8 * 86_400, now), "last week");
        assert_eq!(format_relative_timestamp(now - 15 * 86_400, now), "2 weeks ago");
        assert_eq!(format_relative_timestamp(now - 35 * 86_400, now), "last month");
        assert_eq!(format_relative_timestamp(now - 90 * 86_400, now), "3 months ago");
        assert_eq!(format_relative_timestamp(now - 400 * 86_400, now), "last year");
    }
}
