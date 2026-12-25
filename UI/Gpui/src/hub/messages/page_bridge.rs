/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub messages for the page bridge: accessibility trees, favicons, content blocking, and lifecycle events.

use super::{Area, HubEvent};

#[derive(Debug)]
pub enum PageBridgeEvent {}

impl From<PageBridgeEvent> for HubEvent {
    fn from(event: PageBridgeEvent) -> Self {
        Self::PageBridge(event)
    }
}

#[derive(Default)]
pub(super) struct PageBridge;

impl Area for PageBridge {}
