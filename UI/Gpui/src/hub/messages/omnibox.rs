/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The browser's own data: autocompletion of the location, history, bookmarks, downloads and the about: pages.

use libipc_rust::wire::{ByteString, Decode, DecodeError, Decoder, MessageHeader};

use super::{Area, HubEvent, Inbox};
use crate::hub::codecs::Url;
use crate::hub::{Hub, Message, hub_client, hub_server};
use crate::types::ViewId;

const IS_PRIVATE_NO: u8 = 0;

/// WebView::HistoryVisitTransition
pub const TRANSITION_OMNIBOX: u8 = 0;

/// The start of Hub::InitialState, up to the last field that the UI needs from it.
#[derive(Debug, Decode)]
pub struct Profile {
    _new_tab_page_override: Option<Url>,
    pub settings_json: ByteString,
    pub config_directory: ByteString,
    pub data_directory: ByteString,
    _persists_sessions: bool,
    pub uses_sql_database: bool,
}

/// WebView::FileDownloader::DownloadStatus
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadStatus {
    InProgress,
    Paused,
    Completed,
    Canceled,
    Failed,
}

impl Decode for DownloadStatus {
    const MIN_ENCODED_SIZE: usize = 1;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(match decoder.decode::<u8>()? {
            0 => Self::InProgress,
            1 => Self::Paused,
            2 => Self::Completed,
            3 => Self::Canceled,
            4 => Self::Failed,
            _ => return Err(DecodeError::InvalidValue("DownloadStatus")),
        })
    }
}

/// Hub::DownloadState, without the segments, which only the about:downloads page draws.
#[derive(Clone, Debug)]
pub struct Download {
    pub id: u64,
    pub is_private: bool,
    pub url: String,
    pub destination: String,
    pub status: DownloadStatus,
    pub downloaded_size: u64,
    pub total_size: Option<u64>,
    pub error: Option<String>,
    pub can_resume: bool,
    pub can_retry: bool,
    pub bytes_per_second: Option<u64>,
    pub is_waiting_to_retry: bool,
}

#[derive(Decode)]
struct Header {
    _name: ByteString,
    _value: ByteString,
}

#[derive(Decode)]
struct SegmentProgress {
    _start_offset: u64,
    _end_offset: u64,
    _next_offset: u64,
}

impl Decode for Download {
    const MIN_ENCODED_SIZE: usize = 0;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        let id = decoder.decode()?;
        let is_private = decoder.decode::<u8>()? != IS_PRIVATE_NO;
        let url: Url = decoder.decode()?;
        let destination: ByteString = decoder.decode()?;
        let download = Self {
            id,
            is_private,
            url: String::from_utf8_lossy(&url.serialization.0).into_owned(),
            destination: String::from_utf8_lossy(&destination.0).into_owned(),
            status: decoder.decode()?,
            downloaded_size: decoder.decode()?,
            total_size: decoder.decode()?,
            error: decoder.decode()?,
            can_resume: decoder.decode()?,
            can_retry: decoder.decode()?,
            bytes_per_second: decoder.decode()?,
            is_waiting_to_retry: decoder.decode()?,
        };
        let _created_time_in_nanoseconds: i64 = decoder.decode()?;
        let _segments: Vec<SegmentProgress> = decoder.decode()?;
        Ok(download)
    }
}

impl Hub {
    pub fn add_web_ui_page(&self, host: &str, title: &str) {
        self.post(Message::to_hub(hub_server::ADD_WEB_UI_PAGE).with(host).with(title));
    }

    /// `data` is serialized JSON, which is how the Hub sends a JsonValue.
    pub fn send_web_ui_message(&self, web_ui: u64, name: &str, data: &str) {
        self.post(
            Message::to_hub(hub_server::SEND_WEB_UI_MESSAGE)
                .with(&web_ui)
                .with(name)
                .with(data),
        );
    }

    /// Tells the Hub, which tells the extensions, that the history has a visit.
    pub fn history_page_visited(&self, url: &str, title: Option<&str>, visit_count: i64, last_visit_time_ms: i64) {
        let typed_count: i64 = 0;
        let favicon: Option<()> = None;
        let title_changed = false;
        self.post(
            Message::to_hub(hub_server::HISTORY_PAGE_VISITED)
                .with(url)
                .with(&title.map(str::to_owned))
                .with(&visit_count)
                .with(&typed_count)
                .with(&last_visit_time_ms)
                .with(&favicon)
                .with(&title_changed),
        );
    }

    pub fn history_pages_removed(&self, all_history: bool, urls: &[String]) {
        self.post(
            Message::to_hub(hub_server::HISTORY_PAGES_REMOVED)
                .with(&all_history)
                .with(urls),
        );
    }

    pub fn set_next_history_visit_transition(&self, view: ViewId, transition: u8) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_NEXT_HISTORY_VISIT_TRANSITION)
                .with(&view)
                .with(&transition),
        );
    }

    /// Blocks until the Hub answers, so it runs off the main thread. The answer is the body of the response of the
    /// search engine, unless the request failed.
    pub fn fetch_search_suggestions(&self, engine: &str, query: &str) -> Option<Vec<u8>> {
        let response = self
            .call(
                hub_server::FETCH_SEARCH_SUGGESTIONS,
                hub_server::FETCH_SEARCH_SUGGESTIONS_RESPONSE,
                |message| message.with(engine).with(query).with(&IS_PRIVATE_NO),
            )
            .ok()?;
        let mut decoder = Decoder::new(&response.bytes()[MessageHeader::SIZE..], []);
        let had_network_error: bool = decoder.decode().ok()?;
        let response_code: Option<u32> = decoder.decode().ok()?;
        let _headers: Vec<Header> = decoder.decode().ok()?;
        let body: ByteString = decoder.decode().ok()?;
        (!had_network_error && response_code.is_some_and(|code| (200..300).contains(&code))).then_some(body.0)
    }

    /// Blocks until the Hub answers, so it runs off the main thread. The Hub answers with the URL of the host that
    /// the word names, and abandons the request if no such host resolves.
    pub fn check_single_word_search(&self, view: ViewId, word: &str) -> Option<String> {
        let response = self
            .call(
                hub_server::VIEW_CHECK_SINGLE_WORD_SEARCH,
                hub_server::VIEW_CHECK_SINGLE_WORD_SEARCH_RESPONSE,
                |message| message.with(&view).with(word),
            )
            .ok()?;
        let mut decoder = Decoder::new(&response.bytes()[MessageHeader::SIZE..], []);
        let url: Url = decoder.decode().ok()?;
        Some(String::from_utf8_lossy(&url.serialization.0).into_owned())
    }

    pub fn cancel_download(&self, id: u64) {
        self.post(Message::to_hub(hub_server::CANCEL_DOWNLOAD).with(&id));
    }

    pub fn pause_download(&self, id: u64) {
        self.post(Message::to_hub(hub_server::PAUSE_DOWNLOAD).with(&id));
    }

    pub fn resume_download(&self, id: u64) {
        self.post(Message::to_hub(hub_server::RESUME_DOWNLOAD).with(&id));
    }

    pub fn retry_download(&self, id: u64) {
        self.post(Message::to_hub(hub_server::RETRY_DOWNLOAD).with(&id));
    }

    pub fn remove_inactive_download(&self, id: u64) {
        self.post(Message::to_hub(hub_server::REMOVE_INACTIVE_DOWNLOAD).with(&id));
    }

    pub fn prune_inactive_downloads(&self) {
        self.post(Message::to_hub(hub_server::PRUNE_INACTIVE_DOWNLOADS).with(&IS_PRIVATE_NO));
    }
}

#[derive(Debug)]
pub enum OmniboxEvent {
    /// Comes first, from the answer to `initialize`.
    Initialized(Box<Profile>),
    SettingsChanged(String),
    VisitedPage {
        url: String,
        title: Option<String>,
        transition: u8,
    },
    VisitedPageTitleChange {
        url: String,
        title: String,
    },
    WebUiOpened {
        web_ui: u64,
        host: String,
        is_private: bool,
    },
    WebUiMessage {
        web_ui: u64,
        name: String,
        data: String,
    },
    WebUiClosed(u64),
    DownloadChanged(Box<Download>),
    DownloadRemoved(u64),
    /// The user cleared the history from this time on, in milliseconds since the epoch.
    ClearedHistorySince(i64),
}

impl From<OmniboxEvent> for HubEvent {
    fn from(event: OmniboxEvent) -> Self {
        Self::Omnibox(event)
    }
}

#[derive(Default)]
pub(super) struct Omnibox;

fn url(decoder: &mut Decoder<'_>) -> Result<String, DecodeError> {
    let url: Url = decoder.decode()?;
    Ok(String::from_utf8_lossy(&url.serialization.0).into_owned())
}

impl Area for Omnibox {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        match message_id {
            hub_client::SETTINGS_CHANGED => {
                let settings: ByteString = decoder.decode()?;
                inbox.emit(OmniboxEvent::SettingsChanged(
                    String::from_utf8_lossy(&settings.0).into_owned(),
                ));
            }
            // Routed to the view's window, which records the visit unless it is private.
            hub_client::VIEW_VISITED_PAGE => {
                let view: ViewId = decoder.decode()?;
                inbox.emit_for(
                    Some(view),
                    OmniboxEvent::VisitedPage {
                        url: url(decoder)?,
                        title: decoder.decode()?,
                        transition: decoder.decode()?,
                    },
                );
            }
            hub_client::VIEW_VISITED_PAGE_TITLE_CHANGE => {
                let view: ViewId = decoder.decode()?;
                inbox.emit_for(
                    Some(view),
                    OmniboxEvent::VisitedPageTitleChange {
                        url: url(decoder)?,
                        title: decoder.decode()?,
                    },
                );
            }
            hub_client::WEB_UI_OPENED => inbox.emit(OmniboxEvent::WebUiOpened {
                web_ui: decoder.decode()?,
                host: decoder.decode()?,
                is_private: decoder.decode::<u8>()? != IS_PRIVATE_NO,
            }),
            hub_client::WEB_UI_MESSAGE => inbox.emit(OmniboxEvent::WebUiMessage {
                web_ui: decoder.decode()?,
                name: decoder.decode()?,
                data: decoder.decode()?,
            }),
            hub_client::WEB_UI_CLOSED => inbox.emit(OmniboxEvent::WebUiClosed(decoder.decode()?)),
            hub_client::DOWNLOAD_ADDED | hub_client::DOWNLOAD_UPDATED => {
                inbox.emit(OmniboxEvent::DownloadChanged(Box::new(decoder.decode()?)))
            }
            hub_client::DOWNLOAD_REMOVED => inbox.emit(OmniboxEvent::DownloadRemoved(decoder.decode()?)),
            // shortcut: downloads that outlive the window are not shown, show them once closing the window can leave
            // downloads running.
            hub_client::DETACHED_DOWNLOADS_CHANGED => {
                let _active: bool = decoder.decode()?;
            }
            hub_client::APP_DID_CLEAR_HISTORY_SINCE => {
                let since_ns: i64 = decoder.decode()?;
                inbox.emit(OmniboxEvent::ClearedHistorySince(since_ns.div_euclid(1_000_000)))
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use libipc_rust::wire::Encoder;

    use super::*;

    #[test]
    fn download_state_decodes_field_by_field() {
        let mut encoder = Encoder::new();
        encoder.encode(&7u64).unwrap();
        encoder.encode(&IS_PRIVATE_NO).unwrap();
        // URL::URL: its serialization, then no blob URL entry.
        encoder
            .encode(&ByteString(b"https://example.com/a.bin".to_vec()))
            .unwrap();
        encoder.encode(&None::<u8>).unwrap();
        encoder
            .encode(&ByteString(b"/home/user/Downloads/a.bin".to_vec()))
            .unwrap();
        encoder.encode(&1u8).unwrap();
        encoder.encode(&512u64).unwrap();
        encoder.encode(&Some(1024u64)).unwrap();
        encoder.encode(&None::<String>).unwrap();
        encoder.encode(&true).unwrap();
        encoder.encode(&false).unwrap();
        encoder.encode(&Some(64u64)).unwrap();
        encoder.encode(&false).unwrap();
        encoder.encode(&1_700_000_000_000_000_000i64).unwrap();
        encoder.encode(&1u32).unwrap();
        for offset in [0u64, 1024, 512] {
            encoder.encode(&offset).unwrap();
        }
        let (bytes, _) = encoder.finish();
        let mut decoder = Decoder::new(&bytes, []);
        let download: Download = decoder.decode().unwrap();
        assert_eq!(download.id, 7);
        assert_eq!(download.url, "https://example.com/a.bin");
        assert_eq!(download.destination, "/home/user/Downloads/a.bin");
        assert_eq!(download.status, DownloadStatus::Paused);
        assert_eq!((download.downloaded_size, download.total_size), (512, Some(1024)));
        assert_eq!(download.bytes_per_second, Some(64));
        assert!(download.can_resume && !download.can_retry && !download.is_private);
        assert!(decoder.is_at_end());
    }
}
