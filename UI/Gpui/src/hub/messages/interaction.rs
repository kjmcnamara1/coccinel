/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! How the user works with a page beyond typing and pointing: cursors, context menus, the clipboard, finding in the
//! page, zoom, the status of hovered links, fullscreen and pointer lock.

use libipc_rust::wire::{Decode, DecodeError, Decoder};

use super::{Area, HubEvent, Inbox};
use crate::hub::hub_client;
use crate::types::ViewId;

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

/// Gfx::Cursor
impl Decode for Cursor {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        let is_image = decoder.decode::<u8>()? != 0;
        if is_image {
            return Ok(Self::Arrow);
        }
        // Gfx::StandardCursor
        Ok(match decoder.decode::<i32>()? {
            1 => Self::Hidden,
            4 | 24 => Self::Text,
            5 | 9 => Self::ResizeHorizontal,
            6 | 10 => Self::ResizeVertical,
            11 => Self::Pointer,
            20 => Self::NotAllowed,
            _ => Self::Arrow,
        })
    }
}

#[derive(Debug)]
pub enum InteractionEvent {
    Cursor(ViewId, Cursor),
}

impl From<InteractionEvent> for HubEvent {
    fn from(event: InteractionEvent) -> Self {
        Self::Interaction(event)
    }
}

#[derive(Default)]
pub(super) struct Interaction;

impl Area for Interaction {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        match message_id {
            hub_client::VIEW_CURSOR_CHANGE => {
                let view = decoder.decode()?;
                inbox.emit(InteractionEvent::Cursor(view, decoder.decode()?));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
