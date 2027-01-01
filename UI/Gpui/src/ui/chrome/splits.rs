/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Multi-pane split-tree geometry, operations, directional focus, and GPUI layout renderer.
//!
//! Convention (matching GPUI, Qt, i3, and sway):
//! - `SplitDirection::Horizontal` places `first` on the left and `second` on the right with a
//!   vertical divider of width `gap`.
//! - `SplitDirection::Vertical` places `first` on top and `second` on the bottom with a
//!   horizontal divider of height `gap`.

use gpui::prelude::*;
use gpui::{AnyElement, Bounds, Context, MouseButton, Pixels, Window, canvas, div, px};

use super::{ActionHandler, ChromeAction};
use crate::contract::{ResolvedTheme, SplitDirection, SplitNode};
use crate::types::ViewId;
use crate::ui::theme::color;

const MIN_RATIO: f32 = 0.1;
const MAX_RATIO: f32 = 0.9;
const MIN_SPLIT_PANE_RADIUS: f32 = 8.0;

/// Whole-pixel rectangle used to place Wayland subsurfaces without fractional seams.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl LayoutRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub fn center(self) -> (f32, f32) {
        (
            self.x as f32 + self.width as f32 * 0.5,
            self.y as f32 + self.height as f32 * 0.5,
        )
    }

    pub fn from_f32_floor(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x: x.floor() as i32,
            y: y.floor() as i32,
            width: width.floor().max(0.0) as i32,
            height: height.floor().max(0.0) as i32,
        }
    }

    pub fn area(self) -> i64 {
        i64::from(self.width.max(0)) * i64::from(self.height.max(0))
    }
}

/// Whole-pixel rectangle describing a rendered divider between two split siblings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DividerRect {
    pub rect: LayoutRect,
    pub direction: SplitDirection,
}

/// Direction for spatial pane focus navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusDir {
    Left,
    Right,
    Up,
    Down,
}

/// Splits the leaf matching `target` into a balanced pair containing `target` and `new_view`.
pub fn split_pane(root: SplitNode, target: ViewId, new_view: ViewId, direction: SplitDirection) -> SplitNode {
    match root {
        SplitNode::Leaf(view) if view == target => SplitNode::Split {
            direction,
            ratio: 0.5,
            first: Box::new(SplitNode::Leaf(view)),
            second: Box::new(SplitNode::Leaf(new_view)),
        },
        SplitNode::Leaf(view) => SplitNode::Leaf(view),
        SplitNode::Split {
            direction: dir,
            ratio,
            first,
            second,
        } => {
            if contains_view(&first, target) {
                SplitNode::Split {
                    direction: dir,
                    ratio,
                    first: Box::new(split_pane(*first, target, new_view, direction)),
                    second,
                }
            } else {
                SplitNode::Split {
                    direction: dir,
                    ratio,
                    first,
                    second: Box::new(split_pane(*second, target, new_view, direction)),
                }
            }
        }
    }
}

/// Removes `target` from the split tree and collapses its parent split to the surviving sibling.
pub fn close_pane(root: SplitNode, target: ViewId) -> Option<SplitNode> {
    match root {
        SplitNode::Leaf(view) if view == target => None,
        SplitNode::Leaf(view) => Some(SplitNode::Leaf(view)),
        SplitNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let next_first = close_pane(*first, target);
            let next_second = close_pane(*second, target);
            match (next_first, next_second) {
                (None, None) => None,
                (Some(node), None) | (None, Some(node)) => Some(node),
                (Some(first), Some(second)) => Some(SplitNode::Split {
                    direction,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
            }
        }
    }
}

/// Resizes the innermost split containing `target`.
///
/// A positive `delta` always grows `target`'s branch; a negative `delta` shrinks it.
/// Resulting split ratios are clamped to `[0.1, 0.9]`.
pub fn resize_pane(root: SplitNode, target: ViewId, delta: f32) -> SplitNode {
    let (node, _) = resize_pane_inner(root, target, delta);
    node
}

fn resize_pane_inner(root: SplitNode, target: ViewId, delta: f32) -> (SplitNode, bool) {
    match root {
        SplitNode::Leaf(view) => (SplitNode::Leaf(view), view == target),
        SplitNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let in_first = contains_view(&first, target);
            let in_second = contains_view(&second, target);
            if in_first {
                let (next_first, resized_deeper) = if matches!(*first, SplitNode::Split { .. }) {
                    resize_pane_inner(*first, target, delta)
                } else {
                    (*first, false)
                };
                let next_ratio = if resized_deeper {
                    ratio
                } else {
                    (ratio + delta).clamp(MIN_RATIO, MAX_RATIO)
                };
                (
                    SplitNode::Split {
                        direction,
                        ratio: next_ratio,
                        first: Box::new(next_first),
                        second,
                    },
                    true,
                )
            } else if in_second {
                let (next_second, resized_deeper) = if matches!(*second, SplitNode::Split { .. }) {
                    resize_pane_inner(*second, target, delta)
                } else {
                    (*second, false)
                };
                let next_ratio = if resized_deeper {
                    ratio
                } else {
                    (ratio - delta).clamp(MIN_RATIO, MAX_RATIO)
                };
                (
                    SplitNode::Split {
                        direction,
                        ratio: next_ratio,
                        first,
                        second: Box::new(next_second),
                    },
                    true,
                )
            } else {
                (
                    SplitNode::Split {
                        direction,
                        ratio,
                        first,
                        second,
                    },
                    false,
                )
            }
        }
    }
}

/// Computes exact whole-pixel pane rectangles and divider rectangles with zero gaps.
pub fn compute_layout(root: &SplitNode, bounds: LayoutRect, gap: f32) -> (Vec<(ViewId, LayoutRect)>, Vec<DividerRect>) {
    let gap_px = gap.round().max(0.0) as i32;
    let mut panes = Vec::new();
    let mut dividers = Vec::new();
    compute_layout_inner(root, bounds, gap_px, &mut panes, &mut dividers);
    (panes, dividers)
}

fn compute_layout_inner(
    node: &SplitNode,
    bounds: LayoutRect,
    gap_px: i32,
    panes: &mut Vec<(ViewId, LayoutRect)>,
    dividers: &mut Vec<DividerRect>,
) {
    match node {
        SplitNode::Leaf(view) => panes.push((*view, bounds)),
        SplitNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let clamped = ratio.clamp(MIN_RATIO, MAX_RATIO);
            match direction {
                SplitDirection::Horizontal => {
                    let effective_gap = gap_px.min(bounds.width.max(0));
                    let available = (bounds.width - effective_gap).max(0);
                    let first_w = ((available as f32) * clamped).floor() as i32;
                    let divider_x = bounds.x + first_w;
                    let second_x = divider_x + effective_gap;
                    let second_w = (bounds.right() - second_x).max(0);
                    let first_rect = LayoutRect::new(bounds.x, bounds.y, first_w, bounds.height);
                    let second_rect = LayoutRect::new(second_x, bounds.y, second_w, bounds.height);
                    if effective_gap > 0 {
                        dividers.push(DividerRect {
                            rect: LayoutRect::new(divider_x, bounds.y, effective_gap, bounds.height),
                            direction: *direction,
                        });
                    }
                    compute_layout_inner(first, first_rect, gap_px, panes, dividers);
                    compute_layout_inner(second, second_rect, gap_px, panes, dividers);
                }
                SplitDirection::Vertical => {
                    let effective_gap = gap_px.min(bounds.height.max(0));
                    let available = (bounds.height - effective_gap).max(0);
                    let first_h = ((available as f32) * clamped).floor() as i32;
                    let divider_y = bounds.y + first_h;
                    let second_y = divider_y + effective_gap;
                    let second_h = (bounds.bottom() - second_y).max(0);
                    let first_rect = LayoutRect::new(bounds.x, bounds.y, bounds.width, first_h);
                    let second_rect = LayoutRect::new(bounds.x, second_y, bounds.width, second_h);
                    if effective_gap > 0 {
                        dividers.push(DividerRect {
                            rect: LayoutRect::new(bounds.x, divider_y, bounds.width, effective_gap),
                            direction: *direction,
                        });
                    }
                    compute_layout_inner(first, first_rect, gap_px, panes, dividers);
                    compute_layout_inner(second, second_rect, gap_px, panes, dividers);
                }
            }
        }
    }
}

/// Finds the best neighboring pane from `current` in the given cardinal direction.
pub fn focus_direction(layout: &[(ViewId, LayoutRect)], current: ViewId, dir: FocusDir) -> Option<ViewId> {
    let (_, cur) = layout.iter().copied().find(|(view, _)| *view == current)?;
    let (cx, cy) = cur.center();

    let mut best_overlapping: Option<(i32, i32, i32, ViewId)> = None;
    let mut best_fallback: Option<(i64, ViewId)> = None;

    for &(view, rect) in layout {
        if view == current {
            continue;
        }
        let (rx, ry) = rect.center();
        let (in_dir, primary_gap, overlap, center_offset) = match dir {
            FocusDir::Left => (
                rx < cx && rect.right() <= cur.right(),
                cur.x - rect.right(),
                interval_overlap(cur.y, cur.bottom(), rect.y, rect.bottom()),
                ((cy - ry).abs() * 10.0) as i32,
            ),
            FocusDir::Right => (
                rx > cx && rect.x >= cur.x,
                rect.x - cur.right(),
                interval_overlap(cur.y, cur.bottom(), rect.y, rect.bottom()),
                ((cy - ry).abs() * 10.0) as i32,
            ),
            FocusDir::Up => (
                ry < cy && rect.bottom() <= cur.bottom(),
                cur.y - rect.bottom(),
                interval_overlap(cur.x, cur.right(), rect.x, rect.right()),
                ((cx - rx).abs() * 10.0) as i32,
            ),
            FocusDir::Down => (
                ry > cy && rect.y >= cur.y,
                rect.y - cur.bottom(),
                interval_overlap(cur.x, cur.right(), rect.x, rect.right()),
                ((cx - rx).abs() * 10.0) as i32,
            ),
        };
        if !in_dir {
            continue;
        }
        let clamped_gap = primary_gap.max(0);
        if overlap > 0 {
            let candidate = (clamped_gap, -overlap, center_offset, view);
            if best_overlapping.is_none_or(|best| candidate < best) {
                best_overlapping = Some(candidate);
            }
        } else {
            let dx = (rx - cx) as i64;
            let dy = (ry - cy) as i64;
            let dist_sq = dx * dx + dy * dy;
            if best_fallback.is_none_or(|(best_dist, _)| dist_sq < best_dist) {
                best_fallback = Some((dist_sq, view));
            }
        }
    }

    best_overlapping
        .map(|(_, _, _, view)| view)
        .or_else(|| best_fallback.map(|(_, view)| view))
}

fn interval_overlap(a_start: i32, a_end: i32, b_start: i32, b_end: i32) -> i32 {
    (a_end.min(b_end) - a_start.max(b_start)).max(0)
}

pub fn leaf_count(root: &SplitNode) -> usize {
    match root {
        SplitNode::Leaf(_) => 1,
        SplitNode::Split { first, second, .. } => leaf_count(first) + leaf_count(second),
    }
}

pub fn contains_view(root: &SplitNode, target: ViewId) -> bool {
    match root {
        SplitNode::Leaf(view) => *view == target,
        SplitNode::Split { first, second, .. } => contains_view(first, target) || contains_view(second, target),
    }
}

/// Shows `new_view` in the leaf that shows `target`.
pub fn replace_view(root: &mut SplitNode, target: ViewId, new_view: ViewId) {
    match root {
        SplitNode::Leaf(view) if *view == target => *view = new_view,
        SplitNode::Leaf(_) => {}
        SplitNode::Split { first, second, .. } => {
            replace_view(first, target, new_view);
            replace_view(second, target, new_view);
        }
    }
}

pub fn all_views(root: &SplitNode) -> Vec<ViewId> {
    let mut views = Vec::new();
    collect_views(root, &mut views);
    views
}

fn collect_views(node: &SplitNode, out: &mut Vec<ViewId>) {
    match node {
        SplitNode::Leaf(view) => out.push(*view),
        SplitNode::Split { first, second, .. } => {
            collect_views(first, out);
            collect_views(second, out);
        }
    }
}

/// Renders the split tree using whole-pixel layout rectangles when `container_bounds` is known.
#[allow(clippy::too_many_arguments)]
pub fn render_split_tree<S: 'static>(
    root: &SplitNode,
    active_view: ViewId,
    container_bounds: Option<Bounds<Pixels>>,
    gap: f32,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    render_pane: &impl Fn(ViewId, &Context<S>) -> AnyElement,
    active_overlays: Vec<AnyElement>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    let multiple = leaf_count(root) > 1;
    let rect_opt = container_bounds.and_then(|bounds| {
        let w = f32::from(bounds.size.width).floor() as i32;
        let h = f32::from(bounds.size.height).floor() as i32;
        (w > 0 && h > 0).then_some(LayoutRect::new(0, 0, w, h))
    });

    if let Some(bounds) = rect_opt {
        let (panes, dividers) = compute_layout(root, bounds, gap);
        let mut active_overlays = Some(active_overlays);
        let mut root_el = div().relative().size_full().overflow_hidden();

        for (view, rect) in panes {
            let is_active = view == active_view;
            let overlays = if is_active {
                active_overlays.take().unwrap_or_default()
            } else {
                Vec::new()
            };
            let pane_el = render_single_pane_container(
                view,
                is_active,
                multiple,
                theme,
                cx,
                render_pane(view, cx),
                overlays,
                on_action,
            )
            .absolute()
            .left(px(rect.x as f32))
            .top(px(rect.y as f32))
            .w(px(rect.width as f32))
            .h(px(rect.height as f32));
            root_el = root_el.child(pane_el);
        }

        for (index, divider) in dividers.into_iter().enumerate() {
            root_el = root_el.child(render_divider(index, divider, theme));
        }

        // Preserve a measurement canvas if Phase 2 tracks bounds through the tree container.
        return root_el
            .child(canvas(|_, _, _| (), |_, _, _, _| ()).absolute().size_full())
            .into_any_element();
    }

    let mut active_overlays = Some(active_overlays);
    render_split_flex(
        root,
        active_view,
        multiple,
        gap.round().max(0.0),
        theme,
        cx,
        render_pane,
        &mut active_overlays,
        on_action,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_split_flex<S: 'static>(
    node: &SplitNode,
    active_view: ViewId,
    multiple: bool,
    gap_px: f32,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    render_pane: &impl Fn(ViewId, &Context<S>) -> AnyElement,
    active_overlays: &mut Option<Vec<AnyElement>>,
    on_action: &ActionHandler<S>,
) -> AnyElement {
    match node {
        SplitNode::Leaf(view) => {
            let is_active = *view == active_view;
            let overlays = if is_active {
                active_overlays.take().unwrap_or_default()
            } else {
                Vec::new()
            };
            render_single_pane_container(
                *view,
                is_active,
                multiple,
                theme,
                cx,
                render_pane(*view, cx),
                overlays,
                on_action,
            )
            .flex_1()
            .min_w_0()
            .min_h_0()
            .into_any_element()
        }
        SplitNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let clamped = ratio.clamp(MIN_RATIO, MAX_RATIO);
            let first_el = render_split_flex(
                first,
                active_view,
                multiple,
                gap_px,
                theme,
                cx,
                render_pane,
                active_overlays,
                on_action,
            );
            let second_el = render_split_flex(
                second,
                active_view,
                multiple,
                gap_px,
                theme,
                cx,
                render_pane,
                active_overlays,
                on_action,
            );
            let first_grow = clamped;
            let second_grow = (1.0 - clamped).max(MIN_RATIO);

            let container = match direction {
                SplitDirection::Horizontal => div().flex().flex_row().size_full().min_w_0().min_h_0(),
                SplitDirection::Vertical => div().flex().flex_col().size_full().min_w_0().min_h_0(),
            };
            let divider = match direction {
                SplitDirection::Horizontal => div()
                    .flex()
                    .flex_none()
                    .w(px(gap_px))
                    .h_full()
                    .bg(color(theme.tab_bar_bg)),
                SplitDirection::Vertical => div()
                    .flex()
                    .flex_none()
                    .h(px(gap_px))
                    .w_full()
                    .bg(color(theme.tab_bar_bg)),
            };

            container
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .min_h_0()
                        .flex_basis(px(0.0))
                        .map(|el| {
                            let mut el = el;
                            el.style().flex_grow = Some(first_grow);
                            el
                        })
                        .child(first_el),
                )
                .when(gap_px > 0.0, |el| el.child(divider))
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .min_h_0()
                        .flex_basis(px(0.0))
                        .map(|el| {
                            let mut el = el;
                            el.style().flex_grow = Some(second_grow);
                            el
                        })
                        .child(second_el),
                )
                .into_any_element()
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_single_pane_container<S: 'static>(
    view: ViewId,
    is_active: bool,
    multiple: bool,
    theme: &ResolvedTheme,
    cx: &Context<S>,
    pane_content: AnyElement,
    overlays: Vec<AnyElement>,
    on_action: &ActionHandler<S>,
) -> gpui::Stateful<gpui::Div> {
    let handler = on_action.clone();
    let radius = theme.overlay_radius.max(MIN_SPLIT_PANE_RADIUS);
    div()
        .id(("split-pane", view))
        .relative()
        .size_full()
        .overflow_hidden()
        .when(!is_active && multiple, |el| {
            el.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |state, _, window, cx| {
                    handler(state, ChromeAction::FocusPane(view), window, cx);
                }),
            )
        })
        .child(pane_content)
        .children(overlays)
        .when(multiple, |el| {
            // Mask the square corners of the page subsurface underneath: an outer radius of 2*r
            // with a border of width r yields an inner cutout radius of r, while the parent's
            // overflow_hidden clips away the straight border segments outside the pane.
            el.child(
                div()
                    .absolute()
                    .top(px(-radius))
                    .left(px(-radius))
                    .right(px(-radius))
                    .bottom(px(-radius))
                    .rounded(px(radius * 2.0))
                    .border(px(radius))
                    .border_color(color(theme.tab_bar_bg)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(radius))
                    .when(is_active, |border| {
                        border.border_2().border_color(color(theme.split_active_border))
                    })
                    .when(!is_active, |border| {
                        border.border_1().border_color(color(theme.frame_border))
                    }),
            )
        })
}

fn render_divider(index: usize, divider: DividerRect, theme: &ResolvedTheme) -> AnyElement {
    let rect = divider.rect;
    div()
        .id(("split-divider", index))
        .absolute()
        .left(px(rect.x as f32))
        .top(px(rect.y as f32))
        .w(px(rect.width as f32))
        .h(px(rect.height as f32))
        .bg(color(theme.tab_bar_bg))
        .into_any_element()
}

/// Convenience helper for converting GPUI bounds into a whole-pixel `LayoutRect`.
#[allow(dead_code)]
pub fn rect_from_window(_window: &Window, bounds: Bounds<Pixels>) -> LayoutRect {
    LayoutRect::from_f32_floor(
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_view_swaps_only_the_target_leaf() {
        let mut root = split_pane(SplitNode::Leaf(1), 1, 2, SplitDirection::Horizontal);
        replace_view(&mut root, 2, 3);
        assert_eq!(all_views(&root), vec![1, 3]);
        let mut leaf = SplitNode::Leaf(1);
        replace_view(&mut leaf, 1, 4);
        assert_eq!(all_views(&leaf), vec![4]);
    }

    #[test]
    fn single_leaf_fills_bounds_with_no_dividers() {
        let bounds = LayoutRect::new(10, 20, 1280, 720);
        let (panes, dividers) = compute_layout(&SplitNode::Leaf(1), bounds, 6.0);
        assert_eq!(panes, vec![(1, bounds)]);
        assert!(dividers.is_empty());
    }

    #[test]
    fn odd_dimension_splits_sum_exactly_with_zero_gaps() {
        let bounds = LayoutRect::new(0, 0, 1001, 777);
        let root_h = split_pane(SplitNode::Leaf(1), 1, 2, SplitDirection::Horizontal);
        let (panes_h, divs_h) = compute_layout(&root_h, bounds, 5.0);
        assert_eq!(panes_h.len(), 2);
        assert_eq!(divs_h.len(), 1);
        assert_eq!(panes_h[0].1.x, 0);
        assert_eq!(panes_h[0].1.right(), divs_h[0].rect.x);
        assert_eq!(divs_h[0].rect.right(), panes_h[1].1.x);
        assert_eq!(panes_h[1].1.right(), bounds.right());
        assert_eq!(
            panes_h[0].1.width + divs_h[0].rect.width + panes_h[1].1.width,
            bounds.width
        );

        let root_v = split_pane(SplitNode::Leaf(1), 1, 2, SplitDirection::Vertical);
        let (panes_v, divs_v) = compute_layout(&root_v, bounds, 5.0);
        assert_eq!(panes_v[0].1.bottom(), divs_v[0].rect.y);
        assert_eq!(divs_v[0].rect.bottom(), panes_v[1].1.y);
        assert_eq!(panes_v[1].1.bottom(), bounds.bottom());
        assert_eq!(
            panes_v[0].1.height + divs_v[0].rect.height + panes_v[1].1.height,
            bounds.height
        );
    }

    #[test]
    fn nested_asymmetric_tree_conserves_total_area() {
        let root = split_pane(SplitNode::Leaf(1), 1, 2, SplitDirection::Horizontal);
        let root = split_pane(root, 2, 3, SplitDirection::Vertical);
        let root = resize_pane(root, 1, -0.15);
        let bounds = LayoutRect::new(0, 0, 1200, 800);
        let (panes, dividers) = compute_layout(&root, bounds, 6.0);
        assert_eq!(panes.len(), 3);
        assert_eq!(dividers.len(), 2);
        let total: i64 =
            panes.iter().map(|(_, r)| r.area()).sum::<i64>() + dividers.iter().map(|d| d.rect.area()).sum::<i64>();
        assert_eq!(total, bounds.area());
    }

    #[test]
    fn close_pane_collapses_parent_split() {
        let root = split_pane(SplitNode::Leaf(1), 1, 2, SplitDirection::Horizontal);
        let root = split_pane(root, 2, 3, SplitDirection::Vertical);
        assert_eq!(leaf_count(&root), 3);

        let after_close_2 = close_pane(root, 2).expect("remaining panes stay");
        assert_eq!(all_views(&after_close_2), vec![1, 3]);
        assert_eq!(leaf_count(&after_close_2), 2);

        let after_close_1 = close_pane(after_close_2, 1).expect("pane 3 survives");
        assert_eq!(after_close_1, SplitNode::Leaf(3));
        assert_eq!(close_pane(after_close_1, 3), None);
    }

    #[test]
    fn resize_pane_clamps_ratio_and_grows_target() {
        let root = split_pane(SplitNode::Leaf(1), 1, 2, SplitDirection::Horizontal);
        let grown_first = resize_pane(root.clone(), 1, 0.2);
        match &grown_first {
            SplitNode::Split { ratio, .. } => assert!((*ratio - 0.7).abs() < 1e-5),
            _ => panic!("expected split"),
        }
        let clamped_high = resize_pane(grown_first, 1, 0.9);
        match &clamped_high {
            SplitNode::Split { ratio, .. } => assert!((*ratio - 0.9).abs() < 1e-5),
            _ => panic!("expected split"),
        }
        let grown_second = resize_pane(root, 2, 0.25);
        match &grown_second {
            SplitNode::Split { ratio, .. } => assert!((*ratio - 0.25).abs() < 1e-5),
            _ => panic!("expected split"),
        }
        let clamped_low = resize_pane(grown_second, 2, 0.9);
        match &clamped_low {
            SplitNode::Split { ratio, .. } => assert!((*ratio - 0.1).abs() < 1e-5),
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn focus_direction_navigates_four_ways() {
        let root = split_pane(SplitNode::Leaf(1), 1, 2, SplitDirection::Horizontal);
        let root = split_pane(root, 1, 3, SplitDirection::Vertical);
        let root = split_pane(root, 2, 4, SplitDirection::Vertical);
        let bounds = LayoutRect::new(0, 0, 1000, 800);
        let (layout, _) = compute_layout(&root, bounds, 4.0);

        // Layout:
        // [1] [2]
        // [3] [4]
        assert_eq!(focus_direction(&layout, 1, FocusDir::Right), Some(2));
        assert_eq!(focus_direction(&layout, 1, FocusDir::Down), Some(3));
        assert_eq!(focus_direction(&layout, 1, FocusDir::Left), None);
        assert_eq!(focus_direction(&layout, 1, FocusDir::Up), None);
        assert_eq!(focus_direction(&layout, 4, FocusDir::Left), Some(3));
        assert_eq!(focus_direction(&layout, 4, FocusDir::Up), Some(2));
        assert_eq!(focus_direction(&layout, 4, FocusDir::Right), None);
        assert_eq!(focus_direction(&layout, 4, FocusDir::Down), None);
    }
}
