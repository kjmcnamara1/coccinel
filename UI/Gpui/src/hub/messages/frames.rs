/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The backing stores that the Compositor presents the frames of a view in.

use std::collections::HashSet;

use libipc_rust::wire::{DecodeError, Decoder};

use super::{Area, HubEvent, Inbox};
use crate::hub::{Hub, Message, hub_client, hub_server};
use crate::types::{BitmapId, FrameEvent, PageId, SharedImage, ViewId};

impl Hub {
    pub fn set_presents_from_cpu_memory(&self, view: ViewId, enabled: bool) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_PRESENTS_FROM_CPU_MEMORY)
                .with(&view)
                .with(&enabled),
        );
    }

    pub fn release_backing_store(&self, page: PageId, bitmap: BitmapId) {
        self.post(
            Message::to_hub(hub_server::RELEASE_BACKING_STORE)
                .with(&page)
                .with(&bitmap),
        );
    }
}

#[derive(Default)]
pub(super) struct Frames {
    /// The views whose last backing stores did not decode, so what follows about them goes back to the Compositor.
    refusing_backing_stores: HashSet<ViewId>,
    /// The views that go on showing their frame when their backing stores are cleared, until the next ones are there.
    keeping_front_as_backup: HashSet<ViewId>,
}

impl Area for Frames {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        if !matches!(
            message_id,
            hub_client::VIEW_INSTALL_BACKING_STORES
                | hub_client::VIEW_ADD_BACKING_STORES
                | hub_client::VIEW_RETIRE_BACKING_STORES
                | hub_client::VIEW_PRESENT_BACKING_STORE
                | hub_client::VIEW_KEEP_FRONT_BACKING_STORE_AS_BACKUP
                | hub_client::VIEW_CLEAR_BACKING_STORES
        ) {
            return Ok(false);
        }
        self.handle_backing_stores(inbox, message_id, decoder)?;
        Ok(true)
    }
}

impl Frames {
    fn handle_backing_stores(
        &mut self,
        inbox: &Inbox,
        message_id: i32,
        decoder: &mut Decoder<'_>,
    ) -> Result<(), DecodeError> {
        let view: ViewId = decoder.decode()?;
        let is_refusing = self.refusing_backing_stores.contains(&view);
        let event = match message_id {
            hub_client::VIEW_INSTALL_BACKING_STORES => {
                let page_id = decoder.decode()?;
                let bitmap_ids: Vec<BitmapId> = decoder.decode()?;
                let front = bitmap_ids.first().copied();
                match decode_stores(bitmap_ids, decoder) {
                    Ok(stores) => {
                        self.refusing_backing_stores.remove(&view);
                        FrameEvent::Install { page_id, stores }
                    }
                    Err(error) => {
                        self.refusing_backing_stores.insert(view);
                        if let Some(front) = front {
                            inbox.hub.release_backing_store(page_id, front);
                        }
                        return Err(error);
                    }
                }
            }
            hub_client::VIEW_ADD_BACKING_STORES => {
                let bitmap_ids = decoder.decode()?;
                let stores = decode_stores(bitmap_ids, decoder)?;
                if is_refusing {
                    return Ok(());
                }
                FrameEvent::Add { stores }
            }
            hub_client::VIEW_RETIRE_BACKING_STORES => {
                if is_refusing {
                    return Ok(());
                }
                FrameEvent::Retire {
                    bitmap_ids: decoder.decode()?,
                }
            }
            hub_client::VIEW_PRESENT_BACKING_STORE => {
                let page_id = decoder.decode()?;
                let bitmap_id = decoder.decode()?;
                if is_refusing {
                    inbox.hub.release_backing_store(page_id, bitmap_id);
                    return Ok(());
                }
                FrameEvent::Present {
                    page_id,
                    bitmap_id,
                    size: decoder.decode()?,
                }
            }
            hub_client::VIEW_KEEP_FRONT_BACKING_STORE_AS_BACKUP => {
                self.keeping_front_as_backup.insert(view);
                return Ok(());
            }
            _ => {
                if self.keeping_front_as_backup.remove(&view) {
                    return Ok(());
                }
                FrameEvent::Clear
            }
        };
        inbox.emit(HubEvent::Frame(view, event));
        Ok(())
    }
}

fn decode_stores(
    bitmap_ids: Vec<BitmapId>,
    decoder: &mut Decoder<'_>,
) -> Result<Vec<(BitmapId, SharedImage)>, DecodeError> {
    let images: Vec<SharedImage> = decoder.decode()?;
    if images.is_empty() || images.len() != bitmap_ids.len() {
        return Err(DecodeError::InvalidValue("number of backing stores"));
    }
    Ok(bitmap_ids.into_iter().zip(images).collect())
}
