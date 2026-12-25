/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What pages ask the user: dialogs, pickers, prompts for permissions and credentials, and validation messages.

use std::net::{Ipv4Addr, Ipv6Addr};

use futures::channel::mpsc::UnboundedSender;
use libipc_rust::wire::{
    ByteString, Decode, DecodeError, Decoder, Encode, EncodeError, Encoder, File, MessageHeader, Utf16String,
};

use super::{Area, HubEvent, Inbox};
use crate::hub::{Hub, Message, hub_client};
use crate::types::{Rect, ViewId};

/// What a page waits for the user to answer.
#[derive(Debug)]
pub enum Request {
    Alert {
        origin: Option<Origin>,
        message: String,
    },
    Confirm {
        origin: Option<Origin>,
        message: String,
    },
    Prompt {
        origin: Option<Origin>,
        message: String,
        default_value: String,
    },
    /// Whether to leave the page. The source says what leaving it does.
    BeforeUnload {
        source: String,
    },
    Select(SelectMenu),
    Files {
        multiple: bool,
    },
}

#[derive(Debug)]
pub enum DialogsEvent {
    Ask {
        view: ViewId,
        request_id: u64,
        request: Request,
    },
    /// New items for the select menu that is open.
    UpdateSelect(ViewId, SelectMenu),
    SetPromptText(ViewId, String),
    Accept(ViewId),
    Dismiss(ViewId),
    /// The Hub no longer waits for the answer to the request.
    Withdraw(u64),
}

impl From<DialogsEvent> for HubEvent {
    fn from(event: DialogsEvent) -> Self {
        Self::Dialogs(event)
    }
}

/// URL::Origin, as much of it as a dialog says. An opaque origin has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub serialization: String,
    pub host: String,
}

/// The select element in device pixels of the view, the font size of its options, and its items.
#[derive(Debug)]
pub struct SelectMenu {
    pub rect: Rect,
    pub font_size: f32,
    pub items: Vec<SelectItem>,
}

/// Web::HTML::SelectItem, which goes as the index of its alternative and then the alternative's fields.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub enum SelectItem {
    Option(SelectOption),
    Group {
        label: Utf16String,
        options: Vec<SelectOption>,
    },
    Separator,
    Suggestion {
        id: u32,
        value: Utf16String,
        label: Utf16String,
        highlighted: bool,
    },
}

/// Web::HTML::SelectItemOption
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct SelectOption {
    pub id: u32,
    pub label: Utf16String,
    pub value: Utf16String,
    pub selected: bool,
    pub disabled: bool,
}

/// Web::HTML::SelectedFile, always with an open file rather than its contents.
pub struct SelectedFile {
    pub name: String,
    pub file: File,
    /// Milliseconds since the epoch.
    pub last_modified: Option<i64>,
}

impl Encode for SelectedFile {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        const FILE_OR_CONTENTS_IS_FILE: u8 = 0;
        encoder.encode(&Utf16String::from(self.name.as_str()))?;
        encoder.encode(&FILE_OR_CONTENTS_IS_FILE)?;
        encoder.encode(&self.file)?;
        encoder.encode(&self.last_modified)
    }
}

/// The wire form of URL::Origin: whether it is opaque, then the fields of the one it is.
#[derive(Decode)]
#[expect(dead_code, reason = "fields are decoded to get to the ones after them")]
enum WireOrigin {
    Tuple(OriginTuple),
    Opaque {
        nonce: [u8; 16],
        kind: u8,
        precursor: Option<OriginTuple>,
    },
}

#[derive(Decode)]
struct OriginTuple {
    scheme: Option<ByteString>,
    host: Host,
    port: Option<u16>,
    #[expect(dead_code, reason = "decoded to keep the layout")]
    domain: Option<Host>,
}

#[derive(Decode)]
enum Host {
    /// The first octet in the lowest byte.
    Ipv4(u32),
    Ipv6([u8; 16]),
    Domain(ByteString),
    Opaque(ByteString),
}

impl Host {
    fn serialize(&self) -> String {
        match self {
            Self::Ipv4(address) => Ipv4Addr::from(address.to_le_bytes()).to_string(),
            Self::Ipv6(address) => format!("[{}]", Ipv6Addr::from(*address)),
            Self::Domain(name) | Self::Opaque(name) => String::from_utf8_lossy(&name.0).into_owned(),
        }
    }
}

/// Decodes URL::Origin into what it serializes to, or None if it is opaque.
fn decode_origin(decoder: &mut Decoder<'_>) -> Result<Option<Origin>, DecodeError> {
    let WireOrigin::Tuple(tuple) = decoder.decode()? else {
        return Ok(None);
    };
    let scheme = tuple
        .scheme
        .map(|scheme| String::from_utf8_lossy(&scheme.0).into_owned())
        .unwrap_or_default();
    let host = tuple.host.serialize();
    let port = tuple.port.map(|port| format!(":{port}")).unwrap_or_default();
    Ok(Some(Origin {
        serialization: format!("{scheme}://{host}{port}"),
        host,
    }))
}

fn decode_text(decoder: &mut Decoder<'_>) -> Result<String, DecodeError> {
    Ok(decoder.decode::<Utf16String>()?.to_string_lossy())
}

fn decode_select_menu(decoder: &mut Decoder<'_>) -> Result<SelectMenu, DecodeError> {
    Ok(SelectMenu {
        rect: decoder.decode()?,
        font_size: decoder.decode()?,
        items: decoder.decode()?,
    })
}

/// Keeps what a request asks between decoding it and learning its ID, which the answer to it carries.
#[derive(Default)]
pub(super) struct Dialogs {
    asked: Option<(ViewId, Request, UnboundedSender<HubEvent>)>,
}

impl Area for Dialogs {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        let view: ViewId = match message_id {
            hub_client::VIEW_REQUEST_ALERT
            | hub_client::VIEW_REQUEST_CONFIRM
            | hub_client::VIEW_REQUEST_PROMPT
            | hub_client::VIEW_REQUEST_BEFORE_UNLOAD
            | hub_client::VIEW_REQUEST_SET_PROMPT_TEXT
            | hub_client::VIEW_REQUEST_ACCEPT_DIALOG
            | hub_client::VIEW_REQUEST_DISMISS_DIALOG
            | hub_client::VIEW_BEFORE_BROWSER_INITIATED_NAVIGATION
            | hub_client::VIEW_REQUEST_SELECT_DROPDOWN
            | hub_client::VIEW_UPDATE_SELECT_DROPDOWN
            | hub_client::VIEW_REQUEST_FILE_PICKER => decoder.decode()?,
            _ => return Ok(false),
        };
        let request = match message_id {
            hub_client::VIEW_REQUEST_ALERT => Request::Alert {
                origin: decode_origin(decoder)?,
                message: decode_text(decoder)?,
            },
            hub_client::VIEW_REQUEST_CONFIRM => Request::Confirm {
                origin: decode_origin(decoder)?,
                message: decode_text(decoder)?,
            },
            hub_client::VIEW_REQUEST_PROMPT => Request::Prompt {
                origin: decode_origin(decoder)?,
                message: decode_text(decoder)?,
                default_value: decode_text(decoder)?,
            },
            hub_client::VIEW_REQUEST_BEFORE_UNLOAD => Request::BeforeUnload {
                source: decoder.decode()?,
            },
            hub_client::VIEW_REQUEST_SELECT_DROPDOWN => Request::Select(decode_select_menu(decoder)?),
            hub_client::VIEW_REQUEST_FILE_PICKER => {
                // Web::HTML::FileFilter: Vector<Variant<FileType, MimeType, Extension>>.
                // shortcut: the accepted types are not offered as filters, as GPUI's path prompt has none; pass them
                // to the portal once the prompt takes filters.
                let _: Vec<FileFilter> = decoder.decode()?;
                let allow_multiple_files: i32 = decoder.decode()?;
                Request::Files {
                    multiple: allow_multiple_files != 0,
                }
            }
            _ => {
                inbox.emit(match message_id {
                    hub_client::VIEW_REQUEST_SET_PROMPT_TEXT => {
                        DialogsEvent::SetPromptText(view, decode_text(decoder)?)
                    }
                    hub_client::VIEW_REQUEST_ACCEPT_DIALOG => DialogsEvent::Accept(view),
                    // As in Qt, a navigation that the browser starts dismisses the dialog of the page that it leaves.
                    hub_client::VIEW_REQUEST_DISMISS_DIALOG | hub_client::VIEW_BEFORE_BROWSER_INITIATED_NAVIGATION => {
                        DialogsEvent::Dismiss(view)
                    }
                    _ => DialogsEvent::UpdateSelect(view, decode_select_menu(decoder)?),
                });
                return Ok(true);
            }
        };
        self.asked = Some((view, request, inbox.events.clone()));
        Ok(true)
    }

    fn answer(&mut self, _: &Hub, request: &MessageHeader) -> bool {
        let Some((view, asked, events)) = self.asked.take() else {
            return false;
        };
        let _ = events.unbounded_send(
            DialogsEvent::Ask {
                view,
                request_id: request.request_id,
                request: asked,
            }
            .into(),
        );
        true
    }

    fn cancelled(&mut self, inbox: &Inbox, request_id: u64) {
        inbox.emit(DialogsEvent::Withdraw(request_id));
    }
}

/// One alternative of Web::HTML::FileFilter::FilterType.
#[derive(Decode)]
#[expect(dead_code, reason = "decoded to get past it")]
enum FileFilter {
    FileType(i32),
    MimeType(Utf16String),
    Extension(Utf16String),
}

impl Hub {
    fn respond(&self, response_id: i32, request_id: u64) -> Message {
        Message::new(hub_client::MAGIC, response_id, request_id)
    }

    pub fn answer_alert(&self, request_id: u64) {
        self.post(self.respond(hub_client::VIEW_REQUEST_ALERT_RESPONSE, request_id));
    }

    pub fn answer_confirm(&self, request_id: u64, accepted: bool) {
        self.post(
            self.respond(hub_client::VIEW_REQUEST_CONFIRM_RESPONSE, request_id)
                .with(&accepted),
        );
    }

    pub fn answer_prompt(&self, request_id: u64, text: Option<&str>) {
        let text = text.map(Utf16String::from);
        self.post(
            self.respond(hub_client::VIEW_REQUEST_PROMPT_RESPONSE, request_id)
                .with(&text),
        );
    }

    pub fn answer_before_unload(&self, request_id: u64, leave: bool) {
        self.post(
            self.respond(hub_client::VIEW_REQUEST_BEFORE_UNLOAD_RESPONSE, request_id)
                .with(&leave),
        );
    }

    pub fn answer_select(&self, request_id: u64, item_id: Option<u32>) {
        self.post(
            self.respond(hub_client::VIEW_REQUEST_SELECT_DROPDOWN_RESPONSE, request_id)
                .with(&item_id),
        );
    }

    pub fn answer_file_picker(&self, request_id: u64, files: &[SelectedFile]) {
        self.post(
            self.respond(hub_client::VIEW_REQUEST_FILE_PICKER_RESPONSE, request_id)
                .with(files),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &str) -> Vec<u8> {
        [&(value.len() as u32).to_ne_bytes()[..], value.as_bytes()].concat()
    }

    #[test]
    fn origins_decode_as_the_cpp_encoder_lays_them_out() {
        const HOST_IS_DOMAIN: u8 = 2;
        let tuple = [
            &[0u8, 1][..],
            &string("https"),
            &[HOST_IS_DOMAIN],
            &string("example.com"),
            &[1],
            &8443u16.to_ne_bytes(),
            &[0],
        ]
        .concat();
        let origin = decode_origin(&mut Decoder::new(&tuple, [])).unwrap().unwrap();
        assert_eq!(origin.serialization, "https://example.com:8443");
        assert_eq!(origin.host, "example.com");

        let ipv4 = [
            &[0u8, 0][..],
            &[0],
            &u32::from_le_bytes([127, 0, 0, 1]).to_ne_bytes(),
            &[0, 0],
        ]
        .concat();
        let origin = decode_origin(&mut Decoder::new(&ipv4, [])).unwrap().unwrap();
        assert_eq!(origin.serialization, "://127.0.0.1");

        let opaque = [&[1u8][..], &16u32.to_ne_bytes(), &[7; 16], &[0, 0]].concat();
        let mut decoder = Decoder::new(&opaque, []);
        assert_eq!(decode_origin(&mut decoder).unwrap(), None);
    }

    #[test]
    fn selected_files_go_as_a_name_a_file_and_a_time() {
        let file = SelectedFile {
            name: "a.txt".to_owned(),
            file: File(std::fs::File::open("/dev/null").unwrap().into()),
            last_modified: Some(5),
        };
        let mut encoder = Encoder::new();
        encoder.encode(&file).unwrap();
        let (bytes, attachments) = encoder.finish();
        let expected = [&[1u8][..], &string("a.txt"), &[0], &[1], &5i64.to_ne_bytes()].concat();
        assert_eq!(bytes, expected);
        assert_eq!(attachments.len(), 1);
    }
}
