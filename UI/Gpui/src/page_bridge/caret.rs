/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Vim-style caret browsing engine over `A11yTree` text leaves and `AccessibilityTextGeometry`.

use crate::contract::{CaretOverlay, CssRect};
use crate::page_bridge::a11y::{A11yTree, AccessibilityNodeData};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaretPosition {
    pub node_id: i64,
    pub char_offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretMotion {
    Left,
    Down,
    Up,
    Right,
    WordForward,
    WordBackward,
    WordEnd,
    LineStart,
    LineEnd,
    DocumentStart,
    DocumentEnd,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CaretMoveOutcome {
    pub position: CaretPosition,
    pub scroll_into_view: Option<i64>,
    pub overlay: CaretOverlay,
}

#[derive(Clone, Debug)]
struct VisualLine {
    leaf_index: usize,
    node_id: i64,
    start_char: usize,
    end_char: usize,
    top_y: f32,
    height: f32,
}

struct LeafView<'a> {
    node: &'a AccessibilityNodeData,
    chars: Vec<char>,
    bounds: CssRect,
}

impl<'a> LeafView<'a> {
    fn char_rect(&self, offset: usize) -> CssRect {
        let len = self.chars.len();
        if let Some(geo) = &self.node.text_geometry
            && geo.character_count() > 0
        {
            let clamped = offset.min(geo.character_count().saturating_sub(1));
            return geo.character_rect(clamped, self.bounds);
        }
        let width_per_char = if len > 0 {
            (self.bounds.width / len as f32).max(2.0)
        } else {
            7.0
        };
        let clamped = offset.min(len);
        CssRect {
            x: self.bounds.x + clamped as f32 * width_per_char,
            y: self.bounds.y,
            width: width_per_char,
            height: self.bounds.height.max(14.0),
        }
    }

    fn lines(&self, leaf_index: usize) -> Vec<VisualLine> {
        let text_len = self.chars.len();
        if let Some(geo) = &self.node.text_geometry
            && geo.line_count() > 0
        {
            let count = geo.line_count();
            let tops = geo.line_tops();
            let heights = geo.line_heights();
            return (0..count)
                .map(|line_idx| {
                    let (start_char, end_char) = geo.line_char_range(line_idx, text_len);
                    let top_y = self.bounds.y + tops.get(line_idx).copied().unwrap_or(0) as f32;
                    let height = heights
                        .get(line_idx)
                        .copied()
                        .filter(|&h| h > 0)
                        .map_or(self.bounds.height.max(14.0), |h| h as f32);
                    VisualLine {
                        leaf_index,
                        node_id: self.node.id,
                        start_char,
                        end_char,
                        top_y,
                        height,
                    }
                })
                .collect();
        }
        vec![VisualLine {
            leaf_index,
            node_id: self.node.id,
            start_char: 0,
            end_char: text_len,
            top_y: self.bounds.y,
            height: self.bounds.height.max(14.0),
        }]
    }
}

fn collect_leaves(tree: &A11yTree) -> Vec<LeafView<'_>> {
    tree.text_leaves()
        .into_iter()
        .map(|node| LeafView {
            node,
            chars: node.name.chars().collect(),
            bounds: tree.bounds_in_viewport_of(node),
        })
        .collect()
}

fn collect_visual_lines(leaves: &[LeafView<'_>]) -> Vec<VisualLine> {
    let mut lines = Vec::new();
    for (idx, leaf) in leaves.iter().enumerate() {
        lines.extend(leaf.lines(idx));
    }
    lines
}

fn char_class(ch: char) -> u8 {
    if ch.is_whitespace() {
        0
    } else if ch.is_alphanumeric() || ch == '_' {
        1
    } else {
        2
    }
}

fn rect_in_viewport(rect: CssRect, viewport: CssRect) -> bool {
    rect.y >= viewport.y
        && rect.y + rect.height <= viewport.y + viewport.height
        && rect.x >= viewport.x
        && rect.x + rect.width <= viewport.x + viewport.width
}

fn rect_intersects_viewport(rect: CssRect, viewport: CssRect) -> bool {
    rect.y + rect.height > viewport.y
        && rect.y < viewport.y + viewport.height
        && rect.x + rect.width > viewport.x
        && rect.x < viewport.x + viewport.width
}

#[derive(Clone, Debug, Default)]
pub struct CaretEngine {
    active: bool,
    cursor: Option<CaretPosition>,
    anchor: Option<CaretPosition>,
    is_line_mode: bool,
    preferred_x: Option<f32>,
}

impl CaretEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn cursor(&self) -> Option<CaretPosition> {
        self.cursor
    }

    pub fn anchor(&self) -> Option<CaretPosition> {
        self.anchor
    }

    pub fn is_selecting(&self) -> bool {
        self.anchor.is_some()
    }

    pub fn is_line_mode(&self) -> bool {
        self.is_line_mode
    }

    /// Enters caret mode at the focused text leaf, the first visible text leaf, or the first leaf overall.
    pub fn enter(&mut self, tree: &A11yTree, viewport: CssRect) -> Option<CaretPosition> {
        let leaves = collect_leaves(tree);
        if leaves.is_empty() {
            self.exit();
            return None;
        }
        let target_leaf = tree
            .focused_node_id()
            .and_then(|focused| leaves.iter().find(|leaf| leaf.node.id == focused))
            .or_else(|| {
                leaves
                    .iter()
                    .find(|leaf| rect_intersects_viewport(leaf.bounds, viewport))
            })
            .unwrap_or(&leaves[0]);
        let start_offset = if target_leaf.node.caret_offset >= 0 {
            (target_leaf.node.caret_offset as usize).min(target_leaf.chars.len().saturating_sub(1))
        } else {
            0
        };
        let position = CaretPosition {
            node_id: target_leaf.node.id,
            char_offset: start_offset,
        };
        self.active = true;
        self.cursor = Some(position);
        self.anchor = None;
        self.is_line_mode = false;
        self.preferred_x = None;
        Some(position)
    }

    pub fn exit(&mut self) {
        self.active = false;
        self.cursor = None;
        self.anchor = None;
        self.is_line_mode = false;
        self.preferred_x = None;
    }

    /// Toggles characterwise visual selection (`v`).
    pub fn toggle_selection(&mut self) -> bool {
        let Some(cursor) = self.cursor else {
            return false;
        };
        if self.anchor.is_some() && !self.is_line_mode {
            self.anchor = None;
            false
        } else {
            if self.anchor.is_none() {
                self.anchor = Some(cursor);
            }
            self.is_line_mode = false;
            true
        }
    }

    /// Toggles linewise visual selection (`V`).
    pub fn toggle_line_selection(&mut self) -> bool {
        let Some(cursor) = self.cursor else {
            return false;
        };
        if self.anchor.is_some() && self.is_line_mode {
            self.anchor = None;
            self.is_line_mode = false;
            false
        } else {
            if self.anchor.is_none() {
                self.anchor = Some(cursor);
            }
            self.is_line_mode = true;
            true
        }
    }

    /// Swaps selection anchor and cursor (`o`).
    pub fn swap_selection_ends(&mut self) {
        if let (Some(cursor), Some(anchor)) = (self.cursor, self.anchor) {
            self.cursor = Some(anchor);
            self.anchor = Some(cursor);
            self.preferred_x = None;
        }
    }

    /// Applies a Vim motion with repeat count and returns updated position, viewport scroll target, and overlay.
    pub fn move_caret(
        &mut self,
        tree: &A11yTree,
        motion: CaretMotion,
        count: usize,
        viewport: CssRect,
    ) -> Option<CaretMoveOutcome> {
        let leaves = collect_leaves(tree);
        if leaves.is_empty() {
            return None;
        }
        let current = self.cursor.or_else(|| self.enter(tree, viewport))?;
        let repeat = count.max(1);
        let (mut leaf_idx, mut char_idx) = locate_position(&leaves, current)?;

        match motion {
            CaretMotion::Left => {
                self.preferred_x = None;
                let flat = flatten_leaves(&leaves);
                let idx = flat_index(&flat, leaf_idx, char_idx);
                let next = idx.saturating_sub(repeat);
                (leaf_idx, char_idx) = (flat[next].0, flat[next].1);
            }
            CaretMotion::Right => {
                self.preferred_x = None;
                let flat = flatten_leaves(&leaves);
                let idx = flat_index(&flat, leaf_idx, char_idx);
                let next = idx.saturating_add(repeat).min(flat.len() - 1);
                (leaf_idx, char_idx) = (flat[next].0, flat[next].1);
            }
            CaretMotion::WordForward => {
                self.preferred_x = None;
                let flat = flatten_leaves(&leaves);
                let mut idx = flat_index(&flat, leaf_idx, char_idx);
                for _ in 0..repeat {
                    idx = step_word_forward(&flat, idx);
                }
                (leaf_idx, char_idx) = (flat[idx].0, flat[idx].1);
            }
            CaretMotion::WordBackward => {
                self.preferred_x = None;
                let flat = flatten_leaves(&leaves);
                let mut idx = flat_index(&flat, leaf_idx, char_idx);
                for _ in 0..repeat {
                    idx = step_word_backward(&flat, idx);
                }
                (leaf_idx, char_idx) = (flat[idx].0, flat[idx].1);
            }
            CaretMotion::WordEnd => {
                self.preferred_x = None;
                let flat = flatten_leaves(&leaves);
                let mut idx = flat_index(&flat, leaf_idx, char_idx);
                for _ in 0..repeat {
                    idx = step_word_end(&flat, idx);
                }
                (leaf_idx, char_idx) = (flat[idx].0, flat[idx].1);
            }
            CaretMotion::LineStart => {
                self.preferred_x = None;
                let lines = collect_visual_lines(&leaves);
                let line_idx = find_visual_line(&lines, leaf_idx, char_idx);
                char_idx = lines[line_idx].start_char;
            }
            CaretMotion::LineEnd => {
                self.preferred_x = None;
                let lines = collect_visual_lines(&leaves);
                let line_idx = find_visual_line(&lines, leaf_idx, char_idx);
                char_idx = lines[line_idx].end_char.saturating_sub(1);
            }
            CaretMotion::Up | CaretMotion::Down => {
                let lines = collect_visual_lines(&leaves);
                let current_line = find_visual_line(&lines, leaf_idx, char_idx);
                let target_x = self
                    .preferred_x
                    .unwrap_or_else(|| leaves[leaf_idx].char_rect(char_idx).x);
                self.preferred_x = Some(target_x);
                let target_line = match motion {
                    CaretMotion::Up => current_line.saturating_sub(repeat),
                    CaretMotion::Down => current_line.saturating_add(repeat).min(lines.len() - 1),
                    _ => unreachable!(),
                };
                let line = &lines[target_line];
                leaf_idx = line.leaf_index;
                char_idx = closest_char_on_line(&leaves[leaf_idx], line.start_char, line.end_char, target_x);
            }
            CaretMotion::DocumentStart => {
                self.preferred_x = None;
                let lines = collect_visual_lines(&leaves);
                let target_line = if count > 1 { (count - 1).min(lines.len() - 1) } else { 0 };
                leaf_idx = lines[target_line].leaf_index;
                char_idx = lines[target_line].start_char;
            }
            CaretMotion::DocumentEnd => {
                self.preferred_x = None;
                let lines = collect_visual_lines(&leaves);
                let target_line = if count > 1 {
                    (count - 1).min(lines.len() - 1)
                } else {
                    lines.len() - 1
                };
                leaf_idx = lines[target_line].leaf_index;
                char_idx = if count > 1 {
                    lines[target_line].start_char
                } else {
                    lines[target_line].end_char.saturating_sub(1)
                };
            }
        }

        let position = CaretPosition {
            node_id: leaves[leaf_idx].node.id,
            char_offset: char_idx.min(leaves[leaf_idx].chars.len().saturating_sub(1)),
        };
        self.cursor = Some(position);
        let overlay = self.build_overlay(&leaves);
        let scroll_into_view = (!rect_in_viewport(overlay.caret_rect, viewport)).then_some(position.node_id);
        Some(CaretMoveOutcome {
            position,
            scroll_into_view,
            overlay,
        })
    }

    /// Extracts the selected text across one or multiple text leaves (for `y`).
    pub fn selected_text(&self, tree: &A11yTree) -> String {
        let leaves = collect_leaves(tree);
        if leaves.is_empty() {
            return String::new();
        }
        let Some((start, end)) = self.selection_bounds(&leaves) else {
            return String::new();
        };
        let mut out = String::new();
        for (leaf_idx, leaf) in leaves.iter().enumerate().take(end.0 + 1).skip(start.0) {
            let from = if leaf_idx == start.0 { start.1 } else { 0 };
            let to = if leaf_idx == end.0 {
                end.1.min(leaf.chars.len())
            } else {
                leaf.chars.len()
            };
            if leaf_idx > start.0 && !out.is_empty() {
                out.push('\n');
            }
            if from < to {
                for &ch in &leaf.chars[from..to] {
                    out.push(ch);
                }
            }
        }
        out
    }

    /// Returns the enclosing link URL at the caret position (for `<Return>`).
    pub fn enclosing_link_url(&self, tree: &A11yTree) -> Option<String> {
        let cursor = self.cursor?;
        tree.enclosing_link_url(cursor.node_id)
    }

    /// Produces the viewport-relative CSS pixel overlay for rendering the caret and selection highlight.
    pub fn overlay(&self, tree: &A11yTree) -> CaretOverlay {
        let leaves = collect_leaves(tree);
        if leaves.is_empty() {
            return CaretOverlay::default();
        }
        self.build_overlay(&leaves)
    }

    fn build_overlay(&self, leaves: &[LeafView<'_>]) -> CaretOverlay {
        let Some(cursor) = self.cursor else {
            return CaretOverlay::default();
        };
        let Some((leaf_idx, char_idx)) = locate_position(leaves, cursor) else {
            return CaretOverlay::default();
        };
        let raw_rect = leaves[leaf_idx].char_rect(char_idx);
        let caret_rect = CssRect {
            x: raw_rect.x,
            y: raw_rect.y,
            width: 2.0,
            height: raw_rect.height.max(14.0),
        };
        let selection_rects = match self.selection_bounds(leaves) {
            Some((start, end)) => build_selection_rects(leaves, start, end),
            None => Vec::new(),
        };
        let current_text = leaves[leaf_idx].node.name.clone();
        CaretOverlay {
            caret_rect,
            selection_rects,
            is_selecting: self.anchor.is_some(),
            is_line_mode: self.is_line_mode,
            current_text,
        }
    }

    /// Returns inclusive-start, exclusive-end selection coordinates as `((leaf_idx, char_idx), (leaf_idx, char_idx))`.
    fn selection_bounds(&self, leaves: &[LeafView<'_>]) -> Option<((usize, usize), (usize, usize))> {
        let cursor = locate_position(leaves, self.cursor?)?;
        let anchor = locate_position(leaves, self.anchor?)?;
        let (start, end) = if anchor <= cursor {
            (anchor, cursor)
        } else {
            (cursor, anchor)
        };
        if self.is_line_mode {
            let lines = collect_visual_lines(leaves);
            let start_line = &lines[find_visual_line(&lines, start.0, start.1)];
            let end_line = &lines[find_visual_line(&lines, end.0, end.1)];
            Some((
                (start_line.leaf_index, start_line.start_char),
                (end_line.leaf_index, end_line.end_char),
            ))
        } else {
            let end_exclusive = (end.0, end.1.saturating_add(1).min(leaves[end.0].chars.len()));
            Some((start, end_exclusive))
        }
    }
}

fn locate_position(leaves: &[LeafView<'_>], pos: CaretPosition) -> Option<(usize, usize)> {
    let leaf_idx = leaves.iter().position(|leaf| leaf.node.id == pos.node_id)?;
    let max_idx = leaves[leaf_idx].chars.len().saturating_sub(1);
    Some((leaf_idx, pos.char_offset.min(max_idx)))
}

fn flatten_leaves(leaves: &[LeafView<'_>]) -> Vec<(usize, usize, char)> {
    let mut flat = Vec::new();
    for (leaf_idx, leaf) in leaves.iter().enumerate() {
        for (char_idx, &ch) in leaf.chars.iter().enumerate() {
            flat.push((leaf_idx, char_idx, ch));
        }
    }
    flat
}

fn flat_index(flat: &[(usize, usize, char)], leaf_idx: usize, char_idx: usize) -> usize {
    flat.iter()
        .position(|&(l, c, _)| (l, c) >= (leaf_idx, char_idx))
        .unwrap_or(flat.len().saturating_sub(1))
}

fn step_word_forward(flat: &[(usize, usize, char)], start: usize) -> usize {
    let last = flat.len().saturating_sub(1);
    if start >= last {
        return last;
    }
    let mut idx = start;
    let first_class = char_class(flat[idx].2);
    if first_class != 0 {
        while idx < last && char_class(flat[idx].2) == first_class {
            idx += 1;
        }
    }
    while idx < last && char_class(flat[idx].2) == 0 {
        idx += 1;
    }
    idx
}

fn step_word_backward(flat: &[(usize, usize, char)], start: usize) -> usize {
    if start == 0 {
        return 0;
    }
    let mut idx = start - 1;
    while idx > 0 && char_class(flat[idx].2) == 0 {
        idx -= 1;
    }
    let cls = char_class(flat[idx].2);
    while idx > 0 && char_class(flat[idx - 1].2) == cls {
        idx -= 1;
    }
    idx
}

fn step_word_end(flat: &[(usize, usize, char)], start: usize) -> usize {
    let last = flat.len().saturating_sub(1);
    if start >= last {
        return last;
    }
    let mut idx = start + 1;
    while idx < last && char_class(flat[idx].2) == 0 {
        idx += 1;
    }
    let cls = char_class(flat[idx].2);
    while idx < last && char_class(flat[idx + 1].2) == cls {
        idx += 1;
    }
    idx
}

fn find_visual_line(lines: &[VisualLine], leaf_idx: usize, char_idx: usize) -> usize {
    lines
        .iter()
        .position(|line| line.leaf_index == leaf_idx && char_idx >= line.start_char && char_idx < line.end_char)
        .or_else(|| lines.iter().position(|line| line.leaf_index == leaf_idx))
        .unwrap_or(0)
}

fn closest_char_on_line(leaf: &LeafView<'_>, start: usize, end: usize, target_x: f32) -> usize {
    if start >= end {
        return start.min(leaf.chars.len().saturating_sub(1));
    }
    let mut best_idx = start;
    let mut best_dist = f32::INFINITY;
    for idx in start..end {
        let dist = (leaf.char_rect(idx).x - target_x).abs();
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }
    best_idx
}

fn build_selection_rects(leaves: &[LeafView<'_>], start: (usize, usize), end: (usize, usize)) -> Vec<CssRect> {
    let lines = collect_visual_lines(leaves);
    let mut rects = Vec::new();
    for line in &lines {
        if line.leaf_index < start.0 || line.leaf_index > end.0 {
            continue;
        }
        let sel_from = if line.leaf_index == start.0 {
            start.1.max(line.start_char)
        } else {
            line.start_char
        };
        let sel_to = if line.leaf_index == end.0 {
            end.1.min(line.end_char)
        } else {
            line.end_char
        };
        if sel_from >= sel_to {
            continue;
        }
        let leaf = &leaves[line.leaf_index];
        let first = leaf.char_rect(sel_from);
        let last = leaf.char_rect(sel_to - 1);
        let right = (last.x + last.width).max(first.x + first.width);
        rects.push(CssRect {
            x: first.x,
            y: line.top_y,
            width: (right - first.x).max(2.0),
            height: line.height,
        });
    }
    rects
}

#[cfg(test)]
mod caret_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page_bridge::a11y::{AccessibilityNodeDetails, AccessibilityTextGeometry};
    use crate::types::Rect;

    fn viewport() -> CssRect {
        CssRect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 200.0,
        }
    }

    fn make_tree() -> A11yTree {
        // Leaf 3: "hello world\n" rendered on two visual lines ("hello " and "world")
        let geo3 = AccessibilityTextGeometry::from_lines(
            &[0, 6],
            &[0, 18],
            &[18, 18],
            &[48, 40],
            &[
                (0, 0),
                (8, 0),
                (16, 0),
                (24, 0),
                (32, 0),
                (40, 0),
                (0, 18),
                (8, 18),
                (16, 18),
                (24, 18),
                (32, 18),
            ],
        );
        let nodes = vec![
            AccessibilityNodeData {
                id: 1,
                parent_id: -1,
                child_ids: vec![2, 4],
                role: "document".to_owned(),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600,
                },
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 2,
                parent_id: 1,
                child_ids: vec![3],
                role: "link".to_owned(),
                name: "hello world".to_owned(),
                bounds: Rect {
                    x: 20,
                    y: 10,
                    width: 100,
                    height: 36,
                },
                details: Some(AccessibilityNodeDetails {
                    url: "https://example.com/article".to_owned(),
                    ..AccessibilityNodeDetails::default()
                }),
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 3,
                parent_id: 2,
                role: "text leaf".to_owned(),
                name: "hello world".to_owned(),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: 48,
                    height: 36,
                },
                text_geometry: Some(geo3),
                ..AccessibilityNodeData::default()
            },
            AccessibilityNodeData {
                id: 4,
                parent_id: 1,
                role: "text leaf".to_owned(),
                name: "second leaf".to_owned(),
                bounds: Rect {
                    x: 20,
                    y: 350, // outside 200px viewport
                    width: 88,
                    height: 18,
                },
                ..AccessibilityNodeData::default()
            },
        ];
        let mut tree = A11yTree::new();
        tree.update_tree(nodes, 1);
        tree
    }

    #[test]
    fn supports_all_caret_motions_counts_and_sticky_column() {
        let tree = make_tree();
        let mut caret = CaretEngine::new();
        let start = caret.enter(&tree, viewport()).unwrap();
        assert_eq!(
            start,
            CaretPosition {
                node_id: 3,
                char_offset: 0
            }
        );
        assert_eq!(
            caret.enclosing_link_url(&tree).as_deref(),
            Some("https://example.com/article")
        );

        let moved = caret.move_caret(&tree, CaretMotion::Right, 2, viewport()).unwrap();
        assert_eq!(
            moved.position,
            CaretPosition {
                node_id: 3,
                char_offset: 2
            }
        );
        assert_eq!(moved.scroll_into_view, None);

        let end_word = caret.move_caret(&tree, CaretMotion::WordEnd, 1, viewport()).unwrap();
        assert_eq!(end_word.position.char_offset, 4); // 'o' in "hello"

        let next_word = caret
            .move_caret(&tree, CaretMotion::WordForward, 1, viewport())
            .unwrap();
        assert_eq!(next_word.position.char_offset, 6); // 'w' in "world"

        let line_end = caret.move_caret(&tree, CaretMotion::LineEnd, 1, viewport()).unwrap();
        assert_eq!(line_end.position.char_offset, 10); // 'd' in "world"

        let line_start = caret.move_caret(&tree, CaretMotion::LineStart, 1, viewport()).unwrap();
        assert_eq!(line_start.position.char_offset, 6);

        let back_word = caret
            .move_caret(&tree, CaretMotion::WordBackward, 1, viewport())
            .unwrap();
        assert_eq!(back_word.position.char_offset, 0);

        // Down moves to second visual line preserving x.
        let down = caret.move_caret(&tree, CaretMotion::Down, 1, viewport()).unwrap();
        assert_eq!(
            down.position,
            CaretPosition {
                node_id: 3,
                char_offset: 6
            }
        );

        // Document end jumps into node 4 outside viewport and requests scroll_into_view.
        let doc_end = caret
            .move_caret(&tree, CaretMotion::DocumentEnd, 1, viewport())
            .unwrap();
        assert_eq!(doc_end.position.node_id, 4);
        assert_eq!(doc_end.scroll_into_view, Some(4));

        let doc_start = caret
            .move_caret(&tree, CaretMotion::DocumentStart, 1, viewport())
            .unwrap();
        assert_eq!(
            doc_start.position,
            CaretPosition {
                node_id: 3,
                char_offset: 0
            }
        );
    }

    #[test]
    fn extracts_multi_node_characterwise_and_linewise_selections() {
        let tree = make_tree();
        let mut caret = CaretEngine::new();
        caret.enter(&tree, viewport()).unwrap();
        caret.move_caret(&tree, CaretMotion::Right, 6, viewport()).unwrap(); // "world" start
        assert!(caret.toggle_selection());
        caret
            .move_caret(&tree, CaretMotion::DocumentEnd, 1, viewport())
            .unwrap();
        assert_eq!(caret.selected_text(&tree), "world\nsecond leaf");
        let overlay = caret.overlay(&tree);
        assert!(overlay.is_selecting);
        assert!(!overlay.is_line_mode);
        assert_eq!(overlay.selection_rects.len(), 2); // line 2 of node 3 + node 4

        // Switch to linewise selection from offset 2 of line 1.
        caret.exit();
        caret.enter(&tree, viewport()).unwrap();
        caret.move_caret(&tree, CaretMotion::Right, 2, viewport()).unwrap();
        assert!(caret.toggle_line_selection());
        let text = caret.selected_text(&tree);
        assert_eq!(text, "hello ");
        assert!(caret.overlay(&tree).is_line_mode);
    }
}
