/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub messages for the page bridge: accessibility trees, favicons, content blocking, and lifecycle events.

use anyhow::{Context, anyhow, ensure};
use libipc_rust::wire::{ByteString, DecodeError, Decoder, File, MessageHeader, Utf16String};

use super::{Area, HubEvent, Inbox};
use crate::contract::FaviconBitmap;
use crate::hub::codecs::view_state::Url;
use crate::hub::codecs::{self, NewViewRequest};
use crate::hub::{Hub, Message, hub_client, hub_server, lock};
use crate::page_bridge::a11y::{
    AccessibilityActionValue, AccessibilityNodeData, AccessibilityTreeDelta, ContentBlockingSnapshot,
};
use crate::page_bridge::favicon::{decode_shareable_bitmap_to_favicon, read_shared_memory_fd};
use crate::types::{KeyEvent, Size, ViewId, ViewState};

/// Upper bound on an encoded accessibility tree or delta shared-memory buffer (256 MiB).
const MAX_A11Y_BUFFER_BYTES: usize = 256 * 1024 * 1024;

/// `WebView::BypassCache`
const BYPASS_CACHE_YES: bool = true;
/// `WebView::IsPrivate::Yes`
const IS_PRIVATE_YES: u8 = 1;
/// `WebView::ViewImplementation::ScreenshotType` (unscoped enum class -> `i32`).
const SCREENSHOT_TYPE_VISIBLE: i32 = 0;
const SCREENSHOT_TYPE_FULL: i32 = 1;

#[allow(dead_code)]
#[derive(Debug)]
pub enum PageBridgeEvent {
    /// The DevTools server listens on this port of this machine.
    DevtoolsEnabled(u16),
    DevtoolsDisabled,
    AccessibilityTreeReceived {
        view: ViewId,
        sequence: u64,
        nodes: Vec<AccessibilityNodeData>,
    },
    AccessibilityTreeChanged {
        view: ViewId,
        base_sequence: u64,
        sequence: u64,
        delta: AccessibilityTreeDelta,
    },
    AccessibilityFocusChanged {
        view: ViewId,
        node_id: i64,
    },
    FaviconChanged {
        view: ViewId,
        favicon: Option<FaviconBitmap>,
    },
    ContentBlockingChanged {
        view: ViewId,
        snapshot: ContentBlockingSnapshot,
    },
    LoadStart {
        view: ViewId,
    },
    LoadFinish {
        view: ViewId,
        url: String,
    },
    UrlChanged {
        view: ViewId,
        url: String,
    },
    TitleChanged {
        view: ViewId,
        title: String,
    },
    NavigationLoadStart {
        view: ViewId,
        url: String,
    },
    NavigationLoadFinish {
        view: ViewId,
        url: String,
    },
    FinishHandlingKeyEvent {
        view: ViewId,
        input_id: u64,
        key_event: KeyEvent,
        async_scroll_performed_default_action: bool,
    },
    PerformanceStats {
        view: ViewId,
        memory_bytes: Option<u64>,
        peak_memory_bytes: Option<u64>,
    },
}

impl From<PageBridgeEvent> for HubEvent {
    fn from(event: PageBridgeEvent) -> Self {
        Self::PageBridge(event)
    }
}

fn decode_url_string(decoder: &mut Decoder<'_>) -> Result<String, DecodeError> {
    let url: Url = decoder.decode()?;
    Ok(String::from_utf8_lossy(&url.serialization.0).into_owned())
}

fn decode_anonymous_buffer_bytes(decoder: &mut Decoder<'_>) -> Result<Vec<u8>, DecodeError> {
    if !decoder.decode::<bool>()? {
        return Ok(Vec::new());
    }
    let claimed_size: u64 = decoder.decode()?;
    let File(fd) = decoder.decode()?;
    read_shared_memory_fd(&fd, claimed_size, MAX_A11Y_BUFFER_BYTES)
        .map_err(|error| DecodeError::Attachment(error.to_string()))
}

fn decode_encoded_a11y_tree(decoder: &mut Decoder<'_>) -> Result<Vec<AccessibilityNodeData>, DecodeError> {
    let bytes = decode_anonymous_buffer_bytes(decoder)?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    Decoder::new(&bytes, []).decode()
}

fn decode_encoded_a11y_delta(decoder: &mut Decoder<'_>) -> Result<AccessibilityTreeDelta, DecodeError> {
    let bytes = decode_anonymous_buffer_bytes(decoder)?;
    if bytes.is_empty() {
        return Ok(AccessibilityTreeDelta::default());
    }
    Decoder::new(&bytes, []).decode()
}

pub(super) fn decode_optional_favicon(decoder: &mut Decoder<'_>) -> Result<Option<FaviconBitmap>, DecodeError> {
    if !decoder.decode::<bool>()? {
        return Ok(None);
    }
    if !decoder.decode::<bool>()? {
        return Ok(None);
    }
    let File(fd) = decoder.decode()?;
    let size: Size = decoder.decode()?;
    let format: u32 = decoder.decode()?;
    let alpha_type: u32 = decoder.decode()?;
    let favicon = decode_shareable_bitmap_to_favicon(fd, size.width, size.height, format, alpha_type)
        .map_err(|_| DecodeError::InvalidValue("favicon shareable bitmap"))?;
    Ok(Some(favicon))
}

/// Decodes a `Web::KeyEvent` matching `Libraries/LibWebCommon/Page/InputEvent.ipc`.
fn decode_key_event(decoder: &mut Decoder<'_>) -> Result<(KeyEvent, bool), DecodeError> {
    let event_type: u8 = decoder.decode()?;
    let is_down = match event_type {
        0 => true,
        1 => false,
        _ => return Err(DecodeError::InvalidValue("Web::KeyEvent::Type")),
    };
    let key: u8 = decoder.decode()?;
    let modifiers: u32 = decoder.decode()?;
    let code_point: u32 = decoder.decode()?;
    let repeat: bool = decoder.decode()?;
    let should_insert_text: bool = decoder.decode()?;
    let async_scroll_performed_default_action: bool = decoder.decode()?;
    let _user_input_scroll_count_with_nothing_to_scroll: Option<u64> = decoder.decode()?;
    let _id: u64 = decoder.decode()?;
    let editing_command_count = decoder.decode_size()?;
    for _ in 0..editing_command_count {
        let _command_type: u8 = decoder.decode()?;
        let _extend_selection: bool = decoder.decode()?;
    }
    let _native_editing_binding_resolved: bool = decoder.decode()?;
    let _physical_key: u8 = decoder.decode()?;
    let _unmodified_key: u8 = decoder.decode()?;
    Ok((
        KeyEvent {
            is_down,
            key,
            modifiers: modifiers as u8,
            code_point,
            repeat,
            should_insert_text,
        },
        async_scroll_performed_default_action,
    ))
}

fn decode_event(message_id: i32, decoder: &mut Decoder<'_>) -> Result<Option<PageBridgeEvent>, DecodeError> {
    let event = match message_id {
        hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED => {
            let view = decoder.decode()?;
            let sequence = decoder.decode()?;
            let nodes = decode_encoded_a11y_tree(decoder)?;
            PageBridgeEvent::AccessibilityTreeReceived { view, sequence, nodes }
        }
        hub_client::VIEW_ACCESSIBILITY_TREE_CHANGED => {
            let view = decoder.decode()?;
            let base_sequence = decoder.decode()?;
            let sequence = decoder.decode()?;
            let delta = decode_encoded_a11y_delta(decoder)?;
            PageBridgeEvent::AccessibilityTreeChanged {
                view,
                base_sequence,
                sequence,
                delta,
            }
        }
        hub_client::VIEW_ACCESSIBILITY_FOCUS_CHANGED => PageBridgeEvent::AccessibilityFocusChanged {
            view: decoder.decode()?,
            node_id: decoder.decode()?,
        },
        hub_client::VIEW_FAVICON_CHANGE => {
            let view = decoder.decode()?;
            let favicon = decode_optional_favicon(decoder)?;
            let _icon_url: Option<Url> = decoder.decode()?;
            let _redirect_sources: Vec<Url> = decoder.decode()?;
            PageBridgeEvent::FaviconChanged { view, favicon }
        }
        hub_client::VIEW_CONTENT_BLOCKING_CHANGE => PageBridgeEvent::ContentBlockingChanged {
            view: decoder.decode()?,
            snapshot: decoder.decode()?,
        },
        hub_client::VIEW_LOAD_START => PageBridgeEvent::LoadStart {
            view: decoder.decode()?,
        },
        hub_client::VIEW_LOAD_FINISH => PageBridgeEvent::LoadFinish {
            view: decoder.decode()?,
            url: decode_url_string(decoder)?,
        },
        hub_client::VIEW_URL_CHANGE => PageBridgeEvent::UrlChanged {
            view: decoder.decode()?,
            url: decode_url_string(decoder)?,
        },
        hub_client::VIEW_TITLE_CHANGE => PageBridgeEvent::TitleChanged {
            view: decoder.decode()?,
            title: decoder.decode::<Utf16String>()?.to_string_lossy(),
        },
        hub_client::VIEW_NAVIGATION_LOAD_START => PageBridgeEvent::NavigationLoadStart {
            view: decoder.decode()?,
            url: decode_url_string(decoder)?,
        },
        hub_client::VIEW_NAVIGATION_LOAD_FINISH => PageBridgeEvent::NavigationLoadFinish {
            view: decoder.decode()?,
            url: decode_url_string(decoder)?,
        },
        hub_client::VIEW_FINISH_HANDLING_KEY_EVENT => {
            let view = decoder.decode()?;
            let input_id = decoder.decode()?;
            let (key_event, async_scroll_performed_default_action) = decode_key_event(decoder)?;
            PageBridgeEvent::FinishHandlingKeyEvent {
                view,
                input_id,
                key_event,
                async_scroll_performed_default_action,
            }
        }
        hub_client::VIEW_PERFORMANCE_STATS => {
            let view = decoder.decode()?;
            let _cpu_percent: Option<f64> = decoder.decode()?;
            let memory_bytes: Option<u64> = decoder.decode()?;
            let peak_memory_bytes: Option<u64> = decoder.decode()?;
            let _download_bps: u64 = decoder.decode()?;
            let _upload_bps: u64 = decoder.decode()?;
            let _fps: Option<f64> = decoder.decode()?;
            let _cpu_history: Vec<f64> = decoder.decode()?;
            let _shared: u32 = decoder.decode()?;
            PageBridgeEvent::PerformanceStats {
                view,
                memory_bytes,
                peak_memory_bytes,
            }
        }
        hub_client::APP_DID_ENABLE_DEVTOOLS => PageBridgeEvent::DevtoolsEnabled(decoder.decode()?),
        hub_client::APP_DID_DISABLE_DEVTOOLS => PageBridgeEvent::DevtoolsDisabled,
        _ => return Ok(None),
    };
    Ok(Some(event))
}

#[derive(Default)]
pub(super) struct PageBridge;

impl Area for PageBridge {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        let Some(event) = decode_event(message_id, decoder)? else {
            return Ok(false);
        };
        inbox.emit(event);
        Ok(true)
    }
}

#[allow(dead_code)]
impl Hub {
    pub fn request_accessibility_tree(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::VIEW_REQUEST_ACCESSIBILITY_TREE).with(&view));
    }

    pub fn perform_accessibility_action(
        &self,
        view: ViewId,
        node_id: i64,
        action: &str,
        value: AccessibilityActionValue,
    ) {
        self.post(
            Message::to_hub(hub_server::VIEW_PERFORM_ACCESSIBILITY_ACTION)
                .with(&view)
                .with(&node_id)
                .with(action)
                .with(&value),
        );
    }

    pub fn update_settings(&self, change_id: u64, changes_json: &str) {
        self.post(
            Message::to_hub(hub_server::UPDATE_SETTINGS)
                .with(&change_id)
                .with(changes_json),
        );
    }

    pub fn set_private_force_dark_for_host(&self, host: &str, enabled: Option<bool>) {
        self.post(
            Message::to_hub(hub_server::SET_PRIVATE_FORCE_DARK_FOR_HOST)
                .with(host)
                .with(&enabled),
        );
    }

    pub fn set_scripting_enabled(&self, enabled: bool) {
        self.post(Message::to_hub(hub_server::SET_SCRIPTING_ENABLED).with(&enabled));
    }

    pub fn set_blocks_pop_ups(&self, blocks: bool) {
        self.post(Message::to_hub(hub_server::SET_BLOCKS_POP_UPS).with(&blocks));
    }

    pub fn toggle_devtools_enabled(&self) {
        self.post(Message::to_hub(hub_server::TOGGLE_DEVTOOLS_ENABLED));
    }

    pub fn launch_devtools_client(&self) {
        self.post(Message::to_hub(hub_server::LAUNCH_DEVTOOLS_CLIENT));
    }

    pub fn stop_loading(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::VIEW_STOP_LOADING).with(&view));
    }

    pub fn reload_bypass_cache(&self, view: ViewId) {
        self.post(
            Message::to_hub(hub_server::VIEW_RELOAD)
                .with(&view)
                .with(&BYPASS_CACHE_YES),
        );
    }

    pub fn get_source(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::VIEW_GET_SOURCE).with(&view));
    }

    pub fn load_html(&self, view: ViewId, html: &str) {
        self.post(Message::to_hub(hub_server::VIEW_LOAD_HTML).with(&view).with(html));
    }

    pub fn take_and_save_screenshot(&self, view: ViewId, full_page: bool) {
        let screenshot_type = if full_page {
            SCREENSHOT_TYPE_FULL
        } else {
            SCREENSHOT_TYPE_VISIBLE
        };
        self.post(
            Message::to_hub(hub_server::VIEW_TAKE_AND_SAVE_SCREENSHOT)
                .with(&view)
                .with(&screenshot_type),
        );
    }

    /// Requests a live frame snapshot of `view` from the Hub (works for both GPU DMA-BUF and CPU views)
    /// and downsamples it to a thumbnail bitmap up to `max_width` pixels wide in BGRA8888 order.
    pub fn take_frame_snapshot(&self, view: ViewId, max_width: u32) -> anyhow::Result<Option<FaviconBitmap>> {
        const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
        let response = self.call(
            hub_server::VIEW_TAKE_FRAME_SNAPSHOT,
            hub_server::VIEW_TAKE_FRAME_SNAPSHOT_RESPONSE,
            |message| message.with(&view),
        )?;
        let (bytes, attachments) = response.into_parts();
        let mut decoder = Decoder::new(&bytes.bytes()[MessageHeader::SIZE..], attachments);
        if !decoder.decode::<bool>().map_err(|e| anyhow!("snapshot flag: {e:?}"))? {
            return Ok(None);
        }
        if !decoder
            .decode::<bool>()
            .map_err(|e| anyhow!("snapshot bitmap flag: {e:?}"))?
        {
            return Ok(None);
        }
        let File(fd) = decoder.decode().map_err(|e| anyhow!("snapshot fd: {e:?}"))?;
        let size: Size = decoder.decode().map_err(|e| anyhow!("snapshot size: {e:?}"))?;
        let format: u32 = decoder.decode().map_err(|e| anyhow!("snapshot format: {e:?}"))?;
        let _alpha_type: u32 = decoder.decode().map_err(|e| anyhow!("snapshot alpha: {e:?}"))?;
        if size.width <= 0 || size.height <= 0 {
            return Ok(None);
        }
        let src_w = size.width as u32;
        let src_h = size.height as u32;
        let expected = u64::from(src_w)
            .checked_mul(u64::from(src_h))
            .and_then(|p| p.checked_mul(4))
            .ok_or_else(|| anyhow!("snapshot dimensions overflow"))?;
        if expected > MAX_SNAPSHOT_BYTES as u64 {
            return Ok(None);
        }
        let raw = read_shared_memory_fd(&fd, expected, MAX_SNAPSHOT_BYTES)?;
        let target_w = max_width.max(32).min(src_w);
        let target_h = ((u64::from(src_h) * u64::from(target_w)) / u64::from(src_w)).max(1) as u32;
        let mut bgra = Vec::with_capacity((target_w as usize) * (target_h as usize) * 4);
        let is_rgb = matches!(format, 2 | 3); // RGBX8888 / RGBA8888
        for ty in 0..target_h {
            let sy = ((u64::from(ty) * u64::from(src_h)) / u64::from(target_h)) as usize;
            for tx in 0..target_w {
                let sx = ((u64::from(tx) * u64::from(src_w)) / u64::from(target_w)) as usize;
                let off = (sy * src_w as usize + sx) * 4;
                if let Some(px) = raw.get(off..off + 4) {
                    if is_rgb {
                        bgra.extend_from_slice(&[px[2], px[1], px[0], 0xff]);
                    } else {
                        bgra.extend_from_slice(&[px[0], px[1], px[2], 0xff]);
                    }
                }
            }
        }
        Ok(Some(FaviconBitmap {
            width: target_w,
            height: target_h,
            bgra,
        }))
    }

    pub fn request_selected_text(&self, view: ViewId) -> anyhow::Result<String> {
        let response = self.call(
            hub_server::VIEW_REQUEST_SELECTED_TEXT,
            hub_server::VIEW_REQUEST_SELECTED_TEXT_RESPONSE,
            |message| message.with(&view),
        )?;
        let ByteString(bytes) = Decoder::new(&response.bytes()[MessageHeader::SIZE..], [])
            .decode()
            .map_err(|error| anyhow!("selected text response does not decode: {error:?}"))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub fn create_private_view(&self, scale: f64, frames_per_second: f64) -> anyhow::Result<(ViewId, ViewState)> {
        let request = NewViewRequest {
            is_private: IS_PRIVATE_YES,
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
        let malformed = |error: DecodeError| anyhow!("the new private view does not decode: {error:?}");
        let view: ViewId = decoder.decode().map_err(malformed)?;
        ensure!(view != 0, "the Hub could not open a private page");
        lock(&self.0.views).push(view);
        Ok((view, decoder.decode().map_err(malformed)?))
    }
}

#[cfg(test)]
mod page_bridge_tests;

#[cfg(test)]
mod tests {
    use std::io::Write;

    use libipc_rust::Attachment;
    use libipc_rust::create_anonymous_file;
    use libipc_rust::wire::Encoder;

    use super::*;
    use crate::page_bridge::a11y::{
        AccessibilityNodeDetails, AccessibilityTextGeometry, AccessibilityTextStyle, BlockedResource,
        ContentBlockingState,
    };
    use crate::page_bridge::favicon::{ALPHA_TYPE_PREMULTIPLIED, BITMAP_FORMAT_BGRA8888, BITMAP_FORMAT_RGBA8888};

    fn make_shm_attachment(payload: &[u8]) -> Attachment {
        let mut file = std::fs::File::from(create_anonymous_file().expect("memfd_create succeeds"));
        file.write_all(payload).expect("write succeeds");
        Attachment::from(std::os::fd::OwnedFd::from(file))
    }

    fn encode_url(encoder: &mut Encoder, url: &str) {
        encoder.encode(&ByteString(url.as_bytes().to_vec())).unwrap();
        encoder.encode(&None::<u8>).unwrap(); // blob_url_entry: None
    }

    #[test]
    fn decodes_encoded_accessibility_tree_and_delta_from_shm() {
        let sample_node = AccessibilityNodeData {
            id: 1,
            parent_id: -1,
            child_ids: vec![2],
            role: "document".to_owned(),
            name: "Doc".to_owned(),
            details: Some(AccessibilityNodeDetails {
                url: "https://example.com".to_owned(),
                ..AccessibilityNodeDetails::default()
            }),
            text_style: Some(AccessibilityTextStyle {
                font_family: "monospace".to_owned(),
                ..AccessibilityTextStyle::default()
            }),
            text_geometry: Some(AccessibilityTextGeometry::from_lines(
                &[0],
                &[0],
                &[16],
                &[24],
                &[(0, 0), (8, 0), (16, 0)],
            )),
            ..AccessibilityNodeData::default()
        };

        // Full tree
        let mut shm_enc = Encoder::new();
        shm_enc.encode(&vec![sample_node.clone()]).unwrap();
        let (shm_bytes, _) = shm_enc.finish();
        let mut msg_enc = Encoder::new();
        msg_enc.encode(&10u64).unwrap(); // view_id
        msg_enc.encode(&3u64).unwrap(); // sequence
        msg_enc.encode(&true).unwrap(); // buffer valid
        msg_enc.encode(&(shm_bytes.len() as u64)).unwrap();
        let (msg_bytes, _) = msg_enc.finish();

        let mut decoder = Decoder::new(&msg_bytes, [make_shm_attachment(&shm_bytes)]);
        let event = decode_event(hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED, &mut decoder)
            .unwrap()
            .unwrap();
        match event {
            PageBridgeEvent::AccessibilityTreeReceived { view, sequence, nodes } => {
                assert_eq!((view, sequence), (10, 3));
                assert_eq!(nodes, vec![sample_node.clone()]);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Delta
        let delta = AccessibilityTreeDelta {
            changed_nodes: vec![sample_node],
            removed_ids: vec![9],
        };
        let mut d_shm_enc = Encoder::new();
        d_shm_enc.encode(&delta).unwrap();
        let (d_shm_bytes, _) = d_shm_enc.finish();
        let mut d_msg_enc = Encoder::new();
        d_msg_enc.encode(&10u64).unwrap(); // view_id
        d_msg_enc.encode(&3u64).unwrap(); // base_sequence
        d_msg_enc.encode(&4u64).unwrap(); // sequence
        d_msg_enc.encode(&true).unwrap(); // buffer valid
        d_msg_enc.encode(&(d_shm_bytes.len() as u64)).unwrap();
        let (d_msg_bytes, _) = d_msg_enc.finish();

        let mut d_decoder = Decoder::new(&d_msg_bytes, [make_shm_attachment(&d_shm_bytes)]);
        let d_event = decode_event(hub_client::VIEW_ACCESSIBILITY_TREE_CHANGED, &mut d_decoder)
            .unwrap()
            .unwrap();
        match d_event {
            PageBridgeEvent::AccessibilityTreeChanged {
                view,
                base_sequence,
                sequence,
                delta: decoded_delta,
            } => {
                assert_eq!((view, base_sequence, sequence), (10, 3, 4));
                assert_eq!(decoded_delta, delta);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Oversized claimed buffer must be rejected.
        let mut bad_enc = Encoder::new();
        bad_enc.encode(&10u64).unwrap();
        bad_enc.encode(&1u64).unwrap();
        bad_enc.encode(&true).unwrap();
        bad_enc.encode(&((MAX_A11Y_BUFFER_BYTES as u64) + 1)).unwrap();
        let (bad_bytes, _) = bad_enc.finish();
        let mut bad_dec = Decoder::new(&bad_bytes, [make_shm_attachment(&[0; 16])]);
        assert!(decode_event(hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED, &mut bad_dec).is_err());

        // Truncated backing file (claims 128 bytes, provides 8).
        let mut trunc_enc = Encoder::new();
        trunc_enc.encode(&10u64).unwrap();
        trunc_enc.encode(&1u64).unwrap();
        trunc_enc.encode(&true).unwrap();
        trunc_enc.encode(&128u64).unwrap();
        let (trunc_bytes, _) = trunc_enc.finish();
        let mut trunc_dec = Decoder::new(&trunc_bytes, [make_shm_attachment(&[0; 8])]);
        assert!(decode_event(hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED, &mut trunc_dec).is_err());
    }

    #[test]
    fn decodes_favicon_change_with_and_without_bitmap() {
        // RGBA pixel -> BGRA conversion, skipping icon_url and redirect_sources.
        let rgba_pixels = [200u8, 100, 50, 255];
        let mut enc = Encoder::new();
        enc.encode(&7u64).unwrap();
        enc.encode(&true).unwrap(); // Optional present
        enc.encode(&true).unwrap(); // ShareableBitmap valid
        enc.encode(&1i32).unwrap(); // width
        enc.encode(&1i32).unwrap(); // height
        enc.encode(&BITMAP_FORMAT_RGBA8888).unwrap();
        enc.encode(&ALPHA_TYPE_PREMULTIPLIED).unwrap();
        enc.encode(&true).unwrap(); // icon_url present
        encode_url(&mut enc, "https://example.com/favicon.ico");
        enc.encode_size(1).unwrap(); // redirect_sources count
        encode_url(&mut enc, "https://example.com/old.ico");
        let (bytes, _) = enc.finish();

        let mut decoder = Decoder::new(&bytes, [make_shm_attachment(&rgba_pixels)]);
        let event = decode_event(hub_client::VIEW_FAVICON_CHANGE, &mut decoder)
            .unwrap()
            .unwrap();
        assert!(decoder.is_at_end());
        match event {
            PageBridgeEvent::FaviconChanged { view, favicon } => {
                assert_eq!(view, 7);
                let bitmap = favicon.unwrap();
                assert_eq!((bitmap.width, bitmap.height), (1, 1));
                assert_eq!(bitmap.bgra, vec![50, 100, 200, 255]);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Absent optional favicon.
        let mut none_enc = Encoder::new();
        none_enc.encode(&7u64).unwrap();
        none_enc.encode(&false).unwrap();
        none_enc.encode(&false).unwrap();
        none_enc.encode_size(0).unwrap();
        let (none_bytes, _) = none_enc.finish();
        let mut none_dec = Decoder::new(&none_bytes, []);
        match decode_event(hub_client::VIEW_FAVICON_CHANGE, &mut none_dec)
            .unwrap()
            .unwrap()
        {
            PageBridgeEvent::FaviconChanged { view, favicon } => {
                assert_eq!(view, 7);
                assert!(favicon.is_none());
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Corrupt favicon size mismatch fails decoding.
        let mut bad_enc = Encoder::new();
        bad_enc.encode(&7u64).unwrap();
        bad_enc.encode(&true).unwrap();
        bad_enc.encode(&true).unwrap();
        bad_enc.encode(&2i32).unwrap();
        bad_enc.encode(&2i32).unwrap();
        bad_enc.encode(&BITMAP_FORMAT_BGRA8888).unwrap();
        bad_enc.encode(&ALPHA_TYPE_PREMULTIPLIED).unwrap();
        bad_enc.encode(&false).unwrap();
        bad_enc.encode_size(0).unwrap();
        let (bad_bytes, _) = bad_enc.finish();
        let mut bad_dec = Decoder::new(&bad_bytes, [make_shm_attachment(&[0; 4])]);
        assert!(decode_event(hub_client::VIEW_FAVICON_CHANGE, &mut bad_dec).is_err());
    }

    #[test]
    fn decodes_content_blocking_lifecycle_and_finish_key_events() {
        // Content blocking change.
        let snapshot = ContentBlockingSnapshot {
            site: Some("news.example".to_owned()),
            state: ContentBlockingState::Enabled,
            blocked_resources: vec![BlockedResource {
                host: "tracker.example".to_owned(),
                kind: "script".to_owned(),
            }],
        };
        let mut cb_enc = Encoder::new();
        cb_enc.encode(&5u64).unwrap();
        cb_enc.encode(&snapshot).unwrap();
        let (cb_bytes, _) = cb_enc.finish();
        match decode_event(
            hub_client::VIEW_CONTENT_BLOCKING_CHANGE,
            &mut Decoder::new(&cb_bytes, []),
        )
        .unwrap()
        .unwrap()
        {
            PageBridgeEvent::ContentBlockingChanged { view, snapshot: got } => {
                assert_eq!(view, 5);
                assert_eq!(got, snapshot);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Focus changed.
        let mut f_enc = Encoder::new();
        f_enc.encode(&5u64).unwrap();
        f_enc.encode(&42i64).unwrap();
        let (f_bytes, _) = f_enc.finish();
        match decode_event(
            hub_client::VIEW_ACCESSIBILITY_FOCUS_CHANGED,
            &mut Decoder::new(&f_bytes, []),
        )
        .unwrap()
        .unwrap()
        {
            PageBridgeEvent::AccessibilityFocusChanged { view, node_id } => {
                assert_eq!((view, node_id), (5, 42));
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Lifecycle events.
        let mut ls_enc = Encoder::new();
        ls_enc.encode(&5u64).unwrap();
        let (ls_bytes, _) = ls_enc.finish();
        assert!(matches!(
            decode_event(hub_client::VIEW_LOAD_START, &mut Decoder::new(&ls_bytes, []))
                .unwrap()
                .unwrap(),
            PageBridgeEvent::LoadStart { view: 5 }
        ));

        for (msg_id, expected_url) in [
            (hub_client::VIEW_LOAD_FINISH, "https://a.example/done"),
            (hub_client::VIEW_URL_CHANGE, "https://a.example/url"),
            (hub_client::VIEW_NAVIGATION_LOAD_START, "https://a.example/nav-start"),
            (hub_client::VIEW_NAVIGATION_LOAD_FINISH, "https://a.example/nav-finish"),
        ] {
            let mut enc = Encoder::new();
            enc.encode(&5u64).unwrap();
            encode_url(&mut enc, expected_url);
            let (bytes, _) = enc.finish();
            let ev = decode_event(msg_id, &mut Decoder::new(&bytes, [])).unwrap().unwrap();
            match ev {
                PageBridgeEvent::LoadFinish { url, .. }
                | PageBridgeEvent::UrlChanged { url, .. }
                | PageBridgeEvent::NavigationLoadStart { url, .. }
                | PageBridgeEvent::NavigationLoadFinish { url, .. } => assert_eq!(url, expected_url),
                other => panic!("unexpected event: {other:?}"),
            }
        }

        let mut t_enc = Encoder::new();
        t_enc.encode(&5u64).unwrap();
        t_enc.encode(&Utf16String::from("Hello 世界")).unwrap();
        let (t_bytes, _) = t_enc.finish();
        match decode_event(hub_client::VIEW_TITLE_CHANGE, &mut Decoder::new(&t_bytes, []))
            .unwrap()
            .unwrap()
        {
            PageBridgeEvent::TitleChanged { view, title } => {
                assert_eq!((view, title.as_str()), (5, "Hello 世界"));
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // FinishHandlingKeyEvent with 1 editing command.
        let mut k_enc = Encoder::new();
        k_enc.encode(&5u64).unwrap(); // view
        k_enc.encode(&99u64).unwrap(); // input_id
        k_enc.encode(&0u8).unwrap(); // KeyDown
        k_enc.encode(&0x28u8).unwrap(); // Key_Down
        k_enc.encode(&2u32).unwrap(); // Mod_Ctrl
        k_enc.encode(&0u32).unwrap(); // code_point
        k_enc.encode(&false).unwrap(); // repeat
        k_enc.encode(&false).unwrap(); // should_insert_text
        k_enc.encode(&true).unwrap(); // async_scroll_performed_default_action
        k_enc.encode(&None::<u64>).unwrap(); // user_input_scroll_count_with_nothing_to_scroll
        k_enc.encode(&99u64).unwrap(); // id
        k_enc.encode_size(1).unwrap(); // editing_commands
        k_enc.encode(&5u8).unwrap(); // MoveDown
        k_enc.encode(&false).unwrap(); // extend_selection
        k_enc.encode(&false).unwrap(); // native_editing_binding_resolved
        k_enc.encode(&0x28u8).unwrap(); // physical_key
        k_enc.encode(&0x28u8).unwrap(); // unmodified_key
        let (k_bytes, _) = k_enc.finish();
        let mut k_dec = Decoder::new(&k_bytes, []);
        match decode_event(hub_client::VIEW_FINISH_HANDLING_KEY_EVENT, &mut k_dec)
            .unwrap()
            .unwrap()
        {
            PageBridgeEvent::FinishHandlingKeyEvent {
                view,
                input_id,
                key_event,
                async_scroll_performed_default_action,
            } => {
                assert!(k_dec.is_at_end());
                assert_eq!((view, input_id), (5, 99));
                assert!(key_event.is_down);
                assert_eq!((key_event.key, key_event.modifiers), (0x28, 2));
                assert!(async_scroll_performed_default_action);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
