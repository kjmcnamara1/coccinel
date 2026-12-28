/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The extensions that the Hub loads at its start: those of `extensions.load`, and uBlock Origin for the ads that the
//! engine's filter lists cannot block, such as YouTube's, which come from the site itself and need uBlock Origin's
//! scriptlets.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::Config;
use crate::contract::ConfigAccess;

const UBLOCK_ORIGIN_URL: &str = "https://addons.mozilla.org/firefox/downloads/latest/ublock-origin/latest.xpi";

pub(super) fn ublock_origin_file(data_dir: &Path) -> PathBuf {
    data_dir.join("extensions").join("ublock-origin.xpi")
}

fn wants_ublock_origin(config: &Config) -> bool {
    config.get_bool("extensions.enabled")
        && config.get_bool("content.blocking.enabled")
        && config.get_bool("content.blocking.ublock_origin")
}

/// The arguments of the Hub that load the extensions.
pub(super) fn hub_arguments(config: &Config) -> Vec<String> {
    if !config.get_bool("extensions.enabled") {
        return Vec::new();
    }
    let mut paths: Vec<PathBuf> = config
        .get("extensions.load")
        .and_then(|value| value.as_string_list().map(<[String]>::to_vec))
        .unwrap_or_default()
        .iter()
        .map(|path| expand_home(path))
        .collect();
    let ublock_origin = ublock_origin_file(&config.paths().data_dir);
    if wants_ublock_origin(config) && ublock_origin.is_file() {
        paths.push(ublock_origin);
    }
    paths
        .into_iter()
        .flat_map(|path| ["--load-extension".to_owned(), path.to_string_lossy().into_owned()])
        .collect()
}

/// Downloads uBlock Origin when it is wanted and missing, in the background. It loads at the next start of the
/// browser, as the Hub takes extensions when it starts. Returns whether a download started.
/// shortcut: downloaded once and never updated; `:adblock-update` downloads it again.
pub(super) fn download_ublock_origin_if_missing(config: &Config) -> Option<std::thread::JoinHandle<bool>> {
    let file = ublock_origin_file(&config.paths().data_dir);
    (wants_ublock_origin(config) && !file.is_file()).then(|| download_ublock_origin(file))
}

pub(super) fn download_ublock_origin(file: PathBuf) -> std::thread::JoinHandle<bool> {
    std::thread::spawn(move || {
        let Some(dir) = file.parent() else {
            return false;
        };
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
        let partial = file.with_extension("xpi.part");
        let downloaded = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--location",
                "--connect-timeout",
                "10",
                "--max-time",
                "120",
                "-o",
            ])
            .arg(&partial)
            .arg(UBLOCK_ORIGIN_URL)
            .status()
            .is_ok_and(|status| status.success());
        // An extension is a zip file; anything else is an error page.
        let is_zip = std::fs::read(&partial).is_ok_and(|bytes| bytes.starts_with(b"PK\x03\x04"));
        if downloaded && is_zip && std::fs::rename(&partial, &file).is_ok() {
            return true;
        }
        let _ = std::fs::remove_file(&partial);
        false
    })
}

impl super::Shell {
    /// Shows a message in each window of the browser.
    pub(super) fn tell_all(cx: &mut gpui::AsyncApp, text: &'static str) {
        cx.update(|cx| {
            for window in cx.windows() {
                if let Some(shell) = window.downcast::<super::Shell>() {
                    let _ = shell.update(cx, |shell, _, cx| {
                        shell.push_status_message(crate::contract::MessageLevel::Info, "adblock", text);
                        cx.notify();
                    });
                }
            }
        });
    }
}

fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}
