/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Dedicated popup window hosting a WebExtension popup view (`popup.html`).

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, DispatchPhase, FocusHandle, HitboxBehavior, KeyDownEvent, KeyUpEvent,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, canvas, div, point, px, rgb, size,
};

use super::interaction::cursor_style;
use super::theme::PAGE;
use crate::hub::{Cursor, ExtensionsEvent, Hub, HubEvent, InteractionEvent, ViewEvent};
use crate::input;
use crate::page_surface::{PageCompositor, PageSurface};
use crate::types::{FrameEvent, MouseEventType, Size, ViewId};

const MIN_POPUP_WIDTH: f32 = 160.0;
const MAX_POPUP_WIDTH: f32 = 800.0;
const MIN_POPUP_HEIGHT: f32 = 120.0;
const MAX_POPUP_HEIGHT: f32 = 720.0;

fn clamp_popup_size(raw: Size) -> (f32, f32) {
    let w = if raw.width > 0 { raw.width as f32 } else { 380.0 };
    let h = if raw.height > 0 { raw.height as f32 } else { 560.0 };
    (
        w.clamp(MIN_POPUP_WIDTH, MAX_POPUP_WIDTH),
        h.clamp(MIN_POPUP_HEIGHT, MAX_POPUP_HEIGHT),
    )
}

pub(super) struct ExtensionPopupWindow {
    pub(super) view: ViewId,
    title: String,
    hub: Hub,
    uses_cpu_frames: bool,
    compositor: Option<PageCompositor>,
    surface: Option<PageSurface>,
    focus: FocusHandle,
    cursor: Cursor,
    viewport: Option<(Size, f32)>,
    origin: Point<Pixels>,
    has_frame: bool,
    is_hovered: bool,
    buttons: u8,
    did_show: bool,
    is_closed: bool,
}

impl ExtensionPopupWindow {
    fn new(view: ViewId, title: String, hub: Hub, uses_cpu_frames: bool, cx: &mut Context<Self>) -> Self {
        Self {
            view,
            title,
            hub,
            uses_cpu_frames,
            compositor: None,
            surface: None,
            focus: cx.focus_handle(),
            cursor: Cursor::Arrow,
            viewport: None,
            origin: Point::default(),
            has_frame: false,
            is_hovered: false,
            buttons: 0,
            did_show: false,
            is_closed: false,
        }
    }

    fn start(&mut self, initial_size: Size, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let hub = self.hub.clone();
        let release = Arc::new(move |page, bitmap| hub.release_backing_store(page, bitmap));
        let compositor = PageCompositor::new(window, release)?;
        let surface = compositor.create_page()?;
        if self.uses_cpu_frames {
            self.hub.set_presents_from_cpu_memory(self.view, true);
        }
        let (w, h) = clamp_popup_size(initial_size);
        let scale = window.scale_factor();
        let px_size = Size {
            width: (w * scale).round() as i32,
            height: (h * scale).round() as i32,
        };
        surface.set_visible(true);
        self.hub.set_visible(self.view, true);
        self.hub.set_focused(self.view, true);
        self.hub.set_viewport(self.view, px_size, scale.into());
        self.viewport = Some((px_size, scale));
        self.compositor = Some(compositor);
        self.surface = Some(surface);

        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = shell.update(cx, |popup, cx| popup.dismiss(window, cx));
            false
        });
        window.set_window_title(&self.title);
        window.focus(&self.focus, cx);
        cx.notify();
        Ok(())
    }

    fn finish_close(&mut self, window: &mut Window, notify_hub: bool) {
        if self.is_closed {
            return;
        }
        self.is_closed = true;
        self.surface = None;
        self.compositor = None;
        if notify_hub {
            self.hub.extension_popup_dismissed(self.view);
        }
        window.remove_window();
    }

    fn dismiss(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        self.finish_close(window, true);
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
            HubEvent::View(ViewEvent::State(_, state)) if !state.title.trim().is_empty() => {
                self.title = state.title;
                window.set_window_title(&self.title);
            }
            HubEvent::Extensions(ExtensionsEvent::PopupResize { size: raw_size, .. }) => {
                let (w, h) = clamp_popup_size(raw_size);
                window.resize(size(px(w), px(h)));
                let scale = window.scale_factor();
                let next = (
                    Size {
                        width: (w * scale).round() as i32,
                        height: (h * scale).round() as i32,
                    },
                    scale,
                );
                if self.viewport != Some(next) {
                    self.viewport = Some(next);
                    self.hub.set_viewport(self.view, next.0, scale.into());
                }
                cx.notify();
            }
            HubEvent::Extensions(ExtensionsEvent::PopupShow { .. }) => {
                window.activate_window();
                window.focus(&self.focus, cx);
                self.hub.set_focused(self.view, true);
                if !self.did_show {
                    self.did_show = true;
                    self.hub.extension_popup_did_show(self.view);
                }
                cx.notify();
            }
            HubEvent::Extensions(ExtensionsEvent::PopupClose { .. }) => {
                self.finish_close(window, false);
            }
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
            self.dismiss(window, cx);
            return;
        }
        let is_shift = window.modifiers().shift;
        if let Some(ev) = input::key_event(&event.keystroke, is_shift, true, event.is_held) {
            self.hub.key_event(self.view, &ev);
        }
    }

    fn key_up(&mut self, event: &KeyUpEvent, window: &Window) {
        if let Some(ev) = input::key_event(&event.keystroke, window.modifiers().shift, false, false) {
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

impl Render for ExtensionPopupWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let cursor = cursor_style(self.cursor);
        div()
            .relative()
            .size_full()
            .when(!self.has_frame, |el| el.bg(rgb(PAGE)))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|popup, event: &KeyDownEvent, window, cx| popup.key_down(event, window, cx)))
            .on_key_up(cx.listener(|popup, event: &KeyUpEvent, window, _| popup.key_up(event, window)))
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        entity.update(cx, |popup, _| popup.place_surface(bounds, window));
                        window.set_cursor_style(cursor, &hitbox);
                        let (e_down, h_down) = (entity.clone(), hitbox.clone());
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble && h_down.is_hovered(window) {
                                e_down.update(cx, |popup, _| {
                                    let button = input::button_bit(event.button);
                                    popup.buttons |= button;
                                    let (buttons, mods, clicks) = (popup.buttons, &event.modifiers, event.click_count);
                                    popup.send_mouse(event.position, window, |pos| {
                                        input::mouse_event(MouseEventType::Down, pos, button, buttons, mods, clicks)
                                    });
                                });
                            }
                        });
                        let e_up = entity.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                e_up.update(cx, |popup, _| {
                                    let button = input::button_bit(event.button);
                                    if popup.buttons & button == 0 {
                                        return;
                                    }
                                    popup.buttons &= !button;
                                    let (buttons, mods, clicks) = (popup.buttons, &event.modifiers, event.click_count);
                                    popup.send_mouse(event.position, window, |pos| {
                                        input::mouse_event(MouseEventType::Up, pos, button, buttons, mods, clicks)
                                    });
                                });
                            }
                        });
                        let (e_move, h_move) = (entity.clone(), hitbox.clone());
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                let hovered = h_move.is_hovered(window);
                                e_move.update(cx, |popup, _| {
                                    let was = std::mem::replace(&mut popup.is_hovered, hovered);
                                    let kind = match (hovered, was) {
                                        (true, _) => MouseEventType::Move,
                                        (false, true) => MouseEventType::Leave,
                                        (false, false) => return,
                                    };
                                    popup.send_mouse(event.position, window, |pos| {
                                        input::mouse_event(
                                            kind,
                                            pos,
                                            input::BUTTON_NONE,
                                            popup.buttons,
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
                                e_exit.update(cx, |popup, _| {
                                    popup.buttons = 0;
                                    if std::mem::replace(&mut popup.is_hovered, false) {
                                        popup.send_mouse(event.position, window, |pos| {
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
                                e_scroll.update(cx, |popup, _| {
                                    popup.send_mouse(event.position, window, |pos| {
                                        input::wheel_event(event.delta, pos, popup.buttons, &event.modifiers)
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

/// Opens a popup window for an extension's `popup.html` view.
pub(super) fn open_extension_popup(
    hub: Hub,
    uses_cpu_frames: bool,
    view: ViewId,
    title: String,
    initial_size: Size,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let (w, h) = clamp_popup_size(initial_size);
    let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(w), px(h)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        inactive_frame_interval: None,
        app_id: Some("coccinel-extension-popup".to_owned()),
        ..Default::default()
    };
    let window = cx.open_window(options, move |_, cx| {
        cx.new(|cx| ExtensionPopupWindow::new(view, title, hub, uses_cpu_frames, cx))
    });
    cx.spawn(async move |cx| {
        window.await?.update(cx, |popup, window, cx| {
            let started = popup.start(initial_size, window, cx);
            if started.is_err() {
                popup.finish_close(window, true);
            }
            started
        })?
    })
}

#[cfg(test)]
mod tests {
    use super::clamp_popup_size;
    use crate::types::Size;

    #[test]
    fn clamps_and_defaults_popup_dimensions() {
        assert_eq!(clamp_popup_size(Size { width: 0, height: 0 }), (380.0, 560.0));
        assert_eq!(clamp_popup_size(Size { width: 50, height: 40 }), (160.0, 120.0));
        assert_eq!(
            clamp_popup_size(Size {
                width: 1200,
                height: 1000
            }),
            (800.0, 720.0)
        );
        assert_eq!(
            clamp_popup_size(Size {
                width: 360,
                height: 540
            }),
            (360.0, 540.0)
        );
    }
}
