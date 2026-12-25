/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Plugin floats, docked panels, quick-select menus, prompt inputs, and file picker overlays.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, Entity, FontWeight, MouseButton, div, px};

use super::{ActionHandler, ChromeAction};
use crate::contract::{
    FilePickerOverlay, FloatOverlay, FloatPosition, HighlightKind, InputOverlay, PanelOverlay, PanelSide,
    PromptPosition, ResolvedTheme, SelectOverlay, StyledSpan,
};
use crate::ui::text_field::TextField;
use crate::ui::theme::{color, color_with_alpha, highlight_color, meta_font_size, ui_font_size};

/// Returns the keyboard shortcut badge for a select item (`1`-`9`, then `a`-`z`).
pub fn select_shortcut_badge(index: usize) -> Option<String> {
    if index < 9 {
        Some((index + 1).to_string())
    } else if index < 35 {
        let ch = (b'a' + (index - 9) as u8) as char;
        Some(ch.to_string())
    } else {
        None
    }
}

/// Renders a single line of `HighlightKind`-colored spans.
pub fn render_styled_line(spans: &[StyledSpan], theme: &ResolvedTheme) -> Div {
    let font_ui = ui_font_size(theme) - 1.0;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .text_size(px(font_ui))
        .children(spans.iter().map(|span| {
            let fg = highlight_color(theme, span.highlight);
            div()
                .text_color(fg)
                .when(
                    matches!(span.highlight, HighlightKind::Title | HighlightKind::Key),
                    |el| el.font_weight(FontWeight::SEMIBOLD),
                )
                .when(span.highlight == HighlightKind::Key, |el| el.font_family("monospace"))
                .child(span.text.clone())
        }))
}

/// Renders a floating plugin card at `Center`, `Top`, `Bottom`, `TopRight`, or `BottomRight`.
pub fn render_float_overlay<S: 'static>(
    float: &FloatOverlay,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let width = (float.width_chars.clamp(28, 100) as f32 * 8.2).clamp(240.0, 760.0);
    let close_handler = on_action.clone();
    let float_id = float.id;

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(color_with_alpha(theme.frame_border, 0.7))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(6.0))
                .children(float.plugin.as_ref().map(|plugin| {
                    div()
                        .flex_none()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(color_with_alpha(theme.accent, 0.18))
                        .text_size(px(font_meta - 1.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme.accent))
                        .child(plugin.clone())
                }))
                .children(float.title.as_ref().map(|title| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(ui_font_size(theme) - 0.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme.prompt_fg))
                        .child(title.clone())
                })),
        )
        .child(
            div()
                .id(("float-close", float_id))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(20.0))
                .rounded(px(5.0))
                .text_color(color(theme.muted))
                .hover(|style| style.bg(color(theme.hover)).text_color(color(theme.text)))
                .child("×")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |state, _, window, cx| {
                    close_handler(state, ChromeAction::CloseFloat(float_id), window, cx);
                })),
        );

    let card = div()
        .id(("plugin-float", float_id))
        .flex()
        .flex_col()
        .w(px(width))
        .max_w_full()
        .max_h(px(420.0))
        .rounded(px(theme.overlay_radius.max(10.0)))
        .bg(color(theme.overlay_bg))
        .border_1()
        .border_color(color(theme.overlay_border))
        .shadow_lg()
        .overflow_hidden()
        .occlude()
        .child(header)
        .child(
            div()
                .id(("plugin-float-body", float_id))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .p(px(12.0))
                .overflow_y_scroll()
                .children(float.lines.iter().map(|line| render_styled_line(line, theme))),
        );

    let wrapper = div().absolute().inset_0().flex().p(px(20.0));
    match float.position {
        FloatPosition::Center => wrapper.items_center().justify_center(),
        FloatPosition::Top => wrapper.items_start().justify_center().pt(px(56.0)),
        FloatPosition::Bottom => wrapper.items_end().justify_center().pb(px(48.0)),
        FloatPosition::TopRight => wrapper.items_start().justify_end().pt(px(52.0)),
        FloatPosition::BottomRight => wrapper.items_end().justify_end().pb(px(44.0)),
    }
    .child(card)
    .into_any_element()
}

/// Renders a docked plugin panel on the left, right, or bottom edge.
pub fn render_panel_overlay<S: 'static>(
    panel: &PanelOverlay,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let panel_id = panel.id;
    let focus_handler = on_action.clone();
    let close_handler = on_action.clone();
    let size = panel.size_px.max(120.0);
    let border_col = color(if panel.is_focused {
        theme.split_active_border
    } else {
        theme.frame_border
    });

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(10.0))
        .bg(color(theme.tab_bar_bg))
        .border_b_1()
        .border_color(color_with_alpha(theme.frame_border, 0.7))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(6.0))
                .children(panel.plugin.as_ref().map(|plugin| {
                    div()
                        .flex_none()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(color_with_alpha(theme.accent, 0.16))
                        .text_size(px(font_meta - 1.0))
                        .text_color(color(theme.accent))
                        .child(plugin.clone())
                }))
                .children(panel.title.as_ref().map(|title| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(font_meta))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(if panel.is_focused {
                            theme.tab_selected_fg
                        } else {
                            theme.muted
                        }))
                        .child(title.clone())
                })),
        )
        .child(
            div()
                .id(("panel-close", panel_id))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(px(4.0))
                .text_color(color(theme.muted))
                .hover(|style| style.bg(color(theme.hover)).text_color(color(theme.text)))
                .child("×")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |state, _, window, cx| {
                    close_handler(state, ChromeAction::ClosePanel(panel_id), window, cx);
                })),
        );

    let body = div()
        .id(("panel-body", panel_id))
        .flex()
        .flex_1()
        .flex_col()
        .gap(px(1.0))
        .min_h_0()
        .p(px(6.0))
        .overflow_y_scroll()
        .children(panel.lines.iter().enumerate().map(|(line_idx, spans)| {
            let is_cursor = line_idx == panel.cursor_line;
            let row_handler = on_action.clone();
            div()
                .id(gpui::SharedString::from(format!("panel-line-{panel_id}-{line_idx}")))
                .flex()
                .items_center()
                .min_h(px(22.0))
                .px(px(6.0))
                .rounded(px(4.0))
                .when(is_cursor && panel.is_focused, |row| {
                    row.bg(color(theme.completion_selected_bg))
                })
                .when(is_cursor && !panel.is_focused, |row| row.bg(color(theme.tab_hover_bg)))
                .when(!is_cursor, |row| row.hover(|style| style.bg(color(theme.hover))))
                .on_click(cx.listener(move |state, _, window, cx| {
                    row_handler(
                        state,
                        ChromeAction::SelectPanelLine {
                            panel_id,
                            line: line_idx,
                        },
                        window,
                        cx,
                    );
                }))
                .child(render_styled_line(spans, theme))
        }));

    div()
        .id(("plugin-panel", panel_id))
        .flex()
        .flex_none()
        .flex_col()
        .bg(color(theme.prompt_bg))
        .map(|el| match panel.side {
            PanelSide::Left => el.w(px(size)).h_full().border_r_1().border_color(border_col),
            PanelSide::Right => el.w(px(size)).h_full().border_l_1().border_color(border_col),
            PanelSide::Bottom => el.h(px(size)).w_full().border_t_1().border_color(border_col),
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |state, _, window, cx| {
                focus_handler(state, ChromeAction::FocusPanel(panel_id), window, cx);
            }),
        )
        .child(header)
        .child(body)
        .into_any_element()
}

/// Renders a quick-select overlay with `1`-`9` and `a`-`z` key badges.
pub fn render_select_overlay<S: 'static>(
    select: &SelectOverlay,
    position: PromptPosition,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let font_ui = ui_font_size(theme);
    let select_id = select.id;
    let dismiss_handler = on_action.clone();

    let rows = select.items.iter().enumerate().map(|(index, (label, detail))| {
        let handler = on_action.clone();
        let badge = select_shortcut_badge(index).unwrap_or_else(|| "•".to_owned());
        div()
            .id(gpui::SharedString::from(format!("select-item-{select_id}-{index}")))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .hover(|style| style.bg(color(theme.tab_hover_bg)))
            .on_click(cx.listener(move |state, _, window, cx| {
                handler(
                    state,
                    ChromeAction::SelectOverlayItem { id: select_id, index },
                    window,
                    cx,
                );
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded(px(5.0))
                            .bg(color(theme.prompt_key_bg))
                            .border_1()
                            .border_color(color_with_alpha(theme.keyhint_suffix_fg, 0.35))
                            .font_family("monospace")
                            .text_size(px(font_meta))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(theme.keyhint_suffix_fg))
                            .child(badge),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(font_ui - 0.5))
                            .text_color(color(theme.prompt_fg))
                            .child(label.clone()),
                    ),
            )
            .when(!detail.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .max_w(px(220.0))
                        .truncate()
                        .text_size(px(font_meta))
                        .text_color(color(theme.muted))
                        .child(detail.clone()),
                )
            })
    });

    let card = div()
        .id(("select-overlay-card", select_id))
        .flex()
        .flex_col()
        .w(px(500.0))
        .max_w_full()
        .max_h(px(400.0))
        .rounded(px(theme.overlay_radius.max(10.0)))
        .bg(color(theme.prompt_bg))
        .border_1()
        .border_color(color(theme.prompt_border))
        .shadow_lg()
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(12.0))
                .py(px(9.0))
                .border_b_1()
                .border_color(color_with_alpha(theme.frame_border, 0.7))
                .child(
                    div()
                        .text_size(px(font_ui))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme.prompt_fg))
                        .child(select.prompt.clone()),
                )
                .child(
                    div()
                        .text_size(px(font_meta - 0.5))
                        .text_color(color(theme.muted))
                        .child("Esc cancel"),
                ),
        )
        .child(
            div()
                .id(("select-overlay-list", select_id))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(6.0))
                .overflow_y_scroll()
                .children(rows),
        );

    wrap_prompt_backdrop(
        ("select-backdrop", select_id),
        position,
        theme,
        card,
        cx.listener(move |state, _, window, cx| {
            dismiss_handler(state, ChromeAction::DismissPrompt, window, cx);
        }),
    )
}

/// Renders a prompt input overlay, masking characters when `input.secret` is true.
pub fn render_input_overlay<S: 'static>(
    input: &InputOverlay,
    field: Option<&Entity<TextField>>,
    position: PromptPosition,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_ui = ui_font_size(theme);
    let font_meta = meta_font_size(theme);
    let input_id = input.id;
    let dismiss_handler = on_action.clone();
    let cancel_handler = on_action.clone();
    let submit_handler = on_action.clone();
    let submitted_text = field.map_or_else(|| input.text.clone(), |f| f.read(cx).text.clone());

    let value_box = if let Some(entity) = field {
        div().w_full().child(entity.clone()).into_any_element()
    } else {
        let shown = if input.secret {
            "•".repeat(input.text.chars().count())
        } else {
            input.text.clone()
        };
        div()
            .flex()
            .items_center()
            .h(px(34.0))
            .px(px(10.0))
            .rounded(px(theme.tab_radius.max(6.0)))
            .bg(color(theme.field_bg))
            .border_1()
            .border_color(color(theme.field_focus_border))
            .text_size(px(font_ui))
            .text_color(color(theme.prompt_fg))
            .child(shown)
            .into_any_element()
    };

    let card = div()
        .id(("input-overlay-card", input_id))
        .key_context("InputOverlay")
        .flex()
        .flex_col()
        .gap(px(10.0))
        .w(px(460.0))
        .max_w_full()
        .p(px(14.0))
        .rounded(px(theme.overlay_radius.max(10.0)))
        .bg(color(theme.prompt_bg))
        .border_1()
        .border_color(color(theme.prompt_border))
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(font_ui))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme.prompt_fg))
                        .child(input.prompt.clone()),
                )
                .when(input.secret, |el| {
                    el.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(color_with_alpha(theme.status_private_bg, 0.2))
                            .text_size(px(font_meta - 1.0))
                            .text_color(color(theme.status_private_bg))
                            .child("SECRET"),
                    )
                }),
        )
        .child(value_box)
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(
                    div()
                        .id(("input-cancel", input_id))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(color(theme.field_bg))
                        .text_size(px(font_meta))
                        .text_color(color(theme.muted))
                        .hover(|style| style.bg(color(theme.hover)).text_color(color(theme.text)))
                        .child("Cancel")
                        .on_click(cx.listener(move |state, _, window, cx| {
                            cancel_handler(state, ChromeAction::DismissPrompt, window, cx);
                        })),
                )
                .child(
                    div()
                        .id(("input-confirm", input_id))
                        .px(px(12.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(color(theme.accent))
                        .text_size(px(font_meta))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme.status_command_fg))
                        .child("Confirm")
                        .on_click(cx.listener(move |state, _, window, cx| {
                            submit_handler(
                                state,
                                ChromeAction::SubmitInputOverlay {
                                    id: input_id,
                                    text: submitted_text.clone(),
                                },
                                window,
                                cx,
                            );
                        })),
                ),
        );

    wrap_prompt_backdrop(
        ("input-backdrop", input_id),
        position,
        theme,
        card,
        cx.listener(move |state, _, window, cx| {
            dismiss_handler(state, ChromeAction::DismissPrompt, window, cx);
        }),
    )
}

/// Renders a fuzzy file picker overlay with marked-file badges.
pub fn render_file_picker_overlay<S: 'static>(
    picker: &FilePickerOverlay,
    position: PromptPosition,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_meta = meta_font_size(theme);
    let font_ui = ui_font_size(theme);
    let picker_id = picker.id;
    let dismiss_handler = on_action.clone();
    let cancel_handler = on_action.clone();
    let confirm_handler = on_action.clone();

    let is_multiple = picker.multiple;
    let rows = picker.entries.iter().enumerate().map(|(index, entry)| {
        let is_selected = index == picker.selected;
        let is_marked = picker.marked.contains(&index);
        let toggle_handler = on_action.clone();
        let select_handler = on_action.clone();
        div()
            .id(gpui::SharedString::from(format!("fp-entry-{picker_id}-{index}")))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .when(is_selected, |row| row.bg(color(theme.completion_selected_bg)))
            .when(!is_selected, |row| row.hover(|style| style.bg(color(theme.hover))))
            .on_click(cx.listener(move |state, _, window, cx| {
                if is_multiple {
                    toggle_handler(
                        state,
                        ChromeAction::ToggleFilePickerMark { id: picker_id, index },
                        window,
                        cx,
                    );
                } else {
                    select_handler(state, ChromeAction::ConfirmFilePicker { id: picker_id }, window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.0))
                    .when(picker.multiple || is_marked, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(15.0))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(color(if is_marked { theme.accent } else { theme.field_border }))
                                .when(is_marked, |b| b.bg(color(theme.accent)))
                                .text_size(px(10.0))
                                .text_color(color(theme.status_command_fg))
                                .child(if is_marked { "✓" } else { "" }),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(font_ui - 0.5))
                            .text_color(color(if is_selected {
                                theme.completion_selected_fg
                            } else {
                                theme.prompt_fg
                            }))
                            .child(entry.clone()),
                    ),
            )
            .when(is_marked, |el| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(color_with_alpha(theme.accent, 0.2))
                        .text_size(px(font_meta - 1.0))
                        .text_color(color(theme.accent))
                        .child("marked"),
                )
            })
    });

    let card = div()
        .id(("file-picker-card", picker_id))
        .flex()
        .flex_col()
        .w(px(560.0))
        .max_w_full()
        .max_h(px(460.0))
        .rounded(px(theme.overlay_radius.max(10.0)))
        .bg(color(theme.prompt_bg))
        .border_1()
        .border_color(color(theme.prompt_border))
        .shadow_lg()
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(9.0))
                .border_b_1()
                .border_color(color_with_alpha(theme.frame_border, 0.7))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(font_ui))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(theme.prompt_fg))
                                .child(picker.prompt.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .when(picker.folder, |el| {
                                    el.child(tag_chip("FOLDER", theme.accent, font_meta))
                                })
                                .when(picker.multiple, |el| {
                                    el.child(tag_chip("MULTI", theme.status_url_https, font_meta))
                                }),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .font_family("monospace")
                        .text_size(px(font_meta))
                        .text_color(color(theme.muted))
                        .child(picker.dir.clone()),
                ),
        )
        .child(
            div()
                .id(("file-picker-list", picker_id))
                .flex()
                .flex_1()
                .flex_col()
                .gap(px(2.0))
                .p(px(6.0))
                .min_h_0()
                .overflow_y_scroll()
                .children(rows),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(12.0))
                .py(px(7.0))
                .border_t_1()
                .border_color(color_with_alpha(theme.frame_border, 0.7))
                .child(
                    div()
                        .text_size(px(font_meta))
                        .text_color(color(theme.muted))
                        .child(format!(
                            "{} items · {} marked",
                            picker.entries.len(),
                            picker.marked.len()
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id(("fp-cancel", picker_id))
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(6.0))
                                .bg(color(theme.field_bg))
                                .text_size(px(font_meta))
                                .text_color(color(theme.muted))
                                .hover(|style| style.bg(color(theme.hover)))
                                .child("Cancel")
                                .on_click(cx.listener(move |state, _, window, cx| {
                                    cancel_handler(state, ChromeAction::DismissPrompt, window, cx);
                                })),
                        )
                        .child(
                            div()
                                .id(("fp-confirm", picker_id))
                                .px(px(12.0))
                                .py(px(4.0))
                                .rounded(px(6.0))
                                .bg(color(theme.accent))
                                .text_size(px(font_meta))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(theme.status_command_fg))
                                .child("Open")
                                .on_click(cx.listener(move |state, _, window, cx| {
                                    confirm_handler(
                                        state,
                                        ChromeAction::ConfirmFilePicker { id: picker_id },
                                        window,
                                        cx,
                                    );
                                })),
                        ),
                ),
        );

    wrap_prompt_backdrop(
        ("fp-backdrop", picker_id),
        position,
        theme,
        card,
        cx.listener(move |state, _, window, cx| {
            dismiss_handler(state, ChromeAction::DismissPrompt, window, cx);
        }),
    )
}

fn tag_chip(label: &'static str, accent: u32, font_meta: f32) -> Div {
    div()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(color_with_alpha(accent, 0.18))
        .text_size(px(font_meta - 1.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(accent))
        .child(label)
}

fn wrap_prompt_backdrop(
    id: (&'static str, u64),
    position: PromptPosition,
    theme: &ResolvedTheme,
    card: impl IntoElement,
    on_dismiss: impl Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let base = div()
        .id(id)
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .bg(color_with_alpha(theme.scrim, 0.35))
        .occlude()
        .on_mouse_down(MouseButton::Left, on_dismiss);

    match position {
        PromptPosition::Center => base.justify_center().px(px(16.0)),
        PromptPosition::Bottom => base.justify_end().pb(px(42.0)).px(px(16.0)),
        PromptPosition::Docked => base.justify_end().pb(px(30.0)).px(px(10.0)),
    }
    .child(card)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_shortcut_badge_covers_digits_and_letters() {
        assert_eq!(select_shortcut_badge(0).as_deref(), Some("1"));
        assert_eq!(select_shortcut_badge(8).as_deref(), Some("9"));
        assert_eq!(select_shortcut_badge(9).as_deref(), Some("a"));
        assert_eq!(select_shortcut_badge(34).as_deref(), Some("z"));
        assert_eq!(select_shortcut_badge(35), None);
    }
}
