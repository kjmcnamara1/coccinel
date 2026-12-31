/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A single line of editable text.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler, FocusHandle, Pixels, Point,
    ShapedLine, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point, px, rgb, rgba,
    size,
};

use super::keys::{Backspace, Copy, Cut, Delete, End, Home, Left, Paste, Right, SelectAll};
use super::theme::*;

pub(super) fn utf16_length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The byte offset of the character at a UTF-16 offset.
pub(super) fn byte_offset(text: &str, utf16_offset: usize) -> usize {
    let mut utf16_position = 0;
    text.char_indices()
        .find(|(_, character)| {
            let is_found = utf16_position >= utf16_offset;
            utf16_position += character.len_utf16();
            is_found
        })
        .map_or(text.len(), |(offset, _)| offset)
}

const MASK: char = '\u{2022}';

/// A single line of text. Its ranges are in bytes.
/// shortcut: the caret moves by code points, use grapheme clusters when this becomes a real text field.
pub(super) struct TextField {
    pub(super) focus: FocusHandle,
    pub(super) text: String,
    pub(super) placeholder: &'static str,
    /// Shows a bullet for each character, for passwords.
    pub(super) is_masked: bool,
    /// Fills its parent with no background, for fields inside bars.
    pub(super) is_bare: bool,
    pub(super) bg_color: Option<u32>,
    pub(super) text_color: Option<u32>,
    pub(super) muted_color: Option<u32>,
    pub(super) selection_color: Option<u32>,
    pub(super) caret_color: Option<u32>,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    /// The line as it was painted last, and where.
    layout: Option<(ShapedLine, Point<Pixels>)>,
}

impl TextField {
    /// The text starts out selected.
    pub(super) fn new(text: String, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            selection: 0..text.len(),
            text,
            placeholder: "Search, enter an address or run a command",
            is_masked: false,
            is_bare: false,
            bg_color: None,
            text_color: None,
            muted_color: None,
            selection_color: None,
            caret_color: None,
            marked: None,
            layout: None,
        }
    }

    /// Applies the active resolved theme colors (0xRRGGBBAA) to the field.
    pub(super) fn set_theme_colors(&mut self, theme: &crate::contract::ResolvedTheme) {
        self.bg_color = Some(theme.field_bg);
        self.text_color = Some(theme.text);
        self.muted_color = Some(theme.muted);
        self.selection_color = Some(theme.completion_selected_bg);
        self.caret_color = Some(theme.accent);
    }

    fn previous_offset(&self) -> usize {
        let before = &self.text[..self.selection.end];
        before.char_indices().next_back().map_or(0, |(offset, _)| offset)
    }

    fn next_offset(&self) -> usize {
        let offset = self.selection.end;
        let next = self.text[offset..].chars().next();
        offset + next.map_or(0, char::len_utf8)
    }

    fn select(&mut self, selection: Range<usize>, cx: &mut Context<Self>) {
        self.selection = selection;
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.select(offset..offset, cx);
    }

    /// Replaces the text and selects a byte range of it, unless an input method is composing.
    pub(super) fn set_text(&mut self, text: String, selection: Range<usize>, cx: &mut Context<Self>) {
        if self.marked.is_none() {
            self.text = text;
            self.select(selection, cx);
        }
    }

    pub(super) fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    /// Replaces the range, or else the marked text, or else the selection, and returns where the new text is.
    fn replace(&mut self, range_utf16: Option<Range<usize>>, text: &str, cx: &mut Context<Self>) -> Range<usize> {
        let text = text.replace('\n', " ");
        let marked = self.marked.take();
        let range = range_utf16
            .map(|range| byte_offset(&self.text, range.start)..byte_offset(&self.text, range.end))
            .or(marked)
            .unwrap_or(self.selection.clone());
        self.text.replace_range(range.clone(), &text);
        let end = range.start + text.len();
        self.move_to(end, cx);
        range.start..end
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selection.clone()].to_owned()));
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.selection.start = self.previous_offset();
        }
        self.replace(None, "", cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.selection.end = self.next_offset();
        }
        self.replace(None, "", cx);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.selection.is_empty() {
            self.previous_offset()
        } else {
            self.selection.start
        };
        self.move_to(offset, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.selection.is_empty() {
            self.next_offset()
        } else {
            self.selection.end
        };
        self.move_to(offset, cx);
    }

    /// Where an offset of the text is in the line that is painted.
    fn shown_offset(&self, offset: usize) -> usize {
        if self.is_masked {
            self.text[..offset].chars().count() * MASK.len_utf8()
        } else {
            offset
        }
    }

    /// The line to paint, and where it starts, so that the caret is inside the bounds.
    fn shape(&self, bounds: Bounds<Pixels>, window: &Window) -> (ShapedLine, Point<Pixels>) {
        let style = window.text_style();
        let text_rgba = self.text_color.map_or_else(|| rgb(TEXT).into(), |c| gpui::Hsla::from(rgba(c)));
        let muted_rgba = self.muted_color.map_or_else(|| rgb(MUTED).into(), |c| gpui::Hsla::from(rgba(c)));
        let run = |len: usize, color: gpui::Hsla, is_marked: bool| TextRun {
            len,
            font: style.font(),
            color,
            background_color: None,
            underline: is_marked.then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(color),
                wavy: false,
            }),
            strikethrough: None,
        };
        let (text, runs) = if self.text.is_empty() {
            let placeholder = self.placeholder;
            (placeholder.to_owned(), vec![run(placeholder.len(), muted_rgba, false)])
        } else {
            let marked = self.marked.clone().unwrap_or(0..0);
            let (start, end, len) = (
                self.shown_offset(marked.start),
                self.shown_offset(marked.end),
                self.shown_offset(self.text.len()),
            );
            let mut runs = vec![
                run(start, text_rgba, false),
                run(end - start, text_rgba, true),
                run(len - end, text_rgba, false),
            ];
            runs.retain(|run| run.len > 0);
            let text = if self.is_masked {
                MASK.to_string().repeat(self.text.chars().count())
            } else {
                self.text.clone()
            };
            (text, runs)
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(text.into(), font_size, &runs, None);
        let overflow = line.x_for_index(self.shown_offset(self.selection.end)) + px(2.0) - bounds.size.width;
        let origin = point(bounds.left() - overflow.max(px(0.0)), bounds.top());
        (line, origin)
    }
}

impl Render for TextField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = cx.entity();
        let field_bg = self.bg_color.map_or(rgba(FIELD), rgba);
        let selection_bg = self.selection_color.map_or_else(|| rgb(SELECTED_ROW).into(), rgba);
        let caret_bg = self.caret_color.map_or_else(|| rgb(TEXT).into(), rgba);
        div()
            .track_focus(&self.focus)
            .flex_none()
            .when(self.is_bare, |field| field.h_full())
            .when(!self.is_bare, |field| {
                field.h(px(28.0)).px(px(8.0)).rounded(px(4.0)).bg(field_bg)
            })
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(|field, _: &Home, _, cx| field.move_to(0, cx)))
            .on_action(cx.listener(|field, _: &End, _, cx| field.move_to(field.text.len(), cx)))
            .on_action(cx.listener(|field, _: &SelectAll, _, cx| field.select(0..field.text.len(), cx)))
            .on_action(cx.listener(|field, _: &Copy, _, cx| field.copy(cx)))
            .on_action(cx.listener(|field, _: &Cut, _, cx| {
                field.copy(cx);
                field.replace(None, "", cx);
            }))
            .on_action(cx.listener(|field, _: &Paste, _, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    field.replace(None, &text, cx);
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let (focus, selection, (line, origin)) = {
                            let field = field.read(cx);
                            (
                                field.focus.clone(),
                                field.shown_offset(field.selection.start)..field.shown_offset(field.selection.end),
                                field.shape(bounds, window),
                            )
                        };
                        window.handle_input(&focus, ElementInputHandler::new(bounds, field.clone()), cx);

                        let height = px(18.0);
                        let top = bounds.top() + (bounds.size.height - height) / 2.0;
                        let left = origin.x + line.x_for_index(selection.start);
                        let right = origin.x + line.x_for_index(selection.end);
                        if !selection.is_empty() {
                            let bounds = Bounds::new(point(left, top), size(right - left, height));
                            window.paint_quad(fill(bounds, selection_bg));
                        }
                        // A glyph that cannot be painted leaves a hole, which is all there is to do about it.
                        line.paint(origin, bounds.size.height, TextAlign::Left, None, window, cx)
                            .ok();
                        if selection.is_empty() && focus.is_focused(window) {
                            let bounds = Bounds::new(point(right, top), size(px(1.0), height));
                            window.paint_quad(fill(bounds, caret_bg));
                        }
                        field.update(cx, |field, _| field.layout = Some((line, origin)));
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = byte_offset(&self.text, range.start)..byte_offset(&self.text, range.end);
        *adjusted_range = Some(utf16_length(&self.text[..range.start])..utf16_length(&self.text[..range.end]));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: utf16_length(&self.text[..self.selection.start])..utf16_length(&self.text[..self.selection.end]),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.marked.as_ref()?;
        Some(utf16_length(&self.text[..marked.start])..utf16_length(&self.text[..marked.end]))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let marked = self.replace(range, text, cx);
        if let Some(selection) = selection {
            let offset = |utf16_offset| marked.start + byte_offset(&self.text[marked.clone()], utf16_offset);
            self.selection = offset(selection.start)..offset(selection.end);
        }
        self.marked = (!marked.is_empty()).then_some(marked);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, origin) = self.layout.as_ref()?;
        let left = origin.x + line.x_for_index(self.shown_offset(byte_offset(&self.text, range.start)));
        Some(Bounds::new(
            point(left, element_bounds.top()),
            size(px(1.0), element_bounds.size.height),
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
