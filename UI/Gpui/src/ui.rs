/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The window: a chrome bar, one or two panes that are holes for the pages underneath, and the command palette.

mod chrome;
mod dialogs;
mod interaction;
mod keys;
mod omnibox;
mod page_input;
mod palette;
mod pane;
mod tabs;
mod text_field;
mod theme;
mod toolbar;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use futures::channel::mpsc;
use gpui::prelude::*;
use gpui::{Context, Window, div, px, rgb};

use crate::hub::{Hub, HubConfig, HubEvent, Opening};
use crate::input;
use crate::page_surface::{PageCompositor, probe_gpu};
use keys::*;
use palette::Palette;
use pane::Pane;
use theme::*;

const BLANK_PAGE: &str = "about:blank";

struct Options {
    hub: HubConfig,
    uses_cpu_frames: bool,
    urls: Vec<String>,
}

impl Options {
    fn from_command_line() -> anyhow::Result<Self> {
        let mut hub_path = std::env::var_os("COCCINEL_HUB").map(Into::into);
        let mut profile = None;
        let mut uses_cpu_frames = false;
        let mut urls = Vec::new();
        let mut extra_arguments = Vec::new();
        let mut is_past_separator = false;

        let mut arguments = std::env::args().skip(1);
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                _ if is_past_separator && argument.starts_with('-') => extra_arguments.push(argument),
                "--" => is_past_separator = true,
                "--hub" => hub_path = Some(arguments.next().context("--hub needs a path")?.into()),
                "--profile" => profile = Some(arguments.next().context("--profile needs a directory")?.into()),
                "--cpu-frames" => uses_cpu_frames = true,
                _ if argument.starts_with('-') => anyhow::bail!("unknown option {argument}"),
                _ => urls.push(input::url_from_text(&argument).unwrap_or_else(|| input::search_url(&argument))),
            }
        }
        anyhow::ensure!(urls.len() <= 2, "there are two panes at most");
        if urls.is_empty() {
            urls.push(BLANK_PAGE.to_owned());
        }
        Ok(Self {
            hub: HubConfig {
                hub_path: hub_path.context("pass --hub or set COCCINEL_HUB to the path of the Hub")?,
                profile,
                gpu: probe_gpu(),
                extra_arguments,
            },
            uses_cpu_frames,
            urls,
        })
    }
}

pub fn run() -> anyhow::Result<()> {
    let options = Options::from_command_line()?;
    let (sender, events) = mpsc::unbounded();
    let hub = Hub::spawn(options.hub, sender)?;

    let failure = Rc::new(Cell::new(None));
    gpui_platform::application().run({
        let failure = failure.clone();
        let hub = hub.clone();
        move |cx| {
            bind_keys(cx);
            let urls = options.urls.into_iter().map(Opening::Url).collect();
            let window = tabs::open_window(hub, options.uses_cpu_frames, false, urls, cx);
            cx.spawn(async move |cx| match window.await {
                Ok(()) => tabs::route_events(events, cx).await,
                Err(error) => {
                    failure.set(Some(error));
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        }
    });

    // The page surfaces and the window are gone by now: see the quit handler in Shell::start().
    hub.shut_down();
    failure.take().map_or(Ok(()), Err)
}

struct Shell {
    hub: Hub,
    uses_cpu_frames: bool,
    compositor: Option<PageCompositor>,
    /// The tabs of the window, in the order of the strip. One shows, or two while the window is split.
    panes: Vec<Pane>,
    is_split: bool,
    active: usize,
    did_start: bool,
    /// The pane that a mouse button was pressed in, which gets the pointer's events until all buttons are released.
    /// Window::capture_pointer() only lasts until the next frame, which gives the pane another hitbox.
    grab: Option<usize>,
    buttons: u8,
    palette: Option<Palette>,
    tabs: tabs::TabState,
    interaction: interaction::Interaction,
    dialogs: dialogs::Dialogs,
    omnibox: omnibox::OmniboxState,
}

impl Shell {
    fn new(hub: Hub, uses_cpu_frames: bool) -> Self {
        Self {
            hub,
            uses_cpu_frames,
            compositor: None,
            panes: Vec::new(),
            is_split: false,
            active: 0,
            did_start: false,
            grab: None,
            buttons: 0,
            palette: None,
            tabs: tabs::TabState::default(),
            interaction: Default::default(),
            dialogs: Default::default(),
            omnibox: Default::default(),
        }
    }

    fn start(&mut self, urls: Vec<Opening>, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let hub = self.hub.clone();
        let release = Arc::new(move |page, bitmap| hub.release_backing_store(page, bitmap));
        self.compositor = Some(PageCompositor::new(window, release)?);

        // The page surfaces are children of the window's, so they have to go first.
        cx.on_app_quit(|shell, _| {
            shell.panes.clear();
            shell.compositor = None;
            async {}
        })
        .detach();
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.close_window(window, cx));
            false
        });

        self.open_first_tabs(urls, window, cx)?;
        cx.observe_window_activation(window, |shell, window, _| shell.sync_views(window))
            .detach();

        if std::env::var("COCCINEL_TRACE").is_ok_and(|value| value == "1") {
            cx.spawn(async move |shell, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let result = shell.update(cx, |shell, _| {
                        for (index, pane) in shell.panes.iter_mut().enumerate() {
                            pane.trace.print_and_reset(index);
                        }
                    });
                    if result.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }

        cx.notify();
        Ok(())
    }

    fn handle_hub_event(&mut self, event: HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            HubEvent::Frame(view, frame) => self.handle_frame(view, frame, cx),
            HubEvent::View(event) => self.handle_view_event(event, window, cx),
            HubEvent::Tabs(event) => self.handle_tabs_event(event, window, cx),
            HubEvent::Dialogs(event) => self.handle_dialogs_event(event, window, cx),
            HubEvent::Interaction(event) => self.handle_interaction_event(event, window, cx),
            HubEvent::Omnibox(event) => self.handle_omnibox_event(event, window, cx),
            HubEvent::PageBridge(_) => {}
            HubEvent::Disconnected => cx.quit(),
        }
    }

    fn quit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .text_size(px(13.0))
            .text_color(rgb(TEXT));
        let Some(active) = self.panes.get(self.active) else {
            return root.bg(rgb(PAGE));
        };
        let state = active.state.clone();
        window.set_window_title(if state.title.is_empty() {
            &state.url
        } else {
            &state.title
        });

        // Whole pixels, so that no gap shows between the chrome and the page surfaces, which only have whole positions.
        let left_width = ((window.viewport_size().width - px(PANE_GAP)) / 2.0).floor();
        let panes = div().flex().flex_1().min_h_0();
        let panes = if let Some([left, right]) = self.split_panes() {
            panes
                .child(self.render_pane(left, cx).flex_none().w(left_width))
                .child(div().flex_none().w(px(PANE_GAP)).h_full().bg(rgb(STRIP)))
                .child(self.render_pane(right, cx).flex_1())
        } else {
            panes.child(self.render_pane(self.active, cx).flex_1())
        };

        let root = self.on_tabs_actions(root, cx);
        let root = self.on_dialogs_actions(root, cx);
        let root = self.on_interaction_actions(root, cx);
        let root = self.on_omnibox_actions(root, cx);
        root.on_action(cx.listener(|shell, _: &TogglePalette, window, cx| shell.toggle_palette(window, cx)))
            .on_action(cx.listener(|shell, _: &EditLocation, window, cx| shell.edit_location(window, cx)))
            .on_action(cx.listener(|shell, _: &ToggleSplit, window, cx| shell.toggle_split(window, cx)))
            .on_action(cx.listener(|shell, _: &FocusOtherPane, window, cx| shell.focus_other_pane(window, cx)))
            .on_action(cx.listener(|shell, _: &GoBack, window, cx| shell.go_back(window, cx)))
            .on_action(cx.listener(|shell, _: &GoForward, window, cx| shell.go_forward(window, cx)))
            .on_action(cx.listener(|shell, _: &Reload, window, cx| shell.reload(window, cx)))
            .on_action(cx.listener(|shell, _: &Quit, window, cx| shell.quit(window, cx)))
            .when(!self.hides_chrome(), |root| {
                root.children(self.render_tab_strip(window, cx))
                    .child(self.render_toolbar(&state, cx))
            })
            .child(panes)
            .children(self.render_dialogs(window, cx))
            .children(self.render_interaction_overlays(window, cx))
            .children(self.render_omnibox_overlays(window, cx))
            .children(self.palette.as_ref().map(|palette| self.render_palette(palette, cx)))
    }
}
