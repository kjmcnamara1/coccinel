/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Full Fret-compatible settings schema, validation, value parsing, and Lua type metadata.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::OnceLock;

use anyhow::{Context as _, bail, ensure};

use crate::contract::{SettingValue, parse_hex_color};

/// Type and validation constraints for a single setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingType {
    Bool,
    Int,
    Float,
    String,
    Color,
    TriState,
    Enum(&'static [&'static str]),
    StringList,
    EnumList(&'static [&'static str]),
    StringMap,
}

/// Static metadata entry describing one Fret-compatible setting.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingMeta {
    pub name: &'static str,
    pub setting_type: SettingType,
    pub default: SettingValue,
    pub min_int: Option<i64>,
    pub max_int: Option<i64>,
    pub description: &'static str,
}

impl SettingMeta {
    pub fn possible_values(&self) -> &'static [&'static str] {
        match self.setting_type {
            SettingType::Bool => &["true", "false"],
            SettingType::TriState => &["ask", "true", "false"],
            SettingType::Enum(values) | SettingType::EnumList(values) => values,
            _ => &[],
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self.setting_type {
            SettingType::Bool => "bool",
            SettingType::Int => "int",
            SettingType::Float => "float",
            SettingType::String => "string",
            SettingType::Color => "color",
            SettingType::TriState => "tri-state",
            SettingType::Enum(_) => "enum",
            SettingType::StringList => "list<string>",
            SettingType::EnumList(_) => "list<enum>",
            SettingType::StringMap => "dict<string, string>",
        }
    }
}

fn s(value: &str) -> SettingValue {
    SettingValue::String(value.to_owned())
}

fn list(values: &[&str]) -> SettingValue {
    SettingValue::StringList(values.iter().map(|v| (*v).to_owned()).collect())
}

fn map(entries: &[(&str, &str)]) -> SettingValue {
    let mut out = BTreeMap::new();
    for (k, v) in entries {
        out.insert((*k).to_owned(), (*v).to_owned());
    }
    SettingValue::StringMap(out)
}

fn meta_bool(name: &'static str, default: bool, description: &'static str) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::Bool,
        default: SettingValue::Bool(default),
        min_int: None,
        max_int: None,
        description,
    }
}

fn meta_int(
    name: &'static str,
    default: i64,
    min_int: Option<i64>,
    max_int: Option<i64>,
    description: &'static str,
) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::Int,
        default: SettingValue::Int(default),
        min_int,
        max_int,
        description,
    }
}

fn meta_str(name: &'static str, default: &'static str, description: &'static str) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::String,
        default: s(default),
        min_int: None,
        max_int: None,
        description,
    }
}

fn meta_color(name: &'static str, description: &'static str) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::Color,
        default: s(""),
        min_int: None,
        max_int: None,
        description,
    }
}

fn meta_tristate(name: &'static str, default: &'static str, description: &'static str) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::TriState,
        default: s(default),
        min_int: None,
        max_int: None,
        description,
    }
}

fn meta_enum(
    name: &'static str,
    allowed: &'static [&'static str],
    default: &'static str,
    description: &'static str,
) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::Enum(allowed),
        default: s(default),
        min_int: None,
        max_int: None,
        description,
    }
}

fn meta_list(name: &'static str, default: &[&str], description: &'static str) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::StringList,
        default: list(default),
        min_int: None,
        max_int: None,
        description,
    }
}

fn meta_enum_list(
    name: &'static str,
    allowed: &'static [&'static str],
    default: &[&str],
    description: &'static str,
) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::EnumList(allowed),
        default: list(default),
        min_int: None,
        max_int: None,
        description,
    }
}

fn meta_map(name: &'static str, default: &[(&str, &str)], description: &'static str) -> SettingMeta {
    SettingMeta {
        name,
        setting_type: SettingType::StringMap,
        default: map(default),
        min_int: None,
        max_int: None,
        description,
    }
}

fn build_settings() -> Vec<SettingMeta> {
    vec![
        // General aliases, auto-save, bindings, changelog
        meta_map(
            "aliases",
            &[
                ("q", "close"),
                ("qa", "quit"),
                ("w", "session-save"),
                ("wq", "session-save ;; quit"),
            ],
            "Command aliases mapped to command strings.",
        ),
        meta_map(
            "bindings.key_mappings",
            &[],
            "Key remappings applied before keybinding lookup.",
        ),
        meta_enum(
            "changelog_after_upgrade",
            &["major", "minor", "patch", "never"],
            "minor",
            "When to show release notes after upgrading.",
        ),
        // Colors
        meta_color(
            "colors.completion.category.bg",
            "Completion category header background.",
        ),
        meta_color(
            "colors.completion.category.fg",
            "Completion category header foreground.",
        ),
        meta_color("colors.completion.description.fg", "Completion description text color."),
        meta_color("colors.completion.even.bg", "Completion even row background."),
        meta_color("colors.completion.fg", "Completion foreground text color."),
        meta_color(
            "colors.completion.item.selected.bg",
            "Selected completion item background.",
        ),
        meta_color(
            "colors.completion.item.selected.fg",
            "Selected completion item foreground.",
        ),
        meta_color("colors.completion.match.fg", "Completion matched substring foreground."),
        meta_color("colors.completion.odd.bg", "Completion odd row background."),
        meta_color("colors.hints.bg", "Hint label background."),
        meta_color("colors.hints.border", "Hint label border color."),
        meta_color("colors.hints.fg", "Hint label foreground."),
        meta_color("colors.hints.match.fg", "Hint matched prefix foreground."),
        meta_color("colors.keyhint.suffix.fg", "Keyhint suffix foreground."),
        meta_color("colors.messages.error.bg", "Error message background."),
        meta_color("colors.messages.error.fg", "Error message foreground."),
        meta_color("colors.messages.info.bg", "Info message background."),
        meta_color("colors.messages.info.fg", "Info message foreground."),
        meta_color("colors.messages.warning.bg", "Warning message background."),
        meta_color("colors.messages.warning.fg", "Warning message foreground."),
        meta_color("colors.prompts.bg", "Prompt overlay background."),
        meta_color("colors.prompts.border", "Prompt overlay border color."),
        meta_color("colors.prompts.fg", "Prompt overlay foreground."),
        meta_color("colors.prompts.key.bg", "Prompt key badge background."),
        meta_color("colors.statusbar.caret.bg", "Statusbar background in caret mode."),
        meta_color("colors.statusbar.caret.fg", "Statusbar foreground in caret mode."),
        meta_color("colors.statusbar.command.bg", "Statusbar background in command mode."),
        meta_color("colors.statusbar.command.fg", "Statusbar foreground in command mode."),
        meta_color("colors.statusbar.hint.bg", "Statusbar background in hint mode."),
        meta_color("colors.statusbar.hint.fg", "Statusbar foreground in hint mode."),
        meta_color("colors.statusbar.insert.bg", "Statusbar background in insert mode."),
        meta_color("colors.statusbar.insert.fg", "Statusbar foreground in insert mode."),
        meta_color("colors.statusbar.normal.bg", "Statusbar background in normal mode."),
        meta_color("colors.statusbar.normal.fg", "Statusbar foreground in normal mode."),
        meta_color(
            "colors.statusbar.passthrough.bg",
            "Statusbar background in passthrough mode.",
        ),
        meta_color(
            "colors.statusbar.passthrough.fg",
            "Statusbar foreground in passthrough mode.",
        ),
        meta_color(
            "colors.statusbar.private.bg",
            "Statusbar background in private browsing windows.",
        ),
        meta_color(
            "colors.statusbar.private.fg",
            "Statusbar foreground in private browsing windows.",
        ),
        meta_color("colors.statusbar.url.error.fg", "Statusbar URL color on error."),
        meta_color("colors.statusbar.url.hover.fg", "Statusbar hovered URL color."),
        meta_color(
            "colors.statusbar.url.success.http.fg",
            "Statusbar URL color for HTTP pages.",
        ),
        meta_color(
            "colors.statusbar.url.success.https.fg",
            "Statusbar URL color for HTTPS pages.",
        ),
        meta_color("colors.tabs.bar.bg", "Tab bar background."),
        meta_color("colors.tabs.even.bg", "Even unselected tab background."),
        meta_color("colors.tabs.even.fg", "Even unselected tab foreground."),
        meta_color("colors.tabs.indicator.error", "Tab error indicator color."),
        meta_color("colors.tabs.indicator.start", "Tab loading indicator color."),
        meta_color("colors.tabs.odd.bg", "Odd unselected tab background."),
        meta_color("colors.tabs.odd.fg", "Odd unselected tab foreground."),
        meta_color("colors.tabs.pinned.even.bg", "Even pinned tab background."),
        meta_color("colors.tabs.pinned.even.fg", "Even pinned tab foreground."),
        meta_color("colors.tabs.pinned.odd.bg", "Odd pinned tab background."),
        meta_color("colors.tabs.pinned.odd.fg", "Odd pinned tab foreground."),
        meta_color("colors.tabs.selected.accent", "Selected tab accent bar color."),
        meta_color("colors.tabs.selected.even.bg", "Even selected tab background."),
        meta_color("colors.tabs.selected.even.fg", "Even selected tab foreground."),
        meta_color("colors.tabs.selected.odd.bg", "Odd selected tab background."),
        meta_color("colors.tabs.selected.odd.fg", "Odd selected tab foreground."),
        meta_color("colors.webpage.bg", "Default webpage background color."),
        meta_bool(
            "colors.webpage.darkmode.enabled",
            false,
            "Enable forced dark mode on webpages.",
        ),
        meta_enum(
            "colors.webpage.preferred_color_scheme",
            &["auto", "light", "dark"],
            "auto",
            "Preferred color scheme exposed to webpages.",
        ),
        // Completion
        meta_int(
            "completion.cmd_history_max_items",
            100,
            Some(-1),
            None,
            "Maximum number of command history entries in completion (-1 for unlimited).",
        ),
        meta_int(
            "completion.delay",
            0,
            Some(0),
            None,
            "Delay in milliseconds before updating completion candidates.",
        ),
        meta_bool("completion.favicons", true, "Display favicons inside completion rows."),
        meta_str("completion.height", "50%", "Maximum height of the completion overlay."),
        meta_str(
            "completion.marks_order",
            "alphabetical",
            "Sort order for bookmarks in completion.",
        ),
        meta_int(
            "completion.min_chars",
            1,
            Some(0),
            None,
            "Minimum characters required before filtering completion.",
        ),
        meta_bool(
            "completion.multi_select",
            true,
            "Allow selecting multiple completion rows.",
        ),
        meta_list(
            "completion.open_categories",
            &["searchengines", "bookmarks", "history", "filesystem"],
            "Categories shown for :open completion.",
        ),
        meta_bool(
            "completion.quick",
            true,
            "Automatically complete when a single unambiguous match remains.",
        ),
        meta_enum(
            "completion.show",
            &["always", "auto", "never"],
            "always",
            "When to show the completion popup.",
        ),
        meta_bool(
            "completion.shrink",
            false,
            "Shrink completion height to fit visible rows.",
        ),
        meta_str(
            "completion.timestamp_format",
            "%Y-%m-%d %H:%M",
            "Timestamp format displayed in history completion.",
        ),
        meta_bool(
            "completion.use_best_match",
            false,
            "Pre-select the best completion match automatically.",
        ),
        meta_list(
            "completion.web_history.exclude",
            &[],
            "URL patterns excluded from history completion.",
        ),
        meta_int(
            "completion.web_history.max_items",
            -1,
            Some(-1),
            None,
            "Maximum number of history items shown in completion (-1 for unlimited).",
        ),
        meta_bool(
            "completion.web_history.relative_dates",
            true,
            "Display relative dates (such as yesterday or 3 days ago) for history entries in completion.",
        ),
        // Config and quit confirmation
        meta_bool(
            "config.watch",
            true,
            "Watch config.toml, config.lua, and themes for live reload.",
        ),
        meta_enum_list(
            "confirm_quit",
            &["always", "multiple-tabs", "downloads", "never"],
            &["never"],
            "Conditions under which quitting asks for confirmation.",
        ),
        // Content
        meta_bool("content.autoplay", true, "Allow media autoplay on webpages."),
        meta_list(
            "content.blocking.adblock.lists",
            &[
                "https://easylist.to/easylist/easylist.txt",
                "https://easylist.to/easylist/easyprivacy.txt",
                "https://ublockorigin.github.io/uAssets/filters/filters.min.txt",
                "https://ublockorigin.github.io/uAssets/filters/quick-fixes.min.txt",
                "https://ublockorigin.github.io/uAssets/filters/privacy.min.txt",
                "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt",
            ],
            "Addresses (https://) of the filter lists of the content blocker, which keeps them up to date.",
        ),
        meta_list(
            "content.blocking.adblock.rules",
            &[],
            "Additional adblock filter rules.",
        ),
        meta_int(
            "content.blocking.adblock.update_interval",
            86400,
            Some(0),
            None,
            "Interval in seconds between adblock list updates.",
        ),
        meta_bool("content.blocking.enabled", true, "Enable content blocking."),
        meta_bool(
            "content.blocking.ublock_origin",
            true,
            "Block ads with uBlock Origin as well, which also blocks the ads that come from a site itself, such as \
             YouTube's. The browser downloads it from addons.mozilla.org once, and it loads when the browser starts.",
        ),
        meta_list(
            "content.blocking.whitelist",
            &[],
            "URL patterns exempt from content blocking.",
        ),
        meta_int(
            "content.cache.size",
            0,
            Some(0),
            None,
            "Maximum disk cache size in bytes (0 for automatic).",
        ),
        meta_map(
            "content.call_mute_keys",
            &[],
            "Per-site key bindings forwarded to mute calls.",
        ),
        meta_list(
            "content.call_sites",
            &[],
            "Site patterns recognized as voice or video call applications.",
        ),
        meta_bool(
            "content.canvas_reading",
            true,
            "Allow webpages to read pixels from HTML canvas elements.",
        ),
        meta_enum(
            "content.cookies.accept",
            &["all", "no-3rdparty", "no-unknown-3rdparty", "never"],
            "all",
            "Cookie acceptance policy.",
        ),
        meta_bool("content.cookies.store", true, "Persist cookies across sessions."),
        meta_tristate(
            "content.desktop_capture",
            "ask",
            "Permission policy for screen and desktop capture.",
        ),
        meta_bool("content.dns_prefetch", true, "Enable DNS prefetching for links."),
        meta_tristate(
            "content.geolocation",
            "ask",
            "Permission policy for geolocation requests.",
        ),
        meta_str(
            "content.headers.accept_language",
            "en-US,en;q=0.9",
            "Value sent in the Accept-Language HTTP header.",
        ),
        meta_map(
            "content.headers.custom",
            &[],
            "Custom HTTP request headers sent with page loads.",
        ),
        meta_enum(
            "content.headers.do_not_track",
            &["true", "false", "auto", "none"],
            "true",
            "Value sent in the DNT HTTP header.",
        ),
        meta_enum(
            "content.headers.referer",
            &["always", "never", "same-domain"],
            "same-domain",
            "Policy controlling the HTTP Referer header.",
        ),
        meta_str(
            "content.headers.user_agent",
            "",
            "Override HTTP User-Agent string (empty uses engine default).",
        ),
        meta_bool("content.images", true, "Automatically load images on webpages."),
        meta_bool(
            "content.javascript.can_close_tabs",
            false,
            "Allow JavaScript to close tabs.",
        ),
        meta_bool(
            "content.javascript.can_open_tabs_automatically",
            false,
            "Allow JavaScript to open popups without user gesture.",
        ),
        meta_enum(
            "content.javascript.clipboard",
            &["none", "access", "access-paste", "ask", "true", "false"],
            "none",
            "Clipboard access policy for JavaScript.",
        ),
        meta_bool("content.javascript.enabled", true, "Enable JavaScript execution."),
        meta_map(
            "content.javascript.log_message.levels",
            &[],
            "Mapping of JavaScript console source to log level.",
        ),
        meta_bool(
            "content.local_content_can_access_file_urls",
            true,
            "Allow local file pages to access other file URLs.",
        ),
        meta_tristate(
            "content.media.audio_capture",
            "ask",
            "Permission policy for microphone audio capture.",
        ),
        meta_list(
            "content.media.blocked_codecs",
            &[],
            "Media codecs disabled during playback negotiation.",
        ),
        meta_str("content.media.camera", "", "Preferred camera device identifier."),
        meta_str(
            "content.media.microphone",
            "",
            "Preferred microphone device identifier.",
        ),
        meta_str("content.media.speaker", "", "Preferred speaker device identifier."),
        meta_tristate(
            "content.media.video_capture",
            "ask",
            "Permission policy for camera video capture.",
        ),
        meta_tristate("content.mouse_lock", "ask", "Permission policy for pointer lock."),
        meta_bool("content.mute", false, "Mute audio output for pages."),
        meta_str(
            "content.notifications.app_name",
            "Fret",
            "Application name sent with desktop notifications.",
        ),
        meta_tristate(
            "content.notifications.enabled",
            "ask",
            "Permission policy for web notifications.",
        ),
        meta_enum(
            "content.notifications.presenter",
            &["auto", "libnotify", "qt", "messages", "herbe", "dunst", "none"],
            "auto",
            "Notification delivery backend.",
        ),
        meta_bool(
            "content.notifications.show_origin",
            true,
            "Show the site origin in notifications.",
        ),
        meta_bool(
            "content.notifications.site_icon",
            true,
            "Show the site favicon in notifications.",
        ),
        meta_int(
            "content.notifications.timeout",
            -1,
            Some(-1),
            None,
            "Notification timeout in milliseconds (-1 for system default).",
        ),
        meta_enum(
            "content.notifications.urgency",
            &["low", "normal", "critical"],
            "normal",
            "Default urgency for web notifications.",
        ),
        meta_enum(
            "content.pdf_viewer",
            &["builtin", "pdfjs", "download", "external", "none", "true", "false"],
            "builtin",
            "Handler used for PDF documents.",
        ),
        meta_bool(
            "content.prefers_reduced_motion",
            false,
            "Advertise prefers-reduced-motion to webpages.",
        ),
        meta_str(
            "content.proxy",
            "system",
            "Proxy specification (system, none, or proxy URL).",
        ),
        meta_tristate(
            "content.register_protocol_handler",
            "ask",
            "Permission policy for registerProtocolHandler requests.",
        ),
        meta_enum(
            "content.tls.certificate_errors",
            &["ask", "ask-block-thirdparty", "block", "load-insecurely"],
            "ask",
            "Policy for TLS certificate validation errors.",
        ),
        meta_enum(
            "content.unknown_url_scheme_policy",
            &["disallow", "allow-from-user-interaction", "allow-all"],
            "allow-from-user-interaction",
            "Policy for navigating to unknown URL schemes.",
        ),
        meta_list(
            "content.user_stylesheets",
            &[],
            "Paths to custom user CSS stylesheets injected into pages.",
        ),
        meta_bool("content.webgl", true, "Enable WebGL rendering."),
        meta_enum(
            "content.webrtc_ip_handling_policy",
            &[
                "all-interfaces",
                "default-public-and-private-interfaces",
                "default-public-interface-only",
                "disable-non-proxied-udp",
            ],
            "all-interfaces",
            "WebRTC IP address exposure policy.",
        ),
        meta_bool("content.widevine", false, "Enable Widevine DRM support if installed."),
        meta_int(
            "content.widevine_update_interval",
            604800,
            Some(0),
            None,
            "Interval in seconds between Widevine update checks.",
        ),
        // Crash reporting
        meta_str("crash_report.email", "", "Contact email included in crash reports."),
        // Downloads
        meta_str(
            "downloads.location.directory",
            "",
            "Default directory for downloads (empty uses system Downloads).",
        ),
        meta_enum(
            "downloads.location.picker",
            &["builtin", "command", "system", "external", "none"],
            "builtin",
            "Picker used to choose download destination paths.",
        ),
        meta_bool(
            "downloads.location.prompt",
            true,
            "Prompt for destination before starting each download.",
        ),
        meta_bool(
            "downloads.location.remember",
            true,
            "Remember the last download directory.",
        ),
        meta_enum(
            "downloads.location.suggestion",
            &["path", "filename", "both"],
            "path",
            "Default text suggested in the download path prompt.",
        ),
        meta_str(
            "downloads.open_dispatcher",
            "",
            "Command template used to open completed downloads.",
        ),
        meta_int(
            "downloads.remove_finished",
            -1,
            Some(-1),
            None,
            "Milliseconds after which finished downloads are removed (-1 disables).",
        ),
        // Editor
        meta_list(
            "editor.command",
            &["nvim", "-f", "{file}", "-c", "normal {line}G{column0}l"],
            "External editor command and arguments.",
        ),
        meta_bool("editor.file_urls", false, "Allow opening file URLs in the editor."),
        meta_bool(
            "editor.remove_file",
            true,
            "Delete temporary editor files after the editor exits.",
        ),
        meta_bool("editor.vim", false, "Enable embedded Vim-style text editing helpers."),
        // Extensions
        meta_bool("extensions.enabled", true, "Enable browser extensions."),
        meta_list("extensions.paths", &[], "Additional extension search paths."),
        meta_list("extensions.load", &[], "Extension directories loaded on startup."),
        meta_str(
            "extensions.directory",
            "",
            "Primary directory storing installed extensions.",
        ),
        meta_bool(
            "extensions.auto_update",
            false,
            "Automatically update installed extensions.",
        ),
        // Fileselect
        meta_enum(
            "fileselect.handler",
            &["default", "external", "builtin"],
            "default",
            "Handler used for file input selection dialogs.",
        ),
        meta_enum(
            "fileselect.picker",
            &["builtin", "external", "system"],
            "builtin",
            "File picker backend.",
        ),
        meta_list(
            "fileselect.single_file.command",
            &[],
            "External command used to pick a single file.",
        ),
        meta_list(
            "fileselect.multiple_files.command",
            &[],
            "External command used to pick multiple files.",
        ),
        meta_list(
            "fileselect.folder.command",
            &[],
            "External command used to pick a folder.",
        ),
        // Fonts
        meta_str("fonts.default_family", "sans-serif", "Default UI font family."),
        meta_str("fonts.default_size", "13px", "Default UI font size."),
        meta_str(
            "fonts.completion.category",
            "default_size default_family",
            "Completion category font.",
        ),
        meta_str(
            "fonts.completion.entry",
            "default_size default_family",
            "Completion row font.",
        ),
        meta_str("fonts.contextmenu", "default_size default_family", "Context menu font."),
        meta_str("fonts.debug_console", "default_size monospace", "Debug console font."),
        meta_str("fonts.downloads", "default_size default_family", "Downloads bar font."),
        meta_str(
            "fonts.hints",
            "bold default_size monospace",
            "Hint label font: optional bold or italic, a size, and a family.",
        ),
        meta_str("fonts.keyhint", "default_size monospace", "Keyhint overlay font."),
        meta_str(
            "fonts.messages.error",
            "default_size default_family",
            "Error message font.",
        ),
        meta_str(
            "fonts.messages.info",
            "default_size default_family",
            "Info message font.",
        ),
        meta_str(
            "fonts.messages.warning",
            "default_size default_family",
            "Warning message font.",
        ),
        meta_str("fonts.prompts", "default_size default_family", "Prompt overlay font."),
        meta_str("fonts.statusbar", "default_size default_family", "Statusbar font."),
        meta_str(
            "fonts.tabs.selected",
            "default_size default_family",
            "Selected tab title font.",
        ),
        meta_str(
            "fonts.tabs.unselected",
            "default_size default_family",
            "Unselected tab title font.",
        ),
        meta_str("fonts.tooltip", "default_size default_family", "Tooltip font."),
        meta_str("fonts.web.family.cursive", "", "Default cursive webpage font family."),
        meta_str("fonts.web.family.fantasy", "", "Default fantasy webpage font family."),
        meta_str("fonts.web.family.fixed", "", "Default monospace webpage font family."),
        meta_str(
            "fonts.web.family.sans_serif",
            "",
            "Default sans-serif webpage font family.",
        ),
        meta_str("fonts.web.family.serif", "", "Default serif webpage font family."),
        meta_str("fonts.web.family.standard", "", "Default standard webpage font family."),
        meta_int(
            "fonts.web.size.default",
            16,
            Some(1),
            None,
            "Default webpage font size in px.",
        ),
        meta_int(
            "fonts.web.size.default_fixed",
            13,
            Some(1),
            None,
            "Default fixed-width webpage font size in px.",
        ),
        meta_int(
            "fonts.web.size.minimum",
            0,
            Some(0),
            None,
            "Minimum webpage font size in px.",
        ),
        meta_int(
            "fonts.web.size.minimum_logical",
            6,
            Some(0),
            None,
            "Minimum logical webpage font size in px.",
        ),
        // Hints
        meta_enum(
            "hints.auto_follow",
            &["always", "unique-match", "full-match", "never"],
            "unique-match",
            "When to automatically follow a matched hint.",
        ),
        meta_int(
            "hints.auto_follow_timeout",
            0,
            Some(0),
            None,
            "Duration in ms to ignore keystrokes after auto-following a hint.",
        ),
        meta_str("hints.chars", "asdfghjkl", "Characters used to construct hint labels."),
        meta_str(
            "hints.dictionary",
            "/usr/share/dict/words",
            "Wordlist file used when hints.mode is word.",
        ),
        meta_bool(
            "hints.hide_unmatched_rapid_hints",
            true,
            "Hide unmatched hints in rapid hinting mode.",
        ),
        meta_bool(
            "hints.leave_on_load",
            false,
            "Leave hint mode when a page finishes loading.",
        ),
        meta_int(
            "hints.min_chars",
            1,
            Some(1),
            None,
            "Minimum number of characters used for hint labels.",
        ),
        meta_enum(
            "hints.mode",
            &["letter", "number", "word"],
            "letter",
            "Strategy used to generate hint labels.",
        ),
        meta_list(
            "hints.next_regexes",
            &[
                r"\bnext\b",
                r"\bmore\b",
                r"\bnewer\b",
                r"\b[>→»]\b",
                r"\b(>>|»)\b",
                r"\bcontinue\b",
            ],
            "Regexes matching 'next page' links.",
        ),
        meta_map(
            "hints.padding",
            &[("top", "1"), ("bottom", "1"), ("left", "3"), ("right", "3")],
            "Padding in pixels inside hint badges.",
        ),
        meta_list(
            "hints.prev_regexes",
            &[
                r"\bprev(ious)?\b",
                r"\bback\b",
                r"\bolder\b",
                r"\b[<←«]\b",
                r"\b(<<|«)\b",
            ],
            "Regexes matching 'previous page' links.",
        ),
        meta_int(
            "hints.radius",
            4,
            Some(0),
            None,
            "Border radius in pixels for hint badges.",
        ),
        meta_bool("hints.scatter", true, "Scatter hint labels evenly across the alphabet."),
        meta_map(
            "hints.selectors",
            &[
                (
                    "all",
                    "a, area, textarea, select, input:not([type=hidden]), button, frame, iframe, [onclick], [onmousedown], [role=link], [role=option], [role=button], [role=tab], [role=checkbox], [role=menuitem], [role=menuitemcheckbox], [role=menuitemradio], [role=treeitem], [tabindex]:not([tabindex=\"-1\"])",
                ),
                ("links", "a[href], area[href], link[href], [role=link][href]"),
                ("images", "img"),
                ("media", "audio, img, video"),
                ("url", "[src], [href]"),
                (
                    "inputs",
                    "input[type=text], input[type=date], input[type=datetime-local], input[type=email], input[type=month], input[type=number], input[type=password], input[type=search], input[type=tel], input[type=time], input[type=url], input[type=week], input:not([type]), textarea, [contenteditable=\"\"], [contenteditable=true]",
                ),
            ],
            "CSS selectors defining hint target groups.",
        ),
        meta_bool("hints.uppercase", false, "Display hint labels in uppercase."),
        // Input
        meta_enum(
            "input.forward_unbound_keys",
            &["all", "auto", "none"],
            "auto",
            "Which unbound keys in normal mode are forwarded to webpages.",
        ),
        meta_bool(
            "input.insert_mode.auto_enter",
            true,
            "Automatically enter insert mode when an editable element is focused.",
        ),
        meta_bool(
            "input.insert_mode.auto_leave",
            true,
            "Automatically leave insert mode when an editable element loses focus.",
        ),
        meta_bool(
            "input.insert_mode.auto_load",
            false,
            "Automatically enter insert mode if an editable element is focused on load.",
        ),
        meta_bool(
            "input.insert_mode.leave_on_load",
            true,
            "Leave insert mode when a new page finishes loading.",
        ),
        meta_bool(
            "input.match_counts",
            true,
            "Display numeric prefix counts while typing key sequences.",
        ),
        meta_bool("input.media_keys", true, "Forward media keys to webpages."),
        meta_enum(
            "input.mode_override",
            &["none", "normal", "insert", "passthrough"],
            "none",
            "Force a specific input mode for matching URLs.",
        ),
        meta_bool(
            "input.mouse.rocker_gestures",
            false,
            "Enable left/right mouse button rocker gestures for history navigation.",
        ),
        meta_int(
            "input.partial_timeout",
            0,
            Some(0),
            None,
            "Timeout in milliseconds before clearing partial key chains (0 disables).",
        ),
        meta_bool(
            "input.spatial_navigation",
            false,
            "Enable arrow-key spatial navigation between focusable elements.",
        ),
        // Keyhint and messages
        meta_list("keyhint.blacklist", &[], "Key chains excluded from the keyhint popup."),
        meta_int(
            "keyhint.delay",
            500,
            Some(0),
            None,
            "Delay in milliseconds before displaying the keyhint popup.",
        ),
        meta_int(
            "messages.timeout",
            3000,
            Some(0),
            None,
            "Duration in milliseconds before transient messages clear.",
        ),
        // New instance target
        meta_enum(
            "new_instance_open_target",
            &[
                "tab",
                "tab-bg",
                "tab-silent",
                "tab-bg-silent",
                "window",
                "private-window",
            ],
            "tab",
            "Where to open URLs passed from a new browser instance.",
        ),
        meta_enum(
            "new_instance_open_target_window",
            &["first-opened", "last-opened", "last-focused", "last-visible"],
            "last-focused",
            "Which window receives URLs from a new browser instance.",
        ),
        // Picture-in-Picture
        meta_bool(
            "pip.auto_on_tab_switch",
            false,
            "Automatically enter Picture-in-Picture when switching away from a playing tab whose media session supports it.",
        ),
        // Plugins
        meta_str("plugins.catalog", "", "URL or path to the plugin catalog index."),
        meta_int(
            "plugins.check_interval",
            86400,
            Some(0),
            None,
            "Interval in seconds between plugin update checks.",
        ),
        // Prompt
        meta_enum(
            "prompt.position",
            &["bottom", "center", "docked"],
            "bottom",
            "Position of interactive prompt overlays.",
        ),
        meta_int(
            "prompt.width",
            560,
            Some(1),
            None,
            "Preferred width in pixels of prompt overlays.",
        ),
        // Scrolling
        meta_enum(
            "scrolling.bar",
            &["always", "never", "when-searching", "overlay"],
            "overlay",
            "Scrollbar visibility behavior.",
        ),
        meta_bool("scrolling.smooth", true, "Enable smooth scrolling animations."),
        // Search
        meta_enum(
            "search.ignore_case",
            &["always", "never", "smart"],
            "smart",
            "Case sensitivity mode for in-page find.",
        ),
        meta_bool(
            "search.incremental",
            true,
            "Highlight matches while typing a search query.",
        ),
        meta_bool(
            "search.wrap",
            true,
            "Wrap around when reaching the first or last match.",
        ),
        meta_bool(
            "search.wrap_messages",
            true,
            "Show a message when in-page search wraps around.",
        ),
        // Session
        meta_bool(
            "session.auto_save",
            false,
            "Automatically save the current session on change and exit.",
        ),
        meta_int(
            "session.auto_save_interval",
            15000,
            Some(0),
            None,
            "Interval in milliseconds between automatic state saves.",
        ),
        meta_str(
            "session.default_name",
            "default",
            "Default session name used by :session-save and :session-load.",
        ),
        meta_bool(
            "session.lazy_restore",
            false,
            "Defer loading inactive tabs until selected during session restore.",
        ),
        // Spellcheck
        meta_list("spellcheck.languages", &[], "Enabled spellcheck language codes."),
        // Statusbar
        meta_map(
            "statusbar.padding",
            &[("top", "2"), ("bottom", "2"), ("left", "6"), ("right", "6")],
            "Padding in pixels inside the statusbar.",
        ),
        meta_bool(
            "statusbar.hide_inactive_nav",
            false,
            "Hide inactive back/forward buttons in the statusbar instead of dimming them.",
        ),
        meta_enum(
            "statusbar.position",
            &["top", "bottom"],
            "bottom",
            "Edge where the statusbar is rendered.",
        ),
        meta_int(
            "statusbar.progress_height",
            2,
            Some(0),
            Some(12),
            "Height in pixels of the site loading bar along the statusbar edge (0 to hide).",
        ),
        meta_enum(
            "statusbar.show",
            &["always", "never", "in-mode"],
            "always",
            "When to show the statusbar.",
        ),
        meta_list(
            "statusbar.widgets",
            &[
                "mode",
                "url",
                "keypress",
                "search_match",
                "history",
                "refresh",
                "block",
                "extensions",
                "close",
            ],
            "Ordered list of widgets displayed in the statusbar (mode, url, keypress, search_match, history, refresh, block, extensions, close, downloads, muted, media, sharing, zoom, scroll, scroll_raw, tabs, progress, clock, clock:<fmt>, text:<literal>, lua:<name>).",
        ),
        // Tabs
        meta_int(
            "tabs.auto_unload_minutes",
            0,
            Some(0),
            Some(10080),
            "Automatically unload inactive tabs after this many minutes to free memory (0 to disable).",
        ),
        meta_enum(
            "tabs.close_mouse_button",
            &["right", "middle", "none"],
            "middle",
            "Mouse button that closes a tab when clicked.",
        ),
        meta_enum(
            "tabs.close_mouse_button_on_bar",
            &["new-tab", "close-current", "close-last", "ignore"],
            "new-tab",
            "Action when clicking the close button on empty tab bar space.",
        ),
        meta_bool(
            "tabs.collapsed",
            false,
            "Start with the vertical tab bar collapsed into an icon rail.",
        ),
        meta_enum(
            "tabs.favicons.show",
            &["always", "never", "pinned"],
            "always",
            "When to show favicons in the tab strip.",
        ),
        meta_int(
            "tabs.focus_stack_size",
            10,
            Some(-1),
            None,
            "Number of previously focused tabs retained (-1 for unlimited).",
        ),
        meta_int(
            "tabs.indicator.width",
            3,
            Some(0),
            None,
            "Width in pixels of the active tab indicator bar.",
        ),
        meta_bool(
            "tabs.island",
            false,
            "Render the tab bar as a compact rounded bubble sized to its contents when tabs.show is switching.",
        ),
        meta_enum(
            "tabs.last_close",
            &["ignore", "blank", "startpage", "default-page", "close"],
            "ignore",
            "Behavior when closing the last tab in a window.",
        ),
        meta_int(
            "tabs.max_width",
            -1,
            Some(-1),
            None,
            "Maximum tab width in pixels (-1 for automatic).",
        ),
        meta_int(
            "tabs.min_width",
            -1,
            Some(-1),
            None,
            "Minimum tab width in pixels (-1 for automatic).",
        ),
        meta_enum(
            "tabs.mode_on_change",
            &["persist", "normal", "restore"],
            "normal",
            "Input mode applied when switching tabs.",
        ),
        meta_bool(
            "tabs.mousewheel_switching",
            true,
            "Allow switching tabs by scrolling over the tab bar.",
        ),
        meta_enum(
            "tabs.new_position.related",
            &["prev", "next", "first", "last"],
            "next",
            "Insertion position for tabs opened from the current page.",
        ),
        meta_enum(
            "tabs.new_position.unrelated",
            &["prev", "next", "first", "last"],
            "last",
            "Insertion position for unrelated new tabs.",
        ),
        meta_map(
            "tabs.padding",
            &[("top", "4"), ("bottom", "4"), ("left", "8"), ("right", "8")],
            "Padding in pixels inside each tab item.",
        ),
        meta_bool("tabs.pinned.close", false, "Allow closing pinned tabs with :tab-close."),
        meta_bool(
            "tabs.pinned.frozen",
            true,
            "Open cross-origin links from pinned tabs in a new tab.",
        ),
        meta_bool(
            "tabs.pinned.retain_index",
            true,
            "Restore a pinned tab to its previous position when it is unpinned.",
        ),
        meta_bool("tabs.pinned.shrink", true, "Render pinned tabs compactly."),
        meta_enum(
            "tabs.position",
            &["left", "right", "top", "bottom"],
            "left",
            "Placement of the tab bar or sidebar.",
        ),
        meta_enum(
            "tabs.select_on_remove",
            &["prev", "next", "last-used"],
            "next",
            "Tab selected after closing the active tab.",
        ),
        meta_enum(
            "tabs.show",
            &["always", "never", "multiple", "switching"],
            "always",
            "When to show the tab bar. Use switching to reveal it as an overlay when switching tabs or hovering the edge.",
        ),
        meta_int(
            "tabs.show_edge_px",
            12,
            Some(2),
            Some(100),
            "Distance in pixels from the window edge that triggers the tab bar when tabs.show is switching.",
        ),
        meta_int(
            "tabs.show_switching_delay",
            800,
            Some(0),
            None,
            "Duration in ms the tab bar remains visible after switching tabs or leaving hover when tabs.show is switching.",
        ),
        meta_bool(
            "tabs.tabs_are_windows",
            false,
            "Open each new tab in its own browser window.",
        ),
        meta_enum(
            "tabs.title.alignment",
            &["left", "right", "center"],
            "left",
            "Alignment of tab titles.",
        ),
        meta_str(
            "tabs.title.format",
            "{current_title}",
            "Format template for regular tab titles.",
        ),
        meta_str(
            "tabs.title.format_pinned",
            "{index}",
            "Format template for pinned tab titles.",
        ),
        meta_bool(
            "tabs.tooltips",
            true,
            "Show tooltip card previews when hovering over tabs.",
        ),
        meta_list(
            "tabs.widgets",
            &["pinned", "tabs", "new_tab", "collapse", "workspaces"],
            "Ordered list of widgets displayed in the tab bar.",
        ),
        meta_int(
            "tabs.tooltips.max_width",
            280,
            Some(120),
            None,
            "Maximum width in pixels of the tab hover tooltip card.",
        ),
        meta_bool(
            "tabs.tooltips.show_memory",
            true,
            "Show each tab's memory usage in the tab hover tooltip card.",
        ),
        meta_bool(
            "tabs.tooltips.show_preview",
            true,
            "Show a live preview thumbnail of inactive tabs in the tab hover tooltip card.",
        ),
        meta_bool(
            "tabs.tooltips.show_status",
            true,
            "Show tab status badges (pinned, private, audio, loading, blocked count) in tab hover tooltips.",
        ),
        meta_bool(
            "tabs.tooltips.show_title",
            true,
            "Show the page title in tab hover tooltip cards.",
        ),
        meta_bool(
            "tabs.tooltips.show_url",
            true,
            "Show the page URL in tab hover tooltip cards.",
        ),
        meta_int(
            "tabs.undo_stack_size",
            100,
            Some(-1),
            None,
            "Maximum number of closed tabs retained for :undo (-1 for unlimited).",
        ),
        meta_int(
            "tabs.width",
            220,
            Some(1),
            None,
            "Width in pixels of the vertical tab sidebar.",
        ),
        meta_bool("tabs.wrap", true, "Wrap tab selection around at the ends of the strip."),
        // UI
        meta_str(
            "ui.auto_theme.dark",
            "fret",
            "Theme used when ui.theme is auto and dark mode is preferred.",
        ),
        meta_str(
            "ui.auto_theme.light",
            "fret-light",
            "Theme used when ui.theme is auto and light mode is preferred.",
        ),
        meta_enum(
            "ui.overlay.position",
            &["floating", "center", "docked"],
            "floating",
            "Positioning style for command and completion overlays.",
        ),
        meta_int(
            "ui.overlay.width",
            640,
            Some(1),
            None,
            "Preferred width in pixels of floating overlays.",
        ),
        meta_str("ui.theme", "fret", "Active UI theme name or 'auto'."),
        // URL
        meta_enum(
            "url.auto_search",
            &["naive", "dns", "never", "schemeless"],
            "naive",
            "Heuristic for distinguishing URLs from search queries.",
        ),
        meta_str(
            "url.default_page",
            "about:blank",
            "Default page opened for new blank tabs.",
        ),
        meta_enum_list(
            "url.incdec_segments",
            &["host", "port", "path", "query", "anchor"],
            &["path", "query"],
            "URL segments incremented or decremented by :navigate increment/decrement.",
        ),
        meta_map(
            "url.searchengines",
            &[],
            "Search engines, one per line as Display Name = url [blank] (kw1, kw2). blank is optional, and \
             keywords are optional for DEFAULT. URLs support $s, $S, $s{_}, $s{$1/$2}, $-1, $+2, $0, %s, and {}. \
             In TOML, use [url.searchengines] for DEFAULT = \"url\" and [url.searchengines.Display_Name] with \
             keywords (string or array), url, and optional blank.",
        ),
        meta_list("url.start_pages", &[], "Pages opened when starting a new window."),
        meta_list(
            "url.yank_ignored_parameters",
            &[
                "ref",
                "utm_source",
                "utm_medium",
                "utm_campaign",
                "utm_term",
                "utm_content",
                "utm_name",
            ],
            "Query parameters stripped when yanking clean URLs.",
        ),
        // Window
        meta_bool("window.hide_decoration", false, "Hide OS window decorations."),
        meta_str(
            "window.title_format",
            "{perc}{current_title}{title_sep}Fret",
            "Format template for window titles.",
        ),
        // Zoom
        meta_str("zoom.default", "100%", "Default zoom level for new pages."),
        meta_list(
            "zoom.levels",
            &[
                "25%", "33%", "50%", "67%", "75%", "90%", "100%", "110%", "125%", "150%", "175%", "200%", "250%",
                "300%", "400%", "500%",
            ],
            "Discrete zoom levels stepped through by zoom-in and zoom-out.",
        ),
    ]
}

static SETTINGS: OnceLock<Vec<SettingMeta>> = OnceLock::new();
static SETTING_INDEX: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();

/// Returns all known Fret-compatible setting definitions.
/// The settings that Fret has and that this browser keeps but does not act on yet, so that their pages can say so.
/// shortcut: a list kept by hand; take a setting out of it when the browser starts to act on it.
pub const NO_EFFECT_YET: &[&str] = &[
    "changelog_after_upgrade",
    "completion.delay",
    "completion.favicons",
    "completion.marks_order",
    "completion.shrink",
    "completion.timestamp_format",
    "content.cache.size",
    "content.call_mute_keys",
    "content.call_sites",
    "content.canvas_reading",
    "content.cookies.accept",
    "content.cookies.store",
    "content.desktop_capture",
    "content.dns_prefetch",
    "content.headers.accept_language",
    "content.headers.custom",
    "content.headers.do_not_track",
    "content.headers.referer",
    "content.headers.user_agent",
    "content.images",
    "content.javascript.can_close_tabs",
    "content.javascript.clipboard",
    "content.javascript.log_message.levels",
    "content.local_content_can_access_file_urls",
    "content.media.blocked_codecs",
    "content.media.camera",
    "content.media.microphone",
    "content.media.speaker",
    "content.mouse_lock",
    "content.mute",
    "content.notifications.app_name",
    "content.notifications.presenter",
    "content.notifications.show_origin",
    "content.notifications.site_icon",
    "content.notifications.timeout",
    "content.notifications.urgency",
    "content.pdf_viewer",
    "content.prefers_reduced_motion",
    "content.proxy",
    "content.register_protocol_handler",
    "content.tls.certificate_errors",
    "content.unknown_url_scheme_policy",
    "content.user_stylesheets",
    "content.webgl",
    "content.webrtc_ip_handling_policy",
    "content.widevine",
    "content.widevine_update_interval",
    "crash_report.email",
    "downloads.location.picker",
    "downloads.location.remember",
    "downloads.location.suggestion",
    "downloads.open_dispatcher",
    "downloads.remove_finished",
    "editor.command",
    "editor.file_urls",
    "editor.remove_file",
    "editor.vim",
    "extensions.auto_update",
    "fileselect.folder.command",
    "fileselect.handler",
    "fileselect.multiple_files.command",
    "fileselect.picker",
    "fileselect.single_file.command",
    "fonts.debug_console",
    "fonts.downloads",
    "fonts.prompts",
    "fonts.web.family.cursive",
    "fonts.web.family.fantasy",
    "fonts.web.family.fixed",
    "fonts.web.family.sans_serif",
    "fonts.web.family.serif",
    "fonts.web.family.standard",
    "fonts.web.size.default",
    "fonts.web.size.default_fixed",
    "fonts.web.size.minimum",
    "fonts.web.size.minimum_logical",
    "hints.selectors",
    "input.insert_mode.auto_load",
    "input.media_keys",
    "input.mouse.rocker_gestures",
    "input.spatial_navigation",
    "new_instance_open_target",
    "new_instance_open_target_window",
    "plugins.catalog",
    "plugins.check_interval",
    "prompt.width",
    "search.wrap_messages",
    "spellcheck.languages",
    "tabs.close_mouse_button",
    "tabs.close_mouse_button_on_bar",
    "tabs.focus_stack_size",
    "tabs.mousewheel_switching",
    "tabs.pinned.frozen",
    "tabs.pinned.shrink",
    "tabs.tabs_are_windows",
    "window.hide_decoration",
    "zoom.levels",
];

pub fn has_effect(name: &str) -> bool {
    !NO_EFFECT_YET.contains(&name)
}

pub fn all_settings() -> &'static [SettingMeta] {
    SETTINGS.get_or_init(build_settings).as_slice()
}

/// Looks up metadata for a setting by exact dotted name.
pub fn setting_meta(name: &str) -> Option<&'static SettingMeta> {
    let index = SETTING_INDEX.get_or_init(|| {
        all_settings()
            .iter()
            .enumerate()
            .map(|(idx, meta)| (meta.name, idx))
            .collect()
    });
    index.get(name).map(|&idx| &all_settings()[idx])
}

/// Iterates over all known setting names.
pub fn setting_names() -> impl Iterator<Item = &'static str> {
    all_settings().iter().map(|meta| meta.name)
}

/// Returns a map populated with default values for every known setting.
pub fn default_values() -> BTreeMap<String, SettingValue> {
    all_settings()
        .iter()
        .map(|meta| (meta.name.to_owned(), meta.default.clone()))
        .collect()
}

/// Parses hex colors, named colors (`white`, `black`, `transparent`), or `rgb(...)` / `rgba(...)` into `0xRRGGBBAA`.
pub fn parse_color(input: &str) -> Option<u32> {
    if let Some(color) = parse_hex_color(input) {
        return Some(color);
    }
    let text = input.trim().to_ascii_lowercase();
    if let Some(inner) = text.strip_prefix("rgb(").and_then(|rest| rest.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return None;
        }
        let r = parts[0].parse::<u8>().ok()? as u32;
        let g = parts[1].parse::<u8>().ok()? as u32;
        let b = parts[2].parse::<u8>().ok()? as u32;
        return Some((r << 24) | (g << 16) | (b << 8) | 0xff);
    }
    if let Some(inner) = text.strip_prefix("rgba(").and_then(|rest| rest.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 4 {
            return None;
        }
        let r = parts[0].parse::<u8>().ok()? as u32;
        let g = parts[1].parse::<u8>().ok()? as u32;
        let b = parts[2].parse::<u8>().ok()? as u32;
        let alpha_part = parts[3];
        let a = if alpha_part.contains('.') {
            let f = alpha_part.parse::<f64>().ok()?;
            if !(0.0..=1.0).contains(&f) {
                return None;
            }
            (f * 255.0).round() as u32
        } else {
            alpha_part.parse::<u8>().ok()? as u32
        };
        return Some((r << 24) | (g << 16) | (b << 8) | a);
    }
    None
}

fn validate_hints_chars(chars: &str) -> anyhow::Result<()> {
    let unique: BTreeSet<char> = chars.chars().collect();
    ensure!(
        unique.len() >= 2,
        "setting 'hints.chars' requires at least 2 distinct characters"
    );
    Ok(())
}

/// Validates and coerces a `SettingValue` against the schema for `name`.
pub fn validate_and_coerce(name: &str, value: SettingValue) -> anyhow::Result<SettingValue> {
    let Some(meta) = setting_meta(name) else {
        bail!("unknown setting '{name}'");
    };

    match meta.setting_type {
        SettingType::Bool => match value {
            SettingValue::Bool(b) => Ok(SettingValue::Bool(b)),
            SettingValue::String(ref text) => match text.trim().to_ascii_lowercase().as_str() {
                "true" => Ok(SettingValue::Bool(true)),
                "false" => Ok(SettingValue::Bool(false)),
                _ => bail!("setting '{name}' expects a boolean, got '{text}'"),
            },
            other => bail!("setting '{name}' expects a boolean, got {}", other.to_display_string()),
        },
        SettingType::Int => match value {
            SettingValue::Int(n) => {
                if let Some(min) = meta.min_int {
                    ensure!(n >= min, "setting '{name}' must be >= {min}, got {n}");
                }
                if let Some(max) = meta.max_int {
                    ensure!(n <= max, "setting '{name}' must be <= {max}, got {n}");
                }
                Ok(SettingValue::Int(n))
            }
            other => bail!("setting '{name}' expects an integer, got {}", other.to_display_string()),
        },
        SettingType::Float => match value {
            SettingValue::Float(f) => Ok(SettingValue::Float(f)),
            SettingValue::Int(n) => Ok(SettingValue::Float(n as f64)),
            other => bail!("setting '{name}' expects a float, got {}", other.to_display_string()),
        },
        SettingType::String => {
            let text = match value {
                SettingValue::String(text) => text,
                SettingValue::Int(n) if name == "zoom.default" => format!("{n}%"),
                SettingValue::StringList(items) if name == "fonts.default_family" => items.join(", "),
                other => bail!("setting '{name}' expects a string, got {}", other.to_display_string()),
            };
            if name == "hints.chars" {
                validate_hints_chars(&text)?;
            }
            Ok(SettingValue::String(text))
        }
        SettingType::Color => match value {
            SettingValue::String(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Ok(SettingValue::String(String::new()));
                }
                if parse_color(trimmed).is_none() {
                    bail!("setting '{name}' expects a valid color, got '{trimmed}'");
                }
                Ok(SettingValue::String(trimmed.to_owned()))
            }
            other => bail!(
                "setting '{name}' expects a color string, got {}",
                other.to_display_string()
            ),
        },
        SettingType::TriState => match value {
            SettingValue::Bool(true) => Ok(SettingValue::String("true".to_owned())),
            SettingValue::Bool(false) => Ok(SettingValue::String("false".to_owned())),
            SettingValue::String(text) => {
                let normalized = text.trim().to_ascii_lowercase();
                match normalized.as_str() {
                    "ask" | "true" | "false" => Ok(SettingValue::String(normalized)),
                    _ => bail!("setting '{name}' expects one of [ask, true, false], got '{text}'"),
                }
            }
            other => bail!(
                "setting '{name}' expects one of [ask, true, false], got {}",
                other.to_display_string()
            ),
        },
        SettingType::Enum(allowed) => match value {
            SettingValue::Bool(b) => {
                let normalized = if b { "true" } else { "false" };
                if allowed.contains(&normalized) {
                    Ok(SettingValue::String(normalized.to_owned()))
                } else {
                    bail!("setting '{name}' expects one of [{}], got {b}", allowed.join(", "));
                }
            }
            SettingValue::String(text) => {
                let normalized = text.trim().to_ascii_lowercase();
                if allowed.contains(&normalized.as_str()) {
                    Ok(SettingValue::String(normalized))
                } else {
                    bail!("setting '{name}' expects one of [{}], got '{text}'", allowed.join(", "));
                }
            }
            other => bail!(
                "setting '{name}' expects one of [{}], got {}",
                allowed.join(", "),
                other.to_display_string()
            ),
        },
        SettingType::StringList => match value {
            SettingValue::StringList(items) => Ok(SettingValue::StringList(items)),
            other => bail!(
                "setting '{name}' expects a list of strings, got {}",
                other.to_display_string()
            ),
        },
        SettingType::EnumList(allowed) => match value {
            SettingValue::StringList(items) => {
                let mut normalized = Vec::with_capacity(items.len());
                for item in items {
                    let lower = item.trim().to_ascii_lowercase();
                    if !allowed.contains(&lower.as_str()) {
                        bail!("setting '{name}' item '{item}' must be one of [{}]", allowed.join(", "));
                    }
                    normalized.push(lower);
                }
                Ok(SettingValue::StringList(normalized))
            }
            other => bail!(
                "setting '{name}' expects a list from [{}], got {}",
                allowed.join(", "),
                other.to_display_string()
            ),
        },
        SettingType::StringMap => match value {
            SettingValue::StringMap(entries) => Ok(SettingValue::StringMap(entries)),
            other => bail!("setting '{name}' expects a dict, got {}", other.to_display_string()),
        },
    }
}

fn strip_matching_quotes(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

fn parse_bool_text(name: &str, text: &str) -> anyhow::Result<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        other => bail!("setting '{name}' expects a boolean, got '{other}'"),
    }
}

fn parse_list_text(text: &str) -> anyhow::Result<Vec<String>> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "[]" {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('[') {
        let items: Vec<String> = serde_json::from_str(trimmed).context("failed to parse JSON list")?;
        return Ok(items);
    }
    Ok(trimmed
        .split(',')
        .map(strip_matching_quotes)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect())
}

fn parse_map_text(text: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Ok(BTreeMap::new());
    }
    if trimmed.starts_with('{') {
        let map: BTreeMap<String, String> = serde_json::from_str(trimmed).context("failed to parse JSON dict")?;
        return Ok(map);
    }
    let mut map = BTreeMap::new();
    for pair in trimmed.split(',') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let Some((key, value)) = pair.split_once('=') else {
            bail!("expected key=value pair in dict, got '{pair}'");
        };
        map.insert(
            strip_matching_quotes(key).to_owned(),
            strip_matching_quotes(value).to_owned(),
        );
    }
    Ok(map)
}

/// Parses user-entered `:set` text according to the schema type of `name`.
pub fn parse_setting_value(name: &str, text: &str) -> anyhow::Result<SettingValue> {
    let Some(meta) = setting_meta(name) else {
        bail!("unknown setting '{name}'");
    };
    let raw = match meta.setting_type {
        SettingType::Bool => SettingValue::Bool(parse_bool_text(name, text)?),
        SettingType::Int => {
            let trimmed = strip_matching_quotes(text);
            let digits = trimmed.strip_suffix("px").unwrap_or(trimmed).trim();
            let parsed = digits
                .parse::<i64>()
                .with_context(|| format!("setting '{name}' expects an integer, got '{text}'"))?;
            SettingValue::Int(parsed)
        }
        SettingType::Float => {
            let trimmed = strip_matching_quotes(text);
            let parsed = trimmed
                .parse::<f64>()
                .with_context(|| format!("setting '{name}' expects a float, got '{text}'"))?;
            SettingValue::Float(parsed)
        }
        SettingType::String | SettingType::Color => SettingValue::String(strip_matching_quotes(text).to_owned()),
        SettingType::TriState => {
            let unquoted = strip_matching_quotes(text);
            let lower = unquoted.trim().to_ascii_lowercase();
            let value = match lower.as_str() {
                "ask" => "ask",
                "true" | "1" | "yes" | "on" => "true",
                "false" | "0" | "no" | "off" => "false",
                _ => bail!("setting '{name}' expects one of [ask, true, false], got '{text}'"),
            };
            SettingValue::String(value.to_owned())
        }
        SettingType::Enum(_) => SettingValue::String(strip_matching_quotes(text).to_owned()),
        SettingType::StringList | SettingType::EnumList(_) => SettingValue::StringList(parse_list_text(text)?),
        SettingType::StringMap => SettingValue::StringMap(parse_map_text(text)?),
    };
    validate_and_coerce(name, raw)
}

/// Generates EmmyLua / LuaLS `---@meta` type definitions for `--lua-types`.
pub fn lua_types_definitions() -> String {
    let mut out = String::new();
    out.push_str("---@meta\n");
    out.push_str("-- Generated by Fret (--lua-types).\n\n");
    out.push_str("---@class FretConfig\n");
    out.push_str("c = {}\n\n");

    for meta in all_settings() {
        let lua_type = match meta.setting_type {
            SettingType::Bool => "boolean".to_owned(),
            SettingType::Int => "integer".to_owned(),
            SettingType::Float => "number".to_owned(),
            SettingType::String | SettingType::Color => "string".to_owned(),
            SettingType::TriState => "'ask'|'true'|'false'".to_owned(),
            SettingType::Enum(values) => values.iter().map(|v| format!("'{v}'")).collect::<Vec<_>>().join("|"),
            SettingType::StringList => "string[]".to_owned(),
            SettingType::EnumList(values) => {
                let union = values.iter().map(|v| format!("'{v}'")).collect::<Vec<_>>().join("|");
                format!("({union})[]")
            }
            SettingType::StringMap => "table<string, string>".to_owned(),
        };
        let _ = writeln!(out, "--- {}", meta.description);
        let _ = writeln!(out, "---@type {lua_type}");
        let _ = writeln!(out, "c[\"{}\"] = nil", meta.name);
    }

    out.push_str(
        "\n---@class FretRuntime\n\
         ---@field on fun(event: string, fn: fun(...))\n\
         ---@field bind fun(mode: string, keys: string, command: string|fun(), opts?: table)\n\
         ---@field unbind fun(mode: string, keys: string)\n\
         ---@field cmd fun(name: string, fn: fun(...), desc?: string)\n\
         ---@field run fun(command: string)\n\
         ---@field open fun(url: string, target?: string)\n\
         ---@field notify fun(text: string, level?: 'info'|'warning'|'error')\n\
         ---@field theme fun(name: string, spec: table)\n\
         rt = {}\n",
    );
    out
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod schema_tests;
