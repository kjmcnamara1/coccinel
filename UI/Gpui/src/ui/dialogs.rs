/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The dialogs and pickers that pages ask for. A dialog belongs to its page: it covers only that page's pane, which it
//! keeps from the pointer and the keyboard until it is answered, and the rest of the window goes on working.

mod select;

use std::path::Path;
use std::time::UNIX_EPOCH;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, FontWeight, KeyBinding, MouseButton, PathPromptOptions, Window,
    actions, div, px, rgb, rgba,
};
use libipc_rust::wire::File;

use super::Shell;
use super::keys::{Backspace, Confirm, Delete, Dismiss, End, Home, Left, Right, SelectAll};
use super::palette::Command;
use super::text_field::TextField;
use super::theme::*;
use crate::hub::{DialogsEvent, Origin, Request, SelectedFile};
use crate::types::ViewId;

actions!(dialog, [NextControl, PreviousControl, Press]);

pub(super) fn bind_keys(cx: &mut App) {
    let dialog = Some("Dialog");
    let button = Some("DialogButton");
    cx.bind_keys([
        KeyBinding::new("tab", NextControl, dialog),
        KeyBinding::new("shift-tab", PreviousControl, dialog),
        KeyBinding::new("enter", Confirm, dialog),
        KeyBinding::new("escape", Dismiss, dialog),
        KeyBinding::new("enter", Press, button),
        KeyBinding::new("space", Press, button),
        // The text fields of dialogs edit with the keys of the palette's.
        KeyBinding::new("backspace", Backspace, dialog),
        KeyBinding::new("delete", Delete, dialog),
        KeyBinding::new("left", Left, dialog),
        KeyBinding::new("right", Right, dialog),
        KeyBinding::new("home", Home, dialog),
        KeyBinding::new("end", End, dialog),
        KeyBinding::new("ctrl-a", SelectAll, dialog),
    ]);
    select::bind_keys(cx);
}

const DIALOG_WIDTH: f32 = 440.0;
const DIALOG_MARGIN: f32 = 24.0;
const MAX_MESSAGE_HEIGHT: f32 = 240.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Alert,
    Confirm,
    Prompt,
    BeforeUnload,
}

/// A JavaScript dialog, or the question whether to leave a page.
struct PageDialog {
    view: ViewId,
    request_id: u64,
    kind: Kind,
    title: String,
    message: String,
    field: Option<Entity<TextField>>,
    accept: FocusHandle,
    cancel: Option<FocusHandle>,
}

impl PageDialog {
    /// The controls in the order that Tab goes through them.
    fn controls(&self, cx: &App) -> Vec<FocusHandle> {
        let field = self.field.as_ref().map(|field| field.read(cx).focus.clone());
        field
            .into_iter()
            .chain([self.accept.clone()])
            .chain(self.cancel.clone())
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Dialogs {
    /// A page asks one thing at a time.
    pages: Vec<PageDialog>,
    select: Option<select::OpenSelect>,
    /// The request that the file chooser of the desktop answers.
    file_picker: Option<u64>,
}

/// What the title of a JavaScript dialog says about who asks: the site of the page, or else the frame of another one.
fn dialog_title(origin: Option<&Origin>, page_url: &str) -> String {
    let Some(origin) = origin else {
        return "This document says".to_owned();
    };
    let is_of_the_page = page_url
        .strip_prefix(&origin.serialization)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']));
    if is_of_the_page {
        format!("{} says", origin.host)
    } else {
        format!("Frame from {} says", origin.serialization)
    }
}

fn selected_file(path: &Path) -> Option<SelectedFile> {
    let file = std::fs::File::open(path)
        .inspect_err(|error| eprintln!("Could not open {}: {error}", path.display()))
        .ok()?;
    let metadata = file.metadata().ok()?;
    if metadata.is_dir() {
        return None;
    }
    let last_modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|since_epoch| i64::try_from(since_epoch.as_millis()).ok());
    Some(SelectedFile {
        name: path.file_name()?.to_string_lossy().into_owned(),
        file: File(file.into()),
        last_modified,
    })
}

impl Shell {
    pub(super) fn handle_dialogs_event(&mut self, event: DialogsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            DialogsEvent::Ask {
                view,
                request_id,
                request,
            } => match request {
                Request::Select(menu) => self.open_select(view, request_id, menu, window, cx),
                Request::Files { multiple } => self.pick_files(request_id, multiple, cx),
                request => self.open_page_dialog(view, request_id, request, window, cx),
            },
            DialogsEvent::UpdateSelect(view, menu) => self.update_select(view, menu, cx),
            DialogsEvent::SetPromptText(view, text) => self.set_prompt_text(view, text, window, cx),
            DialogsEvent::Accept(view) => self.finish_page_dialog(view, true, window, cx),
            DialogsEvent::Dismiss(view) => self.finish_page_dialog(view, false, window, cx),
            DialogsEvent::Withdraw(request_id) => {
                self.dialogs.file_picker.take_if(|id| *id == request_id);
                let view = if let Some(index) = self
                    .dialogs
                    .pages
                    .iter()
                    .position(|dialog| dialog.request_id == request_id)
                {
                    Some(self.dialogs.pages.remove(index).view)
                } else {
                    self.dialogs
                        .select
                        .take_if(|select| select.request_id == request_id)
                        .map(|select| select.view)
                };
                if let Some(view) = view {
                    self.return_focus(view, window, cx);
                }
            }
        }
    }

    pub(super) fn on_dialogs_actions(&self, root: Div, _: &Context<Self>) -> Div {
        root
    }

    pub(super) fn dialogs_commands(&self) -> Vec<(&'static str, Command)> {
        Vec::new()
    }

    /// What has the keyboard while the page of the view is active: its dialog or its select menu, if it has one.
    pub(super) fn dialog_focus(&self, view: ViewId, cx: &App) -> Option<FocusHandle> {
        if let Some(select) = self.dialogs.select.as_ref().filter(|select| select.view == view) {
            return Some(select.focus.clone());
        }
        let dialog = self.dialogs.pages.iter().find(|dialog| dialog.view == view)?;
        dialog.controls(cx).into_iter().next()
    }

    /// Gives the keyboard to what the page of the view has now, if it is the active one.
    fn take_focus(&mut self, view: ViewId, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane_of(view) == Some(self.active) {
            self.finish_composition();
            self.focus_pane(self.active, window, cx);
        }
    }

    fn return_focus(&mut self, view: ViewId, window: &mut Window, cx: &mut Context<Self>) {
        self.take_focus(view, window, cx);
        cx.notify();
    }

    fn open_page_dialog(
        &mut self,
        view: ViewId,
        request_id: u64,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The Hub withdraws a dialog before it asks another, so one that is still open is answered as dismissed.
        self.finish_page_dialog(view, false, window, cx);
        let page_url = self
            .pane_of(view)
            .map(|index| self.panes[index].state.url.clone())
            .unwrap_or_default();
        let (kind, title, message, default_value) = match request {
            Request::Alert { origin, message } => {
                (Kind::Alert, dialog_title(origin.as_ref(), &page_url), message, None)
            }
            Request::Confirm { origin, message } => {
                (Kind::Confirm, dialog_title(origin.as_ref(), &page_url), message, None)
            }
            Request::Prompt {
                origin,
                message,
                default_value,
            } => (
                Kind::Prompt,
                dialog_title(origin.as_ref(), &page_url),
                message,
                Some(default_value),
            ),
            Request::BeforeUnload { source } => (
                Kind::BeforeUnload,
                source,
                "Leave this page? Your changes may not be saved.".to_owned(),
                None,
            ),
            Request::Select(_) | Request::Files { .. } => unreachable!("not a dialog of the page"),
        };
        // shortcut: no "Do not let this site show more dialogs" choice, add it with per-document dialog counting.
        self.dialogs.pages.push(PageDialog {
            view,
            request_id,
            kind,
            title,
            message,
            field: default_value.map(|text| cx.new(|cx| TextField::new(text, cx))),
            accept: cx.focus_handle(),
            cancel: (kind != Kind::Alert).then(|| cx.focus_handle()),
        });
        if self.pane_of(view).is_none() {
            self.finish_page_dialog(view, false, window, cx);
            return;
        }
        self.take_focus(view, window, cx);
        cx.notify();
    }

    fn set_prompt_text(&mut self, view: ViewId, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialogs.pages.iter_mut().find(|dialog| dialog.view == view) else {
            return;
        };
        let Some(field) = &mut dialog.field else {
            return;
        };
        let had_focus = field.read(cx).focus.is_focused(window);
        *field = cx.new(|cx| TextField::new(text, cx));
        if had_focus {
            window.focus(&field.read(cx).focus.clone(), cx);
        }
        cx.notify();
    }

    /// Answers the dialog of the page with its accept or its cancel button.
    fn finish_page_dialog(&mut self, view: ViewId, accepted: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.dialogs.pages.iter().position(|dialog| dialog.view == view) else {
            return;
        };
        let dialog = self.dialogs.pages.remove(index);
        let hub = &self.hub;
        match dialog.kind {
            Kind::Alert => hub.answer_alert(dialog.request_id),
            Kind::Confirm => hub.answer_confirm(dialog.request_id, accepted),
            Kind::Prompt => {
                let text = dialog.field.as_ref().map(|field| field.read(cx).text.clone());
                hub.answer_prompt(dialog.request_id, text.as_deref().filter(|_| accepted));
            }
            Kind::BeforeUnload => hub.answer_before_unload(dialog.request_id, accepted),
        }
        self.return_focus(view, window, cx);
    }

    fn move_dialog_focus(&mut self, view: ViewId, distance: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialogs.pages.iter().find(|dialog| dialog.view == view) else {
            return;
        };
        let controls = dialog.controls(cx);
        let current = controls
            .iter()
            .position(|control| control.is_focused(window))
            .unwrap_or(0);
        let next = (current as isize + distance).rem_euclid(controls.len() as isize) as usize;
        window.focus(&controls[next], cx);
        cx.notify();
    }

    fn pick_files(&mut self, request_id: u64, multiple: bool, cx: &mut Context<Self>) {
        // The desktop's file chooser portal is a window of its own, so it does not cover the page.
        // shortcut: a withdrawn request leaves the chooser open and drops its answer, close it with the portal's
        // request handle once GPUI exposes one.
        self.dialogs.file_picker = Some(request_id);
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple,
            prompt: None,
        });
        cx.spawn(async move |shell, cx| {
            let paths = match paths.await {
                Ok(Ok(paths)) => paths.unwrap_or_default(),
                Ok(Err(error)) => {
                    eprintln!("Could not ask which files to upload: {error:#}");
                    Vec::new()
                }
                Err(_) => Vec::new(),
            };
            let files: Vec<_> = paths.iter().filter_map(|path| selected_file(path)).collect();
            let _ = shell.update(cx, |shell, _| {
                if shell.dialogs.file_picker.take_if(|id| *id == request_id).is_some() {
                    shell.hub.answer_file_picker(request_id, &files);
                }
            });
        })
        .detach();
    }

    /// Above the panes, below the palette.
    pub(super) fn render_dialogs(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut elements: Vec<AnyElement> = self
            .dialogs
            .pages
            .iter()
            .filter_map(|dialog| self.render_page_dialog(dialog, window, cx))
            .collect();
        elements.extend(self.render_select(window, cx));
        elements
    }

    fn render_page_dialog(&self, dialog: &PageDialog, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = self.pane_of(dialog.view)?;
        let pane = &self.panes[index];
        let (size, scale) = pane.viewport.filter(|_| pane.is_visible)?;
        let (width, height) = (size.width as f32 / scale, size.height as f32 / scale);
        let view = dialog.view;
        let button = |label: &'static str, focus: &FocusHandle, accepted: bool, cx: &mut Context<Self>| {
            let is_focused = focus.is_focused(window);
            div()
                .id(label)
                .key_context("DialogButton")
                .track_focus(focus)
                .on_action(
                    cx.listener(move |shell, _: &Press, window, cx| {
                        shell.finish_page_dialog(view, accepted, window, cx)
                    }),
                )
                .on_click(cx.listener(move |shell, _, window, cx| shell.finish_page_dialog(view, accepted, window, cx)))
                .flex()
                .items_center()
                .h(px(28.0))
                .px(px(14.0))
                .rounded(px(7.0))
                .border_2()
                .border_color(if is_focused { rgb(TEXT) } else { rgba(0) })
                .when(accepted, |button| button.bg(rgb(ACCENT)))
                .when(!accepted, |button| button.bg(rgba(FIELD)))
                .child(label)
        };
        let (accept_label, cancel_label) = match dialog.kind {
            Kind::BeforeUnload => ("Leave", "Stay"),
            _ => ("OK", "Cancel"),
        };
        let cancel = dialog
            .cancel
            .as_ref()
            .map(|focus| button(cancel_label, focus, false, cx));
        let accept = button(accept_label, &dialog.accept, true, cx);
        Some(
            div()
                .absolute()
                .left(pane.origin.x)
                .top(pane.origin.y)
                .w(px(width))
                .h(px(height))
                .bg(rgba(SCRIM))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |shell, _, window, cx| {
                        if let Some(index) = shell.pane_of(view) {
                            shell.focus_pane(index, window, cx);
                        }
                    }),
                )
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .key_context("Dialog")
                        .on_action(cx.listener(move |shell, _: &Confirm, window, cx| {
                            shell.finish_page_dialog(view, true, window, cx)
                        }))
                        .on_action(cx.listener(move |shell, _: &Dismiss, window, cx| {
                            shell.finish_page_dialog(view, false, window, cx)
                        }))
                        .on_action(cx.listener(move |shell, _: &NextControl, window, cx| {
                            shell.move_dialog_focus(view, 1, window, cx)
                        }))
                        .on_action(cx.listener(move |shell, _: &PreviousControl, window, cx| {
                            shell.move_dialog_focus(view, -1, window, cx)
                        }))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .w(px(DIALOG_WIDTH.min(width - 2.0 * DIALOG_MARGIN).max(0.0)))
                        .p(px(20.0))
                        .rounded_b(px(12.0))
                        .border_1()
                        .border_t_0()
                        .border_color(rgba(EDGE))
                        .bg(rgb(POP))
                        .shadow_lg()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .truncate()
                                .child(dialog.title.clone()),
                        )
                        .when(!dialog.message.is_empty(), |panel| {
                            panel.child(
                                div()
                                    .id("message")
                                    .max_h(px(MAX_MESSAGE_HEIGHT))
                                    .overflow_y_scroll()
                                    .text_color(rgb(ICON))
                                    .child(dialog.message.clone()),
                            )
                        })
                        .children(dialog.field.clone())
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.0))
                                .text_color(rgb(TEXT))
                                .children(cancel)
                                .child(accept),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(serialization: &str, host: &str) -> Origin {
        Origin {
            serialization: serialization.to_owned(),
            host: host.to_owned(),
        }
    }

    #[test]
    fn dialog_titles() {
        let site = origin("https://example.com", "example.com");
        assert_eq!(dialog_title(Some(&site), "https://example.com/a?b"), "example.com says");
        assert_eq!(dialog_title(Some(&site), "https://example.com"), "example.com says");
        assert_eq!(
            dialog_title(Some(&site), "https://example.com.evil.test/"),
            "Frame from https://example.com says"
        );
        assert_eq!(
            dialog_title(Some(&origin("http://localhost:8080", "localhost")), "http://localhost/"),
            "Frame from http://localhost:8080 says"
        );
        assert_eq!(dialog_title(None, "about:blank"), "This document says");
    }
}
