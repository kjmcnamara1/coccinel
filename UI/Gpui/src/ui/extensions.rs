/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The extensions and cached filter lists that the Hub loads at its start:
//! - extensions listed in `extensions.load`
//! - uBlock Origin (for sites needing full dynamic filtering and scriptlets)
//! - a static MV3 main-world YouTube ad shield so ad fields are stripped on the very first load,
//!   since uBlock Origin falls back to CSP-blocked inline/blob injection before its first reload
//! - cached filter lists from `content.blocking.adblock.lists` passed with `--content-blocker-list`,
//!   so even temporary profiles start immediately with EasyList, EasyPrivacy, and uAssets active

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use crate::config::Config;
use crate::contract::ConfigAccess;

const UBLOCK_ORIGIN_URL: &str = "https://addons.mozilla.org/firefox/downloads/latest/ublock-origin/latest.xpi";
const DEFAULT_UPDATE_INTERVAL_SECS: u64 = 24 * 60 * 60;

const YOUTUBE_SHIELD_MANIFEST: &str = r#"{
  "manifest_version": 3,
  "name": "Fret YouTube Ad Shield",
  "version": "1.0.0",
  "host_permissions": [
    "https://*.youtube.com/*",
    "https://*.youtube-nocookie.com/*"
  ],
  "content_scripts": [
    {
      "matches": [
        "https://*.youtube.com/*",
        "https://*.youtube-nocookie.com/*"
      ],
      "js": ["shield.js"],
      "run_at": "document_start",
      "world": "MAIN",
      "all_frames": true
    }
  ]
}
"#;

// Mirrors the core YouTube ad-stripping scriptlets from uAssets (filters.min.txt / quick-fixes.min.txt)
// in the page's MAIN world at document_start so YouTube's CSP cannot block them on the first visit.
const YOUTUBE_SHIELD_SCRIPT: &str = r#"(() => {
    if (window.__fretYtShield) return;
    window.__fretYtShield = true;

    const AD_KEYS = ["adPlacements", "playerAds", "adSlots", "adBreakHeartbeatParams"];
    const ENDPOINT_RE = /\/(?:youtubei\/v1\/(?:player|get_watch|next)|watch\?|playlist\?list=)/;

    function hasAdKeyMarker(text) {
        return typeof text === "string" && (
            text.includes("adPlacements") ||
            text.includes("playerAds") ||
            text.includes("adSlots") ||
            text.includes("adBreakHeartbeatParams")
        );
    }

    function stripObject(value) {
        if (!value || typeof value !== "object") return false;
        let changed = false;
        if (Array.isArray(value)) {
            for (let i = 0; i < value.length; i++) {
                const item = value[i];
                if (item && typeof item === "object" && item.playerResponse) {
                    if (stripObject(item.playerResponse)) changed = true;
                }
            }
            return changed;
        }
        for (const key of AD_KEYS) {
            if (key in value) {
                try {
                    delete value[key];
                    changed = true;
                } catch {}
            }
        }
        if (value.playerResponse && typeof value.playerResponse === "object") {
            if (stripObject(value.playerResponse)) changed = true;
        }
        return changed;
    }

    function guardGlobalObject(target, prop) {
        let current = target[prop];
        const protect = (obj) => {
            if (!obj || typeof obj !== "object") return obj;
            stripObject(obj);
            for (const key of AD_KEYS) {
                try {
                    Object.defineProperty(obj, key, {
                        configurable: true,
                        enumerable: false,
                        get() { return undefined; },
                        set() {},
                    });
                } catch {}
            }
            return obj;
        };
        if (current) protect(current);
        try {
            Object.defineProperty(target, prop, {
                configurable: true,
                get() { return current; },
                set(next) { current = protect(next); },
            });
        } catch {}
    }

    guardGlobalObject(window, "ytInitialPlayerResponse");
    guardGlobalObject(window, "playerResponse");

    const origParse = JSON.parse;
    JSON.parse = new Proxy(origParse, {
        apply(target, thisArg, args) {
            const parsed = Reflect.apply(target, thisArg, args);
            if (hasAdKeyMarker(args[0])) stripObject(parsed);
            return parsed;
        },
    });

    const origJson = Response.prototype.json;
    Response.prototype.json = new Proxy(origJson, {
        apply(target, thisArg, args) {
            return Reflect.apply(target, thisArg, args).then((data) => {
                if (thisArg && typeof thisArg.url === "string" && ENDPOINT_RE.test(thisArg.url)) {
                    stripObject(data);
                }
                return data;
            });
        },
    });

    const origText = Response.prototype.text;
    Response.prototype.text = new Proxy(origText, {
        apply(target, thisArg, args) {
            return Reflect.apply(target, thisArg, args).then((text) => {
                if (
                    thisArg &&
                    typeof thisArg.url === "string" &&
                    ENDPOINT_RE.test(thisArg.url) &&
                    hasAdKeyMarker(text)
                ) {
                    try {
                        const data = origParse.call(JSON, text);
                        if (stripObject(data)) return JSON.stringify(data);
                    } catch {}
                }
                return text;
            });
        },
    });

    const xhrUrls = new WeakMap();
    const origOpen = XMLHttpRequest.prototype.open;
    XMLHttpRequest.prototype.open = new Proxy(origOpen, {
        apply(target, thisArg, args) {
            try {
                xhrUrls.set(thisArg, String(args[1] ?? ""));
            } catch {}
            return Reflect.apply(target, thisArg, args);
        },
    });

    const respTextDesc = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, "responseText");
    if (respTextDesc && respTextDesc.get) {
        Object.defineProperty(XMLHttpRequest.prototype, "responseText", {
            configurable: true,
            enumerable: respTextDesc.enumerable,
            get() {
                const raw = respTextDesc.get.call(this);
                const url = xhrUrls.get(this) || "";
                if (ENDPOINT_RE.test(url) && hasAdKeyMarker(raw)) {
                    try {
                        const data = origParse.call(JSON, raw);
                        if (stripObject(data)) return JSON.stringify(data);
                    } catch {}
                }
                return raw;
            },
        });
    }

    const respDesc = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, "response");
    if (respDesc && respDesc.get) {
        Object.defineProperty(XMLHttpRequest.prototype, "response", {
            configurable: true,
            enumerable: respDesc.enumerable,
            get() {
                const raw = respDesc.get.call(this);
                const url = xhrUrls.get(this) || "";
                if (!ENDPOINT_RE.test(url)) return raw;
                if (typeof raw === "string" && hasAdKeyMarker(raw)) {
                    try {
                        const data = origParse.call(JSON, raw);
                        if (stripObject(data)) return JSON.stringify(data);
                    } catch {}
                } else if (raw && typeof raw === "object") {
                    stripObject(raw);
                }
                return raw;
            },
        });
    }
})();
"#;

pub(super) fn ublock_origin_file(data_dir: &Path) -> PathBuf {
    data_dir.join("extensions").join("ublock-origin.xpi")
}

pub(super) fn youtube_shield_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("extensions").join("fret-yt-shield")
}

pub(super) fn filter_list_cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("adblock").join("lists")
}

fn wants_ublock_origin(config: &Config) -> bool {
    config.get_bool("extensions.enabled")
        && config.get_bool("content.blocking.enabled")
        && config.get_bool("content.blocking.ublock_origin")
}

fn filter_list_hash(url: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in url.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    hash
}

pub(super) fn filter_list_urls(config: &Config) -> Vec<String> {
    config
        .get("content.blocking.adblock.lists")
        .and_then(|value| value.as_string_list().map(<[String]>::to_vec))
        .unwrap_or_default()
        .into_iter()
        .map(|url| url.trim().to_owned())
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        .collect()
}

fn filter_list_file(cache_dir: &Path, url: &str) -> PathBuf {
    cache_dir.join(format!("{:016x}.txt", filter_list_hash(url)))
}

fn write_if_changed(path: &Path, contents: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(contents) {
        return Ok(());
    }
    std::fs::write(path, contents)
}

fn ensure_youtube_shield(data_dir: &Path) -> Option<PathBuf> {
    let dir = youtube_shield_dir(data_dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    write_if_changed(&dir.join("manifest.json"), YOUTUBE_SHIELD_MANIFEST).ok()?;
    write_if_changed(&dir.join("shield.js"), YOUTUBE_SHIELD_SCRIPT).ok()?;
    Some(dir)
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
    if let Some(extra_paths) = config
        .get("extensions.paths")
        .and_then(|value| value.as_string_list().map(<[String]>::to_vec))
    {
        for path in extra_paths.iter().map(|path| expand_home(path)) {
            if path.exists() && !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    let ext_dir = config.get_str("extensions.directory").trim();
    if !ext_dir.is_empty() {
        let dir = expand_home(ext_dir);
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_ext = path.join("manifest.json").is_file() || path.extension().is_some_and(|ext| ext == "xpi");
                if is_ext && !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    let data_dir = &config.paths().data_dir;
    if wants_ublock_origin(config) {
        if let Some(shield_dir) = ensure_youtube_shield(data_dir) {
            paths.push(shield_dir);
        }
        let ublock_origin = ublock_origin_file(data_dir);
        if ublock_origin.is_file() {
            paths.push(ublock_origin);
        }
    }
    paths
        .into_iter()
        .flat_map(|path| ["--load-extension".to_owned(), path.to_string_lossy().into_owned()])
        .collect()
}

/// The arguments of the Hub that pass cached filter lists so even temporary profiles block ads immediately.
pub(super) fn filter_list_hub_arguments(config: &Config) -> Vec<String> {
    if !config.get_bool("content.blocking.enabled") {
        return Vec::new();
    }
    let cache_dir = filter_list_cache_dir(&config.paths().data_dir);
    filter_list_urls(config)
        .into_iter()
        .map(|url| filter_list_file(&cache_dir, &url))
        .filter(|path| path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0))
        .flat_map(|path| ["--content-blocker-list".to_owned(), path.to_string_lossy().into_owned()])
        .collect()
}

fn is_stale(path: &Path, max_age: Duration) -> bool {
    let Ok(modified) = path.metadata().and_then(|meta| meta.modified()) else {
        return true;
    };
    SystemTime::now()
        .duration_since(modified)
        .map_or(true, |age| age >= max_age)
}

/// Downloads missing or stale filter lists in the background so they are ready on the next launch.
pub(super) fn download_filter_lists_if_stale(config: &Config) -> Option<std::thread::JoinHandle<usize>> {
    if !config.get_bool("content.blocking.enabled") {
        return None;
    }
    let cache_dir = filter_list_cache_dir(&config.paths().data_dir);
    let interval_secs = u64::try_from(config.get_int("content.blocking.adblock.update_interval"))
        .unwrap_or(DEFAULT_UPDATE_INTERVAL_SECS);
    let max_age = Duration::from_secs(interval_secs);
    let stale_urls: Vec<String> = filter_list_urls(config)
        .into_iter()
        .filter(|url| {
            let file = filter_list_file(&cache_dir, url);
            !file.metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0)
                || (interval_secs > 0 && is_stale(&file, max_age))
        })
        .collect();
    (!stale_urls.is_empty()).then(|| download_filter_lists(cache_dir, stale_urls))
}

fn read_prefix(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Downloads the given filter lists into `cache_dir` and returns how many succeeded.
pub(super) fn download_filter_lists(cache_dir: PathBuf, urls: Vec<String>) -> std::thread::JoinHandle<usize> {
    std::thread::spawn(move || {
        if std::fs::create_dir_all(&cache_dir).is_err() {
            return 0;
        }
        let mut updated = 0usize;
        for url in urls {
            let file = filter_list_file(&cache_dir, &url);
            let partial = file.with_extension("txt.part");
            let downloaded = Command::new("curl")
                .args([
                    "--fail",
                    "--silent",
                    "--location",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--connect-timeout",
                    "10",
                    "--max-time",
                    "60",
                    "-o",
                ])
                .arg(&partial)
                .arg("--")
                .arg(&url)
                .status()
                .is_ok_and(|status| status.success());
            let valid = read_prefix(&partial, 1024).is_some_and(|bytes| {
                if bytes.is_empty() {
                    return false;
                }
                let head = bytes
                    .iter()
                    .position(|b| !b.is_ascii_whitespace())
                    .map_or(&[][..], |i| &bytes[i..]);
                let prefix = String::from_utf8_lossy(&head[..head.len().min(32)]).to_ascii_lowercase();
                !prefix.starts_with("<!doctype") && !prefix.starts_with("<html")
            });
            if downloaded && valid && std::fs::rename(&partial, &file).is_ok() {
                updated += 1;
            } else {
                let _ = std::fs::remove_file(&partial);
            }
        }
        updated
    })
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
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--connect-timeout",
                "10",
                "--max-time",
                "120",
                "-o",
            ])
            .arg(&partial)
            .arg("--")
            .arg(UBLOCK_ORIGIN_URL)
            .status()
            .is_ok_and(|status| status.success());
        // An extension is a zip file; anything else is an error page.
        let is_zip = read_prefix(&partial, 4).is_some_and(|bytes| bytes.starts_with(b"PK\x03\x04"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, ConfigPaths};
    use crate::contract::SettingValue;

    fn temp_config(label: &str) -> (PathBuf, Config) {
        let dir = std::env::temp_dir().join(format!("fret-ext-test-{}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = ConfigPaths::from_dirs(dir.join("config"), dir.join("data"));
        let config = Config::new(paths);
        (dir, config)
    }

    #[test]
    fn hub_arguments_includes_youtube_shield_and_ublock_when_enabled() {
        let (dir, mut config) = temp_config("shield");
        let ublock = ublock_origin_file(&config.paths().data_dir);
        std::fs::create_dir_all(ublock.parent().unwrap()).unwrap();
        std::fs::write(&ublock, b"PK\x03\x04stub").unwrap();

        let args = hub_arguments(&config);
        let shield = youtube_shield_dir(&config.paths().data_dir);
        assert!(shield.join("manifest.json").is_file());
        assert!(shield.join("shield.js").is_file());
        assert!(args.contains(&shield.to_string_lossy().into_owned()));
        assert!(args.contains(&ublock.to_string_lossy().into_owned()));

        config
            .set("content.blocking.enabled", SettingValue::Bool(false), None)
            .unwrap();
        assert!(hub_arguments(&config).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_list_hub_arguments_only_passes_existing_nonempty_cached_lists() {
        let (dir, mut config) = temp_config("lists");
        let cache_dir = filter_list_cache_dir(&config.paths().data_dir);
        std::fs::create_dir_all(&cache_dir).unwrap();
        let url_present = "https://easylist.to/easylist/easylist.txt";
        let url_empty = "https://easylist.to/easylist/easyprivacy.txt";
        let present_file = filter_list_file(&cache_dir, url_present);
        let empty_file = filter_list_file(&cache_dir, url_empty);
        std::fs::write(&present_file, b"||ads.example^\n").unwrap();
        std::fs::write(&empty_file, b"").unwrap();

        let args = filter_list_hub_arguments(&config);
        assert_eq!(args, vec!["--content-blocker-list", &present_file.to_string_lossy()]);

        config
            .set("content.blocking.enabled", SettingValue::Bool(false), None)
            .unwrap();
        assert!(filter_list_hub_arguments(&config).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
