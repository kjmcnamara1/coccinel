/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The messages of the Hub, by the part of the UI that they are for. Each area owns its requests to the Hub, as an
//! `impl Hub` block, the events that it decodes from what the Hub sends, and its answers to what the Hub asks.

mod dialogs;
mod extensions;
mod frames;
pub mod interaction;
mod media_session;
mod omnibox;
mod page_bridge;
mod pip;
mod tabs;
mod view;

use futures::channel::mpsc::UnboundedSender;
use libipc_rust::wire::{DecodeError, Decoder, MessageHeader};

use super::Hub;
use crate::types::{FrameEvent, ViewId};

pub use dialogs::{
    DialogsEvent, Origin, PermissionRequest, Request, SelectItem, SelectMenu, SelectOption, SelectedFile,
};
pub use extensions::{ExtensionAction, ExtensionsEvent};
pub use interaction::{Cursor, InteractionEvent};
pub use media_session::{MediaSessionAction, MediaSessionEvent, MediaSessionPlaybackState, MediaSessionState};
#[cfg(test)]
pub use media_session::MediaSessionPositionState;
pub use omnibox::{Download, DownloadStatus, OmniboxEvent, TRANSITION_OMNIBOX};
pub use page_bridge::PageBridgeEvent;
pub use pip::{PipControl, PipEvent};
pub use tabs::{Opening, TabsEvent};
pub use view::ViewEvent;

#[derive(Debug)]
pub enum HubEvent {
    Frame(ViewId, FrameEvent),
    View(ViewEvent),
    Tabs(TabsEvent),
    Dialogs(DialogsEvent),
    Extensions(ExtensionsEvent),
    Interaction(InteractionEvent),
    MediaSession(MediaSessionEvent),
    Omnibox(OmniboxEvent),
    PageBridge(PageBridgeEvent),
    Pip(PipEvent),
    /// The Hub is gone, and nothing follows.
    Disconnected,
}

/// An event, and the view whose window it is for. Without a view it is for the active window.
pub type RoutedEvent = (Option<ViewId>, HubEvent);

/// Where the areas send what they decode.
pub(super) struct Inbox {
    pub hub: Hub,
    pub events: UnboundedSender<RoutedEvent>,
    /// The view that the message being decoded is about, if it names one.
    pub view: Option<ViewId>,
}

impl Inbox {
    pub fn emit(&self, event: impl Into<HubEvent>) {
        self.emit_for(self.view, event);
    }

    pub fn emit_for(&self, view: Option<ViewId>, event: impl Into<HubEvent>) {
        let _ = self.events.unbounded_send((view, event.into()));
    }
}

/// One area of messages. It runs on the thread that reads from the Hub.
pub(super) trait Area: Send {
    /// Decodes a message that is for this area, and answers whether it was.
    fn take(&mut self, _: &Inbox, _message_id: i32, _: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        Ok(false)
    }

    /// Answers a request of the Hub, now or later, and answers whether it does. A request that no area answers is
    /// abandoned.
    fn answer(&mut self, _: &Hub, _request: &MessageHeader) -> bool {
        false
    }

    /// Hears that the Hub no longer waits for the answer to a request.
    fn cancelled(&mut self, _: &Inbox, _request_id: u64) {}
}

/// Each message goes to the first area that takes it.
pub(super) fn areas() -> Vec<Box<dyn Area>> {
    vec![
        Box::<frames::Frames>::default(),
        Box::<view::View>::default(),
        Box::<tabs::Tabs>::default(),
        Box::<dialogs::Dialogs>::default(),
        Box::<extensions::Extensions>::default(),
        Box::<interaction::Interaction>::default(),
        Box::<media_session::MediaSession>::default(),
        Box::<omnibox::Omnibox>::default(),
        Box::<page_bridge::PageBridge>::default(),
        Box::<pip::Pip>::default(),
    ]
}
