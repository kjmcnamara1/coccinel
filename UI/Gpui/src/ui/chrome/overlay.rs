/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Floating, centered, and docked command & completion overlay.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, FontWeight, MouseButton, RenderImage, ScrollHandle, div, px};

use super::favicon::render_favicon_badge;
use super::sidebar::extract_host;
use super::{ActionHandler, BuiltinView, ChromeAction};
use crate::contract::{CompletionItem, OverlayPosition, ResolvedTheme, StatusbarPosition, TabSummary};
use crate::types::ViewId;
use crate::ui::text_field::TextField;
use crate::ui::theme::{color, color_with_alpha, meta_font_size, ui_font_size};

/// State of the command / open / find completion overlay.
pub struct CommandOverlayState {
    pub prefix: String,
    pub prompt_hint: Option<String>,
    pub field: Entity<TextField>,
    pub query: String,
    pub items: Vec<CompletionItem>,
    pub selected: usize,
    pub multi_select: bool,
    pub max_visible_rows: usize,
    pub scroll_handle: ScrollHandle,
    pub scroll_to_selected: bool,
}

/// Splits `text` into `(segment, is_match)` pairs using case-insensitive substring/token matching.
///
/// Always splits on valid UTF-8 character boundaries.
pub fn highlight_match_spans(text: &str, query: &str) -> Vec<(String, bool)> {
    if text.is_empty() {
        return Vec::new();
    }
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return vec![(text.to_owned(), false)];
    }

    let chars: Vec<char> = text.chars().collect();
    let lower_chars: Vec<char> = chars.iter().flat_map(|c| c.to_lowercase()).collect();
    // Map each lowercased char back to its original char index so multi-char lowercasing stays safe.
    let mut lower_to_orig = Vec::with_capacity(lower_chars.len());
    for (orig_idx, ch) in chars.iter().enumerate() {
        for _ in ch.to_lowercase() {
            lower_to_orig.push(orig_idx);
        }
    }
    let mut matched = vec![false; chars.len()];
    let lower_text: String = lower_chars.iter().collect();

    for token in &tokens {
        let mut found_substring = false;
        let mut search_from = 0usize;
        while let Some(rel) = lower_text[search_from..].find(token.as_str()) {
            found_substring = true;
            let start_byte = search_from + rel;
            let end_byte = start_byte + token.len();
            let start_char = lower_text[..start_byte].chars().count();
            let end_char = lower_text[..end_byte].chars().count();
            for lower_idx in start_char..end_char {
                if let Some(&orig_idx) = lower_to_orig.get(lower_idx) {
                    matched[orig_idx] = true;
                }
            }
            search_from = start_byte + token.chars().next().map_or(1, char::len_utf8);
            if search_from >= lower_text.len() {
                break;
            }
        }
        if !found_substring {
            // Fall back to highlighting fzf-style subsequence character matches.
            let token_chars: Vec<char> = token.chars().collect();
            let mut positions = Vec::with_capacity(token_chars.len());
            let mut ti = 0usize;
            for (lower_idx, &ch) in lower_chars.iter().enumerate() {
                if ti < token_chars.len() && ch == token_chars[ti] {
                    positions.push(lower_idx);
                    ti += 1;
                }
            }
            if ti == token_chars.len() {
                for lower_idx in positions {
                    if let Some(&orig_idx) = lower_to_orig.get(lower_idx) {
                        matched[orig_idx] = true;
                    }
                }
            }
        }
    }

    let mut spans = Vec::new();
    let mut current_flag = matched[0];
    let mut buf = String::new();
    for (idx, ch) in chars.into_iter().enumerate() {
        if matched[idx] != current_flag {
            spans.push((std::mem::take(&mut buf), current_flag));
            current_flag = matched[idx];
        }
        buf.push(ch);
    }
    if !buf.is_empty() {
        spans.push((buf, current_flag));
    }
    spans
}

/// Renders the command / completion overlay at the configured position and width.
#[allow(clippy::too_many_arguments)]
pub fn render_command_overlay<S: 'static>(
    overlay: &CommandOverlayState,
    tabs: &[TabSummary],
    active_workspace_id: Option<u64>,
    favicon_cache: &BTreeMap<ViewId, Arc<RenderImage>>,
    accent: u32,
    position: OverlayPosition,
    width_px: f32,
    statusbar_position: StatusbarPosition,
    statusbar_visible: bool,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let font_ui = ui_font_size(theme);
    let font_meta = meta_font_size(theme);
    let radius = theme.overlay_radius;
    let width = width_px.clamp(360.0, 960.0);
    let max_rows = overlay.max_visible_rows.max(1);
    let visible_count = overlay.items.len().min(max_rows);

    let prefix_pill = div()
        .flex()
        .flex_none()
        .items_center()
        .text_color(color(theme.muted))
        .child(if overlay.prefix.is_empty() {
            ":".to_owned()
        } else {
            overlay.prefix.clone()
        });

    let input_row = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(8.0))
        .when(visible_count > 0 || overlay.prompt_hint.is_some(), |el| {
            el.border_b_1().border_color(color(theme.frame_border))
        })
        .child(prefix_pill)
        .child(div().flex_1().min_w_0().child(overlay.field.clone()))
        .when(overlay.items.len() > max_rows, |el| {
            el.child(
                div()
                    .flex_none()
                    .text_size(px(font_meta))
                    .text_color(color(theme.muted))
                    .child(format!("{}/{}", overlay.selected + 1, overlay.items.len())),
            )
        });

    let window_start = if overlay.selected >= max_rows {
        (overlay.selected + 1) - max_rows
    } else {
        0
    };
    let window_end = (window_start + max_rows).min(overlay.items.len());
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut last_category: Option<&str> = None;
    let mut selected_visual_row = 0usize;

    for (index, item) in overlay.items.iter().enumerate().take(window_end).skip(window_start) {
        if !item.category.is_empty() && last_category != Some(item.category.as_str()) {
            last_category = Some(item.category.as_str());
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .px(px(10.0))
                    .py(px(4.0))
                    .mt(px(if rows.is_empty() { 0.0 } else { 4.0 }))
                    .rounded(px(5.0))
                    .bg(color(theme.completion_category_bg))
                    .text_size(px(font_meta - 0.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .map(|el| crate::ui::theme::with_font(el, &theme.font("completion.category")))
                    .text_color(color(theme.completion_category_fg))
                    .child(item.category.clone())
                    .into_any_element(),
            );
        }

        let is_selected = index == overlay.selected;
        if is_selected {
            selected_visual_row = if index == window_start { 0 } else { rows.len() };
        }
        let row_bg = if is_selected {
            color(theme.completion_selected_bg)
        } else if index % 2 == 1 {
            color(theme.completion_odd_bg)
        } else {
            color(theme.completion_bg)
        };
        let label_fg = if is_selected {
            theme.completion_selected_fg
        } else {
            theme.completion_fg
        };
        let select_handler = on_action.clone();
        let mark_handler = on_action.clone();
        let spans = highlight_match_spans(&item.label, &overlay.query);

        let label_el = div()
            .flex()
            .items_center()
            .min_w_0()
            .max_w(px(width * 0.56))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(font_ui - 0.5))
            .font_weight(if is_selected {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .map(|el| crate::ui::theme::with_font(el, &theme.font("completion.entry")))
            .children(spans.into_iter().map(|(seg, is_match)| {
                div()
                    .text_color(color(if is_match { theme.completion_match_fg } else { label_fg }))
                    .when(is_match, |s| s.font_weight(FontWeight::SEMIBOLD))
                    .child(seg)
            }));

        let favicon_el = (item.category == "Tabs")
            .then(|| {
                let idx = item.value.parse::<usize>().ok()?.checked_sub(1)?;
                let tab = tabs
                    .iter()
                    .find(|tab| active_workspace_id.is_none_or(|ws| tab.workspace_id == ws) && tab.index == idx)?;
                let fallback = if tab.title.is_empty() {
                    extract_host(&tab.url)
                } else {
                    tab.title.as_str()
                };
                let builtin = BuiltinView::for_url(&tab.url).map(|(view, _)| view);
                Some(render_favicon_badge(
                    tab.favicon.as_ref(),
                    favicon_cache.get(&tab.view),
                    builtin,
                    fallback,
                    15.0,
                    theme,
                    tab.is_active,
                    tab.is_unloaded,
                    accent,
                ))
            })
            .flatten();

        rows.push(
            div()
                .id(("completion-row", index))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(4.0))
                .bg(row_bg)
                .when(!is_selected, |row| row.hover(|style| style.bg(color(theme.hover))))
                .on_click(cx.listener(move |state, _, window, cx| {
                    select_handler(state, ChromeAction::SelectCompletion(index), window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .when(overlay.multi_select, |el| {
                            el.child(
                                div()
                                    .id(("completion-mark", index))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(16.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(color(if item.marked { theme.accent } else { theme.field_border }))
                                    .when(item.marked, |b| b.bg(color(theme.accent)))
                                    .text_size(px(10.0))
                                    .text_color(color(theme.status_command_fg))
                                    .child(if item.marked { "✓" } else { "" })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |state, _, window, cx| {
                                        cx.stop_propagation();
                                        mark_handler(state, ChromeAction::ToggleCompletionMark(index), window, cx);
                                    })),
                            )
                        })
                        .children(favicon_el)
                        .child(label_el),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(10.0))
                        .max_w(px(width * 0.42))
                        .overflow_hidden()
                        .when(!item.detail.is_empty(), |el| {
                            el.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(font_meta))
                                    .text_color(color(theme.completion_desc_fg))
                                    .child(item.detail.clone()),
                            )
                        })
                        .children(item.timestamp.as_ref().map(|ts| {
                            div()
                                .flex_none()
                                .text_size(px(font_meta - 0.5))
                                .text_color(color(theme.muted))
                                .child(ts.clone())
                        })),
                )
                .into_any_element(),
        );
    }

    let hint_bar = overlay.prompt_hint.as_ref().map(|hint| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(12.0))
            .py(px(5.0))
            .border_t_1()
            .border_color(color_with_alpha(theme.frame_border, 0.6))
            .text_size(px(font_meta - 0.5))
            .gap(px(12.0))
            .text_color(color(theme.muted))
            .child(div().min_w_0().truncate().child(hint.clone()))
            .child(div().flex_none().child("Enter to confirm, Esc to close"))
    });

    if overlay.scroll_to_selected && !rows.is_empty() {
        overlay.scroll_handle.scroll_to_item(selected_visual_row);
    }

    let card = div()
        .id("command-overlay-card")
        .key_context("CommandOverlay")
        .flex()
        .flex_col()
        .w(if position == OverlayPosition::Docked {
            px(width.max(640.0))
        } else {
            px(width)
        })
        .max_w_full()
        .rounded(px(radius))
        .border_1()
        .border_color(color(theme.overlay_border))
        .bg(color(theme.overlay_bg))
        .shadow_lg()
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(input_row)
        .when(!rows.is_empty(), |el| {
            el.child(
                div()
                    .id("command-overlay-list")
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .p(px(6.0))
                    .max_h(px(360.0))
                    .overflow_y_scroll()
                    .track_scroll(&overlay.scroll_handle)
                    .children(rows),
            )
        })
        .children(hint_bar);

    let dismiss_handler = on_action.clone();
    let backdrop = div()
        .id("command-overlay-backdrop")
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .bg(color_with_alpha(
            theme.scrim,
            if position == OverlayPosition::Center { 0.45 } else { 0.2 },
        ))
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |state, _, window, cx| {
                dismiss_handler(state, ChromeAction::DismissOverlay, window, cx);
            }),
        );

    let positioned = match position {
        OverlayPosition::Floating => backdrop.justify_start().pt(px(72.0)).px(px(16.0)),
        OverlayPosition::Center => backdrop.justify_center().px(px(16.0)),
        OverlayPosition::Docked => {
            if statusbar_visible && statusbar_position == StatusbarPosition::Top {
                backdrop.justify_start().pt(px(34.0)).px(px(12.0))
            } else {
                backdrop
                    .justify_end()
                    .pb(px(if statusbar_visible { 34.0 } else { 10.0 }))
                    .px(px(12.0))
            }
        }
    };

    positioned.child(card).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_match_spans_handles_case_insensitive_multi_token_and_utf8() {
        let spans = highlight_match_spans("Open Ladybird Browser", "lady brow");
        assert_eq!(
            spans,
            vec![
                ("Open ".to_owned(), false),
                ("Lady".to_owned(), true),
                ("bird ".to_owned(), false),
                ("Brow".to_owned(), true),
                ("ser".to_owned(), false),
            ]
        );

        let utf8 = highlight_match_spans("Café — Zürich", "café");
        assert_eq!(utf8, vec![("Café".to_owned(), true), (" — Zürich".to_owned(), false)]);

        let empty_query = highlight_match_spans("Plain Text", "   ");
        assert_eq!(empty_query, vec![("Plain Text".to_owned(), false)]);

        let fuzzy = highlight_match_spans("github.com", "ghb");
        assert_eq!(
            fuzzy,
            vec![
                ("g".to_owned(), true),
                ("it".to_owned(), false),
                ("h".to_owned(), true),
                ("u".to_owned(), false),
                ("b".to_owned(), true),
                (".com".to_owned(), false),
            ]
        );
    }
}
