/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Riptide modal status bar with configurable widget ordering and pure clock formatting.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{AnyElement, FontWeight, div, px};

use crate::contract::{Mode, ResolvedTheme, StatusMessage, StatusbarPosition, StatusbarShow};
use crate::ui::theme::{color, color_with_alpha, message_colors, meta_font_size, mode_colors, ui_font_size, url_color};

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
    pub tz_offset_secs: i32,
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
/// Supported specs: `keypress`, `downloads`, `blocked`, `muted`, `media`, `sharing`, `zoom`,
/// `search_match`, `url`, `scroll`, `scroll_raw`, `history`, `tabs`, `progress`, `clock`,
/// `clock:<fmt>`, `text:<literal>`, and `lua:<name>`.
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
    format_unix_timestamp(secs + i64::from(data.tz_offset_secs), fmt)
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

/// Renders the Riptide modal status bar.
pub fn render_statusbar(
    mode: Mode,
    is_private: bool,
    position: StatusbarPosition,
    widgets: &[String],
    data: &StatusbarData,
    theme: &ResolvedTheme,
) -> AnyElement {
    let (pill_bg, pill_fg) = if data.recording_macro.is_some() {
        mode_colors(theme, Mode::RecordMacro, is_private)
    } else {
        mode_colors(theme, mode, is_private)
    };
    let pill_label = mode_pill_label(mode, is_private, data.recording_macro);
    let font_meta = meta_font_size(theme);
    let font_ui = ui_font_size(theme);

    let mode_pill = div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(20.0))
        .px(px(8.0))
        .rounded(px(5.0))
        .bg(pill_bg)
        .text_size(px(font_meta - 0.5))
        .font_weight(FontWeight::BOLD)
        .text_color(pill_fg)
        .child(pill_label);

    let center_info = if let Some(msg) = &data.status_message {
        let (msg_bg, msg_fg) = message_colors(theme, msg.level);
        div().flex().flex_1().min_w_0().items_center().child(
            div()
                .max_w_full()
                .truncate()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(msg_bg)
                .text_size(px(font_ui - 1.5))
                .text_color(msg_fg)
                .child(msg.text.clone()),
        )
    } else if let Some(hover) = data.hovered_url.as_ref().filter(|s| !s.is_empty()) {
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(font_ui - 1.5))
            .text_color(color(theme.status_url_hover))
            .child(hover.clone())
    } else {
        let text = if !data.active_url.is_empty() {
            data.active_url.as_str()
        } else {
            data.active_title.as_str()
        };
        let fg = url_color(theme, &data.active_url, data.has_error);
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(font_ui - 1.5))
            .text_color(fg)
            .child(text.to_owned())
    };

    let resolved = resolve_statusbar_widgets(widgets, data);
    let right_chips = resolved.into_iter().map(|widget| {
        let fg = match widget.tone {
            WidgetTone::Muted => theme.muted,
            WidgetTone::Normal => theme.text,
            WidgetTone::Accent => theme.accent,
            WidgetTone::Success => theme.status_url_https,
            WidgetTone::Warning => theme.msg_warning_fg,
            WidgetTone::Error => theme.msg_error_fg,
        };
        div()
            .flex_none()
            .px(px(5.0))
            .py(px(1.0))
            .rounded(px(4.0))
            .bg(color_with_alpha(
                fg,
                if widget.tone == WidgetTone::Muted { 0.0 } else { 0.1 },
            ))
            .text_size(px(font_meta))
            .text_color(color(fg))
            .child(widget.text)
    });

    let border_col = color(theme.frame_border);
    div()
        .id("chrome-statusbar")
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .h(px(28.0))
        .px(px(8.0))
        .w_full()
        .bg(color(theme.window_bg))
        .when(position == StatusbarPosition::Top, |el| {
            el.border_b_1().border_color(border_col)
        })
        .when(position == StatusbarPosition::Bottom, |el| {
            el.border_t_1().border_color(border_col)
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(8.0))
                .child(mode_pill)
                .child(center_info),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .children(right_chips),
        )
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
}
