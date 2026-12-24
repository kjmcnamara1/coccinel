/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the modules of the prototype hand each other. Everything about pages is in device pixels unless a name says
//! otherwise.

use std::os::fd::OwnedFd;

pub type ViewId = u64;
pub type PageId = u64;
pub type BitmapId = i32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// What the Hub launches the Compositor with, so that its buffers can be shown by the desktop's compositor.
#[derive(Clone, Debug, Default)]
pub struct GpuInfo {
    /// Major and minor number of the render node.
    pub render_node: Option<(u32, u32)>,
    /// The modifiers that the desktop's compositor takes XRGB8888 with.
    pub modifiers: Vec<u64>,
}

#[derive(Debug)]
pub struct DmaBufPlane {
    pub object_index: u32,
    pub offset: u32,
    pub pitch: u32,
}

/// A buffer that the Compositor paints a page into.
#[derive(Debug)]
pub enum SharedImage {
    DmaBuf {
        size: Size,
        drm_format: u32,
        modifier: u64,
        objects: Vec<OwnedFd>,
        planes: Vec<DmaBufPlane>,
    },
    /// 32-bit BGRx pixels with a pitch of four times the width.
    Memory { size: Size, fd: OwnedFd },
}

#[derive(Debug)]
pub enum FrameEvent {
    /// Replaces every buffer of the view. The first one counts as being shown already.
    Install { page_id: PageId, stores: Vec<(BitmapId, SharedImage)> },
    Add { stores: Vec<(BitmapId, SharedImage)> },
    Retire { bitmap_ids: Vec<BitmapId> },
    /// The top left `size` of the buffer is the frame.
    Present { page_id: PageId, bitmap_id: BitmapId, size: Size },
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Arrow,
    Text,
    Pointer,
    ResizeHorizontal,
    ResizeVertical,
    NotAllowed,
    Hidden,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputMethodState {
    pub is_enabled: bool,
    pub text_before_cursor: String,
    pub text_after_cursor: String,
    pub caret_rect: Option<Rect>,
}

/// The part of Hub::ViewState that the prototype shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewState {
    pub url: String,
    pub title: String,
    pub is_loading: bool,
    pub can_navigate_back: bool,
    pub can_navigate_forward: bool,
    pub input_method: InputMethodState,
}

#[derive(Debug)]
pub enum HubEvent {
    Frame(ViewId, FrameEvent),
    State(ViewId, Box<ViewState>),
    Cursor(ViewId, Cursor),
    /// The Hub is gone, and nothing follows.
    Disconnected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MouseEventType {
    Down,
    Up,
    Move,
    Leave,
    // Never sent, but it keeps the wire value of Wheel.
    #[allow(dead_code)]
    Cancel,
    Wheel,
}

/// Web::UIEvents::MouseButton and KeyModifier are bits: see the constants in `input`.
#[derive(Clone, Copy, Debug)]
pub struct MouseEvent {
    pub kind: MouseEventType,
    pub x: i32,
    pub y: i32,
    pub button: u8,
    pub buttons: u8,
    pub modifiers: u8,
    pub wheel_delta_x: f64,
    pub wheel_delta_y: f64,
    pub wheel_tick_120ths_x: f64,
    pub wheel_tick_120ths_y: f64,
    /// Whether the deltas come from a touchpad rather than from the notches of a wheel.
    pub is_precise: bool,
    pub click_count: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct KeyEvent {
    pub is_down: bool,
    /// Web::UIEvents::KeyCode
    pub key: u8,
    pub modifiers: u8,
    pub code_point: u32,
    pub repeat: bool,
    pub should_insert_text: bool,
}
