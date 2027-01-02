/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Keyboard focus, caret multi-select range logic, and edge-hover reveal math for the tab bar.

use std::collections::HashSet;

use crate::contract::TabPosition;
use crate::types::ViewId;

/// One focusable entry in the tab bar (either a tab group header/tile or a tab).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabBarItem {
    Group(u64),
    Tab(ViewId),
}

/// Snapshot of keyboard tab-bar focus state passed to the chrome renderer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabBarFocusSnapshot {
    pub cursor_view: Option<ViewId>,
    pub focused_group_id: Option<u64>,
    pub selected_views: HashSet<ViewId>,
    pub is_caret: bool,
    pub selection_count: usize,
}

/// Interactive state for keyboard navigation and caret multi-selection in the tab bar.
#[derive(Clone, Debug, Default)]
pub struct TabBarFocusState {
    pub active: bool,
    pub cursor_view: Option<ViewId>,
    pub focused_group_id: Option<u64>,
    pub selection_anchor: Option<ViewId>,
    pub is_line_mode: bool,
    pub pending_g: bool,
    pub pending_z: bool,
    pub pending_count: Option<usize>,
}

impl TabBarFocusState {
    pub fn enter(&mut self, active_view: Option<ViewId>) {
        self.active = true;
        self.cursor_view = active_view;
        self.focused_group_id = None;
        self.selection_anchor = None;
        self.is_line_mode = false;
        self.pending_g = false;
        self.pending_z = false;
        self.pending_count = None;
    }

    pub fn leave(&mut self) {
        self.active = false;
        self.focused_group_id = None;
        self.selection_anchor = None;
        self.is_line_mode = false;
        self.pending_g = false;
        self.pending_z = false;
        self.pending_count = None;
    }

    /// Returns the currently focused item in the tab bar.
    pub fn focused_item(&self) -> Option<TabBarItem> {
        if let Some(group_id) = self.focused_group_id {
            Some(TabBarItem::Group(group_id))
        } else {
            self.cursor_view.map(TabBarItem::Tab)
        }
    }

    /// Moves focus to a `TabBarItem` (group header or tab).
    pub fn focus_item(&mut self, item: TabBarItem) {
        match item {
            TabBarItem::Group(group_id) => {
                self.focused_group_id = Some(group_id);
                self.selection_anchor = None;
                self.is_line_mode = false;
            }
            TabBarItem::Tab(view) => {
                self.focused_group_id = None;
                self.cursor_view = Some(view);
            }
        }
    }

    /// Ensures the focused group or tab still exists in `items`.
    pub fn sync_with_items(&mut self, items: &[TabBarItem], fallback_view: Option<ViewId>) {
        if items.is_empty() {
            self.cursor_view = None;
            self.focused_group_id = None;
            self.selection_anchor = None;
            return;
        }
        if let Some(group_id) = self.focused_group_id {
            if items.contains(&TabBarItem::Group(group_id)) {
                return;
            }
            self.focused_group_id = None;
        }
        if !self
            .cursor_view
            .is_some_and(|v| items.contains(&TabBarItem::Tab(v)))
        {
            if let Some(view) = fallback_view.filter(|&v| items.contains(&TabBarItem::Tab(v))) {
                self.cursor_view = Some(view);
            } else {
                self.focus_item(items[0]);
            }
        }
        if let Some(anchor) = self.selection_anchor
            && !items.contains(&TabBarItem::Tab(anchor))
        {
            self.selection_anchor = self.cursor_view;
        }
    }

    /// Ensures `cursor_view` (and `selection_anchor`, if set) still refer to a visible tab.
    pub fn sync_with_visible(&mut self, ordered_views: &[ViewId], fallback_view: Option<ViewId>) {
        if ordered_views.is_empty() {
            self.cursor_view = None;
            self.selection_anchor = None;
            return;
        }
        if !self.cursor_view.is_some_and(|v| ordered_views.contains(&v)) {
            self.cursor_view = fallback_view
                .filter(|v| ordered_views.contains(v))
                .or_else(|| ordered_views.first().copied());
        }
        if let Some(anchor) = self.selection_anchor
            && !ordered_views.contains(&anchor)
        {
            self.selection_anchor = self.cursor_view;
        }
    }

    /// Toggles caret/visual multi-selection mode anchored at the current cursor tab.
    pub fn toggle_caret(&mut self, line_mode: bool) {
        if self.selection_anchor.is_some() && self.is_line_mode == line_mode {
            self.selection_anchor = None;
            self.is_line_mode = false;
        } else if self.cursor_view.is_some() {
            if self.selection_anchor.is_none() {
                self.selection_anchor = self.cursor_view;
            }
            self.is_line_mode = line_mode;
        }
    }

    /// Selects the contiguous range between `anchor` and `target` in tab-bar focus mode.
    pub fn select_range(&mut self, anchor: ViewId, target: ViewId) {
        self.active = true;
        self.focused_group_id = None;
        self.selection_anchor = Some(anchor);
        self.cursor_view = Some(target);
        self.is_line_mode = false;
        self.pending_g = false;
        self.pending_z = false;
        self.pending_count = None;
    }

    /// Cancels caret selection if active; returns `true` when selection was cancelled.
    pub fn cancel_caret(&mut self) -> bool {
        if self.selection_anchor.is_some() {
            self.selection_anchor = None;
            self.is_line_mode = false;
            true
        } else {
            false
        }
    }

    /// Returns the contiguous slice of selected views (or just the cursor view outside caret mode).
    pub fn selected_views(&self, ordered_views: &[ViewId]) -> Vec<ViewId> {
        let Some(cursor) = self.cursor_view else {
            return Vec::new();
        };
        if let Some(anchor) = self.selection_anchor {
            selected_range(ordered_views, anchor, cursor)
        } else if ordered_views.contains(&cursor) {
            vec![cursor]
        } else {
            Vec::new()
        }
    }

    /// Builds the render snapshot for the chrome renderer.
    pub fn snapshot(&self, ordered_views: &[ViewId]) -> Option<TabBarFocusSnapshot> {
        if !self.active {
            return None;
        }
        let selected = if self.selection_anchor.is_some() {
            self.selected_views(ordered_views)
        } else {
            Vec::new()
        };
        let selection_count = selected.len();
        Some(TabBarFocusSnapshot {
            cursor_view: if self.focused_group_id.is_some() {
                None
            } else {
                self.cursor_view.filter(|v| ordered_views.contains(v))
            },
            focused_group_id: self.focused_group_id,
            selected_views: selected.into_iter().collect(),
            is_caret: self.selection_anchor.is_some(),
            selection_count,
        })
    }
}

/// Returns the contiguous range of views between `anchor` and `cursor` (inclusive) in display order.
pub fn selected_range(ordered_views: &[ViewId], anchor: ViewId, cursor: ViewId) -> Vec<ViewId> {
    let Some(a) = ordered_views.iter().position(|&v| v == anchor) else {
        return ordered_views.contains(&cursor).then_some(cursor).into_iter().collect();
    };
    let Some(b) = ordered_views.iter().position(|&v| v == cursor) else {
        return vec![anchor];
    };
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    ordered_views[start..=end].to_vec()
}

/// Steps a tab cursor index by `delta`, optionally wrapping at the ends.
pub fn move_cursor_index(current: usize, delta: isize, len: usize, wrap: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let last = len - 1;
    let cur = current.min(last) as isize;
    let next = cur + delta;
    if wrap && delta.abs() == 1 {
        next.rem_euclid(len as isize) as usize
    } else {
        next.clamp(0, last as isize) as usize
    }
}

/// Computes the anchor index in `visible` and whether to insert after it when shifting
/// a selected range `[first_pos..=last_pos]` by `delta` visible slots as a single block.
pub fn block_move_anchor(
    visible_len: usize,
    first_pos: usize,
    last_pos: usize,
    delta: isize,
) -> Option<(usize, bool)> {
    if visible_len == 0 || delta == 0 || first_pos > last_pos || last_pos >= visible_len {
        return None;
    }
    if delta > 0 {
        let target_end = (last_pos as isize + delta).min((visible_len - 1) as isize) as usize;
        if target_end == last_pos {
            return None;
        }
        Some((target_end, true))
    } else {
        let target_start = (first_pos as isize + delta).max(0) as usize;
        if target_start == first_pos {
            return None;
        }
        Some((target_start, false))
    }
}

/// Half-page jump size for `Ctrl-d` / `Ctrl-u` in the tab bar.
pub fn half_page_step(visible_count: usize) -> usize {
    (visible_count / 2).max(1)
}

/// Returns whether a pointer coordinate `(x, y)` lies within the edge-reveal strip of the window.
pub fn is_pointer_near_tab_edge(
    position: TabPosition,
    x: f32,
    y: f32,
    viewport_w: f32,
    viewport_h: f32,
    edge_px: f32,
) -> bool {
    let edge = edge_px.max(2.0);
    if viewport_w <= 0.0 || viewport_h <= 0.0 {
        return false;
    }
    match position {
        TabPosition::Left => x >= 0.0 && x <= edge,
        TabPosition::Right => x >= (viewport_w - edge) && x <= viewport_w,
        TabPosition::Top => y >= 0.0 && y <= edge,
        TabPosition::Bottom => y >= (viewport_h - edge) && y <= viewport_h,
    }
}

/// Returns whether a pointer coordinate `(x, y)` remains inside the revealed tab bar footprint
/// (plus a small hysteresis margin so hovering near the border does not flicker).
pub fn is_pointer_in_tab_bar_zone(
    position: TabPosition,
    x: f32,
    y: f32,
    viewport_w: f32,
    viewport_h: f32,
    bar_extent_px: f32,
    margin_px: f32,
) -> bool {
    let extent = bar_extent_px.max(36.0) + margin_px.max(0.0);
    match position {
        TabPosition::Left => x >= 0.0 && x <= extent,
        TabPosition::Right => x >= (viewport_w - extent) && x <= viewport_w,
        TabPosition::Top => y >= 0.0 && y <= extent,
        TabPosition::Bottom => y >= (viewport_h - extent) && y <= viewport_h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_cursor_wraps_for_single_steps_and_clamps_for_jumps() {
        assert_eq!(move_cursor_index(0, -1, 5, true), 4);
        assert_eq!(move_cursor_index(4, 1, 5, true), 0);
        assert_eq!(move_cursor_index(0, -1, 5, false), 0);
        assert_eq!(move_cursor_index(4, 1, 5, false), 4);
        assert_eq!(move_cursor_index(3, 4, 5, true), 4);
        assert_eq!(move_cursor_index(1, -4, 5, true), 0);
        assert_eq!(move_cursor_index(0, 1, 0, true), 0);
    }

    #[test]
    fn half_page_step_is_at_least_one() {
        assert_eq!(half_page_step(0), 1);
        assert_eq!(half_page_step(1), 1);
        assert_eq!(half_page_step(2), 1);
        assert_eq!(half_page_step(9), 4);
        assert_eq!(half_page_step(20), 10);
    }

    #[test]
    fn caret_selection_covers_contiguous_range_in_either_direction() {
        let views = [10, 20, 30, 40, 50];
        let mut state = TabBarFocusState::default();
        state.enter(Some(20));
        assert_eq!(state.selected_views(&views), vec![20]);
        assert!(!state.snapshot(&views).unwrap().is_caret);

        state.toggle_caret(false);
        state.cursor_view = Some(40);
        assert_eq!(state.selected_views(&views), vec![20, 30, 40]);
        let snap = state.snapshot(&views).unwrap();
        assert!(snap.is_caret);
        assert_eq!(snap.selection_count, 3);

        // Moving cursor above anchor selects in reverse order but stays contiguous.
        state.cursor_view = Some(10);
        assert_eq!(state.selected_views(&views), vec![10, 20]);

        // Cancelling caret keeps cursor on 10.
        assert!(state.cancel_caret());
        assert!(!state.cancel_caret());
        assert_eq!(state.selected_views(&views), vec![10]);
    }

    #[test]
    fn select_range_enters_focus_and_selects_between_anchor_and_target() {
        let views = [10, 20, 30, 40, 50];
        let mut state = TabBarFocusState::default();
        state.focused_group_id = Some(9);
        state.select_range(20, 40);
        assert!(state.active);
        assert_eq!(state.focused_group_id, None);
        assert_eq!(state.selected_views(&views), vec![20, 30, 40]);
        let snap = state.snapshot(&views).unwrap();
        assert!(snap.is_caret);
        assert_eq!(snap.selection_count, 3);
        assert_eq!(snap.cursor_view, Some(40));

        // Reverse selection works identically.
        state.select_range(40, 10);
        assert_eq!(state.selected_views(&views), vec![10, 20, 30, 40]);
    }

    #[test]
    fn sync_with_visible_repairs_closed_cursor_and_anchor() {
        let mut state = TabBarFocusState::default();
        state.enter(Some(3));
        state.toggle_caret(true);
        state.cursor_view = Some(2);
        state.sync_with_visible(&[1, 4], Some(4));
        assert_eq!(state.cursor_view, Some(4));
        assert_eq!(state.selection_anchor, Some(4));
    }

    #[test]
    fn focus_item_switches_between_group_and_tab_exclusively() {
        let mut state = TabBarFocusState::default();
        state.enter(Some(10));
        state.focus_item(TabBarItem::Group(7));
        assert_eq!(state.focused_item(), Some(TabBarItem::Group(7)));
        let snap = state.snapshot(&[10, 20]).unwrap();
        assert_eq!(snap.focused_group_id, Some(7));
        assert_eq!(snap.cursor_view, None);

        // Removing the group falls back cleanly to a live tab.
        state.sync_with_items(&[TabBarItem::Tab(10), TabBarItem::Tab(20)], Some(20));
        assert_eq!(state.focused_item(), Some(TabBarItem::Tab(10)));
    }

    #[test]
    fn edge_and_zone_detection_cover_all_tab_positions() {
        assert!(is_pointer_near_tab_edge(
            TabPosition::Left,
            4.0,
            200.0,
            1000.0,
            800.0,
            12.0
        ));
        assert!(!is_pointer_near_tab_edge(
            TabPosition::Left,
            20.0,
            200.0,
            1000.0,
            800.0,
            12.0
        ));
        assert!(is_pointer_near_tab_edge(
            TabPosition::Right,
            995.0,
            200.0,
            1000.0,
            800.0,
            12.0
        ));
        assert!(is_pointer_near_tab_edge(
            TabPosition::Top,
            400.0,
            8.0,
            1000.0,
            800.0,
            12.0
        ));
        assert!(is_pointer_near_tab_edge(
            TabPosition::Bottom,
            400.0,
            795.0,
            1000.0,
            800.0,
            12.0
        ));

        assert!(is_pointer_in_tab_bar_zone(
            TabPosition::Left,
            230.0,
            200.0,
            1000.0,
            800.0,
            220.0,
            24.0
        ));
        assert!(!is_pointer_in_tab_bar_zone(
            TabPosition::Left,
            260.0,
            200.0,
            1000.0,
            800.0,
            220.0,
            24.0
        ));
        assert!(is_pointer_in_tab_bar_zone(
            TabPosition::Right,
            770.0,
            200.0,
            1000.0,
            800.0,
            220.0,
            24.0
        ));
        assert!(is_pointer_in_tab_bar_zone(
            TabPosition::Top,
            400.0,
            50.0,
            1000.0,
            800.0,
            36.0,
            24.0
        ));
        assert!(is_pointer_in_tab_bar_zone(
            TabPosition::Bottom,
            400.0,
            750.0,
            1000.0,
            800.0,
            36.0,
            24.0
        ));
    }

    #[test]
    fn block_move_anchor_shifts_and_clamps_range() {
        assert_eq!(block_move_anchor(5, 1, 2, 1), Some((3, true)));
        assert_eq!(block_move_anchor(5, 1, 2, 2), Some((4, true)));
        assert_eq!(block_move_anchor(5, 1, 2, 10), Some((4, true)));
        assert_eq!(block_move_anchor(5, 3, 4, 1), None);
        assert_eq!(block_move_anchor(5, 1, 2, -1), Some((0, false)));
        assert_eq!(block_move_anchor(5, 1, 2, -10), Some((0, false)));
        assert_eq!(block_move_anchor(5, 0, 1, -1), None);
        assert_eq!(block_move_anchor(5, 1, 2, 0), None);
    }
}
