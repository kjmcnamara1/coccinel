/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Riptide scrolling coverage: `scrolling.smooth`, step size, eased wheel steps, `:scroll` with counts,
//! `:scroll-px`, `:scroll-page`, `:scroll-to-perc` (`gg`, `G`, `[N]G`) and raw scroll keys.

use std::collections::BTreeMap;

use super::*;
use crate::contract::{ResolvedTheme, SettingValue};

const ANCHOR: (i32, i32) = (300, 200);

struct MockConfig {
    global: BTreeMap<String, SettingValue>,
    per_url: BTreeMap<String, SettingValue>,
}

impl ConfigAccess for MockConfig {
    fn get(&self, name: &str) -> Option<SettingValue> {
        self.global.get(name).cloned()
    }

    fn get_for_url(&self, name: &str, _url: &str) -> Option<SettingValue> {
        self.per_url.get(name).cloned()
    }

    fn set(&mut self, name: &str, value: SettingValue, _pattern: Option<&str>) -> anyhow::Result<()> {
        self.global.insert(name.to_owned(), value);
        Ok(())
    }

    fn theme(&self) -> ResolvedTheme {
        ResolvedTheme::default()
    }
}

fn mock(global: &[(&str, SettingValue)], per_url: &[(&str, SettingValue)]) -> MockConfig {
    let map = |pairs: &[(&str, SettingValue)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    MockConfig {
        global: map(global),
        per_url: map(per_url),
    }
}

fn instant() -> ScrollConfig {
    ScrollConfig {
        smooth: false,
        ..ScrollConfig::default()
    }
}

fn wheel(plan: ScrollPlan) -> Vec<ScrollStep> {
    match plan {
        ScrollPlan::Wheel(steps) => steps,
        other => panic!("expected a wheel plan, got {other:?}"),
    }
}

fn keys(plan: ScrollPlan) -> Vec<(bool, u8)> {
    match plan {
        ScrollPlan::Keys(keys) => keys.iter().map(|k| (k.is_down, k.key)).collect(),
        other => panic!("expected a key plan, got {other:?}"),
    }
}

fn press(key: u8) -> Vec<(bool, u8)> {
    vec![(true, key), (false, key)]
}

fn total(steps: &[ScrollStep]) -> (f64, f64) {
    steps.iter().fold((0.0, 0.0), |(x, y), s| {
        (x + s.event.wheel_delta_x, y + s.event.wheel_delta_y)
    })
}

// --- Configuration ---

#[test]
fn defaults_are_smooth_seventy_pixel_steps() {
    let cfg = ScrollConfig::default();
    assert!(cfg.smooth);
    assert_eq!(cfg.step_px, 70.0);
    assert_eq!(cfg.smooth_steps, 24);
    assert_eq!(cfg.step_interval_ms, 8);
    assert_eq!(ScrollConfig::from_config(&mock(&[], &[]), None), cfg);
}

#[test]
fn from_config_reads_smooth_and_step_size_with_per_url_overrides() {
    let config = mock(
        &[
            ("scrolling.smooth", SettingValue::Bool(false)),
            ("scrolling.step_px", SettingValue::Int(25)),
        ],
        &[("scrolling.smooth", SettingValue::Bool(true))],
    );
    let global = ScrollConfig::from_config(&config, None);
    assert!(!global.smooth);
    assert_eq!(global.step_px, 25.0);
    let site = ScrollConfig::from_config(&config, Some("https://example.com/"));
    assert!(site.smooth, "the per-URL value wins");
    assert_eq!(
        site.step_px, 25.0,
        "settings without a per-URL value fall back to the global one"
    );
}

#[test]
fn from_config_ignores_invalid_step_sizes_and_wrong_types() {
    for bad in [
        SettingValue::Float(0.0),
        SettingValue::Float(-10.0),
        SettingValue::String("fast".to_owned()),
    ] {
        let config = mock(
            &[
                ("scrolling.step_px", bad.clone()),
                ("scrolling.smooth", SettingValue::String("yes".to_owned())),
            ],
            &[],
        );
        assert_eq!(
            ScrollConfig::from_config(&config, None),
            ScrollConfig::default(),
            "{bad:?}"
        );
    }
    let float = mock(&[("scrolling.step_px", SettingValue::Float(12.5))], &[]);
    assert_eq!(ScrollConfig::from_config(&float, None).step_px, 12.5);
}

// --- Wheel steps and easing ---

#[test]
fn smooth_steps_are_timed_eased_and_sum_exactly() {
    let steps = wheel_scroll_steps(30.0, 1000.0, ANCHOR, ScrollConfig::default());
    assert_eq!(steps.len(), 24);
    for (i, step) in steps.iter().enumerate() {
        assert_eq!(step.delay_ms, i as u64 * 8);
        assert_eq!(step.event.kind, MouseEventType::Wheel);
        assert_eq!((step.event.x, step.event.y), ANCHOR);
        assert!(step.event.is_precise);
        assert_eq!(step.event.wheel_tick_120ths_y, step.event.wheel_delta_y * 3.0);
    }
    let deltas: Vec<f64> = steps.iter().map(|s| s.event.wheel_delta_y).collect();
    assert!(
        deltas.windows(2).all(|w| w[0] >= w[1]),
        "ease-out decelerates: {deltas:?}"
    );
    let expected_first = 1000.0 * (1.0 - (23.0_f64 / 24.0).powi(3));
    assert!(
        (deltas[0] - expected_first).abs() < 1e-9,
        "the first step covers 1 - (23/24)^3 of the distance"
    );
    assert_eq!(total(&steps), (30.0, 1000.0));
}

#[test]
fn smooth_steps_handle_negative_and_fractional_distances() {
    let steps = wheel_scroll_steps(-0.3, -7.7, ANCHOR, ScrollConfig::default());
    assert_eq!(total(&steps), (-0.3, -7.7));
    assert!(steps.iter().all(|s| s.event.wheel_delta_y <= 0.0));
}

#[test]
fn step_count_and_interval_are_respected() {
    let cfg = ScrollConfig {
        smooth_steps: 3,
        step_interval_ms: 5,
        ..ScrollConfig::default()
    };
    let steps = wheel_scroll_steps(0.0, 90.0, ANCHOR, cfg);
    assert_eq!(steps.iter().map(|s| s.delay_ms).collect::<Vec<_>>(), vec![0, 5, 10]);
    assert_eq!(total(&steps), (0.0, 90.0));
}

#[test]
fn instant_scrolling_is_one_immediate_step() {
    for cfg in [
        instant(),
        ScrollConfig {
            smooth_steps: 1,
            ..ScrollConfig::default()
        },
        ScrollConfig {
            smooth_steps: 0,
            ..ScrollConfig::default()
        },
    ] {
        let steps = wheel_scroll_steps(5.0, -80.0, ANCHOR, cfg);
        assert_eq!(steps.len(), 1, "{cfg:?}");
        assert_eq!(steps[0].delay_ms, 0);
        assert_eq!(total(&steps), (5.0, -80.0));
    }
}

#[test]
fn zero_distance_emits_nothing() {
    assert!(wheel_scroll_steps(0.0, 0.0, ANCHOR, ScrollConfig::default()).is_empty());
    assert!(wheel(scroll_px(0.0, 0.0, ANCHOR, instant())).is_empty());
}

// --- `:scroll` directions and counts ---

#[test]
fn scroll_directions_scale_the_step_by_the_count() {
    let cfg = instant();
    let cases = [
        (ScrollDirection::Down, 1, (0.0, 70.0)),
        (ScrollDirection::Down, 5, (0.0, 350.0)),
        (ScrollDirection::Up, 3, (0.0, -210.0)),
        (ScrollDirection::Left, 2, (-140.0, 0.0)),
        (ScrollDirection::Right, 1, (70.0, 0.0)),
        (ScrollDirection::Down, 0, (0.0, 70.0)),
    ];
    for (direction, count, expected) in cases {
        let steps = wheel(scroll_direction(direction, count, ANCHOR, cfg));
        assert_eq!(total(&steps), expected, "{direction:?} x{count}");
    }
    let smooth = wheel(scroll_direction(
        ScrollDirection::Down,
        2,
        ANCHOR,
        ScrollConfig::default(),
    ));
    assert_eq!(smooth.len(), 24);
    assert_eq!(total(&smooth), (0.0, 140.0));
}

#[test]
fn top_bottom_and_page_directions_press_keys() {
    let cfg = instant();
    assert_eq!(
        keys(scroll_direction(ScrollDirection::Top, 7, ANCHOR, cfg)),
        press(KEY_HOME)
    );
    assert_eq!(
        keys(scroll_direction(ScrollDirection::Bottom, 7, ANCHOR, cfg)),
        press(KEY_END)
    );
    let mut three_down = press(KEY_PAGE_DOWN);
    three_down.extend(press(KEY_PAGE_DOWN));
    three_down.extend(press(KEY_PAGE_DOWN));
    assert_eq!(
        keys(scroll_direction(ScrollDirection::PageDown, 3, ANCHOR, cfg)),
        three_down
    );
    assert_eq!(
        keys(scroll_direction(ScrollDirection::PageUp, 0, ANCHOR, cfg)),
        press(KEY_PAGE_UP)
    );
}

// --- `:scroll-px`, `:scroll-page` and keys ---

#[test]
fn scroll_px_scrolls_by_exact_pixels() {
    assert_eq!(
        total(&wheel(scroll_px(-15.0, 250.0, ANCHOR, instant()))),
        (-15.0, 250.0)
    );
    assert_eq!(
        total(&wheel(scroll_px(-15.0, 250.0, ANCHOR, ScrollConfig::default()))),
        (-15.0, 250.0)
    );
}

#[test]
fn scroll_page_scales_by_viewport_size() {
    let cfg = instant();
    assert_eq!(
        total(&wheel(scroll_page(0.5, 0.0, 1000.0, 800.0, ANCHOR, cfg))),
        (0.0, 400.0)
    );
    assert_eq!(
        total(&wheel(scroll_page(-1.0, 0.0, 1000.0, 800.0, ANCHOR, cfg))),
        (0.0, -800.0)
    );
    assert_eq!(
        total(&wheel(scroll_page(0.0, 2.0, 1000.0, 800.0, ANCHOR, cfg))),
        (2000.0, 0.0)
    );
    assert!(
        wheel(scroll_page(1.0, 1.0, -5.0, -5.0, ANCHOR, cfg)).is_empty(),
        "a negative viewport size scrolls nothing"
    );
}

#[test]
fn scroll_key_presses_and_releases_with_modifiers() {
    match scroll_key(ScrollKey::Down, 4) {
        ScrollPlan::Keys(events) => {
            assert_eq!(events.len(), 2);
            assert!(events[0].is_down && !events[1].is_down);
            assert!(
                events
                    .iter()
                    .all(|e| e.key == KEY_DOWN && e.modifiers == 4 && !e.should_insert_text)
            );
        }
        other => panic!("unexpected plan {other:?}"),
    }
    for (key, code) in [
        (ScrollKey::PageUp, 0x21),
        (ScrollKey::PageDown, 0x22),
        (ScrollKey::End, 0x23),
        (ScrollKey::Home, 0x24),
        (ScrollKey::Left, 0x25),
        (ScrollKey::Up, 0x26),
        (ScrollKey::Right, 0x27),
        (ScrollKey::Down, 0x28),
    ] {
        assert_eq!(key_press_events(key, 0)[0].key, code, "{key:?}");
    }
}

// --- `:scroll-to-perc` ---

#[test]
fn scroll_to_perc_jumps_home_end_or_home_then_down() {
    let cfg = instant();
    assert_eq!(keys(scroll_to_perc(0.0, 3000.0, 1000.0, ANCHOR, cfg)), press(KEY_HOME));
    assert_eq!(
        keys(scroll_to_perc(-20.0, 3000.0, 1000.0, ANCHOR, cfg)),
        press(KEY_HOME)
    );
    assert_eq!(keys(scroll_to_perc(100.0, 3000.0, 1000.0, ANCHOR, cfg)), press(KEY_END));
    assert_eq!(keys(scroll_to_perc(250.0, 3000.0, 1000.0, ANCHOR, cfg)), press(KEY_END));
    match scroll_to_perc(50.0, 3000.0, 1000.0, ANCHOR, cfg) {
        ScrollPlan::KeysThenWheel { keys, wheel } => {
            assert_eq!(
                keys.iter().map(|k| (k.is_down, k.key)).collect::<Vec<_>>(),
                press(KEY_HOME)
            );
            assert_eq!(total(&wheel), (0.0, 1000.0), "50% of the 2000 px scroll range");
        }
        other => panic!("unexpected plan {other:?}"),
    }
}

#[test]
fn scroll_to_perc_on_a_short_page_only_goes_home() {
    assert_eq!(
        keys(scroll_to_perc(50.0, 500.0, 1000.0, ANCHOR, instant())),
        press(KEY_HOME)
    );
}

#[test]
fn scroll_to_perc_ignores_nan() {
    // `:scroll-to-perc nan` parses as a float; it must not send NaN wheel deltas to the page.
    assert!(keys(scroll_to_perc(f64::NAN, 3000.0, 1000.0, ANCHOR, instant())).is_empty());
}
