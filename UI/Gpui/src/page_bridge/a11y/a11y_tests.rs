/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Accessibility tree coverage: sanitizing full trees, delta validation and application, node lookup, element
//! queries for hint groups, hit testing, the per-view store, and wire decoding of deltas and content blocking.

use libipc_rust::wire::{Decoder, Encoder};

use super::*;

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect { x, y, width, height }
}

fn node(id: i64, parent_id: i64, children: &[i64], role: &str) -> AccessibilityNodeData {
    AccessibilityNodeData {
        id,
        parent_id,
        child_ids: children.to_vec(),
        role: role.to_owned(),
        ..AccessibilityNodeData::default()
    }
}

fn text(id: i64, parent_id: i64, name: &str) -> AccessibilityNodeData {
    AccessibilityNodeData {
        name: name.to_owned(),
        bounds: rect(0, 0, 10, 10),
        ..node(id, parent_id, &[], "text leaf")
    }
}

fn with_url(mut node: AccessibilityNodeData, url: &str) -> AccessibilityNodeData {
    node.details = Some(AccessibilityNodeDetails {
        url: url.to_owned(),
        ..AccessibilityNodeDetails::default()
    });
    node
}

/// 1 document > (2 section @(10,20) > (3 link > 4 "Docs"), 5 "Intro"), 6 textbox
fn basic_nodes() -> Vec<AccessibilityNodeData> {
    vec![
        AccessibilityNodeData {
            bounds: rect(0, 0, 1000, 1000),
            ..node(1, -1, &[2, 6], "document")
        },
        AccessibilityNodeData {
            bounds: rect(10, 20, 500, 100),
            ..node(2, 1, &[3, 5], "section")
        },
        AccessibilityNodeData {
            bounds: rect(5, 5, 40, 10),
            ..with_url(node(3, 2, &[4], "link"), "https://example.com/docs")
        },
        text(4, 3, "Docs"),
        AccessibilityNodeData {
            bounds: rect(0, 50, 100, 20),
            ..text(5, 2, "Intro")
        },
        AccessibilityNodeData {
            is_editable: true,
            bounds: rect(0, 200, 300, 30),
            ..node(6, 1, &[], "textbox")
        },
    ]
}

fn basic_tree() -> A11yTree {
    let mut tree = A11yTree::new();
    tree.update_tree(basic_nodes(), 1);
    tree
}

fn delta(changed: Vec<AccessibilityNodeData>, removed: &[i64]) -> AccessibilityTreeDelta {
    AccessibilityTreeDelta {
        changed_nodes: changed,
        removed_ids: removed.to_vec(),
    }
}

fn changed_node(tree: &A11yTree, id: i64) -> AccessibilityNodeData {
    tree.node(id).cloned().expect("node exists")
}

// --- Full trees ---

#[test]
fn new_tree_is_empty() {
    let tree = A11yTree::new();
    assert!(tree.is_empty());
    assert_eq!(tree.len(), 0);
    assert_eq!(tree.root_id(), -1);
    assert!(tree.root().is_none());
    assert!(tree.nodes_in_dfs_order().is_empty());
    assert!(tree.hit_test(1.0, 1.0).is_none());
}

#[test]
fn update_tree_stores_nodes_root_sequence_and_focus() {
    let mut nodes = basic_nodes();
    nodes[5].is_focused = true;
    let mut tree = A11yTree::new();
    let generation = tree.generation();
    tree.update_tree(nodes, 42);
    assert_eq!(tree.len(), 6);
    assert_eq!(tree.root_id(), 1);
    assert_eq!(tree.root().map(|n| n.role.as_str()), Some("document"));
    assert_eq!(tree.sequence(), 42);
    assert_eq!(tree.focused_node_id(), Some(6));
    assert_ne!(tree.generation(), generation);
    assert_eq!(tree.nodes_in_dfs_order(), vec![1, 2, 3, 4, 5, 6]);
}

#[test]
fn update_tree_replaces_the_previous_tree() {
    let mut tree = basic_tree();
    tree.update_tree(vec![node(10, -1, &[11], "document"), text(11, 10, "only")], 2);
    assert_eq!(tree.len(), 2);
    assert!(tree.node(1).is_none());
    assert_eq!(tree.root_id(), 10);
    assert_eq!(tree.focused_node_id(), None);
}

#[test]
fn sanitizing_drops_unreachable_duplicate_and_cyclic_nodes() {
    let nodes = vec![
        node(1, -1, &[2, 99, 3], "document"),
        node(2, 1, &[1, 3], "section"), // cycle to the root and a second claim on 3
        node(3, 1, &[], "button"),
        node(3, 1, &[], "duplicate"),
        node(7, 1, &[], "orphan"), // never listed as a child
    ];
    let mut tree = A11yTree::new();
    tree.update_tree(nodes, 1);
    assert_eq!(tree.len(), 3);
    assert!(tree.node(7).is_none());
    assert_eq!(
        tree.node(1).unwrap().child_ids,
        vec![2, 3],
        "missing child 99 is dropped"
    );
    assert_eq!(tree.node(2).unwrap().child_ids, Vec::<i64>::new());
    assert_eq!(tree.node(3).unwrap().role, "button", "the first duplicate wins");
    assert_eq!(tree.node(3).unwrap().parent_id, 1);
    // A repaired tree cannot accept deltas until a clean tree arrives.
    assert_eq!(
        tree.apply_delta(AccessibilityTreeDelta::default(), 1, 2),
        DeltaApplyResult::NeedsFullTree
    );
}

#[test]
fn sanitizing_fixes_wrong_parent_ids() {
    let mut nodes = basic_nodes();
    nodes[3].parent_id = 6;
    let mut tree = A11yTree::new();
    tree.update_tree(nodes, 1);
    assert_eq!(tree.node(4).unwrap().parent_id, 3);
}

#[test]
fn a_tree_without_root_is_empty() {
    let mut tree = A11yTree::new();
    tree.update_tree(vec![node(2, 1, &[], "section")], 1);
    assert!(tree.is_empty());
    assert_eq!(tree.root_id(), -1);
    tree.update_tree(Vec::new(), 2);
    assert!(tree.is_empty());
}

#[test]
fn sanitizing_caps_tree_depth() {
    let depth = MAX_TREE_DEPTH as i64 + 5;
    let nodes: Vec<_> = (0..=depth)
        .map(|id| {
            let children: Vec<i64> = if id < depth { vec![id + 1] } else { Vec::new() };
            node(id, if id == 0 { -1 } else { id - 1 }, &children, "group")
        })
        .collect();
    let mut tree = A11yTree::new();
    tree.update_tree(nodes, 1);
    assert_eq!(tree.len(), MAX_TREE_DEPTH + 1);
}

// --- Deltas ---

#[test]
fn delta_updates_a_node_and_advances_the_sequence() {
    let mut tree = basic_tree();
    let mut five = changed_node(&tree, 5);
    five.name = "Introduction".to_owned();
    let generation = tree.generation();
    assert_eq!(
        tree.apply_delta(delta(vec![five], &[]), 1, 2),
        DeltaApplyResult::Applied { removed_ids: vec![] }
    );
    assert_eq!(tree.node(5).unwrap().name, "Introduction");
    assert_eq!(tree.sequence(), 2);
    assert_ne!(tree.generation(), generation);
}

#[test]
fn delta_with_a_stale_base_sequence_needs_a_full_tree() {
    let mut tree = basic_tree();
    assert_eq!(
        tree.apply_delta(AccessibilityTreeDelta::default(), 0, 2),
        DeltaApplyResult::NeedsFullTree
    );
    assert_eq!(tree.sequence(), 1);
    assert_eq!(
        A11yTree::new().apply_delta(AccessibilityTreeDelta::default(), 0, 1),
        DeltaApplyResult::NeedsFullTree,
        "an empty tree cannot take a delta"
    );
}

#[test]
fn delta_adds_and_removes_children() {
    let mut tree = basic_tree();
    let mut section = changed_node(&tree, 2);
    section.child_ids = vec![3, 7];
    let result = tree.apply_delta(delta(vec![section, text(7, 2, "New")], &[5]), 1, 2);
    assert_eq!(result, DeltaApplyResult::Applied { removed_ids: vec![5] });
    assert!(tree.node(5).is_none());
    assert_eq!(tree.node(7).unwrap().parent_id, 2);
    assert_eq!(tree.nodes_in_dfs_order(), vec![1, 2, 3, 4, 7, 6]);
}

#[test]
fn delta_moves_an_unchanged_node_to_a_new_parent() {
    let mut tree = basic_tree();
    let mut root = changed_node(&tree, 1);
    root.child_ids = vec![2, 6, 5];
    let mut section = changed_node(&tree, 2);
    section.child_ids = vec![3];
    assert!(matches!(
        tree.apply_delta(delta(vec![root, section], &[]), 1, 2),
        DeltaApplyResult::Applied { .. }
    ));
    assert_eq!(tree.node(5).unwrap().parent_id, 1, "the unchanged node is reparented");
    assert_eq!(tree.nodes_in_dfs_order(), vec![1, 2, 3, 4, 6, 5]);
}

#[test]
fn delta_rejects_invalid_changes_without_mutating() {
    let tree = basic_tree();
    let mut five = changed_node(&tree, 5);
    five.name = "changed".to_owned();
    let mut root_steals = changed_node(&tree, 1);
    root_steals.child_ids = vec![2, 6, 5]; // 5 stays listed under unchanged node 2
    let mut root_drops = changed_node(&tree, 1);
    root_drops.child_ids = vec![2]; // 6 is neither removed nor moved
    let mut double = changed_node(&tree, 2);
    double.child_ids = vec![3, 3, 5];
    let mut self_cycle = changed_node(&tree, 2);
    self_cycle.child_ids = vec![3, 5, 1];
    let cases = [
        ("negative changed id", delta(vec![text(-2, 1, "x")], &[])),
        ("duplicate changed id", delta(vec![five.clone(), five.clone()], &[])),
        ("removing the root", delta(vec![], &[1])),
        ("removing a missing node", delta(vec![], &[99])),
        ("removed and changed", delta(vec![five.clone()], &[5])),
        ("removed twice", delta(vec![], &[5, 5])),
        ("removed but still listed by its parent", delta(vec![], &[5])),
        ("new node without a parent", delta(vec![text(9, 1, "x")], &[])),
        ("child that does not exist", {
            let mut s = changed_node(&tree, 2);
            s.child_ids = vec![3, 5, 99];
            delta(vec![s], &[])
        }),
        ("stolen from an unchanged parent", delta(vec![root_steals], &[])),
        ("child left behind", delta(vec![root_drops], &[])),
        ("child listed twice", delta(vec![double], &[])),
        ("root as a child", delta(vec![self_cycle], &[])),
    ];
    for (name, d) in cases {
        let mut copy = basic_tree();
        assert_eq!(copy.apply_delta(d, 1, 2), DeltaApplyResult::NeedsFullTree, "{name}");
        assert_eq!(copy.sequence(), 1, "{name}");
        assert_eq!(copy.nodes_in_dfs_order(), vec![1, 2, 3, 4, 5, 6], "{name}");
        assert_eq!(copy.node(5).unwrap().name, "Intro", "{name}");
    }
}

#[test]
fn delta_tracks_focus_changes_and_removal_of_the_focused_node() {
    let mut tree = basic_tree();
    let mut six = changed_node(&tree, 6);
    six.is_focused = true;
    tree.apply_delta(delta(vec![six.clone()], &[]), 1, 2);
    assert_eq!(tree.focused_node_id(), Some(6));
    six.is_focused = false;
    tree.apply_delta(delta(vec![six], &[]), 2, 3);
    assert_eq!(tree.focused_node_id(), None);

    tree.set_focused_node(5);
    let mut section = changed_node(&tree, 2);
    section.child_ids = vec![3];
    tree.apply_delta(delta(vec![section], &[5]), 3, 4);
    assert_eq!(tree.focused_node_id(), None, "removing the focused node clears focus");
}

#[test]
fn unsequenced_delta_ignores_sequence_numbers() {
    let mut tree = basic_tree();
    let mut five = changed_node(&tree, 5);
    five.name = "x".to_owned();
    assert_eq!(tree.apply_delta_unsequenced(delta(vec![five], &[])), Some(vec![]));
    assert_eq!(tree.sequence(), 1);
    assert_eq!(tree.apply_delta_unsequenced(delta(vec![], &[99])), None);
}

#[test]
fn delta_round_trips_over_the_wire_and_rejects_bad_payloads() {
    let mut section = basic_nodes().remove(1);
    section.child_ids = vec![3];
    let original = delta(vec![section], &[5]);
    let mut encoder = Encoder::new();
    encoder.encode(&original).unwrap();
    let (bytes, _) = encoder.finish();
    let mut decoder = Decoder::new(&bytes, []);
    assert_eq!(decoder.decode::<AccessibilityTreeDelta>().unwrap(), original);
    assert!(decoder.is_at_end());

    let truncated = &bytes[..bytes.len() - 1];
    assert!(Decoder::new(truncated, []).decode::<AccessibilityTreeDelta>().is_err());
}

// --- Lookup and queries ---

#[test]
fn set_focused_node_marks_one_node_and_ignores_unknown_ids() {
    let mut tree = basic_tree();
    tree.set_focused_node(6);
    assert_eq!(tree.focused_node_id(), Some(6));
    assert!(tree.node(6).unwrap().is_focused);
    tree.set_focused_node(5);
    assert!(!tree.node(6).unwrap().is_focused);
    tree.set_focused_node(99);
    assert_eq!(tree.focused_node_id(), None);
}

#[test]
fn bounds_in_viewport_sum_ancestor_origins() {
    let tree = basic_tree();
    assert_eq!(
        tree.bounds_in_viewport(3),
        CssRect {
            x: 15.0,
            y: 25.0,
            width: 40.0,
            height: 10.0,
        }
    );
    assert_eq!(tree.bounds_in_viewport(4).x, 15.0);
    assert_eq!(tree.bounds_in_viewport(99), CssRect::default());
    let mut nodes = basic_nodes();
    nodes[4].bounds = Rect::default();
    let mut tree = A11yTree::new();
    tree.update_tree(nodes, 1);
    assert_eq!(
        tree.bounds_in_viewport(5),
        CssRect::default(),
        "empty bounds stay empty"
    );
}

#[test]
fn resolve_accessibility_bounds_makes_bounds_viewport_relative() {
    let mut nodes = basic_nodes();
    nodes[1].bounds = Rect::default(); // the section passes its parent's origin through
    resolve_accessibility_bounds(&mut nodes);
    assert_eq!(nodes[2].bounds, rect(5, 5, 40, 10));
    assert_eq!(nodes[3].bounds, rect(5, 5, 10, 10));
    assert_eq!(nodes[5].bounds, rect(0, 200, 300, 30));
}

#[test]
fn accessible_text_uses_the_name_or_descendant_text() {
    let tree = basic_tree();
    assert_eq!(tree.accessible_text(4), "Docs");
    assert_eq!(tree.accessible_text(3), "Docs");
    assert_eq!(tree.accessible_text(2), "Docs Intro");
    assert_eq!(tree.accessible_text(99), "");
    assert_eq!(tree.text_leaf_ids(), vec![4, 5]);
    assert_eq!(tree.text_leaves().iter().map(|n| n.id).collect::<Vec<_>>(), vec![4, 5]);
}

#[test]
fn enclosing_link_url_walks_up_to_the_nearest_link() {
    let tree = basic_tree();
    assert_eq!(tree.enclosing_link_url(4).as_deref(), Some("https://example.com/docs"));
    assert_eq!(tree.enclosing_link_url(3).as_deref(), Some("https://example.com/docs"));
    assert_eq!(tree.enclosing_link_url(5), None);
    assert_eq!(tree.enclosing_link_url(99), None);
}

#[test]
fn hit_test_returns_the_deepest_node_under_the_point() {
    let tree = basic_tree();
    assert_eq!(tree.hit_test(16.0, 26.0).map(|n| n.id), Some(4));
    assert_eq!(tree.hit_test(50.0, 30.0).map(|n| n.id), Some(3));
    assert_eq!(tree.hit_test(400.0, 100.0).map(|n| n.id), Some(2));
    assert_eq!(tree.hit_test(10.0, 210.0).map(|n| n.id), Some(6));
    assert_eq!(tree.hit_test(900.0, 900.0).map(|n| n.id), Some(1));
    assert!(tree.hit_test(5000.0, 5.0).is_none());
}

#[test]
fn element_queries_match_hint_groups() {
    let nodes = vec![
        AccessibilityNodeData {
            bounds: rect(0, 0, 1000, 1000),
            ..node(1, -1, &(2..=14).collect::<Vec<_>>(), "document")
        },
        with_url(node(2, 1, &[], "link"), "https://a.example"),
        with_url(node(3, 1, &[], "generic"), "https://b.example"), // a URL makes a link
        node(4, 1, &[], "button"),
        AccessibilityNodeData {
            is_disabled: true,
            ..node(5, 1, &[], "button")
        },
        AccessibilityNodeData {
            has_click_listener: true,
            ..node(6, 1, &[], "generic")
        },
        AccessibilityNodeData {
            is_editable: true,
            ..node(7, 1, &[], "textbox")
        },
        AccessibilityNodeData {
            is_editable: true,
            is_read_only: true,
            ..node(8, 1, &[], "textbox")
        },
        node(9, 1, &[], "image"),
        node(10, 1, &[], "video"),
        with_url(node(11, 1, &[], "generic"), "https://c.example/clip.WEBM"),
        AccessibilityNodeData {
            heading_level: 2,
            ..node(12, 1, &[], "generic")
        },
        node(13, 1, &[], "checkbox"),
        node(14, 1, &[], "paragraph"),
    ];
    let mut tree = A11yTree::new();
    tree.update_tree(nodes, 1);
    let ids = |elements: Vec<A11yElement>| elements.into_iter().map(|e| e.node_id).collect::<Vec<_>>();
    assert_eq!(ids(tree.links()), vec![2, 3, 11]);
    assert_eq!(ids(tree.clickable_elements()), vec![2, 3, 4, 6, 7, 8, 11, 13]);
    assert_eq!(ids(tree.editable_inputs()), vec![7], "read-only inputs are excluded");
    assert_eq!(ids(tree.images()), vec![9]);
    assert_eq!(ids(tree.media()), vec![10, 11]);
    assert_eq!(ids(tree.headings()), vec![12]);
}

#[test]
fn elements_inherit_text_and_link_urls() {
    let mut nodes = basic_nodes();
    nodes[4] = AccessibilityNodeData {
        child_ids: vec![],
        ..node(5, 2, &[], "image")
    };
    nodes[2].child_ids = vec![4, 7];
    nodes.push(node(7, 3, &[], "image"));
    let mut tree = A11yTree::new();
    tree.update_tree(nodes, 1);
    let link = &tree.links()[0];
    assert_eq!(link.name, "Docs", "a nameless link uses its text");
    assert_eq!(link.url.as_deref(), Some("https://example.com/docs"));
    assert_eq!(link.bounds.x, 15.0);
    let images = tree.images();
    assert_eq!(images[0].node_id, 7);
    assert_eq!(
        images[0].url.as_deref(),
        Some("https://example.com/docs"),
        "an image in a link carries the link URL"
    );
    assert_eq!(images[1].url, None);
}

// --- Per-view store ---

#[test]
fn store_keeps_one_tree_per_view() {
    let mut store = A11yTreeStore::new();
    assert!(store.tree(1).is_none());
    assert_eq!(
        store.apply_delta(1, AccessibilityTreeDelta::default(), 0, 1),
        DeltaApplyResult::NeedsFullTree
    );
    store.update_tree(1, basic_nodes(), 3);
    store.update_tree(2, vec![node(10, -1, &[], "document")], 1);
    assert_eq!(store.tree(1).unwrap().len(), 6);
    assert_eq!(store.tree(2).unwrap().root_id(), 10);

    let mut five = changed_node(store.tree(1).unwrap(), 5);
    five.name = "x".to_owned();
    assert!(matches!(
        store.apply_delta(1, delta(vec![five], &[]), 3, 4),
        DeltaApplyResult::Applied { .. }
    ));
    assert_eq!(store.tree(1).unwrap().sequence(), 4);

    store.set_focused_node(1, 6);
    store.set_focused_node(9, 6);
    assert_eq!(store.tree(1).unwrap().focused_node_id(), Some(6));
    store.tree_mut(2).unwrap().set_focused_node(10);
    assert_eq!(store.tree(2).unwrap().focused_node_id(), Some(10));

    assert!(store.remove_view(1).is_some());
    assert!(store.tree(1).is_none());
    assert!(store.remove_view(1).is_none());
}

// --- Content blocking ---

#[test]
fn content_blocking_snapshot_counts_blocked_resources_and_reports_state() {
    let resource = |host: &str| BlockedResource {
        host: host.to_owned(),
        kind: "script".to_owned(),
    };
    let mut snapshot = ContentBlockingSnapshot {
        site: Some("news.example".to_owned()),
        state: ContentBlockingState::Enabled,
        blocked_resources: vec![resource("a.example"), resource("b.example"), resource("a.example")],
    };
    assert_eq!(snapshot.blocked_count(), 3);
    assert!(snapshot.is_enabled());
    for (state, enabled) in [
        (ContentBlockingState::Unavailable, false),
        (ContentBlockingState::Disabled, false),
        (ContentBlockingState::SiteDisabled, false),
        (ContentBlockingState::Enabled, true),
        (ContentBlockingState::NoRules, true),
    ] {
        snapshot.state = state;
        assert_eq!(snapshot.is_enabled(), enabled, "{state:?}");
    }
    assert_eq!(ContentBlockingSnapshot::default().blocked_count(), 0);
}

#[test]
fn content_blocking_state_decoding_rejects_unknown_values() {
    for value in 0u8..=4 {
        let mut encoder = Encoder::new();
        encoder.encode(&value).unwrap();
        let (bytes, _) = encoder.finish();
        let state: ContentBlockingState = Decoder::new(&bytes, []).decode().unwrap();
        assert_eq!(state as u8, value);
    }
    let mut encoder = Encoder::new();
    encoder.encode(&5u8).unwrap();
    let (bytes, _) = encoder.finish();
    assert!(Decoder::new(&bytes, []).decode::<ContentBlockingState>().is_err());
}
