/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Views as tabs of windows: making and closing them, which one is current, and the views that pages open.

use anyhow::{Context, anyhow, ensure};
use libipc_rust::wire::{DecodeError, Decoder, MessageHeader, Utf16String};

mod navigation;

use navigation::Navigation;

use super::{Area, HubEvent, Inbox};
use crate::hub::codecs::view_state::Url;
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
            wait_for_window_report: false,
            restore_extension_values_from: None,
            duplicate: None,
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

    /// Takes on a view that the Hub made, so that it is destroyed with the others when the UI goes.
    pub fn adopt_view(&self, view: ViewId) {
        lock(&self.0.views).push(view);
    }

    /// Destroys a view at once, without asking its page.
    pub fn close_view(&self, view: ViewId) {
        lock(&self.0.views).retain(|other| *other != view);
        self.destroy_view(view);
    }

    pub fn describe_view(&self, view: ViewId) -> anyhow::Result<ViewState> {
        let response = self.call(
            hub_server::VIEW_DESCRIPTION,
            hub_server::VIEW_DESCRIPTION_RESPONSE,
            |message| message.with(&view),
        )?;
        Decoder::new(&response.bytes()[MessageHeader::SIZE..], [])
            .decode()
            .map_err(|error| anyhow!("the view does not decode: {error:?}"))
    }

    /// Runs the page's beforeunload handlers, which may ask the user, then answers with view_close if it may go.
    pub fn request_close(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::VIEW_REQUEST_CLOSE).with(&view));
    }

    pub fn load_held_navigation(&self, view: ViewId, navigation_id: &Utf16String) {
        self.post(
            Message::to_hub(hub_server::VIEW_LOAD_HELD_NAVIGATION)
                .with(&view)
                .with(navigation_id),
        );
    }

    pub fn release_held_navigation(&self, navigation_id: &Utf16String) {
        self.post(Message::to_hub(hub_server::RELEASE_HELD_NAVIGATION).with(navigation_id));
    }

    pub fn set_pinned(&self, view: ViewId, pinned: bool) {
        self.post(Message::to_hub(hub_server::VIEW_SET_PINNED).with(&view).with(&pinned));
    }

    pub fn toggle_mute(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::VIEW_TOGGLE_PAGE_MUTE_STATE).with(&view));
    }

    pub fn unload_view(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::VIEW_UNLOAD_BY_USER).with(&view));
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

/// What a new tab loads first: a URL, a navigation that the Hub holds for it, or nothing for a view that has a page.
#[derive(Debug)]
pub enum Opening {
    Url(String),
    Navigation(Utf16String),
    Nothing,
}

#[derive(Debug)]
pub enum TabsEvent {
    /// A page opened a view, which goes in a tab after the page's.
    NewView {
        view: ViewId,
        state: Box<ViewState>,
    },
    /// Something other than a page made a view, which goes in a tab of the active window.
    AdoptView {
        view: ViewId,
        activate: bool,
    },
    /// No URL opens the start page.
    Open {
        urls: Vec<Opening>,
        activate: bool,
        in_new_window: bool,
    },
    Activate {
        view: ViewId,
        and_window: bool,
    },
    /// The page of the view agreed to go.
    Close(ViewId),
    /// WebView::TabIndicator
    Indicator {
        view: ViewId,
        indicator: u8,
        is_visible: bool,
    },
    Redraw,
}

impl From<TabsEvent> for HubEvent {
    fn from(event: TabsEvent) -> Self {
        Self::Tabs(event)
    }
}

/// Web::HTML::ActivateTab, which goes as an int.
fn decode_activate_tab(decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
    const YES: i32 = 0;
    Ok(decoder.decode::<i32>()? == YES)
}

fn url_of(url: Url) -> Opening {
    Opening::Url(String::from_utf8_lossy(&url.serialization.0).into_owned())
}

#[derive(Default)]
pub(super) struct Tabs;

impl Area for Tabs {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        let open = |urls, activate, in_new_window| TabsEvent::Open {
            urls,
            activate,
            in_new_window,
        };
        match message_id {
            hub_client::VIEW_OPEN_NEW_VIEW => {
                let _opener: ViewId = decoder.decode()?;
                let view = decoder.decode()?;
                inbox.hub.adopt_view(view);
                // shortcut: the state decodes only up to the caret, so activate_tab and the popup hints that follow
                // it are not read; every view a page opens is an active tab. Decode the rest of Hub::ViewState for
                // background tabs and popup windows.
                let state = Box::new(decoder.decode()?);
                inbox.emit(TabsEvent::NewView { view, state });
            }
            hub_client::APP_OPEN_VIEW_IN_NEW_TAB => {
                let view = decoder.decode()?;
                let source: Option<ViewId> = decoder.decode()?;
                let _is_private: u8 = decoder.decode()?;
                inbox.hub.adopt_view(view);
                let activate = decode_activate_tab(decoder)?;
                inbox.emit_for(source, TabsEvent::AdoptView { view, activate });
            }
            hub_client::APP_OPEN_NEW_TAB | hub_client::APP_OPEN_URLS_IN_NEW_TABS => {
                let urls: Vec<Url> = decoder.decode()?;
                inbox.emit(open(urls.into_iter().map(url_of).collect(), true, false));
            }
            hub_client::APP_OPEN_NEW_WINDOW => {
                let urls: Vec<Url> = decoder.decode()?;
                inbox.emit(open(urls.into_iter().map(url_of).collect(), true, true));
            }
            hub_client::APP_OPEN_URL_IN_NEW_TAB => {
                let url = url_of(decoder.decode()?);
                let activate = decode_activate_tab(decoder)?;
                let source = decoder.decode()?;
                inbox.emit_for(source, open(vec![url], activate, false));
            }
            hub_client::APP_OPEN_URL_IN_NEW_WINDOW => {
                inbox.emit(open(vec![url_of(decoder.decode()?)], true, true));
            }
            hub_client::APP_OPEN_NAVIGATION_IN_NEW_TAB | hub_client::APP_OPEN_NAVIGATION_IN_NEW_WINDOW => {
                let navigation: Navigation = decoder.decode()?;
                let opening = vec![Opening::Navigation(navigation.navigation_id)];
                if message_id == hub_client::APP_OPEN_NAVIGATION_IN_NEW_WINDOW {
                    inbox.emit(open(opening, true, true));
                } else {
                    let activate = decode_activate_tab(decoder)?;
                    let source = decoder.decode()?;
                    inbox.emit_for(source, open(opening, activate, false));
                }
            }
            hub_client::VIEW_ACTIVATE_TAB | hub_client::VIEW_ACTIVATE_TAB_AND_WINDOW => {
                let view = decoder.decode()?;
                let and_window = message_id == hub_client::VIEW_ACTIVATE_TAB_AND_WINDOW;
                inbox.emit(TabsEvent::Activate { view, and_window });
            }
            hub_client::VIEW_CLOSE => inbox.emit(TabsEvent::Close(decoder.decode()?)),
            hub_client::VIEW_TAB_INDICATOR_CHANGE => {
                let view = decoder.decode()?;
                let indicator = decoder.decode()?;
                let is_visible = decoder.decode()?;
                inbox.emit(TabsEvent::Indicator {
                    view,
                    indicator,
                    is_visible,
                });
            }
            hub_client::APP_UPDATE_TABS_DISPLAY => inbox.emit(TabsEvent::Redraw),
            _ => return Ok(false),
        }
        Ok(true)
    }
}
