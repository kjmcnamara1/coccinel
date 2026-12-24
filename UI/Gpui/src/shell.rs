/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The window: a chrome bar, one or two panes that are holes for the pages underneath, and the command palette.

use std::cell::Cell;
use std::mem::replace;
use std::mem::take;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context as _;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, Context, CursorStyle, DispatchPhase, Div, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Hitbox, HitboxBehavior, KeyBinding, KeyDownEvent, KeyUpEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Role, ScrollEvent,
    ShapedLine, Stateful, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WindowBackgroundAppearance,
    WindowOptions, actions, canvas, div, fill, outline, point, px, relative, rgb, rgba, size,
};

use crate::hub::Hub;
use crate::hub::HubConfig;
use crate::input;
use crate::page_surface::PageCompositor;
use crate::page_surface::PageSurface;
use crate::page_surface::probe_gpu;
use crate::types::Cursor;
use crate::types::FrameEvent;
use crate::types::HubEvent;
use crate::types::MouseEvent;
use crate::types::MouseEventType;
use crate::types::Size;
use crate::types::ViewId;
use crate::types::ViewState;

actions!(
    coccinel,
    [
        TogglePalette,
        EditLocation,
        ToggleSplit,
        FocusOtherPane,
        GoBack,
        GoForward,
        Reload,
        Quit
    ]
);

actions!(
    palette,
    [
        Backspace, Delete, Left, Right, Home, End, SelectAll, Previous, Next, Confirm, Dismiss
    ]
);

// The dark tokens of Documentation/UI/QuietDesign.md.
const STRIP: u32 = 0x141416;
const TOOLBAR: u32 = 0x2e2e31;
const FIELD: u32 = 0xffffff14;
const TEXT: u32 = 0xf2f2f5;
const MUTED: u32 = 0xacacb4;
const ICON: u32 = 0xdcdce1;
const DISABLED: u32 = 0x5b5b61;
const HOVER: u32 = 0xffffff0f;
const PAGE: u32 = 0x1c1c1e;
const EDGE: u32 = 0xffffff1f;
const SELECTED_ROW: u32 = 0x2463b8;
const ACCENT: u32 = 0x3d8bff;
/// The `pop` token at 80% opacity.
const PALETTE: u32 = 0x333336cc;

const TOOLBAR_HEIGHT: f32 = 40.0;
const PANE_GAP: f32 = 6.0;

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
            let window_options = WindowOptions {
                window_background: WindowBackgroundAppearance::Transparent,
                inactive_frame_interval: None,
                app_id: Some("coccinel-gpui".to_owned()),
                ..Default::default()
            };
            let window = cx.open_window(window_options, move |_, cx| {
                cx.new(|_| Shell::new(hub, options.uses_cpu_frames))
            });
            cx.spawn(async move |cx| {
                let result: anyhow::Result<()> = async {
                    window
                        .await?
                        .update(cx, |shell, window, cx| shell.start(options.urls, events, window, cx))?
                }
                .await;
                if let Err(error) = result {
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

fn bind_keys(cx: &mut App) {
    let palette = Some("Palette");
    cx.bind_keys([
        KeyBinding::new("ctrl-k", TogglePalette, None),
        KeyBinding::new("ctrl-l", EditLocation, None),
        KeyBinding::new("ctrl-\\", ToggleSplit, None),
        KeyBinding::new("ctrl-tab", FocusOtherPane, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("alt-right", GoForward, None),
        KeyBinding::new("ctrl-r", Reload, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("backspace", Backspace, palette),
        KeyBinding::new("delete", Delete, palette),
        KeyBinding::new("left", Left, palette),
        KeyBinding::new("right", Right, palette),
        KeyBinding::new("home", Home, palette),
        KeyBinding::new("end", End, palette),
        KeyBinding::new("ctrl-a", SelectAll, palette),
        KeyBinding::new("up", Previous, palette),
        KeyBinding::new("down", Next, palette),
        KeyBinding::new("enter", Confirm, palette),
        KeyBinding::new("escape", Dismiss, palette),
    ]);
}

/// Before the window is on an output, this is the rate of the fastest display.
fn frames_per_second(window: &Window, cx: &App) -> f64 {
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
struct Trace {
    last_present: Option<Instant>,
    frames: u32,
    total_gap: Duration,
    longest_gap: Duration,
}

impl Trace {
    fn did_present(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last_present.replace(now) {
            let gap = now - last;
            self.total_gap += gap;
            self.longest_gap = self.longest_gap.max(gap);
        }
        self.frames += 1;
    }

    fn print_and_reset(&mut self, pane: usize) {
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

struct Pane {
    view: ViewId,
    surface: PageSurface,
    state: ViewState,
    focus: FocusHandle,
    /// Loaded once the view knows its size.
    first_url: String,
    /// The size and the scale that the view was given last.
    viewport: Option<(Size, f32)>,
    origin: Point<Pixels>,
    cursor: Cursor,
    /// The text that an input method or a dead key is composing in the page.
    marked_text: String,
    is_visible: bool,
    is_focused: bool,
    is_hovered: bool,
    has_frame: bool,
    presents_from_cpu_memory: bool,
    trace: Trace,
}

type Command = fn(&mut Shell, &mut Window, &mut Context<Shell>);

enum Choice {
    Open(String),
    Run(Command),
}

struct Palette {
    field: Entity<TextField>,
    selected: usize,
}

struct Shell {
    hub: Hub,
    uses_cpu_frames: bool,
    compositor: Option<PageCompositor>,
    /// The other pane is only hidden while the split is closed, and comes back with its page.
    panes: Vec<Pane>,
    is_split: bool,
    active: usize,
    did_start: bool,
    /// The pane that a mouse button was pressed in, which gets the pointer's events until all buttons are released.
    /// Window::capture_pointer() only lasts until the next frame, which gives the pane another hitbox.
    grab: Option<usize>,
    buttons: u8,
    palette: Option<Palette>,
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
        }
    }

    fn start(
        &mut self,
        urls: Vec<String>,
        mut events: mpsc::UnboundedReceiver<HubEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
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
        window.on_window_should_close(cx, |_, cx| {
            cx.quit();
            false
        });

        self.is_split = urls.len() == 2;
        for url in urls {
            self.add_pane(url, window, cx)?;
        }
        window.focus(&self.panes[0].focus, cx);
        cx.observe_window_activation(window, |shell, window, _| shell.sync_views(window))
            .detach();

        cx.spawn_in(window, async move |shell, cx| {
            while let Some(event) = events.next().await {
                let result =
                    cx.update(|window, cx| shell.update(cx, |shell, cx| shell.handle_hub_event(event, window, cx)));
                if !matches!(result, Ok(Ok(()))) {
                    break;
                }
            }
        })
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

    fn add_pane(&mut self, url: String, window: &Window, cx: &Context<Self>) -> anyhow::Result<()> {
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
    fn sync_views(&mut self, window: &Window) {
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

    fn place_pane(&mut self, index: usize, bounds: Bounds<Pixels>, window: &Window) {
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

    fn handle_hub_event(&mut self, event: HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        let view = match &event {
            HubEvent::Frame(view, _) | HubEvent::State(view, _) | HubEvent::Cursor(view, _) => *view,
            HubEvent::Disconnected => {
                cx.quit();
                return;
            }
        };
        let Some(index) = self.panes.iter().position(|pane| pane.view == view) else {
            return;
        };
        let pane = &mut self.panes[index];
        match event {
            // A frame does not touch the chrome: the page has a surface of its own.
            HubEvent::Frame(_, frame) => {
                if matches!(frame, FrameEvent::Present { .. }) {
                    pane.trace.did_present();
                    if !replace(&mut pane.has_frame, true) {
                        cx.notify();
                    }
                }
                pane.surface.handle(frame);
            }
            HubEvent::State(_, state) => {
                let mut previous = replace(&mut pane.state, *state);
                if previous.input_method != pane.state.input_method {
                    // This also runs a frame, which is when GPUI asks whether the input method is wanted.
                    window.invalidate_character_coordinates();
                    previous.input_method = pane.state.input_method.clone();
                }
                if previous != pane.state {
                    cx.notify();
                }
            }
            HubEvent::Cursor(_, cursor) => {
                if replace(&mut pane.cursor, cursor) != cursor {
                    cx.notify();
                }
            }
            HubEvent::Disconnected => {}
        }
        self.check_import(index);
    }

    /// The desktop's compositor answers some time after a frame was handled, so this also runs when a pane is painted.
    fn check_import(&mut self, index: usize) {
        let pane = &mut self.panes[index];
        if !pane.presents_from_cpu_memory && pane.surface.import_failed() {
            pane.presents_from_cpu_memory = true;
            self.hub.set_presents_from_cpu_memory(pane.view, true);
        }
    }

    // Commands

    fn focus_pane(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index != self.active {
            self.finish_composition();
            self.active = index;
        }
        if self.palette.is_none()
            && let Some(pane) = self.panes.get(index)
        {
            window.focus(&pane.focus, cx);
        }
        self.sync_views(window);
        cx.notify();
    }

    fn focus_other_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_split {
            self.focus_pane(1 - self.active, window, cx);
        }
    }

    fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn with_active_view(&self, run: impl FnOnce(&Hub, ViewId)) {
        if let Some(pane) = self.panes.get(self.active) {
            run(&self.hub, pane.view);
        }
    }

    fn go_back(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.with_active_view(Hub::go_back);
    }

    fn go_forward(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.with_active_view(Hub::go_forward);
    }

    fn reload(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.with_active_view(Hub::reload);
    }

    fn quit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }

    // Palette

    fn open_palette(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_composition();
        let field = cx.new(|cx| TextField::new(text, cx));
        cx.observe(&field, |shell, _, cx| {
            if let Some(palette) = &mut shell.palette {
                palette.selected = 0;
            }
            cx.notify();
        })
        .detach();
        window.focus(&field.read(cx).focus.clone(), cx);
        self.palette = Some(Palette { field, selected: 0 });
        self.sync_views(window);
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.focus_pane(self.active, window, cx);
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
        } else {
            self.open_palette(String::new(), window, cx);
        }
    }

    fn edit_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(self.active) {
            self.open_palette(pane.state.url.clone(), window, cx);
        }
    }

    fn choices(&self, text: &str) -> Vec<(String, Choice)> {
        let commands: [(&str, Command); 6] = [
            (if self.is_split { "Close split" } else { "Split" }, Self::toggle_split),
            ("Focus other pane", Self::focus_other_pane),
            ("Back", Self::go_back),
            ("Forward", Self::go_forward),
            ("Reload", Self::reload),
            ("Quit", Self::quit),
        ];
        let query = text.trim().to_lowercase();
        let mut choices: Vec<_> = commands
            .into_iter()
            .filter(|(label, _)| label.to_lowercase().contains(&query))
            .map(|(label, command)| (label.to_owned(), Choice::Run(command)))
            .collect();
        if let Some(url) = input::url_from_text(text) {
            choices.insert(0, (format!("Open {url}"), Choice::Open(url)));
        } else if choices.is_empty() {
            let label = format!("Search DuckDuckGo for {}", text.trim());
            choices.push((label, Choice::Open(input::search_url(text))));
        }
        choices
    }

    fn move_selection(&mut self, distance: isize, cx: &mut Context<Self>) {
        let Some(palette) = &self.palette else {
            return;
        };
        let count = self.choices(&palette.field.read(cx).text).len() as isize;
        let selected = (palette.selected as isize + distance).rem_euclid(count) as usize;
        if let Some(palette) = &mut self.palette {
            palette.selected = selected;
        }
        cx.notify();
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = &self.palette else {
            return;
        };
        let choice = self.choices(&palette.field.read(cx).text).into_iter().nth(index);
        self.close_palette(window, cx);
        match choice {
            Some((_, Choice::Open(url))) => self.with_active_view(|hub, view| hub.load(view, &url)),
            Some((_, Choice::Run(command))) => command(self, window, cx),
            None => {}
        }
    }

    // Input

    fn send_mouse(
        &self,
        index: usize,
        position: Point<Pixels>,
        window: &Window,
        event_at: impl FnOnce((i32, i32)) -> MouseEvent,
    ) {
        let pane = &self.panes[index];
        let position = input::position_in_pane(position, pane.origin, window.scale_factor());
        self.hub.mouse_event(pane.view, &event_at(position));
    }

    fn mouse_down(&mut self, index: usize, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let index = *self.grab.get_or_insert(index);
        if index != self.active {
            self.focus_pane(index, window, cx);
        }
        let button = input::button_bit(event.button);
        self.buttons |= button;
        let (buttons, modifiers, clicks) = (self.buttons, &event.modifiers, event.click_count);
        self.send_mouse(index, event.position, window, |position| {
            input::mouse_event(MouseEventType::Down, position, button, buttons, modifiers, clicks)
        });
    }

    fn mouse_up(&mut self, index: usize, event: &MouseUpEvent, window: &Window) {
        let button = input::button_bit(event.button);
        if self.grab != Some(index) || self.buttons & button == 0 {
            return;
        }
        self.buttons &= !button;
        if self.buttons == 0 {
            self.grab = None;
        }
        let (buttons, modifiers, clicks) = (self.buttons, &event.modifiers, event.click_count);
        self.send_mouse(index, event.position, window, |position| {
            input::mouse_event(MouseEventType::Up, position, button, buttons, modifiers, clicks)
        });
    }

    /// Moves the pointer in the pane, or out of it if it was there.
    fn mouse_move(
        &mut self,
        index: usize,
        is_in_pane: bool,
        position: Point<Pixels>,
        modifiers: &Modifiers,
        window: &Window,
    ) {
        let was_in_pane = replace(&mut self.panes[index].is_hovered, is_in_pane);
        let kind = match (is_in_pane, was_in_pane) {
            (true, _) => MouseEventType::Move,
            (false, true) => MouseEventType::Leave,
            (false, false) => return,
        };
        self.send_mouse(index, position, window, |position| {
            input::mouse_event(kind, position, input::BUTTON_NONE, self.buttons, modifiers, 0)
        });
    }

    fn scroll(&self, index: usize, event: &ScrollEvent, window: &Window) {
        self.send_mouse(index, event.position, window, |position| {
            input::wheel_event(event.delta, position, self.buttons, &event.modifiers)
        });
    }

    /// Text reaches the page once because every key press stops here: GPUI types the text of the key presses nobody
    /// stops into the input handler, which is left with what input methods and dead keys commit and compose. A commit
    /// of one byte comes as a made-up key press instead, and is typed as one, unless it ends a composition.
    fn key_down(&mut self, index: usize, event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let pane = &mut self.panes[index];
        let text = event.keystroke.key_char.as_deref();
        // While composing, a key press without text is part of the composition. One with text is its result, which the
        // engine puts in place of the marked text only when it is committed. A key event also holds just one character.
        if !pane.marked_text.is_empty() || text.is_some_and(|text| text.chars().nth(1).is_some()) {
            if let Some(text) = text {
                pane.marked_text.clear();
                self.hub.commit_text(pane.view, text);
            }
            return;
        }
        let is_shift_held = window.modifiers().shift;
        if let Some(event) = input::key_event(&event.keystroke, is_shift_held, true, event.is_held) {
            self.hub.key_event(pane.view, &event);
        }
    }

    fn key_up(&mut self, index: usize, event: &KeyUpEvent, window: &Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if let Some(event) = input::key_event(&event.keystroke, window.modifiers().shift, false, false) {
            self.hub.key_event(self.panes[index].view, &event);
        }
    }

    /// Keeps the text that is being composed in the active pane.
    fn finish_composition(&mut self) {
        if let Some(pane) = self.panes.get_mut(self.active)
            && !pane.marked_text.is_empty()
        {
            self.hub.commit_text(pane.view, &take(&mut pane.marked_text));
        }
    }

    // Rendering

    fn render_button(
        &self,
        label: &'static str,
        glyph: &'static str,
        is_enabled: bool,
        command: Command,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(label)
            .role(Role::Button)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(32.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .text_size(px(18.0))
            .text_color(rgb(if is_enabled { ICON } else { DISABLED }))
            .when(is_enabled, |button| {
                button
                    .hover(|style| style.bg(rgba(HOVER)))
                    .on_click(cx.listener(move |shell, _, window, cx| command(shell, window, cx)))
            })
            .child(glyph)
    }

    fn render_toolbar(&self, state: &ViewState, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .px(px(8.0))
            .h(px(TOOLBAR_HEIGHT))
            .bg(rgb(TOOLBAR))
            .child(self.render_button("Back", "←", state.can_navigate_back, Self::go_back, cx))
            .child(self.render_button("Forward", "→", state.can_navigate_forward, Self::go_forward, cx))
            .child(self.render_button("Reload", "↻", true, Self::reload, cx))
            .child(
                div()
                    .id("location")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(10.0))
                    .ml(px(6.0))
                    .px(px(10.0))
                    .h(px(28.0))
                    .rounded(px(7.0))
                    .bg(rgba(FIELD))
                    .on_click(cx.listener(|shell, _, window, cx| shell.edit_location(window, cx)))
                    .child(
                        div()
                            .max_w(relative(0.6))
                            .truncate()
                            .child(if state.is_loading && state.title.is_empty() {
                                "Loading…".to_owned()
                            } else {
                                state.title.clone()
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(MUTED))
                            .child(state.url.clone()),
                    ),
            )
    }

    fn render_pane(&self, index: usize, cx: &Context<Self>) -> Div {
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

    fn render_palette(&self, palette: &Palette, cx: &Context<Self>) -> Div {
        let choices = self.choices(&palette.field.read(cx).text);
        let rows = choices.into_iter().enumerate().map(|(index, (label, _))| {
            div()
                .id(index)
                .flex()
                .items_center()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .when(index == palette.selected, |row| row.bg(rgb(SELECTED_ROW)))
                .when(index != palette.selected, |row| {
                    row.hover(|style| style.bg(rgba(HOVER)))
                })
                .on_click(cx.listener(move |shell, _, window, cx| shell.choose(index, window, cx)))
                .child(div().truncate().child(label))
        });
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(96.0))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|shell, _, window, cx| shell.close_palette(window, cx)),
            )
            .child(
                div()
                    .key_context("Palette")
                    .on_action(cx.listener(|shell, _: &Previous, _, cx| shell.move_selection(-1, cx)))
                    .on_action(cx.listener(|shell, _: &Next, _, cx| shell.move_selection(1, cx)))
                    .on_action(cx.listener(|shell, _: &Confirm, window, cx| {
                        if let Some(selected) = shell.palette.as_ref().map(|palette| palette.selected) {
                            shell.choose(selected, window, cx);
                        }
                    }))
                    .on_action(cx.listener(|shell, _: &Dismiss, window, cx| shell.close_palette(window, cx)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .w(px(560.0))
                    .max_w_full()
                    .p(px(6.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(rgba(EDGE))
                    .bg(rgba(PALETTE))
                    .shadow_lg()
                    .child(palette.field.clone())
                    .children(rows),
            )
    }
}

fn cursor_style(cursor: Cursor) -> CursorStyle {
    match cursor {
        // GPUI cannot hide the cursor over an element.
        Cursor::Arrow | Cursor::Hidden => CursorStyle::Arrow,
        Cursor::Text => CursorStyle::IBeam,
        Cursor::Pointer => CursorStyle::PointingHand,
        Cursor::ResizeHorizontal => CursorStyle::ResizeLeftRight,
        Cursor::ResizeVertical => CursorStyle::ResizeUpDown,
        Cursor::NotAllowed => CursorStyle::OperationNotAllowed,
    }
}

fn listen_to_mouse(shell: &Entity<Shell>, index: usize, hitbox: &Hitbox, window: &mut Window) {
    window.on_mouse_event({
        let (shell, hitbox) = (shell.clone(), hitbox.clone());
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                shell.update(cx, |shell, cx| shell.mouse_down(index, event, window, cx));
            }
        }
    });
    window.on_mouse_event({
        let shell = shell.clone();
        move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                shell.update(cx, |shell, _| shell.mouse_up(index, event, window));
            }
        }
    });
    window.on_mouse_event({
        let (shell, hitbox) = (shell.clone(), hitbox.clone());
        move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let is_over_pane = hitbox.is_hovered(window);
                shell.update(cx, |shell, _| {
                    let is_in_pane = shell.grab.map_or(is_over_pane, |grab| grab == index);
                    shell.mouse_move(index, is_in_pane, event.position, &event.modifiers, window);
                });
            }
        }
    });
    window.on_mouse_event({
        let shell = shell.clone();
        move |event: &MouseExitEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                shell.update(cx, |shell, _| {
                    shell.grab = None;
                    shell.buttons = 0;
                    shell.mouse_move(index, false, event.position, &event.modifiers, window);
                });
            }
        }
    });
    window.on_mouse_event({
        let (shell, hitbox) = (shell.clone(), hitbox.clone());
        move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                shell.update(cx, |shell, _| shell.scroll(index, event, window));
            }
        }
    });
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
        let panes = if self.is_split {
            panes
                .child(self.render_pane(0, cx).flex_none().w(left_width))
                .child(div().flex_none().w(px(PANE_GAP)).h_full().bg(rgb(STRIP)))
                .child(self.render_pane(1, cx).flex_1())
        } else {
            panes.child(self.render_pane(self.active, cx).flex_1())
        };

        root.on_action(cx.listener(|shell, _: &TogglePalette, window, cx| shell.toggle_palette(window, cx)))
            .on_action(cx.listener(|shell, _: &EditLocation, window, cx| shell.edit_location(window, cx)))
            .on_action(cx.listener(|shell, _: &ToggleSplit, window, cx| shell.toggle_split(window, cx)))
            .on_action(cx.listener(|shell, _: &FocusOtherPane, window, cx| shell.focus_other_pane(window, cx)))
            .on_action(cx.listener(|shell, _: &GoBack, window, cx| shell.go_back(window, cx)))
            .on_action(cx.listener(|shell, _: &GoForward, window, cx| shell.go_forward(window, cx)))
            .on_action(cx.listener(|shell, _: &Reload, window, cx| shell.reload(window, cx)))
            .on_action(cx.listener(|shell, _: &Quit, window, cx| shell.quit(window, cx)))
            .child(self.render_toolbar(&state, cx))
            .child(panes)
            .children(self.palette.as_ref().map(|palette| self.render_palette(palette, cx)))
    }
}

/// What input methods and dead keys do to the page in the active pane. The page keeps its own text, so the ranges that
/// GPUI asks about only ever cover the marked text.
impl EntityInputHandler for Shell {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked_text = &self.panes.get(self.active)?.marked_text;
        (!marked_text.is_empty()).then(|| 0..utf16_length(marked_text))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.finish_composition();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, _: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(self.active) else {
            return;
        };
        let was_composing = !take(&mut pane.marked_text).is_empty();
        if !text.is_empty() {
            self.hub.commit_text(pane.view, text);
        } else if was_composing {
            self.hub.set_marked_text(pane.view, "");
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            self.replace_text_in_range(range, text, window, cx);
        } else if let Some(pane) = self.panes.get_mut(self.active) {
            pane.marked_text = text.to_owned();
            self.hub.set_marked_text(pane.view, text);
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let caret = self.panes.get(self.active)?.state.input_method.caret_rect?;
        let to_logical = |length: i32| px(length as f32 / window.scale_factor());
        Some(Bounds::new(
            element_bounds.origin + point(to_logical(caret.x), to_logical(caret.y)),
            size(
                to_logical(caret.width).max(px(1.0)),
                to_logical(caret.height).max(px(1.0)),
            ),
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.panes
            .get(self.active)
            .is_some_and(|pane| pane.state.input_method.is_enabled)
    }
}

fn utf16_length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The byte offset of the character at a UTF-16 offset.
fn byte_offset(text: &str, utf16_offset: usize) -> usize {
    let mut utf16_position = 0;
    text.char_indices()
        .find(|(_, character)| {
            let is_found = utf16_position >= utf16_offset;
            utf16_position += character.len_utf16();
            is_found
        })
        .map_or(text.len(), |(offset, _)| offset)
}

/// A single line of text. Its ranges are in bytes.
/// shortcut: the caret moves by code points, use grapheme clusters when this becomes a real text field.
struct TextField {
    focus: FocusHandle,
    text: String,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    /// The line as it was painted last, and where.
    layout: Option<(ShapedLine, Point<Pixels>)>,
}

impl TextField {
    /// The text starts out selected.
    fn new(text: String, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            selection: 0..text.len(),
            text,
            marked: None,
            layout: None,
        }
    }

    fn previous_offset(&self) -> usize {
        let before = &self.text[..self.selection.end];
        before.char_indices().next_back().map_or(0, |(offset, _)| offset)
    }

    fn next_offset(&self) -> usize {
        let offset = self.selection.end;
        let next = self.text[offset..].chars().next();
        offset + next.map_or(0, char::len_utf8)
    }

    fn select(&mut self, selection: Range<usize>, cx: &mut Context<Self>) {
        self.selection = selection;
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.select(offset..offset, cx);
    }

    /// Replaces the range, or else the marked text, or else the selection, and returns where the new text is.
    fn replace(&mut self, range_utf16: Option<Range<usize>>, text: &str, cx: &mut Context<Self>) -> Range<usize> {
        let text = text.replace('\n', " ");
        let marked = self.marked.take();
        let range = range_utf16
            .map(|range| byte_offset(&self.text, range.start)..byte_offset(&self.text, range.end))
            .or(marked)
            .unwrap_or(self.selection.clone());
        self.text.replace_range(range.clone(), &text);
        let end = range.start + text.len();
        self.move_to(end, cx);
        range.start..end
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.selection.start = self.previous_offset();
        }
        self.replace(None, "", cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.selection.end = self.next_offset();
        }
        self.replace(None, "", cx);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.selection.is_empty() {
            self.previous_offset()
        } else {
            self.selection.start
        };
        self.move_to(offset, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.selection.is_empty() {
            self.next_offset()
        } else {
            self.selection.end
        };
        self.move_to(offset, cx);
    }

    /// The line to paint, and where it starts, so that the caret is inside the bounds.
    fn shape(&self, bounds: Bounds<Pixels>, window: &Window) -> (ShapedLine, Point<Pixels>) {
        let style = window.text_style();
        let run = |len: usize, color: u32, is_marked: bool| TextRun {
            len,
            font: style.font(),
            color: rgb(color).into(),
            background_color: None,
            underline: is_marked.then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(rgb(color).into()),
                wavy: false,
            }),
            strikethrough: None,
        };
        let (text, runs) = if self.text.is_empty() {
            let placeholder = "Search, enter an address or run a command";
            (placeholder.to_owned(), vec![run(placeholder.len(), MUTED, false)])
        } else {
            let marked = self.marked.clone().unwrap_or(0..0);
            let mut runs = vec![
                run(marked.start, TEXT, false),
                run(marked.len(), TEXT, true),
                run(self.text.len() - marked.end, TEXT, false),
            ];
            runs.retain(|run| run.len > 0);
            (self.text.clone(), runs)
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(text.into(), font_size, &runs, None);
        let overflow = line.x_for_index(self.selection.end) + px(2.0) - bounds.size.width;
        let origin = point(bounds.left() - overflow.max(px(0.0)), bounds.top());
        (line, origin)
    }
}

impl Render for TextField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = cx.entity();
        div()
            .track_focus(&self.focus)
            .flex_none()
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .bg(rgba(FIELD))
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(|field, _: &Home, _, cx| field.move_to(0, cx)))
            .on_action(cx.listener(|field, _: &End, _, cx| field.move_to(field.text.len(), cx)))
            .on_action(cx.listener(|field, _: &SelectAll, _, cx| field.select(0..field.text.len(), cx)))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let (focus, selection, (line, origin)) = {
                            let field = field.read(cx);
                            (
                                field.focus.clone(),
                                field.selection.clone(),
                                field.shape(bounds, window),
                            )
                        };
                        window.handle_input(&focus, ElementInputHandler::new(bounds, field.clone()), cx);

                        let height = px(18.0);
                        let top = bounds.top() + (bounds.size.height - height) / 2.0;
                        let left = origin.x + line.x_for_index(selection.start);
                        let right = origin.x + line.x_for_index(selection.end);
                        if !selection.is_empty() {
                            let bounds = Bounds::new(point(left, top), size(right - left, height));
                            window.paint_quad(fill(bounds, rgb(SELECTED_ROW)));
                        }
                        // A glyph that cannot be painted leaves a hole, which is all there is to do about it.
                        line.paint(origin, bounds.size.height, TextAlign::Left, None, window, cx)
                            .ok();
                        if selection.is_empty() && focus.is_focused(window) {
                            let bounds = Bounds::new(point(right, top), size(px(1.0), height));
                            window.paint_quad(fill(bounds, rgb(TEXT)));
                        }
                        field.update(cx, |field, _| field.layout = Some((line, origin)));
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = byte_offset(&self.text, range.start)..byte_offset(&self.text, range.end);
        *adjusted_range = Some(utf16_length(&self.text[..range.start])..utf16_length(&self.text[..range.end]));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: utf16_length(&self.text[..self.selection.start])..utf16_length(&self.text[..self.selection.end]),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.marked.as_ref()?;
        Some(utf16_length(&self.text[..marked.start])..utf16_length(&self.text[..marked.end]))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let marked = self.replace(range, text, cx);
        if let Some(selection) = selection {
            let offset = |utf16_offset| marked.start + byte_offset(&self.text[marked.clone()], utf16_offset);
            self.selection = offset(selection.start)..offset(selection.end);
        }
        self.marked = (!marked.is_empty()).then_some(marked);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, origin) = self.layout.as_ref()?;
        let left = origin.x + line.x_for_index(byte_offset(&self.text, range.start));
        Some(Bounds::new(
            point(left, element_bounds.top()),
            size(px(1.0), element_bounds.size.height),
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
