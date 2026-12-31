/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A pane: a hole in the window for the page of a view, which shows through from the surface underneath.

use std::mem::replace;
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
use crate::hub::{Cursor, Hub, Opening, ViewEvent};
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
        .or_else(|| std::env::var("FRET_FPS").ok()?.parse().ok())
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
    pub(super) opening: Opening,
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
    pub(super) is_pinned: bool,
    pub(super) is_playing_audio: bool,
    /// shortcut: the UI only knows the mute state that it set, as the state of the view is not decoded that far;
    /// decode Hub::ViewState::page_mute_state once its earlier fields are.
    pub(super) is_muted: bool,
    pub(super) memory_bytes: Option<u64>,
    pub(super) workspace_id: u64,
    pub(super) group_id: Option<u64>,
    /// When the tab was last current, as a count of tab switches, for listing tabs by recent use.
    pub(super) last_used: u64,
    /// Set when this pane is an independent split view showing another tab's URL without adding a tab entry.
    pub(super) split_clone_of: Option<ViewId>,
    /// Original tab index saved while pinned, used when `tabs.pinned.retain_index` is enabled.
    pub(super) unpinned_index: Option<usize>,
    /// Whether this tab has been unloaded/discarded to free memory.
    pub(super) is_unloaded: bool,
    /// When this tab was last active, used by `tabs.auto_unload_minutes`.
    pub(super) last_active_at: Instant,
}

impl Shell {
    /// Opens a tab with a view of its own at `at`, which loads `opening` once it has a size.
    pub(super) fn create_tab(
        &mut self,
        opening: Opening,
        at: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> anyhow::Result<usize> {
        let compositor = self.compositor.as_ref().context("the window is closing")?;
        let surface = compositor.create_page()?;
        let (scale, fps) = (window.scale_factor().into(), frames_per_second(window, cx));
        let (view, state) = if self.is_private {
            self.hub.create_private_view(scale, fps)?
        } else {
            self.hub.create_view(scale, fps)?
        };
        Ok(self.insert_tab(view, state, surface, opening, at, cx))
    }

    /// Opens a tab at `at` for a view that the Hub made, which has its page already.
    pub(super) fn adopt_tab(
        &mut self,
        view: ViewId,
        state: ViewState,
        at: usize,
        cx: &Context<Self>,
    ) -> anyhow::Result<usize> {
        let surface = self
            .compositor
            .as_ref()
            .context("the window is closing")
            .and_then(|compositor| compositor.create_page());
        match surface {
            Ok(surface) => Ok(self.insert_tab(view, state, surface, Opening::Nothing, at, cx)),
            Err(error) => {
                self.hub.close_view(view);
                Err(error)
            }
        }
    }

    fn insert_tab(
        &mut self,
        view: ViewId,
        state: ViewState,
        surface: PageSurface,
        opening: Opening,
        at: usize,
        cx: &Context<Self>,
    ) -> usize {
        if self.uses_cpu_frames {
            self.hub.set_presents_from_cpu_memory(view, true);
        }
        // Only the tabs on the screen are visible to the page; sync_views() shows them.
        self.hub.set_visible(view, false);
        self.hub.set_current_tab(view, false);
        // A tab that opens behind the others takes the size of the current one, so that its page loads meanwhile.
        let viewport = self.panes.get(self.active).and_then(|pane| pane.viewport);
        let at = at.min(self.panes.len());
        if at <= self.active && !self.panes.is_empty() {
            self.active += 1;
        }
        self.grab = None;
        self.panes.insert(
            at,
            Pane {
                view,
                surface,
                state,
                focus: cx.focus_handle(),
                opening,
                viewport,
                origin: Point::default(),
                cursor: Cursor::Arrow,
                marked_text: String::new(),
                is_visible: false,
                is_focused: false,
                is_hovered: false,
                has_frame: false,
                presents_from_cpu_memory: self.uses_cpu_frames,
                trace: Trace::default(),
                is_pinned: false,
                is_playing_audio: false,
                is_muted: false,
                memory_bytes: None,
                workspace_id: self.riptide.active_workspace_id,
                group_id: None,
                last_used: 0,
                split_clone_of: None,
                unpinned_index: None,
                is_unloaded: false,
                last_active_at: Instant::now(),
            },
        );
        if let Some((size, scale)) = viewport {
            self.hub.set_viewport(view, size, scale.into());
            self.start_loading(at);
        }
        at
    }

    fn start_loading(&mut self, index: usize) {
        let pane = &mut self.panes[index];
        let view = pane.view;
        match replace(&mut pane.opening, Opening::Nothing) {
            Opening::Url(url) => self.load_url(view, &url),
            Opening::Navigation(navigation_id) => self.hub.load_held_navigation(view, &navigation_id),
            Opening::Nothing => {}
        }
    }

    /// Removes a hidden split clone pane without recording a closed tab.
    pub(super) fn discard_split_clone(&mut self, view: ViewId) {
        let Some(index) = self.pane_of(view) else {
            return;
        };
        if self.panes[index].split_clone_of.is_none() {
            return;
        }
        let pane = self.panes.remove(index);
        self.hub.close_view(pane.view);
        self.riptide.page_bridge.remove_view(pane.view);
        self.riptide.favicon_cache.remove(&pane.view);
        self.riptide.preview_cache.remove(&pane.view);
        self.riptide.pane_rects.remove(&pane.view);
        if index < self.active && self.active > 0 {
            self.active -= 1;
        } else if self.active >= self.panes.len() && !self.panes.is_empty() {
            self.active = self.panes.len() - 1;
        }
    }

    /// Takes the tab at `index` out of the window, and closes the window with its last tab. The page is not asked.
    pub(super) fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.panes.len() {
            return;
        }
        if index == self.active {
            self.finish_composition();
        }
        self.grab = None;
        let previous_root = self.riptide.split_root.clone();
        let pane = self.panes.remove(index);
        let was_clone = pane.split_clone_of.is_some();
        if let Opening::Navigation(navigation_id) = &pane.opening {
            self.hub.release_held_navigation(navigation_id);
        }
        self.hub.close_view(pane.view);
        self.riptide.page_bridge.remove_view(pane.view);
        self.riptide.favicon_cache.remove(&pane.view);
        self.riptide.preview_cache.remove(&pane.view);
        self.riptide.pane_rects.remove(&pane.view);
        for history in self.riptide.split_mru.values_mut() {
            history.retain(|&v| v != pane.view);
        }
        self.prune_empty_tab_groups();
        if !was_clone {
            let undo_stack_size = self.riptide.app.borrow().config.get_int("tabs.undo_stack_size");
            self.tabs.did_close(&pane, undo_stack_size);
            let mut closed_fields = std::collections::BTreeMap::new();
            closed_fields.insert("url".to_owned(), pane.state.url.clone());
            self.emit_lua_event(crate::contract::LuaEvent::TabClosed, closed_fields, window, cx);
        }
        if self.panes.is_empty() {
            self.riptide.split_root = None;
            self.close_window(window, cx);
            return;
        }
        // Keep every workspace populated with at least one tab when its last tab is removed.
        if !was_clone {
            let ws_id = pane.workspace_id;
            let has_real_tab = self
                .panes
                .iter()
                .any(|p| p.workspace_id == ws_id && p.split_clone_of.is_none());
            if !has_real_tab {
                let last_close = self.riptide.app.borrow().config.get_str("tabs.last_close").to_owned();
                if last_close == "close" && self.riptide.workspaces.len() > 1 {
                    if let Some(pos) = self.riptide.workspaces.iter().position(|w| w.id == ws_id) {
                        self.riptide.workspaces.remove(pos);
                        let next_ws = self.riptide.workspaces[pos.saturating_sub(1)].id;
                        if self.riptide.active_workspace_id == ws_id {
                            self.riptide.active_workspace_id = next_ws;
                        }
                    }
                } else {
                    let url = if last_close == "startpage" || last_close == "default-page" {
                        let page = self.riptide.app.borrow().config.default_page().to_owned();
                        if page.is_empty() {
                            BLANK_PAGE.to_owned()
                        } else {
                            page
                        }
                    } else {
                        BLANK_PAGE.to_owned()
                    };
                    if let Ok(new_idx) = self.create_tab(Opening::Url(url), index.min(self.panes.len()), window, cx) {
                        self.panes[new_idx].workspace_id = ws_id;
                        if index == self.active {
                            self.active = new_idx;
                        }
                    }
                }
            }
        }

        let was_active = index == self.active;
        // Keep the split open when closing a tab inside a multi-pane split by focusing the MRU tab for that slot.
        if let Some(mut root) = previous_root
            && super::chrome::leaf_count(&root) > 1
            && let Some(slot) = super::chrome::all_views(&root).iter().position(|&v| v == pane.view)
        {
            let shown_elsewhere: Vec<ViewId> = super::chrome::all_views(&root)
                .into_iter()
                .filter(|&v| v != pane.view)
                .collect();
            let live_unshown = |v: ViewId| {
                !shown_elsewhere.contains(&v)
                    && self.panes.iter().any(|p| p.view == v && p.split_clone_of.is_none())
            };
            let replacement = self
                .riptide
                .split_mru
                .get(&slot)
                .and_then(|history| history.iter().rev().copied().find(|&v| live_unshown(v)))
                .or_else(|| {
                    self.panes
                        .iter()
                        .filter(|p| p.split_clone_of.is_none() && !shown_elsewhere.contains(&p.view))
                        .max_by_key(|p| p.last_used)
                        .map(|p| p.view)
                })
                .or_else(|| {
                    self.panes
                        .iter()
                        .filter(|p| !shown_elsewhere.contains(&p.view))
                        .max_by_key(|p| p.last_used)
                        .map(|p| p.view)
                });
            if let Some(rep_view) = replacement {
                super::chrome::replace_view(&mut root, pane.view, rep_view);
                self.riptide.split_root = Some(root);
                self.is_split = true;
                if self.tabs.split.contains(&pane.view) {
                    let s = usize::from(self.tabs.split[1] == pane.view);
                    self.tabs.split[s] = rep_view;
                }
                if was_active {
                    self.active = self.pane_of(rep_view).unwrap_or(0);
                } else if index < self.active {
                    self.active -= 1;
                }
                self.focus_pane(self.active, window, cx);
                return;
            }
        }

        self.riptide.split_root = self
            .riptide
            .split_root
            .take()
            .and_then(|root| super::chrome::close_pane(root, pane.view));
        if was_active {
            // tabs.select_on_remove: "next" takes the tab that moves into the closed one's place.
            let choice = self
                .riptide
                .app
                .borrow()
                .config
                .get_str("tabs.select_on_remove")
                .to_owned();
            self.active = match choice.as_str() {
                "prev" => index.saturating_sub(1),
                "last-used" => (0..self.panes.len())
                    .filter(|&i| self.panes[i].split_clone_of.is_none())
                    .max_by_key(|&i| self.panes[i].last_used)
                    .unwrap_or(0),
                _ => (index..self.panes.len())
                    .find(|&i| self.panes[i].split_clone_of.is_none())
                    .or_else(|| (0..self.panes.len()).rev().find(|&i| self.panes[i].split_clone_of.is_none()))
                    .unwrap_or_else(|| index.min(self.panes.len() - 1)),
            };
        } else if index < self.active {
            self.active -= 1;
        }
        if self.is_split && self.tabs.split.contains(&pane.view) {
            let other = self.tabs.split.into_iter().find(|view| *view != pane.view);
            let other = other.and_then(|view| self.pane_of(view));
            match other {
                Some(other) if was_active && other != self.active => {
                    let slot = usize::from(self.tabs.split[1] == pane.view);
                    self.tabs.split[slot] = self.panes[self.active].view;
                }
                Some(other) => {
                    self.is_split = false;
                    self.active = other;
                }
                None => self.is_split = false,
            }
        }
        self.focus_pane(self.active, window, cx);
    }

    /// Moves the tab of `view` to `to`, where the tab at `to` was.
    pub(super) fn move_tab(&mut self, view: ViewId, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.pane_of(view) else {
            return;
        };
        let active = self.panes[self.active].view;
        self.grab = None;
        let pane = self.panes.remove(from);
        self.panes.insert(to.min(self.panes.len()), pane);
        self.active = self.pane_of(active).unwrap_or(0);
        cx.notify();
    }

    /// Makes the tab at `index` current, in the pane that has the focus.
    pub(super) fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(index).map(|pane| pane.view) else {
            return;
        };
        if self.is_split && !self.tabs.split.contains(&view) {
            let active = self.panes[self.active].view;
            let slot = usize::from(self.tabs.split[1] == active);
            self.tabs.split[slot] = view;
        }
        let mode_on_change = self
            .riptide
            .app
            .borrow()
            .config
            .get_str("tabs.mode_on_change")
            .to_owned();
        if mode_on_change == "normal" && self.riptide.modal.mode() != crate::contract::Mode::Normal {
            let _ = self.riptide.modal.leave_mode();
        }
        self.focus_pane(index, window, cx);
        self.mark_tab_switching();
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("index".to_owned(), index.to_string());
        self.emit_lua_event(crate::contract::LuaEvent::TabSelected, fields, window, cx);
    }

    /// The tabs in the left and the right pane, while the window is split.
    pub(super) fn split_panes(&self) -> Option<[usize; 2]> {
        if !self.is_split {
            return None;
        }
        Some([self.pane_of(self.tabs.split[0])?, self.pane_of(self.tabs.split[1])?])
    }

    /// Tells the Hub which views are on the screen and which one has the keyboard. A view without a size waits for
    /// place_pane().
    pub(super) fn sync_views(&mut self, window: &Window) {
        let has_keyboard = window.is_window_active()
            && self.palette.is_none()
            && !self.omnibox_has_keyboard()
            && !self.overlay_has_keyboard()
            && !self.riptide.tab_bar_focus.active;
        let split_views = super::chrome::all_views(&self.ensure_split_sync());
        for (index, pane) in self.panes.iter_mut().enumerate() {
            if pane.viewport.is_none() {
                continue;
            }
            let is_active = index == self.active;
            let is_visible = is_active || split_views.contains(&pane.view);
            if replace(&mut pane.is_visible, is_visible) != is_visible {
                pane.surface.set_visible(is_visible);
                self.hub.set_visible(pane.view, is_visible);
                self.hub.set_current_tab(pane.view, is_visible);
            }
            let is_focused = is_active && has_keyboard;
            if replace(&mut pane.is_focused, is_focused) != is_focused {
                self.hub.set_focused(pane.view, is_focused);
            }
            if is_active && window.is_window_active() {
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
        let view_id = pane.view;
        pane.surface
            .set_placement(x as i32, y as i32, width as i32, height as i32, scale.into());
        self.riptide.pane_rects.insert(
            view_id,
            super::chrome::LayoutRect::new(x as i32, y as i32, width as i32, height as i32),
        );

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
            self.sync_views(window);
            self.start_loading(index);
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
                let mut state = *state;
                state.url = self.shown_url(&state.url);
                let pane = &mut self.panes[index];
                let mut previous = replace(&mut pane.state, state);
                let ime_changed = previous.input_method.is_enabled != pane.state.input_method.is_enabled;
                let ime_enabled = pane.state.input_method.is_enabled;
                let url = pane.state.url.clone();
                if previous.input_method != pane.state.input_method {
                    // This also runs a frame, which is when GPUI asks whether the input method is wanted.
                    window.invalidate_character_coordinates();
                    previous.input_method = pane.state.input_method.clone();
                }
                let state_changed = previous != pane.state;
                let host = crate::page_bridge::settings_sync::canonicalize_host;
                if host(&previous.url) != host(&url) {
                    // Per-site settings reach the engine by host.
                    self.sync_engine_settings();
                }
                self.check_import(index);
                if ime_changed && index == self.active {
                    let (auto_enter, auto_leave) = {
                        let app = self.riptide.app.borrow();
                        (
                            crate::contract::ConfigAccess::get_for_url(
                                &app.config,
                                "input.insert_mode.auto_enter",
                                &url,
                            )
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                            crate::contract::ConfigAccess::get_for_url(
                                &app.config,
                                "input.insert_mode.auto_leave",
                                &url,
                            )
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                        )
                    };
                    let mode = self.riptide.modal.mode();
                    if ime_enabled && auto_enter && mode == crate::contract::Mode::Normal {
                        let _ = self.riptide.modal.enter_mode(crate::contract::Mode::Insert);
                        self.sync_views(window);
                    } else if !ime_enabled && auto_leave && mode == crate::contract::Mode::Insert {
                        let _ = self.riptide.modal.leave_mode();
                        self.sync_views(window);
                    }
                }
                if state_changed || ime_changed {
                    cx.notify();
                }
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

    pub(super) fn capture_tab_preview(&self, view: ViewId, cx: &mut Context<Self>) {
        let wants_preview = {
            let cfg = &self.riptide.app.borrow().config;
            cfg.get_bool("tabs.tooltips") && cfg.get_bool("tabs.tooltips.show_preview")
        };
        if !wants_preview {
            return;
        }
        let hub = self.hub.clone();
        cx.spawn(async move |shell, cx| {
            let bitmap = cx
                .background_spawn(async move { hub.take_frame_snapshot(view, 320).ok().flatten() })
                .await;
            if let Some(bitmap) = bitmap
                && let Some(image) = super::chrome::convert_favicon_to_render_image(&bitmap)
            {
                let _ = shell.update(cx, |shell, cx| {
                    if shell.pane_of(view).is_some() {
                        shell.riptide.preview_cache.insert(view, image);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn focus_pane(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index != self.active {
            self.finish_composition();
            let prev_view = if let Some(previous) = self.panes.get_mut(self.active) {
                previous.last_used = self.tab_switches;
                Some(previous.view)
            } else {
                None
            };
            if let Some(view) = prev_view {
                self.capture_tab_preview(view, cx);
            }
            self.tab_switches += 1;
            self.active = index;
        }
        if let Some(pane) = self.panes.get(index)
            && pane.split_clone_of.is_none()
            && let Some(root) = self.riptide.split_root.as_ref()
            && let Some(slot) = super::chrome::all_views(root).iter().position(|&v| v == pane.view)
        {
            let history = self.riptide.split_mru.entry(slot).or_default();
            history.retain(|&v| v != pane.view);
            history.push(pane.view);
        }
        if let Some(pane) = self.panes.get_mut(index) {
            pane.last_active_at = Instant::now();
            if pane.is_unloaded {
                pane.is_unloaded = false;
                let view = pane.view;
                self.hub.reload(view);
            }
        }
        if self.palette.is_none()
            && !self.riptide.tab_bar_focus.active
            && let Some(pane) = self.panes.get(index)
        {
            let focus = self.dialog_focus(pane.view, cx).unwrap_or_else(|| pane.focus.clone());
            window.focus(&focus, cx);
        }
        self.sync_views(window);
        cx.notify();
    }

    pub(super) fn focus_other_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panes) = self.split_panes() {
            let other = if panes[0] == self.active { panes[1] } else { panes[0] };
            self.focus_pane(other, window, cx);
        }
    }

    /// Shows a second tab beside the current one: the one it showed last, else the next tab, else a new tab with
    /// the same page.
    pub(super) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grab = None;
        self.buttons = 0;
        if self.is_split {
            self.is_split = false;
            self.focus_pane(self.active, window, cx);
            return;
        }
        let active = self.panes[self.active].view;
        let previous = self.tabs.split.into_iter().find(|view| *view != active);
        let other = match previous.and_then(|view| self.pane_of(view)) {
            Some(other) => other,
            None if self.panes.len() > 1 => (self.active + 1) % self.panes.len(),
            None => {
                let url = match self.panes[self.active].state.url.as_str() {
                    "" => BLANK_PAGE.to_owned(),
                    url => url.to_owned(),
                };
                match self.create_tab(Opening::Url(url), self.active + 1, window, cx) {
                    Ok(other) => other,
                    Err(error) => {
                        eprintln!("Could not split the window: {error:#}");
                        return;
                    }
                }
            }
        };
        self.tabs.split = [active, self.panes[other].view];
        self.is_split = true;
        self.focus_pane(other, window, cx);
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
