/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Command-line argument parsing for the Coccinel GPUI browser.

use std::path::PathBuf;

use anyhow::{Context as _, bail, ensure};

use crate::contract::OpenTarget;

use super::toml_io::ConfigPaths;

pub const USAGE: &str = "\
Usage: coccinel_gpui [options] [:command ...] [url ...]

Coccinel options:
  --basedir DIR        Keep the config in DIR/config, the data in DIR/data and the profile in DIR/profile
  --hub PATH           The ladybird-hub to run (default: $COCCINEL_HUB)
  --target WHERE       Where URLs open: tab, tab-bg, window, current or private
  --app URL            Open URL in a standalone app-mode window without browser chrome
  --cpu-frames         Show frames the engine painted on the CPU
  --paths              Print the config and data directories, then exit
  --lua-types          Print the Lua API type definitions, then exit
  --version            Print the version, then exit
  :command             Run a command after startup
  --                   Pass the rest to the Hub unchanged

Without a profile option, the browser uses a temporary profile, or DIR/profile with --basedir.
Every Ladybird option below works too:

";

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

/// Parsed CLI options supporting Riptide flags, `:command` invocations, URLs, and Hub passthrough args.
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
    /// Parses CLI arguments from the process environment (falling back to `COCCINEL_HUB`).
    pub fn from_env() -> anyhow::Result<Self> {
        let mut options = Self::parse_args(std::env::args().skip(1))?;
        if options.hub_path.is_none() {
            options.hub_path = std::env::var_os("COCCINEL_HUB").map(PathBuf::from);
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
