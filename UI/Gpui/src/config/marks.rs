/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Plain-text quickmarks and bookmarks storage with `.prev` backups on full replacement.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, ensure};

use super::toml_io::write_atomic;

fn backup_path_for(path: &Path) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_owned();
    name.push(".prev");
    PathBuf::from(name)
}

fn backup_existing(path: &Path) -> anyhow::Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let backup = backup_path_for(path);
    if let Some(parent) = backup.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create backup directory {}", parent.display()))?;
    }
    fs::copy(path, &backup).with_context(|| format!("failed to back up {} to {}", path.display(), backup.display()))?;
    Ok(Some(backup))
}

/// Riptide-compatible quickmarks file (`<config>/quickmarks`, one `name url` entry per line).
#[derive(Clone, Debug)]
pub struct Quickmarks {
    path: PathBuf,
    entries: BTreeMap<String, String>,
}

impl Quickmarks {
    /// Loads quickmarks from `path`, returning an empty store when the file does not exist.
    pub fn load(path: impl Into<PathBuf>) -> anyhow::Result<Self> {
        let path = path.into();
        let mut entries = BTreeMap::new();
        if path.exists() {
            let content =
                fs::read_to_string(&path).with_context(|| format!("failed to read quickmarks {}", path.display()))?;
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some((name, url)) = trimmed.rsplit_once(char::is_whitespace) {
                    let name = name.trim();
                    let url = url.trim();
                    if !name.is_empty() && !url.is_empty() {
                        entries.insert(name.to_owned(), url.to_owned());
                    }
                }
            }
        }
        Ok(Self { path, entries })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn backup_path(&self) -> PathBuf {
        backup_path_for(&self.path)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.entries.get(name).map(String::as_str)
    }

    pub fn list(&self) -> Vec<(String, String)> {
        self.entries.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    pub fn add(&mut self, name: impl Into<String>, url: impl Into<String>) -> anyhow::Result<()> {
        let name = name.into().trim().to_owned();
        let url = url.into().trim().to_owned();
        ensure!(!name.is_empty(), "quickmark name cannot be empty");
        ensure!(!url.is_empty(), "quickmark URL cannot be empty");
        ensure!(
            !name.contains('\n') && !url.contains('\n'),
            "quickmark fields cannot contain newlines"
        );
        self.entries.insert(name, url);
        self.save()
    }

    pub fn delete(&mut self, name: &str) -> anyhow::Result<bool> {
        let removed = self.entries.remove(name).is_some();
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    /// Replaces all quickmarks, saving the previous file to `<path>.prev` if it existed.
    pub fn replace(&mut self, items: Vec<(String, String)>) -> anyhow::Result<()> {
        let mut next = BTreeMap::new();
        for (name, url) in items {
            let name = name.trim().to_owned();
            let url = url.trim().to_owned();
            if !name.is_empty() && !url.is_empty() {
                next.insert(name, url);
            }
        }
        backup_existing(&self.path)?;
        self.entries = next;
        self.save()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let mut out = String::new();
        for (name, url) in &self.entries {
            out.push_str(name);
            out.push(' ');
            out.push_str(url);
            out.push('\n');
        }
        write_atomic(&self.path, &out)
    }
}

/// Riptide-compatible plain-text bookmarks file (`<config>/bookmarks/urls`, one `url title` entry per line).
#[derive(Clone, Debug)]
pub struct PlainBookmarks {
    path: PathBuf,
    entries: Vec<(String, String)>,
}

impl PlainBookmarks {
    /// Loads plain-text bookmarks from `path`, returning an empty store when the file does not exist.
    pub fn load(path: impl Into<PathBuf>) -> anyhow::Result<Self> {
        let path = path.into();
        let mut entries = Vec::new();
        if path.exists() {
            let content =
                fs::read_to_string(&path).with_context(|| format!("failed to read bookmarks {}", path.display()))?;
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let (url, title) = match trimmed.split_once(char::is_whitespace) {
                    Some((url, title)) => (url.trim(), title.trim()),
                    None => (trimmed, ""),
                };
                if !url.is_empty() {
                    if let Some(existing) = entries.iter_mut().find(|(u, _)| u == url) {
                        existing.1 = title.to_owned();
                    } else {
                        entries.push((url.to_owned(), title.to_owned()));
                    }
                }
            }
        }
        Ok(Self { path, entries })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn backup_path(&self) -> PathBuf {
        backup_path_for(&self.path)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, url: &str) -> bool {
        self.entries.iter().any(|(existing, _)| existing == url)
    }

    pub fn get(&self, url: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == url)
            .map(|(_, title)| title.as_str())
    }

    pub fn list(&self) -> Vec<(String, String)> {
        self.entries.clone()
    }

    pub fn add(&mut self, url: impl Into<String>, title: impl Into<String>) -> anyhow::Result<()> {
        let url = url.into().trim().to_owned();
        let title = title.into().trim().to_owned();
        ensure!(!url.is_empty(), "bookmark URL cannot be empty");
        ensure!(
            !url.contains('\n') && !title.contains('\n'),
            "bookmark fields cannot contain newlines"
        );
        if let Some(existing) = self.entries.iter_mut().find(|(u, _)| u == &url) {
            existing.1 = title;
        } else {
            self.entries.push((url, title));
        }
        self.save()
    }

    pub fn delete(&mut self, url: &str) -> anyhow::Result<bool> {
        let before = self.entries.len();
        self.entries.retain(|(existing, _)| existing != url);
        let removed = self.entries.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    /// Replaces all bookmarks, saving the previous file to `<path>.prev` if it existed.
    pub fn replace(&mut self, items: Vec<(String, String)>) -> anyhow::Result<()> {
        let mut next: Vec<(String, String)> = Vec::new();
        for (url, title) in items {
            let url = url.trim().to_owned();
            let title = title.trim().to_owned();
            if url.is_empty() {
                continue;
            }
            if let Some(existing) = next.iter_mut().find(|(u, _)| u == &url) {
                existing.1 = title;
            } else {
                next.push((url, title));
            }
        }
        backup_existing(&self.path)?;
        self.entries = next;
        self.save()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let mut out = String::new();
        for (url, title) in &self.entries {
            out.push_str(url);
            if !title.is_empty() {
                out.push(' ');
                out.push_str(title);
            }
            out.push('\n');
        }
        write_atomic(&self.path, &out)
    }
}

#[cfg(test)]
#[path = "marks_tests.rs"]
mod marks_tests;
