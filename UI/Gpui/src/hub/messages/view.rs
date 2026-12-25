/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The page in a view: loading and navigating it, its state, and the input that it gets.

use libipc_rust::wire::{DecodeError, Decoder, Utf16String};

use super::{Area, HubEvent, Inbox};
use crate::hub::{Hub, Message, hub_client, hub_server};
use crate::types::{KeyEvent, MouseEvent, Size, ViewId, ViewState};

impl Hub {
    pub fn did_start(&self) {
        self.post(Message::to_hub(hub_server::UI_DID_START));
    }

    /// The Hub closes the connection over a URL that does not parse, so the caller must only pass one that does.
    pub fn load(&self, view: ViewId, url: &str) {
        const HISTORY_BEHAVIOR_AUTO: u8 = 0;
        self.post(
            Message::to_hub(hub_server::VIEW_LOAD)
                .with(&view)
                .with(&true)
                .with(url)
                .with(&None::<()>)
                .with(&HISTORY_BEHAVIOR_AUTO),
        );
    }

    pub fn set_viewport(&self, view: ViewId, size: Size, scale: f64) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_VIEWPORT)
                .with(&view)
                .with(&size)
                .with(&scale),
        );
    }

    pub fn set_visible(&self, view: ViewId, visible: bool) {
        const VISIBLE: u8 = 0;
        const HIDDEN: u8 = 1;
        self.post(
            Message::to_hub(hub_server::VIEW_SET_SYSTEM_VISIBILITY_STATE)
                .with(&view)
                .with(&if visible { VISIBLE } else { HIDDEN }),
        );
    }

    pub fn set_focused(&self, view: ViewId, focused: bool) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_HAS_SYSTEM_FOCUS)
                .with(&view)
                .with(&focused),
        );
    }

    fn traverse_history(&self, view: ViewId, delta: i32) {
        self.post(
            Message::to_hub(hub_server::VIEW_TRAVERSE_THE_HISTORY_BY_DELTA)
                .with(&view)
                .with(&delta),
        );
    }

    pub fn go_back(&self, view: ViewId) {
        self.traverse_history(view, -1);
    }

    pub fn go_forward(&self, view: ViewId) {
        self.traverse_history(view, 1);
    }

    pub fn reload(&self, view: ViewId) {
        let bypass_cache = false;
        self.post(Message::to_hub(hub_server::VIEW_RELOAD).with(&view).with(&bypass_cache));
    }

    pub fn mouse_event(&self, view: ViewId, event: &MouseEvent) {
        self.post(
            Message::to_hub(hub_server::VIEW_ENQUEUE_MOUSE_EVENT)
                .with(&view)
                .with(&self.next_id())
                .with(event),
        );
    }

    pub fn key_event(&self, view: ViewId, event: &KeyEvent) {
        self.post(
            Message::to_hub(hub_server::VIEW_ENQUEUE_KEY_EVENT)
                .with(&view)
                .with(&self.next_id())
                .with(event),
        );
    }

    pub fn set_marked_text(&self, view: ViewId, text: &str) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_MARKED_TEXT_FROM_INPUT_METHOD)
                .with(&view)
                .with(&Utf16String::from(text)),
        );
    }

    pub fn commit_text(&self, view: ViewId, text: &str) {
        let (replacement_start, replacement_length) = (0i32, 0i32);
        self.post(
            Message::to_hub(hub_server::VIEW_COMMIT_TEXT_FROM_INPUT_METHOD)
                .with(&view)
                .with(&Utf16String::from(text))
                .with(&replacement_start)
                .with(&replacement_length),
        );
    }
}

#[derive(Debug)]
pub enum ViewEvent {
    State(ViewId, Box<ViewState>),
}

impl From<ViewEvent> for HubEvent {
    fn from(event: ViewEvent) -> Self {
        Self::View(event)
    }
}

#[derive(Default)]
pub(super) struct View;

impl Area for View {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        match message_id {
            hub_client::VIEW_STATE_CHANGED => {
                let view = decoder.decode()?;
                inbox.emit(ViewEvent::State(view, decoder.decode()?));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
