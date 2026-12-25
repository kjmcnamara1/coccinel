/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The browser's own data: autocompletion of the location, history, bookmarks, downloads and the about: pages.

use super::{Area, HubEvent};

#[derive(Debug)]
pub enum OmniboxEvent {}

impl From<OmniboxEvent> for HubEvent {
    fn from(event: OmniboxEvent) -> Self {
        Self::Omnibox(event)
    }
}

#[derive(Default)]
pub(super) struct Omnibox;

impl Area for Omnibox {}
