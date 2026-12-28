/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The dialogs and pickers that pages ask for. A dialog belongs to its page: it covers only that page's pane, which it
//! keeps from the pointer and the keyboard until it is answered, and the rest of the window goes on working.

mod select;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, FontWeight, KeyBinding, MouseButton, PathPromptOptions, Pixels,
    Point, SharedString, Task, Window, actions, div, point, px, rgb, rgba,
};
use libipc_rust::wire::File;

use super::Shell;
use super::chrome::PAGE_PROMPT;
use super::keys::{Backspace, Confirm, Delete, Dismiss, End, Home, Left, Right, SelectAll};
use super::palette::Command;
use super::text_field::TextField;
use super::theme::*;
use crate::hub::{DialogsEvent, Origin, PermissionRequest, Request, SelectedFile};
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
    Authentication,
    ExternalUrl,
    Permission,
    /// That the system keeps the browser from a feature that a site asks for. Nothing to answer but that it was seen.
    PermissionNotice,
    Date,
    /// No request: the answer goes to the view as color picker updates.
    Color,
    /// No request and no page: what the browser tells the user, shown over the active page.
    Notice,
}

/// Web::Permissions::PromptOutcome
const PERMISSION_ALLOW_ALWAYS: u8 = 0;
const PERMISSION_DISMISSED: u8 = 3;

/// How long a tooltip waits for the pointer to stay, and how long a validation message stays.
const TOOLTIP_DELAY: Duration = Duration::from_millis(600);
const VALIDATION_DURATION: Duration = Duration::from_secs(5);

/// A JavaScript dialog, or the question whether to leave a page.
struct PageDialog {
    view: ViewId,
    request_id: u64,
    kind: Kind,
    title: String,
    message: String,
    field: Option<Entity<TextField>>,
    password: Option<Entity<TextField>>,
    accept: FocusHandle,
    cancel: Option<FocusHandle>,
    accept_label: SharedString,
    cancel_label: &'static str,
}

impl PageDialog {
    /// The controls in the order that Tab goes through them.
    fn controls(&self, cx: &App) -> Vec<FocusHandle> {
        let fields = [&self.field, &self.password];
        let fields = fields.into_iter().flatten().map(|field| field.read(cx).focus.clone());
        // Opening another application is never the default: Enter on the first control declines it, as in Qt.
        let buttons = if self.kind == Kind::ExternalUrl {
            [self.cancel.clone(), Some(self.accept.clone())]
        } else {
            [Some(self.accept.clone()), self.cancel.clone()]
        };
        fields.chain(buttons.into_iter().flatten()).collect()
    }
}

#[derive(Default)]
pub(super) struct Dialogs {
    /// A page asks one thing at a time.
    pages: Vec<PageDialog>,
    select: Option<select::OpenSelect>,
    /// The request that the file chooser of the desktop answers.
    file_picker: Option<u64>,
    /// What the browser tells while the active page has a dialog of its own, to show once it closes.
    notices: VecDeque<String>,
    validation: Option<Bubble>,
    tooltip: Option<Bubble>,
}

/// Text near a point of a page: a validation message or a tooltip, which shows once `at` is known.
struct Bubble {
    view: ViewId,
    text: String,
    at: Option<Point<Pixels>>,
    _timer: Task<()>,
}

/// What a sign-in dialog says about who asks, from the URL that needs the credentials.
fn authentication_text(url: &str, page_url: &str, navigates_top_level: bool) -> (String, String) {
    let origin_of = |url: &str| {
        let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        format!("{scheme}://{}", host.rsplit('@').next().unwrap_or(host))
    };
    let origin = origin_of(url);
    let mut message = if navigates_top_level || origin == origin_of(page_url) {
        "This site is asking you to sign in.".to_owned()
    } else {
        format!("{origin} is asking you to sign in.")
    };
    // shortcut: only https counts as secure here, use Web::SecureContexts' rules once the Hub says.
    if !url.starts_with("https://") {
        message.push_str(" Your connection to this site is not private.");
    }
    (origin, message)
}

/// What the feature of a permission prompt lets a site do, after "wants to".
fn permission_feature(name: u8) -> &'static str {
    match name {
        0 => "use your camera",
        1 => "know your location",
        2 => "use your microphone",
        _ => "send you notifications",
    }
}

fn permission_text(request: &PermissionRequest) -> (String, String) {
    let feature = permission_feature(request.name);
    if request.kind == 1 {
        return (
            format!("Coccinel cannot {feature}"),
            format!("Your system's privacy settings do not let Coccinel {feature}."),
        );
    }
    let requester = if request.is_file {
        "This file".to_owned()
    } else {
        request.origin().map_or("This page".to_owned(), |origin| {
            origin
                .serialization
                .split_once("://")
                .map_or(origin.host.clone(), |(_, host)| host.to_owned())
        })
    };
    let hint = if request.show_os_hint {
        format!("Your system will then ask you to let Coccinel {feature}.")
    } else {
        String::new()
    };
    (format!("{requester} wants to {feature}"), hint)
}

/// The text of a color for its field, without its alpha.
fn color_text(argb: u32) -> String {
    format!("#{:06x}", argb & 0xff_ffff)
}

/// A color from "#rgb" or "#rrggbb", opaque, as 0xAARRGGBB.
fn parse_color(text: &str) -> Option<u32> {
    let hex = text.trim().strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    let rgb = match hex.len() {
        3 => (value >> 8 & 0xf) * 0x11_0000 + (value >> 4 & 0xf) * 0x1100 + (value & 0xf) * 0x11,
        6 => value,
        _ => return None,
    };
    Some(0xff00_0000 | rgb)
}

/// The form of the value of a date or time input, for its field's placeholder.
fn date_format(input_type: &str) -> &'static str {
    match input_type {
        "time" => "HH:MM",
        "month" => "YYYY-MM",
        "week" => "YYYY-Www",
        "datetime-local" => "YYYY-MM-DDTHH:MM",
        _ => "YYYY-MM-DD",
    }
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
                Request::DownloadPath(file) => self.ask_for_download_path(request_id, file, cx),
                Request::Prompt {
                    message, default_value, ..
                } if message == PAGE_PROMPT && self.is_builtin_page(view) => {
                    self.answer_page_request(view, request_id, &default_value, window, cx);
                }
                request => self.open_page_dialog(view, request_id, request, window, cx),
            },
            DialogsEvent::ColorPicker(view, color) => self.open_page_dialog(view, 0, Request::Color(color), window, cx),
            DialogsEvent::Notice(text) => {
                // shortcut: no "Open folder" button for a finished download, add one with cx.open_with_system().
                self.dialogs.notices.push_back(text);
                self.show_notice(window, cx);
            }
            DialogsEvent::Validation(view, (x, y), text) => {
                let at = self.pane_of(view).and_then(|index| {
                    let pane = &self.panes[index];
                    let (_, scale) = pane.viewport?;
                    Some(pane.origin + point(px(x as f32 / scale), px(y as f32 / scale)))
                });
                let timer = cx.spawn(async move |shell, cx| {
                    cx.background_executor().timer(VALIDATION_DURATION).await;
                    let _ = shell.update(cx, |shell, cx| {
                        shell.dialogs.validation = None;
                        cx.notify();
                    });
                });
                self.dialogs.validation = Some(Bubble {
                    view,
                    text,
                    at,
                    _timer: timer,
                });
                cx.notify();
            }
            DialogsEvent::Tooltip(view, Some(text)) => {
                let timer = cx.spawn_in(window, async move |shell, cx| {
                    cx.background_executor().timer(TOOLTIP_DELAY).await;
                    let _ = cx.update(|window, cx| {
                        shell.update(cx, |shell, cx| {
                            if let Some(tooltip) = &mut shell.dialogs.tooltip {
                                tooltip.at = Some(window.mouse_position());
                                cx.notify();
                            }
                        })
                    });
                });
                self.dialogs.tooltip = Some(Bubble {
                    view,
                    text,
                    at: None,
                    _timer: timer,
                });
            }
            DialogsEvent::Tooltip(_, None) => {
                if self.dialogs.tooltip.take().is_some() {
                    cx.notify();
                }
            }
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
        let mut password = None;
        let mut labels = ("OK".into(), "Cancel");
        let mut placeholder = "";
        let mut shown_permission = None;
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
            Request::BeforeUnload { source } => {
                labels = ("Leave".into(), "Stay");
                (
                    Kind::BeforeUnload,
                    source,
                    "Leave this page? Your changes may not be saved.".to_owned(),
                    None,
                )
            }
            Request::Authentication {
                url,
                navigates_top_level,
            } => {
                let (title, message) = authentication_text(&url, &page_url, navigates_top_level);
                labels = ("Sign In".into(), "Cancel");
                placeholder = "Username";
                password = Some(cx.new(|cx| {
                    let mut field = TextField::new(String::new(), cx);
                    field.placeholder = "Password";
                    field.is_masked = true;
                    field
                }));
                (Kind::Authentication, title, message, Some(String::new()))
            }
            Request::ExternalUrl {
                url,
                initiator,
                application,
            } => {
                let initiator = initiator.map_or("This page".to_owned(), |origin| origin.serialization);
                let scheme = url.split_once(':').map_or(url.as_str(), |(scheme, _)| scheme);
                let (title, name) = if application.is_empty() {
                    ("Open external application?".to_owned(), "another application")
                } else {
                    (format!("Open {application}?"), application.as_str())
                };
                let message = format!("{initiator} wants to open a {scheme} link with {name}.\nURL: {url}");
                labels = (
                    if application.is_empty() {
                        "Open".into()
                    } else {
                        format!("Open {application}").into()
                    },
                    "Cancel",
                );
                (Kind::ExternalUrl, title, message, None)
            }
            Request::Permission(request) => {
                let (title, message) = permission_text(&request);
                let kind = if request.kind == 1 {
                    labels = ("OK".into(), "");
                    Kind::PermissionNotice
                } else {
                    // shortcut: no "Never allow" or "Allow this time", add them with a third answer of the dialog.
                    labels = ("Allow".into(), "Not now");
                    Kind::Permission
                };
                shown_permission = Some(request);
                (kind, title, message, None)
            }
            Request::Date {
                input_type,
                value,
                minimum,
                maximum,
            } => {
                // shortcut: the value is typed in the form of the input, add a calendar when the date picker matters.
                placeholder = date_format(&input_type);
                let range = match (minimum.is_empty(), maximum.is_empty()) {
                    (true, true) => String::new(),
                    (false, true) => format!("From {minimum}."),
                    (true, false) => format!("Until {maximum}."),
                    (false, false) => format!("From {minimum} until {maximum}."),
                };
                (
                    Kind::Date,
                    format!("Choose a {}", input_type.replace('-', " ")),
                    range,
                    Some(value),
                )
            }
            Request::Color(color) => {
                // shortcut: the color is typed in hex and goes to the page once, add a palette and live updates.
                placeholder = "#rrggbb";
                (
                    Kind::Color,
                    "Choose a color".to_owned(),
                    String::new(),
                    Some(color_text(color)),
                )
            }
            Request::Notice(text) => {
                labels = ("OK".into(), "");
                (Kind::Notice, "Coccinel".to_owned(), text, None)
            }
            Request::Select(_) | Request::Files { .. } | Request::DownloadPath(_) => {
                unreachable!("not a dialog of the page")
            }
        };
        // shortcut: no "Do not let this site show more dialogs" choice, add it with per-document dialog counting.
        self.dialogs.pages.push(PageDialog {
            view,
            request_id,
            kind,
            title,
            message,
            field: default_value.map(|text| {
                cx.new(|cx| {
                    let mut field = TextField::new(text, cx);
                    field.placeholder = placeholder;
                    field
                })
            }),
            password,
            accept: cx.focus_handle(),
            cancel: (!matches!(kind, Kind::Alert | Kind::PermissionNotice | Kind::Notice)).then(|| cx.focus_handle()),
            accept_label: labels.0,
            cancel_label: labels.1,
        });
        if let Some(request) = shown_permission {
            self.hub.did_show_permission_prompt(view, &request);
        }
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
            Kind::Authentication => {
                let text = |field: &Option<Entity<TextField>>| {
                    field
                        .as_ref()
                        .map(|field| field.read(cx).text.clone())
                        .unwrap_or_default()
                };
                let (username, password) = (text(&dialog.field), text(&dialog.password));
                hub.answer_authentication(dialog.request_id, accepted.then_some((&username, &password)));
            }
            Kind::ExternalUrl => hub.answer_external_url(dialog.request_id, accepted),
            Kind::Permission => hub.answer_permission(
                dialog.request_id,
                if accepted {
                    PERMISSION_ALLOW_ALWAYS
                } else {
                    PERMISSION_DISMISSED
                },
            ),
            Kind::PermissionNotice => hub.answer_permission(dialog.request_id, PERMISSION_DISMISSED),
            Kind::Date => {
                let text = dialog.field.as_ref().map(|field| field.read(cx).text.clone());
                hub.answer_date_picker(dialog.request_id, text.as_deref().filter(|_| accepted));
            }
            Kind::Color => {
                let text = dialog.field.as_ref().map(|field| field.read(cx).text.clone());
                let color = text.as_deref().and_then(parse_color).filter(|_| accepted);
                hub.color_picker_update(view, color, true);
            }
            Kind::Notice => {}
        }
        self.return_focus(view, window, cx);
        self.show_notice(window, cx);
    }

    /// Shows the next notice over the active page, unless that page has a dialog of its own.
    fn show_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        if self.dialogs.pages.iter().any(|dialog| dialog.view == view) {
            return;
        }
        if let Some(text) = self.dialogs.notices.pop_front() {
            self.open_page_dialog(view, 0, Request::Notice(text), window, cx);
        }
    }

    fn ask_for_download_path(&mut self, request_id: u64, file: String, cx: &mut Context<Self>) {
        let (configured_dir, should_prompt) = {
            let app = self.riptide.app.borrow();
            let raw = app.config.get_str("downloads.location.directory").trim();
            let dir = (!raw.is_empty()).then(|| match (raw.strip_prefix("~/"), std::env::var_os("HOME")) {
                (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
                _ => PathBuf::from(raw),
            });
            let prompt = app.config.get_bool("downloads.location.prompt");
            (dir, prompt)
        };
        let suggested = PathBuf::from(&file);
        let directory = configured_dir
            .or_else(|| {
                suggested
                    .parent()
                    .filter(|_| suggested.is_absolute())
                    .map(Path::to_path_buf)
            })
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("/"));
        let name = suggested.file_name().map(|name| name.to_string_lossy().into_owned());
        if !should_prompt {
            let dest = directory.join(name.as_deref().unwrap_or("download"));
            self.hub.answer_download_path(request_id, Some(&dest));
            return;
        }
        let path = cx.prompt_for_new_path(&directory, name.as_deref());
        cx.spawn(async move |shell, cx| {
            let path = match path.await {
                Ok(Ok(path)) => path,
                Ok(Err(error)) => {
                    eprintln!("Could not ask where to save {file}: {error:#}");
                    None
                }
                Err(_) => None,
            };
            let _ = shell.update(cx, |shell, _| {
                shell.hub.answer_download_path(request_id, path.as_deref())
            });
        })
        .detach();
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
        elements.extend(self.render_bubble(self.dialogs.validation.as_ref(), window, true));
        elements.extend(self.render_bubble(self.dialogs.tooltip.as_ref(), window, false));
        elements
    }

    /// A validation message hangs below its point; a tooltip sits below and right of the pointer.
    fn render_bubble(&self, bubble: Option<&Bubble>, window: &Window, is_validation: bool) -> Option<AnyElement> {
        let bubble = bubble?;
        let at = bubble.at?;
        let pane = &self.panes[self.pane_of(bubble.view)?];
        if !pane.is_visible || self.dialogs.pages.iter().any(|dialog| dialog.view == bubble.view) {
            return None;
        }
        const MAX_WIDTH: f32 = 320.0;
        let window_width = f32::from(window.viewport_size().width);
        let offset = if is_validation {
            point(px(0.0), px(6.0))
        } else {
            point(px(12.0), px(20.0))
        };
        let at = at + offset;
        let left = f32::from(at.x).min(window_width - MAX_WIDTH).max(0.0);
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(at.y)
                .max_w(px(MAX_WIDTH))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(rgba(EDGE))
                .bg(rgb(POP))
                .shadow_md()
                .text_size(px(12.0))
                .text_color(rgb(TEXT))
                .when(is_validation, |bubble| bubble.border_color(rgb(ACCENT)))
                .child(bubble.text.clone())
                .into_any_element(),
        )
    }

    fn render_page_dialog(&self, dialog: &PageDialog, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = self.pane_of(dialog.view)?;
        let pane = &self.panes[index];
        let (size, scale) = pane.viewport.filter(|_| pane.is_visible)?;
        let (width, height) = (size.width as f32 / scale, size.height as f32 / scale);
        let view = dialog.view;
        let button = |label: SharedString, focus: &FocusHandle, accepted: bool, cx: &mut Context<Self>| {
            let is_focused = focus.is_focused(window);
            div()
                .id(if accepted { "accept" } else { "cancel" })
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
        let cancel = dialog
            .cancel
            .as_ref()
            .map(|focus| button(dialog.cancel_label.into(), focus, false, cx));
        let accept = button(dialog.accept_label.clone(), &dialog.accept, true, cx);
        let swatch = dialog
            .field
            .as_ref()
            .filter(|_| dialog.kind == Kind::Color)
            .and_then(|field| parse_color(&field.read(cx).text))
            .map(|color| {
                div()
                    .flex_none()
                    .size(px(32.0))
                    .rounded(px(7.0))
                    .bg(rgb(color & 0xff_ffff))
            });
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
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .children(swatch)
                                .children(dialog.field.clone().map(|field| div().flex_1().child(field))),
                        )
                        .children(dialog.password.clone())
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

    #[test]
    fn colors_parse_from_hex_and_show_without_alpha() {
        assert_eq!(parse_color("#ff8000"), Some(0xffff_8000));
        assert_eq!(parse_color(" #f80 "), Some(0xffff_8800));
        assert_eq!(parse_color("ff8000"), None);
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(color_text(0x80ab_cdef), "#abcdef");
    }

    #[test]
    fn authentication_says_who_asks() {
        let (title, message) = authentication_text("https://user@a.test:8443/x", "https://a.test:8443/", false);
        assert_eq!(title, "https://a.test:8443");
        assert_eq!(message, "This site is asking you to sign in.");
        let (_, message) = authentication_text("http://b.test/", "https://a.test/", false);
        assert_eq!(
            message,
            "http://b.test is asking you to sign in. Your connection to this site is not private."
        );
    }
}
