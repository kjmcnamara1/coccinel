/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The inspector: a panel beside the page with its DOM tree, the styles of the chosen element and a console. It is a
//! client of the engine's DevTools server, which the browser starts the first time the panel opens.

use futures::StreamExt;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, StatefulInteractiveElement, Styled, Task, Window, actions, div, prelude::FluentBuilder, px,
    uniform_list,
};
use serde_json::Value;

use super::Shell;
use super::keys::{Backspace, Delete, End, Home, Left, Right, SelectAll};
use super::text_field::TextField;
use super::theme::{color, color_with_alpha};
use crate::contract::{MessageLevel, ResolvedTheme};
use crate::devtools::{Client, ConsoleLevel, Effect, Session};
use crate::types::ViewId;

actions!(inspector, [Evaluate, LeaveConsole]);

const WIDTH: f32 = 440.0;
const ROW_HEIGHT: f32 = 20.0;

pub(super) fn bind_keys(cx: &mut App) {
    let console = Some("InspectorConsole");
    cx.bind_keys([
        KeyBinding::new("enter", Evaluate, console),
        KeyBinding::new("escape", LeaveConsole, console),
        KeyBinding::new("backspace", Backspace, console),
        KeyBinding::new("delete", Delete, console),
        KeyBinding::new("left", Left, console),
        KeyBinding::new("right", Right, console),
        KeyBinding::new("home", Home, console),
        KeyBinding::new("end", End, console),
        KeyBinding::new("ctrl-a", SelectAll, console),
        KeyBinding::new("ctrl-c", super::keys::Copy, console),
        KeyBinding::new("ctrl-x", super::keys::Cut, console),
        KeyBinding::new("ctrl-v", super::keys::Paste, console),
    ]);
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Elements,
    Console,
}

/// What to do once the session of a view is ready.
#[derive(Clone)]
pub(super) enum Request {
    Show,
    Inspect(i64),
    Hide(i64),
    Delete(i64),
    Eval { request_id: u64, source: String },
}

#[derive(Default)]
pub(super) struct Inspector {
    /// The port of the DevTools server, once it runs.
    port: Option<u16>,
    /// The server was asked to start, and the requests wait for it.
    is_starting: bool,
    waiting: Vec<(ViewId, Request)>,
    client: Option<Client>,
    session: Option<Session>,
    reader: Option<Task<()>>,
    is_open: bool,
    tab: Tab,
    field: Option<Entity<TextField>>,
}

impl Shell {
    /// Opens the panel on the active tab, or closes it.
    pub(super) fn toggle_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.is_open {
            self.inspector.is_open = false;
            self.sync_views(window);
            cx.notify();
            return;
        }
        if let Some(view) = self.panes.get(self.active).map(|pane| pane.view) {
            self.request_inspector(view, Request::Show, window, cx);
        }
    }

    pub(super) fn request_inspector(
        &mut self,
        view: ViewId,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(request, Request::Show | Request::Inspect(_)) {
            self.inspector.is_open = true;
            self.sync_views(window);
            cx.notify();
        }
        let Some(port) = self.inspector.port else {
            self.inspector.waiting.push((view, request));
            if !self.inspector.is_starting {
                self.inspector.is_starting = true;
                self.hub.toggle_devtools_enabled();
            }
            return;
        };
        if self
            .inspector
            .session
            .as_ref()
            .is_none_or(|session| session.view != view)
        {
            self.connect_inspector(port, view, window, cx);
        }
        let Some(session) = self.inspector.session.as_mut() else {
            return;
        };
        match request {
            Request::Show => {}
            Request::Inspect(node_id) => {
                self.inspector.tab = Tab::Elements;
                session.inspect(node_id);
            }
            Request::Hide(node_id) => session.hide(node_id),
            Request::Delete(node_id) => session.delete(node_id),
            Request::Eval { request_id, source } => session.evaluate_for_request(request_id, &source),
        }
        self.flush_inspector();
    }

    /// Whether the panel shows this view, with a session that the engine sends its picks to.
    pub(super) fn inspector_listens_to(&self, view: ViewId) -> bool {
        self.inspector
            .session
            .as_ref()
            .is_some_and(|session| session.view == view && session.is_ready())
    }

    pub(super) fn devtools_enabled(&mut self, port: Option<u16>, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.port = port;
        self.inspector.client = None;
        self.inspector.session = None;
        self.inspector.reader = None;
        if port.is_none() && self.inspector.is_starting {
            // It ran already, from --devtools, and the toggle stopped it: start it again.
            self.hub.toggle_devtools_enabled();
            return;
        }
        self.inspector.is_starting = false;
        for (view, request) in std::mem::take(&mut self.inspector.waiting) {
            self.request_inspector(view, request, window, cx);
        }
        cx.notify();
    }

    fn connect_inspector(&mut self, port: u16, view: ViewId, window: &mut Window, cx: &mut Context<Self>) {
        // The server takes one client at a time.
        self.inspector.client = None;
        self.inspector.reader = None;
        match Client::connect(port) {
            Ok((client, mut packets)) => {
                self.inspector.client = Some(client);
                self.inspector.session = Some(Session::new(view));
                let shell = cx.weak_entity();
                self.inspector.reader = Some(window.spawn(cx, async move |cx| {
                    while let Some(packet) = packets.next().await {
                        let ok = cx
                            .update(|window, cx| {
                                shell.update(cx, |shell, cx| shell.inspector_packet(&packet, window, cx))
                            })
                            .is_ok();
                        if !ok {
                            break;
                        }
                    }
                }));
            }
            Err(error) => {
                let mut session = Session::new(view);
                session.error = Some(format!("Could not connect to the DevTools server: {error}"));
                self.inspector.session = Some(session);
            }
        }
    }

    fn inspector_packet(&mut self, packet: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.inspector.session.as_mut() else {
            return;
        };
        let view = session.view;
        let effects = session.handle(packet);
        self.flush_inspector();
        for effect in effects {
            match effect {
                Effect::Hide(selector) => self.hide_on_site(view, &selector),
                Effect::EvalResult {
                    request_id,
                    value_json,
                    error,
                } => {
                    let follow_up = self
                        .riptide
                        .app
                        .borrow_mut()
                        .lua
                        .resolve_page_eval(request_id, value_json.as_deref(), error.as_deref(), None)
                        .unwrap_or_default();
                    self.apply_lua_actions(follow_up, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn flush_inspector(&mut self) {
        let (Some(client), Some(session)) = (&self.inspector.client, self.inspector.session.as_mut()) else {
            return;
        };
        for (to, kind, fields) in session.take_outbox() {
            client.send(&to, kind, fields);
        }
    }

    /// Adds a rule to the content blocker, which hides the element on this site from now on.
    fn hide_on_site(&mut self, view: ViewId, selector: &str) {
        let url = self
            .pane_of(view)
            .map(|index| self.panes[index].state.url.clone())
            .unwrap_or_default();
        let host = super::chrome::extract_host(&url);
        if host.is_empty() || !url.contains("://") || url.starts_with("file:") {
            self.push_status_message(
                MessageLevel::Warning,
                "hint",
                "Hid the element until the page loads again",
            );
            return;
        }
        if selector.is_empty() {
            return;
        }
        let rule = format!("{host}##{selector}");
        let result = {
            let mut app = self.riptide.app.borrow_mut();
            let result = app.config.list_add("content.blocking.adblock.rules", &rule, None);
            if result.is_ok() {
                let _ = app.config.save_autoconfig();
                app.sync_lua_settings();
            }
            result
        };
        match result {
            Ok(()) => {
                self.sync_engine_settings();
                self.push_status_message(MessageLevel::Info, "hint", format!("Hiding {selector} on {host}"));
            }
            Err(error) => self.push_status_message(MessageLevel::Error, "hint", error.to_string()),
        }
    }

    fn inspector_mut(&mut self, f: impl FnOnce(&mut Session)) {
        if let Some(session) = self.inspector.session.as_mut() {
            f(session);
        }
        self.flush_inspector();
    }

    fn evaluate_in_console(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.inspector.field.clone() else {
            return;
        };
        let source = field.read(cx).text.trim().to_owned();
        if source.is_empty() {
            return;
        }
        field.update(cx, |field, cx| field.set_text(String::new(), 0..0, cx));
        self.inspector_mut(|session| session.evaluate(&source));
        cx.notify();
    }

    pub(super) fn on_inspector_actions(&self, root: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        root.on_action(cx.listener(|shell, _: &Evaluate, _, cx| shell.evaluate_in_console(cx)))
            .on_action(cx.listener(|shell, _: &LeaveConsole, window, cx| {
                if let Some(pane) = shell.panes.get(shell.active) {
                    window.focus(&pane.focus.clone(), cx);
                }
            }))
    }

    pub(super) fn render_inspector(
        &mut self,
        theme: &ResolvedTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.inspector.is_open {
            return None;
        }
        // The panel follows the active tab.
        if let (Some(port), Some(view)) = (self.inspector.port, self.panes.get(self.active).map(|pane| pane.view))
            && self
                .inspector
                .session
                .as_ref()
                .is_some_and(|session| session.view != view)
        {
            self.connect_inspector(port, view, window, cx);
        }
        let tab_button = |id: &'static str, label: &'static str, tab: Tab, current: Tab| {
            div()
                .id(id)
                .h_full()
                .flex()
                .items_center()
                .px(px(10.0))
                .text_color(color(if tab == current { theme.text } else { theme.muted }))
                .border_b_2()
                .border_color(color(if tab == current { theme.accent } else { 0x00000000 }))
                .hover(|style| style.text_color(color(theme.text)))
                .child(label)
        };
        let current = self.inspector.tab;
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(32.0))
            .px(px(4.0))
            .border_b_1()
            .border_color(color(theme.frame_border))
            .child(
                tab_button("inspector-elements", "Elements", Tab::Elements, current).on_click(cx.listener(
                    |shell, _, _, cx| {
                        shell.inspector.tab = Tab::Elements;
                        cx.notify();
                    },
                )),
            )
            .child(
                tab_button("inspector-console", "Console", Tab::Console, current).on_click(cx.listener(
                    |shell, _, window, cx| {
                        shell.inspector.tab = Tab::Console;
                        let field = shell.console_field(cx);
                        window.focus(&field.read(cx).focus.clone(), cx);
                        cx.notify();
                    },
                )),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("inspector-close")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.0))
                    .rounded(px(4.0))
                    .text_color(color(theme.muted))
                    .hover(|style| style.bg(color(theme.hover)).text_color(color(theme.text)))
                    .child("×")
                    .on_click(cx.listener(|shell, _, window, cx| shell.toggle_inspector(window, cx))),
            );

        let session = self.inspector.session.as_ref();
        let notice = match session {
            None => Some("Starting the DevTools server…".to_owned()),
            Some(session) => session
                .error
                .clone()
                .or_else(|| (!session.is_ready()).then(|| "Connecting…".to_owned())),
        };
        let body = match current {
            Tab::Elements => self.render_elements(theme, cx),
            Tab::Console => self.render_console(theme, window, cx),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(WIDTH))
                .h_full()
                .min_h_0()
                .overflow_hidden()
                .bg(color(theme.toolbar_bg))
                .border_l_1()
                .border_color(color(theme.frame_border))
                .text_size(px(12.0))
                .text_color(color(theme.text))
                .child(header)
                .children(notice.map(|notice| {
                    div()
                        .flex_none()
                        .px(px(10.0))
                        .py(px(6.0))
                        .text_color(color(theme.muted))
                        .child(notice)
                }))
                .child(body)
                .into_any_element(),
        )
    }

    fn render_elements(&self, theme: &ResolvedTheme, cx: &mut Context<Self>) -> AnyElement {
        let rows = self
            .inspector
            .session
            .as_ref()
            .map(Session::visible_rows)
            .unwrap_or_default();
        let theme_for_rows = theme.clone();
        let tree = uniform_list(
            "inspector-dom",
            rows.len(),
            cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                let Some(session) = shell.inspector.session.as_ref() else {
                    return Vec::new();
                };
                rows[range]
                    .iter()
                    .map(|(depth, actor)| render_dom_row(session, *depth, actor, &theme_for_rows, cx))
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0();

        let mut styles = div()
            .id("inspector-styles")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(10.0))
            .py(px(6.0))
            .border_t_1()
            .border_color(color(theme.frame_border))
            .font_family("monospace");
        if let Some(session) = self
            .inspector
            .session
            .as_ref()
            .filter(|session| session.selected.is_some())
        {
            for rule in &session.rules {
                styles = styles.child(
                    div()
                        .py(px(4.0))
                        .child(
                            div()
                                .text_color(color(if rule.is_inherited { theme.muted } else { theme.accent }))
                                .child(format!("{} {{", rule.selector)),
                        )
                        .children(rule.declarations.iter().map(|(name, value)| {
                            div()
                                .pl(px(14.0))
                                .flex()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(color(theme.status_url_https))
                                        .child(format!("{name}: ")),
                                )
                                .child(div().min_w_0().truncate().child(format!("{value};")))
                        }))
                        .child("}"),
                );
            }
            if !session.computed.is_empty() {
                styles = styles.child(
                    div()
                        .pt(px(10.0))
                        .pb(px(4.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme.muted))
                        .child("Computed"),
                );
                styles = styles.children(session.computed.iter().map(|(name, value)| {
                    div()
                        .flex()
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .text_color(color(theme.status_url_https))
                                .child(format!("{name}: ")),
                        )
                        .child(div().min_w_0().truncate().child(value.clone()))
                }));
            }
        } else {
            styles = styles.child(
                div()
                    .text_color(color(theme.muted))
                    .child("Choose an element, or pick one with ;e."),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .font_family("monospace")
            .child(tree)
            .child(styles)
            .into_any_element()
    }

    fn console_field(&mut self, cx: &mut Context<Self>) -> Entity<TextField> {
        self.inspector
            .field
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    let mut field = TextField::new(String::new(), cx);
                    field.placeholder = "Run JavaScript in the page";
                    field.is_bare = true;
                    field
                })
            })
            .clone()
    }

    fn render_console(&mut self, theme: &ResolvedTheme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let field = self.console_field(cx);
        let _ = window;
        let lines = self
            .inspector
            .session
            .as_ref()
            .map(|session| session.console_lines.clone())
            .unwrap_or_default();
        let log = div()
            .id("inspector-log")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(lines.into_iter().map(|line| {
                let (prefix, fg, bg) = match line.level {
                    ConsoleLevel::Input => ("›", theme.accent, None),
                    ConsoleLevel::Result => ("‹", theme.text, None),
                    ConsoleLevel::Log => (" ", theme.text, None),
                    ConsoleLevel::Warn => ("!", theme.msg_warning_fg, Some(theme.msg_warning_bg)),
                    ConsoleLevel::Error => ("✕", theme.msg_error_fg, Some(theme.msg_error_bg)),
                };
                div()
                    .flex()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(2.0))
                    .border_b_1()
                    .border_color(color_with_alpha(theme.frame_border, 0.5))
                    .when_some(bg, |row, bg| row.bg(color_with_alpha(bg, 0.25)))
                    .text_color(color(fg))
                    .child(div().flex_none().text_color(color(theme.muted)).child(prefix))
                    .child(div().min_w_0().flex_1().child(line.text))
            }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .font_family("monospace")
            .child(log)
            .child(
                div()
                    .key_context("InspectorConsole")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(30.0))
                    .px(px(10.0))
                    .border_t_1()
                    .border_color(color(theme.frame_border))
                    .child(div().flex_none().text_color(color(theme.accent)).child("›"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .text_color(color(theme.text))
                            .child(field),
                    ),
            )
            .into_any_element()
    }
}

fn render_dom_row(
    session: &Session,
    depth: usize,
    actor: &str,
    theme: &ResolvedTheme,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let Some(node) = session.nodes.get(actor) else {
        return div().h(px(ROW_HEIGHT)).into_any_element();
    };
    let is_selected = session.selected.as_deref() == Some(actor);
    let mut label = div().flex().min_w_0().truncate();
    match node.node_type {
        1 => {
            let name = node.name.to_ascii_lowercase();
            label = label.child(
                div()
                    .flex_none()
                    .text_color(color(theme.accent))
                    .child(format!("<{name}")),
            );
            for (key, value) in &node.attrs {
                label = label
                    .child(
                        div()
                            .flex_none()
                            .text_color(color(theme.status_url_https))
                            .child(format!(" {key}")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(color(theme.muted))
                            .child(format!("=\"{value}\"")),
                    );
            }
            label = label.child(div().flex_none().text_color(color(theme.accent)).child(">"));
        }
        3 => label = label.child(node.value.trim().to_owned()),
        8 => {
            label = label
                .text_color(color(theme.muted))
                .child(format!("<!--{}-->", node.value.trim()))
        }
        _ => label = label.text_color(color(theme.muted)).child(node.name.clone()),
    }
    let can_open = node.child_count > 0;
    let arrow = if !can_open {
        " "
    } else if node.is_expanded {
        "▾"
    } else {
        "▸"
    };
    let toggle_actor = actor.to_owned();
    let select_actor = actor.to_owned();
    div()
        .id(gpui::ElementId::Name(actor.to_owned().into()))
        .flex()
        .items_center()
        .h(px(ROW_HEIGHT))
        .pl(px(6.0 + depth as f32 * 12.0))
        .pr(px(6.0))
        .min_w_0()
        .when(is_selected, |row| row.bg(color(theme.tab_selected_bg)))
        .when(!is_selected, |row| row.hover(|style| style.bg(color(theme.hover))))
        .child(
            div()
                .id(gpui::ElementId::Name(format!("{actor}-arrow").into()))
                .flex_none()
                .w(px(14.0))
                .text_color(color(theme.muted))
                .child(arrow)
                .on_click(cx.listener(move |shell, _, _, cx| {
                    cx.stop_propagation();
                    shell.inspector_mut(|session| session.toggle(&toggle_actor));
                    cx.notify();
                })),
        )
        .child(label)
        .on_click(cx.listener(move |shell, _, _, cx| {
            shell.inspector_mut(|session| session.select(&select_actor));
            cx.notify();
        }))
        .into_any_element()
}
