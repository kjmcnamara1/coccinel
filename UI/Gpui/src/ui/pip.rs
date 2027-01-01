/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Floating Picture-in-Picture window hosting a video's Hub view.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, DispatchPhase, FocusHandle, HitboxBehavior, KeyDownEvent, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Task, Window, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowOptions, canvas, div, point, px, rgb, size,
};

use super::interaction::cursor_style;
use super::tabs::focus_owner_view;
use super::theme::PAGE;
use crate::hub::{Cursor, Hub, HubEvent, InteractionEvent, PipControl, PipEvent};
use crate::input;
use crate::page_surface::{PageCompositor, PageSurface};
use crate::types::{FrameEvent, MouseEventType, Size, ViewId};

const MIN_WIDTH: i32 = 240;
const MIN_HEIGHT: i32 = 100;
const DEFAULT_SCREEN: Size = Size {
    width: 1920,
    height: 1080,
};

fn aspect_ratio(video_size: Size) -> Size {
    if video_size.width <= 0 || video_size.height <= 0 {
        Size { width: 16, height: 9 }
    } else {
        video_size
    }
}

fn size_with_width(ratio: Size, width: i32) -> Size {
    Size {
        width,
        height: (width * ratio.height / ratio.width).max(1),
    }
}

fn size_with_height(ratio: Size, height: i32) -> Size {
    Size {
        width: (height * ratio.width / ratio.height).max(1),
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

fn initial_size(video_size: Size, screen_size: Size) -> Size {
    size_for_video_size(
        Size {
            width: screen_size.width / 4,
            height: 0,
        },
        video_size,
        screen_size,
    )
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

pub(super) struct PipWindow {
    pub(super) view: ViewId,
    owner_view: ViewId,
    hub: Hub,
    uses_cpu_frames: bool,
    compositor: Option<PageCompositor>,
    surface: Option<PageSurface>,
    focus: FocusHandle,
    cursor: Cursor,
    viewport: Option<(Size, f32)>,
    logical_size: Size,
    origin: Point<Pixels>,
    has_frame: bool,
    is_hovered: bool,
    buttons: u8,
    is_closed: bool,
}

impl PipWindow {
    fn new(
        view: ViewId,
        owner_view: ViewId,
        initial: Size,
        hub: Hub,
        uses_cpu_frames: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            view,
            owner_view,
            hub,
            uses_cpu_frames,
            compositor: None,
            surface: None,
            focus: cx.focus_handle(),
            cursor: Cursor::Arrow,
            viewport: None,
            logical_size: initial,
            origin: Point::default(),
            has_frame: false,
            is_hovered: false,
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

        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = shell.update(cx, |pip, _| pip.finish_close(window, Some(false)));
            false
        });
        window.set_window_title("Picture-in-Picture");
        cx.notify();
        Ok(())
    }

    fn finish_close(&mut self, window: &mut Window, video_keeps_playing: Option<bool>) {
        if self.is_closed {
            return;
        }
        self.is_closed = true;
        self.surface = None;
        self.compositor = None;
        if let Some(keeps_playing) = video_keeps_playing {
            self.hub.pip_did_close(self.view, keeps_playing);
        } else {
            self.hub.close_view(self.view);
        }
        window.remove_window();
    }

    fn place_surface(&mut self, bounds: Bounds<Pixels>, window: &Window) {
        let Some(surface) = &self.surface else {
            return;
        };
        let scale = window.scale_factor();
        let [x, y, width, height] = [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height]
            .map(|length| length.as_f32().round());
        if width < 1.0 || height < 1.0 {
            return;
        }
        self.origin = point(px(x), px(y));
        surface.set_placement(x as i32, y as i32, width as i32, height as i32, scale.into());
        let next_logical = Size {
            width: width as i32,
            height: height as i32,
        };
        let next = (
            Size {
                width: (width * scale).round() as i32,
                height: (height * scale).round() as i32,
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
            HubEvent::Pip(PipEvent::Hide) => {}
            HubEvent::Pip(PipEvent::SetVideoSize { video_size, .. }) => {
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
                self.finish_close(window, None);
            }
            HubEvent::Pip(PipEvent::ControlActivated { control, .. }) => match control {
                PipControl::BackToTab => {
                    let owner = self.owner_view;
                    cx.defer(move |cx| focus_owner_view(owner, cx));
                    self.finish_close(window, Some(true));
                }
                PipControl::Close => {
                    self.finish_close(window, Some(false));
                }
            },
            _ => {}
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if event.keystroke.key == "escape"
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform
        {
            self.finish_close(window, Some(false));
            return;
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
}

impl Render for PipWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let cursor = cursor_style(self.cursor);
        div()
            .relative()
            .size_full()
            .when(!self.has_frame, |el| el.bg(rgb(PAGE)))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|pip, event: &KeyDownEvent, window, cx| pip.key_down(event, window, cx)))
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        entity.update(cx, |pip, _| pip.place_surface(bounds, window));
                        window.set_cursor_style(cursor, &hitbox);
                        let (e_down, h_down) = (entity.clone(), hitbox.clone());
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble && h_down.is_hovered(window) {
                                e_down.update(cx, |pip, _| {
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
                                e_move.update(cx, |pip, _| {
                                    let was = std::mem::replace(&mut pip.is_hovered, hovered);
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
                                e_exit.update(cx, |pip, _| {
                                    pip.buttons = 0;
                                    if std::mem::replace(&mut pip.is_hovered, false) {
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
    }
}

/// Opens a floating Picture-in-Picture window for a video view owned by `owner_view`.
pub(super) fn open_pip_window(
    hub: Hub,
    uses_cpu_frames: bool,
    view: ViewId,
    owner_view: ViewId,
    video_size: Size,
    owner_window: &Window,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let screen = screen_size_of(owner_window, cx);
    let initial = initial_size(video_size, screen);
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
        cx.new(|cx| PipWindow::new(view, owner_view, initial, hub, uses_cpu_frames, cx))
    });
    cx.spawn(async move |cx| {
        window.await?.update(cx, |pip, window, cx| {
            let started = pip.start(window, cx);
            if started.is_err() {
                pip.finish_close(window, Some(false));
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
                screen
            ),
            Size {
                width: 480,
                height: 270,
            }
        );
        assert_eq!(
            initial_size(Size { width: 0, height: 0 }, screen),
            Size {
                width: 480,
                height: 270,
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
}
