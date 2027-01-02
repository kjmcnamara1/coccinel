/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Command-line argument parsing for the Fret GPUI browser.

use std::path::PathBuf;

use anyhow::{Context as _, bail, ensure};

use crate::contract::OpenTarget;

use super::toml_io::ConfigPaths;

pub const USAGE: &str = "\
Usage: fret [options] [:command ...] [url ...]

Fret options:
  --basedir DIR        Keep the config in DIR/config, the data in DIR/data and the profile in DIR/profile
  --hub PATH           The ladybird-hub to run (default: $FRET_HUB, or auto-detected)
  --target WHERE       Where URLs open: tab, tab-bg, window, current or private
  --app URL            Open URL in a standalone app-mode window without browser chrome
  --cpu-frames         Show frames the engine painted on the CPU
  --paths              Print the config and data directories, then exit
  --lua-types          Print the Lua API type definitions, then exit
  -h, --help           Show this help message and exit
  --version            Print the version, then exit
  :command             Run a command after startup
  --                   Pass the rest to the Hub unchanged

Without a profile option, the browser uses the profile in the data directory (or DIR/profile with --basedir).

";

/// Fallback Ladybird options list printed by `fret --help` when `ladybird-hub` is unavailable.
pub const LADYBIRD_HELP_FALLBACK: &str = "\
Ladybird options (passed through to ladybird-hub):
  --headless[=mode]                        Run without a window (screenshot, layout-tree, text, manual, terminal)
  --screenshot-delay seconds               Seconds to wait before taking a screenshot
  --screenshot-path path                   Save screenshots to path
  --window-width pixels                    Viewport width in pixels (headless)
  --window-height pixels                   Viewport height in pixels (headless)
  --device-pixel-ratio ratio               Device pixel ratio (headless terminal)
  --hide-status-line                       Hide the status line (headless terminal)
  -C, --certificate certificate            Path to a certificate file
  -n, --new-window                         Force opening in a new window
  --private                                Open a private window
  --replace-unresponsive-browser-from-before unix-ms  Replace an unresponsive browser started before unix-ms
  --stats-log-dir path                     Directory for process statistics (JSON lines)
  --profile name                           Select or create a named profile
  --profile-path path                      Use a self-contained profile at an absolute path
  --temporary-profile                      Use a temporary profile removed on clean shutdown
  --allow-popups                           Disable popup blocking by default
  --disable-scripting                      Disable scripting by default
  --disable-sql-database                   Disable SQL database
  --tuple-file-origins                     Treat file:// URLs as having tuple origins
  --debug-process process-name             Wait for a debugger to attach to process-name
  --profile-process process-name           Profile process-name
  --profile-tool tool                      Profiler to use: callgrind (default) or cpu
  --profile-output path                    Write CPU profiler output to path
  --test-mode                              Enable test mode
  --log-all-js-exceptions                  Log all JavaScript exceptions
  --disable-http-memory-cache              Disable HTTP memory cache
  --disable-http-disk-cache                Disable HTTP disk cache
  --max-site-request-servers count         Max RequestServers per session (0 to share one)
  --web-content-memory-limit MiB           WebContent memory limit in MiB (0 for no limit)
  --disable-content-blocker                Disable content blocker
  --disable-sandbox                        Disable helper process sandboxing
  --disable-zygote                         Start every renderer from its executable
  --force-video-decoder-server             Decode software-only video in VideoDecoderServer
  --content-blocker-list path              Path to a content blocker list (repeatable)
  --load-extension path                    Load an unpacked extension or XPI (repeatable)
  --forget-extension id                    Forget the internal UUID and directory of extension id
  --enable-autoplay                        Enable multimedia autoplay
  --expose-experimental-interfaces         Expose experimental IDL interfaces
  --expose-internals-object                Expose internals object
  --force-cpu-painting                     Force CPU painting
  --disable-features feature,...           Turn off platform features
  --force-enable-features feature,...      Turn on platform features despite the blocklist
  --force-fontconfig                       Force using fontconfig for font loading
  -g, --collect-garbage-on-every-allocation  Collect garbage after every JS allocation
  --disable-scrollbar-painting             Do not paint viewport scrollbars
  --dns-server host|address                Set the DNS server address
  --dns-port port                          Set the DNS server port (default: 53, or 853 with --dot)
  --dot                                    Use DNS over TLS
  --dnssec                                 Validate DNSSEC locally
  --default-time-zone time-zone-id         Default time zone
  --resource-map path                      Path to JSON file mapping URLs to local files
  --devtools[=port]                        Enable the Firefox DevTools server
  --user-agent-preset name                 Use a User-Agent preset
";

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Reformats `ladybird-hub --help` output to omit its redundant usage banner, ANSI codes, and internal IPC flags.
pub fn format_ladybird_help(hub_output: &str) -> String {
    let cleaned = strip_ansi(hub_output);
    if let Some((_, rest)) = cleaned.split_once("\nOptions:\n") {
        let options = rest.split_once("\nArguments:\n").map_or(rest, |(opts, _)| opts);
        let mut out = String::from("Ladybird options (passed through to ladybird-hub):\n");
        let mut rows = Vec::new();
        for line in options.lines() {
            let trimmed = line.trim_end();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(body) = trimmed.strip_prefix('\t') {
                if let Some((flag, desc)) = body.split_once('\t') {
                    let flag = flag.trim();
                    let desc = desc.trim();
                    // Omit duplicates already in Fret options and internal IPC handshake flags.
                    if flag == "--help"
                        || flag == "--version"
                        || flag.starts_with("--ui-info")
                        || flag.starts_with("--ui-mach-server")
                        || flag.starts_with("--ui-pid")
                    {
                        continue;
                    }
                    rows.push((flag.to_owned(), desc.to_owned()));
                } else {
                    rows.push((body.trim().to_owned(), String::new()));
                }
            } else {
                rows.push((trimmed.to_owned(), String::new()));
            }
        }
        let width = rows.iter().map(|(flag, _)| flag.len()).max().unwrap_or(0).min(42);
        for (flag, desc) in rows {
            if desc.is_empty() {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("  {flag}\n"));
            } else {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("  {flag:<width$}  {desc}\n"));
            }
        }
        out
    } else {
        cleaned
    }
}

fn hub_candidates(
    exe_dir: Option<&std::path::Path>,
    fret_build: Option<&std::path::Path>,
    path_var: Option<&std::ffi::OsStr>,
    home: Option<&std::path::Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = exe_dir {
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("libexec").join("ladybird-hub"));
        }
        candidates.push(dir.join("ladybird-hub"));
    }
    if let Some(build) = fret_build {
        candidates.push(build.join("libexec").join("ladybird-hub"));
    }
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(path_var) {
            candidates.push(dir.join("ladybird-hub"));
        }
    }
    if let Some(home) = home {
        candidates.push(home.join(".local/libexec/ladybird-hub"));
    }
    candidates.push(PathBuf::from("/usr/local/libexec/ladybird-hub"));
    candidates.push(PathBuf::from("/usr/libexec/ladybird-hub"));
    candidates
}

fn discover_hub_path() -> Option<PathBuf> {
    let exe_path = std::env::current_exe().ok();
    let exe_dir = exe_path.as_deref().and_then(|p| p.parent());
    let fret_build = std::env::var_os("FRET_BUILD").map(PathBuf::from);
    let path_var = std::env::var_os("PATH");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    hub_candidates(exe_dir, fret_build.as_deref(), path_var.as_deref(), home.as_deref())
        .into_iter()
        .find(|candidate| candidate.is_file())
}

/// Options of the Ladybird browser that take a value, which the Hub parses (see `ladybird-hub --help`).
const LADYBIRD_VALUE_OPTIONS: &[&str] = &[
    "screenshot-delay",
    "screenshot-path",
    "window-width",
    "window-height",
    "device-pixel-ratio",
    "certificate",
    "replace-unresponsive-browser-from-before",
    "stats-log-dir",
    "profile",
    "profile-path",
    "debug-process",
    "profile-process",
    "profile-tool",
    "profile-output",
    "max-site-request-servers",
    "web-content-memory-limit",
    "content-blocker-list",
    "load-extension",
    "forget-extension",
    "disable-features",
    "force-enable-features",
    "dns-server",
    "dns-port",
    "default-time-zone",
    "resource-map",
    "user-agent-preset",
];

/// Options of the Ladybird browser that take no value, or only one joined with `=`.
const LADYBIRD_FLAG_OPTIONS: &[&str] = &[
    "headless",
    "hide-status-line",
    "new-window",
    "private",
    "temporary-profile",
    "allow-popups",
    "disable-scripting",
    "disable-sql-database",
    "tuple-file-origins",
    "test-mode",
    "log-all-js-exceptions",
    "disable-http-memory-cache",
    "disable-http-disk-cache",
    "disable-content-blocker",
    "disable-sandbox",
    "disable-zygote",
    "force-video-decoder-server",
    "enable-autoplay",
    "expose-experimental-interfaces",
    "expose-internals-object",
    "force-cpu-painting",
    "force-fontconfig",
    "collect-garbage-on-every-allocation",
    "disable-scrollbar-painting",
    "dot",
    "dnssec",
    "devtools",
];

/// Flags of the Ladybird browser that may carry a value after `=`.
const LADYBIRD_OPTIONAL_VALUE_OPTIONS: &[&str] = &["headless", "devtools"];

/// Parsed CLI options supporting Fret flags, `:command` invocations, URLs, and Hub passthrough args.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliOptions {
    pub basedir: Option<PathBuf>,
    pub show_paths: bool,
    pub show_lua_types: bool,
    pub show_help: bool,
    pub show_version: bool,
    pub hub_path: Option<PathBuf>,
    /// Set when a Ladybird option chooses the profile, so the UI does not choose one.
    pub has_profile_option: bool,
    /// `--private`, which Ladybird only takes with `--new-window`.
    pub is_private: bool,
    pub uses_cpu_frames: bool,
    pub app_url: Option<String>,
    pub target: Option<OpenTarget>,
    pub commands: Vec<String>,
    pub urls: Vec<String>,
    pub extra_hub_args: Vec<String>,
}

fn parse_target(value: &str) -> anyhow::Result<OpenTarget> {
    match value.trim().to_ascii_lowercase().as_str() {
        "tab" => Ok(OpenTarget::Tab),
        "tab-bg" => Ok(OpenTarget::TabBg),
        "window" => Ok(OpenTarget::Window),
        "current" => Ok(OpenTarget::Current),
        "private" | "private-window" => Ok(OpenTarget::Private),
        other => bail!("invalid --target '{other}' (expected tab, tab-bg, window, or current)"),
    }
}

impl CliOptions {
    /// Parses CLI arguments from the process environment (falling back to `FRET_HUB`, then auto-detection).
    pub fn from_env() -> anyhow::Result<Self> {
        let mut options = Self::parse_args(std::env::args().skip(1))?;
        if options.hub_path.is_none() {
            options.hub_path = std::env::var_os("FRET_HUB").map(PathBuf::from).or_else(discover_hub_path);
        }
        Ok(options)
    }

    /// Parses an arbitrary sequence of CLI arguments (excluding argv[0]).
    pub fn parse_args<I, S>(args: I) -> anyhow::Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut options = Self::default();
        let mut iter = args.into_iter().map(Into::into);
        let mut past_separator = false;

        while let Some(arg) = iter.next() {
            if past_separator {
                options.extra_hub_args.push(arg);
                continue;
            }
            if arg == "--" {
                past_separator = true;
                continue;
            }

            if let Some(value) = arg.strip_prefix("--basedir=") {
                ensure!(!value.is_empty(), "--basedir needs a directory");
                options.basedir = Some(PathBuf::from(value));
                continue;
            }
            if let Some(value) = arg.strip_prefix("--hub=") {
                ensure!(!value.is_empty(), "--hub needs a path");
                options.hub_path = Some(PathBuf::from(value));
                continue;
            }
            if let Some(value) = arg.strip_prefix("--target=") {
                options.target = Some(parse_target(value)?);
                continue;
            }
            if let Some(value) = arg.strip_prefix("--app=") {
                ensure!(!value.is_empty(), "--app needs a URL");
                options.app_url = Some(value.to_owned());
                continue;
            }

            match arg.as_str() {
                "--basedir" => {
                    let dir = iter.next().context("--basedir needs a directory")?;
                    options.basedir = Some(PathBuf::from(dir));
                }
                "--paths" => options.show_paths = true,
                "--lua-types" => options.show_lua_types = true,
                "--hub" => {
                    let path = iter.next().context("--hub needs a path")?;
                    options.hub_path = Some(PathBuf::from(path));
                }
                "--cpu-frames" => options.uses_cpu_frames = true,
                "-h" | "--help" => options.show_help = true,
                "--version" => options.show_version = true,
                "-n" => options.push_ladybird_option("new-window", None),
                "-g" => options.push_ladybird_option("collect-garbage-on-every-allocation", None),
                "-C" => {
                    let value = iter.next().context("-C needs a certificate")?;
                    options.push_ladybird_option("certificate", Some(value));
                }
                "--target" => {
                    let where_at = iter.next().context("--target needs a value")?;
                    options.target = Some(parse_target(&where_at)?);
                }
                "--app" => {
                    let url = iter.next().context("--app needs a URL")?;
                    ensure!(!url.is_empty(), "--app needs a URL");
                    options.app_url = Some(url);
                }
                _ if arg.starts_with("--") => {
                    let (name, value) = match arg[2..].split_once('=') {
                        Some((name, value)) => (name, Some(value.to_owned())),
                        None => (&arg[2..], None),
                    };
                    if LADYBIRD_VALUE_OPTIONS.contains(&name) {
                        let value = match value {
                            Some(value) => value,
                            None => iter.next().with_context(|| format!("--{name} needs a value"))?,
                        };
                        ensure!(!value.is_empty(), "--{name} needs a value");
                        options.push_ladybird_option(name, Some(value));
                    } else if LADYBIRD_FLAG_OPTIONS.contains(&name) {
                        ensure!(
                            value.is_none() || LADYBIRD_OPTIONAL_VALUE_OPTIONS.contains(&name),
                            "--{name} takes no value"
                        );
                        options.push_ladybird_option(name, value);
                    } else {
                        bail!("unknown option {arg}");
                    }
                }
                _ if arg.starts_with('-') => bail!("unknown option {arg}"),
                _ if arg.starts_with(':') => {
                    let cmd = arg[1..].trim();
                    ensure!(!cmd.is_empty(), "empty command argument ':'");
                    options.commands.push(cmd.to_owned());
                }
                _ => options.urls.push(arg),
            }
        }

        Ok(options)
    }

    fn push_ladybird_option(&mut self, name: &str, value: Option<String>) {
        match name {
            "profile" | "profile-path" | "temporary-profile" => self.has_profile_option = true,
            "private" => self.is_private = true,
            _ => {}
        }
        self.extra_hub_args.push(match value {
            Some(value) => format!("--{name}={value}"),
            None => format!("--{name}"),
        });
    }

    /// Resolves configuration and data paths using `--basedir` when supplied.
    pub fn config_paths(&self) -> ConfigPaths {
        ConfigPaths::resolve(self.basedir.as_deref())
    }
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod cli_tests;
