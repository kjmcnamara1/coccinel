/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for the mtime and size poller behind config auto-reload.

use std::fs;
use std::time::{Duration, SystemTime};

use super::*;
use crate::config::test_support::TempDir;

fn kinds(events: &[WatchEvent]) -> Vec<WatchKind> {
    events.iter().map(|event| event.kind).collect()
}

/// Sets a file's mtime explicitly so same-length edits are detected regardless of filesystem timestamp granularity.
fn touch(path: &Path, seconds_from_epoch: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds_from_epoch))
        .unwrap();
}

fn setup(label: &str) -> (TempDir, ConfigPaths) {
    let temp = TempDir::new(label);
    let paths = temp.paths();
    paths.ensure_dirs().unwrap();
    (temp, paths)
}

#[test]
fn first_poll_without_changes_reports_nothing() {
    let (_temp, paths) = setup("w-idle");
    fs::write(&paths.config_toml, "\"tabs.width\" = 200\n").unwrap();
    fs::write(&paths.config_lua, "-- lua\n").unwrap();
    fs::write(paths.themes_dir.join("a.toml"), "[palette]\n").unwrap();
    let mut watcher = ConfigWatcher::new(&paths);
    assert!(watcher.poll().is_empty());
    assert!(watcher.poll().is_empty());
}

#[test]
fn creating_config_toml_is_reported_once() {
    let (_temp, paths) = setup("w-create");
    let mut watcher = ConfigWatcher::new(&paths);
    fs::write(&paths.config_toml, "\"tabs.width\" = 200\n").unwrap();
    let events = watcher.poll();
    assert_eq!(
        events,
        vec![WatchEvent {
            kind: WatchKind::ConfigToml,
            path: paths.config_toml.clone(),
        }]
    );
    assert!(watcher.poll().is_empty());
}

#[test]
fn same_length_edit_with_new_mtime_is_reported() {
    let (_temp, paths) = setup("w-mtime");
    fs::write(&paths.config_toml, "\"tabs.width\" = 200\n").unwrap();
    touch(&paths.config_toml, 1_000_000);
    let mut watcher = ConfigWatcher::new(&paths);
    fs::write(&paths.config_toml, "\"tabs.width\" = 300\n").unwrap();
    touch(&paths.config_toml, 2_000_000);
    assert_eq!(kinds(&watcher.poll()), vec![WatchKind::ConfigToml]);
}

#[test]
fn size_change_with_same_mtime_is_reported() {
    let (_temp, paths) = setup("w-size");
    fs::write(&paths.config_lua, "a\n").unwrap();
    touch(&paths.config_lua, 1_000_000);
    let mut watcher = ConfigWatcher::new(&paths);
    fs::write(&paths.config_lua, "longer\n").unwrap();
    touch(&paths.config_lua, 1_000_000);
    assert_eq!(kinds(&watcher.poll()), vec![WatchKind::ConfigLua]);
}

#[test]
fn several_writes_between_polls_collapse_into_one_event() {
    let (_temp, paths) = setup("w-debounce");
    let mut watcher = ConfigWatcher::new(&paths);
    for width in 200..205 {
        fs::write(&paths.config_toml, format!("\"tabs.width\" = {width}\n")).unwrap();
    }
    assert_eq!(kinds(&watcher.poll()), vec![WatchKind::ConfigToml]);
    assert!(watcher.poll().is_empty());
}

#[test]
fn deleting_watched_files_is_reported() {
    let (_temp, paths) = setup("w-delete");
    fs::write(&paths.config_toml, "x = 1\n").unwrap();
    fs::write(&paths.config_lua, "-- x\n").unwrap();
    let mut watcher = ConfigWatcher::new(&paths);
    fs::remove_file(&paths.config_toml).unwrap();
    fs::remove_file(&paths.config_lua).unwrap();
    assert_eq!(
        kinds(&watcher.poll()),
        vec![WatchKind::ConfigToml, WatchKind::ConfigLua]
    );
    assert!(watcher.poll().is_empty());
}

#[test]
fn autoconfig_toml_is_not_watched() {
    let (_temp, paths) = setup("w-autoconfig");
    let mut watcher = ConfigWatcher::new(&paths);
    fs::write(&paths.autoconfig_toml, "\"tabs.width\" = 300\n").unwrap();
    assert!(watcher.poll().is_empty());
}

#[test]
fn theme_files_added_changed_and_removed_are_reported() {
    let (_temp, paths) = setup("w-themes");
    let mut watcher = ConfigWatcher::new(&paths);
    let theme = paths.themes_dir.join("ocean.toml");
    fs::write(&theme, "[palette]\n").unwrap();
    assert_eq!(
        watcher.poll(),
        vec![WatchEvent {
            kind: WatchKind::Theme,
            path: theme.clone(),
        }]
    );
    fs::write(&theme, "[palette]\nbase = \"#000000\"\n").unwrap();
    assert_eq!(kinds(&watcher.poll()), vec![WatchKind::Theme]);
    fs::remove_file(&theme).unwrap();
    assert_eq!(kinds(&watcher.poll()), vec![WatchKind::Theme]);
    assert!(watcher.poll().is_empty());
}

#[test]
fn non_toml_files_and_directories_in_themes_are_ignored() {
    let (_temp, paths) = setup("w-theme-ignore");
    let mut watcher = ConfigWatcher::new(&paths);
    fs::write(paths.themes_dir.join("notes.txt"), "x").unwrap();
    fs::write(paths.themes_dir.join("theme.py"), "x").unwrap();
    fs::create_dir_all(paths.themes_dir.join("dir.toml")).unwrap();
    assert!(watcher.poll().is_empty());
}

#[test]
fn missing_themes_directory_is_not_an_error() {
    let temp = TempDir::new("w-nothemes");
    let paths = temp.paths();
    let mut watcher = ConfigWatcher::new(&paths);
    assert!(watcher.poll().is_empty());
    paths.ensure_dirs().unwrap();
    fs::write(paths.themes_dir.join("late.toml"), "[palette]\n").unwrap();
    assert_eq!(kinds(&watcher.poll()), vec![WatchKind::Theme]);
}

#[test]
fn lua_modules_can_be_added_listed_removed_and_cleared() {
    let (temp, paths) = setup("w-modules");
    let mut watcher = ConfigWatcher::new(&paths);
    let a = temp.path().join("a.lua");
    let b = temp.path().join("b.lua");
    fs::write(&a, "return 1\n").unwrap();
    watcher.add_lua_module(&a);
    watcher.add_lua_module(&b);
    watcher.add_lua_module(&a);
    assert_eq!(watcher.lua_modules(), vec![a.clone(), b.clone()]);
    // Registering an existing module records its current state and reports nothing.
    assert!(watcher.poll().is_empty());

    fs::write(&a, "return 22\n").unwrap();
    fs::write(&b, "return 3\n").unwrap();
    let events = watcher.poll();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| event.kind == WatchKind::LuaModule));

    watcher.remove_lua_module(&a);
    assert_eq!(watcher.lua_modules(), vec![b.clone()]);
    fs::write(&a, "return 333\n").unwrap();
    assert!(watcher.poll().is_empty());

    watcher.clear_lua_modules();
    assert!(watcher.lua_modules().is_empty());
    fs::write(&b, "return 4444\n").unwrap();
    assert!(watcher.poll().is_empty());
}

#[cfg(unix)]
#[test]
fn edits_through_a_symlinked_config_are_reported() {
    let (temp, paths) = setup("w-symlink");
    let target = temp.path().join("dotfiles-config.toml");
    fs::write(&target, "x = 1\n").unwrap();
    std::os::unix::fs::symlink(&target, &paths.config_toml).unwrap();
    let mut watcher = ConfigWatcher::new(&paths);
    assert!(watcher.poll().is_empty());
    fs::write(&target, "x = 12345\n").unwrap();
    assert_eq!(kinds(&watcher.poll()), vec![WatchKind::ConfigToml]);
}
