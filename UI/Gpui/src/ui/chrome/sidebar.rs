/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Adaptive vertical sidebar (expanded Zen/Ardia/Zephium mode and collapsed icon rail),
//! tab title interpolation, workspace filtering, and the shared frosted URL pill.

use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, Context, Div, FontWeight, MouseButton, MouseDownEvent, ObjectFit, RenderImage, Role,
    Window, div, img, px,
};
use std::sync::Arc;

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
struct DraggedChromeTabGroup {
    group_id: u64,
    label: String,
    accent: u32,
    bg: u32,
    fg: u32,
}

impl Render for DraggedChromeTabGroup {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .py(px(6.0))
            .max_w(px(210.0))
            .truncate()
            .rounded(px(8.0))
            .bg(color(self.bg))
            .border_1()
            .border_l_2()
            .border_color(color(self.accent))
            .text_size(px(12.0))
            .text_color(color(self.fg))
            .shadow_md()
            .child(self.label.clone())
    }
}

#[derive(Clone)]
struct DraggedChromeWorkspace {
    id: u64,
    label: String,
    bg: u32,
    border: u32,
    fg: u32,
}

impl Render for DraggedChromeWorkspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(7.0))
            .bg(color(self.bg))
            .border_1()
            .border_color(color(self.border))
            .text_size(px(12.0))
            .text_color(color(self.fg))
            .shadow_md()
            .child(self.label.clone())
    }
}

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

#[derive(Clone)]
pub(super) struct TabTooltipCard {
    title: String,
    url: String,
    preview: Option<Arc<RenderImage>>,
    statuses: Vec<String>,
    show_title: bool,
    show_url: bool,
    show_status: bool,
    max_width: f32,
    theme: ResolvedTheme,
    accent: u32,
}

/// Formats a byte count into a compact human-readable memory usage string (`B`, `KB`, `MB`, `GB`).
pub fn format_memory_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

impl Render for TabTooltipCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let max_w = self.max_width.max(120.0);
        render_tab_tooltip_body(self, max_w)
    }
}

fn render_tab_tooltip_body(card: &TabTooltipCard, max_w: f32) -> Div {
    let font = card.theme.font("tooltip");
    let meta = meta_font_size(&card.theme);
    let url_fg = url_color(&card.theme, &card.url, false);
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .w(px(max_w))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(card.theme.overlay_radius.max(6.0)))
        .bg(color(card.theme.tab_selected_bg))
        .border_1()
        .border_color(color(card.theme.frame_border))
        .shadow_md()
        .map(|el| crate::ui::theme::with_font(el, &font))
        .when_some(card.preview.clone(), |el, preview| {
            el.child(
                div()
                    .w_full()
                    .h(px((max_w * 0.56).clamp(80.0, 180.0)))
                    .mb(px(2.0))
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(color(card.theme.frame_border))
                    .child(img(preview).size_full().object_fit(ObjectFit::Cover)),
            )
        })
        .when(card.show_title && !card.title.is_empty(), |el| {
            el.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(card.theme.text))
                    .truncate()
                    .child(card.title.clone()),
            )
        })
        .when(card.show_url && !card.url.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(meta.max(10.0)))
                    .text_color(url_fg)
                    .truncate()
                    .child(card.url.clone()),
            )
        })
        .when(card.show_status && !card.statuses.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .pt(px(2.0))
                    .children(card.statuses.iter().map(|badge| {
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(color_with_alpha(card.accent, 0.16))
                            .text_size(px((meta - 1.0).max(9.0)))
                            .text_color(color(card.theme.muted))
                            .child(badge.clone())
                    })),
            )
        })
}

/// Renders a floating preview card for the currently keyboard-focused tab in the tab bar.
pub(super) fn render_focused_tab_preview(model: &ChromeModel, show_status: bool) -> Option<AnyElement> {
    let focus = model.tab_bar_focus.as_ref()?;
    let cursor_view = focus.cursor_view?;
    let tab = model.tabs.iter().find(|t| t.view == cursor_view)?;
    let ws = active_workspace_info(model);
    let accent = effective_accent(&model.config.theme, ws.map(|w| w.accent), model.is_private);
    let card = tab_tooltip_card(tab, model, accent)?;
    let max_w = card.max_width.max(120.0);
    let status_offset = if show_status { 28.0 } else { 0.0 };
    let width = model.config.sidebar_width.max(44.0);
    let is_rail = model.config.sidebar_collapsed || width < SIDEBAR_RAIL_THRESHOLD;
    let sidebar_w = if is_rail {
        width.clamp(48.0, 60.0)
    } else {
        width.max(SIDEBAR_EXPANDED_THRESHOLD)
    };
    let (_, regular) = filter_workspace_tabs(&model.tabs, model.active_workspace_id);
    let approx_row_y = regular
        .iter()
        .position(|t| t.view == cursor_view)
        .map_or(12.0, |pos| (pos as f32 * 37.0 + 16.0).min(420.0));
    let body = render_tab_tooltip_body(&card, max_w).absolute();
    let placed = match model.config.tab_position {
        TabPosition::Left => body.left(px(sidebar_w + 8.0)).top(px(approx_row_y)),
        TabPosition::Right => body.right(px(sidebar_w + 8.0)).top(px(approx_row_y)),
        TabPosition::Top => body.left(px(16.0)).top(px(44.0 + status_offset)),
        TabPosition::Bottom => body.left(px(16.0)).bottom(px(44.0 + status_offset)),
    };
    Some(placed.into_any_element())
}

/// Renders the focused tab preview card in normal flow so it sits directly beside an island tab bar.
pub(super) fn render_focused_tab_preview_inline(model: &ChromeModel) -> Option<AnyElement> {
    let focus = model.tab_bar_focus.as_ref()?;
    let cursor_view = focus.cursor_view?;
    let tab = model.tabs.iter().find(|t| t.view == cursor_view)?;
    let ws = active_workspace_info(model);
    let accent = effective_accent(&model.config.theme, ws.map(|w| w.accent), model.is_private);
    let card = tab_tooltip_card(tab, model, accent)?;
    let max_w = card.max_width.max(120.0);
    Some(render_tab_tooltip_body(&card, max_w).flex_none().into_any_element())
}

/// Outer concave corner position connecting an island tab bar smoothly to the window edge.
#[derive(Clone, Copy, Debug)]
pub(super) enum FilletCorner {
    LeftTop,
    LeftBottom,
    RightTop,
    RightBottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Renders a concave quarter-circle fillet filled with `fill` and stroked with `border` along its arc.
pub(super) fn render_island_fillet(
    corner: FilletCorner,
    size: f32,
    fill: gpui::Rgba,
    border: gpui::Rgba,
) -> AnyElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let s = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
            let c = s * 0.552_284_75;
            let p = |dx: f32, dy: f32| gpui::point(px(x0 + dx), px(y0 + dy));

            let (start, end, ctrl_a, ctrl_b, corner_pt) = match corner {
                // Connects left edge (vertical) down-right to top of left island (horizontal).
                FilletCorner::LeftTop => (p(0.0, 0.0), p(s, s), p(0.0, c), p(s - c, s), p(0.0, s)),
                // Connects bottom of left island (horizontal) down-left to left edge (vertical).
                FilletCorner::LeftBottom => (p(s, 0.0), p(0.0, s), p(s - c, 0.0), p(0.0, s - c), p(0.0, 0.0)),
                // Connects right edge (vertical) down-left to top of right island (horizontal).
                FilletCorner::RightTop => (p(s, 0.0), p(0.0, s), p(s, c), p(c, s), p(s, s)),
                // Connects bottom of right island (horizontal) down-right to right edge (vertical).
                FilletCorner::RightBottom => (p(0.0, 0.0), p(s, s), p(c, 0.0), p(s, s - c), p(s, 0.0)),
                // Connects top edge (horizontal) down-right to left of top island (vertical).
                FilletCorner::TopLeft => (p(0.0, 0.0), p(s, s), p(c, 0.0), p(s, s - c), p(s, 0.0)),
                // Connects right of top island (vertical) up-right to top edge (horizontal).
                FilletCorner::TopRight => (p(0.0, s), p(s, 0.0), p(0.0, s - c), p(s - c, 0.0), p(0.0, 0.0)),
                // Connects bottom edge (horizontal) up-right to left of bottom island (vertical).
                FilletCorner::BottomLeft => (p(0.0, s), p(s, 0.0), p(c, s), p(s, c), p(s, s)),
                // Connects right of bottom island (vertical) down-right to bottom edge (horizontal).
                FilletCorner::BottomRight => (p(0.0, 0.0), p(s, s), p(0.0, c), p(s - c, s), p(0.0, s)),
            };

            let mut fill_path = gpui::PathBuilder::fill();
            fill_path.move_to(corner_pt);
            fill_path.line_to(start);
            fill_path.cubic_bezier_to(end, ctrl_a, ctrl_b);
            fill_path.close();
            if let Ok(path) = fill_path.build() {
                window.paint_path(path, fill);
            }

            let mut stroke_path = gpui::PathBuilder::stroke(px(1.0));
            stroke_path.move_to(start);
            stroke_path.cubic_bezier_to(end, ctrl_a, ctrl_b);
            if let Ok(path) = stroke_path.build() {
                window.paint_path(path, border);
            }
        },
    )
    .flex_none()
    .size(px(size))
    .into_any_element()
}

pub(super) fn tab_tooltip_card(tab: &TabSummary, model: &ChromeModel, accent: u32) -> Option<TabTooltipCard> {
    if !model.config.tab_tooltips {
        return None;
    }
    let title = if tab.title.trim().is_empty() {
        if tab.url.trim().is_empty() || tab.url == "about:blank" {
            "New tab".to_owned()
        } else {
            extract_host(&tab.url).to_owned()
        }
    } else {
        tab.title.clone()
    };
    let mut statuses = Vec::new();
    if model.config.tab_tooltip_show_memory
        && let Some(bytes) = tab.memory_bytes
    {
        statuses.push(format_memory_bytes(bytes));
    }
    if model.config.tab_tooltip_show_status {
        if tab.is_pinned {
            statuses.push("Pinned".to_owned());
        }
        if tab.is_private {
            statuses.push("Private".to_owned());
        }
        if tab.is_loading {
            statuses.push("Loading".to_owned());
        }
        if tab.is_muted {
            statuses.push("Muted".to_owned());
        } else if tab.is_playing_audio {
            statuses.push("Audio".to_owned());
        }
        if tab.blocked_count > 0 {
            statuses.push(format!("Blocked: {}", tab.blocked_count));
        }
        if tab.zoom_percent != 100 {
            statuses.push(format!("{}%", tab.zoom_percent));
        }
    }
    let preview = (!tab.is_active && model.config.tab_tooltip_show_preview)
        .then(|| model.preview_cache.get(&tab.view).cloned())
        .flatten();
    let show_title = model.config.tab_tooltip_show_title && !title.is_empty();
    let show_url = model.config.tab_tooltip_show_url && !tab.url.is_empty();
    let show_status =
        (model.config.tab_tooltip_show_status || model.config.tab_tooltip_show_memory) && !statuses.is_empty();
    if preview.is_none() && !show_title && !show_url && !show_status {
        return None;
    }
    Some(TabTooltipCard {
        title,
        url: tab.url.clone(),
        preview,
        statuses,
        show_title,
        show_url,
        show_status,
        max_width: model.config.tab_tooltip_max_width,
        theme: model.config.theme.clone(),
        accent,
    })
}

fn attach_tab_tooltip(el: gpui::Stateful<Div>, card: Option<TabTooltipCard>) -> gpui::Stateful<Div> {
    if let Some(card) = card {
        el.tooltip(move |_, cx: &mut App| -> AnyView {
            let card = card.clone();
            cx.new(|_| card).into()
        })
    } else {
        el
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

/// Formats a tab title using Fret placeholders:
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
    render_sidebar_with_mode(model, false, cx, on_action)
}

/// Renders the vertical sidebar, optionally as a compact rounded bubble island sized to its contents.
pub fn render_sidebar_with_mode<S: 'static>(
    model: &ChromeModel,
    is_island: bool,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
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

    let focus_tab_bar = on_action.clone();
    let container = div()
        .id("chrome-sidebar")
        .flex()
        .flex_none()
        .flex_col()
        .when(!is_island, |el| {
            el.h_full()
                .when(is_right, |el| el.border_l_1().border_color(border_col))
                .when(!is_right, |el| el.border_r_1().border_color(border_col))
        })
        .when(is_island, |el| {
            el.max_h_full()
                .overflow_hidden()
                .shadow_lg()
                .border_1()
                .border_color(border_col)
                .when(is_right, |el| el.border_r_0().rounded_l(px(16.0)))
                .when(!is_right, |el| el.border_l_0().rounded_r(px(16.0)))
        })
        .w(px(effective_width))
        .bg(surface)
        .when_some(model.tab_bar_focus_handle.clone(), |el, handle| el.track_focus(&handle))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                if !window.default_prevented() {
                    window.prevent_default();
                    focus_tab_bar(state, ChromeAction::FocusTabBar, window, cx);
                }
            }),
        );

    let inner = if is_rail {
        render_icon_rail(container, model, is_island, &pinned, &regular, accent, cx, on_action)
    } else {
        render_expanded_sidebar(container, model, is_island, ws, &pinned, &regular, accent, cx, on_action)
    };

    if !is_island {
        return inner;
    }

    const FILLET: f32 = 16.0;
    let (top_corner, bottom_corner) = if is_right {
        (FilletCorner::RightTop, FilletCorner::RightBottom)
    } else {
        (FilletCorner::LeftTop, FilletCorner::LeftBottom)
    };
    div()
        .flex()
        .flex_col()
        .max_h_full()
        .when(is_right, |el| el.items_end())
        .when(!is_right, |el| el.items_start())
        .child(
            div()
                .flex_none()
                .mb(px(-1.0))
                .child(render_island_fillet(top_corner, FILLET, surface, border_col)),
        )
        .child(div().flex_none().max_h_full().overflow_hidden().child(inner))
        .child(
            div()
                .flex_none()
                .mt(px(-1.0))
                .child(render_island_fillet(bottom_corner, FILLET, surface, border_col)),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_expanded_sidebar<S: 'static>(
    container: gpui::Stateful<Div>,
    model: &ChromeModel,
    is_island: bool,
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

    let essentials = (!pinned.is_empty()).then(|| {
        div().grid().grid_cols(3).gap(px(6.0)).flex_none().children(
            pinned
                .iter()
                .map(|tab| render_essential_tile(tab, model, accent, cx, on_action)),
        )
    });

    // With one workspace its name is in the bar below already.
    let ws_header = ws.filter(|_| model.workspaces.len() > 1).map(|info| {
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
        .rounded(px(theme.tab_radius))
        .text_size(px(ui_font_size(theme) - 0.5))
        .text_color(color(theme.muted))
        .hover(|style| style.bg(color(theme.tab_hover_bg)).text_color(color(theme.text)))
        .on_click(cx.listener(move |state, _, window, cx| {
            new_tab_handler(state, ChromeAction::NewTab, window, cx);
        }))
        .child(div().text_size(px(15.0)).child("+"))
        .child("New tab");

    let mut tab_rows: Vec<AnyElement> = Vec::new();
    let mut seen_groups: std::collections::HashSet<u64> = std::collections::HashSet::new();
    for tab in regular {
        if let Some(group_id) = tab.group_id
            && let Some(group) = model.groups.iter().find(|g| g.id == group_id)
        {
            if seen_groups.insert(group_id) {
                let count = regular.iter().filter(|t| t.group_id == Some(group_id)).count();
                let handler = on_action.clone();
                let menu_handler = on_action.clone();
                let drop_group_handler = on_action.clone();
                let drop_tab_handler = on_action.clone();
                let glyph = if group.collapsed { "▸" } else { "▾" };
                let g_accent = group.accent;
                let is_group_focused = model
                    .tab_bar_focus
                    .as_ref()
                    .is_some_and(|f| f.focused_group_id == Some(group_id));
                let header_bg = if is_group_focused {
                    color_with_alpha(g_accent, 0.28)
                } else {
                    color_with_alpha(g_accent, 0.12)
                };
                let label_text = match group.icon.as_deref().filter(|s| !s.is_empty()) {
                    Some(icon) => format!("{icon} {}", group.name),
                    None => group.name.clone(),
                };
                let dragged_group = DraggedChromeTabGroup {
                    group_id,
                    label: label_text.clone(),
                    accent: g_accent,
                    bg: theme.tab_selected_bg,
                    fg: theme.tab_selected_fg,
                };
                let first_view = regular
                    .iter()
                    .find(|t| t.group_id == Some(group_id))
                    .map(|t| t.view);
                tab_rows.push(
                    div()
                        .id(("tab-group-hdr", group_id))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(px(24.0))
                        .px(px(6.0))
                        .mt(px(4.0))
                        .rounded(px(5.0))
                        .bg(header_bg)
                        .border_l_2()
                        .border_color(color(g_accent))
                        .when(is_group_focused, |el| {
                            el.border_1().border_l_2().border_color(color(accent))
                        })
                        .text_size(px(font_meta))
                        .text_color(color(theme.text))
                        .hover(|s| s.bg(color_with_alpha(g_accent, 0.22)))
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.prevent_default();
                        })
                        .on_click(cx.listener(move |state, _, window, cx| {
                            handler(state, ChromeAction::ToggleTabGroup(group_id), window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                menu_handler(
                                    state,
                                    ChromeAction::OpenGroupMenu {
                                        group_id,
                                        position: event.position,
                                    },
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .on_drag(dragged_group, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                        .drag_over::<DraggedChromeTabGroup>(move |style, _, _, _| {
                            style.border_t_2().border_color(color(accent))
                        })
                        .drag_over::<DraggedChromeTab>(move |style, _, _, _| {
                            style.border_t_2().border_color(color(accent))
                        })
                        .on_drop(cx.listener(move |state, dragged: &DraggedChromeTabGroup, window, cx| {
                            drop_group_handler(
                                state,
                                ChromeAction::MoveTabGroupToGroup {
                                    group_id: dragged.group_id,
                                    target_group_id: group_id,
                                },
                                window,
                                cx,
                            );
                        }))
                        .on_drop(cx.listener(move |state, dragged: &DraggedChromeTab, window, cx| {
                            if let Some(target) = first_view {
                                drop_tab_handler(
                                    state,
                                    ChromeAction::MoveTabToView {
                                        from: dragged.view,
                                        target,
                                    },
                                    window,
                                    cx,
                                );
                            }
                        }))
                        .child(
                            div().flex().items_center().gap(px(5.0)).min_w_0().child(glyph).child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label_text),
                            ),
                        )
                        .child(div().text_color(color(theme.muted)).child(format!("{count}")))
                        .into_any_element(),
                );
            }
            if group.collapsed {
                continue;
            }
        }
        tab_rows.push(render_sidebar_tab_row(tab, total_tabs, model, accent, cx, on_action));
    }

    let tab_list = div()
        .id("sidebar-tabs-scroll")
        .when_some(model.tab_bar_scroll.clone(), |el, handle| el.track_scroll(&handle))
        .flex()
        .when(!is_island, |el| el.flex_1())
        .flex_col()
        .gap(px(3.0))
        .min_h_0()
        .overflow_y_scroll()
        .children(ws_header)
        .children(tab_rows)
        .child(new_tab_btn);

    let focus_hint = model.tab_bar_focus.as_ref().map(|focus| {
        let label = if focus.is_caret {
            format!("SEL {} · d r u U p M f W Esc", focus.selection_count)
        } else {
            "TABS · j/k J/K v d r u R p f ⏎".to_owned()
        };
        div()
            .flex_none()
            .px(px(6.0))
            .py(px(4.0))
            .rounded(px(5.0))
            .bg(color_with_alpha(accent, 0.14))
            .border_1()
            .border_color(color_with_alpha(accent, 0.45))
            .text_size(px((font_meta - 0.5).max(9.0)))
            .text_color(color(theme.text))
            .truncate()
            .child(label)
    });

    let footer = render_workspace_bar(model, accent, cx, on_action);

    container
        .p(px(8.0))
        .gap(px(if is_island { 6.0 } else { 8.0 }))
        .children(essentials)
        .when(!is_island || !pinned.is_empty(), |el| {
            el.child(div().h(px(1.0)).w_full().bg(color_with_alpha(theme.frame_border, 0.7)))
        })
        .child(tab_list)
        .children(focus_hint)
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
    let menu_handler = on_action.clone();
    let drop_handler = on_action.clone();
    let dragged = DraggedChromeTab {
        view,
        title: label.to_owned(),
        bg: theme.tab_selected_bg,
        border: accent,
        fg: theme.tab_selected_fg,
    };
    let is_focused = model
        .tab_bar_focus
        .as_ref()
        .is_some_and(|f| f.cursor_view == Some(view));
    let is_selected = model
        .tab_bar_focus
        .as_ref()
        .is_some_and(|f| f.selected_views.contains(&view));
    let bg = if is_selected {
        blend_colors(theme.tab_selected_bg, accent, 0.28)
    } else if tab.is_active {
        blend_colors(theme.tab_selected_bg, accent, 0.16)
    } else if is_focused {
        color(theme.tab_hover_bg)
    } else {
        color(theme.tab_pinned_bg)
    };
    let border = if is_focused {
        accent
    } else if is_selected {
        with_alpha_u32(accent, 0xb0)
    } else if tab.is_active {
        with_alpha_u32(accent, 0xb8)
    } else {
        theme.frame_border
    };

    let tooltip = tab_tooltip_card(tab, model, accent);
    let tile = div()
        .id(("essential-tile", view))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .h(px(40.0))
        .rounded(px(theme.tab_radius))
        .bg(bg)
        .border_1()
        .border_color(color(border))
        .hover(|style| style.bg(color(theme.tab_hover_bg)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                window.prevent_default();
                if event.modifiers.shift {
                    select_handler(state, ChromeAction::SelectTabRange(view), window, cx);
                } else {
                    select_handler(state, ChromeAction::SelectTab(view), window, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                close_handler(state, ChromeAction::CloseTab(view), window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                menu_handler(
                    state,
                    ChromeAction::OpenTabMenu {
                        view,
                        position: event.position,
                    },
                    window,
                    cx,
                );
            }),
        )
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedChromeTab>(move |style, _, _, _| style.border_t_2().border_color(color(accent)))
        .drag_over::<DraggedChromeTabGroup>(move |style, _, _, _| style.border_t_2().border_color(color(accent)))
        .on_drop(cx.listener(move |state, dragged: &DraggedChromeTab, window, cx| {
            drop_handler(
                state,
                ChromeAction::MoveTabToView {
                    from: dragged.view,
                    target: view,
                },
                window,
                cx,
            );
        }))
        .on_drop(cx.listener({
            let drop_group = on_action.clone();
            move |state, dragged: &DraggedChromeTabGroup, window, cx| {
                drop_group(
                    state,
                    ChromeAction::MoveTabGroupToView {
                        group_id: dragged.group_id,
                        target: view,
                    },
                    window,
                    cx,
                );
            }
        }))
        .when(model.config.tab_favicons_show != "never", |el| {
            let builtin = super::BuiltinView::for_url(&tab.url).map(|(view, _)| view);
            el.child(render_favicon_badge(
                tab.favicon.as_ref(),
                cached,
                builtin,
                label,
                18.0,
                theme,
                tab.is_active,
                tab.is_unloaded,
                accent,
            ))
        })
        .when(model.config.tab_favicons_show == "never", |el| {
            el.child(
                div()
                    .truncate()
                    .text_size(px(ui_font_size(theme) - 1.0))
                    .when(tab.is_unloaded, |el| el.italic().opacity(0.6))
                    .text_color(color(if tab.is_unloaded { theme.muted } else { theme.tab_fg }))
                    .child(format_tab_title(
                        &model.config.tab_title_format_pinned,
                        tab,
                        model.tabs.len().max(1),
                    )),
            )
        })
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
        });
    attach_tab_tooltip(tile, tooltip).into_any_element()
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
    let select_handler = on_action.clone();
    let close_middle_handler = on_action.clone();
    let close_btn_handler = on_action.clone();
    let mute_handler = on_action.clone();
    let menu_handler = on_action.clone();
    let drop_handler = on_action.clone();

    let is_focused = model
        .tab_bar_focus
        .as_ref()
        .is_some_and(|f| f.cursor_view == Some(view));
    let is_selected = model
        .tab_bar_focus
        .as_ref()
        .is_some_and(|f| f.selected_views.contains(&view));
    let group_accent = tab
        .group_id
        .and_then(|gid| model.groups.iter().find(|g| g.id == gid))
        .map(|g| g.accent);
    let row_bg = if is_selected {
        blend_colors(theme.tab_selected_bg, accent, 0.28)
    } else if tab.is_active {
        blend_colors(theme.tab_selected_bg, accent, 0.12)
    } else if is_focused {
        color(theme.tab_hover_bg)
    } else if tab.index.is_multiple_of(2) {
        color(theme.tab_even_bg)
    } else {
        color(theme.tab_bg)
    };
    let fg = if tab.is_active || is_focused || is_selected {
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

    let show_favicon = model.config.tab_favicons_show != "never";
    let pad = model.config.tabs_padding;
    let indicator_w = model.config.tab_indicator_width.max(0.0);
    let align_center = model.config.tab_title_alignment == "center";
    let align_right = model.config.tab_title_alignment == "right";
    let tooltip = tab_tooltip_card(tab, model, accent);
    div()
        .id(("sb-tab", tab.view))
        .when_some(tooltip, |el, card| {
            el.tooltip(move |_, cx: &mut App| -> AnyView {
                let card = card.clone();
                cx.new(|_| card).into()
            })
        })
        .group("sb-tab")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .min_h(px(34.0))
        .pt(px(pad.0))
        .pr(px(pad.1))
        .pb(px(pad.2))
        .pl(px(pad.3))
        .rounded(px(theme.tab_radius))
        .bg(row_bg)
        .when(tab.group_id.is_some(), |row| row.ml(px(8.0)))
        .when(is_focused, |row| row.border_1().border_color(color(accent)))
        .when(!is_focused && is_selected, |row| {
            row.border_1().border_color(color_with_alpha(accent, 0.65))
        })
        .when(!is_focused && !is_selected && tab.is_active, |row| {
            row.border_1().border_color(color(theme.frame_border))
        })
        .when(!is_focused && !is_selected && !tab.is_active, |row| {
            row.hover(|style| style.bg(color(theme.tab_hover_bg)))
        })
        .when_some(group_accent, |row, g_accent| {
            row.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(4.0))
                    .bottom(px(4.0))
                    .w(px(2.0))
                    .rounded_full()
                    .bg(color_with_alpha(g_accent, 0.85)),
            )
        })
        .when(tab.is_active && indicator_w > 0.0, |row| {
            row.child(
                div()
                    .absolute()
                    .left(px(2.0))
                    .top(px(8.0))
                    .bottom(px(8.0))
                    .w(px(indicator_w))
                    .rounded_full()
                    .bg(color(accent)),
            )
        })
        .when(show_favicon, |row| {
            let builtin = super::BuiltinView::for_url(&tab.url).map(|(view, _)| view);
            row.child(render_favicon_badge(
                tab.favicon.as_ref(),
                cached,
                builtin,
                fallback,
                16.0,
                theme,
                tab.is_active,
                tab.is_unloaded,
                accent,
            ))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(align_center, |el| el.text_center())
                .when(align_right, |el| el.text_right())
                .text_size(px(font_ui - 0.5))
                .font_weight(if tab.is_active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .map(|el| crate::ui::theme::tab_font(el, theme, tab.is_active))
                .when(tab.is_unloaded, |el| el.italic().opacity(0.6))
                .text_color(color(if tab.is_unloaded { theme.muted } else { fg }))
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
        .when(tab.is_picture_in_picture, |row| {
            row.child(
                div()
                    .flex_none()
                    .px(px(3.0))
                    .rounded(px(3.0))
                    .text_size(px(9.0))
                    .text_color(color(accent))
                    .child("PiP"),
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
            cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                window.prevent_default();
                if event.modifiers.shift {
                    select_handler(state, ChromeAction::SelectTabRange(view), window, cx);
                } else {
                    select_handler(state, ChromeAction::SelectTab(view), window, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                close_middle_handler(state, ChromeAction::CloseTab(view), window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                menu_handler(
                    state,
                    ChromeAction::OpenTabMenu {
                        view,
                        position: event.position,
                    },
                    window,
                    cx,
                );
            }),
        )
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedChromeTab>(move |style, _, _, _| style.border_t_2().border_color(color(accent)))
        .drag_over::<DraggedChromeTabGroup>(move |style, _, _, _| style.border_t_2().border_color(color(accent)))
        .on_drop(cx.listener(move |state, dragged: &DraggedChromeTab, window, cx| {
            drop_handler(
                state,
                ChromeAction::MoveTabToView {
                    from: dragged.view,
                    target: view,
                },
                window,
                cx,
            );
        }))
        .on_drop(cx.listener({
            let drop_group = on_action.clone();
            move |state, dragged: &DraggedChromeTabGroup, window, cx| {
                drop_group(
                    state,
                    ChromeAction::MoveTabGroupToView {
                        group_id: dragged.group_id,
                        target: view,
                    },
                    window,
                    cx,
                );
            }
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
        let menu_handler = on_action.clone();
        let drop_handler = on_action.clone();
        let dragged = DraggedChromeWorkspace {
            id: ws_id,
            label: format!("{} {}", ws.icon, ws.name),
            bg: theme.tab_selected_bg,
            border: ws_accent,
            fg: theme.tab_selected_fg,
        };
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
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    menu_handler(
                        state,
                        ChromeAction::OpenWorkspaceMenu {
                            workspace_id: ws_id,
                            position: event.position,
                        },
                        window,
                        cx,
                    );
                }),
            )
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .drag_over::<DraggedChromeWorkspace>(move |style, _, _, _| style.border_l_2().border_color(color(accent)))
            .on_drop(cx.listener(move |state, dragged: &DraggedChromeWorkspace, window, cx| {
                drop_handler(
                    state,
                    ChromeAction::MoveWorkspace {
                        from: dragged.id,
                        to: ws_id,
                    },
                    window,
                    cx,
                );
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

/// Collapsed icon rail (50–56px wide, matching `tabrail.fret`).
#[allow(clippy::too_many_arguments)]
fn render_icon_rail<S: 'static>(
    container: gpui::Stateful<Div>,
    model: &ChromeModel,
    is_island: bool,
    pinned: &[&TabSummary],
    regular: &[&TabSummary],
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let new_tab_handler = on_action.clone();

    let pinned_tiles = pinned
        .iter()
        .map(|tab| render_rail_tile(tab, model, accent, cx, on_action));
    let mut regular_tiles: Vec<AnyElement> = Vec::new();
    let mut seen_groups: std::collections::HashSet<u64> = std::collections::HashSet::new();
    for tab in regular {
        if let Some(group_id) = tab.group_id
            && let Some(group) = model.groups.iter().find(|g| g.id == group_id)
            && group.collapsed
        {
            if seen_groups.insert(group_id) {
                let count = regular.iter().filter(|t| t.group_id == Some(group_id)).count();
                regular_tiles.push(render_rail_group_tile(group, count, model, accent, cx, on_action));
            }
            continue;
        }
        regular_tiles.push(render_rail_tile(tab, model, accent, cx, on_action));
    }
    let pinned_separator = (!pinned.is_empty() && !regular.is_empty()).then(|| {
        div()
            .id("rail-pinned-separator")
            .flex_none()
            .w(px(28.0))
            .h(px(1.0))
            .my(px(2.0))
            .bg(color_with_alpha(theme.overlay_border, 0.9))
    });

    let tab_scroll = div()
        .id("rail-tabs-scroll")
        .when_some(model.tab_bar_scroll.clone(), |el, handle| el.track_scroll(&handle))
        .flex()
        .when(!is_island, |el| el.flex_1())
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .min_h_0()
        .overflow_y_scroll()
        .children(pinned_tiles)
        .children(pinned_separator)
        .children(regular_tiles)
        .child(
            div()
                .id("rail-new-tab")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(36.0))
                .rounded(px(theme.tab_radius))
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
                let menu_handler = on_action.clone();
                let drop_handler = on_action.clone();
                let dragged = DraggedChromeWorkspace {
                    id: ws_id,
                    label: format!("{} {}", ws.icon, ws.name),
                    bg: theme.tab_selected_bg,
                    border: ws_accent,
                    fg: theme.tab_selected_fg,
                };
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
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            menu_handler(
                                state,
                                ChromeAction::OpenWorkspaceMenu {
                                    workspace_id: ws_id,
                                    position: event.position,
                                },
                                window,
                                cx,
                            );
                        }),
                    )
                    .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    .drag_over::<DraggedChromeWorkspace>(move |style, _, _, _| style.border_t_2().border_color(color(accent)))
                    .on_drop(cx.listener(move |state, dragged: &DraggedChromeWorkspace, window, cx| {
                        drop_handler(
                            state,
                            ChromeAction::MoveWorkspace {
                                from: dragged.id,
                                to: ws_id,
                            },
                            window,
                            cx,
                        );
                    }))
            }))
    });

    container
        .py(px(8.0))
        .px(px(4.0))
        .items_center()
        .gap(px(8.0))
        .child(tab_scroll)
        .children(ws_dots)
        .into_any_element()
}

fn render_rail_group_tile<S: 'static>(
    group: &crate::contract::TabGroupInfo,
    count: usize,
    model: &ChromeModel,
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let group_id = group.id;
    let g_accent = group.accent;
    let handler = on_action.clone();
    let menu_handler = on_action.clone();
    let is_focused = model
        .tab_bar_focus
        .as_ref()
        .is_some_and(|f| f.focused_group_id == Some(group_id));
    let icon_text = group
        .icon
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            group
                .name
                .chars()
                .next()
                .map(|c| c.to_uppercase().collect::<String>())
                .unwrap_or_else(|| "G".to_owned())
        });
    let dragged_group = DraggedChromeTabGroup {
        group_id,
        label: group.name.clone(),
        accent: g_accent,
        bg: theme.tab_selected_bg,
        fg: theme.tab_selected_fg,
    };
    let drop_group = on_action.clone();
    div()
        .id(("rail-group", group_id))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(40.0))
        .rounded(px(theme.tab_radius))
        .bg(color_with_alpha(g_accent, if is_focused { 0.30 } else { 0.16 }))
        .border_1()
        .border_color(color(if is_focused {
            accent
        } else {
            with_alpha_u32(g_accent, 0x80)
        }))
        .hover(|style| style.bg(color_with_alpha(g_accent, 0.26)))
        .child(
            div()
                .absolute()
                .left(px(0.0))
                .top(px(6.0))
                .bottom(px(6.0))
                .w(px(3.0))
                .rounded_full()
                .bg(color(g_accent)),
        )
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme.text))
                .child(icon_text),
        )
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .right(px(4.0))
                .text_size(px(8.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme.muted))
                .child(format!("{count}")),
        )
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            window.prevent_default();
        })
        .on_click(cx.listener(move |state, _, window, cx| {
            handler(state, ChromeAction::ToggleTabGroup(group_id), window, cx);
        }))
        .on_drag(dragged_group, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedChromeTabGroup>(move |style, _, _, _| style.border_t_2().border_color(color(accent)))
        .on_drop(cx.listener(move |state, dragged: &DraggedChromeTabGroup, window, cx| {
            drop_group(
                state,
                ChromeAction::MoveTabGroupToGroup {
                    group_id: dragged.group_id,
                    target_group_id: group_id,
                },
                window,
                cx,
            );
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                menu_handler(
                    state,
                    ChromeAction::OpenGroupMenu {
                        group_id,
                        position: event.position,
                    },
                    window,
                    cx,
                );
            }),
        )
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
    let menu_handler = on_action.clone();
    let drop_handler = on_action.clone();
    let dragged = DraggedChromeTab {
        view,
        title: label.to_owned(),
        bg: theme.tab_selected_bg,
        border: accent,
        fg: theme.tab_selected_fg,
    };

    let is_focused = model
        .tab_bar_focus
        .as_ref()
        .is_some_and(|f| f.cursor_view == Some(view));
    let is_selected = model
        .tab_bar_focus
        .as_ref()
        .is_some_and(|f| f.selected_views.contains(&view));
    let bg = if is_selected {
        blend_colors(theme.tab_selected_bg, accent, 0.28)
    } else if tab.is_active {
        blend_colors(theme.tab_selected_bg, accent, 0.16)
    } else if is_focused {
        color(theme.tab_hover_bg)
    } else if tab.is_pinned {
        color(theme.tab_pinned_bg)
    } else {
        color(theme.tab_bg)
    };
    let border = if is_focused {
        accent
    } else if is_selected {
        with_alpha_u32(accent, 0xb0)
    } else if tab.is_active {
        with_alpha_u32(accent, 0xcc)
    } else if tab.is_pinned {
        theme.frame_border
    } else {
        with_alpha_u32(theme.frame_border, 0x10)
    };

    let group_accent = tab
        .group_id
        .and_then(|gid| model.groups.iter().find(|g| g.id == gid))
        .map(|g| g.accent);
    let tooltip = tab_tooltip_card(tab, model, accent);
    div()
        .id(("rail-tab", view))
        .when_some(tooltip, |el, card| {
            el.tooltip(move |_, cx: &mut App| -> AnyView {
                let card = card.clone();
                cx.new(|_| card).into()
            })
        })
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(40.0))
        .rounded(px(theme.tab_radius))
        .bg(bg)
        .border_1()
        .border_color(color(border))
        .hover(|style| style.bg(color(theme.tab_hover_bg)))
        .when_some(group_accent, |el, g_accent| {
            let group_id = tab.group_id.unwrap_or(0);
            let group_name = model
                .groups
                .iter()
                .find(|g| g.id == group_id)
                .map(|g| g.name.clone())
                .unwrap_or_default();
            let dragged_group = DraggedChromeTabGroup {
                group_id,
                label: group_name,
                accent: g_accent,
                bg: theme.tab_selected_bg,
                fg: theme.tab_selected_fg,
            };
            el.child(
                div()
                    .id(("rail-group-bar", view))
                    .absolute()
                    .left(px(0.0))
                    .top(px(4.0))
                    .bottom(px(4.0))
                    .w(px(7.0))
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_drag(dragged_group, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    .child(
                        div()
                            .w(px(3.0))
                            .h_full()
                            .rounded_full()
                            .bg(color(g_accent)),
                    ),
            )
        })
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
        .when(model.config.tab_favicons_show != "never", |el| {
            let builtin = super::BuiltinView::for_url(&tab.url).map(|(view, _)| view);
            el.child(render_favicon_badge(
                tab.favicon.as_ref(),
                cached,
                builtin,
                label,
                18.0,
                theme,
                tab.is_active,
                tab.is_unloaded,
                accent,
            ))
        })
        .when(model.config.tab_favicons_show == "never", |el| {
            el.child(
                div()
                    .truncate()
                    .text_size(px(ui_font_size(theme) - 1.0))
                    .when(tab.is_unloaded, |el| el.italic().opacity(0.6))
                    .text_color(color(if tab.is_unloaded { theme.muted } else { theme.tab_fg }))
                    .child(format_tab_title(
                        &model.config.tab_title_format_pinned,
                        tab,
                        model.tabs.len().max(1),
                    )),
            )
        })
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
            cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                window.prevent_default();
                if event.modifiers.shift {
                    select_handler(state, ChromeAction::SelectTabRange(view), window, cx);
                } else {
                    select_handler(state, ChromeAction::SelectTab(view), window, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                close_handler(state, ChromeAction::CloseTab(view), window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |state, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                menu_handler(
                    state,
                    ChromeAction::OpenTabMenu {
                        view,
                        position: event.position,
                    },
                    window,
                    cx,
                );
            }),
        )
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedChromeTab>(move |style, _, _, _| style.border_t_2().border_color(color(accent)))
        .drag_over::<DraggedChromeTabGroup>(move |style, _, _, _| style.border_t_2().border_color(color(accent)))
        .on_drop(cx.listener(move |state, dragged: &DraggedChromeTab, window, cx| {
            drop_handler(
                state,
                ChromeAction::MoveTabToView {
                    from: dragged.view,
                    target: view,
                },
                window,
                cx,
            );
        }))
        .on_drop(cx.listener({
            let drop_group = on_action.clone();
            move |state, dragged: &DraggedChromeTabGroup, window, cx| {
                drop_group(
                    state,
                    ChromeAction::MoveTabGroupToView {
                        group_id: dragged.group_id,
                        target: view,
                    },
                    window,
                    cx,
                );
            }
        }))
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
            is_unloaded: false,
            is_muted: false,
            is_playing_audio: false,
            is_picture_in_picture: false,
            is_private: false,
            has_error: false,
            is_asking: false,
            blocked_count: 0,
            zoom_percent: 100,
            memory_bytes: None,
            workspace_id,
            group_id: None,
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
