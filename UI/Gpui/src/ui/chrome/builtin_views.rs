/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Polished in-chrome views for `:help`, `:map`, `:settings`, `:plugins`, and `:messages`.

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, MouseButton, div, px};

use super::{ActionHandler, ChromeAction};
use crate::contract::{MessageLevel, Mode, ResolvedTheme};
use crate::ui::theme::{color, color_with_alpha, message_colors, meta_font_size, mode_colors, ui_font_size};

/// Built-in diagnostic and reference views rendered as an in-chrome modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinView {
    Help,
    KeyMap,
    Settings,
    Plugins,
    Messages,
}

impl BuiltinView {
    pub const ALL: [Self; 5] = [Self::Help, Self::KeyMap, Self::Settings, Self::Plugins, Self::Messages];

    pub fn label(self) -> &'static str {
        match self {
            Self::Help => "Help",
            Self::KeyMap => "Keymaps",
            Self::Settings => "Settings",
            Self::Plugins => "Plugins",
            Self::Messages => "Messages",
        }
    }

    pub fn command_name(self) -> &'static str {
        match self {
            Self::Help => ":help",
            Self::KeyMap => ":map",
            Self::Settings => ":settings",
            Self::Plugins => ":plugins",
            Self::Messages => ":messages",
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
        }
    }
}

fn matches_filter(query: &str, fields: &[&str]) -> bool {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    fields.iter().any(|field| field.to_ascii_lowercase().contains(&needle))
}

/// Renders the active built-in view modal (`:help`, `:map`, `:settings`, `:plugins`, `:messages`).
pub fn render_builtin_view<S: 'static>(
    state: &BuiltinViewState,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let font_ui = ui_font_size(theme);
    let dismiss_handler = on_action.clone();
    let close_handler = on_action.clone();

    let tabs = BuiltinView::ALL.into_iter().map(|view| {
        let is_active = view == state.active;
        let handler = on_action.clone();
        div()
            .id(("bv-tab", view as usize))
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .when(is_active, |el| {
                el.bg(color_with_alpha(theme.accent, 0.2))
                    .border_1()
                    .border_color(color_with_alpha(theme.accent, 0.45))
                    .text_color(color(theme.tab_selected_fg))
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!is_active, |el| {
                el.text_color(color(theme.muted))
                    .hover(|style| style.bg(color(theme.tab_hover_bg)).text_color(color(theme.text)))
            })
            .text_size(px(font_meta))
            .child(view.label())
            .on_click(cx.listener(move |app, _, window, cx| {
                handler(app, ChromeAction::OpenBuiltinView(view), window, cx);
            }))
    });

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(color_with_alpha(theme.frame_border, 0.8))
        .child(div().flex().items_center().gap(px(6.0)).children(tabs))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(color(theme.field_bg))
                        .font_family("monospace")
                        .text_size(px(font_meta - 0.5))
                        .text_color(color(theme.muted))
                        .child(state.active.command_name()),
                )
                .child(
                    div()
                        .id("bv-close")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .text_color(color(theme.muted))
                        .hover(|style| style.bg(color(theme.hover)).text_color(color(theme.text)))
                        .child("×")
                        .on_click(cx.listener(move |app, _, window, cx| {
                            close_handler(app, ChromeAction::CloseBuiltinView, window, cx);
                        })),
                ),
        );

    let filter_bar = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(14.0))
        .py(px(7.0))
        .border_b_1()
        .border_color(color_with_alpha(theme.frame_border, 0.6))
        .bg(color(theme.tab_bar_bg))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(font_meta))
                .text_color(color(theme.muted))
                .child("⌕")
                .child(if state.filter.is_empty() {
                    format!("Showing all {} entries", entry_count(state))
                } else {
                    format!("Filter: \"{}\"", state.filter)
                }),
        )
        .when(
            state.active == BuiltinView::Messages && !state.messages.is_empty(),
            |el| {
                let clear_handler = on_action.clone();
                el.child(
                    div()
                        .id("bv-clear-messages")
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(color(theme.field_bg))
                        .text_size(px(font_meta - 0.5))
                        .text_color(color(theme.muted))
                        .hover(|style| style.bg(color(theme.hover)).text_color(color(theme.text)))
                        .child("Clear log")
                        .on_click(cx.listener(move |app, _, window, cx| {
                            clear_handler(app, ChromeAction::ClearMessages, window, cx);
                        })),
                )
            },
        );

    let body_content: AnyElement = match state.active {
        BuiltinView::Help => render_help_body(state, theme),
        BuiltinView::KeyMap => render_keymap_body(state, theme),
        BuiltinView::Settings => render_settings_body(state, theme),
        BuiltinView::Plugins => render_plugins_body(state, theme, cx, on_action),
        BuiltinView::Messages => render_messages_body(state, theme),
    };

    let card = div()
        .id("builtin-view-card")
        .flex()
        .flex_col()
        .w(px(780.0))
        .max_w_full()
        .h(px(540.0))
        .max_h_full()
        .rounded(px(theme.overlay_radius.max(12.0)))
        .bg(color(theme.overlay_bg))
        .border_1()
        .border_color(color(theme.overlay_border))
        .shadow_lg()
        .overflow_hidden()
        .occlude()
        .text_size(px(font_ui - 0.5))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(filter_bar)
        .child(
            div()
                .id("builtin-view-body")
                .flex()
                .flex_1()
                .flex_col()
                .gap(px(4.0))
                .min_h_0()
                .p(px(12.0))
                .overflow_y_scroll()
                .child(body_content),
        );

    div()
        .id("builtin-view-backdrop")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(28.0))
        .bg(color_with_alpha(theme.scrim, 0.55))
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, window, cx| {
                dismiss_handler(app, ChromeAction::CloseBuiltinView, window, cx);
            }),
        )
        .child(card)
        .into_any_element()
}

fn entry_count(state: &BuiltinViewState) -> usize {
    match state.active {
        BuiltinView::Help => state.help_entries.len(),
        BuiltinView::KeyMap => state.keybindings.len(),
        BuiltinView::Settings => state.settings.len(),
        BuiltinView::Plugins => state.plugins.len(),
        BuiltinView::Messages => state.messages.len(),
    }
}

fn render_empty_state(label: &str, theme: &ResolvedTheme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .py(px(36.0))
        .text_size(px(ui_font_size(theme) - 0.5))
        .text_color(color(theme.muted))
        .child(label.to_owned())
        .into_any_element()
}

fn render_help_body(state: &BuiltinViewState, theme: &ResolvedTheme) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let filtered: Vec<&HelpCommandEntry> = state
        .help_entries
        .iter()
        .filter(|entry| {
            matches_filter(
                &state.filter,
                &[
                    &entry.category,
                    &entry.command,
                    &entry.desc,
                    entry.shortcut.as_deref().unwrap_or(""),
                ],
            )
        })
        .collect();
    if filtered.is_empty() {
        return render_empty_state("No matching commands.", theme);
    }

    let mut rows: Vec<AnyElement> = Vec::new();
    let mut last_category: Option<&str> = None;
    for entry in filtered {
        if !entry.category.is_empty() && last_category != Some(entry.category.as_str()) {
            last_category = Some(entry.category.as_str());
            rows.push(
                div()
                    .pt(px(if rows.is_empty() { 0.0 } else { 8.0 }))
                    .pb(px(3.0))
                    .px(px(6.0))
                    .text_size(px(font_meta))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme.completion_category_fg))
                    .child(entry.category.clone())
                    .into_any_element(),
            );
        }
        rows.push(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(color(theme.tab_even_bg))
                .hover(|style| style.bg(color(theme.tab_hover_bg)))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_none()
                                .min_w(px(160.0))
                                .font_family("monospace")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(theme.accent))
                                .child(entry.command.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(color(theme.text))
                                .child(entry.desc.clone()),
                        ),
                )
                .children(entry.shortcut.as_ref().map(|key| {
                    div()
                        .flex_none()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(color(theme.prompt_key_bg))
                        .font_family("monospace")
                        .text_size(px(font_meta - 0.5))
                        .text_color(color(theme.keyhint_suffix_fg))
                        .child(key.clone())
                }))
                .into_any_element(),
        );
    }

    div().flex().flex_col().gap(px(3.0)).children(rows).into_any_element()
}

fn render_keymap_body(state: &BuiltinViewState, theme: &ResolvedTheme) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let mut sections: Vec<AnyElement> = Vec::new();
    for mode in Mode::ALL {
        let bindings: Vec<&KeyBindingEntry> = state
            .keybindings
            .iter()
            .filter(|b| {
                b.mode == mode
                    && matches_filter(
                        &state.filter,
                        &[mode.as_str(), &b.keys, &b.command, b.desc.as_deref().unwrap_or("")],
                    )
            })
            .collect();
        if bindings.is_empty() {
            continue;
        }
        let (pill_bg, pill_fg) = mode_colors(theme, mode, false);
        sections.push(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .pb(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .pb(px(2.0))
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(pill_bg)
                                .text_size(px(font_meta - 0.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(pill_fg)
                                .child(mode.display_label()),
                        )
                        .child(
                            div()
                                .text_size(px(font_meta))
                                .text_color(color(theme.muted))
                                .child(format!("{} bindings", bindings.len())),
                        ),
                )
                .children(bindings.into_iter().map(|binding| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(color(theme.tab_even_bg))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_none()
                                        .min_w(px(72.0))
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(color(theme.prompt_key_bg))
                                        .font_family("monospace")
                                        .text_size(px(font_meta))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color(theme.keyhint_suffix_fg))
                                        .child(binding.keys.clone()),
                                )
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_color(color(theme.text))
                                        .child(binding.command.clone()),
                                ),
                        )
                        .children(binding.desc.as_ref().map(|desc| {
                            div()
                                .max_w(px(260.0))
                                .truncate()
                                .text_size(px(font_meta))
                                .text_color(color(theme.muted))
                                .child(desc.clone())
                        }))
                }))
                .into_any_element(),
        );
    }

    if sections.is_empty() {
        return render_empty_state("No keybindings match the filter.", theme);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .children(sections)
        .into_any_element()
}

fn render_settings_body(state: &BuiltinViewState, theme: &ResolvedTheme) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let filtered: Vec<&SettingEntry> = state
        .settings
        .iter()
        .filter(|s| {
            matches_filter(
                &state.filter,
                &[&s.group, &s.name, &s.value, &s.default_value, &s.description],
            )
        })
        .collect();
    if filtered.is_empty() {
        return render_empty_state("No matching settings.", theme);
    }

    let mut rows: Vec<AnyElement> = Vec::new();
    let mut last_group: Option<&str> = None;
    for entry in filtered {
        if !entry.group.is_empty() && last_group != Some(entry.group.as_str()) {
            last_group = Some(entry.group.as_str());
            rows.push(
                div()
                    .pt(px(if rows.is_empty() { 0.0 } else { 8.0 }))
                    .pb(px(3.0))
                    .px(px(6.0))
                    .text_size(px(font_meta))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme.completion_category_fg))
                    .child(entry.group.clone())
                    .into_any_element(),
            );
        }
        rows.push(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(6.0))
                .bg(color(if entry.is_modified {
                    theme.completion_odd_bg
                } else {
                    theme.tab_even_bg
                }))
                .border_1()
                .border_color(color(if entry.is_modified {
                    color_with_alpha_u32(theme.accent, 0x44)
                } else {
                    theme.tab_bg
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .when(entry.is_modified, |el| {
                                    el.child(div().flex_none().size(px(6.0)).rounded_full().bg(color(theme.accent)))
                                })
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color(theme.text))
                                        .child(entry.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(color_with_alpha(
                                            if entry.is_modified { theme.accent } else { theme.muted },
                                            0.16,
                                        ))
                                        .font_family("monospace")
                                        .text_size(px(font_meta))
                                        .text_color(color(if entry.is_modified { theme.accent } else { theme.text }))
                                        .child(entry.value.clone()),
                                )
                                .when(entry.is_modified, |el| {
                                    el.child(
                                        div()
                                            .text_size(px(font_meta - 0.5))
                                            .text_color(color(theme.muted))
                                            .child(format!("default: {}", entry.default_value)),
                                    )
                                }),
                        ),
                )
                .when(!entry.description.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(px(font_meta))
                            .text_color(color(theme.muted))
                            .child(entry.description.clone()),
                    )
                })
                .into_any_element(),
        );
    }

    div().flex().flex_col().gap(px(3.0)).children(rows).into_any_element()
}

fn render_plugins_body<S: 'static>(
    state: &BuiltinViewState,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let filtered: Vec<&PluginEntry> = state
        .plugins
        .iter()
        .filter(|p| matches_filter(&state.filter, &[&p.name, &p.version, &p.status, &p.description]))
        .collect();
    if filtered.is_empty() {
        return render_empty_state("No plugins installed.", theme);
    }

    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(filtered.into_iter().enumerate().map(|(plugin_idx, plugin)| {
            let toggle_handler = on_action.clone();
            let plugin_name = plugin.name.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .p(px(12.0))
                .rounded(px(8.0))
                .bg(color(theme.tab_even_bg))
                .border_1()
                .border_color(color(theme.frame_border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color(theme.tab_selected_fg))
                                        .child(plugin.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(font_meta))
                                        .text_color(color(theme.muted))
                                        .child(format!("v{}", plugin.version)),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(color_with_alpha(
                                            if plugin.enabled {
                                                theme.status_url_https
                                            } else {
                                                theme.muted
                                            },
                                            0.18,
                                        ))
                                        .text_size(px(font_meta - 0.5))
                                        .text_color(color(if plugin.enabled {
                                            theme.status_url_https
                                        } else {
                                            theme.muted
                                        }))
                                        .child(plugin.status.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id(("plugin-toggle", plugin_idx))
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .bg(color(theme.field_bg))
                                .border_1()
                                .border_color(color(theme.field_border))
                                .text_size(px(font_meta))
                                .text_color(color(theme.text))
                                .hover(|style| style.bg(color(theme.hover)))
                                .child(if plugin.enabled { "Disable" } else { "Enable" })
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    toggle_handler(app, ChromeAction::TogglePlugin(plugin_name.clone()), window, cx);
                                })),
                        ),
                )
                .when(!plugin.description.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(px(font_meta))
                            .text_color(color(theme.muted))
                            .child(plugin.description.clone()),
                    )
                })
                .when(
                    !plugin.approved_permissions.is_empty() || !plugin.requested_permissions.is_empty(),
                    |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(4.0))
                                .children(plugin.approved_permissions.iter().map(|perm| {
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(color_with_alpha(theme.status_url_https, 0.14))
                                        .text_size(px(font_meta - 0.5))
                                        .text_color(color(theme.status_url_https))
                                        .child(format!("✓ {perm}"))
                                }))
                                .children(plugin.requested_permissions.iter().map(|perm| {
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(color_with_alpha(theme.msg_warning_fg, 0.16))
                                        .text_size(px(font_meta - 0.5))
                                        .text_color(color(theme.msg_warning_fg))
                                        .child(format!("? {perm}"))
                                })),
                        )
                    },
                )
        }))
        .into_any_element()
}

fn render_messages_body(state: &BuiltinViewState, theme: &ResolvedTheme) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let filtered: Vec<&LogMessageEntry> = state
        .messages
        .iter()
        .filter(|m| matches_filter(&state.filter, &[&m.source, &m.text, &m.timestamp]))
        .collect();
    if filtered.is_empty() {
        return render_empty_state("No messages recorded.", theme);
    }

    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .children(filtered.into_iter().map(|entry| {
            let (bg, fg) = message_colors(theme, entry.level);
            let badge = match entry.level {
                MessageLevel::Info => "INFO",
                MessageLevel::Warning => "WARN",
                MessageLevel::Error => "ERR",
            };
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(bg)
                .child(
                    div()
                        .flex_none()
                        .font_family("monospace")
                        .text_size(px(font_meta - 0.5))
                        .text_color(color(theme.muted))
                        .child(entry.timestamp.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .min_w(px(38.0))
                        .font_family("monospace")
                        .text_size(px(font_meta - 0.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(fg)
                        .child(badge),
                )
                .when(!entry.source.is_empty(), |el| {
                    el.child(
                        div()
                            .flex_none()
                            .px(px(5.0))
                            .py(px(0.5))
                            .rounded(px(4.0))
                            .bg(color_with_alpha(theme.text, 0.08))
                            .text_size(px(font_meta - 1.0))
                            .text_color(color(theme.muted))
                            .child(entry.source.clone()),
                    )
                })
                .child(div().flex_1().min_w_0().text_color(fg).child(entry.text.clone()))
        }))
        .into_any_element()
}

fn color_with_alpha_u32(rgba_hex: u32, alpha: u8) -> u32 {
    crate::ui::theme::with_alpha_u32(rgba_hex, alpha)
}

#[cfg(test)]
mod builtin_views_tests;
