/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The window: modern Zen/Fret chrome, split panes for the pages underneath, modal input, and overlays.

mod chrome;
pub(crate) use chrome::encode_bgra_as_png;
mod dialogs;
mod extension_popup;
mod extensions;
mod inspector;
mod interaction;
mod keys;
mod omnibox;
mod page_input;
mod palette;
mod pane;
mod pip;
mod fret;
mod tabs;
mod text_field;
mod theme;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::prelude::*;
use gpui::{Context, Window, div, px, rgb};

use crate::config::CliOptions;
use crate::contract::{LuaEvent, Mode, OpenTarget};
use crate::hub::{Hub, HubConfig, HubEvent, HubProfile, MediaSessionEvent, MediaSessionState, Opening, PipEvent};
use crate::mpris::{MprisHandle, MprisUiCommand};
use crate::page_surface::{PageCompositor, probe_gpu};
use keys::*;
use palette::Palette;
use pane::Pane;
use theme::*;

const BLANK_PAGE: &str = "about:blank";

pub fn run() -> anyhow::Result<()> {
    let cli = CliOptions::from_env()?;
    if cli.show_paths {
        print!("{}", cli.config_paths().format_paths());
        return Ok(());
    }
    if cli.show_lua_types {
        print!("{}", fret::generate_lua_types_for_cli());
        return Ok(());
    }

    if cli.show_version {
        println!("fret {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if cli.show_help {
        print!("{}", crate::config::USAGE);
        let ladybird_help = cli
            .hub_path
            .as_ref()
            .and_then(|hub_path| std::process::Command::new(hub_path).arg("--help").output().ok())
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .map(|text| crate::config::format_ladybird_help(&text))
            .unwrap_or_else(|| crate::config::LADYBIRD_HELP_FALLBACK.to_owned());
        print!("{ladybird_help}");
        return Ok(());
    }
    let hub_path = cli.hub_path.clone().context(
        "could not find ladybird-hub (checked next to fret, $FRET_BUILD/libexec, $PATH, and ~/.local/libexec; pass --hub or set FRET_HUB)",
    )?;

    let app = fret::init_app_runtime(&cli)?;
    let startup_session = fret::resolve_startup_session(&app, &cli);
    let is_private = cli.is_private || cli.target == Some(OpenTarget::Private);
    let is_app_mode = cli.app_url.is_some();
    let app_id = cli
        .app_url
        .as_deref()
        .map(|raw| tabs::webapp_app_id(startup_session.tabs.first().map_or(raw, |tab| tab.url.as_str())));
    let profile = if cli.has_profile_option {
        HubProfile::FromArguments
    } else if let Some(dir) = cli.basedir.as_ref() {
        let path = dir.join("profile");
        let _ = std::fs::create_dir_all(&path);
        HubProfile::Path(path)
    } else {
        let path = app.borrow().config.paths().data_dir.join("profile");
        let _ = std::fs::create_dir_all(&path);
        HubProfile::Path(path)
    };
    let (extra_arguments, ublock_download, lists_download) = {
        let app = app.borrow();
        let mut arguments = extensions::hub_arguments(&app.config);
        arguments.extend(extensions::filter_list_hub_arguments(&app.config));
        arguments.extend(cli.extra_hub_args.iter().cloned());
        (
            arguments,
            extensions::download_ublock_origin_if_missing(&app.config),
            extensions::download_filter_lists_if_stale(&app.config),
        )
    };
    let hub_config = HubConfig {
        hub_path,
        profile,
        gpu: probe_gpu(),
        extra_arguments,
    };

    let (sender, events) = mpsc::unbounded();
    let hub = Hub::spawn(hub_config, sender)?;
    let (mpris_ui_tx, mut mpris_ui_rx) = mpsc::unbounded();
    let mpris = MprisHandle::start(hub.clone(), mpris_ui_tx);

    let failure = Rc::new(Cell::new(None));
    gpui_platform::application().run({
        let failure = failure.clone();
        let hub = hub.clone();
        let mpris = mpris.clone();
        move |cx| {
            bind_keys(cx);
            let window = tabs::open_window_with_startup_tabs(
                hub,
                cli.uses_cpu_frames,
                false,
                is_private,
                is_app_mode,
                app_id,
                startup_session,
                cx,
            );
            if let Some(download) = ublock_download {
                cx.spawn(async move |cx| {
                    let done = cx
                        .background_spawn(async move { download.join().unwrap_or(false) })
                        .await;
                    if done {
                        Shell::tell_all(
                            cx,
                            "uBlock Origin is downloaded and blocks ads from the next start of the browser",
                        );
                    }
                })
                .detach();
            }
            if let Some(download) = lists_download {
                cx.spawn(async move |cx| {
                    let count = cx.background_spawn(async move { download.join().unwrap_or(0) }).await;
                    if count > 0 {
                        Shell::tell_all(
                            cx,
                            "Adblock filter lists are updated and apply from the next start of the browser",
                        );
                    }
                })
                .detach();
            }
            cx.spawn(async move |cx| {
                while let Some(command) = mpris_ui_rx.next().await {
                    cx.update(|cx| match command {
                        MprisUiCommand::Raise => {
                            let target = cx
                                .active_window()
                                .and_then(|window| window.downcast::<Shell>())
                                .or_else(|| cx.windows().into_iter().find_map(|window| window.downcast::<Shell>()));
                            if let Some(target) = target {
                                let _ = target.update(cx, |_, window, _| window.activate_window());
                            }
                        }
                        MprisUiCommand::Quit => cx.quit(),
                    });
                }
            })
            .detach();
            cx.spawn(async move |cx| match window.await {
                Ok(()) => tabs::route_events(events, mpris, cx).await,
                Err(error) => {
                    failure.set(Some(error));
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        }
    });

    mpris.shut_down();
    // The page surfaces and the window are gone by now: see the quit handler in Shell::start().
    hub.shut_down();
    failure.take().map_or(Ok(()), Err)
}

static NEXT_WINDOW_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct Shell {
    pub(super) window_id: u64,
    pub(super) gpui_window_id: Option<gpui::WindowId>,
    hub: Hub,
    uses_cpu_frames: bool,
    pub(super) is_private: bool,
    pub(super) is_app_mode: bool,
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
    /// Counts the switches between tabs, to order them by recent use.
    tab_switches: u64,
    tabs: tabs::TabState,
    interaction: interaction::Interaction,
    inspector: inspector::Inspector,
    dialogs: dialogs::Dialogs,
    omnibox: omnibox::OmniboxState,
    latest_media_session: Option<MediaSessionState>,
    pub(super) fret: fret::FretState,
}

impl Shell {
    fn new(hub: Hub, uses_cpu_frames: bool, is_private: bool, is_app_mode: bool) -> Self {
        Self {
            window_id: NEXT_WINDOW_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            gpui_window_id: None,
            hub,
            uses_cpu_frames,
            is_private,
            is_app_mode,
            compositor: None,
            panes: Vec::new(),
            is_split: false,
            active: 0,
            did_start: false,
            grab: None,
            buttons: 0,
            palette: None,
            tab_switches: 0,
            tabs: tabs::TabState::default(),
            interaction: Default::default(),
            inspector: Default::default(),
            dialogs: Default::default(),
            omnibox: Default::default(),
            latest_media_session: None,
            fret: fret::FretState::new(),
        }
    }

    fn finish_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.gpui_window_id = Some(window.window_handle().window_id());
        self.run_startup_hooks(window, cx);
        cx.observe_window_activation(window, |shell, window, _| shell.sync_views(window))
            .detach();

        // 50 ms ticker for smooth scrolling, modal/hint timeouts, Lua timers/async, config watch, and autosave.
        let ticker_shell = cx.weak_entity();
        window
            .spawn(cx, async move |cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    let ok = cx
                        .update(|window, cx| ticker_shell.update(cx, |shell, cx| shell.pump_fret_tick(window, cx)))
                        .is_ok();
                    if !ok {
                        break;
                    }
                }
            })
            .detach();

        if std::env::var("FRET_TRACE").is_ok_and(|value| value == "1") {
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
    }

    fn init_window_compositor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let hub = self.hub.clone();
        let release = Arc::new(move |page, bitmap| hub.release_backing_store(page, bitmap));
        self.compositor = Some(PageCompositor::new(window, release)?);
        self.fret.tab_bar_focus_handle = Some(cx.focus_handle());

        // The page surfaces are children of the window's, so they have to go first.
        cx.on_app_quit(|shell, _| {
            if !shell.is_app_mode {
                shell.auto_save_session_if_enabled(false);
            }
            let mut app = shell.fret.app.borrow_mut();
            let _ = app.lua.emit_event(LuaEvent::Quit, BTreeMap::new());
            drop(app);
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
        Ok(())
    }

    fn start(&mut self, urls: Vec<Opening>, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        self.init_window_compositor(window, cx)?;
        self.open_first_tabs(urls, window, cx)?;
        self.finish_start(window, cx);
        Ok(())
    }

    fn start_with_tabs(
        &mut self,
        session: fret::StartupSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.init_window_compositor(window, cx)?;
        self.open_first_startup_tabs(session, window, cx)?;
        self.finish_start(window, cx);
        Ok(())
    }

    fn start_with_views(
        &mut self,
        tabs: Vec<tabs::TransferredTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.init_window_compositor(window, cx)?;
        for tab in tabs {
            let idx = self.adopt_tab(tab.view, tab.state, self.panes.len(), cx)?;
            if let Some(pane) = self.panes.get_mut(idx) {
                pane.is_pinned = tab.is_pinned;
                pane.is_muted = tab.is_muted;
                pane.is_playing_audio = tab.is_playing_audio;
                pane.memory_bytes = tab.memory_bytes;
                pane.is_unloaded = tab.is_unloaded;
            }
            if let Some(favicon) = tab.favicon {
                self.fret.favicon_cache.insert(tab.view, favicon);
            }
        }
        if self.panes.is_empty() {
            self.open_first_tabs(Vec::new(), window, cx)?;
        } else {
            self.active = 0;
            window.focus(&self.panes[0].focus, cx);
            self.sync_views(window);
        }
        self.finish_start(window, cx);
        Ok(())
    }

    fn handle_hub_event(&mut self, event: HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            HubEvent::Frame(view, frame) => self.handle_frame(view, frame, cx),
            HubEvent::View(event) => self.handle_view_event(event, window, cx),
            HubEvent::Tabs(event) => self.handle_tabs_event(event, window, cx),
            HubEvent::Dialogs(event) => self.handle_dialogs_event(event, window, cx),
            HubEvent::Extensions(event) => self.handle_extensions_event(event, window, cx),
            HubEvent::Interaction(event) => self.handle_interaction_event(event, window, cx),
            HubEvent::MediaSession(MediaSessionEvent::Updated(state)) => {
                self.latest_media_session = state.map(|s| *s);
            }
            HubEvent::Omnibox(event) => self.handle_omnibox_event(event, window, cx),
            HubEvent::PageBridge(event) => self.handle_page_bridge_event(event, window, cx),
            HubEvent::Pip(event) => self.handle_pip_event(event, window, cx),
            HubEvent::Disconnected => cx.quit(),
        }
    }

    fn handle_pip_event(&mut self, event: PipEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PipEvent::Open {
                view,
                owner_view,
                video_size,
            } => {
                let state_path = Some(
                    self.fret
                        .app
                        .borrow()
                        .config
                        .paths()
                        .data_dir
                        .join("pip_state.json"),
                );
                let task = pip::open_pip_window(
                    self.hub.clone(),
                    self.uses_cpu_frames,
                    view,
                    owner_view,
                    video_size,
                    state_path,
                    self.latest_media_session.clone(),
                    window,
                    cx,
                );
                cx.spawn(async move |_, _| {
                    if let Err(error) = task.await {
                        eprintln!("Could not open Picture-in-Picture window: {error:#}");
                    }
                })
                .detach();
            }
            PipEvent::Close { view } => {
                self.hub.close_view(view);
            }
            PipEvent::Hide | PipEvent::SetVideoSize { .. } | PipEvent::ControlActivated { .. } | PipEvent::MouseDownHandled { .. } => {}
        }
    }

    fn quit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let conditions = self
            .fret
            .app
            .borrow()
            .config
            .get_string_list("confirm_quit")
            .to_vec();
        let needs_confirm = conditions.iter().any(|cond| match cond.as_str() {
            "always" => true,
            "multiple-tabs" => self.panes.len() > 1,
            "downloads" => self.downloads_summary().is_some(),
            _ => false,
        });
        if needs_confirm {
            self.push_status_message(
                crate::contract::MessageLevel::Warning,
                "quit",
                "Quit confirmation required; use :quit! to exit",
            );
            cx.notify();
            return;
        }
        cx.quit();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(active) = self.panes.get(self.active) {
            let state = &active.state;
            let (title_format, tab_summary, total) = {
                let fmt = self
                    .fret
                    .app
                    .borrow()
                    .config
                    .window_title_format()
                    .replace("{title_sep}", " — ");
                let summary = crate::contract::TabSummary {
                    index: self.active,
                    view: active.view,
                    title: state.title.clone(),
                    url: state.url.clone(),
                    is_active: true,
                    is_pinned: active.is_pinned,
                    is_loading: state.is_loading,
                    is_unloaded: active.is_unloaded,
                    is_muted: active.is_muted,
                    is_playing_audio: active.is_playing_audio,
                    is_picture_in_picture: active.is_picture_in_picture,
                    is_private: self.is_private,
                    has_error: false,
                    is_asking: false,
                    blocked_count: 0,
                    zoom_percent: (state.zoom_level * 100.0).round() as u32,
                    memory_bytes: active.memory_bytes,
                    workspace_id: active.workspace_id,
                    group_id: active.group_id,
                    favicon: None,
                };
                (fmt, summary, self.panes.len().max(1))
            };
            let title = chrome::format_tab_title(&title_format, &tab_summary, total);
            window.set_window_title(&title);
        } else {
            return div()
                .relative()
                .flex()
                .flex_col()
                .size_full()
                .bg(rgb(PAGE))
                .text_size(px(13.0))
                .text_color(rgb(TEXT));
        }

        let model = self.build_chrome_model(window, cx);
        let root_context = if self.fret.modal.mode() == Mode::Passthrough {
            "Passthrough"
        } else {
            "Browser"
        };
        let inspector = self.render_inspector(&model.config.theme, window, cx);
        let root = chrome::render_chrome_shell_with_state(
            &model,
            window,
            cx,
            inspector,
            |view, cx| {
                if let Some(index) = self.pane_of(view) {
                    self.render_pane(index, cx).into_any_element()
                } else {
                    div().into_any_element()
                }
            },
            |shell, action, window, cx| shell.handle_chrome_action(action, window, cx),
        )
        .key_context(root_context)
        .on_mouse_move(cx.listener(|shell, event: &gpui::MouseMoveEvent, window, cx| {
            shell.update_tab_bar_hover(event.position, window, cx);
        }))
        .on_key_down(cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
            shell.handle_tab_bar_key_down(event, window, cx);
        }));

        let root = self.on_tabs_actions(root, cx);
        let root = self.on_dialogs_actions(root, cx);
        let root = self.on_inspector_actions(root, cx);
        let root = self.on_interaction_actions(root, cx);
        let root = self.on_omnibox_actions(root, cx);
        let root = self.on_fret_actions(root, cx);
        root.on_action(cx.listener(|shell, _: &TogglePalette, window, cx| shell.toggle_palette(window, cx)))
            .on_action(cx.listener(|shell, _: &EditLocation, window, cx| shell.edit_location(window, cx)))
            .on_action(cx.listener(|shell, _: &ToggleSplit, window, cx| shell.toggle_split(window, cx)))
            .on_action(cx.listener(|shell, _: &FocusOtherPane, window, cx| shell.focus_other_pane(window, cx)))
            .on_action(cx.listener(|shell, _: &GoBack, window, cx| shell.go_back(window, cx)))
            .on_action(cx.listener(|shell, _: &GoForward, window, cx| shell.go_forward(window, cx)))
            .on_action(cx.listener(|shell, _: &Reload, window, cx| shell.reload(window, cx)))
            .on_action(cx.listener(|shell, _: &Quit, window, cx| shell.quit(window, cx)))
            .children(self.render_dialogs(window, cx))
            .children(self.render_interaction_overlays(window, cx))
            .children(self.render_omnibox_overlays(window, cx))
            .children(self.palette.as_ref().map(|palette| self.render_palette(palette, cx)))
    }
}
