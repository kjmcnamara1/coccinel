/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tabs and windows. Each tab is one view of the Hub; the panes of a window show one tab each.

mod windows;

use gpui::prelude::*;
use gpui::{
    Action, AnyElement, App, Context, Div, KeyBinding, MouseButton, MouseDownEvent, Window, actions, div, px, rgb, rgba,
};

use super::palette::Command;
use super::pane::Pane;
use super::theme::{HOVER, ICON, MUTED, STRIP, TEXT, TOOLBAR};
use super::{BLANK_PAGE, Shell};
use crate::hub::{Opening, TabsEvent};
use crate::types::ViewId;
pub(super) use windows::{
    TransferredTab, focus_owner_view, open_window, open_window_with_startup_tabs, open_window_with_views, route_events,
    set_owner_pip, webapp_app_id, window_handles,
};

#[allow(dead_code)]
const TAB_STRIP_HEIGHT: f32 = 35.0;
#[allow(dead_code)]
const TAB_HEIGHT: f32 = 30.0;
#[allow(dead_code)]
const TAB_MAX_WIDTH: f32 = 232.0;
#[allow(dead_code)]
const TAB_MIN_WIDTH: f32 = 56.0;
#[allow(dead_code)]
const PINNED_TAB_WIDTH: f32 = 44.0;
/// WebView::TabIndicator::PlayingAudio
const PLAYING_AUDIO: u8 = 0;

actions!(
    tabs,
    [
        NewTab,
        CloseTab,
        NextTab,
        PreviousTab,
        NewWindow,
        ReopenClosedTab,
        TogglePinned,
        ToggleMuted
    ]
);

/// Ctrl+1 to Ctrl+8 select that tab, and Ctrl+9 the last one.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = tabs, no_json)]
struct SelectTab(usize);

pub(super) fn bind_keys(cx: &mut App) {
    let browser = Some("Browser");
    cx.bind_keys([
        KeyBinding::new("ctrl-t", NewTab, browser),
        KeyBinding::new("ctrl-w", CloseTab, browser),
        KeyBinding::new("ctrl-tab", NextTab, browser),
        KeyBinding::new("ctrl-pagedown", NextTab, browser),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, browser),
        KeyBinding::new("ctrl-pageup", PreviousTab, browser),
        KeyBinding::new("ctrl-n", NewWindow, browser),
        KeyBinding::new("ctrl-shift-t", ReopenClosedTab, browser),
    ]);
    let numbers = [
        "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9",
    ];
    cx.bind_keys(
        (1..)
            .zip(numbers)
            .map(|(number, keys)| KeyBinding::new(keys, SelectTab(number), browser)),
    );
}

/// What a window keeps about its tabs besides the panes.
#[derive(Default)]
pub(super) struct TabState {
    /// The tabs in the left and the right pane while the window is split, and the ones it showed last otherwise.
    pub(super) split: [ViewId; 2],
    /// shortcut: a closed tab reopens with its last URL only, without its history; use the session store of the
    /// Hub (closed_tabs_changed, extension_restore_closed_tab) once the UI keeps sessions.
    closed_urls: Vec<String>,
}

impl TabState {
    pub(super) fn did_close(&mut self, pane: &Pane, max_items: i64) {
        if max_items == 0 || pane.state.url.is_empty() {
            return;
        }
        self.closed_urls.push(pane.state.url.clone());
        if max_items > 0 {
            let cap = max_items as usize;
            if self.closed_urls.len() > cap {
                let overflow = self.closed_urls.len() - cap;
                self.closed_urls.drain(0..overflow);
            }
        }
    }
}

/// A tab that is being dragged to another place in the strip.
#[allow(dead_code)]
#[derive(Clone)]
struct DraggedTab {
    view: ViewId,
    title: String,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .py(px(6.0))
            .max_w(px(TAB_MAX_WIDTH))
            .truncate()
            .rounded(px(8.0))
            .bg(rgb(TOOLBAR))
            .text_size(px(13.0))
            .text_color(rgb(TEXT))
            .child(self.title.clone())
    }
}

#[allow(dead_code)]
fn title_of(pane: &Pane) -> String {
    match (pane.state.title.as_str(), pane.state.url.as_str()) {
        ("", "") => "New tab".to_owned(),
        ("", url) => url.to_owned(),
        (title, _) => title.to_owned(),
    }
}

impl Shell {
    pub(super) fn handle_tabs_event(&mut self, event: TabsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TabsEvent::NewView { view, state } => match self.adopt_tab(view, *state, self.new_tab_position(true), cx) {
                Ok(index) => self.select_tab(index, window, cx),
                Err(error) => eprintln!("Could not open a tab for a new view: {error:#}"),
            },
            TabsEvent::AdoptView { view, activate } => {
                let tab = self
                    .hub
                    .describe_view(view)
                    .and_then(|state| self.adopt_tab(view, state, self.new_tab_position(true), cx));
                match tab {
                    Ok(index) if activate => self.select_tab(index, window, cx),
                    Ok(_) => cx.notify(),
                    Err(error) => eprintln!("Could not open a tab for a view: {error:#}"),
                }
            }
            TabsEvent::Open {
                urls,
                activate,
                in_new_window,
            } => {
                if in_new_window {
                    self.open_new_window(urls, cx);
                } else {
                    self.open_tabs(urls, activate, window, cx);
                }
            }
            TabsEvent::Activate { view, and_window } => {
                if let Some(index) = self.pane_of(view) {
                    self.select_tab(index, window, cx);
                    if and_window {
                        window.activate_window();
                    }
                }
            }
            TabsEvent::Close(view) => {
                if let Some(index) = self.pane_of(view) {
                    self.remove_tab(index, window, cx);
                }
            }
            TabsEvent::Indicator {
                view,
                indicator,
                is_visible,
            } => {
                if let Some(index) = self.pane_of(view)
                    && indicator == PLAYING_AUDIO
                {
                    self.panes[index].is_playing_audio = is_visible;
                    cx.notify();
                }
            }
            TabsEvent::Redraw => cx.notify(),
        }
    }

    pub(super) fn on_tabs_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|shell, _: &NewTab, window, cx| shell.new_tab(window, cx)))
            .on_action(cx.listener(|shell, _: &CloseTab, window, cx| shell.close_tab(window, cx)))
            .on_action(cx.listener(|shell, _: &NextTab, window, cx| shell.next_tab(window, cx)))
            .on_action(cx.listener(|shell, _: &PreviousTab, window, cx| shell.previous_tab(window, cx)))
            .on_action(cx.listener(|shell, _: &NewWindow, window, cx| shell.new_window(window, cx)))
            .on_action(cx.listener(|shell, _: &ReopenClosedTab, window, cx| shell.reopen_closed_tab(window, cx)))
            .on_action(cx.listener(|shell, _: &TogglePinned, window, cx| shell.toggle_pinned(window, cx)))
            .on_action(cx.listener(|shell, _: &ToggleMuted, window, cx| shell.toggle_muted(window, cx)))
            .on_action(cx.listener(|shell, SelectTab(number): &SelectTab, window, cx| {
                if shell.panes.is_empty() {
                    return;
                }
                let index = if *number == 9 {
                    shell.panes.len() - 1
                } else {
                    number - 1
                };
                shell.select_tab(index, window, cx);
            }))
    }

    pub(super) fn tabs_commands(&self) -> Vec<(&'static str, Command)> {
        let is_pinned = self.panes.get(self.active).is_some_and(|pane| pane.is_pinned);
        let is_muted = self.panes.get(self.active).is_some_and(|pane| pane.is_muted);
        vec![
            ("New tab", Self::new_tab),
            ("Close tab", Self::close_tab),
            ("Next tab", Self::next_tab),
            ("Previous tab", Self::previous_tab),
            ("New window", Self::new_window),
            ("Reopen closed tab", Self::reopen_closed_tab),
            (if is_pinned { "Unpin tab" } else { "Pin tab" }, Self::toggle_pinned),
            (if is_muted { "Unmute tab" } else { "Mute tab" }, Self::toggle_muted),
        ]
    }

    // Commands

    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tabs(Vec::new(), true, window, cx);
    }

    /// Where a new tab goes, by tabs.new_position.related for a tab that a page opens, else .unrelated.
    pub(super) fn new_tab_position(&self, is_related: bool) -> usize {
        let name = if is_related {
            "tabs.new_position.related"
        } else {
            "tabs.new_position.unrelated"
        };
        match self.fret.app.borrow().config.get_str(name) {
            "prev" => self.active,
            "first" => 0,
            "last" => self.panes.len(),
            _ => self.active + 1,
        }
    }

    /// Opens tabs after the current one. No URL opens the start page, with the location field ready to type in.
    pub(super) fn open_tabs(
        &mut self,
        urls: Vec<Opening>,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_start_page = urls.is_empty();
        let urls = if is_start_page {
            vec![Opening::Url(BLANK_PAGE.to_owned())]
        } else {
            urls
        };
        let mut first = None;
        let start = self.new_tab_position(false);
        for (offset, opening) in urls.into_iter().enumerate() {
            match self.create_tab(opening, start + offset, window, cx) {
                Ok(index) => {
                    first.get_or_insert(index);
                }
                Err(error) => eprintln!("Could not open a tab: {error:#}"),
            }
        }
        match first {
            Some(index) if activate => {
                self.select_tab(index, window, cx);
                if is_start_page {
                    self.edit_location(window, cx);
                }
            }
            _ => cx.notify(),
        }
    }

    /// The tabs that a new window starts with.
    pub(super) fn open_first_tabs(
        &mut self,
        urls: Vec<Opening>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let urls = if urls.is_empty() {
            vec![Opening::Url(BLANK_PAGE.to_owned())]
        } else {
            urls
        };
        for opening in urls {
            self.create_tab(opening, self.panes.len(), window, cx)?;
        }
        // The window starts in normal mode with the page focused, as Fret's does.
        window.focus(&self.panes[0].focus, cx);
        Ok(())
    }

    /// Restores startup tabs with saved title, URL, favicon, pin, mute, group, and optional lazy loading state.
    pub(super) fn open_first_startup_tabs(
        &mut self,
        session: super::fret::StartupSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let super::fret::StartupSession { tabs, groups } = session;
        if tabs.is_empty() {
            return self.open_first_tabs(Vec::new(), window, cx);
        }
        self.fret.groups = groups;
        let active_index = tabs.iter().position(|tab| tab.active).unwrap_or(0);
        for (idx, tab) in tabs.into_iter().enumerate() {
            let pane_idx = self.create_tab(Opening::Url(tab.url.clone()), self.panes.len(), window, cx)?;
            let view = self.panes[pane_idx].view;
            let shown_url = self.shown_url(&tab.url);
            let group_id = tab
                .group_id
                .filter(|gid| self.fret.groups.iter().any(|group| group.id == *gid));
            if let Some(pane) = self.panes.get_mut(pane_idx) {
                pane.state.url = shown_url;
                pane.state.title = tab.title;
                pane.is_pinned = tab.pinned;
                pane.is_muted = tab.muted;
                pane.group_id = group_id;
                pane.is_unloaded = tab.lazy && idx != active_index;
            }
            if tab.pinned {
                self.hub.set_pinned(view, true);
            }
            if tab.muted {
                self.hub.toggle_mute(view);
            }
            if let Some(favicon) = tab.favicon {
                if let Some(image) = super::chrome::convert_favicon_to_render_image(&favicon) {
                    self.fret.favicon_cache.insert(view, image);
                }
                self.fret.page_bridge.favicons.insert(view, Some(favicon));
            }
        }
        self.prune_empty_tab_groups();
        self.active = active_index.min(self.panes.len().saturating_sub(1));
        window.focus(&self.panes[self.active].focus, cx);
        self.sync_views(window);
        Ok(())
    }

    /// Asks the page of the current tab, which may run its beforeunload handlers, and closes the tab when the Hub
    /// answers with view_close.
    // NB: The Hub asks the UI with view_request_before_unload when a page wants the user to confirm; the dialogs
    //     area answers that request.
    pub(super) fn close_tab(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(self.active) {
            self.hub.request_close(pane.view);
        }
    }

    pub(super) fn close_tab_at(&mut self, index: usize) {
        if let Some(pane) = self.panes.get(index) {
            self.hub.request_close(pane.view);
        }
    }

    pub(super) fn next_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.panes.is_empty() {
            self.select_tab((self.active + 1) % self.panes.len(), window, cx);
        }
    }

    pub(super) fn previous_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.panes.is_empty() {
            self.select_tab((self.active + self.panes.len() - 1) % self.panes.len(), window, cx);
        }
    }

    fn new_window(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.open_new_window(Vec::new(), cx);
    }

    fn open_new_window(&self, urls: Vec<Opening>, cx: &mut App) {
        self.open_new_window_with_privacy(urls, false, cx);
    }

    pub(super) fn open_new_window_with_privacy(&self, urls: Vec<Opening>, is_private: bool, cx: &mut App) {
        let task = open_window(
            self.hub.clone(),
            self.uses_cpu_frames,
            true,
            is_private,
            false,
            None,
            urls,
            cx,
        );
        cx.spawn(async move |_| {
            if let Err(error) = task.await {
                eprintln!("Could not open a window: {error:#}");
            }
        })
        .detach();
    }

    pub(super) fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = self.tabs.closed_urls.pop() {
            self.open_tabs(vec![Opening::Url(url)], true, window, cx);
        }
    }

    /// Pinned tabs go first, in the order that they were pinned.
    pub(super) fn toggle_pinned(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_pinned_at(self.active, cx);
    }

    pub(super) fn toggle_pinned_at(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(index).map(|pane| pane.view) else {
            return;
        };
        let numbers = self.real_tab_numbers();
        let current_number = numbers.iter().find(|&&(v, _)| v == view).map(|&(_, n)| n);
        let Some(pane) = self.panes.get_mut(index) else {
            return;
        };
        let next_pinned = !pane.is_pinned;
        let saved_index = if next_pinned {
            pane.unpinned_index = current_number.or(Some(index));
            None
        } else {
            pane.unpinned_index.take()
        };
        pane.is_pinned = next_pinned;
        self.hub.set_pinned(view, next_pinned);
        let retain_index = self.fret.app.borrow().config.get_bool("tabs.pinned.retain_index");
        let pinned_count = self
            .panes
            .iter()
            .filter(|pane| pane.split_clone_of.is_none() && pane.is_pinned)
            .count();
        let to = if next_pinned {
            pinned_count.saturating_sub(1)
        } else if retain_index && let Some(target_number) = saved_index {
            // Place the unpinned tab right before the first unpinned tab whose assigned slot is >= target_number.
            let unpinned_before = numbers
                .iter()
                .filter(|&&(v, n)| {
                    v != view
                        && n < target_number
                        && self
                            .panes
                            .iter()
                            .any(|p| p.view == v && p.split_clone_of.is_none() && !p.is_pinned)
                })
                .count();
            (pinned_count + unpinned_before).min(self.panes.len().saturating_sub(1))
        } else {
            unpin_destination(saved_index, retain_index, pinned_count, self.panes.len())
        };
        self.move_tab(view, to, cx);
    }

    /// Computes stable 0-based tab numbers for real tabs in the active workspace.
    ///
    /// Pinned tabs reserve their saved `unpinned_index` slot so `<number>G` and tab badges point to the same tab
    /// before, during, and after pinning. Unpinned tabs fill the remaining slots in tab-bar order.
    pub(super) fn real_tab_numbers(&self) -> Vec<(ViewId, usize)> {
        let ws_id = self.fret.active_workspace_id;
        let entries: Vec<(ViewId, bool, Option<usize>)> = self
            .panes
            .iter()
            .filter(|pane| pane.workspace_id == ws_id && pane.split_clone_of.is_none())
            .map(|pane| (pane.view, pane.is_pinned, pane.unpinned_index))
            .collect();
        compute_tab_numbers(&entries)
    }

    pub(super) fn toggle_muted(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get_mut(self.active) {
            pane.is_muted = !pane.is_muted;
            self.hub.toggle_mute(pane.view);
            cx.notify();
        }
    }

    /// Closes every tab of the window without asking their pages, and the window. The last window quits.
    // shortcut: pages are not asked before their window closes; run view_request_close_preflight for each tab first
    //     once the dialogs area can show before-unload prompts.
    pub(super) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_app_mode && !self.is_private && !self.panes.is_empty() && cx.windows().len() <= 1 {
            self.auto_save_session_if_enabled(false);
        }
        // The page surfaces are children of the window's, so they have to go first.
        for pane in self.panes.drain(..) {
            self.hub.close_view(pane.view);
        }
        self.compositor = None;
        if cx.windows().len() > 1 {
            window.remove_window();
        } else {
            cx.quit();
        }
    }

    // Rendering

    #[allow(dead_code)]
    pub(super) fn render_tab_strip(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tabs = self
            .panes
            .iter()
            .enumerate()
            .map(|(index, pane)| self.render_tab(index, pane, cx));
        let new_tab = div()
            .id("new-tab")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(26.0))
            .ml(px(8.0))
            .mb(px(2.0))
            .rounded(px(6.0))
            .text_size(px(16.0))
            .text_color(rgb(ICON))
            .hover(|style| style.bg(rgba(HOVER)))
            .child("+")
            .on_click(cx.listener(|shell, _, window, cx| shell.new_tab(window, cx)));
        Some(
            div()
                .flex()
                .flex_none()
                .items_end()
                .h(px(TAB_STRIP_HEIGHT))
                .px(px(8.0))
                .overflow_hidden()
                .bg(rgb(STRIP))
                .children(tabs)
                .child(new_tab)
                .into_any_element(),
        )
    }

    #[allow(dead_code)]
    fn render_tab(&self, index: usize, pane: &Pane, cx: &Context<Self>) -> impl IntoElement {
        let is_active = index == self.active;
        let title = title_of(pane);
        let pip_badge = pane.is_picture_in_picture.then(|| {
            div()
                .flex_none()
                .px(px(3.0))
                .text_size(px(9.0))
                .text_color(rgb(ICON))
                .child("PiP")
        });
        let speaker = pane.is_playing_audio.then(|| {
            div()
                .id(("speaker", pane.view))
                .flex_none()
                .text_color(rgb(if pane.is_muted { MUTED } else { ICON }))
                .child(if pane.is_muted { "\u{266a}\u{0338}" } else { "\u{266a}" })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |shell, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        shell.select_tab(index, window, cx);
                        shell.toggle_muted(window, cx);
                    }),
                )
        });
        let close = (!pane.is_pinned).then(|| {
            div()
                .id(("close-tab", pane.view))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(px(4.0))
                .text_color(rgb(MUTED))
                .when(!is_active, |close| close.opacity(0.55))
                .group_hover("tab", |style| style.opacity(1.0))
                .hover(|style| style.bg(rgba(HOVER)))
                .child("\u{00d7}")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |shell, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        shell.close_tab_at(index);
                    }),
                )
        });
        let dragged = DraggedTab {
            view: pane.view,
            title: title.clone(),
        };
        div()
            .id(("tab", pane.view))
            .group("tab")
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(TAB_HEIGHT))
            .map(|tab| {
                if pane.is_pinned {
                    tab.flex_none().w(px(PINNED_TAB_WIDTH)).justify_center()
                } else {
                    tab.flex_1()
                        .min_w(px(TAB_MIN_WIDTH))
                        .max_w(px(TAB_MAX_WIDTH))
                        .pl(px(10.0))
                        .pr(px(6.0))
                }
            })
            .rounded_t(px(8.0))
            .when(is_active, |tab| tab.bg(rgb(TOOLBAR)))
            .when(!is_active, |tab| tab.hover(|style| style.bg(rgba(HOVER))))
            .text_color(rgb(if is_active { TEXT } else { MUTED }))
            .map(|tab| {
                if pane.is_pinned {
                    let initial = title.chars().next().map(String::from).unwrap_or_default();
                    tab.child(initial)
                } else {
                    tab.child(div().flex_1().min_w_0().truncate().child(title))
                }
            })
            .children(pip_badge)
            .children(speaker)
            .children(close)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |shell, _: &MouseDownEvent, window, cx| shell.select_tab(index, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |shell, _: &MouseDownEvent, _, _| shell.close_tab_at(index)),
            )
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .drag_over::<DraggedTab>(|style, _, _, _| style.bg(rgba(HOVER)))
            .on_drop(cx.listener(move |shell, dragged: &DraggedTab, _, cx| shell.move_tab(dragged.view, index, cx)))
    }
}

/// Computes unique 0-based tab numbers for `(view_id, is_pinned, saved_unpinned_index)`.
///
/// Pinned tabs reserve their saved slot (clamped to `0..len`); unpinned tabs fill the remaining slots in order.
pub(super) fn compute_tab_numbers(entries: &[(ViewId, bool, Option<usize>)]) -> Vec<(ViewId, usize)> {
    let len = entries.len();
    if len == 0 {
        return Vec::new();
    }
    let mut assigned: Vec<Option<usize>> = vec![None; len];
    let mut taken = vec![false; len];

    // Reserve slots for pinned tabs that have a saved index.
    for (idx, &(_, is_pinned, saved)) in entries.iter().enumerate() {
        if !is_pinned {
            continue;
        }
        let Some(wanted) = saved else {
            continue;
        };
        let clamped = wanted.min(len - 1);
        let slot = if !taken[clamped] {
            clamped
        } else {
            (0..len).find(|&candidate| !taken[candidate]).unwrap_or(clamped)
        };
        taken[slot] = true;
        assigned[idx] = Some(slot);
    }

    // Fill remaining slots in order (unpinned tabs keep strict tab-bar order).
    let mut free_slots = (0..len).filter(|&slot| !taken[slot]);
    for slot_out in &mut assigned {
        if slot_out.is_none()
            && let Some(slot) = free_slots.next()
        {
            *slot_out = Some(slot);
        }
    }

    entries
        .iter()
        .zip(assigned)
        .map(|(&(view, _, _), slot)| (view, slot.unwrap_or(0)))
        .collect()
}

/// Filters real tab indices so collapsed groups keep only their first tab for `J`/`K` navigation.
pub(super) fn filter_collapsed_group_tabs(
    indices_with_groups: &[(usize, Option<u64>)],
    collapsed_groups: &std::collections::HashSet<u64>,
) -> Vec<usize> {
    let mut seen_collapsed = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(indices_with_groups.len());
    for &(idx, group_id) in indices_with_groups {
        if let Some(gid) = group_id
            && collapsed_groups.contains(&gid)
            && !seen_collapsed.insert(gid)
        {
            continue;
        }
        out.push(idx);
    }
    out
}

/// Destination index when unpinning a tab given its saved pre-pin index and the remaining pinned count.
fn unpin_destination(saved_index: Option<usize>, retain_index: bool, pinned_count: usize, total_len: usize) -> usize {
    if !retain_index {
        return pinned_count;
    }
    let max_index = total_len.saturating_sub(1);
    saved_index
        .unwrap_or(pinned_count)
        .clamp(pinned_count.min(max_index), max_index)
}

#[cfg(test)]
mod tests {
    use super::{compute_tab_numbers, unpin_destination};

    #[test]
    fn unpin_destination_restores_saved_index_when_enabled() {
        assert_eq!(unpin_destination(Some(3), true, 1, 5), 3);
        assert_eq!(unpin_destination(Some(0), true, 2, 5), 2);
        assert_eq!(unpin_destination(Some(9), true, 1, 5), 4);
        assert_eq!(unpin_destination(None, true, 1, 5), 1);
    }

    #[test]
    fn unpin_destination_places_after_pinned_tabs_when_disabled() {
        assert_eq!(unpin_destination(Some(4), false, 1, 5), 1);
        assert_eq!(unpin_destination(Some(3), false, 2, 5), 2);
    }

    #[test]
    fn compute_tab_numbers_preserves_pinned_tab_numbers_and_orders_unpinned() {
        // [E(pinned from 4), B(pinned from 1), A, C, D]
        let entries = vec![
            (5, true, Some(4)),
            (2, true, Some(1)),
            (1, false, None),
            (3, false, None),
            (4, false, None),
        ];
        let numbered = compute_tab_numbers(&entries);
        assert_eq!(numbered, vec![(5, 4), (2, 1), (1, 0), (3, 2), (4, 3)]);
    }

    #[test]
    fn filter_collapsed_group_tabs_keeps_only_first_tab_of_collapsed_groups() {
        let collapsed: std::collections::HashSet<u64> = [10].into_iter().collect();
        let pairs = vec![
            (0, None),
            (1, Some(10)),
            (2, Some(10)),
            (3, Some(10)),
            (4, Some(20)),
            (5, Some(20)),
            (6, None),
        ];
        assert_eq!(
            super::filter_collapsed_group_tabs(&pairs, &collapsed),
            vec![0, 1, 4, 5, 6]
        );
    }
}
