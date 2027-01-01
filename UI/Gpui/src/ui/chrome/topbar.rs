/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Horizontal top/bottom tab strip + integrated toolbar, and compact-mode hover edge indicator.

use gpui::prelude::*;
use gpui::{AnyElement, AnyView, App, Context, FontWeight, MouseButton, MouseDownEvent, div, px};

use super::favicon::render_favicon_badge;
use super::sidebar::{
    FilletCorner, active_workspace_info, extract_host, filter_workspace_tabs, format_tab_title, render_icon_button,
    render_island_fillet, tab_tooltip_card,
};
use super::{ActionHandler, ChromeAction, ChromeModel};
use crate::contract::{TabPosition, TabSummary};
use crate::ui::theme::{blend_colors, color, color_with_alpha, effective_accent, meta_font_size, ui_font_size};

/// Renders the horizontal tab bar and integrated toolbar for `TabPosition::Top` or `Bottom`.
pub fn render_horizontal_chrome<S: 'static>(
    model: &ChromeModel,
    position: TabPosition,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    render_horizontal_chrome_with_mode(model, position, false, cx, on_action)
}

/// Renders the horizontal tab bar, optionally as a compact rounded bubble island sized to its contents.
pub fn render_horizontal_chrome_with_mode<S: 'static>(
    model: &ChromeModel,
    position: TabPosition,
    is_island: bool,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let ws = active_workspace_info(model);
    let accent = effective_accent(theme, ws.map(|w| w.accent), model.is_private);
    let (pinned, regular) = filter_workspace_tabs(&model.tabs, model.active_workspace_id);
    let total_tabs = model.tabs.len().max(1);
    let is_bottom = position == TabPosition::Bottom;

    let tab_strip = render_horizontal_tab_strip(model, is_island, &pinned, &regular, total_tabs, accent, cx, on_action);

    let surface = blend_colors(
        theme.tab_bar_bg,
        accent,
        if model.is_private { 0.08 } else { 0.03 },
    );
    let focus_tab_bar = on_action.clone();
    let border_col = color(theme.frame_border);
    let bar = div()
        .id("chrome-horizontal")
        .flex()
        .flex_none()
        .flex_col()
        .when(!is_island, |el| {
            el.w_full()
                .when(is_bottom, |el| el.border_t_1().border_color(border_col))
                .when(!is_bottom, |el| el.border_b_1().border_color(border_col))
        })
        .when(is_island, |el| {
            el.max_w_full()
                .overflow_hidden()
                .shadow_lg()
                .border_1()
                .border_color(border_col)
                .when(is_bottom, |el| el.border_b_0().rounded_t(px(14.0)))
                .when(!is_bottom, |el| el.border_t_0().rounded_b(px(14.0)))
        })
        .when_some(model.tab_bar_focus_handle.clone(), |el, handle| el.track_focus(&handle))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |state, _: &MouseDownEvent, window, cx| {
                if !window.default_prevented() {
                    window.prevent_default();
                    focus_tab_bar(state, ChromeAction::FocusTabBar, window, cx);
                }
            }),
        )
        .child(tab_strip)
        .into_any_element();

    if !is_island {
        return bar;
    }

    const FILLET: f32 = 14.0;
    let (left_corner, right_corner) = if is_bottom {
        (FilletCorner::BottomLeft, FilletCorner::BottomRight)
    } else {
        (FilletCorner::TopLeft, FilletCorner::TopRight)
    };
    div()
        .flex()
        .flex_row()
        .max_w_full()
        .when(is_bottom, |el| el.items_end())
        .when(!is_bottom, |el| el.items_start())
        .child(
            div()
                .flex_none()
                .mr(px(-1.0))
                .child(render_island_fillet(left_corner, FILLET, surface, border_col)),
        )
        .child(div().flex_none().max_w_full().overflow_hidden().child(bar))
        .child(
            div()
                .flex_none()
                .ml(px(-1.0))
                .child(render_island_fillet(right_corner, FILLET, surface, border_col)),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_horizontal_tab_strip<S: 'static>(
    model: &ChromeModel,
    is_island: bool,
    pinned: &[&TabSummary],
    regular: &[&TabSummary],
    total: usize,
    accent: u32,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let font_meta = meta_font_size(theme);
    let new_tab_handler = on_action.clone();
    let ws_chip = active_workspace_info(model).map(|ws| {
        let ws_id = ws.id;
        let handler = on_action.clone();
        let menu_handler = on_action.clone();
        div()
            .id("topbar-ws-chip")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .h(px(26.0))
            .rounded(px(7.0))
            .bg(color_with_alpha(accent, 0.16))
            .border_1()
            .border_color(color_with_alpha(accent, 0.4))
            .text_size(px(font_meta))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color(theme.tab_selected_fg))
            .hover(|style| style.bg(color_with_alpha(accent, 0.24)))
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
            .child(ws.icon.clone())
            .child(ws.name.clone())
    });

    div()
        .id("topbar-tabs")
        .when_some(model.tab_bar_scroll.clone(), |el, handle| el.track_scroll(&handle))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .h(px(36.0))
        .px(px(8.0))
        .bg(blend_colors(
            theme.tab_bar_bg,
            accent,
            if model.is_private { 0.08 } else { 0.03 },
        ))
        .overflow_hidden()
        .children(ws_chip)
        .children(
            pinned
                .iter()
                .map(|tab| render_horizontal_tab(tab, total, model, is_island, accent, true, cx, on_action)),
        )
        .children(
            regular
                .iter()
                .map(|tab| render_horizontal_tab(tab, total, model, is_island, accent, false, cx, on_action)),
        )
        .child(
            div()
                .id("topbar-new-tab")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.0))
                .rounded(px(7.0))
                .text_size(px(15.0))
                .text_color(color(theme.icon))
                .hover(|style| style.bg(color(theme.tab_hover_bg)))
                .child("+")
                .on_click(cx.listener(move |state, _, window, cx| {
                    new_tab_handler(state, ChromeAction::NewTab, window, cx);
                })),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_horizontal_tab<S: 'static>(
    tab: &TabSummary,
    total: usize,
    model: &ChromeModel,
    is_island: bool,
    accent: u32,
    is_pinned: bool,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let cached = model.favicon_cache.get(&tab.view);
    let fallback = if tab.title.is_empty() {
        extract_host(&tab.url)
    } else {
        tab.title.as_str()
    };
    let title_fmt = if is_pinned {
        &model.config.tab_title_format_pinned
    } else {
        &model.config.tab_title_format
    };
    let title = format_tab_title(title_fmt, tab, total);
    let show_favicon = match model.config.tab_favicons_show.as_str() {
        "never" => false,
        "pinned" => is_pinned,
        _ => true,
    };
    let pad = model.config.tabs_padding;
    let min_w = model.config.tab_min_width.unwrap_or(72.0).max(24.0);
    let max_w = model.config.tab_max_width.unwrap_or(220.0).max(min_w);
    let align_center = model.config.tab_title_alignment == "center";
    let align_right = model.config.tab_title_alignment == "right";
    let view = tab.view;
    let select_handler = on_action.clone();
    let close_middle_handler = on_action.clone();
    let close_btn_handler = on_action.clone();
    let mute_handler = on_action.clone();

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
    let bg = if is_selected {
        blend_colors(theme.tab_selected_bg, accent, 0.28)
    } else if tab.is_active {
        blend_colors(theme.tab_selected_bg, accent, 0.12)
    } else if is_focused {
        color(theme.tab_hover_bg)
    } else if is_pinned {
        color(theme.tab_pinned_bg)
    } else {
        color(theme.tab_bg)
    };
    let fg = if tab.is_active || is_focused || is_selected {
        theme.tab_selected_fg
    } else {
        theme.tab_fg
    };

    let tooltip = tab_tooltip_card(tab, model, accent);
    div()
        .id(("htab", tab.view))
        .when_some(tooltip, |el, card| {
            el.tooltip(move |_, cx: &mut App| -> AnyView {
                let card = card.clone();
                cx.new(|_| card).into()
            })
        })
        .group("htab")
        .relative()
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(28.0))
        .rounded(px(theme.tab_radius))
        .bg(bg)
        .when(is_focused, |el| el.border_1().border_color(color(accent)))
        .when(!is_focused && is_selected, |el| {
            el.border_1().border_color(color_with_alpha(accent, 0.65))
        })
        .when(!is_focused && !is_selected && tab.is_active, |el| {
            el.border_1().border_color(color(theme.frame_border))
        })
        .when(!is_focused && !is_selected && !tab.is_active, |el| {
            el.hover(|style| style.bg(color(theme.tab_hover_bg)))
        })
        .when_some(group_accent, |el, g_accent| {
            el.child(div().flex_none().size(px(6.0)).rounded_full().bg(color(g_accent)))
        })
        .map(|el| {
            if is_pinned {
                el.flex_none().min_w(px(36.0)).justify_center().px(px(pad.1))
            } else {
                el.when(!is_island, |el| el.flex_1())
                    .when(is_island, |el| el.flex_none())
                    .min_w(px(min_w))
                    .max_w(px(max_w))
                    .pt(px(pad.0))
                    .pr(px(pad.1))
                    .pb(px(pad.2))
                    .pl(px(pad.3))
            }
        })
        .when(show_favicon, |el| {
            let builtin = super::BuiltinView::for_url(&tab.url).map(|(view, _)| view);
            el.child(render_favicon_badge(
                tab.favicon.as_ref(),
                cached,
                builtin,
                fallback,
                15.0,
                theme,
                tab.is_active,
                tab.is_unloaded,
                accent,
            ))
        })
        .when(!is_pinned || !show_favicon, |el| {
            el.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(align_center, |el| el.text_center())
                    .when(align_right, |el| el.text_right())
                    .text_size(px(ui_font_size(theme) - 1.0))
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
        })
        .when(!is_pinned && tab.is_picture_in_picture, |el| {
            el.child(
                div()
                    .flex_none()
                    .px(px(3.0))
                    .text_size(px(9.0))
                    .text_color(color(accent))
                    .child("PiP"),
            )
        })
        .when(!is_pinned && (tab.is_playing_audio || tab.is_muted), |el| {
            el.child(
                div()
                    .id(("htab-mute", tab.view))
                    .flex_none()
                    .px(px(2.0))
                    .text_size(px(11.0))
                    .text_color(color(if tab.is_muted { theme.muted } else { accent }))
                    .child(if tab.is_muted { "🔇" } else { "♪" })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        cx.stop_propagation();
                        mute_handler(state, ChromeAction::ToggleMute(view), window, cx);
                    })),
            )
        })
        .when(!is_pinned, |el| {
            el.child(
                div()
                    .id(("htab-close", view))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .rounded(px(4.0))
                    .text_size(px(11.0))
                    .text_color(color(theme.muted))
                    .when(!tab.is_active, |close| close.opacity(0.0))
                    .group_hover("htab", |style| style.opacity(1.0))
                    .hover(|style| style.bg(color(theme.hover)).text_color(color(theme.text)))
                    .child("×")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        cx.stop_propagation();
                        close_btn_handler(state, ChromeAction::CloseTab(view), window, cx);
                    })),
            )
        })
        .when(tab.is_active || tab.is_loading || tab.has_error, |el| {
            let bar_color = if tab.has_error {
                theme.tab_indicator_error
            } else if tab.is_loading {
                theme.tab_indicator_start
            } else {
                accent
            };
            el.child(
                div()
                    .absolute()
                    .bottom(px(1.0))
                    .left(px(8.0))
                    .right(px(8.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(color(bar_color)),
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
            cx.listener({
                let menu_handler = on_action.clone();
                move |state, event: &MouseDownEvent, window, cx| {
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
                }
            }),
        )
        .into_any_element()
}

/// Renders a subtle 3px hover edge indicator while compact mode hides navigation chrome.
pub fn render_compact_edge_indicator<S: 'static>(
    model: &ChromeModel,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let theme = &model.config.theme;
    let accent = effective_accent(theme, active_workspace_info(model).map(|w| w.accent), model.is_private);
    let handler = on_action.clone();
    let indicator = div()
        .id("compact-edge-indicator")
        .absolute()
        .bg(color_with_alpha(accent, 0.14))
        .hover(|style| style.bg(color_with_alpha(accent, 0.72)))
        .on_click(cx.listener(move |state, _, window, cx| {
            handler(state, ChromeAction::ToggleCompact, window, cx);
        }));

    match model.config.tab_position {
        TabPosition::Left => indicator.left_0().top_0().bottom_0().w(px(3.0)),
        TabPosition::Right => indicator.right_0().top_0().bottom_0().w(px(3.0)),
        TabPosition::Top => indicator.top_0().left_0().right_0().h(px(3.0)),
        TabPosition::Bottom => indicator.bottom_0().left_0().right_0().h(px(3.0)),
    }
    .into_any_element()
}
