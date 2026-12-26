/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub page-bridge message decoding: accessibility trees and deltas in shared memory, focus changes, favicons,
//! content-blocking counts, key-event results, malformed buffers, and messages outside this area.

use std::io::Write;

use libipc_rust::wire::Encoder;
use libipc_rust::{Attachment, create_anonymous_file};

use super::*;
use crate::page_bridge::a11y::{BlockedResource, ContentBlockingState};
use crate::page_bridge::favicon::{ALPHA_TYPE_UNPREMULTIPLIED, BITMAP_FORMAT_BGRX8888};

fn shm(payload: &[u8]) -> Attachment {
    let mut file = std::fs::File::from(create_anonymous_file().expect("memfd_create succeeds"));
    file.write_all(payload).expect("write succeeds");
    Attachment::from(std::os::fd::OwnedFd::from(file))
}

fn encoded<T: libipc_rust::wire::Encode>(value: &T) -> Vec<u8> {
    let mut encoder = Encoder::new();
    encoder.encode(value).unwrap();
    encoder.finish().0
}

fn node(id: i64, parent_id: i64, child_ids: Vec<i64>) -> AccessibilityNodeData {
    AccessibilityNodeData {
        id,
        parent_id,
        child_ids,
        role: "generic".to_owned(),
        ..AccessibilityNodeData::default()
    }
}

/// Encodes a message header followed by an optional anonymous buffer descriptor.
fn with_buffer(header: impl FnOnce(&mut Encoder), buffer: Option<(u64, &[u8])>) -> (Vec<u8>, Vec<Attachment>) {
    let mut encoder = Encoder::new();
    header(&mut encoder);
    let attachments = match buffer {
        Some((claimed, payload)) => {
            encoder.encode(&true).unwrap();
            encoder.encode(&claimed).unwrap();
            vec![shm(payload)]
        }
        None => {
            encoder.encode(&false).unwrap();
            Vec::new()
        }
    };
    (encoder.finish().0, attachments)
}

fn decode(id: i32, bytes: &[u8], attachments: Vec<Attachment>) -> Result<Option<PageBridgeEvent>, DecodeError> {
    decode_event(id, &mut Decoder::new(bytes, attachments))
}

#[test]
fn messages_outside_the_page_bridge_are_not_claimed() {
    assert!(decode(i32::MAX, &[], Vec::new()).unwrap().is_none());
}

#[test]
fn tree_without_a_buffer_decodes_as_an_empty_tree() {
    let (bytes, attachments) = with_buffer(
        |e| {
            e.encode(&4u64).unwrap();
            e.encode(&9u64).unwrap();
        },
        None,
    );
    match decode(hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED, &bytes, attachments)
        .unwrap()
        .unwrap()
    {
        PageBridgeEvent::AccessibilityTreeReceived { view, sequence, nodes } => {
            assert_eq!((view, sequence), (4, 9));
            assert!(nodes.is_empty());
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn delta_decodes_changed_and_removed_nodes_from_shared_memory() {
    let delta = AccessibilityTreeDelta {
        changed_nodes: vec![node(1, -1, vec![3]), node(3, 1, vec![])],
        removed_ids: vec![2],
    };
    let payload = encoded(&delta);
    let (bytes, attachments) = with_buffer(
        |e| {
            e.encode(&8u64).unwrap();
            e.encode(&5u64).unwrap();
            e.encode(&6u64).unwrap();
        },
        Some((payload.len() as u64, &payload)),
    );
    match decode(hub_client::VIEW_ACCESSIBILITY_TREE_CHANGED, &bytes, attachments)
        .unwrap()
        .unwrap()
    {
        PageBridgeEvent::AccessibilityTreeChanged {
            view,
            base_sequence,
            sequence,
            delta: got,
        } => {
            assert_eq!((view, base_sequence, sequence), (8, 5, 6));
            assert_eq!(got, delta);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn delta_without_a_buffer_is_an_empty_delta() {
    let (bytes, attachments) = with_buffer(
        |e| {
            e.encode(&8u64).unwrap();
            e.encode(&5u64).unwrap();
            e.encode(&6u64).unwrap();
        },
        None,
    );
    assert!(matches!(
        decode(hub_client::VIEW_ACCESSIBILITY_TREE_CHANGED, &bytes, attachments).unwrap().unwrap(),
        PageBridgeEvent::AccessibilityTreeChanged { delta, .. } if delta == AccessibilityTreeDelta::default()
    ));
}

#[test]
fn tree_buffer_larger_than_its_backing_file_is_rejected() {
    let payload = encoded(&vec![node(1, -1, vec![])]);
    let (bytes, attachments) = with_buffer(
        |e| {
            e.encode(&1u64).unwrap();
            e.encode(&1u64).unwrap();
        },
        Some((payload.len() as u64 + 64, &payload)),
    );
    assert!(matches!(
        decode(hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED, &bytes, attachments),
        Err(DecodeError::Attachment(_))
    ));
}

#[test]
fn tree_buffer_above_the_size_cap_is_rejected() {
    let (bytes, attachments) = with_buffer(
        |e| {
            e.encode(&1u64).unwrap();
            e.encode(&1u64).unwrap();
        },
        Some((MAX_A11Y_BUFFER_BYTES as u64 + 1, &[0; 8])),
    );
    assert!(matches!(
        decode(hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED, &bytes, attachments),
        Err(DecodeError::Attachment(_))
    ));
}

#[test]
fn truncated_tree_payload_fails_to_decode() {
    let payload = encoded(&vec![node(1, -1, vec![])]);
    let truncated = &payload[..payload.len() - 1];
    let (bytes, attachments) = with_buffer(
        |e| {
            e.encode(&1u64).unwrap();
            e.encode(&1u64).unwrap();
        },
        Some((truncated.len() as u64, truncated)),
    );
    assert!(decode(hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED, &bytes, attachments).is_err());
}

#[test]
fn focus_change_carries_view_and_node() {
    let mut encoder = Encoder::new();
    encoder.encode(&3u64).unwrap();
    encoder.encode(&-1i64).unwrap();
    let bytes = encoder.finish().0;
    assert!(matches!(
        decode(hub_client::VIEW_ACCESSIBILITY_FOCUS_CHANGED, &bytes, Vec::new())
            .unwrap()
            .unwrap(),
        PageBridgeEvent::AccessibilityFocusChanged { view: 3, node_id: -1 }
    ));
}

#[test]
fn favicon_bgrx_and_unpremultiplied_alpha_decode() {
    let mut encoder = Encoder::new();
    encoder.encode(&2u64).unwrap();
    encoder.encode(&true).unwrap();
    encoder.encode(&true).unwrap();
    encoder.encode(&2i32).unwrap();
    encoder.encode(&1i32).unwrap();
    encoder.encode(&BITMAP_FORMAT_BGRX8888).unwrap();
    encoder.encode(&ALPHA_TYPE_UNPREMULTIPLIED).unwrap();
    encoder.encode(&false).unwrap(); // icon_url
    encoder.encode_size(0).unwrap(); // redirect_sources
    let bytes = encoder.finish().0;
    match decode(
        hub_client::VIEW_FAVICON_CHANGE,
        &bytes,
        vec![shm(&[1, 2, 3, 0, 4, 5, 6, 0])],
    )
    .unwrap()
    .unwrap()
    {
        PageBridgeEvent::FaviconChanged { view, favicon } => {
            assert_eq!(view, 2);
            assert_eq!(favicon.unwrap().bgra, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn favicon_with_an_invalid_shareable_bitmap_decodes_as_absent() {
    let mut encoder = Encoder::new();
    encoder.encode(&2u64).unwrap();
    encoder.encode(&true).unwrap(); // Optional present
    encoder.encode(&false).unwrap(); // ShareableBitmap invalid
    encoder.encode(&false).unwrap();
    encoder.encode_size(0).unwrap();
    let bytes = encoder.finish().0;
    let mut decoder = Decoder::new(&bytes, []);
    assert!(matches!(
        decode_event(hub_client::VIEW_FAVICON_CHANGE, &mut decoder)
            .unwrap()
            .unwrap(),
        PageBridgeEvent::FaviconChanged { view: 2, favicon: None }
    ));
    assert!(decoder.is_at_end());
}

#[test]
fn content_blocking_change_reports_the_blocked_count() {
    let snapshot = ContentBlockingSnapshot {
        site: None,
        state: ContentBlockingState::SiteDisabled,
        blocked_resources: vec![
            BlockedResource {
                host: "ads.example".to_owned(),
                kind: "image".to_owned(),
            },
            BlockedResource {
                host: "track.example".to_owned(),
                kind: "xhr".to_owned(),
            },
        ],
    };
    let mut encoder = Encoder::new();
    encoder.encode(&6u64).unwrap();
    encoder.encode(&snapshot).unwrap();
    let bytes = encoder.finish().0;
    match decode(hub_client::VIEW_CONTENT_BLOCKING_CHANGE, &bytes, Vec::new())
        .unwrap()
        .unwrap()
    {
        PageBridgeEvent::ContentBlockingChanged { view, snapshot: got } => {
            assert_eq!(view, 6);
            assert_eq!(got.blocked_count(), 2);
            assert!(!got.is_enabled());
            assert_eq!(got, snapshot);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn content_blocking_change_with_an_unknown_state_fails() {
    let mut encoder = Encoder::new();
    encoder.encode(&6u64).unwrap();
    encoder.encode(&None::<u8>).unwrap(); // site
    encoder.encode(&9u8).unwrap(); // state
    encoder.encode_size(0).unwrap();
    let bytes = encoder.finish().0;
    assert!(decode(hub_client::VIEW_CONTENT_BLOCKING_CHANGE, &bytes, Vec::new()).is_err());
}

fn encode_key_event(encoder: &mut Encoder, event_type: u8, editing_commands: usize) {
    encoder.encode(&5u64).unwrap(); // view
    encoder.encode(&7u64).unwrap(); // input_id
    encoder.encode(&event_type).unwrap();
    encoder.encode(&0x41u8).unwrap(); // key
    encoder.encode(&1u32).unwrap(); // modifiers
    encoder.encode(&u32::from('a')).unwrap();
    encoder.encode(&true).unwrap(); // repeat
    encoder.encode(&true).unwrap(); // should_insert_text
    encoder.encode(&false).unwrap(); // async_scroll_performed_default_action
    encoder.encode(&Some(3u64)).unwrap();
    encoder.encode(&7u64).unwrap(); // id
    encoder.encode_size(editing_commands).unwrap();
    for _ in 0..editing_commands {
        encoder.encode(&1u8).unwrap();
        encoder.encode(&true).unwrap();
    }
    encoder.encode(&true).unwrap(); // native_editing_binding_resolved
    encoder.encode(&0x41u8).unwrap();
    encoder.encode(&0x41u8).unwrap();
}

#[test]
fn key_up_events_with_several_editing_commands_decode_fully() {
    let mut encoder = Encoder::new();
    encode_key_event(&mut encoder, 1, 3);
    let bytes = encoder.finish().0;
    let mut decoder = Decoder::new(&bytes, []);
    match decode_event(hub_client::VIEW_FINISH_HANDLING_KEY_EVENT, &mut decoder)
        .unwrap()
        .unwrap()
    {
        PageBridgeEvent::FinishHandlingKeyEvent {
            view,
            input_id,
            key_event,
            async_scroll_performed_default_action,
        } => {
            assert!(decoder.is_at_end());
            assert_eq!((view, input_id), (5, 7));
            assert!(!key_event.is_down);
            assert_eq!(
                (key_event.key, key_event.modifiers, key_event.code_point),
                (0x41, 1, 0x61)
            );
            assert!(key_event.repeat && key_event.should_insert_text);
            assert!(!async_scroll_performed_default_action);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn key_event_with_an_unknown_type_fails() {
    let mut encoder = Encoder::new();
    encode_key_event(&mut encoder, 2, 0);
    let bytes = encoder.finish().0;
    assert!(matches!(
        decode(hub_client::VIEW_FINISH_HANDLING_KEY_EVENT, &bytes, Vec::new()),
        Err(DecodeError::InvalidValue("Web::KeyEvent::Type"))
    ));
}

#[test]
fn truncated_messages_fail_instead_of_panicking() {
    for id in [
        hub_client::VIEW_ACCESSIBILITY_TREE_RECEIVED,
        hub_client::VIEW_ACCESSIBILITY_TREE_CHANGED,
        hub_client::VIEW_ACCESSIBILITY_FOCUS_CHANGED,
        hub_client::VIEW_FAVICON_CHANGE,
        hub_client::VIEW_CONTENT_BLOCKING_CHANGE,
        hub_client::VIEW_LOAD_START,
        hub_client::VIEW_LOAD_FINISH,
        hub_client::VIEW_URL_CHANGE,
        hub_client::VIEW_TITLE_CHANGE,
        hub_client::VIEW_FINISH_HANDLING_KEY_EVENT,
    ] {
        assert!(decode(id, &[1, 2, 3], Vec::new()).is_err(), "message {id}");
    }
}
