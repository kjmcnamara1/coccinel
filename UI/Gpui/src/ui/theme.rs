/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The dark tokens of Documentation/UI/QuietDesign.md, and the metrics of the chrome.

pub const STRIP: u32 = 0x141416;
pub const TOOLBAR: u32 = 0x2e2e31;
pub const FIELD: u32 = 0xffffff14;
pub const TEXT: u32 = 0xf2f2f5;
pub const MUTED: u32 = 0xacacb4;
pub const ICON: u32 = 0xdcdce1;
pub const DISABLED: u32 = 0x5b5b61;
pub const HOVER: u32 = 0xffffff0f;
pub const PAGE: u32 = 0x1c1c1e;
pub const EDGE: u32 = 0xffffff1f;
pub const SELECTED_ROW: u32 = 0x2463b8;
pub const ACCENT: u32 = 0x3d8bff;
/// The `pop` token, of menus and popovers.
pub const POP: u32 = 0x333336;
/// The text of the find bar when nothing matches.
pub const NO_MATCHES: u32 = 0xff9a8f;
/// The `pop` token at 80% opacity.
pub const PALETTE: u32 = 0x333336cc;

pub const TOOLBAR_HEIGHT: f32 = 40.0;
pub const PANE_GAP: f32 = 6.0;

/// Over a page while a dialog of its own is open.
pub const SCRIM: u32 = 0x00000038;
