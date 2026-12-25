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

use super::{Area, HubEvent, Inbox, RoutedEvent};
use crate::hub::{Hub, Message, hub_client, hub_server};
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
    /// Credentials for HTTP authentication. `navigates_top_level` says whether the page of the tab asks for them.
    Authentication {
        url: String,
        navigates_top_level: bool,
    },
    /// Whether to open a link of a scheme that another application handles.
    ExternalUrl {
        url: String,
        initiator: Option<Origin>,
        application: String,
    },
    Permission(PermissionRequest),
    Date {
        input_type: String,
        value: String,
        minimum: String,
        maximum: String,
    },
    /// Where to save a download, suggested as an absolute path or a bare file name. Not asked by a view.
    DownloadPath(String),
    /// Not asked by the Hub as a request: the UI opens these as dialogs of their own.
    Color(u32),
    Notice(String),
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
    /// Something to tell the user that nobody answers, e.g. where a download went.
    Notice(String),
    /// The current color of an `<input type=color>`, as 0xAARRGGBB. The answer goes back as picker updates.
    ColorPicker(ViewId, u32),
    /// Why a form field is invalid, at a point of the view in device pixels.
    Validation(ViewId, (i32, i32), String),
    /// The text to show near the pointer, or None once it left the element that has it.
    Tooltip(ViewId, Option<String>),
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

/// WebView::PermissionPromptRequest, which goes back to the Hub as it came once the prompt shows.
#[derive(Clone, Debug, Encode, Decode)]
pub struct PermissionRequest {
    /// Web::Permissions::PermissionName
    pub name: u8,
    top_level_origin: WireOrigin,
    pub is_file: bool,
    pub show_os_hint: bool,
    /// WebView::PermissionPromptKind: 0 asks, 1 tells that the system denies the feature.
    pub kind: u8,
    devices: Vec<PermissionDevice>,
}

impl PermissionRequest {
    pub fn origin(&self) -> Option<Origin> {
        self.top_level_origin.to_origin()
    }
}

/// WebView::PermissionPromptDevice
#[derive(Clone, Debug, Encode, Decode)]
struct PermissionDevice {
    id: ByteString,
    label: String,
    is_default: bool,
}

/// The wire form of URL::Origin: whether it is opaque, then the fields of the one it is.
#[derive(Clone, Debug, Encode, Decode)]
enum WireOrigin {
    Tuple(OriginTuple),
    Opaque {
        nonce: [u8; 16],
        kind: u8,
        precursor: Option<OriginTuple>,
    },
}

#[derive(Clone, Debug, Encode, Decode)]
struct OriginTuple {
    scheme: Option<ByteString>,
    host: Host,
    port: Option<u16>,
    domain: Option<Host>,
}

#[derive(Clone, Debug, Encode, Decode)]
enum Host {
    /// The number of the URL spec, with the first octet in the highest byte, as URL::Host serializes it.
    Ipv4(u32),
    Ipv6([u8; 16]),
    Domain(ByteString),
    Opaque(ByteString),
}

impl Host {
    fn serialize(&self) -> String {
        match self {
            Self::Ipv4(address) => Ipv4Addr::from(*address).to_string(),
            Self::Ipv6(address) => format!("[{}]", Ipv6Addr::from(*address)),
            Self::Domain(name) | Self::Opaque(name) => String::from_utf8_lossy(&name.0).into_owned(),
        }
    }
}

/// Decodes URL::Origin into what it serializes to, or None if it is opaque.
fn decode_origin(decoder: &mut Decoder<'_>) -> Result<Option<Origin>, DecodeError> {
    Ok(decoder.decode::<WireOrigin>()?.to_origin())
}

/// URL::URL: its serialization, then the blob it names, if any.
fn decode_url(decoder: &mut Decoder<'_>) -> Result<String, DecodeError> {
    #[derive(Decode)]
    #[expect(dead_code, reason = "decoded to get past it")]
    struct BlobUrlEntry {
        token: Option<u64>,
        origin: WireOrigin,
    }
    let url = decoder.decode()?;
    let _: Option<BlobUrlEntry> = decoder.decode()?;
    Ok(url)
}

impl WireOrigin {
    fn to_origin(&self) -> Option<Origin> {
        let Self::Tuple(tuple) = self else {
            return None;
        };
        let scheme = tuple
            .scheme
            .as_ref()
            .map(|scheme| String::from_utf8_lossy(&scheme.0).into_owned())
            .unwrap_or_default();
        let host = tuple.host.serialize();
        let port = tuple.port.map(|port| format!(":{port}")).unwrap_or_default();
        Some(Origin {
            serialization: format!("{scheme}://{host}{port}"),
            host,
        })
    }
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
    asked: Option<(ViewId, Request, UnboundedSender<RoutedEvent>)>,
}

impl Area for Dialogs {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        match message_id {
            hub_client::APP_DISPLAY_ERROR_DIALOG => {
                inbox.emit(DialogsEvent::Notice(decoder.decode()?));
                return Ok(true);
            }
            hub_client::APP_DISPLAY_DOWNLOAD_CONFIRMATION_DIALOG => {
                let name: String = decoder.decode()?;
                let ByteString(path) = decoder.decode()?;
                let path = String::from_utf8_lossy(&path);
                inbox.emit(DialogsEvent::Notice(format!("{name} saved to: {path}")));
                return Ok(true);
            }
            hub_client::APP_ASK_USER_FOR_DOWNLOAD_PATH => {
                let ByteString(file) = decoder.decode()?;
                // The view is of no use to a request of the application.
                self.asked = Some((
                    0,
                    Request::DownloadPath(String::from_utf8_lossy(&file).into_owned()),
                    inbox.events.clone(),
                ));
                return Ok(true);
            }
            // Qt keeps the application from quitting until this comes; GPUI quits only when told to.
            hub_client::APP_DID_HANDLE_DOWNLOAD_PATH => return Ok(true),
            _ => {}
        }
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
            | hub_client::VIEW_REQUEST_FILE_PICKER
            | hub_client::VIEW_REQUEST_AUTHENTICATION
            | hub_client::VIEW_REQUEST_EXTERNAL_URL_CONFIRMATION
            | hub_client::VIEW_REQUEST_PERMISSION
            | hub_client::VIEW_REQUEST_DATE_PICKER
            | hub_client::VIEW_REQUEST_COLOR_PICKER
            | hub_client::VIEW_SHOW_VALIDATION_MESSAGE
            | hub_client::VIEW_ENTER_TOOLTIP_AREA
            | hub_client::VIEW_LEAVE_TOOLTIP_AREA => decoder.decode()?,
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
            hub_client::VIEW_REQUEST_AUTHENTICATION => Request::Authentication {
                url: decode_url(decoder)?,
                navigates_top_level: decoder.decode()?,
            },
            hub_client::VIEW_REQUEST_EXTERNAL_URL_CONFIRMATION => Request::ExternalUrl {
                url: decode_url(decoder)?,
                initiator: decode_origin(decoder)?,
                application: decoder.decode()?,
            },
            hub_client::VIEW_REQUEST_PERMISSION => Request::Permission(decoder.decode()?),
            hub_client::VIEW_REQUEST_DATE_PICKER => Request::Date {
                input_type: decode_text(decoder)?,
                value: decode_text(decoder)?,
                minimum: decode_text(decoder)?,
                maximum: decode_text(decoder)?,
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
                    hub_client::VIEW_REQUEST_COLOR_PICKER => DialogsEvent::ColorPicker(view, decoder.decode()?),
                    hub_client::VIEW_SHOW_VALIDATION_MESSAGE => {
                        DialogsEvent::Validation(view, (decoder.decode()?, decoder.decode()?), decode_text(decoder)?)
                    }
                    hub_client::VIEW_ENTER_TOOLTIP_AREA => {
                        let ByteString(text) = decoder.decode()?;
                        DialogsEvent::Tooltip(view, Some(String::from_utf8_lossy(&text).into_owned()))
                    }
                    hub_client::VIEW_LEAVE_TOOLTIP_AREA => DialogsEvent::Tooltip(view, None),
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
        // View 0 is a request of the application, which goes to the active window.
        let _ = events.unbounded_send((
            (view != 0).then_some(view),
            DialogsEvent::Ask {
                view,
                request_id: request.request_id,
                request: asked,
            }
            .into(),
        ));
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

    pub fn answer_authentication(&self, request_id: u64, credentials: Option<(&str, &str)>) {
        let (username, password) = credentials.unzip();
        self.post(
            self.respond(hub_client::VIEW_REQUEST_AUTHENTICATION_RESPONSE, request_id)
                .with(&username.map(Utf16String::from))
                .with(&Utf16String::from(password.unwrap_or_default())),
        );
    }

    pub fn answer_external_url(&self, request_id: u64, open: bool) {
        self.post(
            self.respond(hub_client::VIEW_REQUEST_EXTERNAL_URL_CONFIRMATION_RESPONSE, request_id)
                .with(&open),
        );
    }

    /// The outcome is a Web::Permissions::PromptOutcome.
    pub fn answer_permission(&self, request_id: u64, outcome: u8) {
        self.post(
            self.respond(hub_client::VIEW_REQUEST_PERMISSION_RESPONSE, request_id)
                .with(&outcome),
        );
    }

    pub fn did_show_permission_prompt(&self, view: ViewId, request: &PermissionRequest) {
        self.post(
            Message::to_hub(hub_server::VIEW_DID_SHOW_PERMISSION_PROMPT)
                .with(&view)
                .with(request),
        );
    }

    pub fn answer_date_picker(&self, request_id: u64, value: Option<&str>) {
        self.post(
            self.respond(hub_client::VIEW_REQUEST_DATE_PICKER_RESPONSE, request_id)
                .with(&value.map(Utf16String::from)),
        );
    }

    pub fn answer_download_path(&self, request_id: u64, path: Option<&std::path::Path>) {
        use std::os::unix::ffi::OsStrExt;
        let path = path.map(|path| ByteString(path.as_os_str().as_bytes().to_vec()));
        self.post(
            self.respond(hub_client::APP_ASK_USER_FOR_DOWNLOAD_PATH_RESPONSE, request_id)
                .with(&path),
        );
    }

    /// Tells the page the color picked so far, or once the picker closes, the one picked, if any.
    pub fn color_picker_update(&self, view: ViewId, color: Option<u32>, is_closed: bool) {
        // Web::HTML::ColorPickerUpdateState, an enum without a type of its own, so an int.
        let state: i32 = is_closed.into();
        self.post(
            Message::to_hub(hub_server::VIEW_COLOR_PICKER_UPDATE)
                .with(&view)
                .with(&color)
                .with(&state),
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
            &u32::from_be_bytes([127, 0, 0, 1]).to_ne_bytes(),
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
    fn permission_requests_round_trip_as_the_ipc_struct_lays_them_out() {
        let tuple = [&[0u8, 1][..], &string("https"), &[2], &string("a.test"), &[0], &[0]].concat();
        let bytes = [
            &[1u8][..], // name: Geolocation
            &tuple,
            &[0, 1, 0], // is_file, show_os_hint, kind
            &1u32.to_ne_bytes(),
            &string("cam"),
            &string("Camera"),
            &[1],
        ]
        .concat();
        let request: PermissionRequest = Decoder::new(&bytes, []).decode().unwrap();
        assert_eq!(
            (request.name, request.is_file, request.show_os_hint, request.kind),
            (1, false, true, 0)
        );
        assert_eq!(request.origin().unwrap().serialization, "https://a.test");
        let mut encoder = Encoder::new();
        encoder.encode(&request).unwrap();
        assert_eq!(encoder.finish().0, bytes);
    }

    #[test]
    fn urls_decode_past_their_blob_entry() {
        let bytes = [&string("https://a.test/x")[..], &[0], &[9]].concat();
        let mut decoder = Decoder::new(&bytes, []);
        assert_eq!(decode_url(&mut decoder).unwrap(), "https://a.test/x");
        assert_eq!(decoder.decode::<u8>().unwrap(), 9);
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
