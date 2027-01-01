/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! How the user works with a page beyond typing and pointing: cursors, context menus, the clipboard, finding in the
//! page, zoom, the status of hovered links, fullscreen and pointer lock.

use futures::channel::mpsc::UnboundedSender;
use libipc_rust::wire::{
    ByteString, Decode, DecodeError, Decoder, Encode, EncodeError, Encoder, File, MessageHeader, Utf16String,
};

use super::{Area, HubEvent, Inbox, RoutedEvent};
use crate::hub::codecs::view_state::Url;
use crate::hub::{Hub, Message, hub_client, hub_server};
use crate::types::ViewId;

/// Gfx::StandardCursor, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Decode)]
#[repr(i32)]
pub enum Cursor {
    None,
    Hidden,
    Arrow,
    Crosshair,
    IBeam,
    ResizeHorizontal,
    ResizeVertical,
    ResizeDiagonalTLBR,
    ResizeDiagonalBLTR,
    ResizeColumn,
    ResizeRow,
    Hand,
    Help,
    OpenHand,
    Drag,
    DragCopy,
    DragLink,
    Move,
    Wait,
    Progress,
    Disallowed,
    Eyedropper,
    ZoomIn,
    ZoomOut,
    VerticalIBeam,
}

/// Gfx::Cursor, a Variant<StandardCursor, ImageCursor>.
struct AnyCursor(Cursor);

impl Decode for AnyCursor {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        // shortcut: an image cursor shows as an arrow, decode Gfx::ImageCursor when GPUI can show a custom cursor.
        if decoder.decode::<u8>()? != 0 {
            return Ok(Self(Cursor::Arrow));
        }
        Ok(Self(decoder.decode()?))
    }
}

/// WebView::Application::ClipboardType
#[derive(Clone, Copy, Debug, PartialEq, Eq, Decode)]
#[repr(u8)]
pub enum ClipboardType {
    Text,
    Selection,
}

/// Web::Clipboard::SystemClipboardRepresentation. A file that the user copied is left out of `data`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardRepresentation {
    pub mime_type: String,
    pub data: Option<Vec<u8>>,
}

impl Encode for ClipboardRepresentation {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(self.mime_type.as_str())?;
        encoder.encode(&0u8)?; // Variant<ByteString, HTML::SelectedFile>: ByteString
        encoder.encode(self.data.as_deref().unwrap_or_default())
    }
}

impl Decode for ClipboardRepresentation {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        let mime_type = decoder.decode()?;
        let data = match decoder.decode::<u8>()? {
            0 => Some(decoder.decode::<ByteString>()?.0),
            1 => {
                // HTML::SelectedFile: its name, Variant<IPC::File, ByteBuffer>, and when it was last modified.
                decoder.decode::<Utf16String>()?;
                match decoder.decode::<u8>()? {
                    0 => drop(decoder.decode::<File>()?),
                    1 => drop(decoder.decode::<ByteString>()?),
                    _ => return Err(DecodeError::InvalidValue("selected file contents")),
                }
                decoder.decode::<Option<i64>>()?;
                None
            }
            _ => return Err(DecodeError::InvalidValue("system clipboard representation")),
        };
        Ok(Self { mime_type, data })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Decode)]
#[repr(u8)]
pub enum ContextMenuKind {
    Page,
    Link,
    Image,
    Media,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode)]
#[repr(u8)]
pub enum NavigationTarget {
    Link,
    Resource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode)]
#[repr(u8)]
pub enum NavigationAction {
    Open,
    OpenInNewTab,
    OpenInNewWindow,
    OpenInPrivateWindow,
    Download,
    SaveAs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode)]
#[repr(u8)]
#[expect(clippy::enum_variant_names, reason = "the names of WebView::ContextMenuMediaAction")]
pub enum MediaAction {
    TogglePlay,
    ToggleMute,
    ToggleControls,
    ToggleLoop,
    ToggleStatistics,
    TogglePictureInPicture,
    ToggleFullscreen,
}

/// The types of WebView::ContextMenuRequest, field by field as HubClient.ipc lays them out.
#[expect(dead_code, reason = "fields are decoded to get to the ones after them")]
mod request {
    use super::{ByteString, ContextMenuKind, Decode, Url, Utf16String};
    use crate::types::Size;

    #[derive(Decode)]
    pub struct Point {
        pub x: i32,
        pub y: i32,
    }

    #[derive(Decode)]
    pub struct ContextMenuRequest {
        pub id: u64,
        pub kind: ContextMenuKind,
        pub widget_position: Point,
        pub is_editable: bool,
        has_selection: bool,
        pub selected_text: Option<String>,
        dictionary_lookup: Option<DictionaryLookup>,
        dictionary_lookup_position: Point,
        pub misspelled_word: Option<Utf16String>,
        pub spelling_guesses: Vec<Utf16String>,
        makes_link_to_highlight: bool,
        pub can_inspect_element: bool,
        pub link_url: Option<Url>,
        pub resource_url: Option<Url>,
        pub image_can_be_copied: bool,
        pub media: Option<MediaContextMenu>,
        overriding_extension: Option<String>,
        hide_default_items: bool,
        // shortcut: the items of extensions are not shown, show them once extensions run in the GPUI UI.
        extension_menus: Vec<ExtensionMenu>,
    }

    impl std::fmt::Debug for ContextMenuRequest {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter
                .debug_struct("ContextMenuRequest")
                .field("id", &self.id)
                .finish_non_exhaustive()
        }
    }

    #[derive(Decode)]
    struct DictionaryLookup {
        text: String,
        style: Option<DictionaryLookupTextStyle>,
        baseline_origin: Option<Point>,
    }

    #[derive(Decode)]
    struct DictionaryLookupTextStyle {
        font_family: String,
        ui_point_size: f32,
        optical_size: Option<f32>,
        weight: u16,
        slope: u8,
    }

    #[derive(Decode)]
    pub struct MediaContextMenu {
        pub media_url: Option<Url>,
        pub is_video: bool,
        pub is_playing: bool,
        pub is_muted: bool,
        pub has_user_agent_controls: bool,
        pub is_looping: bool,
        is_showing_statistics: bool,
        pub is_fullscreen: bool,
        pub is_picture_in_picture: bool,
        pub can_enter_picture_in_picture: bool,
        playback_rate: Option<f64>,
    }

    #[derive(Decode)]
    struct ExtensionMenu {
        extension_id: String,
        extension_name: String,
        items: Vec<ExtensionMenuItem>,
        icons_only: bool,
    }

    #[derive(Decode)]
    struct ExtensionMenuItem {
        id: u64,
        parent_id: Option<u64>,
        r#type: String,
        title: String,
        enabled: bool,
        checked: bool,
        icon_size: Size,
        icon_rgba: ByteString,
        icon_is_premultiplied: bool,
    }
}

pub use request::ContextMenuRequest;

/// What the Hub asks to read from the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardRead {
    Text(ClipboardType),
    Item,
}

#[derive(Debug)]
pub enum InteractionEvent {
    Cursor(ViewId, Cursor),
    SetClipboardText(String, ClipboardType),
    InsertClipboardItem(Vec<ClipboardRepresentation>),
    ReadClipboard {
        request_id: u64,
        read: ClipboardRead,
    },
    ContextMenu(ViewId, Box<ContextMenuRequest>),
    FoundInPage {
        view: ViewId,
        current_match_index: usize,
        total_match_count: Option<usize>,
    },
    LinkHover(ViewId, Option<String>),
    FullscreenWindow(ViewId),
    ExitFullscreenWindow(ViewId),
    PointerLockChange(ViewId, bool),
}

impl From<InteractionEvent> for HubEvent {
    fn from(event: InteractionEvent) -> Self {
        Self::Interaction(event)
    }
}

/// The text of a URL, as `Url::to_byte_string()` gives it.
pub fn url_text(url: &Url) -> String {
    String::from_utf8_lossy(&url.serialization.0).into_owned()
}

#[derive(Default)]
pub(super) struct Interaction {
    /// A read of the clipboard, from when it is decoded to when it is answered.
    pending_read: Option<ClipboardRead>,
    events: Option<UnboundedSender<RoutedEvent>>,
}

impl Area for Interaction {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        match message_id {
            hub_client::VIEW_CURSOR_CHANGE => {
                let view = decoder.decode()?;
                inbox.emit(InteractionEvent::Cursor(view, decoder.decode::<AnyCursor>()?.0));
            }
            hub_client::APP_SET_CLIPBOARD_TEXT => {
                let text = decoder.decode()?;
                inbox.emit(InteractionEvent::SetClipboardText(text, decoder.decode()?));
            }
            hub_client::APP_INSERT_CLIPBOARD_ITEM => {
                inbox.emit(InteractionEvent::InsertClipboardItem(decoder.decode()?));
            }
            hub_client::APP_READ_CLIPBOARD_TEXT => {
                self.pending_read = Some(ClipboardRead::Text(decoder.decode()?));
                self.events = Some(inbox.events.clone());
            }
            hub_client::APP_READ_CLIPBOARD_ITEM => {
                self.pending_read = Some(ClipboardRead::Item);
                self.events = Some(inbox.events.clone());
            }
            hub_client::VIEW_REQUEST_CONTEXT_MENU => {
                let view = decoder.decode()?;
                inbox.emit(InteractionEvent::ContextMenu(view, Box::new(decoder.decode()?)));
            }
            hub_client::VIEW_FIND_IN_PAGE => inbox.emit(InteractionEvent::FoundInPage {
                view: decoder.decode()?,
                current_match_index: decoder.decode()?,
                total_match_count: decoder.decode()?,
            }),
            // The zoom level comes in the view state that the Hub sends before this.
            hub_client::VIEW_UPDATE_ZOOM => {}
            hub_client::VIEW_LINK_HOVER => {
                let view = decoder.decode()?;
                inbox.emit(InteractionEvent::LinkHover(view, Some(url_text(&decoder.decode()?))));
            }
            hub_client::VIEW_LINK_UNHOVER => inbox.emit(InteractionEvent::LinkHover(decoder.decode()?, None)),
            hub_client::VIEW_FULLSCREEN_WINDOW => inbox.emit(InteractionEvent::FullscreenWindow(decoder.decode()?)),
            hub_client::VIEW_EXIT_FULLSCREEN_WINDOW => {
                inbox.emit(InteractionEvent::ExitFullscreenWindow(decoder.decode()?))
            }
            hub_client::VIEW_POINTER_LOCK_CHANGE => {
                let view = decoder.decode()?;
                let is_locked = decoder.decode()?;
                decoder.decode::<String>()?; // host
                inbox.emit(InteractionEvent::PointerLockChange(view, is_locked));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn answer(&mut self, _: &Hub, request: &MessageHeader) -> bool {
        if !matches!(
            request.message_id,
            hub_client::APP_READ_CLIPBOARD_TEXT | hub_client::APP_READ_CLIPBOARD_ITEM
        ) {
            return false;
        }
        let (Some(read), Some(events)) = (self.pending_read.take(), &self.events) else {
            return false;
        };
        let event = InteractionEvent::ReadClipboard {
            request_id: request.request_id,
            read,
        };
        events.unbounded_send((None, event.into())).is_ok()
    }
}

/// AK::CaseSensitivity::CaseInsensitive, which goes as an int.
const CASE_INSENSITIVE: i32 = 0;

impl Hub {
    fn post_to_view(&self, message_id: i32, view: ViewId) {
        self.post(Message::to_hub(message_id).with(&view));
    }

    pub fn answer_clipboard_text(&self, request_id: u64, text: &str) {
        self.post(
            Message::new(
                hub_client::MAGIC,
                hub_client::APP_READ_CLIPBOARD_TEXT_RESPONSE,
                request_id,
            )
            .with(&Utf16String::from(text)),
        );
    }

    pub fn answer_clipboard_item(&self, request_id: u64, item: &[ClipboardRepresentation]) {
        self.post(
            Message::new(
                hub_client::MAGIC,
                hub_client::APP_READ_CLIPBOARD_ITEM_RESPONSE,
                request_id,
            )
            .with(item),
        );
    }

    pub fn copy_selection(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_COPY_SELECTION, view);
    }

    pub fn cut_selection(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_CUT_SELECTION, view);
    }

    pub fn paste(&self, view: ViewId, is_plain_text_only: bool) {
        // Web::Clipboard::PasteMode: AllMimeTypes, then PlainTextOnly.
        self.post(
            Message::to_hub(hub_server::VIEW_PASTE)
                .with(&view)
                .with(&u8::from(is_plain_text_only)),
        );
    }

    pub fn select_all(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_SELECT_ALL, view);
    }

    pub fn undo(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_UNDO, view);
    }

    pub fn redo(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_REDO, view);
    }

    pub fn do_context_menu_navigation_action(
        &self,
        view: ViewId,
        context_menu_id: u64,
        target: NavigationTarget,
        action: NavigationAction,
    ) {
        self.post(
            Message::to_hub(hub_server::VIEW_DO_CONTEXT_MENU_NAVIGATION_ACTION)
                .with(&view)
                .with(&context_menu_id)
                .with(&target)
                .with(&action),
        );
    }

    pub fn do_context_menu_media_action(&self, view: ViewId, action: MediaAction) {
        self.post(
            Message::to_hub(hub_server::VIEW_DO_CONTEXT_MENU_MEDIA_ACTION)
                .with(&view)
                .with(&action),
        );
    }

    pub fn toggle_picture_in_picture(&self, view: ViewId) -> bool {
        if !self.supports_pip_toggle() {
            return false;
        }
        self.post_to_view(hub_server::VIEW_TOGGLE_PICTURE_IN_PICTURE, view);
        true
    }

    pub fn copy_context_menu_image(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_COPY_CONTEXT_MENU_IMAGE, view);
    }

    pub fn inspect_context_menu_element(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_INSPECT_CONTEXT_MENU_ELEMENT, view);
    }

    pub fn replace_context_menu_misspelling(&self, view: ViewId, replacement: &Utf16String) {
        self.post(
            Message::to_hub(hub_server::VIEW_REPLACE_CONTEXT_MENU_MISSPELLING)
                .with(&view)
                .with(replacement),
        );
    }

    pub fn ignore_misspelling(&self, view: ViewId, word: &Utf16String) {
        self.post(
            Message::to_hub(hub_server::VIEW_IGNORE_MISSPELLING)
                .with(&view)
                .with(word),
        );
    }

    pub fn learn_misspelling(&self, view: ViewId, word: &Utf16String) {
        self.post(
            Message::to_hub(hub_server::VIEW_LEARN_MISSPELLING)
                .with(&view)
                .with(word),
        );
    }

    /// Finds the text case-insensitively, as the find bar of the Qt UI does by default.
    pub fn find_in_page(&self, view: ViewId, query: &str) {
        self.post(
            Message::to_hub(hub_server::VIEW_FIND_IN_PAGE)
                .with(&view)
                .with(&Utf16String::from(query))
                .with(&CASE_INSENSITIVE),
        );
    }

    pub fn find_in_page_next_match(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_FIND_IN_PAGE_NEXT_MATCH, view);
    }

    pub fn find_in_page_previous_match(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_FIND_IN_PAGE_PREVIOUS_MATCH, view);
    }

    pub fn find_in_page_end(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_FIND_IN_PAGE_END, view);
    }

    pub fn zoom_in(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_ZOOM_IN, view);
    }

    pub fn zoom_out(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_ZOOM_OUT, view);
    }

    pub fn reset_zoom(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_RESET_ZOOM, view);
    }

    pub fn exit_fullscreen(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_EXIT_FULLSCREEN, view);
    }

    pub fn set_is_fullscreen(&self, view: ViewId, is_fullscreen: bool) {
        // Web::ViewportIsFullscreen: Yes, then No.
        self.post(
            Message::to_hub(hub_server::VIEW_SET_IS_FULLSCREEN)
                .with(&view)
                .with(&u8::from(!is_fullscreen)),
        );
    }

    pub fn exit_pointer_lock(&self, view: ViewId) {
        self.post_to_view(hub_server::VIEW_EXIT_POINTER_LOCK, view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded<T: Decode>(bytes: &[u8]) -> T {
        let mut decoder = Decoder::new(bytes, []);
        let value = decoder.decode().unwrap();
        assert_eq!(decoder.remaining_bytes(), 0);
        value
    }

    #[test]
    fn clipboard_representation_round_trip() {
        let item = vec![ClipboardRepresentation {
            mime_type: "text/plain".into(),
            data: Some(b"Hi".to_vec()),
        }];
        let mut encoder = Encoder::new();
        encoder.encode(item.as_slice()).unwrap();
        let (bytes, _) = encoder.finish();
        assert_eq!(decoded::<Vec<ClipboardRepresentation>>(&bytes), item);
    }

    #[test]
    fn standard_cursor_layout() {
        let mut bytes = vec![0u8];
        bytes.extend(11i32.to_ne_bytes());
        assert_eq!(decoded::<AnyCursor>(&bytes).0, Cursor::Hand);
        let mut bytes = vec![0u8];
        bytes.extend(24i32.to_ne_bytes());
        assert_eq!(decoded::<AnyCursor>(&bytes).0, Cursor::VerticalIBeam);
    }

    #[test]
    fn context_menu_request_layout() {
        let mut encoder = Encoder::new();
        encoder.encode(&7u64).unwrap(); // id
        encoder.encode(&1u8).unwrap(); // kind: Link
        encoder.encode(&10i32).unwrap();
        encoder.encode(&20i32).unwrap(); // widget_position
        encoder.encode(&true).unwrap(); // is_editable
        encoder.encode(&false).unwrap(); // has_selection
        encoder.encode(&Some("text".to_owned())).unwrap(); // selected_text
        encoder.encode(&None::<()>).unwrap(); // dictionary_lookup
        encoder.encode(&0i32).unwrap();
        encoder.encode(&0i32).unwrap(); // dictionary_lookup_position
        encoder.encode(&Some(Utf16String::from("teh"))).unwrap(); // misspelled_word
        encoder.encode(&vec![Utf16String::from("the")]).unwrap(); // spelling_guesses
        encoder.encode(&false).unwrap();
        encoder.encode(&false).unwrap();
        encoder.encode(&true).unwrap(); // link_url
        encoder.encode("https://example.com/").unwrap();
        encoder.encode(&None::<()>).unwrap(); // blob_url_entry
        encoder.encode(&None::<()>).unwrap(); // resource_url
        encoder.encode(&true).unwrap(); // image_can_be_copied
        encoder.encode(&None::<()>).unwrap(); // media
        encoder.encode(&None::<()>).unwrap(); // overriding_extension
        encoder.encode(&false).unwrap(); // hide_default_items
        encoder.encode_size(0).unwrap(); // extension_menus
        let (bytes, _) = encoder.finish();
        let request: ContextMenuRequest = decoded(&bytes);
        assert_eq!(
            (request.id, request.kind, request.widget_position.y),
            (7, ContextMenuKind::Link, 20)
        );
        assert_eq!(request.selected_text.as_deref(), Some("text"));
        assert_eq!(request.spelling_guesses[0].to_string_lossy(), "the");
        assert_eq!(url_text(request.link_url.as_ref().unwrap()), "https://example.com/");
    }
}
