/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for Fret-compatible command line parsing (`--basedir`, `--paths`, `--target`, `--lua-types`,
//! `:command` arguments, URLs, Hub passthrough, and unknown options).

use std::path::PathBuf;

use super::*;
use crate::contract::OpenTarget;

fn parse(args: &[&str]) -> CliOptions {
    CliOptions::parse_args(args.iter().copied()).unwrap()
}

#[test]
fn no_arguments_yield_defaults() {
    let options = parse(&[]);
    assert_eq!(options.basedir, None);
    assert!(!options.show_paths);
    assert!(!options.show_lua_types);
    assert_eq!(options.target, None);
    assert!(options.commands.is_empty());
    assert!(options.urls.is_empty());
    assert!(options.extra_hub_args.is_empty());
}

#[test]
fn basedir_accepts_separate_and_inline_values() {
    assert_eq!(parse(&["--basedir", "/srv/a"]).basedir, Some(PathBuf::from("/srv/a")));
    assert_eq!(parse(&["--basedir=/srv/b"]).basedir, Some(PathBuf::from("/srv/b")));
    // A later flag wins over an earlier one.
    assert_eq!(
        parse(&["--basedir=/x", "--basedir", "/y"]).basedir,
        Some(PathBuf::from("/y"))
    );
}

#[test]
fn basedir_without_value_is_an_error() {
    assert!(CliOptions::parse_args(["--basedir"]).is_err());
}

#[test]
fn basedir_puts_config_and_data_under_the_directory() {
    let options = parse(&["--basedir", "/srv/profile"]);
    let paths = options.config_paths();
    assert_eq!(paths.config_dir, PathBuf::from("/srv/profile/config"));
    assert_eq!(paths.data_dir, PathBuf::from("/srv/profile/data"));
}

#[test]
fn paths_and_lua_types_flags_are_recorded() {
    assert!(parse(&["--paths"]).show_paths);
    assert!(parse(&["--lua-types"]).show_lua_types);
    let both = parse(&["--paths", "--lua-types"]);
    assert!(both.show_paths && both.show_lua_types);
}

#[test]
fn target_accepts_every_fret_value() {
    assert_eq!(parse(&["--target", "tab"]).target, Some(OpenTarget::Tab));
    assert_eq!(parse(&["--target", "tab-bg"]).target, Some(OpenTarget::TabBg));
    assert_eq!(parse(&["--target", "window"]).target, Some(OpenTarget::Window));
    assert_eq!(parse(&["--target", "current"]).target, Some(OpenTarget::Current));
    assert_eq!(parse(&["--target=window"]).target, Some(OpenTarget::Window));
}

#[test]
fn target_is_case_insensitive() {
    assert_eq!(parse(&["--target", "TAB-BG"]).target, Some(OpenTarget::TabBg));
}

#[test]
fn target_rejects_unknown_and_missing_values() {
    assert!(CliOptions::parse_args(["--target", "mars"]).is_err());
    assert!(CliOptions::parse_args(["--target="]).is_err());
    assert!(CliOptions::parse_args(["--target"]).is_err());
}

#[test]
fn app_flag_accepts_inline_and_separate_urls() {
    assert_eq!(
        parse(&["--app=https://chatgpt.com/"]).app_url.as_deref(),
        Some("https://chatgpt.com/")
    );
    assert_eq!(
        parse(&["--app", "https://mail.proton.me/"]).app_url.as_deref(),
        Some("https://mail.proton.me/")
    );
    assert!(CliOptions::parse_args(["--app="]).is_err());
    assert!(CliOptions::parse_args(["--app"]).is_err());
}

#[test]
fn colon_arguments_become_commands_in_order() {
    let options = parse(&[":open https://a.test", ":set tabs.width 300"]);
    assert_eq!(
        options.commands,
        vec!["open https://a.test".to_owned(), "set tabs.width 300".to_owned()]
    );
    assert!(options.urls.is_empty());
}

#[test]
fn bare_colon_is_an_error() {
    assert!(CliOptions::parse_args([":"]).is_err());
}

#[test]
fn positional_arguments_become_urls_in_order() {
    let options = parse(&["https://a.test", "notes.html", "example.org"]);
    assert_eq!(options.urls, vec!["https://a.test", "notes.html", "example.org"]);
}

#[test]
fn urls_commands_and_flags_can_be_mixed() {
    let options = parse(&["--target", "tab-bg", "https://a.test", ":reload", "--paths", "b.test"]);
    assert_eq!(options.target, Some(OpenTarget::TabBg));
    assert_eq!(options.urls, vec!["https://a.test", "b.test"]);
    assert_eq!(options.commands, vec!["reload"]);
    assert!(options.show_paths);
}

#[test]
fn unknown_options_are_rejected() {
    assert!(CliOptions::parse_args(["--unknown"]).is_err());
    assert!(CliOptions::parse_args(["--paths", "--nope"]).is_err());
}

#[test]
fn single_dash_options_are_rejected() {
    assert!(CliOptions::parse_args(["-x"]).is_err());
}

#[test]
fn empty_inline_values_are_rejected() {
    assert!(CliOptions::parse_args(["--basedir="]).is_err());
    assert!(CliOptions::parse_args(["--hub="]).is_err());
    assert!(CliOptions::parse_args(["--profile="]).is_err());
}

#[test]
fn ladybird_options_pass_through_to_the_hub() {
    let options = parse(&[
        "--new-window",
        "--private",
        "--profile",
        "work",
        "--disable-features=gpu_painting",
        "-C",
        "/c.pem",
        "-n",
        "--devtools=6000",
        "https://a.test",
    ]);
    assert_eq!(
        options.extra_hub_args,
        vec![
            "--new-window",
            "--private",
            "--profile=work",
            "--disable-features=gpu_painting",
            "--certificate=/c.pem",
            "--new-window",
            "--devtools=6000",
        ]
    );
    assert!(options.is_private);
    assert!(options.has_profile_option);
    assert_eq!(options.urls, vec!["https://a.test"]);
    assert!(!parse(&["--temporary-profile"]).is_private);
    assert!(parse(&["--temporary-profile"]).has_profile_option);
    assert!(CliOptions::parse_args(["--profile-path"]).is_err());
    assert!(CliOptions::parse_args(["--new-window=yes"]).is_err());
    assert!(CliOptions::parse_args(["--ui-pid", "1"]).is_err());
}

#[test]
fn whitespace_only_command_is_an_error_and_commands_are_trimmed() {
    assert!(CliOptions::parse_args([":   "]).is_err());
    assert_eq!(parse(&[":  reload  "]).commands, vec!["reload"]);
}

#[test]
fn hub_option_requires_a_value() {
    assert_eq!(parse(&["--hub", "/opt/hub"]).hub_path, Some(PathBuf::from("/opt/hub")));
    assert_eq!(parse(&["--hub=/opt/hub2"]).hub_path, Some(PathBuf::from("/opt/hub2")));
    assert!(CliOptions::parse_args(["--hub"]).is_err());
}

#[test]
fn cpu_frames_help_and_version_are_recorded() {
    assert!(parse(&["--cpu-frames"]).uses_cpu_frames);
    assert!(parse(&["--help"]).show_help);
    assert!(parse(&["-h"]).show_help);
    assert!(parse(&["--version"]).show_version);
    assert!(CliOptions::parse_args(["--profile"]).is_err());
}

#[test]
fn arguments_after_double_dash_pass_through_to_the_hub() {
    let options = parse(&["https://a.test", "--", "--unknown", ":cmd", "url"]);
    assert_eq!(options.urls, vec!["https://a.test"]);
    assert!(options.commands.is_empty());
    assert_eq!(options.extra_hub_args, vec!["--unknown", ":cmd", "url"]);
}

#[test]
fn without_basedir_config_paths_end_in_fret() {
    let paths = parse(&[]).config_paths();
    assert!(paths.config_dir.ends_with("fret"));
    assert!(paths.data_dir.ends_with("fret"));
}

#[test]
fn hub_candidates_check_exe_relative_build_path_and_standard_locations() {
    let candidates = hub_candidates(
        Some(std::path::Path::new("/home/u/.local/bin")),
        Some(std::path::Path::new("/src/Build/release")),
        Some(std::ffi::OsStr::new("/opt/bin")),
        Some(std::path::Path::new("/home/u")),
    );
    assert_eq!(candidates[0], PathBuf::from("/home/u/.local/libexec/ladybird-hub"));
    assert_eq!(candidates[1], PathBuf::from("/home/u/.local/bin/ladybird-hub"));
    assert_eq!(candidates[2], PathBuf::from("/src/Build/release/libexec/ladybird-hub"));
    assert_eq!(candidates[3], PathBuf::from("/opt/bin/ladybird-hub"));
    assert!(candidates.contains(&PathBuf::from("/usr/libexec/ladybird-hub")));
}

#[test]
fn format_ladybird_help_strips_banner_ansi_and_internal_ui_flags() {
    let raw = "\
Usage:
\t\x1b[1m/path/ladybird-hub\x1b[0m [url...]

Description:
The Ladybird web browser :^)

Options:
\t\x1b[1m--help\x1b[0m\tDisplay help message and exit
\t\x1b[1m--version\x1b[0m\tPrint version
\t\x1b[1m--private\x1b[0m\tMake the window private
\t\x1b[1m--ui-pid\x1b[0m pid\tInternal PID

Arguments:
\turl\tURLs to open
";
    let formatted = format_ladybird_help(raw);
    assert!(formatted.starts_with("Ladybird options"));
    assert!(formatted.contains("--private"));
    assert!(formatted.contains("Make the window private"));
    assert!(!formatted.contains("The Ladybird web browser"));
    assert!(!formatted.contains("--help"));
    assert!(!formatted.contains("--version"));
    assert!(!formatted.contains("--ui-pid"));
    assert!(!formatted.contains("\x1b["));
}
