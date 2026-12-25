/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A pane: a hole in the window for the page of a view, which shows through from the surface underneath.

use std::mem::{replace, take};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, Context, Div, ElementInputHandler, FocusHandle, HitboxBehavior, KeyDownEvent, KeyUpEvent,
    Pixels, Point, Window, canvas, div, outline, point, px, rgb,
};

use super::interaction::cursor_style;
use super::page_input::listen_to_mouse;
use super::theme::{ACCENT, PAGE};
use super::{BLANK_PAGE, Shell};
use crate::hub::{Cursor, Hub, ViewEvent};
use crate::page_surface::PageSurface;
use crate::types::{FrameEvent, Size, ViewId, ViewState};

/// Before the window is on an output, this is the rate of the fastest display.
pub(super) fn frames_per_second(window: &Window, cx: &App) -> f64 {
    window
        .refresh_interval(cx)
        .or_else(|| {
            cx.displays()
                .iter()
                .filter_map(|display| display.refresh_interval())
                .min()
        })
        .map(|interval| 1.0 / interval.as_secs_f64())
        .or_else(|| std::env::var("COCCINEL_FPS").ok()?.parse().ok())
        .unwrap_or(60.0)
}

#[derive(Default)]
pub(super) struct Trace {
    last_present: Option<Instant>,
    frames: u32,
    total_gap: Duration,
    longest_gap: Duration,
}

impl Trace {
    pub(super) fn did_present(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last_present.replace(now) {
            let gap = now - last;
            self.total_gap += gap;
            self.longest_gap = self.longest_gap.max(gap);
        }
        self.frames += 1;
    }

    pub(super) fn print_and_reset(&mut self, pane: usize) {
        eprintln!(
            "pane {pane}: {} frames, gap max {:.1} ms, mean {:.1} ms",
            self.frames,
            self.longest_gap.as_secs_f64() * 1000.0,
            self.total_gap.as_secs_f64() * 1000.0 / f64::from(self.frames.max(1)),
        );
        *self = Self {
            last_present: self.last_present,
            ..Default::default()
        };
    }
}

pub(super) struct Pane {
    pub(super) view: ViewId,
    pub(super) surface: PageSurface,
    pub(super) state: ViewState,
    pub(super) focus: FocusHandle,
    /// Loaded once the view knows its size.
    pub(super) first_url: String,
    /// The size and the scale that the view was given last.
    pub(super) viewport: Option<(Size, f32)>,
    pub(super) origin: Point<Pixels>,
    pub(super) cursor: Cursor,
    /// The text that an input method or a dead key is composing in the page.
    pub(super) marked_text: String,
    pub(super) is_visible: bool,
    pub(super) is_focused: bool,
    pub(super) is_hovered: bool,
    pub(super) has_frame: bool,
    pub(super) presents_from_cpu_memory: bool,
    pub(super) trace: Trace,
}

impl Shell {
    pub(super) fn add_pane(&mut self, url: String, window: &Window, cx: &Context<Self>) -> anyhow::Result<()> {
        let compositor = self.compositor.as_ref().context("the window is closing")?;
        let surface = compositor.create_page()?;
        let (view, state) = self
            .hub
            .create_view(window.scale_factor().into(), frames_per_second(window, cx))?;
        if self.uses_cpu_frames {
            self.hub.set_presents_from_cpu_memory(view, true);
        }
        self.panes.push(Pane {
            view,
            surface,
            state,
            focus: cx.focus_handle(),
            first_url: url,
            viewport: None,
            origin: Point::default(),
            cursor: Cursor::Arrow,
            marked_text: String::new(),
            is_visible: false,
            is_focused: false,
            is_hovered: false,
            has_frame: false,
            presents_from_cpu_memory: self.uses_cpu_frames,
            trace: Trace::default(),
        });
        Ok(())
    }

    /// Tells the Hub which views are on the screen and which one has the keyboard. A view without a size waits for
    /// place_pane().
    pub(super) fn sync_views(&mut self, window: &Window) {
        let has_keyboard = window.is_window_active() && self.palette.is_none();
        for (index, pane) in self.panes.iter_mut().enumerate() {
            if pane.viewport.is_none() {
                continue;
            }
            let is_active = index == self.active;
            let is_visible = is_active || self.is_split;
            if replace(&mut pane.is_visible, is_visible) != is_visible {
                pane.surface.set_visible(is_visible);
                self.hub.set_visible(pane.view, is_visible);
                self.hub.set_current_tab(pane.view, is_visible);
            }
            let is_focused = is_active && has_keyboard;
            if replace(&mut pane.is_focused, is_focused) != is_focused {
                self.hub.set_focused(pane.view, is_focused);
            }
            if is_active {
                self.hub.set_active_view(Some(pane.view));
            }
        }
    }

    pub(super) fn place_pane(&mut self, index: usize, bounds: Bounds<Pixels>, window: &Window) {
        let Some(pane) = self.panes.get_mut(index) else {
            return;
        };
        let scale = window.scale_factor();
        let [x, y, width, height] = [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height]
            .map(|length| length.as_f32().round());
        if width < 1.0 || height < 1.0 {
            return;
        }
        pane.origin = point(px(x), px(y));
        pane.surface
            .set_placement(x as i32, y as i32, width as i32, height as i32, scale.into());

        let size = Size {
            width: (width * scale).round() as i32,
            height: (height * scale).round() as i32,
        };
        let previous = pane.viewport.replace((size, scale));
        self.check_import(index);
        let pane = &mut self.panes[index];
        if previous == pane.viewport {
            return;
        }
        self.hub.set_viewport(pane.view, size, scale.into());
        if previous.is_none() {
            let (view, url) = (pane.view, take(&mut pane.first_url));
            self.sync_views(window);
            self.hub.load(view, &url);
            if !self.did_start && self.panes.iter().all(|pane| pane.viewport.is_some()) {
                self.did_start = true;
                self.hub.did_start();
            }
        }
    }

    pub(super) fn pane_of(&self, view: ViewId) -> Option<usize> {
        self.panes.iter().position(|pane| pane.view == view)
    }

    pub(super) fn handle_frame(&mut self, view: ViewId, frame: FrameEvent, cx: &mut Context<Self>) {
        let Some(index) = self.pane_of(view) else {
            return;
        };
        let pane = &mut self.panes[index];
        // A frame does not touch the chrome: the page has a surface of its own.
        if matches!(frame, FrameEvent::Present { .. }) {
            pane.trace.did_present();
            if !replace(&mut pane.has_frame, true) {
                cx.notify();
            }
        }
        pane.surface.handle(frame);
        self.check_import(index);
    }

    pub(super) fn handle_view_event(&mut self, event: ViewEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ViewEvent::State(view, state) => {
                let Some(index) = self.pane_of(view) else {
                    return;
                };
                let pane = &mut self.panes[index];
                let mut previous = replace(&mut pane.state, *state);
                if previous.input_method != pane.state.input_method {
                    // This also runs a frame, which is when GPUI asks whether the input method is wanted.
                    window.invalidate_character_coordinates();
                    previous.input_method = pane.state.input_method.clone();
                }
                if previous != pane.state {
                    cx.notify();
                }
                self.check_import(index);
            }
        }
    }

    /// The desktop's compositor answers some time after a frame was handled, so this also runs when a pane is painted.
    pub(super) fn check_import(&mut self, index: usize) {
        let pane = &mut self.panes[index];
        if !pane.presents_from_cpu_memory && pane.surface.import_failed() {
            pane.presents_from_cpu_memory = true;
            self.hub.set_presents_from_cpu_memory(pane.view, true);
        }
    }

    // Commands

    pub(super) fn focus_pane(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index != self.active {
            self.finish_composition();
            self.active = index;
        }
        if self.palette.is_none()
            && let Some(pane) = self.panes.get(index)
        {
            let focus = self.dialog_focus(pane.view, cx).unwrap_or_else(|| pane.focus.clone());
            window.focus(&focus, cx);
        }
        self.sync_views(window);
        cx.notify();
    }

    pub(super) fn focus_other_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_split {
            self.focus_pane(1 - self.active, window, cx);
        }
    }

    pub(super) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grab = None;
        self.buttons = 0;
        if self.is_split {
            self.is_split = false;
            self.focus_pane(self.active, window, cx);
            return;
        }
        if let [pane] = self.panes.as_slice() {
            let url = match pane.state.url.as_str() {
                "" => BLANK_PAGE.to_owned(),
                url => url.to_owned(),
            };
            if let Err(error) = self.add_pane(url, window, cx) {
                eprintln!("Could not split the window: {error:#}");
                return;
            }
        }
        self.is_split = self.panes.len() == 2;
        self.focus_other_pane(window, cx);
    }

    pub(super) fn with_active_view(&self, run: impl FnOnce(&Hub, ViewId)) {
        if let Some(pane) = self.panes.get(self.active) {
            run(&self.hub, pane.view);
        }
    }

    pub(super) fn go_back(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.with_active_view(Hub::go_back);
    }

    pub(super) fn go_forward(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.with_active_view(Hub::go_forward);
    }

    pub(super) fn reload(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.with_active_view(Hub::reload);
    }

    pub(super) fn render_pane(&self, index: usize, cx: &Context<Self>) -> Div {
        let pane = &self.panes[index];
        let shell = cx.entity();
        let focus = pane.focus.clone();
        let cursor = cursor_style(pane.cursor);
        let is_outlined = self.is_split && index == self.active;
        div()
            .h_full()
            .when(!pane.has_frame, |hole| hole.bg(rgb(PAGE)))
            .track_focus(&pane.focus)
            .on_key_down(
                cx.listener(move |shell, event: &KeyDownEvent, window, cx| shell.key_down(index, event, window, cx)),
            )
            .on_key_up(cx.listener(move |shell, event: &KeyUpEvent, window, cx| shell.key_up(index, event, window, cx)))
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        shell.update(cx, |shell, _| shell.place_pane(index, bounds, window));
                        window.set_cursor_style(cursor, &hitbox);
                        window.handle_input(&focus, ElementInputHandler::new(bounds, shell.clone()), cx);
                        listen_to_mouse(&shell, index, &hitbox, window);
                        if is_outlined {
                            window.paint_quad(outline(bounds, rgb(ACCENT), BorderStyle::Solid));
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}
