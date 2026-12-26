/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! TOML session persistence (`<data>/sessions/<name>.toml`) with empty/private-only overwrite guard.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};

use crate::contract::{SplitNode, WorkspaceInfo};

use super::toml_io::write_atomic;

const SESSION_VERSION: u32 = 1;

/// Persisted state of a single tab inside a session window.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionTab {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub workspace_id: u64,
    #[serde(default)]
    pub scroll_y: f32,
    #[serde(default)]
    pub view_id: u64,
    #[serde(default)]
    pub private: bool,
}

/// Persisted state of a single browser window, its workspaces, tabs, and split layout.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionWindow {
    #[serde(default)]
    pub active_workspace_id: u64,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub tabs: Vec<SessionTab>,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceInfo>,
    #[serde(default)]
    pub split_layout: Option<SplitNode>,
}

/// Complete serializable browser session snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub windows: Vec<SessionWindow>,
}

fn default_version() -> u32 {
    SESSION_VERSION
}

impl Default for Session {
    fn default() -> Self {
        Self {
            version: SESSION_VERSION,
            name: "default".to_owned(),
            windows: Vec::new(),
        }
    }
}

impl Session {
    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(|window| window.tabs.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.tab_count() == 0
    }

    /// Returns a copy containing only non-private windows and non-private tabs.
    pub fn without_private(&self) -> Self {
        let windows = self
            .windows
            .iter()
            .filter(|window| !window.private)
            .map(|window| {
                let tabs: Vec<SessionTab> = window.tabs.iter().filter(|tab| !tab.private).cloned().collect();
                let split_layout = if tabs.is_empty() {
                    None
                } else {
                    window.split_layout.clone()
                };
                SessionWindow {
                    active_workspace_id: window.active_workspace_id,
                    private: false,
                    tabs,
                    workspaces: window.workspaces.clone(),
                    split_layout,
                }
            })
            .filter(|window| !window.tabs.is_empty())
            .collect();
        Self {
            version: self.version,
            name: self.name.clone(),
            windows,
        }
    }
}

/// Result returned when attempting to save a session file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionSaveOutcome {
    Saved(PathBuf),
    SkippedEmptyOverwrite,
}

/// Manager for `<data>/sessions/<name>.toml` files.
#[derive(Clone, Debug)]
pub struct SessionStore {
    sessions_dir: PathBuf,
}

impl SessionStore {
    pub fn new(sessions_dir: impl Into<PathBuf>) -> Self {
        Self {
            sessions_dir: sessions_dir.into(),
        }
    }

    pub fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    /// Validates `name` and returns `<sessions_dir>/<name>.toml`.
    pub fn session_path(&self, name: &str) -> anyhow::Result<PathBuf> {
        let trimmed = name.trim();
        ensure!(!trimmed.is_empty(), "session name cannot be empty");
        ensure!(
            !trimmed.contains('/') && !trimmed.contains('\\') && !trimmed.contains("..") && !trimmed.contains('\0'),
            "invalid session name '{name}'"
        );
        Ok(self.sessions_dir.join(format!("{trimmed}.toml")))
    }

    pub fn exists(&self, name: &str) -> bool {
        self.session_path(name).is_ok_and(|path| path.exists())
    }

    /// Saves `session` as `name`, guarding against overwriting a non-empty session with an empty/private-only one.
    pub fn save(&self, name: &str, session: &Session) -> anyhow::Result<SessionSaveOutcome> {
        self.save_with_options(name, session, false)
    }

    /// Saves `session` as `name`; when `force` is false, refuses to replace a non-empty saved session with an empty one.
    pub fn save_with_options(&self, name: &str, session: &Session, force: bool) -> anyhow::Result<SessionSaveOutcome> {
        let path = self.session_path(name)?;
        let mut sanitized = session.without_private();
        sanitized.name = name.trim().to_owned();
        sanitized.version = SESSION_VERSION;

        if !force
            && sanitized.is_empty()
            && path.exists()
            && let Ok(existing) = self.load(name)
            && !existing.is_empty()
        {
            return Ok(SessionSaveOutcome::SkippedEmptyOverwrite);
        }

        let serialized =
            toml::to_string_pretty(&sanitized).with_context(|| format!("failed to serialize session '{name}'"))?;
        write_atomic(&path, &serialized)?;
        Ok(SessionSaveOutcome::Saved(path))
    }

    pub fn load(&self, name: &str) -> anyhow::Result<Session> {
        let path = self.session_path(name)?;
        let content =
            fs::read_to_string(&path).with_context(|| format!("failed to read session {}", path.display()))?;
        let mut session: Session =
            toml::from_str(&content).with_context(|| format!("failed to parse session {}", path.display()))?;
        if session.name.is_empty() {
            session.name = name.trim().to_owned();
        }
        Ok(session)
    }

    pub fn delete(&self, name: &str) -> anyhow::Result<bool> {
        let path = self.session_path(name)?;
        if !path.exists() {
            return Ok(false);
        }
        fs::remove_file(&path).with_context(|| format!("failed to delete session {}", path.display()))?;
        Ok(true)
    }

    pub fn list(&self) -> anyhow::Result<Vec<String>> {
        if !self.sessions_dir.exists() {
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.sessions_dir)
            .with_context(|| format!("failed to list sessions directory {}", self.sessions_dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("toml")
                && let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
            {
                names.push(stem.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod sessions_tests;
