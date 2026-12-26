/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Riptide caret mode coverage: entering, `h j k l w b e 0 $ gg G` with counts, `v`/`V` selection, `o`, yank text,
//! the overlay, link lookup and scroll-follow.

use super::*;
use crate::page_bridge::a11y::{AccessibilityNodeDetails, AccessibilityTextGeometry};
use crate::types::Rect;

const LINK: &str = "https://example.com/link";

fn viewport() -> CssRect {
    CssRect {
        x: 0.0,
        y: 0.0,
        width: 1200.0,
        height: 800.0,
    }
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect { x, y, width, height }
}

fn leaf(id: i64, parent_id: i64, name: &str, bounds: Rect) -> AccessibilityNodeData {
    AccessibilityNodeData {
        id,
        parent_id,
        role: "text leaf".to_owned(),
        name: name.to_owned(),
        bounds,
        ..AccessibilityNodeData::default()
    }
}

/// Visual lines, in order:
/// 0: leaf 2 "hello world." | 1: leaf 3 "foo-bar " | 2: leaf 3 "baz" | 3: leaf 5 "click me" (inside link 4)
/// 4: leaf 6 "end" | 5: leaf 7 "far away" (off screen). Leaves without geometry are 10 px per character.
fn nodes() -> Vec<AccessibilityNodeData> {
    let mut offsets: Vec<(i32, i32)> = (0..8).map(|i| (i * 10, 0)).collect();
    offsets.extend((0..3).map(|i| (i * 10, 20)));
    let wrapped = AccessibilityTextGeometry::from_lines(&[0, 8], &[0, 20], &[20, 20], &[80, 30], &offsets);
    vec![
        AccessibilityNodeData {
            id: 1,
            parent_id: -1,
            child_ids: vec![2, 3, 4, 6, 7],
            role: "document".to_owned(),
            bounds: rect(0, 0, 1200, 3000),
            ..AccessibilityNodeData::default()
        },
        leaf(2, 1, "hello world.", rect(0, 0, 120, 20)),
        AccessibilityNodeData {
            text_geometry: Some(wrapped),
            ..leaf(3, 1, "foo-bar baz", rect(0, 20, 110, 40))
        },
        AccessibilityNodeData {
            id: 4,
            parent_id: 1,
            child_ids: vec![5],
            role: "link".to_owned(),
            bounds: rect(0, 60, 80, 20),
            details: Some(AccessibilityNodeDetails {
                url: LINK.to_owned(),
                ..AccessibilityNodeDetails::default()
            }),
            ..AccessibilityNodeData::default()
        },
        leaf(5, 4, "click me", rect(0, 0, 80, 20)),
        leaf(6, 1, "end", rect(0, 100, 30, 20)),
        leaf(7, 1, "far away", rect(0, 2000, 80, 20)),
    ]
}

fn tree() -> A11yTree {
    let mut tree = A11yTree::new();
    tree.update_tree(nodes(), 1);
    tree
}

fn pos(node_id: i64, char_offset: usize) -> CaretPosition {
    CaretPosition { node_id, char_offset }
}

fn entered(tree: &A11yTree) -> CaretEngine {
    let mut caret = CaretEngine::new();
    assert_eq!(caret.enter(tree, viewport()), Some(pos(2, 0)));
    caret
}

fn go(caret: &mut CaretEngine, tree: &A11yTree, motion: CaretMotion, count: usize) -> CaretPosition {
    caret
        .move_caret(tree, motion, count, viewport())
        .expect("motion succeeds")
        .position
}

/// Moves the caret to `target` with `l` presses from the document start.
fn place(caret: &mut CaretEngine, tree: &A11yTree, target: CaretPosition) {
    go(caret, tree, CaretMotion::DocumentStart, 1);
    for _ in 0..64 {
        if caret.cursor() == Some(target) {
            return;
        }
        go(caret, tree, CaretMotion::Right, 1);
    }
    panic!("could not reach {target:?}");
}

// --- Entering and leaving ---

#[test]
fn enter_starts_at_the_first_visible_text_leaf() {
    let tree = tree();
    let mut caret = CaretEngine::new();
    assert!(!caret.is_active());
    assert_eq!(caret.enter(&tree, viewport()), Some(pos(2, 0)));
    assert!(caret.is_active());
    assert!(!caret.is_selecting());
    assert!(!caret.is_line_mode());

    let scrolled = CssRect {
        y: 1990.0,
        height: 100.0,
        ..viewport()
    };
    assert_eq!(CaretEngine::new().enter(&tree, scrolled), Some(pos(7, 0)));
    let nowhere = CssRect {
        y: 9000.0,
        ..viewport()
    };
    assert_eq!(
        CaretEngine::new().enter(&tree, nowhere),
        Some(pos(2, 0)),
        "without a visible leaf the first leaf is used"
    );
}

#[test]
fn enter_prefers_the_focused_leaf_and_its_clamped_caret_offset() {
    let mut nodes = nodes();
    nodes[2].caret_offset = 4;
    let mut tree = A11yTree::new();
    tree.update_tree(nodes.clone(), 1);
    tree.set_focused_node(3);
    assert_eq!(CaretEngine::new().enter(&tree, viewport()), Some(pos(3, 4)));

    nodes[2].caret_offset = 99;
    tree.update_tree(nodes, 2);
    tree.set_focused_node(3);
    assert_eq!(CaretEngine::new().enter(&tree, viewport()), Some(pos(3, 10)));
}

#[test]
fn enter_and_motions_fail_on_a_tree_without_text() {
    let mut tree = A11yTree::new();
    tree.update_tree(vec![nodes().remove(0)], 1);
    let mut caret = CaretEngine::new();
    assert_eq!(caret.enter(&tree, viewport()), None);
    assert!(!caret.is_active());
    assert!(caret.move_caret(&tree, CaretMotion::Right, 1, viewport()).is_none());
    assert_eq!(caret.selected_text(&tree), "");
    assert_eq!(caret.overlay(&tree), CaretOverlay::default());
}

#[test]
fn a_motion_before_enter_enters_first() {
    let tree = tree();
    let mut caret = CaretEngine::new();
    assert_eq!(go(&mut caret, &tree, CaretMotion::Right, 1), pos(2, 1));
    assert!(caret.is_active());
}

#[test]
fn exit_clears_cursor_selection_and_mode() {
    let tree = tree();
    let mut caret = entered(&tree);
    caret.toggle_line_selection();
    caret.exit();
    assert!(!caret.is_active());
    assert_eq!(caret.cursor(), None);
    assert_eq!(caret.anchor(), None);
    assert!(!caret.is_selecting());
    assert!(!caret.is_line_mode());
}

// --- Character motions (`h`, `l`) ---

#[test]
fn left_and_right_move_by_count_across_leaves_and_clamp() {
    let tree = tree();
    let mut caret = entered(&tree);
    assert_eq!(go(&mut caret, &tree, CaretMotion::Right, 2), pos(2, 2));
    assert_eq!(
        go(&mut caret, &tree, CaretMotion::Left, 5),
        pos(2, 0),
        "h clamps at the start"
    );
    assert_eq!(
        go(&mut caret, &tree, CaretMotion::Right, 12),
        pos(3, 0),
        "l continues into the next leaf"
    );
    assert_eq!(
        go(&mut caret, &tree, CaretMotion::Left, 1),
        pos(2, 11),
        "h goes back to the previous leaf"
    );
    assert_eq!(
        go(&mut caret, &tree, CaretMotion::Right, 1000),
        pos(7, 7),
        "l clamps at the end"
    );
    assert_eq!(
        go(&mut caret, &tree, CaretMotion::Right, 0),
        pos(7, 7),
        "a zero count moves once"
    );
    assert_eq!(go(&mut caret, &tree, CaretMotion::Left, 0), pos(7, 6));
}

// --- Word motions (`w`, `b`, `e`) ---

#[test]
fn word_forward_stops_at_word_and_punctuation_starts() {
    let tree = tree();
    let mut caret = entered(&tree);
    let w = |caret: &mut CaretEngine| go(caret, &tree, CaretMotion::WordForward, 1);
    assert_eq!(w(&mut caret), pos(2, 6), "world");
    assert_eq!(w(&mut caret), pos(2, 11), ".");
    assert_eq!(w(&mut caret), pos(3, 0), "foo");
    assert_eq!(w(&mut caret), pos(3, 3), "-");
    assert_eq!(w(&mut caret), pos(3, 4), "bar");
    assert_eq!(w(&mut caret), pos(3, 8), "baz");
}

#[test]
fn word_forward_count_and_end_of_document() {
    let tree = tree();
    let mut caret = entered(&tree);
    assert_eq!(go(&mut caret, &tree, CaretMotion::WordForward, 3), pos(3, 0));
    assert_eq!(go(&mut caret, &tree, CaretMotion::WordForward, 100), pos(7, 7));
    assert_eq!(go(&mut caret, &tree, CaretMotion::WordForward, 1), pos(7, 7));
}

#[test]
fn word_backward_stops_at_word_starts_and_clamps() {
    let tree = tree();
    let mut caret = entered(&tree);
    place(&mut caret, &tree, pos(3, 4));
    let b = |caret: &mut CaretEngine| go(caret, &tree, CaretMotion::WordBackward, 1);
    assert_eq!(b(&mut caret), pos(3, 3), "-");
    assert_eq!(b(&mut caret), pos(3, 0), "foo");
    assert_eq!(b(&mut caret), pos(2, 11), ".");
    assert_eq!(b(&mut caret), pos(2, 6), "world");
    assert_eq!(b(&mut caret), pos(2, 0), "hello");
    assert_eq!(b(&mut caret), pos(2, 0), "b clamps at the start");
    place(&mut caret, &tree, pos(3, 4));
    assert_eq!(go(&mut caret, &tree, CaretMotion::WordBackward, 2), pos(3, 0));
}

#[test]
fn word_end_moves_to_the_last_character_of_words() {
    let tree = tree();
    let mut caret = entered(&tree);
    let e = |caret: &mut CaretEngine| go(caret, &tree, CaretMotion::WordEnd, 1);
    assert_eq!(e(&mut caret), pos(2, 4), "hello");
    assert_eq!(e(&mut caret), pos(2, 10), "world");
    assert_eq!(e(&mut caret), pos(2, 11), ".");
    assert_eq!(e(&mut caret), pos(3, 2), "foo");
    go(&mut caret, &tree, CaretMotion::DocumentStart, 1);
    assert_eq!(go(&mut caret, &tree, CaretMotion::WordEnd, 2), pos(2, 10));
    assert_eq!(go(&mut caret, &tree, CaretMotion::WordEnd, 100), pos(7, 7));
}

// --- Line motions (`0`, `$`, `j`, `k`) ---

#[test]
fn line_start_and_end_use_visual_lines() {
    let tree = tree();
    let mut caret = entered(&tree);
    place(&mut caret, &tree, pos(2, 5));
    assert_eq!(go(&mut caret, &tree, CaretMotion::LineEnd, 1), pos(2, 11));
    assert_eq!(go(&mut caret, &tree, CaretMotion::LineStart, 1), pos(2, 0));
    // Leaf 3 wraps after "foo-bar ".
    place(&mut caret, &tree, pos(3, 2));
    assert_eq!(go(&mut caret, &tree, CaretMotion::LineEnd, 1), pos(3, 7));
    place(&mut caret, &tree, pos(3, 9));
    assert_eq!(go(&mut caret, &tree, CaretMotion::LineStart, 1), pos(3, 8));
    assert_eq!(go(&mut caret, &tree, CaretMotion::LineEnd, 1), pos(3, 10));
}

#[test]
fn down_and_up_keep_a_sticky_column_and_clamp() {
    let tree = tree();
    let mut caret = entered(&tree);
    place(&mut caret, &tree, pos(2, 5));
    let j = |caret: &mut CaretEngine, n| go(caret, &tree, CaretMotion::Down, n);
    assert_eq!(j(&mut caret, 1), pos(3, 5));
    assert_eq!(
        j(&mut caret, 1),
        pos(3, 10),
        "the short wrapped line takes its nearest column"
    );
    assert_eq!(
        j(&mut caret, 1),
        pos(5, 5),
        "the original column comes back on a longer line"
    );
    assert_eq!(go(&mut caret, &tree, CaretMotion::Up, 3), pos(2, 5));
    assert_eq!(
        go(&mut caret, &tree, CaretMotion::Up, 1),
        pos(2, 5),
        "k clamps at the first line"
    );
    assert_eq!(j(&mut caret, 100), pos(7, 5), "j clamps at the last line");
}

#[test]
fn horizontal_motion_resets_the_sticky_column() {
    let tree = tree();
    let mut caret = entered(&tree);
    place(&mut caret, &tree, pos(2, 5));
    go(&mut caret, &tree, CaretMotion::Down, 2);
    go(&mut caret, &tree, CaretMotion::LineStart, 1);
    assert_eq!(go(&mut caret, &tree, CaretMotion::Up, 1), pos(3, 0));
}

// --- Document motions (`gg`, `G`) ---

#[test]
fn document_start_and_end_with_counts_go_to_lines() {
    let tree = tree();
    let mut caret = entered(&tree);
    assert_eq!(go(&mut caret, &tree, CaretMotion::DocumentEnd, 1), pos(7, 7));
    assert_eq!(go(&mut caret, &tree, CaretMotion::DocumentStart, 1), pos(2, 0));
    assert_eq!(
        go(&mut caret, &tree, CaretMotion::DocumentStart, 3),
        pos(3, 8),
        "3gg goes to line 3"
    );
    assert_eq!(
        go(&mut caret, &tree, CaretMotion::DocumentEnd, 4),
        pos(5, 0),
        "4G goes to line 4"
    );
    assert_eq!(go(&mut caret, &tree, CaretMotion::DocumentEnd, 100), pos(7, 0));
    assert_eq!(go(&mut caret, &tree, CaretMotion::DocumentStart, 100), pos(7, 0));
}

// --- Scroll-follow ---

#[test]
fn caret_outside_the_viewport_requests_scrolling_its_node_into_view() {
    let tree = tree();
    let mut caret = entered(&tree);
    let inside = caret.move_caret(&tree, CaretMotion::Right, 1, viewport()).unwrap();
    assert_eq!(inside.scroll_into_view, None);
    let outside = caret
        .move_caret(&tree, CaretMotion::DocumentEnd, 1, viewport())
        .unwrap();
    assert_eq!(outside.scroll_into_view, Some(7));
    let scrolled = CssRect {
        y: 1990.0,
        height: 100.0,
        ..viewport()
    };
    let followed = caret.move_caret(&tree, CaretMotion::Left, 1, scrolled).unwrap();
    assert_eq!(followed.scroll_into_view, None);
    assert_eq!(followed.overlay, caret.overlay(&tree));
}

// --- Selection (`v`, `V`, `o`) and yank ---

#[test]
fn characterwise_selection_includes_the_cursor_character_in_both_directions() {
    let tree = tree();
    let mut caret = entered(&tree);
    assert_eq!(caret.selected_text(&tree), "", "no selection yanks nothing");
    assert!(caret.toggle_selection());
    assert!(caret.is_selecting());
    assert_eq!(caret.selected_text(&tree), "h");
    go(&mut caret, &tree, CaretMotion::WordForward, 1);
    assert_eq!(caret.selected_text(&tree), "hello w");
    go(&mut caret, &tree, CaretMotion::LineEnd, 1);
    assert_eq!(caret.selected_text(&tree), "hello world.");

    place(&mut caret, &tree, pos(2, 10));
    caret.toggle_selection();
    caret.toggle_selection();
    go(&mut caret, &tree, CaretMotion::WordBackward, 1);
    assert_eq!(caret.selected_text(&tree), "world", "selection works backwards");
}

#[test]
fn selection_across_leaves_joins_them_with_newlines() {
    let tree = tree();
    let mut caret = entered(&tree);
    place(&mut caret, &tree, pos(2, 6));
    caret.toggle_selection();
    go(&mut caret, &tree, CaretMotion::Down, 3);
    assert_eq!(caret.cursor(), Some(pos(5, 6)));
    assert_eq!(caret.selected_text(&tree), "world.\nfoo-bar baz\nclick m");
}

#[test]
fn toggling_selection_off_keeps_the_cursor() {
    let tree = tree();
    let mut caret = entered(&tree);
    caret.toggle_selection();
    go(&mut caret, &tree, CaretMotion::Right, 3);
    assert!(!caret.toggle_selection());
    assert!(!caret.is_selecting());
    assert_eq!(caret.anchor(), None);
    assert_eq!(caret.cursor(), Some(pos(2, 3)));
    assert_eq!(caret.selected_text(&tree), "");
}

#[test]
fn selection_toggles_need_an_active_cursor() {
    let mut caret = CaretEngine::new();
    assert!(!caret.toggle_selection());
    assert!(!caret.toggle_line_selection());
    caret.swap_selection_ends();
    assert_eq!(caret.cursor(), None);
}

#[test]
fn linewise_selection_selects_whole_visual_lines() {
    let tree = tree();
    let mut caret = entered(&tree);
    place(&mut caret, &tree, pos(2, 3));
    assert!(caret.toggle_line_selection());
    assert!(caret.is_line_mode());
    assert_eq!(caret.selected_text(&tree), "hello world.");
    go(&mut caret, &tree, CaretMotion::Down, 1);
    assert_eq!(caret.selected_text(&tree), "hello world.\nfoo-bar ");
    go(&mut caret, &tree, CaretMotion::Down, 1);
    assert_eq!(caret.selected_text(&tree), "hello world.\nfoo-bar baz");
    assert!(!caret.toggle_line_selection());
    assert!(!caret.is_line_mode());
    assert_eq!(caret.selected_text(&tree), "");
}

#[test]
fn switching_between_v_and_capital_v_keeps_the_anchor() {
    let tree = tree();
    let mut caret = entered(&tree);
    place(&mut caret, &tree, pos(2, 6));
    caret.toggle_selection();
    go(&mut caret, &tree, CaretMotion::Right, 2);
    assert!(caret.toggle_line_selection());
    assert_eq!(caret.anchor(), Some(pos(2, 6)));
    assert_eq!(caret.selected_text(&tree), "hello world.");
    assert!(
        caret.toggle_selection(),
        "v in line mode switches to characterwise selection"
    );
    assert!(!caret.is_line_mode());
    assert_eq!(caret.selected_text(&tree), "wor");
}

#[test]
fn swap_selection_ends_moves_the_cursor_to_the_anchor() {
    let tree = tree();
    let mut caret = entered(&tree);
    place(&mut caret, &tree, pos(2, 6));
    caret.toggle_selection();
    go(&mut caret, &tree, CaretMotion::LineEnd, 1);
    caret.swap_selection_ends();
    assert_eq!(caret.cursor(), Some(pos(2, 6)));
    assert_eq!(caret.anchor(), Some(pos(2, 11)));
    assert_eq!(caret.selected_text(&tree), "world.");
    go(&mut caret, &tree, CaretMotion::LineStart, 1);
    assert_eq!(caret.selected_text(&tree), "hello world.");
}

// --- Overlay and link lookup ---

#[test]
fn overlay_reports_caret_rect_selection_rects_and_current_text() {
    let tree = tree();
    let mut caret = entered(&tree);
    go(&mut caret, &tree, CaretMotion::Right, 2);
    let overlay = caret.overlay(&tree);
    assert_eq!(
        overlay.caret_rect,
        CssRect {
            x: 20.0,
            y: 0.0,
            width: 2.0,
            height: 20.0,
        },
        "the caret is a 2 px bar at the character's left edge"
    );
    assert!(overlay.selection_rects.is_empty());
    assert!(!overlay.is_selecting);
    assert_eq!(overlay.current_text, "hello world.");

    caret.toggle_selection();
    go(&mut caret, &tree, CaretMotion::Down, 1);
    let overlay = caret.overlay(&tree);
    assert!(overlay.is_selecting);
    assert_eq!(overlay.selection_rects.len(), 2);
    assert_eq!(overlay.selection_rects[0].x, 20.0);
    assert_eq!(overlay.selection_rects[1].y, 20.0);
    assert_eq!(overlay.current_text, "foo-bar baz");
    assert_eq!(CaretEngine::new().overlay(&tree), CaretOverlay::default());
}

#[test]
fn overlay_in_line_mode_flags_line_mode() {
    let tree = tree();
    let mut caret = entered(&tree);
    caret.toggle_line_selection();
    let overlay = caret.overlay(&tree);
    assert!(overlay.is_line_mode);
    assert_eq!(overlay.selection_rects.len(), 1);
    assert_eq!(overlay.selection_rects[0].width, 120.0);
}

#[test]
fn enclosing_link_url_finds_the_link_around_the_caret() {
    let tree = tree();
    let mut caret = CaretEngine::new();
    assert_eq!(caret.enclosing_link_url(&tree), None);
    caret.enter(&tree, viewport());
    assert_eq!(caret.enclosing_link_url(&tree), None);
    go(&mut caret, &tree, CaretMotion::Down, 3);
    assert_eq!(caret.cursor().map(|c| c.node_id), Some(5));
    assert_eq!(caret.enclosing_link_url(&tree).as_deref(), Some(LINK));
}
