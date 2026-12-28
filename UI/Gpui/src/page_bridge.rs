/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Page interaction bridge: hints, caret mode, accessibility tree, favicons, scrolling, and engine settings sync.

#![allow(dead_code, unused_imports)]

pub mod a11y;
pub mod caret;
pub mod favicon;
pub mod hints;
pub mod scroll;
pub mod settings_sync;

#[cfg(test)]
mod page_bridge_tests;

use std::collections::HashMap;

pub use a11y::{
    A11yElement, A11yTree, A11yTreeStore, AccessibilityActionValue, AccessibilityNodeData, AccessibilityNodeDetails,
    AccessibilityTextGeometry, AccessibilityTextRange, AccessibilityTextStyle, AccessibilityTreeDelta, BlockedResource,
    CheckedState, ContentBlockingSnapshot, ContentBlockingState, DeltaApplyResult, ExpandedState, IntPoint,
    PressedState, resolve_accessibility_bounds,
};
pub use caret::{CaretEngine, CaretMotion, CaretMoveOutcome, CaretPosition};
pub use favicon::{FaviconError, convert_pixels_to_bgra, decode_shareable_bitmap_to_favicon};
pub use hints::{
    AutoFollow, DEFAULT_HINT_CHARS, DEFAULT_NEXT_REGEXES, DEFAULT_PREV_REGEXES, HintKeyOutcome, HintMode,
    HintResolution, HintsConfig, HintsSession, find_paging_link, generate_letter_labels, generate_number_labels,
    generate_word_labels, nth_editable_input, strip_ignored_params,
};
pub use scroll::{
    KEY_DOWN, KEY_END, KEY_HOME, KEY_LEFT, KEY_PAGE_DOWN, KEY_PAGE_UP, KEY_RIGHT, KEY_UP, ScrollConfig,
    ScrollDirection, ScrollKey, ScrollPlan, ScrollStep, blend_scroll_deltas, key_press_events, scroll_direction,
    scroll_key, scroll_page, scroll_px, scroll_to_perc, wheel_scroll_steps,
};
pub use settings_sync::{EngineSettingsPatch, EngineSettingsSync, canonicalize_host};

use crate::contract::FaviconBitmap;
use crate::types::ViewId;

/// Aggregates per-view page-bridge state together with the active hints, caret, and settings-sync engines.
#[derive(Debug, Default)]
pub struct PageBridgeState {
    pub trees: A11yTreeStore,
    pub favicons: HashMap<ViewId, Option<FaviconBitmap>>,
    pub content_blocking: HashMap<ViewId, ContentBlockingSnapshot>,
    pub hints: HintsSession,
    pub caret: CaretEngine,
    pub settings_sync: EngineSettingsSync,
}

impl PageBridgeState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn remove_view(&mut self, view: ViewId) {
        self.trees.remove_view(view);
        self.favicons.remove(&view);
        self.content_blocking.remove(&view);
    }

    pub fn favicon(&self, view: ViewId) -> Option<&FaviconBitmap> {
        self.favicons.get(&view).and_then(Option::as_ref)
    }

    pub fn blocked_count(&self, view: ViewId) -> usize {
        self.content_blocking
            .get(&view)
            .map_or(0, ContentBlockingSnapshot::blocked_count)
    }
}
