/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Smooth and instant scrolling event generators for `:scroll`, `:scroll-page`, and `:scroll-to-perc`.

use crate::contract::ConfigAccess;
use crate::input::BUTTON_NONE;
use crate::types::{KeyEvent, MouseEvent, MouseEventType};

/// `Web::UIEvents::KeyCode` constants matching `Libraries/LibWebCommon/UIEvents/KeyCode.h`.
pub const KEY_PAGE_UP: u8 = 0x21;
pub const KEY_PAGE_DOWN: u8 = 0x22;
pub const KEY_END: u8 = 0x23;
pub const KEY_HOME: u8 = 0x24;
pub const KEY_LEFT: u8 = 0x25;
pub const KEY_UP: u8 = 0x26;
pub const KEY_RIGHT: u8 = 0x27;
pub const KEY_DOWN: u8 = 0x28;

const DEFAULT_SMOOTH_STEPS: usize = 24;
const DEFAULT_STEP_INTERVAL_MS: u64 = 8;
const PIXELS_PER_TICK_UNIT: f64 = 120.0 / 40.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollConfig {
    pub smooth: bool,
    pub step_px: f64,
    pub smooth_steps: usize,
    pub step_interval_ms: u64,
}

impl Default for ScrollConfig {
    fn default() -> Self {
        Self {
            smooth: true,
            step_px: 40.0,
            smooth_steps: DEFAULT_SMOOTH_STEPS,
            step_interval_ms: DEFAULT_STEP_INTERVAL_MS,
        }
    }
}

impl ScrollConfig {
    pub fn from_config(config: &dyn ConfigAccess, url: Option<&str>) -> Self {
        let get = |key: &str| match url {
            Some(page_url) => config.get_for_url(key, page_url).or_else(|| config.get(key)),
            None => config.get(key),
        };
        let mut out = Self::default();
        if let Some(smooth) = get("scrolling.smooth").and_then(|v| v.as_bool()) {
            out.smooth = smooth;
        }
        if let Some(step) = get("scrolling.step_px").and_then(|v| v.as_f64())
            && step > 0.0
        {
            out.step_px = step;
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
    Top,
    Bottom,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ScrollKey {
    PageUp = KEY_PAGE_UP,
    PageDown = KEY_PAGE_DOWN,
    End = KEY_END,
    Home = KEY_HOME,
    Left = KEY_LEFT,
    Up = KEY_UP,
    Right = KEY_RIGHT,
    Down = KEY_DOWN,
}

/// One synthetic wheel event paired with its offset in milliseconds from the start of the scroll animation.
#[derive(Clone, Copy, Debug)]
pub struct ScrollStep {
    pub delay_ms: u64,
    pub event: MouseEvent,
}

#[derive(Clone, Debug)]
pub enum ScrollPlan {
    Wheel(Vec<ScrollStep>),
    Keys(Vec<KeyEvent>),
    KeysThenWheel {
        keys: Vec<KeyEvent>,
        wheel: Vec<ScrollStep>,
    },
}

/// Combines an active scroll animation's remaining delta with a newly requested scroll delta.
///
/// Matches Vimium C's behavior: deltas in the same direction accumulate into one smooth curve,
/// while reversing direction on an axis cancels the previous remaining delta immediately.
pub fn blend_scroll_deltas(rem_x: f64, rem_y: f64, new_x: f64, new_y: f64) -> (f64, f64) {
    let blend = |rem: f64, add: f64| {
        if add == 0.0 {
            rem
        } else if rem == 0.0 || (rem > 0.0) == (add > 0.0) {
            rem + add
        } else {
            add
        }
    };
    (blend(rem_x, new_x), blend(rem_y, new_y))
}

/// Pure polynomial cubic ease-out curve (avoids transcendental libm functions disallowed by `clippy.toml`).
fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// Produces a key-down and key-up pair for a navigation/scroll key.
pub fn key_press_events(key: ScrollKey, modifiers: u8) -> Vec<KeyEvent> {
    let code = key as u8;
    vec![
        KeyEvent {
            is_down: true,
            key: code,
            modifiers,
            code_point: 0,
            repeat: false,
            should_insert_text: false,
        },
        KeyEvent {
            is_down: false,
            key: code,
            modifiers,
            code_point: 0,
            repeat: false,
            should_insert_text: false,
        },
    ]
}

/// Generates synthetic wheel steps totaling `(dx, dy)` CSS pixels.
///
/// When `config.smooth` is `true`, uses a cubic ease-out curve over `config.smooth_steps` frames whose deltas
/// decelerate monotonically and sum strictly to `(dx, dy)`. When `false`, emits a single immediate step.
pub fn wheel_scroll_steps(dx: f64, dy: f64, anchor: (i32, i32), config: ScrollConfig) -> Vec<ScrollStep> {
    if dx == 0.0 && dy == 0.0 {
        return Vec::new();
    }
    let make_event = |step_dx: f64, step_dy: f64| MouseEvent {
        kind: MouseEventType::Wheel,
        x: anchor.0,
        y: anchor.1,
        button: BUTTON_NONE,
        buttons: BUTTON_NONE,
        modifiers: 0,
        wheel_delta_x: step_dx,
        wheel_delta_y: step_dy,
        wheel_tick_120ths_x: step_dx * PIXELS_PER_TICK_UNIT,
        wheel_tick_120ths_y: step_dy * PIXELS_PER_TICK_UNIT,
        is_precise: true,
        click_count: 0,
    };

    if !config.smooth || config.smooth_steps <= 1 {
        return vec![ScrollStep {
            delay_ms: 0,
            event: make_event(dx, dy),
        }];
    }

    let steps = config.smooth_steps;
    let mut out = Vec::with_capacity(steps);
    let mut prev_progress = 0.0;
    let mut sent_x = 0.0;
    let mut sent_y = 0.0;
    for i in 1..=steps {
        let (step_dx, step_dy) = if i == steps {
            (dx - sent_x, dy - sent_y)
        } else {
            let progress = ease_out_cubic(i as f64 / steps as f64);
            let weight = progress - prev_progress;
            prev_progress = progress;
            (dx * weight, dy * weight)
        };
        sent_x += step_dx;
        sent_y += step_dy;
        out.push(ScrollStep {
            delay_ms: (i as u64 - 1) * config.step_interval_ms,
            event: make_event(step_dx, step_dy),
        });
    }
    out
}

pub fn scroll_px(dx: f64, dy: f64, anchor: (i32, i32), config: ScrollConfig) -> ScrollPlan {
    ScrollPlan::Wheel(wheel_scroll_steps(dx, dy, anchor, config))
}

pub fn scroll_direction(
    direction: ScrollDirection,
    count: usize,
    anchor: (i32, i32),
    config: ScrollConfig,
) -> ScrollPlan {
    let n = count.max(1) as f64;
    match direction {
        ScrollDirection::Up => ScrollPlan::Wheel(wheel_scroll_steps(0.0, -config.step_px * n, anchor, config)),
        ScrollDirection::Down => ScrollPlan::Wheel(wheel_scroll_steps(0.0, config.step_px * n, anchor, config)),
        ScrollDirection::Left => ScrollPlan::Wheel(wheel_scroll_steps(-config.step_px * n, 0.0, anchor, config)),
        ScrollDirection::Right => ScrollPlan::Wheel(wheel_scroll_steps(config.step_px * n, 0.0, anchor, config)),
        ScrollDirection::Top => ScrollPlan::Keys(key_press_events(ScrollKey::Home, 0)),
        ScrollDirection::Bottom => ScrollPlan::Keys(key_press_events(ScrollKey::End, 0)),
        ScrollDirection::PageUp => {
            let mut keys = Vec::with_capacity(count.max(1) * 2);
            for _ in 0..count.max(1) {
                keys.extend(key_press_events(ScrollKey::PageUp, 0));
            }
            ScrollPlan::Keys(keys)
        }
        ScrollDirection::PageDown => {
            let mut keys = Vec::with_capacity(count.max(1) * 2);
            for _ in 0..count.max(1) {
                keys.extend(key_press_events(ScrollKey::PageDown, 0));
            }
            ScrollPlan::Keys(keys)
        }
    }
}

pub fn scroll_page(
    vertical_fraction: f64,
    horizontal_fraction: f64,
    viewport_width: f64,
    viewport_height: f64,
    anchor: (i32, i32),
    config: ScrollConfig,
) -> ScrollPlan {
    let dx = horizontal_fraction * viewport_width.max(0.0);
    let dy = vertical_fraction * viewport_height.max(0.0);
    ScrollPlan::Wheel(wheel_scroll_steps(dx, dy, anchor, config))
}

/// Generates a scroll plan for `:scroll-to-perc` (`gg`, `G`, `[N]G`).
///
/// `0%` maps to `Home`, `100%` maps to `End`, and intermediate percentages jump to `Home` then scroll downward to the
/// estimated offset derived from `document_height` and `viewport_height`.
pub fn scroll_to_perc(
    percent: f64,
    document_height: f64,
    viewport_height: f64,
    anchor: (i32, i32),
    config: ScrollConfig,
) -> ScrollPlan {
    if percent.is_nan() {
        return ScrollPlan::Keys(Vec::new());
    }
    let clamped = percent.clamp(0.0, 100.0);
    if clamped <= 0.0 {
        return ScrollPlan::Keys(key_press_events(ScrollKey::Home, 0));
    }
    if clamped >= 100.0 {
        return ScrollPlan::Keys(key_press_events(ScrollKey::End, 0));
    }
    let max_scroll = (document_height - viewport_height).max(0.0);
    let target_y = max_scroll * (clamped / 100.0);
    let keys = key_press_events(ScrollKey::Home, 0);
    if target_y <= 0.0 {
        return ScrollPlan::Keys(keys);
    }
    ScrollPlan::KeysThenWheel {
        keys,
        wheel: wheel_scroll_steps(0.0, target_y, anchor, config),
    }
}

pub fn scroll_key(key: ScrollKey, modifiers: u8) -> ScrollPlan {
    ScrollPlan::Keys(key_press_events(key, modifiers))
}

#[cfg(test)]
mod scroll_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_scroll_deltas_accumulates_same_direction_and_cancels_reversal() {
        assert_eq!(blend_scroll_deltas(0.0, 120.0, 0.0, 80.0), (0.0, 200.0));
        assert_eq!(blend_scroll_deltas(0.0, 120.0, 0.0, -80.0), (0.0, -80.0));
        assert_eq!(blend_scroll_deltas(-40.0, 0.0, -20.0, 60.0), (-60.0, 60.0));
    }

    #[test]
    fn smooth_wheel_scroll_decelerates_and_sums_exactly() {
        let cfg = ScrollConfig {
            smooth: true,
            smooth_steps: 10,
            step_interval_ms: 16,
            ..ScrollConfig::default()
        };
        let steps = wheel_scroll_steps(0.0, 400.0, (100, 200), cfg);
        assert_eq!(steps.len(), 10);
        let sum_y: f64 = steps.iter().map(|s| s.event.wheel_delta_y).sum();
        assert!((sum_y - 400.0).abs() < 1e-9);
        assert!(
            steps
                .windows(2)
                .all(|w| w[0].event.wheel_delta_y >= w[1].event.wheel_delta_y - 1e-9)
        );
        assert_eq!(steps[0].delay_ms, 0);
        assert_eq!(steps[9].delay_ms, 144);
    }

    #[test]
    fn instant_wheel_scroll_emits_single_step() {
        let cfg = ScrollConfig {
            smooth: false,
            ..ScrollConfig::default()
        };
        let steps = wheel_scroll_steps(-60.0, 120.0, (10, 20), cfg);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].delay_ms, 0);
        assert_eq!(
            (steps[0].event.wheel_delta_x, steps[0].event.wheel_delta_y),
            (-60.0, 120.0)
        );
        assert_eq!(steps[0].event.wheel_tick_120ths_y, 360.0);
    }

    #[test]
    fn scroll_page_and_scroll_to_perc_emit_expected_plans() {
        let cfg = ScrollConfig {
            smooth: false,
            ..ScrollConfig::default()
        };
        match scroll_page(0.5, 0.0, 1000.0, 800.0, (0, 0), cfg) {
            ScrollPlan::Wheel(steps) => assert_eq!(steps[0].event.wheel_delta_y, 400.0),
            other => panic!("expected wheel plan, got {other:?}"),
        }
        match scroll_to_perc(0.0, 2000.0, 800.0, (0, 0), cfg) {
            ScrollPlan::Keys(keys) => {
                assert_eq!(keys.len(), 2);
                assert_eq!(keys[0].key, KEY_HOME);
                assert!(keys[0].is_down && !keys[1].is_down);
            }
            other => panic!("expected Home key plan, got {other:?}"),
        }
        match scroll_to_perc(100.0, 2000.0, 800.0, (0, 0), cfg) {
            ScrollPlan::Keys(keys) => assert_eq!(keys[0].key, KEY_END),
            other => panic!("expected End key plan, got {other:?}"),
        }
        match scroll_to_perc(50.0, 2000.0, 800.0, (0, 0), cfg) {
            ScrollPlan::KeysThenWheel { keys, wheel } => {
                assert_eq!(keys[0].key, KEY_HOME);
                assert_eq!(wheel[0].event.wheel_delta_y, 600.0);
            }
            other => panic!("expected KeysThenWheel plan, got {other:?}"),
        }
    }
}
