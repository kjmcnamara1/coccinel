/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The menu of a select element, which opens at the element and is chosen from with the pointer, the arrow keys or by
//! typing the start of an option.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, FocusHandle, KeyBinding, KeyDownEvent, MouseButton, ScrollHandle, Window, div, px, rgb,
    rgba,
};

use super::super::Shell;
use super::super::keys::{Confirm, Dismiss, End, Home, Next, Previous};
use super::super::theme::*;
use crate::hub::{SelectItem, SelectMenu, SelectOption};
use crate::types::{Rect, ViewId};

pub(super) fn bind_keys(cx: &mut App) {
    let menu = Some("SelectMenu");
    cx.bind_keys([
        KeyBinding::new("up", Previous, menu),
        KeyBinding::new("down", Next, menu),
        KeyBinding::new("home", Home, menu),
        KeyBinding::new("end", End, menu),
        KeyBinding::new("enter", Confirm, menu),
        KeyBinding::new("escape", Dismiss, menu),
    ]);
}

const MAX_VISIBLE_ROWS: f32 = 20.0;
const SEPARATOR_HEIGHT: f32 = 9.0;

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Option {
        id: u32,
        label: String,
        selected: bool,
        disabled: bool,
        indented: bool,
    },
    /// The label of an option group.
    Header(String),
    Separator,
}

impl Row {
    fn option(option: &SelectOption, indented: bool) -> Self {
        Self::Option {
            id: option.id,
            label: option.label.to_string_lossy(),
            selected: option.selected,
            disabled: option.disabled,
            indented,
        }
    }

    fn can_be_chosen(&self) -> bool {
        matches!(self, Self::Option { disabled: false, .. })
    }

    fn id(&self) -> Option<u32> {
        match self {
            Self::Option { id, .. } => Some(*id),
            _ => None,
        }
    }
}

fn rows_of(items: &[SelectItem]) -> Vec<Row> {
    let mut rows = Vec::new();
    for item in items {
        match item {
            SelectItem::Option(option) => rows.push(Row::option(option, false)),
            SelectItem::Group { label, options } => {
                rows.push(Row::Header(label.to_string_lossy()));
                rows.extend(options.iter().map(|option| Row::option(option, true)));
            }
            SelectItem::Separator => rows.push(Row::Separator),
            // shortcut: datalist suggestions show as options, give them their own popup under text inputs when
            // the omnibox-style suggestion list exists.
            SelectItem::Suggestion {
                id,
                value,
                label,
                highlighted,
            } => rows.push(Row::Option {
                id: *id,
                label: if label.0.is_empty() { value } else { label }.to_string_lossy(),
                selected: *highlighted,
                disabled: false,
                indented: false,
            }),
        }
    }
    rows
}

/// The option to highlight first: the selected one, or else the first that can be chosen.
fn initial_row(rows: &[Row]) -> Option<usize> {
    rows.iter()
        .position(|row| row.can_be_chosen() && matches!(row, Row::Option { selected: true, .. }))
        .or_else(|| rows.iter().position(Row::can_be_chosen))
}

/// The next option that can be chosen in the direction, staying at the last one.
fn step(rows: &[Row], from: Option<usize>, distance: isize) -> Option<usize> {
    let mut candidates = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.can_be_chosen())
        .map(|(index, _)| index);
    let Some(from) = from else {
        return if distance < 0 {
            candidates.next_back()
        } else {
            candidates.next()
        };
    };
    if distance < 0 {
        candidates.rfind(|index| *index < from).or(Some(from))
    } else {
        candidates.find(|index| *index > from).or(Some(from))
    }
}

/// Finds an option by the start of its label as the user types it, as Web::HTML::SelectTypeAhead does.
#[derive(Default)]
pub(super) struct TypeAhead {
    last_key: Option<Instant>,
    prefix: String,
}

impl TypeAhead {
    const TIMEOUT: Duration = Duration::from_secs(1);

    /// Whether a key typed now extends the search rather than starting a new one.
    fn is_searching(&self, now: Instant) -> bool {
        self.last_key
            .is_some_and(|last_key| now.duration_since(last_key) < Self::TIMEOUT)
    }

    /// The index of the label that the typed text leads to. A fresh search, or the same letter again, starts after the
    /// current label; a longer prefix may match the current one.
    fn find(&mut self, text: &str, labels: &[&str], current: Option<usize>, now: Instant) -> Option<usize> {
        if labels.is_empty() || text.is_empty() {
            return None;
        }
        let key = text.to_lowercase();
        let cycle = !self.is_searching(now) || self.prefix == key;
        self.last_key = Some(now);
        if cycle {
            self.prefix = key;
        } else {
            self.prefix.push_str(&key);
        }
        let start = current.map_or(0, |current| (current + usize::from(cycle)) % labels.len());
        (0..labels.len())
            .map(|offset| (start + offset) % labels.len())
            .find(|&index| {
                labels[index]
                    .trim_start_matches(|character: char| character.is_ascii_whitespace())
                    .to_lowercase()
                    .starts_with(&self.prefix)
            })
    }
}

pub(super) struct OpenSelect {
    pub(super) view: ViewId,
    pub(super) request_id: u64,
    pub(super) focus: FocusHandle,
    rect: Rect,
    font_size: f32,
    rows: Vec<Row>,
    highlighted: Option<usize>,
    scroll: ScrollHandle,
    type_ahead: TypeAhead,
}

impl OpenSelect {
    fn row_height(&self) -> f32 {
        (self.font_size * 1.25).round() + 8.0
    }

    fn highlight(&mut self, row: Option<usize>) {
        self.highlighted = row;
        if let Some(row) = row {
            self.scroll.scroll_to_item(row);
        }
    }

    fn type_to_find(&mut self, text: &str) -> bool {
        let candidates: Vec<usize> = (0..self.rows.len())
            .filter(|&row| self.rows[row].can_be_chosen())
            .collect();
        let labels: Vec<&str> = candidates
            .iter()
            .map(|&row| match &self.rows[row] {
                Row::Option { label, .. } => label.as_str(),
                _ => "",
            })
            .collect();
        let current = self
            .highlighted
            .and_then(|row| candidates.iter().position(|&candidate| candidate == row));
        match self.type_ahead.find(text, &labels, current, Instant::now()) {
            Some(found) => {
                self.highlight(Some(candidates[found]));
                true
            }
            None => false,
        }
    }
}

impl Shell {
    pub(super) fn open_select(
        &mut self,
        view: ViewId,
        request_id: u64,
        menu: SelectMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.dialogs.select.take() {
            self.hub.answer_select(open.request_id, None);
        }
        if self.pane_of(view).is_none() {
            self.hub.answer_select(request_id, None);
            return;
        }
        let rows = rows_of(&menu.items);
        let mut open = OpenSelect {
            view,
            request_id,
            focus: cx.focus_handle(),
            rect: menu.rect,
            font_size: menu.font_size,
            highlighted: None,
            rows,
            scroll: ScrollHandle::new(),
            type_ahead: TypeAhead::default(),
        };
        open.highlight(initial_row(&open.rows));
        self.dialogs.select = Some(open);
        self.take_focus(view, window, cx);
        cx.notify();
    }

    pub(super) fn update_select(&mut self, view: ViewId, menu: SelectMenu, cx: &mut Context<Self>) {
        let Some(open) = self.dialogs.select.as_mut().filter(|open| open.view == view) else {
            return;
        };
        let highlighted_id = open.highlighted.and_then(|row| open.rows[row].id());
        open.rows = rows_of(&menu.items);
        open.rect = menu.rect;
        open.font_size = menu.font_size;
        let row = open
            .rows
            .iter()
            .position(|row| row.can_be_chosen() && row.id() == highlighted_id);
        open.highlight(row.or_else(|| initial_row(&open.rows)));
        cx.notify();
    }

    fn close_select(&mut self, choice: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.dialogs.select.take() {
            self.hub.answer_select(open.request_id, choice);
            self.return_focus(open.view, window, cx);
        }
    }

    fn choose_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self
            .dialogs
            .select
            .as_ref()
            .and_then(|open| open.highlighted.map(|row| &open.rows[row]))
            .filter(|row| row.can_be_chosen())
            .and_then(Row::id);
        self.close_select(choice, window, cx);
    }

    fn with_select(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut OpenSelect)) {
        if let Some(open) = &mut self.dialogs.select {
            change(open);
            cx.notify();
        }
    }

    fn select_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let Some(text) = event
            .keystroke
            .key_char
            .as_deref()
            .filter(|text| !text.chars().any(char::is_control))
        else {
            return;
        };
        let Some(open) = &mut self.dialogs.select else {
            return;
        };
        // A space chooses the option unless it is part of what is being typed.
        if text == " " && !open.type_ahead.is_searching(Instant::now()) {
            return;
        }
        open.type_to_find(text);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_select(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.dialogs.select.as_ref()?;
        let pane = &self.panes[self.pane_of(open.view)?];
        let (_, scale) = pane.viewport.filter(|_| pane.is_visible)?;
        let to_window = |value: i32| value as f32 / scale;
        let row_height = open.row_height();
        let rows_height: f32 = open
            .rows
            .iter()
            .map(|row| {
                if *row == Row::Separator {
                    SEPARATOR_HEIGHT
                } else {
                    row_height
                }
            })
            .sum();
        let height = rows_height.min(row_height * MAX_VISIBLE_ROWS) + 12.0;
        let window_size = window.viewport_size();
        let (window_width, window_height) = (f32::from(window_size.width), f32::from(window_size.height));
        let origin = (f32::from(pane.origin.x), f32::from(pane.origin.y));
        let element_top = origin.1 + to_window(open.rect.y);
        let element_bottom = element_top + to_window(open.rect.height);
        let space_below = window_height - element_bottom;
        let top = if height <= space_below || space_below >= element_top {
            element_bottom.min(window_height - height)
        } else {
            element_top - height
        };
        let width = to_window(open.rect.width).max(120.0);
        let left = (origin.0 + to_window(open.rect.x)).min(window_width - width).max(0.0);

        let rows = open.rows.iter().enumerate().map(|(index, row)| {
            let base = div().id(index).flex().items_center().flex_none();
            match row {
                Row::Separator => base
                    .h(px(SEPARATOR_HEIGHT))
                    .child(div().w_full().h(px(1.0)).bg(rgba(EDGE)))
                    .into_any_element(),
                Row::Header(label) => base
                    .h(px(row_height))
                    .px(px(10.0))
                    .text_color(rgb(MUTED))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(label.clone())
                    .into_any_element(),
                Row::Option {
                    label,
                    selected,
                    disabled,
                    indented,
                    ..
                } => {
                    let is_highlighted = open.highlighted == Some(index);
                    base.h(px(row_height))
                        .px(px(10.0))
                        .gap(px(6.0))
                        .rounded(px(6.0))
                        .text_color(rgb(if *disabled { DISABLED } else { TEXT }))
                        .when(is_highlighted, |row| row.bg(rgb(SELECTED_ROW)))
                        .when(!*disabled, |row| {
                            row.on_mouse_move(cx.listener(move |shell, _, _, cx| {
                                shell.with_select(cx, |open| {
                                    if open.highlighted != Some(index) {
                                        open.highlighted = Some(index);
                                    }
                                })
                            }))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.with_select(cx, |open| open.highlighted = Some(index));
                                shell.choose_highlighted(window, cx);
                            }))
                        })
                        .child(div().w(px(12.0)).flex_none().child(if *selected { "✓" } else { "" }))
                        .when(*indented, |row| row.pl(px(22.0)))
                        .child(div().truncate().child(label.clone()))
                        .into_any_element()
                }
            }
        });

        Some(
            div()
                .absolute()
                .size_full()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.close_select(None, window, cx)),
                )
                .child(
                    div()
                        .id("select-menu")
                        .key_context("SelectMenu")
                        .track_focus(&open.focus)
                        .on_key_down(cx.listener(|shell, event, _, cx| shell.select_key_down(event, cx)))
                        .on_action(cx.listener(|shell, _: &Previous, _, cx| {
                            shell.with_select(cx, |open| open.highlight(step(&open.rows, open.highlighted, -1)))
                        }))
                        .on_action(cx.listener(|shell, _: &Next, _, cx| {
                            shell.with_select(cx, |open| open.highlight(step(&open.rows, open.highlighted, 1)))
                        }))
                        .on_action(cx.listener(|shell, _: &Home, _, cx| {
                            shell.with_select(cx, |open| open.highlight(step(&open.rows, None, 1)))
                        }))
                        .on_action(cx.listener(|shell, _: &End, _, cx| {
                            shell.with_select(cx, |open| open.highlight(step(&open.rows, None, -1)))
                        }))
                        .on_action(cx.listener(|shell, _: &Confirm, window, cx| shell.choose_highlighted(window, cx)))
                        .on_action(cx.listener(|shell, _: &Dismiss, window, cx| shell.close_select(None, window, cx)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .absolute()
                        .left(px(left))
                        .top(px(top.max(0.0)))
                        .min_w(px(width))
                        .max_w(px(window_width))
                        .max_h(px(height))
                        .overflow_y_scroll()
                        .track_scroll(&open.scroll)
                        .flex()
                        .flex_col()
                        .p(px(6.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(rgba(EDGE))
                        .bg(rgb(POP))
                        .shadow_lg()
                        .text_size(px(open.font_size))
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libipc_rust::wire::{Decoder, Encoder, Utf16String};

    fn option(id: u32, label: &str, disabled: bool) -> SelectOption {
        SelectOption {
            id,
            label: label.into(),
            value: Utf16String::default(),
            selected: false,
            disabled,
        }
    }

    #[test]
    fn select_items_round_trip_and_lay_out_as_the_cpp_variant() {
        let items = vec![
            SelectItem::Option(option(1, "a", false)),
            SelectItem::Group {
                label: "g".into(),
                options: vec![option(2, "b", true)],
            },
            SelectItem::Separator,
        ];
        let mut encoder = Encoder::new();
        encoder.encode(&items).unwrap();
        let (bytes, _) = encoder.finish();
        // The vector's size, then the index of the first alternative and the fields of the option: its id first.
        assert_eq!(bytes[4], 0);
        assert_eq!(bytes[5..9], 1u32.to_ne_bytes());
        let decoded: Vec<SelectItem> = Decoder::new(&bytes, []).decode().unwrap();
        assert_eq!(decoded, items);
    }

    #[test]
    fn rows_keep_groups_and_skip_what_cannot_be_chosen() {
        let rows = rows_of(&[
            SelectItem::Group {
                label: "g".into(),
                options: vec![option(1, "a", true), option(2, "b", false)],
            },
            SelectItem::Separator,
            SelectItem::Option(option(3, "c", false)),
        ]);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0], Row::Header("g".to_owned()));
        assert_eq!(initial_row(&rows), Some(2));
        assert_eq!(step(&rows, Some(2), 1), Some(4));
        assert_eq!(step(&rows, Some(4), 1), Some(4));
        assert_eq!(step(&rows, Some(2), -1), Some(2));
        assert_eq!(step(&rows, None, -1), Some(4));
    }

    #[test]
    fn type_ahead_extends_cycles_and_times_out() {
        let labels = ["Apple", "Banana", "  blueberry", "Cherry"];
        let mut type_ahead = TypeAhead::default();
        let now = Instant::now();
        assert_eq!(type_ahead.find("b", &labels, Some(0), now), Some(1));
        assert_eq!(type_ahead.find("l", &labels, Some(1), now), Some(2));
        // The same letter again moves on to the next match.
        let mut cycling = TypeAhead::default();
        assert_eq!(cycling.find("b", &labels, None, now), Some(1));
        assert_eq!(cycling.find("b", &labels, Some(1), now), Some(2));
        assert_eq!(cycling.find("b", &labels, Some(2), now), Some(1));
        // After a pause, typing starts a new search.
        let later = now + TypeAhead::TIMEOUT;
        assert_eq!(type_ahead.find("c", &labels, Some(2), later), Some(3));
        assert_eq!(type_ahead.find("x", &labels, Some(3), later), None);
    }
}
