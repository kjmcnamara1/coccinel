/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Adaptive vertical sidebar (expanded Zen/Ardia/Zephium mode and collapsed icon rail),
//! tab title interpolation, workspace filtering, and the shared frosted URL pill.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, FontWeight, MouseButton, MouseDownEvent, Role, Window, div, px};

use super::favicon::render_favicon_badge;
use super::{ActionHandler, ChromeAction, ChromeModel};
use crate::contract::{ResolvedTheme, TabPosition, TabShow, TabSummary, WorkspaceInfo};
use crate::types::ViewId;
use crate::ui::theme::{
    blend_colors, color, color_with_alpha, effective_accent, meta_font_size, ui_font_size, url_color, with_alpha_u32,
};

/// Width below which the vertical sidebar collapses into the compact icon rail.
pub const SIDEBAR_RAIL_THRESHOLD: f32 = 100.0;
/// Width at or above which the vertical sidebar renders full titles and labels.
pub const SIDEBAR_EXPANDED_THRESHOLD: f32 = 140.0;

#[derive(Clone)]
struct DraggedChromeTab {
    view: ViewId,
    title: String,
    bg: u32,
    border: u32,
    fg: u32,
}

impl Render for DraggedChromeTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .py(px(6.0))
            .max_w(px(210.0))
            .truncate()
            .rounded(px(8.0))
            .bg(color(self.bg))
            .border_1()
            .border_color(color(self.border))
            .text_size(px(12.0))
            .text_color(color(self.fg))
            .shadow_md()
            .child(self.title.clone())
    }
}

/// Extracts the host portion from a URL string without pulling in a URL parser crate.
pub fn extract_host(url: &str) -> &str {
    let trimmed = url.trim();
    let Some((_, rest)) = trimmed.split_once("://") else {
        if let Some((before_port, port)) = trimmed.rsplit_once(':')
            && !port.is_empty()
            && port.bytes().all(|b| b.is_ascii_digit())
            && !before_port.contains('/')
        {
            return before_port;
        }
        return trimmed;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, rest)| rest);
    if host_port.starts_with('[') {
        host_port.find(']').map_or(host_port, |end| &host_port[..=end])
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    }
}

/// Splits a URL into `(scheme_prefix, host, remainder)` for typographic host emphasis.
pub fn split_url_parts(url: &str) -> (&str, &str, &str) {
    let trimmed = url.trim();
    let (scheme, after_scheme) = match trimmed.find("://") {
        Some(idx) => (&trimmed[..idx + 3], &trimmed[idx + 3..]),
        None => ("", trimmed),
    };
    let authority_end = after_scheme.find(['/', '?', '#']).unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let rest = &after_scheme[authority_end..];
    match authority.rfind('@') {
        Some(at) => (&trimmed[..scheme.len() + at + 1], &authority[at + 1..], rest),
        None => (scheme, authority, rest),
    }
}

/// Formats a tab title using Riptide placeholders:
/// `{index}`, `{aligned_index}`, `{current_title}`, `{current_url}`, `{host}`,
/// `{perc}`, `{audio}`, `{media}`, `{private}`.
pub fn format_tab_title(format: &str, tab: &TabSummary, total: usize) -> String {
    let one_based = tab.index + 1;
    let digits = total.max(1).to_string().len();
    let aligned_index = format!("{one_based:0digits$}");
    let title = if tab.title.trim().is_empty() {
        if tab.url.trim().is_empty() || tab.url == "about:blank" {
            "New tab"
        } else {
            extract_host(&tab.url)
        }
    } else {
        tab.title.trim()
    };
    let host = extract_host(&tab.url);
    let perc = if tab.is_loading { "…" } else { "" };
    let audio = if tab.is_muted {
        "[M]"
    } else if tab.is_playing_audio {
        "♪"
    } else {
        ""
    };
    let media = if tab.is_playing_audio {
        if tab.is_muted { "[M]" } else { "♪" }
    } else {
        ""
    };
    let private = if tab.is_private { "[P]" } else { "" };

    let template = if format.trim().is_empty() {
        "{aligned_index}: {current_title}"
    } else {
        format
    };

    let mut rendered = String::with_capacity(template.len() + title.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        rendered.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        // A stray `{` before a field, as in `a { {host}`, stays literal and the field still expands.
        let Some(close) = after_open.find('}').filter(|&close| !after_open[..close].contains('{')) else {
            rendered.push('{');
            rest = after_open;
            continue;
        };
        let key = &after_open[..close];
        match key {
            "index" => rendered.push_str(&one_based.to_string()),
            "aligned_index" => rendered.push_str(&aligned_index),
            "current_title" => rendered.push_str(title),
            "current_url" => rendered.push_str(&tab.url),
            "host" => rendered.push_str(host),
            "perc" => rendered.push_str(perc),
            "audio" => rendered.push_str(audio),
            "media" => rendered.push_str(media),
            "private" => rendered.push_str(private),
            other => {
                rendered.push('{');
                rendered.push_str(other);
                rendered.push('}');
            }
        }
        rest = &after_open[close + 1..];
    }
    rendered.push_str(rest);
    collapse_whitespace(&rendered)
}

fn collapse_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Evaluates whether the tab bar or sidebar should be rendered.
pub fn should_show_tabs(
    show: TabShow,
    tab_count: usize,
    compact: bool,
    is_switching: bool,
    is_fullscreen: bool,
) -> bool {
    if is_fullscreen || compact {
        return false;
    }
    match show {
        TabShow::Always => true,
        TabShow::Never => false,
        TabShow::Multiple => tab_count > 1,
        TabShow::Switching => is_switching,
    }
}

/// Splits tabs into `(pinned, regular)` filtered to `active_workspace_id` when provided.
pub fn filter_workspace_tabs(
    tabs: &[TabSummary],
    active_workspace_id: Option<u64>,
) -> (Vec<&TabSummary>, Vec<&TabSummary>) {
    let mut pinned = Vec::new();
    let mut regular = Vec::new();
    for tab in tabs {
        if let Some(ws_id) = active_workspace_id
            && tab.workspace_id != ws_id
        {
            continue;
        }
        if tab.is_pinned {
            pinned.push(tab);
        } else {
            regular.push(tab);
        }
    }
    (pinned, regular)
}

pub fn active_workspace_info(model: &ChromeModel) -> Option<&WorkspaceInfo> {
    let id = model.active_workspace_id?;
    model.workspaces.iter().find(|ws| ws.id == id)
}

/// Renders the shared frosted URL / omnibox pill used in both the expanded sidebar and topbar.
pub fn render_url_pill<S: 'static>(
    model: &ChromeModel,
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let font_ui = ui_font_size(theme);
    let font_meta = meta_font_size(theme);
    let radius = theme.tab_radius.max(6.0);

    if let Some(field) = &model.location_field {
        let bounds_cell = model.location_bounds.clone();
        return div()
            .id("chrome-url-pill-editing")
            .key_context("LocationField")
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h(px(32.0))
            .px(px(6.0))
            .rounded(px(radius))
            .bg(color(theme.field_bg))
            .border_1()
            .border_color(color(theme.field_focus_border))
            .children(bounds_cell.map(|cell| {
                gpui::canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| ())
                    .absolute()
                    .size_full()
            }))
            .child(div().flex_1().min_w_0().child(field.clone()))
            .into_any_element();
    }

    let active_tab = model.tabs.iter().find(|tab| tab.is_active);
    let url = active_tab
        .map(|tab| tab.url.as_str())
        .unwrap_or(model.statusbar.active_url.as_str());
    let has_error = active_tab.is_some_and(|tab| tab.has_error) || model.statusbar.has_error;
    let blocked_count = active_tab.map_or(model.statusbar.blocked_count, |tab| tab.blocked_count);
    let zoom_percent = active_tab.map_or(model.statusbar.zoom_percent, |tab| tab.zoom_percent);

    let security_glyph = if has_error {
        "!"
    } else if url.starts_with("https://") {
        "🔒"
    } else if url.starts_with("http://") {
        "○"
    } else {
        "◇"
    };
    let security_color = url_color(theme, url, has_error);

    let url_display = if url.trim().is_empty() || url == "about:blank" {
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(font_ui - 0.5))
            .text_color(color(theme.muted))
            .child("Search or enter address")
    } else {
        let (_scheme, host, rest) = split_url_parts(url);
        let host_text = if host.is_empty() { url } else { host };
        let path_text = if host.is_empty() { "" } else { rest };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(font_ui - 0.5))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color(theme.text))
                    .child(host_text.to_owned()),
            )
            .when(!path_text.is_empty() && path_text != "/", |el| {
                el.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(color(theme.muted))
                        .child(path_text.to_owned()),
                )
            })
    };

    let click_url = on_action.clone();
    let click_adblock = on_action.clone();
    let click_dark = on_action.clone();
    let click_zoom = on_action.clone();

    div()
        .id("chrome-url-pill")
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(6.0))
        .h(px(32.0))
        .px(px(9.0))
        .rounded(px(radius))
        .bg(color(theme.field_bg))
        .border_1()
        .border_color(color(theme.field_border))
        .hover(|style| {
            style
                .bg(blend_colors(theme.field_bg, theme.hover, 0.7))
                .border_color(color_with_alpha(accent, 0.45))
        })
        .on_click(cx.listener(move |state, _, window, cx| {
            click_url(state, ChromeAction::EditLocation, window, cx);
        }))
        .child(
            div()
                .flex_none()
                .text_size(px(font_meta))
                .text_color(security_color)
                .child(security_glyph),
        )
        .child(url_display)
        .when(blocked_count > 0, |el| {
            el.child(
                div()
                    .id("url-adblock-chip")
                    .flex_none()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(5.0))
                    .bg(color_with_alpha(
                        if model.adblock_enabled {
                            theme.status_url_https
                        } else {
                            theme.muted
                        },
                        0.16,
                    ))
                    .text_size(px(font_meta - 1.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color(if model.adblock_enabled {
                        theme.status_url_https
                    } else {
                        theme.muted
                    }))
                    .child(format!("🛡 {blocked_count}"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        cx.stop_propagation();
                        click_adblock(state, ChromeAction::ToggleAdblock, window, cx);
                    })),
            )
        })
        .when(model.force_dark, |el| {
            el.child(
                div()
                    .id("url-dark-chip")
                    .flex_none()
                    .px(px(4.0))
                    .py(px(1.0))
                    .rounded(px(5.0))
                    .bg(color_with_alpha(accent, 0.18))
                    .text_size(px(font_meta - 1.0))
                    .text_color(color(accent))
                    .child("◐")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        cx.stop_propagation();
                        click_dark(state, ChromeAction::ToggleDarkMode, window, cx);
                    })),
            )
        })
        .when(zoom_percent != 100 && zoom_percent > 0, |el| {
            el.child(
                div()
                    .id("url-zoom-chip")
                    .flex_none()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(5.0))
                    .bg(color(theme.tab_hover_bg))
                    .text_size(px(font_meta - 1.0))
                    .text_color(color(theme.muted))
                    .child(format!("{zoom_percent}%"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        cx.stop_propagation();
                        click_zoom(state, ChromeAction::ResetZoom, window, cx);
                    })),
            )
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub fn render_icon_button<S: 'static>(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    enabled: bool,
    theme: &ResolvedTheme,
    size_px: f32,
    action: ChromeAction,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let handler = on_action.clone();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded(px(6.0))
        .text_size(px(14.0))
        .text_color(color(if enabled { theme.icon } else { theme.disabled }))
        .when(enabled, |btn| {
            btn.hover(|style| style.bg(color(theme.hover)))
                .on_click(cx.listener(move |state, _, window, cx| {
                    handler(state, action.clone(), window, cx);
                }))
        })
        .child(glyph)
        .into_any_element()
}

/// Renders the vertical sidebar on the left or right edge in either expanded or collapsed rail mode.
pub fn render_sidebar<S: 'static>(model: &ChromeModel, cx: &Context<S>, on_action: &ActionHandler<S>) -> AnyElement {
    let theme = &model.config.theme;
    let width = model.config.sidebar_width.max(44.0);
    let is_rail = model.config.sidebar_collapsed || width < SIDEBAR_RAIL_THRESHOLD;
    let ws = active_workspace_info(model);
    let accent = effective_accent(theme, ws.map(|w| w.accent), model.is_private);
    let surface = blend_colors(theme.tab_bar_bg, accent, if model.is_private { 0.08 } else { 0.035 });
    let is_right = model.config.tab_position == TabPosition::Right;
    let border_col = color(theme.frame_border);

    let (pinned, regular) = filter_workspace_tabs(&model.tabs, model.active_workspace_id);
    let effective_width = if is_rail {
        width.clamp(48.0, 60.0)
    } else {
        width.max(SIDEBAR_EXPANDED_THRESHOLD)
    };

    let container = div()
        .id("chrome-sidebar")
        .flex()
        .flex_none()
        .flex_col()
        .h_full()
        .w(px(effective_width))
        .bg(surface)
        .when(is_right, |el| el.border_l_1().border_color(border_col))
        .when(!is_right, |el| el.border_r_1().border_color(border_col));

    if is_rail {
        render_icon_rail(container, model, &pinned, &regular, accent, cx, on_action)
    } else {
        render_expanded_sidebar(container, model, ws, &pinned, &regular, accent, cx, on_action)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_expanded_sidebar<S: 'static>(
    container: gpui::Stateful<Div>,
    model: &ChromeModel,
    ws: Option<&WorkspaceInfo>,
    pinned: &[&TabSummary],
    regular: &[&TabSummary],
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let font_meta = meta_font_size(theme);
    let total_tabs = model.tabs.len().max(1);

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(1.0))
                .child(render_icon_button(
                    "sb-back",
                    "Back",
                    "←",
                    model.can_go_back,
                    theme,
                    26.0,
                    ChromeAction::GoBack,
                    cx,
                    on_action,
                ))
                .child(render_icon_button(
                    "sb-forward",
                    "Forward",
                    "→",
                    model.can_go_forward,
                    theme,
                    26.0,
                    ChromeAction::GoForward,
                    cx,
                    on_action,
                ))
                .child(render_icon_button(
                    "sb-reload",
                    "Reload",
                    if model.statusbar.is_loading { "×" } else { "↻" },
                    true,
                    theme,
                    26.0,
                    ChromeAction::Reload,
                    cx,
                    on_action,
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .when(model.is_private, |el| {
                    el.child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(color_with_alpha(theme.status_private_bg, 0.25))
                            .text_size(px(font_meta - 1.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(theme.status_private_bg))
                            .child("PRIVATE"),
                    )
                })
                .child(render_icon_button(
                    "sb-rail-toggle",
                    "Collapse sidebar",
                    "◧",
                    true,
                    theme,
                    26.0,
                    ChromeAction::ToggleSidebarCollapsed,
                    cx,
                    on_action,
                ))
                .child(render_icon_button(
                    "sb-compact",
                    "Toggle compact mode",
                    "⤢",
                    true,
                    theme,
                    26.0,
                    ChromeAction::ToggleCompact,
                    cx,
                    on_action,
                )),
        );

    let url_row = div()
        .flex()
        .flex_none()
        .child(render_url_pill(model, accent, cx, on_action));

    let essentials = (!pinned.is_empty()).then(|| {
        div().grid().grid_cols(3).gap(px(6.0)).flex_none().children(
            pinned
                .iter()
                .map(|tab| render_essential_tile(tab, model, accent, cx, on_action)),
        )
    });

    let ws_header = ws.map(|info| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(4.0))
            .pt(px(2.0))
            .text_size(px(font_meta))
            .text_color(color(theme.muted))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(div().text_color(color(accent)).child(info.icon.clone()))
                    .child(div().font_weight(FontWeight::MEDIUM).child(info.name.clone())),
            )
            .child(div().child(format!("{}", regular.len())))
    });

    let new_tab_handler = on_action.clone();
    let new_tab_btn = div()
        .id("sb-new-tab")
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(32.0))
        .px(px(9.0))
        .rounded(px(theme.tab_radius.max(6.0)))
        .text_size(px(ui_font_size(theme) - 0.5))
        .text_color(color(theme.muted))
        .hover(|style| style.bg(color(theme.tab_hover_bg)).text_color(color(theme.text)))
        .on_click(cx.listener(move |state, _, window, cx| {
            new_tab_handler(state, ChromeAction::NewTab, window, cx);
        }))
        .child(div().text_size(px(15.0)).child("+"))
        .child("New tab");

    let tab_list = div()
        .id("sidebar-tabs-scroll")
        .flex()
        .flex_1()
        .flex_col()
        .gap(px(3.0))
        .min_h_0()
        .overflow_y_scroll()
        .children(ws_header)
        .children(
            regular
                .iter()
                .map(|tab| render_sidebar_tab_row(tab, total_tabs, model, accent, cx, on_action)),
        )
        .child(new_tab_btn);

    let footer = render_workspace_bar(model, accent, cx, on_action);

    container
        .p(px(8.0))
        .gap(px(8.0))
        .child(header)
        .child(url_row)
        .children(essentials)
        .child(div().h(px(1.0)).w_full().bg(color_with_alpha(theme.frame_border, 0.7)))
        .child(tab_list)
        .child(footer)
        .into_any_element()
}

fn render_essential_tile<S: 'static>(
    tab: &TabSummary,
    model: &ChromeModel,
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let cached = model.favicon_cache.get(&tab.view);
    let label = if tab.title.is_empty() {
        extract_host(&tab.url)
    } else {
        tab.title.as_str()
    };
    let view = tab.view;
    let select_handler = on_action.clone();
    let close_handler = on_action.clone();
    let bg = if tab.is_active {
        blend_colors(theme.tab_selected_bg, accent, 0.16)
    } else {
        color(theme.tab_pinned_bg)
    };
    let border = if tab.is_active {
        with_alpha_u32(accent, 0xb8)
    } else {
        theme.frame_border
    };

    div()
        .id(("essential-tile", view))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .h(px(40.0))
        .rounded(px(theme.tab_radius.max(8.0)))
        .bg(bg)
        .border_1()
        .border_color(color(border))
        .hover(|style| style.bg(color(theme.tab_hover_bg)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                select_handler(state, ChromeAction::SelectTab(view), window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                close_handler(state, ChromeAction::CloseTab(view), window, cx);
            }),
        )
        .child(render_favicon_badge(
            tab.favicon.as_ref(),
            cached,
            label,
            18.0,
            theme,
            tab.is_active,
            accent,
        ))
        .when(tab.is_playing_audio || tab.is_muted || tab.is_asking, |el| {
            let dot_color = if tab.is_asking {
                theme.palette.yellow
            } else if tab.is_muted {
                theme.muted
            } else {
                accent
            };
            el.child(
                div()
                    .absolute()
                    .top(px(5.0))
                    .right(px(5.0))
                    .size(px(6.0))
                    .rounded_full()
                    .bg(color(dot_color)),
            )
        })
        .when(tab.is_loading || tab.has_error, |el| {
            el.child(
                div()
                    .absolute()
                    .bottom(px(2.0))
                    .left(px(8.0))
                    .right(px(8.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(color(if tab.has_error {
                        theme.tab_indicator_error
                    } else {
                        theme.tab_indicator_start
                    })),
            )
        })
        .into_any_element()
}

fn render_sidebar_tab_row<S: 'static>(
    tab: &TabSummary,
    total: usize,
    model: &ChromeModel,
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let font_ui = ui_font_size(theme);
    let cached = model.favicon_cache.get(&tab.view);
    let title = format_tab_title(&model.config.tab_title_format, tab, total);
    let fallback = if tab.title.is_empty() {
        extract_host(&tab.url)
    } else {
        tab.title.as_str()
    };

    let view = tab.view;
    let tab_index = tab.index;
    let select_handler = on_action.clone();
    let close_middle_handler = on_action.clone();
    let close_btn_handler = on_action.clone();
    let mute_handler = on_action.clone();
    let drop_handler = on_action.clone();

    let row_bg = if tab.is_active {
        blend_colors(theme.tab_selected_bg, accent, 0.12)
    } else if tab.index.is_multiple_of(2) {
        color(theme.tab_even_bg)
    } else {
        color(theme.tab_bg)
    };
    let fg = if tab.is_active {
        theme.tab_selected_fg
    } else {
        theme.tab_fg
    };
    let dragged = DraggedChromeTab {
        view: tab.view,
        title: title.clone(),
        bg: theme.tab_selected_bg,
        border: theme.frame_border,
        fg: theme.tab_selected_fg,
    };

    div()
        .id(("sb-tab", tab.view))
        .group("sb-tab")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .h(px(34.0))
        .pl(px(10.0))
        .pr(px(6.0))
        .rounded(px(theme.tab_radius.max(7.0)))
        .bg(row_bg)
        .when(tab.is_active, |row| {
            row.border_1().border_color(color(theme.frame_border))
        })
        .when(!tab.is_active, |row| {
            row.hover(|style| style.bg(color(theme.tab_hover_bg)))
        })
        .when(tab.is_active, |row| {
            row.child(
                div()
                    .absolute()
                    .left(px(2.0))
                    .top(px(8.0))
                    .bottom(px(8.0))
                    .w(px(3.0))
                    .rounded_full()
                    .bg(color(accent)),
            )
        })
        .child(render_favicon_badge(
            tab.favicon.as_ref(),
            cached,
            fallback,
            16.0,
            theme,
            tab.is_active,
            accent,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(font_ui - 0.5))
                .font_weight(if tab.is_active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(color(fg))
                .child(title),
        )
        .when(tab.is_asking, |row| {
            row.child(
                div()
                    .flex_none()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(color(theme.palette.yellow)),
            )
        })
        .when(tab.is_playing_audio || tab.is_muted, |row| {
            row.child(
                div()
                    .id(("sb-tab-mute", tab.view))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(20.0))
                    .rounded(px(5.0))
                    .text_size(px(11.0))
                    .text_color(color(if tab.is_muted { theme.muted } else { accent }))
                    .hover(|style| style.bg(color(theme.hover)))
                    .child(if tab.is_muted { "🔇" } else { "♪" })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        cx.stop_propagation();
                        mute_handler(state, ChromeAction::ToggleMute(view), window, cx);
                    })),
            )
        })
        .child(
            div()
                .id(("sb-tab-close", view))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(px(5.0))
                .text_size(px(12.0))
                .text_color(color(theme.muted))
                .when(!tab.is_active, |close| close.opacity(0.0))
                .group_hover("sb-tab", |style| style.opacity(1.0))
                .hover(|style| style.bg(color(theme.hover)).text_color(color(theme.text)))
                .child("×")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |state, _, window, cx| {
                    cx.stop_propagation();
                    close_btn_handler(state, ChromeAction::CloseTab(view), window, cx);
                })),
        )
        .when(tab.is_loading || tab.has_error, |row| {
            row.child(
                div()
                    .absolute()
                    .bottom(px(1.0))
                    .left(px(10.0))
                    .right(px(10.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(color(if tab.has_error {
                        theme.tab_indicator_error
                    } else {
                        theme.tab_indicator_start
                    })),
            )
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                select_handler(state, ChromeAction::SelectTab(view), window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                close_middle_handler(state, ChromeAction::CloseTab(view), window, cx);
            }),
        )
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedChromeTab>(|style, _, _, _| style)
        .on_drop(cx.listener(move |state, dragged: &DraggedChromeTab, window, cx| {
            drop_handler(
                state,
                ChromeAction::MoveTab {
                    from: dragged.view,
                    to_index: tab_index,
                },
                window,
                cx,
            );
        }))
        .into_any_element()
}

fn render_workspace_bar<S: 'static>(
    model: &ChromeModel,
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let font_meta = meta_font_size(theme);
    let new_ws_handler = on_action.clone();

    let pills = model.workspaces.iter().map(|ws| {
        let ws_id = ws.id;
        let is_active = model.active_workspace_id == Some(ws_id);
        let ws_accent = effective_accent(theme, Some(ws.accent), model.is_private);
        let handler = on_action.clone();
        div()
            .id(("ws-pill", ws_id))
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(px(7.0))
            .h(px(26.0))
            .rounded(px(7.0))
            .when(is_active, |el| {
                el.bg(color_with_alpha(ws_accent, 0.22))
                    .border_1()
                    .border_color(color_with_alpha(ws_accent, 0.55))
                    .text_color(color(theme.tab_selected_fg))
            })
            .when(!is_active, |el| {
                el.text_color(color(theme.muted))
                    .hover(|style| style.bg(color(theme.tab_hover_bg)).text_color(color(theme.text)))
            })
            .on_click(cx.listener(move |state, _, window, cx| {
                handler(state, ChromeAction::SwitchWorkspace(ws_id), window, cx);
            }))
            .child(div().text_size(px(12.0)).child(ws.icon.clone()))
            .when(is_active, |el| {
                el.child(
                    div()
                        .max_w(px(78.0))
                        .truncate()
                        .text_size(px(font_meta))
                        .font_weight(FontWeight::MEDIUM)
                        .child(ws.name.clone()),
                )
            })
    });

    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .pt(px(6.0))
        .border_t_1()
        .border_color(color_with_alpha(theme.frame_border, 0.7))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(3.0))
                .overflow_hidden()
                .children(pills),
        )
        .child(
            div()
                .id("ws-add")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.0))
                .rounded(px(7.0))
                .text_size(px(14.0))
                .text_color(color(accent))
                .hover(|style| style.bg(color(theme.tab_hover_bg)))
                .child("+")
                .on_click(cx.listener(move |state, _, window, cx| {
                    new_ws_handler(state, ChromeAction::NewWorkspace, window, cx);
                })),
        )
        .into_any_element()
}

/// Collapsed icon rail (50–56px wide, matching `tabrail.riptide`).
fn render_icon_rail<S: 'static>(
    container: gpui::Stateful<Div>,
    model: &ChromeModel,
    pinned: &[&TabSummary],
    regular: &[&TabSummary],
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let new_tab_handler = on_action.clone();

    let top_controls = div()
        .flex()
        .flex_none()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .child(render_icon_button(
            "rail-expand",
            "Expand sidebar",
            "◧",
            true,
            theme,
            32.0,
            ChromeAction::ToggleSidebarCollapsed,
            cx,
            on_action,
        ))
        .child(render_icon_button(
            "rail-url",
            "Edit location",
            "⌕",
            true,
            theme,
            32.0,
            ChromeAction::EditLocation,
            cx,
            on_action,
        ));

    let tiles = pinned
        .iter()
        .chain(regular.iter())
        .map(|tab| render_rail_tile(tab, model, accent, cx, on_action));

    let tab_scroll = div()
        .id("rail-tabs-scroll")
        .flex()
        .flex_1()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .min_h_0()
        .overflow_y_scroll()
        .children(tiles)
        .child(
            div()
                .id("rail-new-tab")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(36.0))
                .rounded(px(theme.tab_radius.max(8.0)))
                .text_size(px(16.0))
                .text_color(color(theme.muted))
                .hover(|style| style.bg(color(theme.tab_hover_bg)).text_color(color(theme.text)))
                .child("+")
                .on_click(cx.listener(move |state, _, window, cx| {
                    new_tab_handler(state, ChromeAction::NewTab, window, cx);
                })),
        );

    let ws_dots = (!model.workspaces.is_empty()).then(|| {
        div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(5.0))
            .pt(px(6.0))
            .border_t_1()
            .border_color(color_with_alpha(theme.frame_border, 0.7))
            .children(model.workspaces.iter().map(|ws| {
                let ws_id = ws.id;
                let is_active = model.active_workspace_id == Some(ws_id);
                let ws_accent = effective_accent(theme, Some(ws.accent), model.is_private);
                let handler = on_action.clone();
                div()
                    .id(("rail-ws", ws_id))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(px(8.0))
                    .when(is_active, |el| {
                        el.bg(color_with_alpha(ws_accent, 0.24))
                            .border_1()
                            .border_color(color_with_alpha(ws_accent, 0.6))
                    })
                    .when(!is_active, |el| el.hover(|style| style.bg(color(theme.tab_hover_bg))))
                    .text_size(px(13.0))
                    .child(ws.icon.clone())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        handler(state, ChromeAction::SwitchWorkspace(ws_id), window, cx);
                    }))
            }))
    });

    container
        .py(px(8.0))
        .px(px(4.0))
        .items_center()
        .gap(px(8.0))
        .child(top_controls)
        .child(
            div()
                .h(px(1.0))
                .w(px(28.0))
                .bg(color_with_alpha(theme.frame_border, 0.7)),
        )
        .child(tab_scroll)
        .children(ws_dots)
        .into_any_element()
}

fn render_rail_tile<S: 'static>(
    tab: &TabSummary,
    model: &ChromeModel,
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let cached = model.favicon_cache.get(&tab.view);
    let label = if tab.title.is_empty() {
        extract_host(&tab.url)
    } else {
        tab.title.as_str()
    };
    let view = tab.view;
    let select_handler = on_action.clone();
    let close_handler = on_action.clone();

    let bg = if tab.is_active {
        blend_colors(theme.tab_selected_bg, accent, 0.16)
    } else if tab.is_pinned {
        color(theme.tab_pinned_bg)
    } else {
        color(theme.tab_bg)
    };
    let border = if tab.is_active {
        with_alpha_u32(accent, 0xcc)
    } else if tab.is_pinned {
        theme.frame_border
    } else {
        with_alpha_u32(theme.frame_border, 0x10)
    };

    div()
        .id(("rail-tab", view))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(40.0))
        .rounded(px(theme.tab_radius.max(8.0)))
        .bg(bg)
        .border_1()
        .border_color(color(border))
        .hover(|style| style.bg(color(theme.tab_hover_bg)))
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(4.0))
                .text_size(px(8.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(if tab.is_active { accent } else { theme.muted }))
                .child(format!("{}", tab.index + 1)),
        )
        .child(render_favicon_badge(
            tab.favicon.as_ref(),
            cached,
            label,
            18.0,
            theme,
            tab.is_active,
            accent,
        ))
        .when(tab.is_asking || tab.is_muted || tab.is_playing_audio, |el| {
            let dot_color = if tab.is_asking {
                theme.palette.yellow
            } else if tab.is_muted {
                theme.muted
            } else {
                accent
            };
            el.child(
                div()
                    .absolute()
                    .top(px(3.0))
                    .right(px(3.0))
                    .size(px(6.0))
                    .rounded_full()
                    .bg(color(dot_color)),
            )
        })
        .when(tab.is_loading || tab.has_error, |el| {
            el.child(
                div()
                    .absolute()
                    .bottom(px(2.0))
                    .left(px(6.0))
                    .right(px(6.0))
                    .h(px(2.5))
                    .rounded_full()
                    .bg(color(if tab.has_error {
                        theme.tab_indicator_error
                    } else {
                        theme.tab_indicator_start
                    })),
            )
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                select_handler(state, ChromeAction::SelectTab(view), window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                close_handler(state, ChromeAction::CloseTab(view), window, cx);
            }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::TabSummary;

    fn sample_tab(index: usize, view: ViewId, title: &str, url: &str, workspace_id: u64) -> TabSummary {
        TabSummary {
            index,
            view,
            title: title.to_owned(),
            url: url.to_owned(),
            is_active: index == 0,
            is_pinned: false,
            is_loading: false,
            is_muted: false,
            is_playing_audio: false,
            is_private: false,
            has_error: false,
            is_asking: false,
            blocked_count: 0,
            zoom_percent: 100,
            workspace_id,
            favicon: None,
        }
    }

    #[test]
    fn extract_host_handles_schemes_ports_paths_and_ipv6() {
        assert_eq!(extract_host("https://ladybird.org/docs?a=1#top"), "ladybird.org");
        assert_eq!(extract_host("http://user:pass@localhost:8080/path"), "localhost");
        assert_eq!(extract_host("http://[::1]:9000/test"), "[::1]");
        assert_eq!(extract_host("about:blank"), "about:blank");
    }

    #[test]
    fn format_tab_title_interpolates_all_placeholders() {
        let mut tab = sample_tab(2, 10, "Ladybird Docs", "https://docs.ladybird.org/guide", 1);
        tab.is_loading = true;
        tab.is_playing_audio = true;
        tab.is_private = true;

        let out = format_tab_title(
            "{aligned_index} ({index}) {private} {media} {current_title} — {host} {perc} [{current_url}]",
            &tab,
            12,
        );
        assert_eq!(
            out,
            "03 (3) [P] ♪ Ladybird Docs — docs.ladybird.org … [https://docs.ladybird.org/guide]"
        );

        tab.is_muted = true;
        tab.is_loading = false;
        assert_eq!(
            format_tab_title("{audio} {current_title}", &tab, 3),
            "[M] Ladybird Docs"
        );
    }

    #[test]
    fn format_tab_title_falls_back_when_empty() {
        let tab = sample_tab(0, 1, "", "about:blank", 0);
        assert_eq!(format_tab_title("", &tab, 1), "1: New tab");

        let tab_url = sample_tab(0, 2, "", "https://example.com/a", 0);
        assert_eq!(format_tab_title("{current_title}", &tab_url, 1), "example.com");
    }

    #[test]
    fn should_show_tabs_respects_all_modes() {
        assert!(should_show_tabs(TabShow::Always, 1, false, false, false));
        assert!(!should_show_tabs(TabShow::Always, 1, true, false, false));
        assert!(!should_show_tabs(TabShow::Always, 1, false, false, true));
        assert!(!should_show_tabs(TabShow::Never, 5, false, true, false));
        assert!(!should_show_tabs(TabShow::Multiple, 1, false, false, false));
        assert!(should_show_tabs(TabShow::Multiple, 2, false, false, false));
        assert!(!should_show_tabs(TabShow::Switching, 3, false, false, false));
        assert!(should_show_tabs(TabShow::Switching, 3, false, true, false));
    }

    #[test]
    fn filter_workspace_tabs_separates_pinned_and_filters_by_workspace() {
        let mut t1 = sample_tab(0, 1, "Mail", "https://mail.example", 1);
        t1.is_pinned = true;
        let t2 = sample_tab(1, 2, "Code", "https://git.example", 1);
        let t3 = sample_tab(2, 3, "News", "https://news.example", 2);
        let tabs = [t1, t2, t3];

        let (pinned, regular) = filter_workspace_tabs(&tabs, Some(1));
        assert_eq!(pinned.iter().map(|t| t.view).collect::<Vec<_>>(), vec![1]);
        assert_eq!(regular.iter().map(|t| t.view).collect::<Vec<_>>(), vec![2]);

        let (all_pinned, all_regular) = filter_workspace_tabs(&tabs, None);
        assert_eq!(all_pinned.len(), 1);
        assert_eq!(all_regular.len(), 2);
    }
}
