/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Views as tabs of windows: making and closing them, which one is current, and the views that pages open.

use anyhow::{Context, anyhow, ensure};
use libipc_rust::wire::{DecodeError, Decoder, MessageHeader};

use super::{Area, HubEvent, Inbox};
use crate::hub::codecs::{self, NewViewRequest};
use crate::hub::{Hub, Message, hub_client, hub_server, lock};
use crate::types::{ViewId, ViewState};

impl Hub {
    pub fn create_view(&self, scale: f64, frames_per_second: f64) -> anyhow::Result<(ViewId, ViewState)> {
        let request = NewViewRequest {
            is_private: 0,
            device_pixel_ratio: scale,
            maximum_frames_per_second: frames_per_second,
            display_id: None,
            high_dynamic_range_headroom: None,
            system_theme: Some(codecs::create_system_theme().context("could not share the theme")?),
            screen_rects: None,
            owner_view_id: None,
            page_host_id: None,
            websites_prefer_dark: false,
            is_tab: true,
        };
        let response = self.call(hub_server::CREATE_VIEW, hub_server::CREATE_VIEW_RESPONSE, |message| {
            message.with(&request)
        })?;
        let mut decoder = Decoder::new(&response.bytes()[MessageHeader::SIZE..], []);
        let malformed = |error: DecodeError| anyhow!("the new view does not decode: {error:?}");
        let view: ViewId = decoder.decode().map_err(malformed)?;
        ensure!(view != 0, "the Hub could not open a page");
        lock(&self.0.views).push(view);
        Ok((view, decoder.decode().map_err(malformed)?))
    }

    pub(in crate::hub) fn destroy_view(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::DESTROY_VIEW).with(&view));
    }

    pub fn set_current_tab(&self, view: ViewId, current: bool) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_CURRENT_TAB_OF_WINDOW)
                .with(&view)
                .with(&current),
        );
    }

    pub fn set_active_view(&self, view: Option<ViewId>) {
        self.post(Message::to_hub(hub_server::ACTIVE_VIEW_CHANGED).with(&view));
    }
}

#[derive(Debug)]
pub enum TabsEvent {}

impl From<TabsEvent> for HubEvent {
    fn from(event: TabsEvent) -> Self {
        Self::Tabs(event)
    }
}

#[derive(Default)]
pub(super) struct Tabs;

impl Area for Tabs {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        match message_id {
            // NB: The prototype has no tabs for the views that pages open.
            hub_client::VIEW_OPEN_NEW_VIEW => {
                let _opener: ViewId = decoder.decode()?;
                inbox.hub.destroy_view(decoder.decode()?);
            }
            hub_client::APP_OPEN_VIEW_IN_NEW_TAB => inbox.hub.destroy_view(decoder.decode()?),
            _ => return Ok(false),
        }
        Ok(true)
    }
}
