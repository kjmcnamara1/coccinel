/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The views of `:help`, `:map`, `:settings`, `:plugins` and `:messages`, which fill the page area.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, div, px, relative};

use super::{ActionHandler, ChromeAction};
use crate::contract::{MessageLevel, Mode, ResolvedTheme};
use crate::ui::text_field::TextField;
use crate::ui::theme::{color, meta_font_size, ui_font_size};

/// The browser's own pages, which the chrome draws over the page area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinView {
    Help,
    KeyMap,
    Settings,
    Plugins,
    Messages,
    History,
    Bookmarks,
    Downloads,
}

impl BuiltinView {
    pub const ALL: [Self; 8] = [
        Self::Settings,
        Self::History,
        Self::Bookmarks,
        Self::Downloads,
        Self::KeyMap,
        Self::Help,
        Self::Plugins,
        Self::Messages,
    ];

    /// The view that an address of Ladybird's own pages opens instead.
    pub fn for_url(url: &str) -> Option<Self> {
        let url = url.trim().to_ascii_lowercase();
        let page = url.strip_prefix("about:")?;
        let page = page.split(['#', '?']).next()?.trim_end_matches('/');
        match page {
            "settings" => Some(Self::Settings),
            "history" => Some(Self::History),
            "bookmarks" => Some(Self::Bookmarks),
            "downloads" => Some(Self::Downloads),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Help => "Help",
            Self::KeyMap => "Keymaps",
            Self::Settings => "Settings",
            Self::Plugins => "Plugins",
            Self::Messages => "Messages",
            Self::History => "History",
            Self::Bookmarks => "Bookmarks",
            Self::Downloads => "Downloads",
        }
    }

    pub fn command_name(self) -> &'static str {
        match self {
            Self::Help => ":help",
            Self::KeyMap => ":map",
            Self::Settings => ":settings",
            Self::Plugins => ":plugins",
            Self::Messages => ":messages",
            Self::History => ":history",
            Self::Bookmarks => ":bookmarks",
            Self::Downloads => ":download-list",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpCommandEntry {
    pub category: String,
    pub command: String,
    pub desc: String,
    pub shortcut: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBindingEntry {
    pub mode: Mode,
    pub keys: String,
    pub command: String,
    pub desc: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingEntry {
    pub group: String,
    pub name: String,
    pub value: String,
    pub default_value: String,
    pub description: String,
    pub is_modified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginEntry {
    pub name: String,
    pub version: String,
    pub status: String,
    pub enabled: bool,
    pub description: String,
    pub approved_permissions: Vec<String>,
    pub requested_permissions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogMessageEntry {
    pub level: MessageLevel,
    pub timestamp: String,
    pub source: String,
    pub text: String,
}

/// Complete state displayed by the active built-in chrome modal view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltinViewState {
    pub active: BuiltinView,
    pub filter: String,
    pub help_entries: Vec<HelpCommandEntry>,
    pub keybindings: Vec<KeyBindingEntry>,
    pub settings: Vec<SettingEntry>,
    pub plugins: Vec<PluginEntry>,
    pub messages: Vec<LogMessageEntry>,
    /// The entries of the history, bookmarks or downloads view.
    pub links: Vec<LinkEntry>,
}

/// An entry of the history, bookmarks or downloads view; one with a URL opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkEntry {
    pub group: String,
    pub title: String,
    pub detail: String,
    pub value: String,
    pub url: Option<String>,
}

impl Default for BuiltinViewState {
    fn default() -> Self {
        Self {
            active: BuiltinView::Help,
            filter: String::new(),
            help_entries: Vec::new(),
            keybindings: Vec::new(),
            settings: Vec::new(),
            plugins: Vec::new(),
            messages: Vec::new(),
            links: Vec::new(),
        }
    }
}

/// Whether every word of `query` is in one of `fields`, ignoring case.
fn matches_filter(query: &str, fields: &[&str]) -> bool {
    let fields: Vec<String> = fields.iter().map(|field| field.to_lowercase()).collect();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| fields.iter().any(|field| field.contains(word)))
}

/// How a row's value is colored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Muted,
    Accent,
    Good,
    Warning,
    Error,
}

/// One line of a built-in view; every view is a list of these.
struct Row {
    group: String,
    title: String,
    detail: String,
    value: String,
    tone: Tone,
    /// A button at the end of the row.
    action: Option<(ChromeAction, &'static str)>,
    /// What a click on the row does.
    click: Option<ChromeAction>,
}

impl Row {
    fn matches(&self, filter: &str) -> bool {
        matches_filter(filter, &[&self.group, &self.title, &self.detail, &self.value])
    }
}

fn rows_of(state: &BuiltinViewState) -> Vec<Row> {
    let row = |group: &str, title: &str, detail: String, value: String, tone| Row {
        group: group.to_owned(),
        title: title.to_owned(),
        detail,
        value,
        tone,
        action: None,
        click: None,
    };
    match state.active {
        BuiltinView::Help => state
            .help_entries
            .iter()
            .map(|entry| {
                let shortcut = entry.shortcut.clone().unwrap_or_default();
                row(
                    &entry.category,
                    &entry.command,
                    entry.desc.clone(),
                    shortcut,
                    Tone::Accent,
                )
            })
            .collect(),
        BuiltinView::KeyMap => Mode::ALL
            .iter()
            .flat_map(|mode| {
                state
                    .keybindings
                    .iter()
                    .filter(move |binding| binding.mode == *mode)
                    .map(move |binding| {
                        let desc = binding.desc.clone().unwrap_or_default();
                        row(mode.as_str(), &binding.keys, desc, binding.command.clone(), Tone::Muted)
                    })
            })
            .collect(),
        BuiltinView::Settings => state
            .settings
            .iter()
            .map(|entry| {
                let detail = if entry.is_modified {
                    format!("{} Default: {}", entry.description, entry.default_value)
                } else {
                    entry.description.clone()
                };
                let tone = if entry.is_modified { Tone::Accent } else { Tone::Muted };
                row(&entry.group, &entry.name, detail, entry.value.clone(), tone)
            })
            .collect(),
        BuiltinView::Plugins => state
            .plugins
            .iter()
            .map(|plugin| {
                let mut detail = plugin.description.clone();
                if !plugin.requested_permissions.is_empty() {
                    detail = format!("{detail} Needs: {}", plugin.requested_permissions.join(", "));
                }
                let tone = if plugin.enabled { Tone::Good } else { Tone::Muted };
                let label = if plugin.enabled { "Disable" } else { "Enable" };
                let title = format!("{} {}", plugin.name, plugin.version);
                Row {
                    action: Some((ChromeAction::TogglePlugin(plugin.name.clone()), label)),
                    ..row("", title.trim(), detail.trim().to_owned(), plugin.status.clone(), tone)
                }
            })
            .collect(),
        BuiltinView::History | BuiltinView::Bookmarks | BuiltinView::Downloads => state
            .links
            .iter()
            .map(|link| Row {
                click: link.url.clone().map(ChromeAction::OpenUrl),
                ..row(
                    &link.group,
                    &link.title,
                    link.detail.clone(),
                    link.value.clone(),
                    Tone::Muted,
                )
            })
            .collect(),
        BuiltinView::Messages => state
            .messages
            .iter()
            .map(|entry| {
                let (level, tone) = match entry.level {
                    MessageLevel::Info => ("info", Tone::Muted),
                    MessageLevel::Warning => ("warning", Tone::Warning),
                    MessageLevel::Error => ("error", Tone::Error),
                };
                let detail = [entry.timestamp.as_str(), entry.source.as_str()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("  ");
                row("", &entry.text, detail, level.to_owned(), tone)
            })
            .collect(),
    }
}

fn tone_color(theme: &ResolvedTheme, tone: Tone) -> u32 {
    match tone {
        Tone::Muted => theme.muted,
        Tone::Accent => theme.accent,
        Tone::Good => theme.status_url_https,
        Tone::Warning => theme.status_hint_bg,
        Tone::Error => theme.status_url_error,
    }
}

/// Renders the active built-in view over the page area, with its filter field.
pub fn render_builtin_view<S: 'static>(
    state: &BuiltinViewState,
    filter_field: Option<&Entity<TextField>>,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_ui = ui_font_size(theme);
    let font_meta = meta_font_size(theme);
    let filter = filter_field.map_or_else(|| state.filter.clone(), |field| field.read(cx).text.clone());
    let all_rows = rows_of(state);
    let total = all_rows.len();
    let rows: Vec<Row> = all_rows.into_iter().filter(|row| row.matches(&filter)).collect();

    let tabs = BuiltinView::ALL.into_iter().map(|view| {
        let is_active = view == state.active;
        let handler = on_action.clone();
        div()
            .id(view.label())
            .flex_none()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .text_color(color(if is_active { theme.text } else { theme.muted }))
            .when(is_active, |el| el.bg(color(theme.tab_selected_bg)))
            .when(!is_active, |el| el.hover(|style| style.bg(color(theme.hover))))
            .child(view.label())
            .on_click(cx.listener(move |app, _, window, cx| {
                handler(app, ChromeAction::OpenBuiltinView(view), window, cx);
            }))
    });

    let close_handler = on_action.clone();
    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .h(px(36.0))
        .px(px(8.0))
        .border_b_1()
        .border_color(color(theme.frame_border))
        .children(tabs)
        .child(div().flex_1())
        .when(
            state.active == BuiltinView::Messages && !state.messages.is_empty(),
            |el| {
                let clear_handler = on_action.clone();
                el.child(
                    div()
                        .id("clear-messages")
                        .flex_none()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .text_color(color(theme.muted))
                        .hover(|style| style.bg(color(theme.hover)))
                        .child("Clear")
                        .on_click(cx.listener(move |app, _, window, cx| {
                            clear_handler(app, ChromeAction::ClearMessages, window, cx);
                        })),
                )
            },
        )
        .child(
            div()
                .id("close-builtin-view")
                .flex_none()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .text_color(color(theme.muted))
                .hover(|style| style.bg(color(theme.hover)))
                .child("Close")
                .on_click(cx.listener(move |app, _, window, cx| {
                    close_handler(app, ChromeAction::CloseBuiltinView, window, cx);
                })),
        );

    let filter_row = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(color(theme.frame_border))
        .child(
            div()
                .key_context("BuiltinFilter")
                .flex_1()
                .min_w_0()
                .rounded(px(4.0))
                .border_1()
                .border_color(color(theme.field_border))
                .children(filter_field.cloned()),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(font_meta))
                .text_color(color(theme.muted))
                .child(if filter.trim().is_empty() {
                    format!("{total}")
                } else {
                    format!("{} of {total}", rows.len())
                }),
        );

    let mut list: Vec<AnyElement> = Vec::new();
    let mut last_group: Option<String> = None;
    for (index, row) in rows.into_iter().enumerate() {
        if !row.group.is_empty() && last_group.as_deref() != Some(row.group.as_str()) {
            last_group = Some(row.group.clone());
            list.push(
                div()
                    .px(px(12.0))
                    .pt(px(if index == 0 { 6.0 } else { 14.0 }))
                    .pb(px(4.0))
                    .text_size(px(font_meta))
                    .text_color(color(theme.muted))
                    .truncate()
                    .child(row.group.clone())
                    .into_any_element(),
            );
        }
        list.push(render_row(row, index, theme, font_meta, cx, on_action));
    }
    if list.is_empty() {
        list.push(
            div()
                .px(px(12.0))
                .py(px(24.0))
                .text_color(color(theme.muted))
                .child(match state.active {
                    BuiltinView::Plugins if total == 0 => "No plugins are installed.",
                    BuiltinView::Messages if total == 0 => "No messages.",
                    BuiltinView::History if total == 0 => "No history.",
                    BuiltinView::Bookmarks if total == 0 => "No bookmarks.",
                    BuiltinView::Downloads if total == 0 => "No downloads.",
                    _ => "Nothing matches the filter.",
                })
                .into_any_element(),
        );
    }

    div()
        .id("builtin-view")
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .bg(color(theme.window_bg))
        .text_size(px(font_ui))
        .text_color(color(theme.text))
        .occlude()
        .child(header)
        .child(filter_row)
        .child(
            div()
                .id("builtin-view-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(12.0))
                .children(list),
        )
        .into_any_element()
}

fn render_row<S: 'static>(
    row: Row,
    index: usize,
    theme: &ResolvedTheme,
    font_meta: f32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let action = row.action.map(|(action, label)| {
        let handler = on_action.clone();
        div()
            .id(("row-action", index))
            .flex_none()
            .px(px(8.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(color(theme.field_border))
            .cursor_pointer()
            .hover(|style| style.bg(color(theme.hover)))
            .child(label)
            .on_click(cx.listener(move |app, _, window, cx| handler(app, action.clone(), window, cx)))
    });
    let click = row.click.map(|action| {
        let handler = on_action.clone();
        move |app: &mut S, window: &mut gpui::Window, cx: &mut Context<S>| handler(app, action.clone(), window, cx)
    });
    div()
        .id(("row", index))
        .flex()
        .items_center()
        .gap(px(16.0))
        .px(px(12.0))
        .py(px(4.0))
        .hover(|style| style.bg(color(theme.hover)))
        .when_some(click, |el, click| {
            el.cursor_pointer()
                .on_click(cx.listener(move |app, _, window, cx| click(app, window, cx)))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(row.title))
                .when(!row.detail.is_empty(), |el| {
                    el.child(
                        div()
                            .truncate()
                            .text_size(px(font_meta))
                            .text_color(color(theme.muted))
                            .child(row.detail),
                    )
                }),
        )
        .when(!row.value.is_empty(), |el| {
            el.child(
                div()
                    .flex_none()
                    .max_w(relative(0.4))
                    .truncate()
                    .font_family("monospace")
                    .text_size(px(font_meta))
                    .text_color(color(tone_color(theme, row.tone)))
                    .child(row.value),
            )
        })
        .children(action)
        .into_any_element()
}

fn entry_count(state: &BuiltinViewState) -> usize {
    match state.active {
        BuiltinView::Help => state.help_entries.len(),
        BuiltinView::KeyMap => state.keybindings.len(),
        BuiltinView::Settings => state.settings.len(),
        BuiltinView::Plugins => state.plugins.len(),
        BuiltinView::Messages => state.messages.len(),
        BuiltinView::History | BuiltinView::Bookmarks | BuiltinView::Downloads => state.links.len(),
    }
}

#[cfg(test)]
mod builtin_views_tests;
