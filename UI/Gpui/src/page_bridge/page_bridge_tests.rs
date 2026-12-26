/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Per-view page-bridge state: the favicon cache and fallback, the content-blocking count, and view removal.

use super::*;
use crate::page_bridge::a11y::{BlockedResource, ContentBlockingState};

fn snapshot(blocked: usize, state: ContentBlockingState) -> ContentBlockingSnapshot {
    ContentBlockingSnapshot {
        site: Some("news.example".to_owned()),
        state,
        blocked_resources: (0..blocked)
            .map(|i| BlockedResource {
                host: format!("tracker{i}.example"),
                kind: "script".to_owned(),
            })
            .collect(),
    }
}

fn icon(fill: u8) -> FaviconBitmap {
    FaviconBitmap {
        width: 1,
        height: 1,
        bgra: vec![fill; 4],
    }
}

#[test]
fn favicon_cache_is_per_view_and_falls_back_to_none() {
    let mut state = PageBridgeState::new();
    assert!(state.favicon(1).is_none(), "unknown views have no favicon");
    state.favicons.insert(1, Some(icon(1)));
    state.favicons.insert(2, None);
    assert_eq!(state.favicon(1), Some(&icon(1)));
    assert!(state.favicon(2).is_none(), "a page without a favicon uses the fallback");
    state.favicons.insert(1, Some(icon(9)));
    assert_eq!(
        state.favicon(1),
        Some(&icon(9)),
        "a newer favicon replaces the cached one"
    );
}

#[test]
fn blocked_count_counts_blocked_resources_per_view() {
    let mut state = PageBridgeState::new();
    assert_eq!(state.blocked_count(1), 0);
    state
        .content_blocking
        .insert(1, snapshot(3, ContentBlockingState::Enabled));
    state
        .content_blocking
        .insert(2, snapshot(0, ContentBlockingState::Enabled));
    assert_eq!(state.blocked_count(1), 3);
    assert_eq!(state.blocked_count(2), 0);
}

#[test]
fn content_blocking_enabled_states() {
    for (blocking_state, enabled) in [
        (ContentBlockingState::Unavailable, false),
        (ContentBlockingState::Disabled, false),
        (ContentBlockingState::SiteDisabled, false),
        (ContentBlockingState::Enabled, true),
        (ContentBlockingState::NoRules, true),
    ] {
        assert_eq!(snapshot(0, blocking_state).is_enabled(), enabled, "{blocking_state:?}");
    }
}

#[test]
fn remove_view_drops_its_tree_favicon_and_blocking_state_only() {
    let mut state = PageBridgeState::new();
    for view in [1, 2] {
        state
            .trees
            .update_tree(view, vec![a11y::AccessibilityNodeData::default()], 1);
        state.favicons.insert(view, Some(icon(view as u8)));
        state
            .content_blocking
            .insert(view, snapshot(2, ContentBlockingState::Enabled));
    }
    state.remove_view(1);
    assert!(state.trees.tree(1).is_none());
    assert!(state.favicon(1).is_none());
    assert_eq!(state.blocked_count(1), 0);
    assert!(state.trees.tree(2).is_some());
    assert_eq!(state.favicon(2), Some(&icon(2)));
    assert_eq!(state.blocked_count(2), 2);
}
