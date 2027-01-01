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
    pub(super) is_picture_in_picture: bool,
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
                is_picture_in_picture: false,
                memory_bytes: None,
                workspace_id: self.fret.active_workspace_id,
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

    /// Reloads the tab at `index`, or starts its deferred initial load if it was lazily restored.
    pub(super) fn reload_or_load_tab(&mut self, index: usize) {
        let Some(pane) = self.panes.get_mut(index) else {
            return;
        };
        let view = pane.view;
        let has_pending_opening = !matches!(pane.opening, Opening::Nothing);
        pane.is_unloaded = false;
        if has_pending_opening {
            if index != self.active
                && pane.viewport.is_none()
                && let Some((size, scale)) = self.panes.get(self.active).and_then(|p| p.viewport)
            {
                let pane = &mut self.panes[index];
                pane.viewport = Some((size, scale));
                self.hub.set_viewport(view, size, scale.into());
            }
            if self.panes[index].viewport.is_some() {
                self.start_loading(index);
            }
        } else {
            self.hub.reload(view);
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
        self.fret.page_bridge.remove_view(pane.view);
        self.fret.favicon_cache.remove(&pane.view);
        self.fret.preview_cache.remove(&pane.view);
        self.fret.pane_rects.remove(&pane.view);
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
        let previous_root = self.fret.split_root.clone();
        let pane = self.panes.remove(index);
        let was_clone = pane.split_clone_of.is_some();
        if let Opening::Navigation(navigation_id) = &pane.opening {
            self.hub.release_held_navigation(navigation_id);
        }
        self.hub.close_view(pane.view);
        self.fret.page_bridge.remove_view(pane.view);
        self.fret.favicon_cache.remove(&pane.view);
        self.fret.preview_cache.remove(&pane.view);
        self.fret.pane_rects.remove(&pane.view);
        for history in self.fret.split_mru.values_mut() {
            history.retain(|&v| v != pane.view);
        }
        self.prune_empty_tab_groups();
        if !was_clone {
            let undo_stack_size = self.fret.app.borrow().config.get_int("tabs.undo_stack_size");
            self.tabs.did_close(&pane, undo_stack_size);
            let mut closed_fields = std::collections::BTreeMap::new();
            closed_fields.insert("url".to_owned(), pane.state.url.clone());
            self.emit_lua_event(crate::contract::LuaEvent::TabClosed, closed_fields, window, cx);
        }
        if self.panes.is_empty() {
            self.fret.split_root = None;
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
                let last_close = self.fret.app.borrow().config.get_str("tabs.last_close").to_owned();
                if last_close == "close" && self.fret.workspaces.len() > 1 {
                    if let Some(pos) = self.fret.workspaces.iter().position(|w| w.id == ws_id) {
                        self.fret.workspaces.remove(pos);
                        let next_ws = self.fret.workspaces[pos.saturating_sub(1)].id;
                        if self.fret.active_workspace_id == ws_id {
                            self.fret.active_workspace_id = next_ws;
                        }
                    }
                } else {
                    let url = if last_close == "startpage" || last_close == "default-page" {
                        let page = self.fret.app.borrow().config.default_page().to_owned();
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
                .fret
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
                self.fret.split_root = Some(root);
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

        self.fret.split_root = self
            .fret
            .split_root
            .take()
            .and_then(|root| super::chrome::close_pane(root, pane.view));
        if was_active {
            // tabs.select_on_remove: "next" takes the tab that moves into the closed one's place.
            let choice = self
                .fret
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

    /// Moves the tab of `view` to `to`, where the tab at `to` was, joining an expanded target group.
    pub(super) fn move_tab(&mut self, view: ViewId, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.pane_of(view) else {
            return;
        };
        let active = self.panes[self.active].view;
        self.grab = None;
        let moving = TabSlot {
            workspace_id: self.panes[from].workspace_id,
            is_pinned: self.panes[from].is_pinned,
            is_split_clone: self.panes[from].split_clone_of.is_some(),
            group_id: self.panes[from].group_id,
        };
        let target = self.panes.get(to).map(|pane| TabSlot {
            workspace_id: pane.workspace_id,
            is_pinned: pane.is_pinned,
            is_split_clone: pane.split_clone_of.is_some(),
            group_id: pane.group_id,
        });
        let joined_group = target_expanded_group(from, to, moving, target, &self.fret.groups);
        let dest = if joined_group.is_none()
            && !moving.is_pinned
            && !moving.is_split_clone
            && let Some(target_slot) = target
            && !target_slot.is_pinned
            && !target_slot.is_split_clone
            && target_slot.workspace_id == moving.workspace_id
            && let Some(gid) = target_slot.group_id
            && moving.group_id != Some(gid)
            && self.fret.groups.iter().any(|g| g.id == gid && g.collapsed)
        {
            let slots = self.tab_group_slots();
            collapsed_group_destination(from, to, moving.workspace_id, gid, &slots)
        } else {
            to
        };
        let mut pane = self.panes.remove(from);
        let group_changed = if let Some(gid) = joined_group
            && pane.group_id != Some(gid)
        {
            pane.group_id = Some(gid);
            true
        } else {
            false
        };
        let moved_group = (!pane.is_pinned && pane.split_clone_of.is_none())
            .then_some(pane.group_id)
            .flatten()
            .map(|gid| (pane.workspace_id, gid));
        self.panes.insert(dest.min(self.panes.len()), pane);
        if let Some((ws_id, gid)) = moved_group {
            let mut slots = self.tab_group_slots();
            if absorb_ungrouped_tabs_in_group(ws_id, gid, &mut slots) {
                for (pane, slot) in self.panes.iter_mut().zip(slots) {
                    pane.group_id = slot.group_id;
                }
            }
        }
        if group_changed {
            self.prune_empty_tab_groups();
        }
        self.active = self.pane_of(active).unwrap_or(0);
        cx.notify();
    }

    pub(super) fn tab_group_slots(&self) -> Vec<TabGroupSlot> {
        self.panes
            .iter()
            .map(|p| TabGroupSlot {
                workspace_id: p.workspace_id,
                is_pinned: p.is_pinned,
                is_split_clone: p.split_clone_of.is_some(),
                group_id: p.group_id,
            })
            .collect()
    }

    /// Makes the tab at `index` current, in the pane that has the focus.
    pub(super) fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(index).map(|pane| pane.view) else {
            return;
        };
        let previous = self.active;
        if previous != index {
            let auto_pip = self.fret.app.borrow().config.get_bool("pip.auto_on_tab_switch");
            let prev_in_pip = self
                .panes
                .get(previous)
                .is_some_and(|pane| pane.is_picture_in_picture);
            if auto_pip
                && !prev_in_pip
                && let Some(session) = &self.latest_media_session
                && session.playback_state == crate::hub::MediaSessionPlaybackState::Playing
                && session
                    .supported_actions
                    .contains(&crate::hub::MediaSessionAction::EnterPictureInPicture)
            {
                self.hub.media_session_action(
                    crate::hub::MediaSessionAction::EnterPictureInPicture,
                    None,
                    None,
                    None,
                );
            }
        }
        if self.is_split && !self.tabs.split.contains(&view) {
            let active = self.panes[self.active].view;
            let slot = usize::from(self.tabs.split[1] == active);
            self.tabs.split[slot] = view;
        }
        let mode_on_change = self
            .fret
            .app
            .borrow()
            .config
            .get_str("tabs.mode_on_change")
            .to_owned();
        if mode_on_change == "normal" && self.fret.modal.mode() != crate::contract::Mode::Normal {
            let _ = self.fret.modal.leave_mode();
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
            && !self.fret.tab_bar_focus.active;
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
        self.fret.pane_rects.insert(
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
            if !self.panes[index].is_unloaded {
                self.start_loading(index);
            }
            if !self.did_start && self.panes.iter().all(|pane| pane.viewport.is_some() || pane.is_unloaded) {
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
                // Keep restored title/url/unloaded display intact until a lazily restored tab starts loading.
                if pane.is_unloaded && !matches!(pane.opening, Opening::Nothing) {
                    return;
                }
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
                        let app = self.fret.app.borrow();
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
                    let mode = self.fret.modal.mode();
                    if ime_enabled && auto_enter && mode == crate::contract::Mode::Normal {
                        let _ = self.fret.modal.enter_mode(crate::contract::Mode::Insert);
                        self.sync_views(window);
                    } else if !ime_enabled && auto_leave && mode == crate::contract::Mode::Insert {
                        let _ = self.fret.modal.leave_mode();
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
            let cfg = &self.fret.app.borrow().config;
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
                        shell.fret.preview_cache.insert(view, image);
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
            && let Some(root) = self.fret.split_root.as_ref()
            && let Some(slot) = super::chrome::all_views(root).iter().position(|&v| v == pane.view)
        {
            let history = self.fret.split_mru.entry(slot).or_default();
            history.retain(|&v| v != pane.view);
            history.push(pane.view);
        }
        if self.panes.get(index).is_some_and(|pane| pane.is_unloaded) {
            if let Some(pane) = self.panes.get_mut(index) {
                pane.last_active_at = Instant::now();
            }
            self.reload_or_load_tab(index);
        } else if let Some(pane) = self.panes.get_mut(index) {
            pane.last_active_at = Instant::now();
        }
        if self.palette.is_none()
            && !self.fret.tab_bar_focus.active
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

/// Group-membership metadata for a pane in tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TabGroupSlot {
    pub(super) workspace_id: u64,
    pub(super) is_pinned: bool,
    pub(super) is_split_clone: bool,
    pub(super) group_id: Option<u64>,
}

/// Computes the new pane order (as original indices) when removing `targets` from their groups.
/// Each removed tab whose former group still has members is placed right after that group's last
/// remaining member in the same workspace, preserving removed tabs' relative order. Tabs from a
/// group whose entire membership is being removed stay in place.
pub(super) fn ungrouped_pane_order(slots: &[TabGroupSlot], targets: &std::collections::HashSet<usize>) -> Vec<usize> {
    let mut remaining_groups: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    for (idx, slot) in slots.iter().enumerate() {
        if !targets.contains(&idx)
            && !slot.is_split_clone
            && let Some(gid) = slot.group_id
        {
            remaining_groups.insert((slot.workspace_id, gid));
        }
    }

    let mut order: Vec<usize> = Vec::with_capacity(slots.len());
    let mut moved_order: Vec<(u64, u64)> = Vec::new();
    let mut moved: std::collections::HashMap<(u64, u64), Vec<usize>> = std::collections::HashMap::new();

    for (idx, slot) in slots.iter().enumerate() {
        if targets.contains(&idx)
            && !slot.is_split_clone
            && let Some(gid) = slot.group_id
        {
            let key = (slot.workspace_id, gid);
            if remaining_groups.contains(&key) {
                let entry = moved.entry(key).or_insert_with(|| {
                    moved_order.push(key);
                    Vec::new()
                });
                entry.push(idx);
                continue;
            }
        }
        order.push(idx);
    }

    for key in moved_order {
        let (ws_id, gid) = key;
        let insert_at = order
            .iter()
            .rposition(|&idx| {
                let slot = slots[idx];
                !slot.is_split_clone
                    && slot.workspace_id == ws_id
                    && slot.group_id == Some(gid)
                    && !targets.contains(&idx)
            })
            .map_or(order.len(), |pos| pos + 1);
        if let Some(items) = moved.remove(&key) {
            order.splice(insert_at..insert_at, items);
        }
    }

    order
}

/// Assigns `group_id` to any ungrouped eligible tabs caught between the first and last member
/// of `(workspace_id, group_id)` so moving a grouped tab past ungrouped tabs grows the group.
fn absorb_ungrouped_tabs_in_group(workspace_id: u64, group_id: u64, slots: &mut [TabGroupSlot]) -> bool {
    let mut first = None;
    let mut last = 0;
    for (idx, slot) in slots.iter().enumerate() {
        if slot.workspace_id == workspace_id
            && !slot.is_split_clone
            && !slot.is_pinned
            && slot.group_id == Some(group_id)
        {
            first.get_or_insert(idx);
            last = idx;
        }
    }
    let Some(first) = first else {
        return false;
    };
    if first == last {
        return false;
    }
    let mut changed = false;
    for slot in &mut slots[first + 1..last] {
        if slot.workspace_id == workspace_id
            && !slot.is_split_clone
            && !slot.is_pinned
            && slot.group_id.is_none()
        {
            slot.group_id = Some(group_id);
            changed = true;
        }
    }
    changed
}

/// Adjusts a move targeting a collapsed group member so the moved tab lands outside the group.
fn collapsed_group_destination(from: usize, to: usize, workspace_id: u64, group_id: u64, slots: &[TabGroupSlot]) -> usize {
    let mut first = None;
    let mut last = to;
    for (idx, slot) in slots.iter().enumerate() {
        if slot.workspace_id == workspace_id
            && !slot.is_split_clone
            && !slot.is_pinned
            && slot.group_id == Some(group_id)
        {
            first.get_or_insert(idx);
            last = idx;
        }
    }
    match first {
        Some(first) if from > to => first,
        Some(_) if from < to => last,
        _ => to,
    }
}

#[derive(Clone, Copy)]
struct TabSlot {
    workspace_id: u64,
    is_pinned: bool,
    is_split_clone: bool,
    group_id: Option<u64>,
}

/// Returns the expanded group ID that moving `from` onto `to` should join, if any.
fn target_expanded_group(
    from: usize,
    to: usize,
    moving: TabSlot,
    target: Option<TabSlot>,
    groups: &[crate::contract::TabGroupInfo],
) -> Option<u64> {
    if from == to || moving.is_pinned || moving.is_split_clone {
        return None;
    }
    let target = target?;
    if target.is_pinned || target.is_split_clone || target.workspace_id != moving.workspace_id {
        return None;
    }
    let gid = target.group_id?;
    groups.iter().any(|g| g.id == gid && !g.collapsed).then_some(gid)
}

#[cfg(test)]
mod tests {
    use super::{
        TabGroupSlot, TabSlot, absorb_ungrouped_tabs_in_group, collapsed_group_destination, target_expanded_group,
        ungrouped_pane_order,
    };
    use crate::contract::TabGroupInfo;
    use std::collections::HashSet;

    fn slot(workspace_id: u64, is_pinned: bool, is_split_clone: bool, group_id: Option<u64>) -> TabSlot {
        TabSlot {
            workspace_id,
            is_pinned,
            is_split_clone,
            group_id,
        }
    }

    fn group(id: u64, collapsed: bool) -> TabGroupInfo {
        TabGroupInfo {
            id,
            name: format!("Group {id}"),
            icon: None,
            accent: 0,
            collapsed,
        }
    }

    fn gslot(workspace_id: u64, group_id: Option<u64>) -> TabGroupSlot {
        TabGroupSlot {
            workspace_id,
            is_pinned: false,
            is_split_clone: false,
            group_id,
        }
    }

    #[test]
    fn target_expanded_group_joins_expanded_and_skips_collapsed_or_ineligible() {
        let groups = [group(1, false), group(2, true)];
        let ungrouped = slot(1, false, false, None);
        let expanded = slot(1, false, false, Some(1));
        let collapsed = slot(1, false, false, Some(2));

        assert_eq!(target_expanded_group(0, 1, ungrouped, Some(expanded), &groups), Some(1));
        assert_eq!(target_expanded_group(0, 0, ungrouped, Some(expanded), &groups), None);
        assert_eq!(target_expanded_group(0, 1, ungrouped, Some(collapsed), &groups), None);
        assert_eq!(target_expanded_group(0, 1, ungrouped, Some(ungrouped), &groups), None);
        assert_eq!(target_expanded_group(0, 5, ungrouped, None, &groups), None);
        assert_eq!(
            target_expanded_group(0, 1, slot(1, true, false, None), Some(expanded), &groups),
            None
        );
        assert_eq!(
            target_expanded_group(0, 1, slot(2, false, false, None), Some(expanded), &groups),
            None
        );
        assert_eq!(
            target_expanded_group(0, 1, ungrouped, Some(slot(1, false, true, Some(1))), &groups),
            None
        );
    }

    #[test]
    fn ungrouped_pane_order_places_removed_tabs_right_after_their_group() {
        // Removing middle tab moves it right after the group.
        let slots = [gslot(1, Some(1)), gslot(1, Some(1)), gslot(1, Some(1)), gslot(1, None)];
        let targets: HashSet<usize> = [1].into_iter().collect();
        assert_eq!(ungrouped_pane_order(&slots, &targets), vec![0, 2, 1, 3]);

        // Removing multiple tabs preserves their relative order after the group.
        let slots = [
            gslot(1, Some(1)),
            gslot(1, Some(1)),
            gslot(1, Some(1)),
            gslot(1, Some(1)),
            gslot(1, None),
        ];
        let targets: HashSet<usize> = [0, 1].into_iter().collect();
        assert_eq!(ungrouped_pane_order(&slots, &targets), vec![2, 3, 0, 1, 4]);

        // Removing every member of a group leaves them in place.
        let slots = [gslot(1, None), gslot(1, Some(1)), gslot(1, Some(1)), gslot(1, None)];
        let targets: HashSet<usize> = [1, 2].into_iter().collect();
        assert_eq!(ungrouped_pane_order(&slots, &targets), vec![0, 1, 2, 3]);

        // Removing across two groups places each right after its own group.
        let slots = [
            gslot(1, Some(1)),
            gslot(1, Some(1)),
            gslot(1, Some(2)),
            gslot(1, Some(2)),
        ];
        let targets: HashSet<usize> = [1, 2].into_iter().collect();
        assert_eq!(ungrouped_pane_order(&slots, &targets), vec![0, 1, 3, 2]);
    }

    #[test]
    fn collapsed_group_destination_keeps_moved_tab_outside_group() {
        let slots = [gslot(1, None), gslot(1, Some(2)), gslot(1, Some(2)), gslot(1, None)];
        assert_eq!(collapsed_group_destination(0, 1, 1, 2, &slots), 2);
        assert_eq!(collapsed_group_destination(3, 2, 1, 2, &slots), 1);
        assert_eq!(collapsed_group_destination(3, 1, 1, 2, &slots), 1);
    }

    #[test]
    fn absorb_ungrouped_tabs_in_group_captures_caught_tabs_only() {
        // Group 1 spans indices 0..=3 with ungrouped tabs caught at 1 and 2, leaving tab 4 alone.
        let mut slots = [
            gslot(1, Some(1)),
            gslot(1, None),
            gslot(1, None),
            gslot(1, Some(1)),
            gslot(1, None),
        ];
        assert!(absorb_ungrouped_tabs_in_group(1, 1, &mut slots));
        assert_eq!(
            slots.iter().map(|s| s.group_id).collect::<Vec<_>>(),
            vec![Some(1), Some(1), Some(1), Some(1), None]
        );

        // Single-member group does not absorb neighbors.
        let mut single = [gslot(1, Some(1)), gslot(1, None)];
        assert!(!absorb_ungrouped_tabs_in_group(1, 1, &mut single));
        assert_eq!(single[1].group_id, None);
    }
}
