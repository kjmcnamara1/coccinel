/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the page does to the window while it is used, and what the user does to the page beyond typing and
//! pointing: cursors, the clipboard, context menus, finding in the page, zoom, hovered links, fullscreen and pointer
//! lock.

mod context_menu;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardEntry, ClipboardItem, Context, CursorStyle, Div, Entity, FocusHandle, Image, ImageFormat,
    KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, Subscription, Window, actions, anchored,
    deferred, div, point, px, rgb, rgba,
};

use super::Shell;
use super::keys::{Backspace, Confirm, Delete, Dismiss, End, Home, Left, Next, Previous, Right, SelectAll};
use super::palette::Command;
use super::text_field::TextField;
use super::theme::*;
use crate::hub::interaction::{ClipboardRead, ClipboardRepresentation, ClipboardType, ContextMenuRequest};
use crate::hub::{Cursor, Hub, InteractionEvent};
use crate::types::{ViewId, ViewState};
use context_menu::{MenuAction, Row, ViewInfo};

actions!(
    interaction,
    [
        FindInPage,
        FindNext,
        FindPrevious,
        EndFind,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ToggleFullscreen
    ]
);

pub(super) fn bind_keys(cx: &mut App) {
    let browser = Some("Browser");
    let find_bar = Some("FindBar");
    let menu = Some("ContextMenu");
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-f", FindInPage, browser),
        KeyBinding::new("f3", FindNext, browser),
        KeyBinding::new("shift-f3", FindPrevious, browser),
        KeyBinding::new("ctrl-=", ZoomIn, browser),
        KeyBinding::new("ctrl-+", ZoomIn, browser),
        KeyBinding::new("ctrl--", ZoomOut, browser),
        KeyBinding::new("ctrl-0", ResetZoom, browser),
        KeyBinding::new("f11", ToggleFullscreen, browser),
        KeyBinding::new("enter", FindNext, find_bar),
        KeyBinding::new("shift-enter", FindPrevious, find_bar),
        KeyBinding::new("escape", EndFind, find_bar),
        KeyBinding::new("backspace", Backspace, find_bar),
        KeyBinding::new("delete", Delete, find_bar),
        KeyBinding::new("left", Left, find_bar),
        KeyBinding::new("right", Right, find_bar),
        KeyBinding::new("home", Home, find_bar),
        KeyBinding::new("end", End, find_bar),
        KeyBinding::new("ctrl-a", SelectAll, find_bar),
        KeyBinding::new("ctrl-c", super::keys::Copy, find_bar),
        KeyBinding::new("ctrl-x", super::keys::Cut, find_bar),
        KeyBinding::new("ctrl-v", super::keys::Paste, find_bar),
        KeyBinding::new("up", Previous, menu),
        KeyBinding::new("down", Next, menu),
        KeyBinding::new("enter", Confirm, menu),
        KeyBinding::new("escape", Dismiss, menu),
    ]);
}

pub(super) fn cursor_style(cursor: Cursor) -> CursorStyle {
    // shortcut: GPUI 0.3 has no help, wait, move, zoom or hidden cursor, so these show as the nearest one it has;
    // hide the cursor once GPUI can.
    match cursor {
        Cursor::None | Cursor::Hidden | Cursor::Arrow | Cursor::Help | Cursor::Wait | Cursor::Progress => {
            CursorStyle::Arrow
        }
        Cursor::ZoomIn | Cursor::ZoomOut => CursorStyle::Arrow,
        Cursor::Crosshair | Cursor::Eyedropper => CursorStyle::Crosshair,
        Cursor::IBeam => CursorStyle::IBeam,
        Cursor::VerticalIBeam => CursorStyle::IBeamCursorForVerticalLayout,
        Cursor::ResizeHorizontal => CursorStyle::ResizeLeftRight,
        Cursor::ResizeVertical => CursorStyle::ResizeUpDown,
        Cursor::ResizeDiagonalTLBR => CursorStyle::ResizeUpLeftDownRight,
        Cursor::ResizeDiagonalBLTR => CursorStyle::ResizeUpRightDownLeft,
        Cursor::ResizeColumn => CursorStyle::ResizeColumn,
        Cursor::ResizeRow => CursorStyle::ResizeRow,
        Cursor::Hand => CursorStyle::PointingHand,
        Cursor::OpenHand => CursorStyle::OpenHand,
        Cursor::Drag | Cursor::Move => CursorStyle::ClosedHand,
        Cursor::DragCopy => CursorStyle::DragCopy,
        Cursor::DragLink => CursorStyle::DragLink,
        Cursor::Disallowed => CursorStyle::OperationNotAllowed,
    }
}

struct ContextMenu {
    view: ViewId,
    id: u64,
    /// Where the pointer was, in the window.
    position: Point<Pixels>,
    rows: Vec<Row>,
    selected: Option<usize>,
    focus: FocusHandle,
}

struct FindBar {
    view: ViewId,
    field: Entity<TextField>,
    /// The query that the page was asked to find last.
    query: String,
    /// The index of the current match, and how many there are once the page knows.
    result: Option<(usize, Option<usize>)>,
    _observer: Subscription,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fullscreen {
    /// The page asked for it, and is told when it ends.
    Page(ViewId),
    /// The user asked for it with F11.
    Window,
}

#[derive(Default)]
pub(super) struct Interaction {
    menu: Option<ContextMenu>,
    find: Option<FindBar>,
    /// The last query, which the find bar starts with when it opens again.
    last_query: String,
    hovered_link: Option<(ViewId, String)>,
    fullscreen: Option<Fullscreen>,
    pointer_lock: Option<ViewId>,
}

fn clipboard_item(representations: Vec<ClipboardRepresentation>) -> Option<ClipboardItem> {
    // shortcut: one representation goes to the clipboard, text before an image, as GPUI holds no more; keep them all
    // once GPUI offers other types than text.
    let text = representations
        .iter()
        .find(|representation| representation.mime_type.starts_with("text/plain"));
    if let Some(data) = text.and_then(|representation| representation.data.as_ref()) {
        return Some(ClipboardItem::new_string(String::from_utf8_lossy(data).into_owned()));
    }
    representations.into_iter().find_map(|representation| {
        let format = ImageFormat::from_mime_type(&representation.mime_type)?;
        Some(ClipboardItem::new_image(&Image::from_bytes(
            format,
            representation.data?,
        )))
    })
}

fn clipboard_representations(item: Option<ClipboardItem>) -> Vec<ClipboardRepresentation> {
    let entries = item.map(|item| item.entries().to_vec()).unwrap_or_default();
    entries
        .into_iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::String(string) => Some(ClipboardRepresentation {
                mime_type: "text/plain".to_owned(),
                data: Some(string.text().as_bytes().to_vec()),
            }),
            ClipboardEntry::Image(image) => Some(ClipboardRepresentation {
                mime_type: image.format.mime_type().to_owned(),
                data: Some(image.bytes),
            }),
            ClipboardEntry::ExternalPaths(_) => None,
        })
        .collect()
}

impl Shell {
    pub(super) fn handle_interaction_event(
        &mut self,
        event: InteractionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InteractionEvent::Cursor(view, cursor) => {
                if let Some(index) = self.pane_of(view) {
                    self.panes[index].cursor = cursor;
                    cx.notify();
                }
            }
            InteractionEvent::SetClipboardText(text, ClipboardType::Text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            InteractionEvent::SetClipboardText(text, ClipboardType::Selection) => {
                cx.write_to_primary(ClipboardItem::new_string(text));
            }
            InteractionEvent::InsertClipboardItem(representations) => {
                if let Some(item) = clipboard_item(representations) {
                    cx.write_to_clipboard(item);
                }
            }
            InteractionEvent::ReadClipboard { request_id, read } => match read {
                ClipboardRead::Text(kind) => {
                    let item = match kind {
                        ClipboardType::Text => cx.read_from_clipboard(),
                        ClipboardType::Selection => cx.read_from_primary(),
                    };
                    let text = item.and_then(|item| item.text()).unwrap_or_default();
                    self.hub.answer_clipboard_text(request_id, &text);
                }
                ClipboardRead::Item => {
                    let representations = clipboard_representations(cx.read_from_clipboard());
                    self.hub.answer_clipboard_item(request_id, &representations);
                }
            },
            InteractionEvent::ContextMenu(view, request) => self.open_context_menu(view, &request, window, cx),
            InteractionEvent::FoundInPage {
                view,
                current_match_index,
                total_match_count,
            } => {
                if let Some(find) = self.interaction.find.as_mut().filter(|find| find.view == view) {
                    find.result = Some((current_match_index, total_match_count));
                    cx.notify();
                }
                if self.panes.get(self.active).is_some_and(|pane| pane.view == view)
                    && self.fret.search_highlighted
                {
                    self.fret.search_match_index = Some(current_match_index);
                    self.fret.search_match_total = total_match_count;
                    cx.notify();
                }
            }
            InteractionEvent::LinkHover(view, url) => {
                self.interaction.hovered_link = url.map(|url| (view, url));
                cx.notify();
            }
            InteractionEvent::FullscreenWindow(view) => {
                if !window.is_fullscreen() {
                    window.toggle_fullscreen();
                }
                self.interaction.fullscreen = Some(Fullscreen::Page(view));
                self.hub.set_is_fullscreen(view, true);
                cx.notify();
            }
            InteractionEvent::ExitFullscreenWindow(view) => {
                if self.interaction.fullscreen == Some(Fullscreen::Page(view)) {
                    self.leave_fullscreen(false, window, cx);
                }
            }
            InteractionEvent::PointerLockChange(view, is_locked) => {
                self.interaction.pointer_lock = is_locked.then_some(view);
            }
        }
    }

    /// Whether the tab strip and the toolbar are hidden.
    #[allow(dead_code)]
    pub(super) fn hides_chrome(&self) -> bool {
        self.interaction.fullscreen.is_some()
    }

    pub(super) fn is_fullscreen(&self) -> bool {
        self.interaction.fullscreen.is_some()
    }

    pub(super) fn hovered_link_for(&self, view: ViewId) -> Option<&str> {
        self.interaction
            .hovered_link
            .as_ref()
            .filter(|(v, _)| *v == view)
            .map(|(_, url)| url.as_str())
    }

    pub(super) fn find_match_summary(&self, view: ViewId) -> Option<(usize, usize)> {
        let find = self.interaction.find.as_ref().filter(|find| find.view == view)?;
        let (current, total) = find.result?;
        Some((current, total?))
    }

    pub(super) fn set_fullscreen(&mut self, enable: bool, window: &mut Window, cx: &mut Context<Self>) {
        if enable && self.interaction.fullscreen.is_none() {
            self.toggle_fullscreen(window, cx);
        } else if !enable && self.interaction.fullscreen.is_some() {
            self.leave_fullscreen(true, window, cx);
        }
    }

    /// Leaves fullscreen; a page that is fullscreen is told to leave it unless it is what asked to.
    fn leave_fullscreen(&mut self, tells_page: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Fullscreen::Page(view)) = self.interaction.fullscreen {
            if tells_page {
                self.hub.exit_fullscreen(view);
            }
            self.hub.set_is_fullscreen(view, false);
        }
        self.interaction.fullscreen = None;
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    pub(super) fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.interaction.fullscreen.is_some() {
            self.leave_fullscreen(true, window, cx);
        } else {
            self.interaction.fullscreen = Some(Fullscreen::Window);
            if !window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            cx.notify();
        }
    }

    /// Escape in the page leaves pointer lock and fullscreen. The page gets it too.
    fn escape_in_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(self.active) else {
            return;
        };
        if !pane.focus.is_focused(window) {
            return;
        }
        if let Some(view) = self.interaction.pointer_lock.take() {
            self.hub.exit_pointer_lock(view);
        } else if self.interaction.fullscreen.is_some() {
            self.leave_fullscreen(true, window, cx);
        }
    }

    fn open_context_menu(
        &mut self,
        view: ViewId,
        request: &ContextMenuRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.pane_of(view).map(|index| &self.panes[index]) else {
            return;
        };
        let info = ViewInfo {
            can_navigate_back: pane.state.can_navigate_back,
            can_navigate_forward: pane.state.can_navigate_forward,
        };
        let rows = context_menu::rows(request, &info);
        if rows.is_empty() {
            return;
        }
        // The position is in device pixels in the view.
        let scale = window.scale_factor();
        let position = pane.origin
            + point(
                px(request.widget_position.x as f32 / scale),
                px(request.widget_position.y as f32 / scale),
            );
        self.finish_composition();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.interaction.menu = Some(ContextMenu {
            view,
            id: request.id,
            position,
            rows,
            selected: None,
            focus,
        });
        self.sync_views(window);
        cx.notify();
    }

    fn close_context_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.interaction.menu.take().is_some() {
            self.focus_pane(self.active, window, cx);
            cx.notify();
        }
    }

    fn move_menu_selection(&mut self, distance: isize, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.interaction.menu else {
            return;
        };
        let count = menu.rows.len() as isize;
        let mut index = menu
            .selected
            .map_or(if distance > 0 { -1 } else { count }, |index| index as isize);
        for _ in 0..count {
            index = (index + distance).rem_euclid(count);
            if menu.rows[index as usize].is_enabled() {
                menu.selected = Some(index as usize);
                break;
            }
        }
        cx.notify();
    }

    fn choose_menu_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.interaction.menu else {
            return;
        };
        let (view, id, position) = (menu.view, menu.id, menu.position);
        let Some(Row::Item {
            action: Some(action), ..
        }) = menu.rows.get(index).cloned()
        else {
            return;
        };
        self.close_context_menu(window, cx);
        let hub = &self.hub;
        match action {
            MenuAction::Navigate(target, action) => hub.do_context_menu_navigation_action(view, id, target, action),
            MenuAction::Media(action) => hub.do_context_menu_media_action(view, action),
            MenuAction::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            MenuAction::CopyImage => hub.copy_context_menu_image(view),
            MenuAction::CutSelection => hub.cut_selection(view),
            MenuAction::CopySelection => hub.copy_selection(view),
            MenuAction::Paste { is_plain_text_only } => hub.paste(view, is_plain_text_only),
            MenuAction::SelectAll => hub.select_all(view),
            MenuAction::ReplaceMisspelling(replacement) => hub.replace_context_menu_misspelling(view, &replacement),
            MenuAction::IgnoreMisspelling(word) => hub.ignore_misspelling(view, &word),
            MenuAction::LearnMisspelling(word) => hub.learn_misspelling(view, &word),
            MenuAction::Back => hub.go_back(view),
            MenuAction::Forward => hub.go_forward(view),
            MenuAction::Reload => hub.reload(view),
            // The engine knows the element under the menu once the inspector listens; until then, the accessibility
            // tree finds it.
            MenuAction::Inspect if self.inspector_listens_to(view) => hub.inspect_context_menu_element(view),
            MenuAction::Inspect => {
                let Some(pane) = self.pane_of(view).map(|index| &self.panes[index]) else {
                    return;
                };
                let at = position - pane.origin;
                let node = self
                    .fret
                    .page_bridge
                    .trees
                    .tree(view)
                    .and_then(|tree| tree.hit_test(f32::from(at.x), f32::from(at.y)).map(|node| node.id));
                let request = match node {
                    Some(node) => super::inspector::Request::Inspect(node),
                    None => super::inspector::Request::Show,
                };
                self.request_inspector(view, request, window, cx);
            }
        }
    }

    pub(super) fn open_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        if self.interaction.find.as_ref().is_some_and(|find| find.view != view) {
            self.end_find(window, cx);
        }
        let field = match &self.interaction.find {
            Some(find) => find.field.clone(),
            None => {
                let query = self.interaction.last_query.clone();
                let field = cx.new(|cx| {
                    let mut field = TextField::new(query, cx);
                    field.placeholder = "Find in page";
                    field
                });
                let observer = cx.observe(&field, |shell, field, cx| {
                    shell.find_query_changed(field.read(cx).text.clone())
                });
                self.interaction.find = Some(FindBar {
                    view,
                    field: field.clone(),
                    query: String::new(),
                    result: None,
                    _observer: observer,
                });
                let query = field.read(cx).text.clone();
                self.find_query_changed(query);
                field
            }
        };
        self.finish_composition();
        window.focus(&field.read(cx).focus.clone(), cx);
        self.sync_views(window);
        cx.notify();
    }

    fn find_query_changed(&mut self, query: String) {
        let Some(find) = &mut self.interaction.find else {
            return;
        };
        if find.query == query {
            return;
        }
        find.result = None;
        if query.is_empty() {
            self.hub.find_in_page_end(find.view);
        } else {
            self.hub.find_in_page(find.view, &query);
        }
        find.query.clone_from(&query);
        self.interaction.last_query = query;
    }

    fn find_step(&mut self, is_forward: bool) {
        let Some(find) = self.interaction.find.as_ref().filter(|find| !find.query.is_empty()) else {
            return;
        };
        if is_forward {
            self.hub.find_in_page_next_match(find.view);
        } else {
            self.hub.find_in_page_previous_match(find.view);
        }
    }

    fn end_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = self.interaction.find.take() {
            self.hub.find_in_page_end(find.view);
            self.focus_pane(self.active, window, cx);
            cx.notify();
        }
    }

    pub(super) fn on_interaction_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        root.capture_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape"
                && event.keystroke.modifiers.number_of_modifiers() == 0
                && shell.fret.modal.mode() == crate::contract::Mode::Normal
            {
                shell.escape_in_page(window, cx);
            }
        }))
        .on_action(cx.listener(|shell, _: &FindInPage, window, cx| shell.open_find_bar(window, cx)))
        .on_action(cx.listener(|shell, _: &FindNext, _, _| shell.find_step(true)))
        .on_action(cx.listener(|shell, _: &FindPrevious, _, _| shell.find_step(false)))
        .on_action(cx.listener(|shell, _: &EndFind, window, cx| shell.end_find(window, cx)))
        .on_action(cx.listener(|shell, _: &ZoomIn, _, _| shell.with_active_view(Hub::zoom_in)))
        .on_action(cx.listener(|shell, _: &ZoomOut, _, _| shell.with_active_view(Hub::zoom_out)))
        .on_action(cx.listener(|shell, _: &ResetZoom, _, _| shell.with_active_view(Hub::reset_zoom)))
        .on_action(cx.listener(|shell, _: &ToggleFullscreen, window, cx| shell.toggle_fullscreen(window, cx)))
    }

    pub(super) fn interaction_commands(&self) -> Vec<(&'static str, Command)> {
        vec![
            ("Copy", |shell, _, _| shell.with_active_view(Hub::copy_selection)),
            ("Cut", |shell, _, _| shell.with_active_view(Hub::cut_selection)),
            ("Paste", |shell, _, _| {
                shell.with_active_view(|hub, view| hub.paste(view, false))
            }),
            ("Paste and match style", |shell, _, _| {
                shell.with_active_view(|hub, view| hub.paste(view, true))
            }),
            ("Select all", |shell, _, _| shell.with_active_view(Hub::select_all)),
            ("Undo", |shell, _, _| shell.with_active_view(Hub::undo)),
            ("Redo", |shell, _, _| shell.with_active_view(Hub::redo)),
            ("Find in page", Self::open_find_bar),
            ("Zoom in", |shell, _, _| shell.with_active_view(Hub::zoom_in)),
            ("Zoom out", |shell, _, _| shell.with_active_view(Hub::zoom_out)),
            ("Actual size", |shell, _, _| shell.with_active_view(Hub::reset_zoom)),
            (
                if self.interaction.fullscreen.is_some() {
                    "Exit full screen"
                } else {
                    "Full screen"
                },
                Self::toggle_fullscreen,
            ),
        ]
    }

    #[allow(dead_code)]
    pub(super) fn render_page_indicators(&self, state: &ViewState, cx: &Context<Self>) -> Vec<AnyElement> {
        if (state.zoom_level - 1.0).abs() < 0.005 {
            return Vec::new();
        }
        vec![
            div()
                .id("zoom")
                .flex_none()
                .px(px(6.0))
                .rounded(px(6.0))
                .text_size(px(12.0))
                .text_color(rgb(MUTED))
                .hover(|style| style.bg(rgba(HOVER)))
                .on_click(cx.listener(|shell, _, _, cx| {
                    cx.stop_propagation();
                    shell.with_active_view(Hub::reset_zoom);
                }))
                .child(format!("{}%", (state.zoom_level * 100.0).round()))
                .into_any_element(),
        ]
    }

    /// Where the pane of a view is in the window: its origin, and its size once it has one.
    fn pane_frame(&self, view: ViewId) -> Option<(Point<Pixels>, Point<Pixels>)> {
        let pane = &self.panes[self.pane_of(view)?];
        let (size, scale) = pane.viewport?;
        Some((
            pane.origin,
            point(px(size.width as f32 / scale), px(size.height as f32 / scale)),
        ))
    }

    pub(super) fn render_interaction_overlays(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if let Some((view, url)) = &self.interaction.hovered_link
            && let Some((origin, size)) = self.pane_frame(*view)
        {
            overlays.push(
                div()
                    .absolute()
                    .left(origin.x + px(6.0))
                    .top(origin.y + size.y - px(30.0))
                    .max_w(size.x * 0.6)
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgba(EDGE))
                    .bg(rgb(POP))
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child(div().truncate().child(url.clone()))
                    .into_any_element(),
            );
        }
        if let Some(find) = &self.interaction.find
            && let Some((origin, size)) = self.pane_frame(find.view)
        {
            overlays.push(self.render_find_bar(find, origin.x + size.x, origin.y, cx));
        }
        if let Some(menu) = &self.interaction.menu {
            overlays.push(self.render_context_menu(menu, cx));
        }
        overlays
    }

    fn render_find_bar(&self, find: &FindBar, right: Pixels, top: Pixels, cx: &Context<Self>) -> AnyElement {
        const WIDTH: f32 = 340.0;
        let (count, has_no_matches) = match find.result {
            _ if find.query.is_empty() => (String::new(), false),
            Some((_, Some(0))) => ("No matches".to_owned(), true),
            Some((current, Some(total))) => (format!("{} of {total}", current + 1), false),
            _ => (String::new(), false),
        };
        let button = |id: &'static str, glyph: &'static str, is_enabled: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.0))
                .rounded(px(6.0))
                .text_color(rgb(if is_enabled { ICON } else { DISABLED }))
                .when(is_enabled, |button| button.hover(|style| style.bg(rgba(HOVER))))
                .child(glyph)
        };
        let can_step = !find.query.is_empty() && !has_no_matches;
        div()
            .key_context("FindBar")
            .absolute()
            .left(right - px(WIDTH + 12.0))
            .top(top + px(8.0))
            .w(px(WIDTH))
            .h(px(40.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .px(px(4.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(rgba(EDGE))
            .bg(rgb(POP))
            .shadow_lg()
            .occlude()
            .child(div().flex_1().min_w_0().child(find.field.clone()))
            .child(
                div()
                    .flex_none()
                    .px(px(6.0))
                    .text_size(px(12.0))
                    .text_color(rgb(if has_no_matches { NO_MATCHES } else { MUTED }))
                    .child(count),
            )
            .child(
                button("find-previous", "↑", can_step).on_click(cx.listener(|shell, _, _, _| shell.find_step(false))),
            )
            .child(button("find-next", "↓", can_step).on_click(cx.listener(|shell, _, _, _| shell.find_step(true))))
            .child(
                button("find-close", "✕", true)
                    .on_click(cx.listener(|shell, _, window, cx| shell.end_find(window, cx))),
            )
            .into_any_element()
    }

    fn render_context_menu(&self, menu: &ContextMenu, cx: &Context<Self>) -> AnyElement {
        let theme = {
            use crate::contract::ConfigAccess as _;
            self.fret.app.borrow().config.theme()
        };
        let font = theme.font("contextmenu");
        let rows = menu.rows.iter().enumerate().map(|(index, row)| match row {
            Row::Separator => div()
                .mx(px(4.0))
                .my(px(4.0))
                .h(px(1.0))
                .bg(color_with_alpha(theme.frame_border, 0.8))
                .into_any_element(),
            Row::Item {
                label,
                shortcut,
                action,
            } => {
                let is_enabled = action.is_some();
                div()
                    .id(index)
                    .flex()
                    .items_center()
                    .gap(px(24.0))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .map(|row| super::theme::with_font(row, &font))
                    .text_color(color(if is_enabled { theme.text } else { theme.disabled }))
                    .when(is_enabled && menu.selected == Some(index), |row| {
                        row.bg(color(theme.completion_selected_bg))
                    })
                    .when(is_enabled && menu.selected != Some(index), |row| {
                        row.hover(|style| style.bg(color(theme.hover)))
                    })
                    .when(is_enabled, |row| {
                        row.on_click(cx.listener(move |shell, _, window, cx| shell.choose_menu_row(index, window, cx)))
                    })
                    .child(div().flex_1().truncate().child(label.clone()))
                    .children(shortcut.map(|shortcut| div().text_color(color(theme.muted)).child(shortcut)))
                    .into_any_element()
            }
        });
        let close = || cx.listener(|shell, _: &MouseDownEvent, window, cx| shell.close_context_menu(window, cx));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, close())
            .on_mouse_down(MouseButton::Right, close())
            .on_mouse_down(MouseButton::Middle, close())
            .child(deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(4.0))
                    .child(
                        div()
                            .track_focus(&menu.focus)
                            .key_context("ContextMenu")
                            .on_action(cx.listener(|shell, _: &Previous, _, cx| shell.move_menu_selection(-1, cx)))
                            .on_action(cx.listener(|shell, _: &Next, _, cx| shell.move_menu_selection(1, cx)))
                            .on_action(cx.listener(|shell, _: &Confirm, window, cx| {
                                if let Some(index) = shell.interaction.menu.as_ref().and_then(|menu| menu.selected) {
                                    shell.choose_menu_row(index, window, cx);
                                }
                            }))
                            .on_action(
                                cx.listener(|shell, _: &Dismiss, window, cx| shell.close_context_menu(window, cx)),
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .flex()
                            .flex_col()
                            .min_w(px(220.0))
                            .max_w(px(360.0))
                            .p(px(6.0))
                            .rounded(px(theme.overlay_radius.max(8.0)))
                            .border_1()
                            .border_color(color(theme.overlay_border))
                            .bg(color(theme.overlay_bg))
                            .shadow_lg()
                            .children(rows),
                    ),
            ))
            .into_any_element()
    }
}
