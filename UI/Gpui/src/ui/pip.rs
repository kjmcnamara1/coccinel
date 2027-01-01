/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Floating Picture-in-Picture window hosting a video's Hub view.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, DispatchPhase, FocusHandle, HitboxBehavior, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ResizeEdge, ScrollEvent, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, canvas, div, point, px, rgb, rgba,
    size,
};
use serde::{Deserialize, Serialize};

use super::interaction::cursor_style;
use super::tabs::{focus_owner_view, set_owner_pip};
use super::theme::PAGE;
use crate::hub::{
    Cursor, Hub, HubEvent, InteractionEvent, MediaSessionAction, MediaSessionEvent, MediaSessionPlaybackState,
    MediaSessionState, PipControl, PipEvent,
};
use crate::input;
use crate::page_surface::{PageCompositor, PageSurface};
use crate::types::{FrameEvent, MouseEventType, Size, ViewId};

const MIN_WIDTH: i32 = 240;
const MIN_HEIGHT: i32 = 100;
const RESIZE_MARGIN: f32 = 6.0;
const DRAG_THRESHOLD: f32 = 4.0;
const SEEK_OFFSET_SECS: f64 = 10.0;
const DEFAULT_SCREEN: Size = Size {
    width: 1920,
    height: 1080,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SavedPipSize {
    width: i32,
    height: i32,
}

fn load_saved_size(path: &Path) -> Option<Size> {
    let text = std::fs::read_to_string(path).ok()?;
    let saved: SavedPipSize = serde_json::from_str(&text).ok()?;
    (saved.width >= MIN_WIDTH && saved.height >= MIN_HEIGHT).then_some(Size {
        width: saved.width,
        height: saved.height,
    })
}

fn save_size(path: &Path, size: Size) {
    if size.width < MIN_WIDTH || size.height < MIN_HEIGHT {
        return;
    }
    let Ok(json) = serde_json::to_string(&SavedPipSize {
        width: size.width,
        height: size.height,
    }) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn aspect_ratio(video_size: Size) -> Size {
    if video_size.width <= 0 || video_size.height <= 0 {
        Size { width: 16, height: 9 }
    } else {
        video_size
    }
}

fn size_with_width(ratio: Size, width: i32) -> Size {
    let height = (i64::from(width) * i64::from(ratio.height) / i64::from(ratio.width)).max(1);
    Size {
        width,
        height: height.min(i64::from(i32::MAX)) as i32,
    }
}

fn size_with_height(ratio: Size, height: i32) -> Size {
    let width = (i64::from(height) * i64::from(ratio.width) / i64::from(ratio.height)).max(1);
    Size {
        width: width.min(i64::from(i32::MAX)) as i32,
        height,
    }
}

fn minimum_size(video_size: Size) -> Size {
    let ratio = aspect_ratio(video_size);
    let min = size_with_width(ratio, MIN_WIDTH);
    if min.height < MIN_HEIGHT {
        size_with_height(ratio, MIN_HEIGHT)
    } else {
        min
    }
}

fn maximum_size(video_size: Size, screen_size: Size) -> Size {
    let ratio = aspect_ratio(video_size);
    let max_w = (screen_size.width / 2).max(MIN_WIDTH);
    let max_h = (screen_size.height / 2).max(MIN_HEIGHT);
    let max = size_with_width(ratio, max_w);
    if max.height > max_h {
        size_with_height(ratio, max_h)
    } else {
        max
    }
}

fn size_for_video_size(window_size: Size, video_size: Size, screen_size: Size) -> Size {
    let min = minimum_size(video_size);
    if window_size.width <= min.width {
        return min;
    }
    let max = maximum_size(video_size, screen_size);
    if window_size.width >= max.width {
        return max;
    }
    size_with_width(aspect_ratio(video_size), window_size.width)
}

fn initial_size(video_size: Size, screen_size: Size, preferred: Option<Size>) -> Size {
    let desired = preferred.unwrap_or(Size {
        width: screen_size.width / 4,
        height: 0,
    });
    size_for_video_size(desired, video_size, screen_size)
}

fn resize_edges_for(pos: Point<Pixels>, win_size: Size) -> Option<ResizeEdge> {
    let x = pos.x.as_f32();
    let y = pos.y.as_f32();
    let w = win_size.width as f32;
    let h = win_size.height as f32;
    let left = x < RESIZE_MARGIN;
    let right = x >= w - RESIZE_MARGIN;
    let top = y < RESIZE_MARGIN;
    let bottom = y >= h - RESIZE_MARGIN;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(ResizeEdge::TopLeft),
        (_, true, true, _) => Some(ResizeEdge::TopRight),
        (true, _, _, true) => Some(ResizeEdge::BottomLeft),
        (_, true, _, true) => Some(ResizeEdge::BottomRight),
        (true, _, _, _) => Some(ResizeEdge::Left),
        (_, true, _, _) => Some(ResizeEdge::Right),
        (_, _, true, _) => Some(ResizeEdge::Top),
        (_, _, _, true) => Some(ResizeEdge::Bottom),
        _ => None,
    }
}

fn screen_size_of(window: &Window, cx: &App) -> Size {
    window
        .display(cx)
        .map(|display| {
            let bounds = display.bounds();
            Size {
                width: bounds.size.width.as_f32().round() as i32,
                height: bounds.size.height.as_f32().round() as i32,
            }
        })
        .filter(|size| size.width > 0 && size.height > 0)
        .unwrap_or(DEFAULT_SCREEN)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PressClaim {
    Unknown,
    Page,
    Window,
}

struct Press {
    position: Point<Pixels>,
    claim: PressClaim,
    is_moving: bool,
}

pub(super) struct PipWindow {
    pub(super) view: ViewId,
    owner_view: ViewId,
    hub: Hub,
    uses_cpu_frames: bool,
    state_path: Option<PathBuf>,
    compositor: Option<PageCompositor>,
    surface: Option<PageSurface>,
    focus: FocusHandle,
    cursor: Cursor,
    viewport: Option<(Size, f32)>,
    logical_size: Size,
    video_ratio: Size,
    origin: Point<Pixels>,
    has_frame: bool,
    is_hovered: bool,
    is_muted: bool,
    media_session: Option<MediaSessionState>,
    press: Option<Press>,
    buttons: u8,
    is_closed: bool,
}

impl PipWindow {
    #[allow(clippy::too_many_arguments)]
    fn new(
        view: ViewId,
        owner_view: ViewId,
        initial: Size,
        video_size: Size,
        state_path: Option<PathBuf>,
        hub: Hub,
        uses_cpu_frames: bool,
        media_session: Option<MediaSessionState>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            view,
            owner_view,
            hub,
            uses_cpu_frames,
            state_path,
            compositor: None,
            surface: None,
            focus: cx.focus_handle(),
            cursor: Cursor::Arrow,
            viewport: None,
            logical_size: initial,
            video_ratio: aspect_ratio(video_size),
            origin: Point::default(),
            has_frame: false,
            is_hovered: false,
            is_muted: false,
            media_session,
            press: None,
            buttons: 0,
            is_closed: false,
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let hub = self.hub.clone();
        let release = Arc::new(move |page, bitmap| hub.release_backing_store(page, bitmap));
        let compositor = PageCompositor::new(window, release)?;
        let surface = compositor.create_page()?;
        if self.uses_cpu_frames {
            self.hub.set_presents_from_cpu_memory(self.view, true);
        }
        self.hub.set_scales_frames_to_fit(self.view, true);
        self.hub.enable_picture_in_picture_controls(self.view);

        let scale = window.scale_factor();
        let px_size = Size {
            width: (self.logical_size.width as f32 * scale).round() as i32,
            height: (self.logical_size.height as f32 * scale).round() as i32,
        };
        surface.set_visible(true);
        self.hub.set_visible(self.view, true);
        self.hub.set_viewport(self.view, px_size, scale.into());
        self.hub.pip_did_resize(self.view, self.logical_size);
        self.viewport = Some((px_size, scale));
        self.compositor = Some(compositor);
        self.surface = Some(surface);

        let owner = self.owner_view;
        cx.defer(move |cx| set_owner_pip(owner, true, cx));

        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = shell.update(cx, |pip, cx| pip.finish_close(window, Some(false), cx));
            false
        });
        window.set_window_title("Picture-in-Picture");
        cx.notify();
        Ok(())
    }

    fn finish_close(&mut self, window: &mut Window, video_keeps_playing: Option<bool>, cx: &mut Context<Self>) {
        if self.is_closed {
            return;
        }
        self.is_closed = true;
        if let Some(path) = &self.state_path {
            save_size(path, self.logical_size);
        }
        self.surface = None;
        self.compositor = None;
        let owner = self.owner_view;
        cx.defer(move |cx| set_owner_pip(owner, false, cx));
        if let Some(keeps_playing) = video_keeps_playing {
            self.hub.pip_did_close(self.view, keeps_playing);
        } else {
            self.hub.close_view(self.view);
        }
        window.remove_window();
    }

    fn is_playing(&self) -> bool {
        self.media_session
            .as_ref()
            .is_some_and(|s| s.playback_state == MediaSessionPlaybackState::Playing)
    }

    fn toggle_play_pause(&self) {
        let action = if self.is_playing() {
            MediaSessionAction::Pause
        } else {
            MediaSessionAction::Play
        };
        self.hub.media_session_action(action, None, None, None);
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.is_muted = !self.is_muted;
        self.hub.toggle_mute(self.owner_view);
        cx.notify();
    }

    fn back_to_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = self.owner_view;
        cx.defer(move |cx| focus_owner_view(owner, cx));
        self.finish_close(window, Some(true), cx);
    }

    fn place_surface(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(surface) = &self.surface else {
            return;
        };
        let scale = window.scale_factor();
        let [x, y, width, height] =
            [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height].map(|v| v.as_f32().round());
        if width < 1.0 || height < 1.0 {
            return;
        }
        let mut next_logical = Size {
            width: width as i32,
            height: height as i32,
        };
        // Wayland has no window aspect-ratio hint, so nudge dragged resizes back to the video's aspect ratio.
        let expected_h = size_with_width(self.video_ratio, next_logical.width).height;
        if (next_logical.height - expected_h).abs() > 2 && next_logical != self.logical_size {
            let clamped = size_for_video_size(next_logical, self.video_ratio, screen_size_of(window, cx));
            next_logical = clamped;
            window.resize(size(px(clamped.width as f32), px(clamped.height as f32)));
        }
        self.origin = point(px(x), px(y));
        surface.set_placement(
            x as i32,
            y as i32,
            next_logical.width,
            next_logical.height,
            scale.into(),
        );
        let next = (
            Size {
                width: (next_logical.width as f32 * scale).round() as i32,
                height: (next_logical.height as f32 * scale).round() as i32,
            },
            scale,
        );
        if self.viewport != Some(next) {
            self.viewport = Some(next);
            self.hub.set_viewport(self.view, next.0, scale.into());
        }
        if self.logical_size != next_logical {
            self.logical_size = next_logical;
            self.hub.pip_did_resize(self.view, next_logical);
        }
    }

    pub(super) fn handle_hub_event(&mut self, event: HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            HubEvent::Frame(_, frame) => {
                if let Some(surface) = &self.surface {
                    let presented = matches!(frame, FrameEvent::Present { .. });
                    surface.handle(frame);
                    if presented && !self.has_frame {
                        self.has_frame = true;
                        cx.notify();
                    }
                }
            }
            HubEvent::Interaction(InteractionEvent::Cursor(_, cursor)) => {
                self.cursor = cursor;
                cx.notify();
            }
            HubEvent::Interaction(InteractionEvent::SetClipboardText(text, _)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            HubEvent::MediaSession(MediaSessionEvent::Updated(state)) => {
                self.media_session = state.map(|s| *s);
                cx.notify();
            }
            HubEvent::Pip(PipEvent::Hide) => {
                if let Some(surface) = &self.surface {
                    surface.set_visible(false);
                }
                self.hub.set_visible(self.view, false);
                self.has_frame = false;
                cx.notify();
            }
            HubEvent::Pip(PipEvent::SetVideoSize { video_size }) => {
                self.video_ratio = aspect_ratio(video_size);
                let next_logical = size_for_video_size(self.logical_size, video_size, screen_size_of(window, cx));
                if next_logical != self.logical_size {
                    self.logical_size = next_logical;
                    window.resize(size(px(next_logical.width as f32), px(next_logical.height as f32)));
                    let scale = window.scale_factor();
                    let next = (
                        Size {
                            width: (next_logical.width as f32 * scale).round() as i32,
                            height: (next_logical.height as f32 * scale).round() as i32,
                        },
                        scale,
                    );
                    if self.viewport != Some(next) {
                        self.viewport = Some(next);
                        self.hub.set_viewport(self.view, next.0, scale.into());
                    }
                    self.hub.pip_did_resize(self.view, next_logical);
                    cx.notify();
                }
            }
            HubEvent::Pip(PipEvent::Close { .. }) => {
                self.finish_close(window, None, cx);
            }
            HubEvent::Pip(PipEvent::ControlActivated { control }) => match control {
                PipControl::BackToTab => self.back_to_tab(window, cx),
                PipControl::Close => self.finish_close(window, Some(false), cx),
            },
            HubEvent::Pip(PipEvent::MouseDownHandled { cancelled }) => {
                if let Some(press) = &mut self.press
                    && press.claim == PressClaim::Unknown
                {
                    press.claim = if cancelled {
                        PressClaim::Page
                    } else {
                        PressClaim::Window
                    };
                }
            }
            _ => {}
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let mods = &event.keystroke.modifiers;
        if !mods.control && !mods.alt && !mods.platform {
            match event.keystroke.key.as_str() {
                "escape" | "q" => {
                    self.finish_close(window, Some(false), cx);
                    return;
                }
                "b" => {
                    self.back_to_tab(window, cx);
                    return;
                }
                "space" | "k" => {
                    self.toggle_play_pause();
                    return;
                }
                "m" => {
                    self.toggle_mute(cx);
                    return;
                }
                "left" | "j" => {
                    self.hub
                        .media_session_action(MediaSessionAction::SeekBackward, Some(SEEK_OFFSET_SECS), None, None);
                    return;
                }
                "right" | "l" => {
                    self.hub
                        .media_session_action(MediaSessionAction::SeekForward, Some(SEEK_OFFSET_SECS), None, None);
                    return;
                }
                "p" => {
                    self.hub
                        .media_session_action(MediaSessionAction::PreviousTrack, None, None, None);
                    return;
                }
                "n" => {
                    self.hub
                        .media_session_action(MediaSessionAction::NextTrack, None, None, None);
                    return;
                }
                _ => {}
            }
        }
        let is_shift = window.modifiers().shift;
        if let Some(ev) = input::key_event(&event.keystroke, is_shift, true, event.is_held) {
            self.hub.key_event(self.view, &ev);
        }
    }

    fn send_mouse(
        &self,
        position: Point<Pixels>,
        window: &Window,
        event_at: impl FnOnce((i32, i32)) -> crate::types::MouseEvent,
    ) {
        let pos = input::position_in_pane(position, self.origin, window.scale_factor());
        self.hub.mouse_event(self.view, &event_at(pos));
    }

    fn overlay_button(
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.0))
            .min_w(px(26.0))
            .px(px(6.0))
            .rounded(px(999.0))
            .bg(rgba(0x0000_0099))
            .hover(|s| s.bg(rgba(0x3333_33cc)))
            .text_size(px(12.0))
            .text_color(rgb(0xff_ffff))
            .child(label)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |pip, _, window, cx| {
                cx.stop_propagation();
                on_click(pip, window, cx);
            }))
    }
}

impl Render for PipWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let cursor = cursor_style(self.cursor);
        let is_hovered = self.is_hovered;
        let is_playing = self.is_playing();
        let is_muted = self.is_muted;
        let title = self
            .media_session
            .as_ref()
            .map(|s| s.title.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or("Picture-in-Picture")
            .to_owned();

        div()
            .relative()
            .size_full()
            .rounded(px(10.0))
            .overflow_hidden()
            .when(!self.has_frame, |el| el.bg(rgb(PAGE)))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|pip, event: &KeyDownEvent, window, cx| pip.key_down(event, window, cx)))
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        entity.update(cx, |pip, cx| pip.place_surface(bounds, window, cx));
                        window.set_cursor_style(cursor, &hitbox);
                        let (e_down, h_down) = (entity.clone(), hitbox.clone());
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble && h_down.is_hovered(window) {
                                e_down.update(cx, |pip, _| {
                                    if event.button == MouseButton::Left
                                        && let Some(edge) = resize_edges_for(event.position, pip.logical_size)
                                    {
                                        window.start_window_resize(edge);
                                        return;
                                    }
                                    if event.button == MouseButton::Left {
                                        pip.press = Some(Press {
                                            position: event.position,
                                            claim: PressClaim::Unknown,
                                            is_moving: false,
                                        });
                                    }
                                    let button = input::button_bit(event.button);
                                    pip.buttons |= button;
                                    let (buttons, mods, clicks) = (pip.buttons, &event.modifiers, event.click_count);
                                    pip.send_mouse(event.position, window, |pos| {
                                        input::mouse_event(MouseEventType::Down, pos, button, buttons, mods, clicks)
                                    });
                                });
                            }
                        });
                        let e_up = entity.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                e_up.update(cx, |pip, _| {
                                    let was_moving = pip.press.take().is_some_and(|p| p.is_moving);
                                    if was_moving {
                                        pip.buttons = 0;
                                        return;
                                    }
                                    let button = input::button_bit(event.button);
                                    if pip.buttons & button == 0 {
                                        return;
                                    }
                                    pip.buttons &= !button;
                                    let (buttons, mods, clicks) = (pip.buttons, &event.modifiers, event.click_count);
                                    pip.send_mouse(event.position, window, |pos| {
                                        input::mouse_event(MouseEventType::Up, pos, button, buttons, mods, clicks)
                                    });
                                });
                            }
                        });
                        let (e_move, h_move) = (entity.clone(), hitbox.clone());
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                let hovered = h_move.is_hovered(window);
                                e_move.update(cx, |pip, cx| {
                                    if let Some(press) = &mut pip.press {
                                        if press.is_moving {
                                            return;
                                        }
                                        if press.claim == PressClaim::Window {
                                            let dx = (event.position.x - press.position.x).as_f32().abs();
                                            let dy = (event.position.y - press.position.y).as_f32().abs();
                                            if dx + dy >= DRAG_THRESHOLD {
                                                press.is_moving = true;
                                                window.start_window_move();
                                                return;
                                            }
                                        }
                                    }
                                    let was = std::mem::replace(&mut pip.is_hovered, hovered);
                                    if was != hovered {
                                        cx.notify();
                                    }
                                    let kind = match (hovered, was) {
                                        (true, _) => MouseEventType::Move,
                                        (false, true) => MouseEventType::Leave,
                                        (false, false) => return,
                                    };
                                    pip.send_mouse(event.position, window, |pos| {
                                        input::mouse_event(
                                            kind,
                                            pos,
                                            input::BUTTON_NONE,
                                            pip.buttons,
                                            &event.modifiers,
                                            0,
                                        )
                                    });
                                });
                            }
                        });
                        let e_exit = entity.clone();
                        window.on_mouse_event(move |event: &MouseExitEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                e_exit.update(cx, |pip, cx| {
                                    pip.press = None;
                                    pip.buttons = 0;
                                    if std::mem::replace(&mut pip.is_hovered, false) {
                                        cx.notify();
                                        pip.send_mouse(event.position, window, |pos| {
                                            input::mouse_event(
                                                MouseEventType::Leave,
                                                pos,
                                                input::BUTTON_NONE,
                                                0,
                                                &event.modifiers,
                                                0,
                                            )
                                        });
                                    }
                                });
                            }
                        });
                        let (e_scroll, h_scroll) = (entity.clone(), hitbox.clone());
                        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble && h_scroll.should_handle_scroll(window) {
                                e_scroll.update(cx, |pip, _| {
                                    pip.send_mouse(event.position, window, |pos| {
                                        input::wheel_event(event.delta, pos, pip.buttons, &event.modifiers)
                                    });
                                });
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .when(is_hovered, |el| {
                el.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .p(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .bg(rgba(0x0000_0077))
                                .text_size(px(11.0))
                                .text_color(rgb(0xff_ffff))
                                .child(title),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.0))
                                .child(Self::overlay_button("pip-back", "↩", cx, |pip, window, cx| {
                                    pip.back_to_tab(window, cx);
                                }))
                                .child(Self::overlay_button("pip-close", "×", cx, |pip, window, cx| {
                                    pip.finish_close(window, Some(false), cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .p(px(8.0))
                        .child(Self::overlay_button("pip-prev", "⏮", cx, |pip, _, _| {
                            pip.hub
                                .media_session_action(MediaSessionAction::PreviousTrack, None, None, None);
                        }))
                        .child(Self::overlay_button("pip-back10", "-10", cx, |pip, _, _| {
                            pip.hub.media_session_action(
                                MediaSessionAction::SeekBackward,
                                Some(SEEK_OFFSET_SECS),
                                None,
                                None,
                            );
                        }))
                        .child(Self::overlay_button(
                            "pip-play",
                            if is_playing { "⏸" } else { "▶" },
                            cx,
                            |pip, _, _| pip.toggle_play_pause(),
                        ))
                        .child(Self::overlay_button("pip-fwd10", "+10", cx, |pip, _, _| {
                            pip.hub.media_session_action(
                                MediaSessionAction::SeekForward,
                                Some(SEEK_OFFSET_SECS),
                                None,
                                None,
                            );
                        }))
                        .child(Self::overlay_button("pip-next", "⏭", cx, |pip, _, _| {
                            pip.hub
                                .media_session_action(MediaSessionAction::NextTrack, None, None, None);
                        }))
                        .child(Self::overlay_button(
                            "pip-mute",
                            if is_muted { "🔇" } else { "🔊" },
                            cx,
                            |pip, _, cx| pip.toggle_mute(cx),
                        )),
                )
            })
    }
}

/// Opens a floating Picture-in-Picture window for a video view owned by `owner_view`.
#[allow(clippy::too_many_arguments)]
pub(super) fn open_pip_window(
    hub: Hub,
    uses_cpu_frames: bool,
    view: ViewId,
    owner_view: ViewId,
    video_size: Size,
    state_path: Option<PathBuf>,
    media_session: Option<MediaSessionState>,
    owner_window: &Window,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let screen = screen_size_of(owner_window, cx);
    let preferred = state_path.as_deref().and_then(load_saved_size);
    let initial = initial_size(video_size, screen, preferred);
    let min = minimum_size(video_size);
    let bounds = Bounds::new(
        point(px(0.0), px(0.0)),
        size(px(initial.width as f32), px(initial.height as f32)),
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        is_resizable: true,
        is_movable: true,
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: Some(size(px(min.width as f32), px(min.height as f32))),
        window_background: WindowBackgroundAppearance::Transparent,
        inactive_frame_interval: None,
        app_id: Some("fret-pip".to_owned()),
        ..Default::default()
    };
    let window = cx.open_window(options, move |_, cx| {
        cx.new(|cx| {
            PipWindow::new(
                view,
                owner_view,
                initial,
                video_size,
                state_path,
                hub,
                uses_cpu_frames,
                media_session,
                cx,
            )
        })
    });
    cx.spawn(async move |cx| {
        window.await?.update(cx, |pip, window, cx| {
            let started = pip.start(window, cx);
            if started.is_err() {
                pip.finish_close(window, Some(false), cx);
            }
            started
        })?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_pip_dimensions_preserving_aspect_ratio() {
        let screen = Size {
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            initial_size(
                Size {
                    width: 1280,
                    height: 720,
                },
                screen,
                None,
            ),
            Size {
                width: 480,
                height: 270,
            }
        );
        assert_eq!(
            initial_size(Size { width: 0, height: 0 }, screen, None),
            Size {
                width: 480,
                height: 270,
            }
        );
        assert_eq!(
            initial_size(
                Size { width: 16, height: 9 },
                screen,
                Some(Size {
                    width: 640,
                    height: 360,
                }),
            ),
            Size {
                width: 640,
                height: 360,
            }
        );
        assert_eq!(
            size_for_video_size(
                Size {
                    width: 100,
                    height: 100,
                },
                Size { width: 16, height: 9 },
                screen
            ),
            Size {
                width: 240,
                height: 135,
            }
        );
        assert_eq!(
            size_for_video_size(
                Size {
                    width: 1500,
                    height: 1000,
                },
                Size { width: 16, height: 9 },
                screen
            ),
            Size {
                width: 960,
                height: 540,
            }
        );
    }

    #[test]
    fn detects_resize_edges_and_persists_size() {
        let win = Size {
            width: 400,
            height: 225,
        };
        assert_eq!(
            resize_edges_for(point(px(2.0), px(2.0)), win),
            Some(ResizeEdge::TopLeft)
        );
        assert_eq!(
            resize_edges_for(point(px(398.0), px(223.0)), win),
            Some(ResizeEdge::BottomRight)
        );
        assert_eq!(resize_edges_for(point(px(200.0), px(2.0)), win), Some(ResizeEdge::Top));
        assert_eq!(resize_edges_for(point(px(200.0), px(112.0)), win), None);

        let dir = std::env::temp_dir().join(format!("fret-pip-test-{}", std::process::id()));
        let path = dir.join("pip_state.json");
        save_size(
            &path,
            Size {
                width: 512,
                height: 288,
            },
        );
        assert_eq!(
            load_saved_size(&path),
            Some(Size {
                width: 512,
                height: 288,
            })
        );
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(load_saved_size(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
