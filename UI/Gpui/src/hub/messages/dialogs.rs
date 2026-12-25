/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What pages ask the user: dialogs, pickers, prompts for permissions and credentials, and validation messages.

use libipc_rust::wire::MessageHeader;

use super::{Area, HubEvent};
use crate::hub::{Hub, Message, hub_client};

#[derive(Debug)]
pub enum DialogsEvent {}

impl From<DialogsEvent> for HubEvent {
    fn from(event: DialogsEvent) -> Self {
        Self::Dialogs(event)
    }
}

#[derive(Default)]
pub(super) struct Dialogs;

impl Area for Dialogs {
    // NB: A page waits for the answer to what it asks the user, so the requests that the prototype has no dialog for
    //     get one at once.
    fn answer(&mut self, hub: &Hub, request: &MessageHeader) -> bool {
        let respond = |message_id| Message::new(hub_client::MAGIC, message_id, request.request_id);
        hub.post(match request.message_id {
            hub_client::VIEW_REQUEST_BEFORE_UNLOAD => {
                respond(hub_client::VIEW_REQUEST_BEFORE_UNLOAD_RESPONSE).with(&true)
            }
            hub_client::VIEW_REQUEST_ALERT => respond(hub_client::VIEW_REQUEST_ALERT_RESPONSE),
            _ => return false,
        });
        true
    }
}
