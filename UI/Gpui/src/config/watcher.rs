/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Pure-std mtime poller watching `config.toml`, `config.lua`, `themes/`, and dynamic Lua module paths.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::toml_io::ConfigPaths;

/// Category of configuration file that changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WatchKind {
    ConfigToml,
    ConfigLua,
    Theme,
    LuaModule,
}

/// Change notification returned by [`ConfigWatcher::poll`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchEvent {
    pub kind: WatchKind,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn read_stamp(path: &Path) -> Option<FileStamp> {
    // fs::metadata follows symlinks, so editing a dotfile target triggers reload.
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
    })
}

fn scan_theme_files(themes_dir: &Path) -> BTreeMap<PathBuf, FileStamp> {
    let mut out = BTreeMap::new();
    let Ok(entries) = fs::read_dir(themes_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("toml")
            && let Some(stamp) = read_stamp(&path)
        {
            out.insert(path, stamp);
        }
    }
    out
}

/// Polls configuration files by modification timestamp and size.
#[derive(Clone, Debug)]
pub struct ConfigWatcher {
    config_toml: PathBuf,
    config_toml_stamp: Option<FileStamp>,
    searchengines: PathBuf,
    searchengines_stamp: Option<FileStamp>,
    config_lua: PathBuf,
    config_lua_stamp: Option<FileStamp>,
    themes_dir: PathBuf,
    theme_stamps: BTreeMap<PathBuf, FileStamp>,
    lua_modules: BTreeMap<PathBuf, Option<FileStamp>>,
}

impl ConfigWatcher {
    /// Creates a watcher initialized with the current state of files in `paths`.
    pub fn new(paths: &ConfigPaths) -> Self {
        Self {
            config_toml_stamp: read_stamp(&paths.config_toml),
            config_toml: paths.config_toml.clone(),
            searchengines_stamp: read_stamp(&paths.searchengines_file),
            searchengines: paths.searchengines_file.clone(),
            config_lua_stamp: read_stamp(&paths.config_lua),
            config_lua: paths.config_lua.clone(),
            theme_stamps: scan_theme_files(&paths.themes_dir),
            themes_dir: paths.themes_dir.clone(),
            lua_modules: BTreeMap::new(),
        }
    }

    /// Registers a dynamically loaded Lua module file to watch for edits.
    pub fn add_lua_module(&mut self, path: impl Into<PathBuf>) {
        let path = path.into();
        let stamp = read_stamp(&path);
        self.lua_modules.insert(path, stamp);
    }

    pub fn remove_lua_module(&mut self, path: &Path) {
        self.lua_modules.remove(path);
    }

    pub fn clear_lua_modules(&mut self) {
        self.lua_modules.clear();
    }

    pub fn lua_modules(&self) -> Vec<PathBuf> {
        self.lua_modules.keys().cloned().collect()
    }

    /// Checks all watched paths and returns events for created, modified, or deleted files.
    pub fn poll(&mut self) -> Vec<WatchEvent> {
        let mut events = Vec::new();

        let next_toml = read_stamp(&self.config_toml);
        if next_toml != self.config_toml_stamp {
            self.config_toml_stamp = next_toml;
            events.push(WatchEvent {
                kind: WatchKind::ConfigToml,
                path: self.config_toml.clone(),
            });
        }

        // The search engines load with config.toml, so an edit reloads it.
        let next_searchengines = read_stamp(&self.searchengines);
        if next_searchengines != self.searchengines_stamp {
            self.searchengines_stamp = next_searchengines;
            events.push(WatchEvent {
                kind: WatchKind::ConfigToml,
                path: self.searchengines.clone(),
            });
        }

        let next_lua = read_stamp(&self.config_lua);
        if next_lua != self.config_lua_stamp {
            self.config_lua_stamp = next_lua;
            events.push(WatchEvent {
                kind: WatchKind::ConfigLua,
                path: self.config_lua.clone(),
            });
        }

        let next_themes = scan_theme_files(&self.themes_dir);
        let mut theme_paths: BTreeSet<PathBuf> = self.theme_stamps.keys().cloned().collect();
        theme_paths.extend(next_themes.keys().cloned());
        for path in theme_paths {
            if self.theme_stamps.get(&path) != next_themes.get(&path) {
                events.push(WatchEvent {
                    kind: WatchKind::Theme,
                    path,
                });
            }
        }
        self.theme_stamps = next_themes;

        for (path, previous) in &mut self.lua_modules {
            let next = read_stamp(path);
            if next != *previous {
                *previous = next;
                events.push(WatchEvent {
                    kind: WatchKind::LuaModule,
                    path: path.clone(),
                });
            }
        }

        events
    }
}

#[cfg(test)]
#[path = "watcher_tests.rs"]
mod watcher_tests;
