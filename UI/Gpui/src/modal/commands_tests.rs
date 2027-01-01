/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Coverage of the Fret `:` command set: tokenizing, chaining, flags, counts, aliases, name resolution, and the
//! typed command each built-in parses into.

use std::collections::{BTreeMap, HashMap};

use crate::contract::{ResolvedTheme, SettingValue};

use super::*;

const URL: &str = "https://example.com/a/b?page=3";

#[derive(Default)]
struct MockConfig(HashMap<String, SettingValue>);

impl ConfigAccess for MockConfig {
    fn get(&self, name: &str) -> Option<SettingValue> {
        self.0.get(name).cloned()
    }

    fn get_for_url(&self, name: &str, _url: &str) -> Option<SettingValue> {
        self.get(name)
    }

    fn set(&mut self, name: &str, value: SettingValue, _pattern: Option<&str>) -> anyhow::Result<()> {
        self.0.insert(name.to_owned(), value);
        Ok(())
    }

    fn theme(&self) -> ResolvedTheme {
        ResolvedTheme::default()
    }
}

fn exact_config() -> MockConfig {
    let mut cfg = MockConfig::default();
    cfg.0
        .insert("completion.use_best_match".to_owned(), SettingValue::Bool(false));
    cfg
}

fn parse_all(input: &str, count: Option<u32>) -> Result<Vec<BrowserCommand>, CommandParseError> {
    CommandRegistry::new().parse(input, count, URL, &exact_config())
}

fn parse_with(input: &str, count: Option<u32>) -> BrowserCommand {
    let mut cmds = parse_all(input, count).unwrap_or_else(|err| panic!("{input:?} failed: {err}"));
    assert_eq!(cmds.len(), 1, "{input:?} produced {cmds:?}");
    cmds.remove(0)
}

fn parse_one(input: &str) -> BrowserCommand {
    parse_with(input, None)
}

fn invalid(input: &str) -> String {
    match parse_all(input, None) {
        Err(CommandParseError::InvalidArguments(msg)) => msg,
        other => panic!("{input:?} expected InvalidArguments, got {other:?}"),
    }
}

fn with_aliases(pairs: &[(&str, &str)]) -> MockConfig {
    let mut cfg = exact_config();
    let map: BTreeMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    cfg.0.insert("aliases".to_owned(), SettingValue::StringMap(map));
    cfg
}

// --- Tokenizer and chaining ---

#[test]
fn tokenize_splits_on_whitespace_and_collapses_runs() {
    assert_eq!(tokenize_command("  open   -t\tx  ").unwrap(), ["open", "-t", "x"]);
    assert!(tokenize_command("").unwrap().is_empty());
    assert!(tokenize_command("   ").unwrap().is_empty());
}

#[test]
fn tokenize_quotes_escapes_and_concatenation() {
    assert_eq!(tokenize_command(r#"set a "b c""#).unwrap(), ["set", "a", "b c"]);
    assert_eq!(
        tokenize_command("set a 'b \"c\" d'").unwrap(),
        ["set", "a", "b \"c\" d"]
    );
    assert_eq!(tokenize_command(r#"x "a\"b""#).unwrap(), ["x", "a\"b"]);
    assert_eq!(tokenize_command(r"x a\ b").unwrap(), ["x", "a b"]);
    assert_eq!(tokenize_command(r#"x pre"mid"'post'"#).unwrap(), ["x", "premidpost"]);
    assert_eq!(tokenize_command(r#"x """#).unwrap(), ["x", ""]);
}

#[test]
fn tokenize_unterminated_quotes_are_errors() {
    assert_eq!(tokenize_command("x 'abc"), Err(CommandParseError::UnterminatedQuote));
    assert_eq!(tokenize_command("x \"abc"), Err(CommandParseError::UnterminatedQuote));
}

#[test]
fn chain_splits_on_unquoted_double_semicolon_only() {
    assert_eq!(split_chained_commands("a ;; b;;c"), ["a", "b", "c"]);
    assert_eq!(split_chained_commands("a ; b"), ["a ; b"]);
    assert_eq!(split_chained_commands("open 'x;;y' ;; b"), ["open 'x;;y'", "b"]);
    assert_eq!(split_chained_commands(r"open x\;;y"), [r"open x\;;y"]);
    assert_eq!(split_chained_commands(" ;; ;; a ;; "), ["a"]);
    assert!(split_chained_commands("").is_empty());
}

#[test]
fn parse_runs_every_chained_command_in_order() {
    let cmds = parse_all("mode-enter caret ;; caret-toggle-selection --line", None).unwrap();
    assert_eq!(
        cmds,
        [
            BrowserCommand::ModeEnter {
                mode: Mode::Caret,
                line: false
            },
            BrowserCommand::CaretAction(CaretCommand::ToggleSelection { line: true }),
        ]
    );
}

#[test]
fn parse_chain_stops_at_first_error() {
    assert_eq!(
        parse_all("reload ;; bogus-command ;; stop", None),
        Err(CommandParseError::UnknownCommand("bogus-command".to_owned()))
    );
}

#[test]
fn parse_empty_and_whitespace_lines_are_errors() {
    for input in ["", "   ", ":", " : ", ";;", " ;; ;; "] {
        assert_eq!(parse_all(input, None), Err(CommandParseError::Empty), "{input:?}");
    }
}

#[test]
fn parse_accepts_leading_colon_on_line_and_segments() {
    assert_eq!(parse_one(":stop"), BrowserCommand::Stop);
    assert_eq!(parse_one("  :stop  "), BrowserCommand::Stop);
    assert_eq!(
        parse_all(":stop ;; :reload", None).unwrap(),
        [BrowserCommand::Stop, BrowserCommand::Reload { force: false }]
    );
}

#[test]
fn parse_error_messages_are_descriptive() {
    assert_eq!(CommandParseError::Empty.to_string(), "empty command");
    assert_eq!(
        CommandParseError::UnknownCommand("x".to_owned()).to_string(),
        "unknown command 'x'"
    );
    assert_eq!(
        CommandParseError::InvalidArguments("y".to_owned()).to_string(),
        "invalid arguments: y"
    );
    assert!(
        CommandParseError::AliasCycle("z".to_owned())
            .to_string()
            .contains("'z'")
    );
    assert!(
        CommandParseError::UnterminatedQuote
            .to_string()
            .contains("unterminated")
    );
}

// --- Flags ---

#[test]
fn flags_long_and_short_forms_are_equivalent() {
    for (short, long) in [
        ("-t", "--tab"),
        ("-b", "--bg"),
        ("-b", "--background"),
        ("-w", "--window"),
        ("-p", "--private"),
    ] {
        assert_eq!(
            parse_one(&format!("open {short} x")),
            parse_one(&format!("open {long} x")),
            "{short} vs {long}"
        );
    }
    assert_eq!(parse_one("reload -f"), parse_one("reload --force"));
    assert_eq!(parse_one("quit -s"), parse_one("quit --save"));
}

#[test]
fn flags_unknown_flag_is_rejected() {
    assert_eq!(invalid("open --bogus x"), "unknown flag '--bogus'");
    assert_eq!(invalid("reload -z"), "unknown flag '-z'");
}

#[test]
fn flags_negative_numbers_and_lone_dash_are_positional() {
    assert_eq!(
        parse_one("scroll-page -1 -0.5"),
        BrowserCommand::ScrollPage { dx: -1.0, dy: -0.5 }
    );
    assert_eq!(
        parse_one("tab-move -"),
        BrowserCommand::TabMove {
            target: TabMoveTarget::Relative(-1)
        }
    );
}

#[test]
fn flags_double_dash_ends_flag_parsing() {
    assert_eq!(
        parse_one("open -- -t"),
        BrowserCommand::Open {
            url: "-t".to_owned(),
            target: OpenTarget::Current
        }
    );
}

#[test]
fn flags_pattern_and_mode_require_values() {
    assert_eq!(invalid("set -u"), "missing value for -u");
    assert_eq!(invalid("set --pattern"), "missing value for -u");
    assert_eq!(invalid("bind --mode"), "missing value for --mode");
    assert_eq!(invalid("bind --mode nope x y"), "unknown mode 'nope'");
}

#[test]
fn open_target_precedence_is_private_window_bg_tab_current() {
    let target = |flags: &str| match parse_one(&format!("open {flags} x")) {
        BrowserCommand::Open { target, .. } => target,
        other => panic!("{other:?}"),
    };
    assert_eq!(target(""), OpenTarget::Current);
    assert_eq!(target("-t"), OpenTarget::Tab);
    assert_eq!(target("-b"), OpenTarget::TabBg);
    assert_eq!(target("-t -b"), OpenTarget::TabBg);
    assert_eq!(target("-w"), OpenTarget::Window);
    assert_eq!(target("-b -w"), OpenTarget::Window);
    assert_eq!(target("-p"), OpenTarget::Private);
    assert_eq!(target("-t -b -w -p"), OpenTarget::Private);
}

// --- Open / reload / history navigation ---

#[test]
fn open_joins_positional_words_for_search_terms() {
    assert_eq!(
        parse_one("open -t rust borrow checker"),
        BrowserCommand::Open {
            url: "rust borrow checker".to_owned(),
            target: OpenTarget::Tab
        }
    );
    assert_eq!(
        parse_one("open \"a  b\""),
        BrowserCommand::Open {
            url: "a  b".to_owned(),
            target: OpenTarget::Current
        }
    );
}

#[test]
fn open_flags_may_follow_the_url() {
    assert_eq!(
        parse_one("open https://x.test -t"),
        BrowserCommand::Open {
            url: "https://x.test".to_owned(),
            target: OpenTarget::Tab
        }
    );
}

#[test]
fn reload_force_flag() {
    assert_eq!(parse_one("reload"), BrowserCommand::Reload { force: false });
    assert_eq!(parse_one("reload -f"), BrowserCommand::Reload { force: true });
}

#[test]
fn back_and_forward_take_count_or_argument() {
    assert_eq!(parse_one("back"), BrowserCommand::Back { count: 1 });
    assert_eq!(parse_with("back", Some(4)), BrowserCommand::Back { count: 4 });
    assert_eq!(parse_one("back 3"), BrowserCommand::Back { count: 3 });
    assert_eq!(parse_with("back 2", Some(9)), BrowserCommand::Back { count: 2 });
    assert_eq!(parse_one("forward"), BrowserCommand::Forward { count: 1 });
    assert_eq!(parse_with("forward", Some(5)), BrowserCommand::Forward { count: 5 });
    assert_eq!(parse_one("forward 7"), BrowserCommand::Forward { count: 7 });
}

#[test]
fn zero_count_is_treated_as_one() {
    assert_eq!(parse_with("back", Some(0)), BrowserCommand::Back { count: 1 });
    assert_eq!(parse_with("tab-next", Some(0)), BrowserCommand::TabNext { count: 1 });
}

#[test]
fn stop_takes_no_arguments() {
    assert_eq!(parse_one("stop"), BrowserCommand::Stop);
}

#[test]
fn navigate_subcommands_with_count_and_target() {
    assert_eq!(
        parse_with("navigate up", Some(2)),
        BrowserCommand::NavigateUp {
            count: 2,
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("navigate -t up"),
        BrowserCommand::NavigateUp {
            count: 1,
            target: OpenTarget::Tab
        }
    );
    assert_eq!(
        parse_one("navigate root -b"),
        BrowserCommand::NavigateRoot {
            target: OpenTarget::TabBg
        }
    );
    assert_eq!(
        parse_with("navigate increment", Some(3)),
        BrowserCommand::UrlIncDec {
            delta: 3,
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_with("navigate decrement -w", Some(2)),
        BrowserCommand::UrlIncDec {
            delta: -2,
            target: OpenTarget::Window
        }
    );
    assert_eq!(
        parse_one("navigate next"),
        BrowserCommand::HintFollowNextPrev { next: true }
    );
    assert_eq!(
        parse_one("navigate PREV"),
        BrowserCommand::HintFollowNextPrev { next: false }
    );
}

#[test]
fn navigate_requires_a_known_direction() {
    assert_eq!(invalid("navigate"), "navigate requires a direction");
    assert_eq!(invalid("navigate sideways"), "unknown navigate target 'sideways'");
}

#[test]
fn navigate_up_and_root_shortcuts() {
    assert_eq!(
        parse_with("navigate-up -p", Some(3)),
        BrowserCommand::NavigateUp {
            count: 3,
            target: OpenTarget::Private
        }
    );
    assert_eq!(
        parse_one("navigate-root"),
        BrowserCommand::NavigateRoot {
            target: OpenTarget::Current
        }
    );
}

#[test]
fn url_increment_and_decrement_take_count_or_step() {
    assert_eq!(
        parse_one("url-inc"),
        BrowserCommand::UrlIncDec {
            delta: 1,
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_with("url-inc", Some(5)),
        BrowserCommand::UrlIncDec {
            delta: 5,
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("url-inc 10 -t"),
        BrowserCommand::UrlIncDec {
            delta: 10,
            target: OpenTarget::Tab
        }
    );
    assert_eq!(
        parse_with("url-dec", Some(4)),
        BrowserCommand::UrlIncDec {
            delta: -4,
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("url-dec 2"),
        BrowserCommand::UrlIncDec {
            delta: -2,
            target: OpenTarget::Current
        }
    );
}

// --- Scrolling ---

#[test]
fn scroll_every_direction_with_count() {
    for (name, direction) in [
        ("up", ScrollDirection::Up),
        ("down", ScrollDirection::Down),
        ("left", ScrollDirection::Left),
        ("right", ScrollDirection::Right),
        ("top", ScrollDirection::Top),
        ("bottom", ScrollDirection::Bottom),
        ("page-up", ScrollDirection::PageUp),
        ("page-down", ScrollDirection::PageDown),
        ("DOWN", ScrollDirection::Down),
    ] {
        assert_eq!(
            parse_with(&format!("scroll {name}"), Some(5)),
            BrowserCommand::Scroll { direction, count: 5 },
            "{name}"
        );
    }
    assert_eq!(
        parse_one("scroll down"),
        BrowserCommand::Scroll {
            direction: ScrollDirection::Down,
            count: 1
        }
    );
}

#[test]
fn scroll_rejects_missing_or_unknown_direction() {
    assert_eq!(invalid("scroll diagonal"), "invalid scroll direction 'diagonal'");
    assert!(invalid("scroll").starts_with("invalid scroll direction"));
}

#[test]
fn scroll_page_scales_fractions_by_count() {
    assert_eq!(
        parse_one("scroll-page 0 0.5"),
        BrowserCommand::ScrollPage { dx: 0.0, dy: 0.5 }
    );
    assert_eq!(
        parse_with("scroll-page 1 -0.5", Some(4)),
        BrowserCommand::ScrollPage { dx: 4.0, dy: -2.0 }
    );
    assert_eq!(
        parse_one("scroll-page"),
        BrowserCommand::ScrollPage { dx: 0.0, dy: 0.0 }
    );
}

#[test]
fn scroll_to_perc_uses_count_then_argument_then_bottom() {
    assert_eq!(
        parse_one("scroll-to-perc"),
        BrowserCommand::ScrollToPerc {
            perc: 100.0,
            horizontal: false
        }
    );
    assert_eq!(
        parse_one("scroll-to-perc 25"),
        BrowserCommand::ScrollToPerc {
            perc: 25.0,
            horizontal: false
        }
    );
    assert_eq!(
        parse_with("scroll-to-perc 25", Some(50)),
        BrowserCommand::ScrollToPerc {
            perc: 50.0,
            horizontal: false
        }
    );
    assert_eq!(
        parse_one("scroll-to-perc --horizontal 0"),
        BrowserCommand::ScrollToPerc {
            perc: 0.0,
            horizontal: true
        }
    );
    assert_eq!(invalid("scroll-to-perc half"), "invalid percentage 'half'");
}

#[test]
fn scroll_to_px_axes_are_optional() {
    assert_eq!(
        parse_one("scroll-to-px 10 20"),
        BrowserCommand::ScrollToPx {
            x: Some(10.0),
            y: Some(20.0)
        }
    );
    assert_eq!(
        parse_one("scroll-to-px 10"),
        BrowserCommand::ScrollToPx { x: Some(10.0), y: None }
    );
    assert_eq!(
        parse_one("scroll-to-px"),
        BrowserCommand::ScrollToPx { x: None, y: None }
    );
}

// --- Tabs ---

#[test]
fn tab_new_url_background_and_private() {
    assert_eq!(
        parse_one("tab-new"),
        BrowserCommand::TabNew {
            url: None,
            background: false,
            private: false
        }
    );
    assert_eq!(
        parse_one("tab-new -b https://x.test"),
        BrowserCommand::TabNew {
            url: Some("https://x.test".to_owned()),
            background: true,
            private: false
        }
    );
    assert_eq!(
        parse_one("tab-new -p search words"),
        BrowserCommand::TabNew {
            url: Some("search words".to_owned()),
            background: false,
            private: true
        }
    );
}

#[test]
fn tab_close_flags_and_index() {
    assert_eq!(
        parse_one("tab-close"),
        BrowserCommand::TabClose {
            all: false,
            force: false,
            index: None,
            count: 1,
        }
    );
    assert_eq!(
        parse_with("tab-close", Some(2)),
        BrowserCommand::TabClose {
            all: false,
            force: false,
            index: None,
            count: 2,
        }
    );
    assert_eq!(
        parse_one("tab-close --force 3"),
        BrowserCommand::TabClose {
            all: false,
            force: true,
            index: Some(3),
            count: 1,
        }
    );
    assert_eq!(
        parse_one("tab-close --all -f"),
        BrowserCommand::TabClose {
            all: true,
            force: true,
            index: None,
            count: 1,
        }
    );
}

#[test]
fn tab_next_and_prev_take_count() {
    assert_eq!(parse_one("tab-next"), BrowserCommand::TabNext { count: 1 });
    assert_eq!(parse_with("tab-next", Some(3)), BrowserCommand::TabNext { count: 3 });
    assert_eq!(parse_with("tab-prev", Some(2)), BrowserCommand::TabPrev { count: 2 });
}

#[test]
fn tab_focus_targets() {
    let target = |input: &str, count: Option<u32>| match parse_with(input, count) {
        BrowserCommand::TabFocus { target } => target,
        other => panic!("{other:?}"),
    };
    assert_eq!(target("tab-focus", None), TabFocusTarget::Index(1));
    assert_eq!(target("tab-focus", Some(4)), TabFocusTarget::Index(4));
    assert_eq!(target("tab-focus 3", None), TabFocusTarget::Index(3));
    assert_eq!(target("tab-focus -1", None), TabFocusTarget::Index(-1));
    assert_eq!(target("tab-focus last", None), TabFocusTarget::Last);
    assert_eq!(target("tab-focus NEXT", None), TabFocusTarget::Next);
    assert_eq!(target("tab-focus prev", None), TabFocusTarget::Prev);
    assert_eq!(invalid("tab-focus first"), "invalid tab index 'first'");
}

#[test]
fn tab_move_targets() {
    let target = |input: &str, count: Option<u32>| match parse_with(input, count) {
        BrowserCommand::TabMove { target } => target,
        other => panic!("{other:?}"),
    };
    assert_eq!(target("tab-move", None), TabMoveTarget::Index(0));
    assert_eq!(target("tab-move", Some(3)), TabMoveTarget::Index(3));
    assert_eq!(target("tab-move +", None), TabMoveTarget::Relative(1));
    assert_eq!(target("tab-move +", Some(2)), TabMoveTarget::Relative(2));
    assert_eq!(target("tab-move -", Some(2)), TabMoveTarget::Relative(-2));
    assert_eq!(target("tab-move +3", None), TabMoveTarget::Relative(3));
    assert_eq!(target("tab-move -4", None), TabMoveTarget::Relative(-4));
    assert_eq!(target("tab-move start", None), TabMoveTarget::Start);
    assert_eq!(target("tab-move end", None), TabMoveTarget::End);
    assert_eq!(target("tab-move 5", None), TabMoveTarget::Index(5));
    assert_eq!(invalid("tab-move middle"), "invalid tab move 'middle'");
    assert_eq!(invalid("tab-move +x"), "invalid tab move '+x'");
}

#[test]
fn tab_pin_and_mute_toggle_or_force() {
    for (arg, force) in [
        ("", None),
        (" on", Some(true)),
        (" true", Some(true)),
        (" off", Some(false)),
        (" false", Some(false)),
        (" maybe", None),
    ] {
        assert_eq!(
            parse_one(&format!("tab-pin{arg}")),
            BrowserCommand::TabPin { force },
            "{arg}"
        );
        assert_eq!(
            parse_one(&format!("tab-mute{arg}")),
            BrowserCommand::TabMute { force },
            "{arg}"
        );
    }
}

#[test]
fn tab_select_joins_query() {
    assert_eq!(parse_one("tab-select"), BrowserCommand::TabSelect { query: None });
    assert_eq!(
        parse_one("tab-select rust docs"),
        BrowserCommand::TabSelect {
            query: Some("rust docs".to_owned())
        }
    );
}

#[test]
fn tab_undo_depth_and_window() {
    assert_eq!(
        parse_one("tab-undo"),
        BrowserCommand::TabUndo {
            window: false,
            depth: 1
        }
    );
    assert_eq!(
        parse_with("tab-undo", Some(3)),
        BrowserCommand::TabUndo {
            window: false,
            depth: 3
        }
    );
    assert_eq!(
        parse_one("tab-undo -w 2"),
        BrowserCommand::TabUndo { window: true, depth: 2 }
    );
}

#[test]
fn tab_clone_detach_only() {
    assert_eq!(parse_one("tab-clone"), BrowserCommand::TabClone { background: false });
    assert_eq!(parse_one("tab-clone -b"), BrowserCommand::TabClone { background: true });
    assert_eq!(parse_one("tab-detach"), BrowserCommand::TabDetach);
    assert_eq!(parse_one("tab-give"), BrowserCommand::TabGive { window: None });
    assert_eq!(
        parse_one("tab-give 2"),
        BrowserCommand::TabGive {
            window: Some("2".to_owned())
        }
    );
    assert_eq!(parse_one("tab-take"), BrowserCommand::TabTake { target: None });
    assert_eq!(
        parse_one("tab-take 2/1"),
        BrowserCommand::TabTake {
            target: Some("2/1".to_owned())
        }
    );
    assert_eq!(
        parse_one("tab-take rust docs"),
        BrowserCommand::TabTake {
            target: Some("rust docs".to_owned())
        }
    );
    assert_eq!(parse_one("tab-only"), BrowserCommand::TabOnly);
}

// --- Splits, workspaces, windows ---

#[test]
fn split_and_vsplit_with_optional_url() {
    assert_eq!(
        parse_one("split"),
        BrowserCommand::Split {
            url: None,
            direction: SplitDirection::Vertical
        }
    );
    assert_eq!(
        parse_one("split https://x.test"),
        BrowserCommand::Split {
            url: Some("https://x.test".to_owned()),
            direction: SplitDirection::Vertical
        }
    );
    assert_eq!(parse_one("vsplit"), BrowserCommand::Vsplit { url: None });
    assert_eq!(
        parse_one("vsplit two words"),
        BrowserCommand::Vsplit {
            url: Some("two words".to_owned())
        }
    );
}

#[test]
fn split_close_and_only() {
    assert_eq!(parse_one("split-close"), BrowserCommand::SplitClose);
    assert_eq!(parse_one("split-only"), BrowserCommand::SplitOnly);
}

#[test]
fn split_focus_and_move_directions_and_vim_keys() {
    for (raw, direction) in [
        ("left", FocusDirection::Left),
        ("h", FocusDirection::Left),
        ("down", FocusDirection::Down),
        ("j", FocusDirection::Down),
        ("up", FocusDirection::Up),
        ("k", FocusDirection::Up),
        ("right", FocusDirection::Right),
        ("l", FocusDirection::Right),
        ("next", FocusDirection::Next),
        ("prev", FocusDirection::Prev),
        ("previous", FocusDirection::Prev),
        ("LEFT", FocusDirection::Left),
    ] {
        assert_eq!(
            parse_one(&format!("split-focus {raw}")),
            BrowserCommand::SplitFocus { direction },
            "{raw}"
        );
        assert_eq!(
            parse_one(&format!("split-move {raw}")),
            BrowserCommand::SplitMove { direction },
            "{raw}"
        );
    }
}

#[test]
fn split_focus_and_move_reject_missing_or_bad_direction() {
    assert_eq!(invalid("split-focus"), "split-focus requires direction");
    assert_eq!(invalid("split-move"), "split-move requires direction");
    assert_eq!(invalid("split-focus around"), "invalid direction 'around'");
    assert_eq!(invalid("split-move around"), "invalid direction 'around'");
}

#[test]
fn workspace_switch_by_name_or_count() {
    assert_eq!(
        parse_one("workspace-switch work"),
        BrowserCommand::WorkspaceSwitch {
            target: "work".to_owned()
        }
    );
    assert_eq!(
        parse_with("workspace-switch", Some(2)),
        BrowserCommand::WorkspaceSwitch { target: "2".to_owned() }
    );
    assert_eq!(invalid("workspace-switch"), "workspace-switch requires target");
}

#[test]
fn workspace_new_and_toggle_compact() {
    assert_eq!(parse_one("workspace-new"), BrowserCommand::WorkspaceNew { name: None });
    assert_eq!(
        parse_one("workspace-new side project"),
        BrowserCommand::WorkspaceNew {
            name: Some("side project".to_owned())
        }
    );
    assert_eq!(
        parse_one("workspace-delete"),
        BrowserCommand::WorkspaceDelete { target: None }
    );
    assert_eq!(
        parse_one("workspace-del work"),
        BrowserCommand::WorkspaceDelete {
            target: Some("work".to_owned())
        }
    );
    assert_eq!(
        parse_with("workspace-close", Some(2)),
        BrowserCommand::WorkspaceDelete {
            target: Some("2".to_owned())
        }
    );
    assert_eq!(
        parse_one("workspace-rename"),
        BrowserCommand::WorkspaceRename { name: None }
    );
    assert_eq!(
        parse_one("workspace-rename Main Work"),
        BrowserCommand::WorkspaceRename {
            name: Some("Main Work".to_owned())
        }
    );
    assert_eq!(
        parse_one("tab-group-rename"),
        BrowserCommand::TabGroupRename { name: None }
    );
    assert_eq!(
        parse_one("tab-group-rename Research"),
        BrowserCommand::TabGroupRename {
            name: Some("Research".to_owned())
        }
    );
    assert_eq!(
        parse_one("tab-group-icon"),
        BrowserCommand::TabGroupIcon { icon: None }
    );
    assert_eq!(
        parse_one("tab-group-icon W"),
        BrowserCommand::TabGroupIcon {
            icon: Some("W".to_owned())
        }
    );
    assert_eq!(
        parse_one("tab-group-color"),
        BrowserCommand::TabGroupColor { color: None }
    );
    assert_eq!(
        parse_one("tab-group-color blue"),
        BrowserCommand::TabGroupColor {
            color: Some("blue".to_owned())
        }
    );
    assert_eq!(parse_one("tab-group-toggle"), BrowserCommand::TabGroupToggle);
    assert_eq!(parse_one("tab-group-ungroup"), BrowserCommand::TabGroupUngroup);
    assert_eq!(
        parse_one("workspace-icon W"),
        BrowserCommand::WorkspaceIcon { icon: "W".to_owned() }
    );
    assert_eq!(
        parse_one("workspace-color #7aa2f7"),
        BrowserCommand::WorkspaceColor {
            color: "#7aa2f7".to_owned()
        }
    );
    assert_eq!(parse_one("tab-unload"), BrowserCommand::TabUnload { index: None });
    assert_eq!(parse_one("tab-unload 3"), BrowserCommand::TabUnload { index: Some(3) });
    assert_eq!(parse_one("toggle-compact"), BrowserCommand::ToggleCompact);
    assert_eq!(parse_one("tab-bar-toggle"), BrowserCommand::ToggleCompact);
    assert_eq!(parse_one("tab-bar-focus"), BrowserCommand::FocusTabBar);
    assert_eq!(parse_one("sidebar-focus"), BrowserCommand::FocusTabBar);
    assert_eq!(parse_one("tab-bar-collapse"), BrowserCommand::ToggleSidebarCollapsed);
}

#[test]
fn window_new_and_close() {
    assert_eq!(
        parse_one("window-new"),
        BrowserCommand::WindowNew {
            url: None,
            private: false
        }
    );
    assert_eq!(
        parse_one("window-new -p https://x.test"),
        BrowserCommand::WindowNew {
            url: Some("https://x.test".to_owned()),
            private: true
        }
    );
    assert_eq!(parse_one("window-close"), BrowserCommand::WindowClose);
}

#[test]
fn quit_save_and_force_flags() {
    assert_eq!(
        parse_one("quit"),
        BrowserCommand::Quit {
            save: false,
            force: false
        }
    );
    assert_eq!(
        parse_one("quit -s -f"),
        BrowserCommand::Quit {
            save: true,
            force: true
        }
    );
    assert_eq!(parse_one("save-and-quit"), BrowserCommand::SaveAndQuit);
}

// --- Modes ---

#[test]
fn mode_enter_every_named_mode() {
    for (name, mode) in [
        ("normal", Mode::Normal),
        ("insert", Mode::Insert),
        ("command", Mode::Command),
        ("passthrough", Mode::Passthrough),
        ("hint", Mode::Hint),
        ("prompt", Mode::Prompt),
        ("caret", Mode::Caret),
        ("CARET", Mode::Caret),
    ] {
        assert_eq!(
            parse_one(&format!("mode-enter {name}")),
            BrowserCommand::ModeEnter { mode, line: false },
            "{name}"
        );
    }
    assert_eq!(
        parse_one("mode-enter caret --line"),
        BrowserCommand::ModeEnter {
            mode: Mode::Caret,
            line: true
        }
    );
}

#[test]
fn mode_enter_requires_known_mode_and_mode_leave() {
    assert_eq!(invalid("mode-enter"), "mode-enter requires a mode");
    assert_eq!(invalid("mode-enter visual"), "unknown mode 'visual'");
    assert_eq!(parse_one("mode-leave"), BrowserCommand::ModeLeave);
}

// --- Hints, focus, caret, search ---

#[test]
fn hint_defaults_to_all_links_current_target() {
    assert_eq!(
        parse_one("hint"),
        BrowserCommand::Hint {
            group: HintGroup::All,
            target: HintTarget::Normal,
            rapid: false
        }
    );
}

#[test]
fn hint_groups_and_singular_forms() {
    for (raw, group) in [
        ("all", HintGroup::All),
        ("links", HintGroup::Links),
        ("link", HintGroup::Links),
        ("inputs", HintGroup::Inputs),
        ("input", HintGroup::Inputs),
        ("images", HintGroup::Images),
        ("image", HintGroup::Images),
        ("media", HintGroup::Media),
        ("Links", HintGroup::Links),
        ("blocks", HintGroup::Custom("blocks".to_owned())),
    ] {
        match parse_one(&format!("hint {raw}")) {
            BrowserCommand::Hint { group: got, .. } => assert_eq!(got, group, "{raw}"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn hint_targets_and_rapid_flag() {
    for (raw, target) in [
        ("normal", HintTarget::Normal),
        ("current", HintTarget::Normal),
        ("tab", HintTarget::Tab),
        ("tab-fg", HintTarget::Tab),
        ("tab-bg", HintTarget::TabBg),
        ("bg", HintTarget::TabBg),
        ("tab-fg-only", HintTarget::TabFg),
        ("window", HintTarget::Window),
        ("private", HintTarget::Private),
        ("yank", HintTarget::Yank),
        ("yank-primary", HintTarget::YankPrimary),
        ("download", HintTarget::Download),
        ("hover", HintTarget::Hover),
        ("right-click", HintTarget::RightClick),
        ("context", HintTarget::RightClick),
        ("delete", HintTarget::Delete),
        ("hide", HintTarget::Hide),
        ("inspect", HintTarget::Inspect),
        ("unknown-target", HintTarget::Normal),
    ] {
        assert_eq!(
            parse_one(&format!("hint links {raw}")),
            BrowserCommand::Hint {
                group: HintGroup::Links,
                target,
                rapid: false
            },
            "{raw}"
        );
    }
    assert_eq!(
        parse_one("hint --rapid links tab-bg"),
        BrowserCommand::Hint {
            group: HintGroup::Links,
            target: HintTarget::TabBg,
            rapid: true
        }
    );
    assert_eq!(parse_one("hint -r"), parse_one("hint --rapid"));
}

#[test]
fn follow_next_prev_and_focus_input() {
    assert_eq!(
        parse_one("follow-next"),
        BrowserCommand::HintFollowNextPrev { next: true }
    );
    assert_eq!(
        parse_one("follow-prev"),
        BrowserCommand::HintFollowNextPrev { next: false }
    );
    assert_eq!(parse_one("focus-input"), BrowserCommand::FocusInput { count: 1 });
    assert_eq!(
        parse_with("focus-input", Some(2)),
        BrowserCommand::FocusInput { count: 2 }
    );
}

#[test]
fn caret_move_every_motion_with_count() {
    for (raw, action) in [
        ("left", CaretCommand::MoveLeft { count: 3 }),
        ("down", CaretCommand::MoveDown { count: 3 }),
        ("up", CaretCommand::MoveUp { count: 3 }),
        ("right", CaretCommand::MoveRight { count: 3 }),
        ("word-next", CaretCommand::MoveWordNext { count: 3 }),
        ("word-prev", CaretCommand::MoveWordPrev { count: 3 }),
        ("word-end", CaretCommand::MoveWordEnd { count: 3 }),
        ("line-start", CaretCommand::MoveLineStart),
        ("line-end", CaretCommand::MoveLineEnd),
        ("doc-start", CaretCommand::MoveDocStart),
        ("doc-end", CaretCommand::MoveDocEnd),
    ] {
        assert_eq!(
            parse_with(&format!("caret-move {raw}"), Some(3)),
            BrowserCommand::CaretAction(action),
            "{raw}"
        );
    }
    assert_eq!(invalid("caret-move sideways"), "unknown caret motion 'sideways'");
    assert_eq!(invalid("caret-move"), "unknown caret motion ''");
}

#[test]
fn caret_selection_yank_follow_escape() {
    assert_eq!(
        parse_one("caret-toggle-selection"),
        BrowserCommand::CaretAction(CaretCommand::ToggleSelection { line: false })
    );
    assert_eq!(
        parse_one("caret-toggle-selection --line"),
        BrowserCommand::CaretAction(CaretCommand::ToggleSelection { line: true })
    );
    assert_eq!(
        parse_one("caret-yank"),
        BrowserCommand::CaretAction(CaretCommand::YankSelection)
    );
    assert_eq!(
        parse_one("caret-follow"),
        BrowserCommand::CaretAction(CaretCommand::FollowLink)
    );
    assert_eq!(
        parse_one("caret-escape"),
        BrowserCommand::CaretAction(CaretCommand::ClearSelectionOrLeave)
    );
}

#[test]
fn search_pattern_direction_and_clear() {
    assert_eq!(
        parse_one("search needle in hay"),
        BrowserCommand::Search {
            pattern: "needle in hay".to_owned(),
            backward: false
        }
    );
    assert_eq!(
        parse_one("search -b needle"),
        BrowserCommand::Search {
            pattern: "needle".to_owned(),
            backward: true
        }
    );
    assert_eq!(
        parse_one("search"),
        BrowserCommand::Search {
            pattern: String::new(),
            backward: false
        }
    );
}

#[test]
fn search_next_and_prev_take_count() {
    assert_eq!(parse_one("search-next"), BrowserCommand::SearchNext { count: 1 });
    assert_eq!(
        parse_with("search-next", Some(3)),
        BrowserCommand::SearchNext { count: 3 }
    );
    assert_eq!(
        parse_with("search-prev", Some(2)),
        BrowserCommand::SearchPrev { count: 2 }
    );
}

// --- Marks and macros ---

#[test]
fn set_and_jump_mark_use_first_char_as_register() {
    assert_eq!(parse_one("set-mark a"), BrowserCommand::SetMark { register: 'a' });
    assert_eq!(parse_one("set-mark Zed"), BrowserCommand::SetMark { register: 'Z' });
    assert_eq!(parse_one("jump-mark \\'"), BrowserCommand::JumpMark { register: '\'' });
    assert_eq!(invalid("set-mark"), "set-mark requires a register");
    assert_eq!(invalid("jump-mark"), "jump-mark requires a register");
}

#[test]
fn macro_record_and_run() {
    assert_eq!(
        parse_one("macro-record"),
        BrowserCommand::MacroRecord { register: None }
    );
    assert_eq!(
        parse_one("macro-record q"),
        BrowserCommand::MacroRecord { register: Some('q') }
    );
    assert_eq!(
        parse_one("macro-run q"),
        BrowserCommand::MacroRun {
            register: 'q',
            count: 1
        }
    );
    assert_eq!(
        parse_with("macro-run w", Some(5)),
        BrowserCommand::MacroRun {
            register: 'w',
            count: 5
        }
    );
    assert_eq!(invalid("macro-run"), "macro-run requires a register");
}

// --- Quickmarks and bookmarks ---

#[test]
fn quickmark_add_without_arguments_prompts_for_current_page() {
    assert_eq!(
        parse_one("quickmark-add"),
        BrowserCommand::QuickmarkAdd { name: None, url: None }
    );
    assert_eq!(
        parse_one("quickmark-add gh"),
        BrowserCommand::QuickmarkAdd {
            name: Some("gh".to_owned()),
            url: None
        }
    );
}

#[test]
fn quickmark_add_takes_url_then_name_like_fret() {
    // The `quickmark-add` prompt is prefilled with the current URL, and the user types the name after it.
    assert_eq!(
        parse_one("quickmark-add https://github.com gh"),
        BrowserCommand::QuickmarkAdd {
            name: Some("gh".to_owned()),
            url: Some("https://github.com".to_owned())
        }
    );
}

#[test]
fn quickmark_del_name_or_all() {
    assert_eq!(
        parse_one("quickmark-del"),
        BrowserCommand::QuickmarkDel { name: None, all: false }
    );
    assert_eq!(
        parse_one("quickmark-del gh"),
        BrowserCommand::QuickmarkDel {
            name: Some("gh".to_owned()),
            all: false
        }
    );
    assert_eq!(
        parse_one("quickmark-del --all"),
        BrowserCommand::QuickmarkDel { name: None, all: true }
    );
}

#[test]
fn quickmark_load_name_and_target() {
    assert_eq!(
        parse_one("quickmark-load gh"),
        BrowserCommand::QuickmarkLoad {
            name: "gh".to_owned(),
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("quickmark-load -t my docs"),
        BrowserCommand::QuickmarkLoad {
            name: "my docs".to_owned(),
            target: OpenTarget::Tab
        }
    );
    assert_eq!(
        parse_one("quickmark-load -b gh"),
        BrowserCommand::QuickmarkLoad {
            name: "gh".to_owned(),
            target: OpenTarget::TabBg
        }
    );
    assert_eq!(invalid("quickmark-load"), "quickmark-load requires a name");
    assert_eq!(invalid("quickmark-load -t"), "quickmark-load requires a name");
}

#[test]
fn bookmark_add_url_and_title() {
    assert_eq!(
        parse_one("bookmark-add"),
        BrowserCommand::BookmarkAdd { url: None, title: None }
    );
    assert_eq!(
        parse_one("bookmark-add https://x.test"),
        BrowserCommand::BookmarkAdd {
            url: Some("https://x.test".to_owned()),
            title: None
        }
    );
    assert_eq!(
        parse_one("bookmark-add https://x.test The X Site"),
        BrowserCommand::BookmarkAdd {
            url: Some("https://x.test".to_owned()),
            title: Some("The X Site".to_owned())
        }
    );
}

#[test]
fn bookmark_del_url_or_all() {
    assert_eq!(
        parse_one("bookmark-del"),
        BrowserCommand::BookmarkDel { url: None, all: false }
    );
    assert_eq!(
        parse_one("bookmark-del https://x.test"),
        BrowserCommand::BookmarkDel {
            url: Some("https://x.test".to_owned()),
            all: false
        }
    );
    assert_eq!(
        parse_one("bookmark-del --all"),
        BrowserCommand::BookmarkDel { url: None, all: true }
    );
}

#[test]
fn bookmark_load_url_and_target() {
    assert_eq!(
        parse_one("bookmark-load -w https://x.test"),
        BrowserCommand::BookmarkLoad {
            url: "https://x.test".to_owned(),
            target: OpenTarget::Window
        }
    );
    assert_eq!(invalid("bookmark-load"), "bookmark-load requires a URL");
}

#[test]
fn bookmarks_and_history_pages_open_in_target() {
    assert_eq!(
        parse_one("bookmarks"),
        BrowserCommand::Bookmarks {
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("bookmarks -t"),
        BrowserCommand::Bookmarks {
            target: OpenTarget::Tab
        }
    );
    assert_eq!(
        parse_one("history"),
        BrowserCommand::History {
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("history -t"),
        BrowserCommand::History {
            target: OpenTarget::Tab
        }
    );
}

// --- Yank and paste ---

#[test]
fn yank_targets_and_primary_selection() {
    for (raw, target) in [
        ("", YankTarget::Url),
        (" url", YankTarget::Url),
        (" title", YankTarget::Title),
        (" domain", YankTarget::Domain),
        (" markdown", YankTarget::Markdown),
        (" md", YankTarget::Markdown),
        (" selection", YankTarget::Selection),
        (" sel", YankTarget::Selection),
        (" pretty-url", YankTarget::PrettyUrl),
        (" TITLE", YankTarget::Title),
    ] {
        assert_eq!(
            parse_one(&format!("yank{raw}")),
            BrowserCommand::Yank { target, primary: false },
            "{raw}"
        );
    }
    assert_eq!(
        parse_one("yank -p title"),
        BrowserCommand::Yank {
            target: YankTarget::Title,
            primary: true
        }
    );
}

#[test]
fn yank_unknown_words_copy_inline_text() {
    assert_eq!(
        parse_one("yank hello world"),
        BrowserCommand::Yank {
            target: YankTarget::Inline("hello world".to_owned()),
            primary: false
        }
    );
}

#[test]
fn paste_open_targets() {
    for (flags, target) in [
        ("", OpenTarget::Current),
        (" -t", OpenTarget::Tab),
        (" -b", OpenTarget::TabBg),
        (" -w", OpenTarget::Window),
    ] {
        assert_eq!(
            parse_one(&format!("paste-open{flags}")),
            BrowserCommand::PasteOpen { target, primary: false },
            "{flags}"
        );
    }
}

// --- Sessions and downloads ---

#[test]
fn session_save_load_delete() {
    assert_eq!(
        parse_one("session-save"),
        BrowserCommand::SessionSave {
            name: None,
            force: false
        }
    );
    assert_eq!(
        parse_one("session-save -f work"),
        BrowserCommand::SessionSave {
            name: Some("work".to_owned()),
            force: true
        }
    );
    assert_eq!(
        parse_one("session-load work"),
        BrowserCommand::SessionLoad {
            name: "work".to_owned(),
            replace: false
        }
    );
    assert_eq!(
        parse_one("session-load -r work"),
        BrowserCommand::SessionLoad {
            name: "work".to_owned(),
            replace: true
        }
    );
    assert_eq!(
        parse_one("session-load -f work"),
        BrowserCommand::SessionLoad {
            name: "work".to_owned(),
            replace: true
        }
    );
    assert_eq!(
        parse_one("session-delete old"),
        BrowserCommand::SessionDelete { name: "old".to_owned() }
    );
    assert_eq!(invalid("session-load"), "session-load requires a name");
    assert_eq!(invalid("session-delete"), "session-delete requires a name");
}

#[test]
fn download_open_cancel_clear() {
    assert_eq!(parse_one("download-open"), BrowserCommand::DownloadOpen { index: None });
    assert_eq!(
        parse_one("download-open 2"),
        BrowserCommand::DownloadOpen { index: Some(2) }
    );
    assert_eq!(
        parse_one("download-cancel"),
        BrowserCommand::DownloadCancel {
            index: None,
            all: false
        }
    );
    assert_eq!(
        parse_one("download-cancel 1"),
        BrowserCommand::DownloadCancel {
            index: Some(1),
            all: false
        }
    );
    assert_eq!(
        parse_one("download-cancel --all"),
        BrowserCommand::DownloadCancel { index: None, all: true }
    );
    assert_eq!(parse_one("download-clear"), BrowserCommand::DownloadClear);
}

// --- Pages and views ---

#[test]
fn builtin_pages_open_in_target() {
    type Build = fn(OpenTarget) -> BrowserCommand;
    let cases: [(&str, Build); 4] = [
        ("downloads", |target| BrowserCommand::Downloads { target }),
        ("settings", |target| BrowserCommand::Settings { target }),
        ("messages", |target| BrowserCommand::Messages { target }),
        ("version", |target| BrowserCommand::Version { target }),
    ];
    for (name, build) in cases {
        assert_eq!(parse_one(name), build(OpenTarget::Current), "{name}");
        assert_eq!(parse_one(&format!("{name} -t")), build(OpenTarget::Tab), "{name}");
        assert_eq!(parse_one(&format!("{name} -w")), build(OpenTarget::Window), "{name}");
    }
    assert_eq!(parse_one("clear-messages"), BrowserCommand::ClearMessages);
}

#[test]
fn map_filters_by_mode_flag_or_argument() {
    assert_eq!(parse_one("map"), BrowserCommand::Map { mode: None });
    assert_eq!(
        parse_one("map --mode insert"),
        BrowserCommand::Map {
            mode: Some(Mode::Insert)
        }
    );
    assert_eq!(
        parse_one("map caret"),
        BrowserCommand::Map {
            mode: Some(Mode::Caret)
        }
    );
    assert_eq!(parse_one("map nonsense"), BrowserCommand::Map { mode: None });
}

#[test]
fn help_topic_and_target() {
    assert_eq!(
        parse_one("help"),
        BrowserCommand::Help {
            topic: None,
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("help -t :open"),
        BrowserCommand::Help {
            topic: Some(":open".to_owned()),
            target: OpenTarget::Tab
        }
    );
}

// --- Plugins ---

#[test]
fn plugin_pack_commands() {
    assert_eq!(parse_one("plugins"), BrowserCommand::Plugins);
    assert_eq!(
        parse_one("pack-add https://github.com/user/plugin"),
        BrowserCommand::PackAdd {
            spec: "https://github.com/user/plugin".to_owned()
        }
    );
    assert_eq!(parse_one("pack-update"), BrowserCommand::PackUpdate { name: None });
    assert_eq!(
        parse_one("pack-update foo"),
        BrowserCommand::PackUpdate {
            name: Some("foo".to_owned())
        }
    );
    assert_eq!(
        parse_one("pack-remove foo"),
        BrowserCommand::PackRemove { name: "foo".to_owned() }
    );
    assert_eq!(invalid("pack-add"), "pack-add requires a plugin spec");
    assert_eq!(invalid("pack-remove"), "pack-remove requires a name");
}

// --- Settings ---

#[test]
fn set_without_arguments_opens_settings_and_with_name_shows_value() {
    assert_eq!(
        parse_one("set"),
        BrowserCommand::Set {
            option: None,
            value: None,
            pattern: None
        }
    );
    assert_eq!(
        parse_one("set hints.chars"),
        BrowserCommand::Set {
            option: Some("hints.chars".to_owned()),
            value: None,
            pattern: None
        }
    );
}

#[test]
fn set_value_joins_remaining_words() {
    assert_eq!(
        parse_one("set hints.chars asdf"),
        BrowserCommand::Set {
            option: Some("hints.chars".to_owned()),
            value: Some("asdf".to_owned()),
            pattern: None
        }
    );
    assert_eq!(
        parse_one("set statusbar.format left right"),
        BrowserCommand::Set {
            option: Some("statusbar.format".to_owned()),
            value: Some("left right".to_owned()),
            pattern: None
        }
    );
}

#[test]
fn set_per_url_pattern() {
    let expected = BrowserCommand::Set {
        option: Some("input.mode_override".to_owned()),
        value: Some("passthrough".to_owned()),
        pattern: Some("ssh.example.com".to_owned()),
    };
    assert_eq!(
        parse_one("set -u ssh.example.com input.mode_override passthrough"),
        expected
    );
    assert_eq!(
        parse_one("set --pattern ssh.example.com input.mode_override passthrough"),
        expected
    );
}

#[test]
fn set_bang_toggles_a_boolean() {
    assert_eq!(
        parse_one("set content.javascript.enabled!"),
        BrowserCommand::ConfigCycle {
            option: "content.javascript.enabled".to_owned(),
            values: vec!["true".to_owned(), "false".to_owned()],
            pattern: None
        }
    );
    assert_eq!(
        parse_one("set -u *.example.com content.images!"),
        BrowserCommand::ConfigCycle {
            option: "content.images".to_owned(),
            values: vec!["true".to_owned(), "false".to_owned()],
            pattern: Some("*.example.com".to_owned())
        }
    );
    // A lone `!` or a value ending in `!` is not a toggle.
    assert!(matches!(parse_one("set !"), BrowserCommand::Set { .. }));
    assert!(matches!(parse_one("set a b!"), BrowserCommand::Set { .. }));
}

#[test]
fn config_cycle_values_and_pattern() {
    assert_eq!(
        parse_one("config-cycle colors.webpage.darkmode.enabled"),
        BrowserCommand::ConfigCycle {
            option: "colors.webpage.darkmode.enabled".to_owned(),
            values: vec![],
            pattern: None
        }
    );
    assert_eq!(
        parse_one("config-cycle -u *.test zoom.default 100% 125%"),
        BrowserCommand::ConfigCycle {
            option: "zoom.default".to_owned(),
            values: vec!["100%".to_owned(), "125%".to_owned()],
            pattern: Some("*.test".to_owned())
        }
    );
    assert_eq!(invalid("config-cycle"), "config-cycle requires an option");
}

#[test]
fn config_unset_option_and_pattern() {
    assert_eq!(
        parse_one("config-unset -u x.test content.images"),
        BrowserCommand::ConfigUnset {
            option: "content.images".to_owned(),
            pattern: Some("x.test".to_owned())
        }
    );
    assert_eq!(invalid("config-unset"), "config-unset requires an option");
}

#[test]
fn config_dict_add_and_remove() {
    assert_eq!(
        parse_one("config-dict-add aliases gh open -t https://github.com"),
        BrowserCommand::ConfigDictAdd {
            option: "aliases".to_owned(),
            key: "gh".to_owned(),
            value: "open -t https://github.com".to_owned(),
            pattern: None
        }
    );
    assert_eq!(
        parse_one("config-dict-remove aliases gh"),
        BrowserCommand::ConfigDictRemove {
            option: "aliases".to_owned(),
            key: "gh".to_owned(),
            pattern: None
        }
    );
    assert_eq!(
        invalid("config-dict-add aliases gh"),
        "config-dict-add requires option, key, and value"
    );
    assert_eq!(
        invalid("config-dict-remove aliases"),
        "config-dict-remove requires option and key"
    );
}

#[test]
fn config_list_add_and_remove() {
    assert_eq!(
        parse_one("config-list-add completion.open_categories history"),
        BrowserCommand::ConfigListAdd {
            option: "completion.open_categories".to_owned(),
            value: "history".to_owned(),
            pattern: None
        }
    );
    assert_eq!(
        parse_one("config-list-remove -u a.test content.user_stylesheets x.css"),
        BrowserCommand::ConfigListRemove {
            option: "content.user_stylesheets".to_owned(),
            value: "x.css".to_owned(),
            pattern: Some("a.test".to_owned())
        }
    );
    assert_eq!(
        invalid("config-list-add x"),
        "config-list-add requires option and value"
    );
    assert_eq!(
        invalid("config-list-remove x"),
        "config-list-remove requires option and value"
    );
}

#[test]
fn config_write_toml_and_source() {
    assert_eq!(
        parse_one("config-write-toml"),
        BrowserCommand::ConfigWriteToml {
            path: None,
            force: false
        }
    );
    assert_eq!(
        parse_one("config-write-toml --force /tmp/c.toml"),
        BrowserCommand::ConfigWriteToml {
            path: Some("/tmp/c.toml".to_owned()),
            force: true
        }
    );
    assert_eq!(parse_one("config-source"), BrowserCommand::ConfigSource { path: None });
    assert_eq!(
        parse_one("config-source a.lua"),
        BrowserCommand::ConfigSource {
            path: Some("a.lua".to_owned())
        }
    );
}

#[test]
fn bind_mode_pattern_and_command_text() {
    assert_eq!(
        parse_one("bind ,x tab-close --force"),
        BrowserCommand::Bind {
            keys: ",x".to_owned(),
            command: "tab-close --force".to_owned(),
            mode: Mode::Normal,
            pattern: None,
            desc: None
        }
    );
    assert_eq!(
        parse_one("bind --mode insert -u *.test <C-e> open-editor"),
        BrowserCommand::Bind {
            keys: "<C-e>".to_owned(),
            command: "open-editor".to_owned(),
            mode: Mode::Insert,
            pattern: Some("*.test".to_owned()),
            desc: None
        }
    );
    assert_eq!(invalid("bind ,x"), "bind requires keys and command");
}

#[test]
fn unbind_mode_and_pattern() {
    assert_eq!(
        parse_one("unbind --mode caret v"),
        BrowserCommand::Unbind {
            keys: "v".to_owned(),
            mode: Mode::Caret,
            pattern: None
        }
    );
    assert_eq!(
        parse_one("unbind d"),
        BrowserCommand::Unbind {
            keys: "d".to_owned(),
            mode: Mode::Normal,
            pattern: None
        }
    );
    assert_eq!(invalid("unbind"), "unbind requires keys");
}

#[test]
fn theme_adblock_and_darkmode() {
    assert_eq!(parse_one("theme"), BrowserCommand::Theme { name: None });
    assert_eq!(
        parse_one("theme gruvbox"),
        BrowserCommand::Theme {
            name: Some("gruvbox".to_owned())
        }
    );
    assert_eq!(
        parse_one("adblock-toggle"),
        BrowserCommand::AdblockToggle { pattern: None }
    );
    assert_eq!(
        parse_one("adblock-toggle -u news.test"),
        BrowserCommand::AdblockToggle {
            pattern: Some("news.test".to_owned())
        }
    );
    assert_eq!(parse_one("adblock-update"), BrowserCommand::AdblockUpdate);
    assert_eq!(
        parse_one("darkmode-toggle"),
        BrowserCommand::DarkmodeToggle { pattern: None }
    );
    assert_eq!(
        parse_one("darkmode-toggle -u docs.test"),
        BrowserCommand::DarkmodeToggle {
            pattern: Some("docs.test".to_owned())
        }
    );
}

// --- Zoom and page tools ---

#[test]
fn zoom_percentage_with_or_without_sign() {
    assert_eq!(parse_one("zoom 125"), BrowserCommand::Zoom { level: 125.0 });
    assert_eq!(parse_one("zoom 90%"), BrowserCommand::Zoom { level: 90.0 });
    assert_eq!(invalid("zoom"), "zoom requires a percentage");
    assert_eq!(invalid("zoom big"), "invalid zoom percentage");
}

#[test]
fn zoom_in_out_count_and_reset() {
    assert_eq!(parse_one("zoom-in"), BrowserCommand::ZoomIn { count: 1 });
    assert_eq!(parse_with("zoom-in", Some(3)), BrowserCommand::ZoomIn { count: 3 });
    assert_eq!(parse_with("zoom-out", Some(2)), BrowserCommand::ZoomOut { count: 2 });
    assert_eq!(parse_one("reset-zoom"), BrowserCommand::ResetZoom);
}

#[test]
fn fullscreen_devtools_view_source_screenshot_editor() {
    assert_eq!(parse_one("fullscreen"), BrowserCommand::Fullscreen { force: None });
    assert_eq!(
        parse_one("fullscreen on"),
        BrowserCommand::Fullscreen { force: Some(true) }
    );
    assert_eq!(
        parse_one("fullscreen false"),
        BrowserCommand::Fullscreen { force: Some(false) }
    );
    assert_eq!(parse_one("devtools"), BrowserCommand::Devtools);
    assert_eq!(
        parse_one("view-source -t"),
        BrowserCommand::ViewSource {
            target: OpenTarget::Tab
        }
    );
    assert_eq!(parse_one("screenshot"), BrowserCommand::Screenshot { path: None });
    assert_eq!(
        parse_one("screenshot shot.png"),
        BrowserCommand::Screenshot {
            path: Some("shot.png".to_owned())
        }
    );
    assert_eq!(parse_one("open-editor"), BrowserCommand::OpenEditor);
}

#[test]
fn spawn_arguments_and_detach() {
    assert_eq!(
        parse_one("spawn mpv {url}"),
        BrowserCommand::Spawn {
            args: vec!["mpv".to_owned(), URL.to_owned()],
            detached: false
        }
    );
    assert_eq!(
        parse_one("spawn -b notify-send hi"),
        BrowserCommand::Spawn {
            args: vec!["notify-send".to_owned(), "hi".to_owned()],
            detached: true
        }
    );
    assert_eq!(invalid("spawn"), "spawn requires a command");
}

#[test]
fn media_controls() {
    assert_eq!(parse_one("call-mute"), BrowserCommand::CallMute);
    assert_eq!(parse_one("pip-toggle"), BrowserCommand::PipToggle);
}

// --- Lua, messages, command line ---

#[test]
fn lua_code_and_call() {
    assert_eq!(
        parse_one("lua print(1 + 2)"),
        BrowserCommand::Lua {
            code: "print(1 + 2)".to_owned()
        }
    );
    assert_eq!(
        parse_one("lua --call my.fn a b"),
        BrowserCommand::LuaCall {
            name: "my.fn".to_owned(),
            args: vec!["a".to_owned(), "b".to_owned()]
        }
    );
    assert_eq!(
        parse_one("lua-call 42"),
        BrowserCommand::LuaCall {
            name: "42".to_owned(),
            args: Vec::new()
        }
    );
    assert_eq!(invalid("lua-call"), "lua-call requires an id or name");
    assert_eq!(invalid("lua --call"), "lua --call requires a function name");
}

#[test]
fn print_and_message_info_join_text() {
    assert_eq!(
        parse_one("print hello world"),
        BrowserCommand::Print {
            text: "hello world".to_owned()
        }
    );
    assert_eq!(
        parse_one("message-info build done"),
        BrowserCommand::MessageInfo {
            text: "build done".to_owned()
        }
    );
    assert_eq!(
        parse_one("message-info"),
        BrowserCommand::MessageInfo { text: String::new() }
    );
}

#[test]
fn cmd_set_text_space_flag() {
    assert_eq!(
        parse_one("cmd-set-text -s :open"),
        BrowserCommand::CmdSetText {
            text: ":open".to_owned(),
            append_space: true
        }
    );
    assert_eq!(
        parse_one("cmd-set-text :"),
        BrowserCommand::CmdSetText {
            text: ":".to_owned(),
            append_space: false
        }
    );
    assert_eq!(
        parse_one("cmd-set-text /"),
        BrowserCommand::CmdSetText {
            text: "/".to_owned(),
            append_space: false
        }
    );
}

#[test]
fn cmd_set_text_keeps_flags_of_the_preset_command() {
    // `O` is `cmd-set-text -s :open -t`: the `-t` belongs to `:open`, not to `cmd-set-text`.
    assert_eq!(
        parse_one("cmd-set-text -s :open -t"),
        BrowserCommand::CmdSetText {
            text: ":open -t".to_owned(),
            append_space: true
        }
    );
    assert_eq!(
        parse_one("cmd-set-text -s :quickmark-load -t"),
        BrowserCommand::CmdSetText {
            text: ":quickmark-load -t".to_owned(),
            append_space: true
        }
    );
}

#[test]
fn cmd_set_text_substitutes_url_placeholders() {
    assert_eq!(
        parse_one("cmd-set-text :open -t {url:pretty}"),
        BrowserCommand::CmdSetText {
            text: format!(":open -t {URL}"),
            append_space: false
        }
    );
    assert_eq!(
        parse_one("cmd-set-text :open {url}"),
        BrowserCommand::CmdSetText {
            text: format!(":open {URL}"),
            append_space: false
        }
    );
}

#[test]
fn completion_item_focus_direction_and_mark() {
    assert_eq!(
        parse_one("completion-item-focus"),
        BrowserCommand::CompletionFocus { next: true, mark: true }
    );
    assert_eq!(
        parse_one("completion-item-focus next"),
        BrowserCommand::CompletionFocus { next: true, mark: true }
    );
    assert_eq!(
        parse_one("completion-item-focus prev"),
        BrowserCommand::CompletionFocus {
            next: false,
            mark: true
        }
    );
    assert_eq!(
        parse_one("completion-item-focus --no-mark prev"),
        BrowserCommand::CompletionFocus {
            next: false,
            mark: false
        }
    );
}

// --- Placeholders ---

#[test]
fn placeholders_count_and_url_expand_in_arguments() {
    assert_eq!(
        parse_with("open https://x.test/?n={count}", Some(7)),
        BrowserCommand::Open {
            url: "https://x.test/?n=7".to_owned(),
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("open https://x.test/?n={count}"),
        BrowserCommand::Open {
            url: "https://x.test/?n=".to_owned(),
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("yank {url}"),
        BrowserCommand::Yank {
            target: YankTarget::Inline(URL.to_owned()),
            primary: false
        }
    );
}

// --- Aliases ---

#[test]
fn default_aliases_expand() {
    assert_eq!(
        parse_one("qa"),
        BrowserCommand::Quit {
            save: false,
            force: false
        }
    );
    assert_eq!(parse_one("wq"), BrowserCommand::SaveAndQuit);
    assert_eq!(
        parse_one("w"),
        BrowserCommand::SessionSave {
            name: None,
            force: false
        }
    );
    assert_eq!(
        parse_one("h"),
        BrowserCommand::Help {
            topic: None,
            target: OpenTarget::Current
        }
    );
    assert_eq!(
        parse_one("undo"),
        BrowserCommand::TabUndo {
            window: false,
            depth: 1
        }
    );
    assert_eq!(
        parse_one("quickmark-save gh"),
        BrowserCommand::QuickmarkAdd {
            name: Some("gh".to_owned()),
            url: None
        }
    );
}

#[test]
fn aliases_pass_trailing_arguments_and_counts() {
    assert_eq!(
        parse_one("w work"),
        BrowserCommand::SessionSave {
            name: Some("work".to_owned()),
            force: false
        }
    );
    assert_eq!(
        parse_with("undo", Some(2)),
        BrowserCommand::TabUndo {
            window: false,
            depth: 2
        }
    );
}

#[test]
fn user_alias_overrides_default_alias() {
    let cfg = with_aliases(&[("w", "stop")]);
    assert_eq!(
        CommandRegistry::new().parse("w", None, URL, &cfg).unwrap(),
        [BrowserCommand::Stop]
    );
}

#[test]
fn user_alias_can_shadow_a_builtin_name() {
    let cfg = with_aliases(&[("reload", "stop")]);
    assert_eq!(
        CommandRegistry::new().parse("reload", None, URL, &cfg).unwrap(),
        [BrowserCommand::Stop]
    );
}

#[test]
fn user_alias_expanding_to_a_chain_appends_arguments_to_last_segment() {
    let cfg = with_aliases(&[("gw", "tab-new ;; open -t")]);
    assert_eq!(
        CommandRegistry::new()
            .parse("gw https://x.test", None, URL, &cfg)
            .unwrap(),
        [
            BrowserCommand::TabNew {
                url: None,
                background: false,
                private: false
            },
            BrowserCommand::Open {
                url: "https://x.test".to_owned(),
                target: OpenTarget::Tab
            },
        ]
    );
}

#[test]
fn user_alias_names_match_case_insensitively_and_nest() {
    let cfg = with_aliases(&[("a1", "a2 -t"), ("a2", "open")]);
    assert_eq!(
        CommandRegistry::new().parse("A1 x", None, URL, &cfg).unwrap(),
        [BrowserCommand::Open {
            url: "x".to_owned(),
            target: OpenTarget::Tab
        }]
    );
}

#[test]
fn mutual_alias_cycle_is_reported() {
    let cfg = with_aliases(&[("ping", "pong"), ("pong", "ping")]);
    assert!(matches!(
        CommandRegistry::new().parse("ping", None, URL, &cfg),
        Err(CommandParseError::AliasCycle(_))
    ));
}

#[test]
fn non_map_aliases_setting_is_ignored() {
    let mut cfg = exact_config();
    cfg.0
        .insert("aliases".to_owned(), SettingValue::String("nope".to_owned()));
    assert_eq!(
        CommandRegistry::new().parse("w", None, URL, &cfg).unwrap(),
        [BrowserCommand::SessionSave {
            name: None,
            force: false
        }]
    );
    assert!(config_aliases(&cfg, URL).is_empty());
}

#[test]
fn config_aliases_returns_the_user_map() {
    let cfg = with_aliases(&[("gh", "open github.com")]);
    let map = config_aliases(&cfg, URL);
    assert_eq!(map.get("gh").map(String::as_str), Some("open github.com"));
    assert!(config_aliases(&MockConfig::default(), URL).is_empty());
}

// --- Name resolution ---

#[test]
fn resolve_exact_names_case_insensitively() {
    let reg = CommandRegistry::new();
    assert_eq!(reg.resolve_name("OPEN", false).as_deref(), Some("open"));
    assert_eq!(reg.resolve_name("  reload ", false).as_deref(), Some("reload"));
    assert_eq!(reg.resolve_name("", true), None);
    assert_eq!(reg.resolve_name("rel", false), None);
}

#[test]
fn resolve_best_match_prefers_shortest_then_alphabetical() {
    let reg = CommandRegistry::new();
    assert_eq!(reg.resolve_name("rel", true).as_deref(), Some("reload"));
    // `tab-new` and `tab-pin` are both 7 characters; ties sort alphabetically.
    assert_eq!(reg.resolve_name("tab-", true).as_deref(), Some("tab-new"));
    assert_eq!(reg.resolve_name("zoom", true).as_deref(), Some("zoom"));
    assert_eq!(reg.resolve_name("zoom-", true).as_deref(), Some("zoom-in"));
    assert_eq!(reg.resolve_name("xyz", true), None);
}

#[test]
fn best_match_runs_prefix_command_when_enabled() {
    let mut cfg = MockConfig::default();
    cfg.0
        .insert("completion.use_best_match".to_owned(), SettingValue::Bool(true));
    let reg = CommandRegistry::new();
    assert_eq!(
        reg.parse("scroll-to-pe 50", None, URL, &cfg).unwrap(),
        [BrowserCommand::ScrollToPerc {
            perc: 50.0,
            horizontal: false
        }]
    );
    assert_eq!(
        reg.parse("qwerty", None, URL, &cfg),
        Err(CommandParseError::UnknownCommand("qwerty".to_owned()))
    );
}

#[test]
fn unknown_command_reports_its_name() {
    assert_eq!(
        parse_all("frobnicate now", None),
        Err(CommandParseError::UnknownCommand("frobnicate".to_owned()))
    );
}

// --- Registry metadata and Lua commands ---

#[test]
fn every_builtin_has_metadata_and_parses() {
    let reg = CommandRegistry::new();
    let all = reg.all_commands();
    assert!(
        all.windows(2).all(|pair| pair[0].name < pair[1].name),
        "sorted and unique"
    );
    for meta in &all {
        assert!(!meta.is_lua, "{}", meta.name);
        assert!(!meta.desc.is_empty(), "{}", meta.name);
        assert!(meta.usage.starts_with(&format!(":{}", meta.name)), "{}", meta.usage);
        assert_eq!(reg.get_meta(&meta.name), Some(meta));
        // The parser must know every listed command; argument errors are fine, unknown names are not.
        let result = reg.parse(&meta.name, None, URL, &exact_config());
        assert!(
            !matches!(result, Err(CommandParseError::UnknownCommand(_))),
            "{} is listed but not parsed",
            meta.name
        );
    }
}

#[test]
fn registry_lists_the_fret_command_set() {
    let reg = CommandRegistry::new();
    for name in [
        "open",
        "reload",
        "back",
        "forward",
        "stop",
        "navigate",
        "scroll",
        "scroll-page",
        "scroll-to-perc",
        "tab-new",
        "tab-close",
        "tab-next",
        "tab-prev",
        "tab-focus",
        "tab-move",
        "tab-pin",
        "tab-mute",
        "tab-select",
        "tab-clone",
        "tab-give",
        "tab-take",
        "tab-only",
        "split",
        "vsplit",
        "split-close",
        "split-focus",
        "quit",
        "mode-enter",
        "mode-leave",
        "hint",
        "search",
        "search-next",
        "search-prev",
        "set-mark",
        "jump-mark",
        "macro-record",
        "macro-run",
        "quickmark-add",
        "quickmark-del",
        "quickmark-load",
        "bookmark-add",
        "bookmark-del",
        "bookmark-load",
        "yank",
        "session-save",
        "session-load",
        "session-delete",
        "download-open",
        "download-cancel",
        "download-clear",
        "downloads",
        "history",
        "settings",
        "messages",
        "version",
        "clear-messages",
        "map",
        "help",
        "plugins",
        "pack-add",
        "pack-update",
        "set",
        "config-cycle",
        "config-unset",
        "config-dict-add",
        "config-dict-remove",
        "config-list-add",
        "config-list-remove",
        "config-write-toml",
        "config-source",
        "bind",
        "unbind",
        "theme",
        "adblock-toggle",
        "adblock-update",
        "zoom",
        "zoom-in",
        "zoom-out",
        "fullscreen",
        "devtools",
        "view-source",
        "screenshot",
        "open-editor",
        "spawn",
        "call-mute",
        "message-info",
        "cmd-set-text",
        "completion-item-focus",
    ] {
        assert!(reg.get_meta(name).is_some(), "missing :{name}");
    }
}

#[test]
fn lua_command_parses_to_custom_lua_with_raw_arguments() {
    let mut reg = CommandRegistry::new();
    reg.register_lua_command("greet", "Say hello");
    assert_eq!(
        reg.parse("greet -t world", None, URL, &exact_config()).unwrap(),
        [BrowserCommand::CustomLua {
            name: "greet".to_owned(),
            args: vec!["-t".to_owned(), "world".to_owned()]
        }]
    );
    let meta = reg.get_meta("greet").unwrap();
    assert!(meta.is_lua);
    assert_eq!(meta.usage, ":greet [args...]");
    assert!(reg.all_commands().iter().any(|m| m.name == "greet"));
}

#[test]
fn lua_command_cannot_shadow_a_builtin() {
    let mut reg = CommandRegistry::new();
    reg.register_lua_command("stop", "Override");
    assert_eq!(
        reg.parse("stop", None, URL, &exact_config()).unwrap(),
        [BrowserCommand::Stop]
    );
}

#[test]
fn lua_command_takes_part_in_best_match_and_unregisters() {
    let mut reg = CommandRegistry::new();
    reg.register_lua_command("zzz-plugin", "Plugin");
    assert_eq!(reg.resolve_name("zzz", true).as_deref(), Some("zzz-plugin"));
    assert!(reg.unregister_lua_command("zzz-plugin"));
    assert!(!reg.unregister_lua_command("zzz-plugin"));
    assert_eq!(reg.resolve_name("zzz", true), None);
}

#[test]
fn chained_commands_mix_builtins_aliases_and_counts() {
    let cfg = with_aliases(&[("top", "scroll top")]);
    assert_eq!(
        CommandRegistry::new()
            .parse("top ;; tab-next ;; zoom-in", Some(2), URL, &cfg)
            .unwrap(),
        [
            BrowserCommand::Scroll {
                direction: ScrollDirection::Top,
                count: 2
            },
            BrowserCommand::TabNext { count: 2 },
            BrowserCommand::ZoomIn { count: 2 },
        ]
    );
}

// --- Nested commands and code keep their own flags ---

#[test]
fn bind_keeps_flags_of_the_bound_command() {
    assert_eq!(
        parse_one("bind --mode insert ,x tab-close --force"),
        BrowserCommand::Bind {
            keys: ",x".to_owned(),
            command: "tab-close --force".to_owned(),
            mode: Mode::Insert,
            pattern: None,
            desc: None
        }
    );
    assert_eq!(
        parse_one("bind - zoom-out"),
        BrowserCommand::Bind {
            keys: "-".to_owned(),
            command: "zoom-out".to_owned(),
            mode: Mode::Normal,
            pattern: None,
            desc: None
        }
    );
    assert_eq!(invalid("bind --mode insert"), "bind requires keys and command");
}

#[test]
fn config_dict_add_value_keeps_flags() {
    assert_eq!(
        parse_one("config-dict-add -u a.test aliases gh open -t https://github.com"),
        BrowserCommand::ConfigDictAdd {
            option: "aliases".to_owned(),
            key: "gh".to_owned(),
            value: "open -t https://github.com".to_owned(),
            pattern: Some("a.test".to_owned())
        }
    );
}

#[test]
fn spawn_program_arguments_keep_flags() {
    assert_eq!(
        parse_one("spawn -b mpv --fs {url}"),
        BrowserCommand::Spawn {
            args: vec!["mpv".to_owned(), "--fs".to_owned(), URL.to_owned()],
            detached: true
        }
    );
}

#[test]
fn lua_code_and_call_arguments_keep_dashes() {
    assert_eq!(
        parse_one("lua x = -y"),
        BrowserCommand::Lua {
            code: "x = -y".to_owned()
        }
    );
    assert_eq!(
        parse_one("lua --call my.fn --verbose"),
        BrowserCommand::LuaCall {
            name: "my.fn".to_owned(),
            args: vec!["--verbose".to_owned()]
        }
    );
}

#[test]
fn placeholders_name_the_host_and_domain_of_the_page() {
    let url = "https://www.news.example.co/a?b";
    assert_eq!(substitute_placeholders("{url:host}", None, url), "www.news.example.co");
    assert_eq!(substitute_placeholders("*.{url:domain}", None, url), "*.example.co");
    assert_eq!(
        substitute_placeholders("{url:domain}", None, "http://127.0.0.1:8765/t"),
        "127.0.0.1"
    );
    assert_eq!(substitute_placeholders("{url:host}", None, "about:blank"), "");
}
