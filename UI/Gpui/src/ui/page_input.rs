/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the pointer, the keyboard and input methods do to the page in a pane.

use std::mem::{replace, take};
use std::ops::Range;

use gpui::{
    Bounds, Context, DispatchPhase, Entity, EntityInputHandler, Hitbox, KeyDownEvent, KeyUpEvent, Modifiers,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, UTF16Selection, Window,
    point, px, size,
};

use super::Shell;
use super::text_field::utf16_length;
use crate::input;
use crate::types::{MouseEvent, MouseEventType};

impl Shell {
    pub(super) fn send_mouse(
        &self,
        index: usize,
        position: Point<Pixels>,
        window: &Window,
        event_at: impl FnOnce((i32, i32)) -> MouseEvent,
    ) {
        let pane = &self.panes[index];
        let position = input::position_in_pane(position, pane.origin, window.scale_factor());
        self.hub.mouse_event(pane.view, &event_at(position));
    }

    pub(super) fn mouse_down(
        &mut self,
        index: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.riptide.tab_bar_focus.active {
            self.leave_tab_bar_focus(false, window, cx);
        }
        let index = *self.grab.get_or_insert(index);
        if index != self.active {
            self.focus_pane(index, window, cx);
        }
        let button = input::button_bit(event.button);
        self.buttons |= button;
        let (buttons, modifiers, clicks) = (self.buttons, &event.modifiers, event.click_count);
        self.send_mouse(index, event.position, window, |position| {
            input::mouse_event(MouseEventType::Down, position, button, buttons, modifiers, clicks)
        });
    }

    pub(super) fn mouse_up(&mut self, index: usize, event: &MouseUpEvent, window: &Window) {
        let button = input::button_bit(event.button);
        if self.grab != Some(index) || self.buttons & button == 0 {
            return;
        }
        self.buttons &= !button;
        if self.buttons == 0 {
            self.grab = None;
        }
        let (buttons, modifiers, clicks) = (self.buttons, &event.modifiers, event.click_count);
        self.send_mouse(index, event.position, window, |position| {
            input::mouse_event(MouseEventType::Up, position, button, buttons, modifiers, clicks)
        });
    }

    /// Moves the pointer in the pane, or out of it if it was there.
    pub(super) fn mouse_move(
        &mut self,
        index: usize,
        is_in_pane: bool,
        position: Point<Pixels>,
        modifiers: &Modifiers,
        window: &Window,
    ) {
        let was_in_pane = replace(&mut self.panes[index].is_hovered, is_in_pane);
        let kind = match (is_in_pane, was_in_pane) {
            (true, _) => MouseEventType::Move,
            (false, true) => MouseEventType::Leave,
            (false, false) => return,
        };
        self.send_mouse(index, position, window, |position| {
            input::mouse_event(kind, position, input::BUTTON_NONE, self.buttons, modifiers, 0)
        });
    }

    pub(super) fn scroll(&self, index: usize, event: &ScrollEvent, window: &Window) {
        self.send_mouse(index, event.position, window, |position| {
            input::wheel_event(event.delta, position, self.buttons, &event.modifiers)
        });
    }

    /// Text reaches the page once because every key press stops here: GPUI types the text of the key presses nobody
    /// stops into the input handler, which is left with what input methods and dead keys commit and compose. A commit
    /// of one byte comes as a made-up key press instead, and is typed as one, unless it ends a composition.
    pub(super) fn key_down(&mut self, index: usize, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let view = {
            let pane = &mut self.panes[index];
            let text = event.keystroke.key_char.as_deref();
            // While composing, a key press without text is part of the composition. One with text is its result, which the
            // engine puts in place of the marked text only when it is committed. A key event also holds just one character.
            if !pane.marked_text.is_empty() || text.is_some_and(|text| text.chars().nth(1).is_some()) {
                if let Some(text) = text {
                    pane.marked_text.clear();
                    self.hub.commit_text(pane.view, text);
                }
                return;
            }
            pane.view
        };
        if !self.handle_modal_key_down(index, event, window, cx) {
            return;
        }
        let is_shift_held = window.modifiers().shift;
        if let Some(event) = input::key_event(&event.keystroke, is_shift_held, true, event.is_held) {
            self.hub.key_event(view, &event);
        }
    }

    pub(super) fn key_up(&mut self, index: usize, event: &KeyUpEvent, window: &Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !self.should_forward_key_up(event) {
            return;
        }
        if let Some(event) = input::key_event(&event.keystroke, window.modifiers().shift, false, false) {
            self.hub.key_event(self.panes[index].view, &event);
        }
    }

    /// Keeps the text that is being composed in the active pane.
    pub(super) fn finish_composition(&mut self) {
        if let Some(pane) = self.panes.get_mut(self.active)
            && !pane.marked_text.is_empty()
        {
            self.hub.commit_text(pane.view, &take(&mut pane.marked_text));
        }
    }
}

pub(super) fn listen_to_mouse(shell: &Entity<Shell>, index: usize, hitbox: &Hitbox, window: &mut Window) {
    window.on_mouse_event({
        let (shell, hitbox) = (shell.clone(), hitbox.clone());
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                shell.update(cx, |shell, cx| shell.mouse_down(index, event, window, cx));
            }
        }
    });
    window.on_mouse_event({
        let shell = shell.clone();
        move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                shell.update(cx, |shell, _| shell.mouse_up(index, event, window));
            }
        }
    });
    window.on_mouse_event({
        let (shell, hitbox) = (shell.clone(), hitbox.clone());
        move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let is_over_pane = hitbox.is_hovered(window);
                shell.update(cx, |shell, cx| {
                    let is_in_pane = shell.grab.map_or(is_over_pane, |grab| grab == index);
                    shell.mouse_move(index, is_in_pane, event.position, &event.modifiers, window);
                    shell.update_tab_bar_hover(event.position, window, cx);
                });
            }
        }
    });
    window.on_mouse_event({
        let shell = shell.clone();
        move |event: &MouseExitEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                shell.update(cx, |shell, _| {
                    shell.grab = None;
                    shell.buttons = 0;
                    shell.mouse_move(index, false, event.position, &event.modifiers, window);
                });
            }
        }
    });
    window.on_mouse_event({
        let (shell, hitbox) = (shell.clone(), hitbox.clone());
        move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                shell.update(cx, |shell, _| shell.scroll(index, event, window));
            }
        }
    });
}

/// What input methods and dead keys do to the page in the active pane. The page keeps its own text, so the ranges that
/// GPUI asks about only ever cover the marked text.
impl EntityInputHandler for Shell {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked_text = &self.panes.get(self.active)?.marked_text;
        (!marked_text.is_empty()).then(|| 0..utf16_length(marked_text))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.finish_composition();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, _: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(self.active) else {
            return;
        };
        let was_composing = !take(&mut pane.marked_text).is_empty();
        if !text.is_empty() {
            self.hub.commit_text(pane.view, text);
        } else if was_composing {
            self.hub.set_marked_text(pane.view, "");
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            self.replace_text_in_range(range, text, window, cx);
        } else if let Some(pane) = self.panes.get_mut(self.active) {
            pane.marked_text = text.to_owned();
            self.hub.set_marked_text(pane.view, text);
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let caret = self.panes.get(self.active)?.state.input_method.caret_rect?;
        let to_logical = |length: i32| px(length as f32 / window.scale_factor());
        Some(Bounds::new(
            element_bounds.origin + point(to_logical(caret.x), to_logical(caret.y)),
            size(
                to_logical(caret.width).max(px(1.0)),
                to_logical(caret.height).max(px(1.0)),
            ),
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.panes
            .get(self.active)
            .is_some_and(|pane| pane.state.input_method.is_enabled)
    }
}
