/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub messages for WebExtension toolbar actions, keyboard shortcuts, and popup views.

use libipc_rust::wire::{DecodeError, Decoder};

use super::page_bridge::decode_optional_favicon;
use super::{Area, HubEvent, Inbox};
use crate::contract::FaviconBitmap;
use crate::hub::{Hub, Message, hub_client, hub_server};
use crate::types::{Size, ViewId};

/// Visual state of a WebExtension toolbar action button (default or per-tab override).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtensionActionState {
    pub title: String,
    pub icon: Option<FaviconBitmap>,
    pub badge_text: String,
    /// `0xRRGGBBAA` when set by the extension.
    pub badge_background_color: Option<u32>,
    /// `0xRRGGBBAA` when set by the extension.
    pub badge_text_color: Option<u32>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionActionTab {
    pub tab_id: ViewId,
    pub state: ExtensionActionState,
}

/// One loaded WebExtension's toolbar action entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionAction {
    pub extension_id: String,
    pub display_name: String,
    pub state: ExtensionActionState,
    pub tabs: Vec<ExtensionActionTab>,
    pub pinned: bool,
    pub is_page_action: bool,
    pub has_options_page: bool,
    pub is_sidebar: bool,
    pub runs_in_private_windows: bool,
}

impl ExtensionAction {
    /// Returns the effective state for `tab_id`, falling back to the extension's default state.
    pub fn state_for_tab(&self, tab_id: ViewId) -> &ExtensionActionState {
        self.tabs
            .iter()
            .find(|entry| entry.tab_id == tab_id)
            .map_or(&self.state, |entry| &entry.state)
    }
}

#[derive(Clone, Debug)]
pub enum ExtensionsEvent {
    ShortcutsChanged {
        shortcuts: Vec<String>,
        private_shortcuts: Vec<String>,
    },
    ActionsChanged {
        actions: Vec<ExtensionAction>,
        has_loaded_extensions: bool,
    },
    PopupOpen {
        view: ViewId,
        owner_view: ViewId,
        extension_id: String,
        size: Size,
    },
    PopupResize {
        view: ViewId,
        size: Size,
    },
    PopupShow {
        view: ViewId,
    },
    PopupClose {
        view: ViewId,
    },
}

impl From<ExtensionsEvent> for HubEvent {
    fn from(event: ExtensionsEvent) -> Self {
        Self::Extensions(event)
    }
}

impl Hub {
    pub fn extension_command_activated(&self, view: ViewId, shortcut: &str) {
        self.post(
            Message::to_hub(hub_server::EXTENSION_COMMAND_ACTIVATED)
                .with(&view)
                .with(shortcut),
        );
    }

    pub fn extension_action_clicked(&self, owner_view: ViewId, extension_id: &str, sidebar: bool) {
        // WebView::ExtensionButton: 0 = Action, 2 = Sidebar.
        let kind: u8 = if sidebar { 2 } else { 0 };
        let button: u32 = 0;
        let modifiers: u32 = 0;
        self.post(
            Message::to_hub(hub_server::EXTENSION_ACTION_CLICKED)
                .with(&owner_view)
                .with(extension_id)
                .with(&kind)
                .with(&button)
                .with(&modifiers),
        );
    }

    pub fn extension_popup_did_show(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::EXTENSION_POPUP_DID_SHOW).with(&view));
    }

    pub fn extension_popup_dismissed(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::EXTENSION_POPUP_DISMISSED).with(&view));
    }
}

fn decode_optional_color(decoder: &mut Decoder<'_>) -> Result<Option<u32>, DecodeError> {
    if !decoder.decode::<bool>()? {
        return Ok(None);
    }
    let argb: u32 = decoder.decode()?;
    Ok(Some(argb.rotate_left(8)))
}

fn decode_action_state(decoder: &mut Decoder<'_>) -> Result<ExtensionActionState, DecodeError> {
    let title = decoder.decode()?;
    let icon = decode_optional_favicon(decoder)?;
    let _dark_icon = decode_optional_favicon(decoder)?;
    Ok(ExtensionActionState {
        title,
        icon,
        badge_text: decoder.decode()?,
        badge_background_color: decode_optional_color(decoder)?,
        badge_text_color: decode_optional_color(decoder)?,
        enabled: decoder.decode()?,
    })
}

fn decode_action(decoder: &mut Decoder<'_>) -> Result<ExtensionAction, DecodeError> {
    let extension_id = decoder.decode()?;
    let display_name = decoder.decode()?;
    let state = decode_action_state(decoder)?;
    let tab_count = decoder.decode_size()?;
    let mut tabs = Vec::with_capacity(tab_count.min(1024));
    for _ in 0..tab_count {
        tabs.push(ExtensionActionTab {
            tab_id: decoder.decode()?,
            state: decode_action_state(decoder)?,
        });
    }
    let pinned = decoder.decode()?;
    // WebView::ExtensionButton: 0 = Action, 1 = PageAction, 2 = Sidebar.
    let button: u8 = decoder.decode()?;
    let has_options_page = decoder.decode()?;
    let _secondary: bool = decoder.decode()?;
    let runs_in_private_windows = decoder.decode()?;
    Ok(ExtensionAction {
        extension_id,
        display_name,
        state,
        tabs,
        pinned,
        is_page_action: button == 1,
        has_options_page,
        is_sidebar: button == 2,
        runs_in_private_windows,
    })
}

#[derive(Default)]
pub(super) struct Extensions;

impl Area for Extensions {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        let (target_view, event) = match message_id {
            hub_client::EXTENSION_SHORTCUTS_CHANGED => {
                let shortcuts = decoder.decode()?;
                let private_shortcuts = decoder.decode()?;
                (
                    None,
                    ExtensionsEvent::ShortcutsChanged {
                        shortcuts,
                        private_shortcuts,
                    },
                )
            }
            hub_client::EXTENSION_ACTIONS_CHANGED => {
                let count = decoder.decode_size()?;
                let mut actions = Vec::with_capacity(count.min(256));
                for _ in 0..count {
                    actions.push(decode_action(decoder)?);
                }
                let has_loaded_extensions = decoder.decode()?;
                (
                    None,
                    ExtensionsEvent::ActionsChanged {
                        actions,
                        has_loaded_extensions,
                    },
                )
            }
            hub_client::EXTENSION_POPUP_OPEN => {
                let view = decoder.decode()?;
                let owner_view = decoder.decode()?;
                let extension_id = decoder.decode()?;
                let _button: u8 = decoder.decode()?;
                let size = decoder.decode()?;
                (
                    Some(owner_view),
                    ExtensionsEvent::PopupOpen {
                        view,
                        owner_view,
                        extension_id,
                        size,
                    },
                )
            }
            hub_client::EXTENSION_POPUP_RESIZE => {
                let view = decoder.decode()?;
                let size = decoder.decode()?;
                (Some(view), ExtensionsEvent::PopupResize { view, size })
            }
            hub_client::EXTENSION_POPUP_SHOW => {
                let view = decoder.decode()?;
                (Some(view), ExtensionsEvent::PopupShow { view })
            }
            hub_client::EXTENSION_POPUP_CLOSE => {
                let view = decoder.decode()?;
                (Some(view), ExtensionsEvent::PopupClose { view })
            }
            _ => return Ok(false),
        };
        inbox.emit_for(target_view, event);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use libipc_rust::wire::{Decoder, Encoder};

    use super::*;

    #[test]
    fn decodes_extension_shortcuts_and_popup_messages() {
        let mut enc = Encoder::new();
        enc.encode(&vec!["Ctrl+Shift+Y".to_owned()]).unwrap();
        enc.encode(&Vec::<String>::new()).unwrap();
        let bytes = enc.finish().0;
        let mut dec = Decoder::new(&bytes, []);
        let shortcuts: Vec<String> = dec.decode().unwrap();
        let private_shortcuts: Vec<String> = dec.decode().unwrap();
        assert_eq!(shortcuts, vec!["Ctrl+Shift+Y"]);
        assert!(private_shortcuts.is_empty());

        let mut enc = Encoder::new();
        enc.encode(&"ext-1".to_owned()).unwrap();
        enc.encode(&"Proton Pass".to_owned()).unwrap();
        // Default state
        enc.encode(&"Open Proton Pass".to_owned()).unwrap();
        enc.encode(&false).unwrap(); // no icon
        enc.encode(&false).unwrap(); // no dark_icon
        enc.encode(&"2".to_owned()).unwrap();
        enc.encode(&true).unwrap();
        enc.encode(&0xff11_2233u32).unwrap(); // ARGB -> 0x112233ff
        enc.encode(&false).unwrap();
        enc.encode(&true).unwrap();
        enc.encode(&0u32).unwrap(); // 0 tabs (IPC Vector count is u32)
        enc.encode(&true).unwrap(); // pinned
        enc.encode(&0u8).unwrap(); // ExtensionButton::Action
        enc.encode(&true).unwrap(); // has_options_page
        enc.encode(&false).unwrap(); // secondary
        enc.encode(&false).unwrap(); // runs_in_private_windows
        let bytes = enc.finish().0;
        let mut dec = Decoder::new(&bytes, []);
        let action = decode_action(&mut dec).unwrap();
        assert_eq!(action.extension_id, "ext-1");
        assert_eq!(action.display_name, "Proton Pass");
        assert_eq!(action.state.badge_text, "2");
        assert_eq!(action.state.badge_background_color, Some(0x1122_33ff));
        assert!(action.pinned && action.has_options_page && action.state.enabled);
    }
}
