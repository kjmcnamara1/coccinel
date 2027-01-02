/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for TOML session save, load, list, and delete, private-tab filtering, and the empty-overwrite guard.

use std::fs;

use super::*;
use crate::config::test_support::TempDir;
use crate::contract::{SplitDirection, SplitNode, WorkspaceInfo};

fn tab(url: &str) -> SessionTab {
    SessionTab {
        url: url.to_owned(),
        title: format!("Title of {url}"),
        ..SessionTab::default()
    }
}

fn session_with(windows: Vec<SessionWindow>) -> Session {
    Session {
        windows,
        ..Session::default()
    }
}

fn window(tabs: Vec<SessionTab>) -> SessionWindow {
    SessionWindow {
        tabs,
        ..SessionWindow::default()
    }
}

fn store(temp: &TempDir) -> SessionStore {
    SessionStore::new(temp.path().join("sessions"))
}

#[test]
fn default_session_is_named_default_and_empty() {
    let session = Session::default();
    assert_eq!(session.name, "default");
    assert_eq!(session.version, 1);
    assert!(session.is_empty());
    assert_eq!(session.tab_count(), 0);
}

#[test]
fn tab_count_sums_all_windows() {
    let session = session_with(vec![window(vec![tab("a"), tab("b")]), window(vec![tab("c")])]);
    assert_eq!(session.tab_count(), 3);
    assert!(!session.is_empty());
}

#[test]
fn without_private_drops_private_tabs_and_windows() {
    let mut private_tab = tab("https://secret.test");
    private_tab.private = true;
    let mut private_window = window(vec![tab("https://in-private-window.test")]);
    private_window.private = true;
    let session = session_with(vec![
        window(vec![tab("https://keep.test"), private_tab.clone()]),
        private_window,
        window(vec![private_tab]),
    ]);
    let cleaned = session.without_private();
    assert_eq!(cleaned.windows.len(), 1);
    assert_eq!(cleaned.windows[0].tabs, vec![tab("https://keep.test")]);
    assert!(!cleaned.windows[0].private);
}

#[test]
fn session_path_validates_names() {
    let temp = TempDir::new("sess-names");
    let store = store(&temp);
    assert_eq!(
        store.session_path(" work ").unwrap(),
        temp.path().join("sessions").join("work.toml")
    );
    for bad in ["", "   ", "a/b", "a\\b", "..", "x..y", "nul\0"] {
        assert!(store.session_path(bad).is_err(), "{bad:?} must be rejected");
    }
    assert!(!store.exists("a/b"));
}

#[test]
fn save_and_load_round_trip_every_field() {
    let temp = TempDir::new("sess-roundtrip");
    let store = store(&temp);
    let session = session_with(vec![SessionWindow {
        active_workspace_id: 7,
        private: false,
        tabs: vec![
            SessionTab {
                url: "https://a.test/page?q=1".to_owned(),
                title: "A \"quoted\" title".to_owned(),
                pinned: true,
                muted: true,
                active: true,
                workspace_id: 7,
                group_id: Some(3),
                scroll_y: 123.5,
                view_id: 42,
                private: false,
                favicon_key: Some("0123456789abcdef".to_owned()),
            },
            tab("https://b.test"),
        ],
        workspaces: vec![WorkspaceInfo {
            id: 7,
            name: "Work".to_owned(),
            icon: "briefcase".to_owned(),
            accent: 0x1234_56ff,
        }],
        groups: vec![
            crate::contract::TabGroupInfo {
                id: 3,
                name: "Research".to_owned(),
                icon: Some("📚".to_owned()),
                accent: 0x9ece_6aff,
                collapsed: true,
            },
            crate::contract::TabGroupInfo {
                id: 4,
                name: "Elden Ring".to_owned(),
                icon: None,
                accent: 0xe0af_68ff,
                collapsed: false,
            },
        ],
        split_layout: Some(SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.25,
            first: Box::new(SplitNode::Leaf(42)),
            second: Box::new(SplitNode::Leaf(43)),
        }),
    }]);
    let outcome = store.save("work", &session).unwrap();
    let path = temp.path().join("sessions").join("work.toml");
    assert_eq!(outcome, SessionSaveOutcome::Saved(path.clone()));
    assert!(path.exists());
    assert!(store.exists("work"));

    let loaded = store.load("work").unwrap();
    assert_eq!(loaded.name, "work");
    assert_eq!(loaded.version, 1);
    assert_eq!(loaded.windows, session.windows);
}

#[test]
fn save_uses_the_given_name_not_the_session_name() {
    let temp = TempDir::new("sess-rename");
    let store = store(&temp);
    let mut session = session_with(vec![window(vec![tab("https://a.test")])]);
    session.name = "other".to_owned();
    store.save(" renamed ", &session).unwrap();
    assert_eq!(store.load("renamed").unwrap().name, "renamed");
}

#[test]
fn save_never_writes_private_tabs() {
    let temp = TempDir::new("sess-private");
    let store = store(&temp);
    let mut secret = tab("https://secret.test");
    secret.private = true;
    store
        .save(
            "s",
            &session_with(vec![window(vec![tab("https://public.test"), secret])]),
        )
        .unwrap();
    let text = fs::read_to_string(store.session_path("s").unwrap()).unwrap();
    assert!(!text.contains("secret.test"));
    assert_eq!(store.load("s").unwrap().tab_count(), 1);
}

#[test]
fn empty_save_does_not_overwrite_a_non_empty_session() {
    let temp = TempDir::new("sess-guard");
    let store = store(&temp);
    store
        .save("default", &session_with(vec![window(vec![tab("https://keep.test")])]))
        .unwrap();
    assert_eq!(
        store.save("default", &Session::default()).unwrap(),
        SessionSaveOutcome::SkippedEmptyOverwrite
    );
    assert_eq!(store.load("default").unwrap().tab_count(), 1);
}

#[test]
fn private_only_save_counts_as_empty_for_the_guard() {
    let temp = TempDir::new("sess-guard-private");
    let store = store(&temp);
    store
        .save("default", &session_with(vec![window(vec![tab("https://keep.test")])]))
        .unwrap();
    let mut secret = tab("https://secret.test");
    secret.private = true;
    assert_eq!(
        store
            .save("default", &session_with(vec![window(vec![secret])]))
            .unwrap(),
        SessionSaveOutcome::SkippedEmptyOverwrite
    );
    assert_eq!(
        store.load("default").unwrap().windows[0].tabs[0].url,
        "https://keep.test"
    );
}

#[test]
fn forced_empty_save_overwrites() {
    let temp = TempDir::new("sess-force");
    let store = store(&temp);
    store
        .save("default", &session_with(vec![window(vec![tab("https://keep.test")])]))
        .unwrap();
    assert!(matches!(
        store.save_with_options("default", &Session::default(), true).unwrap(),
        SessionSaveOutcome::Saved(_)
    ));
    assert!(store.load("default").unwrap().is_empty());
}

#[test]
fn empty_save_is_allowed_when_no_session_or_an_empty_one_exists() {
    let temp = TempDir::new("sess-empty-new");
    let store = store(&temp);
    assert!(matches!(
        store.save("fresh", &Session::default()).unwrap(),
        SessionSaveOutcome::Saved(_)
    ));
    assert!(matches!(
        store.save("fresh", &Session::default()).unwrap(),
        SessionSaveOutcome::Saved(_)
    ));
}

#[test]
fn empty_save_overwrites_an_unreadable_session() {
    let temp = TempDir::new("sess-corrupt-guard");
    let store = store(&temp);
    fs::create_dir_all(store.sessions_dir()).unwrap();
    fs::write(store.session_path("broken").unwrap(), "not [valid toml").unwrap();
    assert!(matches!(
        store.save("broken", &Session::default()).unwrap(),
        SessionSaveOutcome::Saved(_)
    ));
    assert!(store.load("broken").unwrap().is_empty());
}

#[test]
fn load_missing_or_corrupt_session_is_an_error() {
    let temp = TempDir::new("sess-load-err");
    let store = store(&temp);
    assert!(store.load("nope").is_err());
    fs::create_dir_all(store.sessions_dir()).unwrap();
    fs::write(store.session_path("bad").unwrap(), "windows = 5\n").unwrap();
    assert!(store.load("bad").is_err());
}

#[test]
fn load_fills_defaults_for_missing_fields() {
    let temp = TempDir::new("sess-minimal");
    let store = store(&temp);
    fs::create_dir_all(store.sessions_dir()).unwrap();
    fs::write(
        store.session_path("hand").unwrap(),
        "[[windows]]\n[[windows.tabs]]\nurl = \"https://hand.test\"\n",
    )
    .unwrap();
    let loaded = store.load("hand").unwrap();
    assert_eq!(loaded.name, "hand");
    assert_eq!(loaded.version, 1);
    assert_eq!(
        loaded.windows[0].tabs[0],
        SessionTab {
            url: "https://hand.test".to_owned(),
            ..SessionTab::default()
        }
    );
}

#[test]
fn delete_reports_whether_a_session_existed() {
    let temp = TempDir::new("sess-delete");
    let store = store(&temp);
    store.save("gone", &session_with(vec![window(vec![tab("a")])])).unwrap();
    assert!(store.delete("gone").unwrap());
    assert!(!store.exists("gone"));
    assert!(!store.delete("gone").unwrap());
    assert!(store.delete("../escape").is_err());
}

#[test]
fn list_returns_sorted_toml_stems_only() {
    let temp = TempDir::new("sess-list");
    let store = store(&temp);
    assert!(store.list().unwrap().is_empty());
    for name in ["zeta", "alpha", "_crashed-2026-10-06-115803"] {
        store.save(name, &session_with(vec![window(vec![tab("a")])])).unwrap();
    }
    fs::write(store.sessions_dir().join("notes.txt"), "x").unwrap();
    assert_eq!(
        store.list().unwrap(),
        vec!["_crashed-2026-10-06-115803", "alpha", "zeta"]
    );
}

#[test]
fn favicons_round_trip_downscale_deduplicate_and_reject_invalid_keys() {
    let temp = TempDir::new("sess-favicons");
    let store = store(&temp);

    let small = crate::contract::FaviconBitmap {
        width: 2,
        height: 2,
        bgra: vec![
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255,
        ],
    };
    let key1 = store.save_favicon(&small).expect("saves small favicon");
    let key2 = store.save_favicon(&small).expect("deduplicates identical favicon");
    assert_eq!(key1, key2);
    assert_eq!(store.load_favicon(&key1), Some(small));

    // Large favicon is downscaled to at most 64x64 while preserving aspect ratio.
    let large = crate::contract::FaviconBitmap {
        width: 128,
        height: 64,
        bgra: vec![200; 128 * 64 * 4],
    };
    let large_key = store.save_favicon(&large).expect("saves large favicon");
    let loaded_large = store.load_favicon(&large_key).expect("loads downscaled favicon");
    assert_eq!(loaded_large.width, 64);
    assert_eq!(loaded_large.height, 32);

    // Invalid keys and malformed inputs are rejected.
    assert!(store.load_favicon("../escape").is_none());
    assert!(store.load_favicon("not-hex").is_none());
    assert!(
        store
            .save_favicon(&crate::contract::FaviconBitmap {
                width: 2,
                height: 2,
                bgra: vec![0; 4],
            })
            .is_none()
    );
}

#[test]
fn save_leaves_no_temporary_files_behind() {
    let temp = TempDir::new("sess-atomic");
    let store = store(&temp);
    store.save("one", &session_with(vec![window(vec![tab("a")])])).unwrap();
    store.save("one", &session_with(vec![window(vec![tab("b")])])).unwrap();
    let entries: Vec<_> = fs::read_dir(store.sessions_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(entries, vec![std::ffi::OsString::from("one.toml")]);
}
