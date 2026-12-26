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

/// Parsed CLI options supporting Riptide flags, `:command` invocations, URLs, and Hub passthrough args.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliOptions {
    pub basedir: Option<PathBuf>,
    pub show_paths: bool,
    pub show_lua_types: bool,
    pub hub_path: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub uses_cpu_frames: bool,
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
            if let Some(value) = arg.strip_prefix("--profile=") {
                ensure!(!value.is_empty(), "--profile needs a directory");
                options.profile = Some(PathBuf::from(value));
                continue;
            }
            if let Some(value) = arg.strip_prefix("--target=") {
                options.target = Some(parse_target(value)?);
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
                "--profile" => {
                    let dir = iter.next().context("--profile needs a directory")?;
                    options.profile = Some(PathBuf::from(dir));
                }
                "--cpu-frames" => options.uses_cpu_frames = true,
                "--target" => {
                    let where_at = iter.next().context("--target needs a value")?;
                    options.target = Some(parse_target(&where_at)?);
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

    /// Resolves configuration and data paths using `--basedir` when supplied.
    pub fn config_paths(&self) -> ConfigPaths {
        ConfigPaths::resolve(self.basedir.as_deref())
    }
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod cli_tests;
