/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Shell-like command tokenizer, command metadata registry, alias expansion, and typed command dispatch.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;

use crate::contract::{ConfigAccess, HintGroup, HintTarget, Mode, OpenTarget, SettingValue, SplitDirection};

const MAX_ALIAS_DEPTH: usize = 8;

/// Scroll direction for `scroll` commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
    Top,
    Bottom,
    PageUp,
    PageDown,
}

/// Focus or move direction for split panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusDirection {
    Left,
    Down,
    Up,
    Right,
    Next,
    Prev,
}

/// Target specification for `tab-focus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabFocusTarget {
    Index(isize),
    FirstUnpinned,
    Last,
    Next,
    Prev,
}

/// Target specification for `tab-move`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabMoveTarget {
    Relative(isize),
    Index(usize),
    Start,
    End,
}

/// Target data for `yank`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YankTarget {
    Url,
    Title,
    Domain,
    Markdown,
    Selection,
    PrettyUrl,
    Inline(String),
}

/// Caret-mode navigation and selection actions emitted by the modal engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaretCommand {
    MoveLeft { count: u32 },
    MoveDown { count: u32 },
    MoveUp { count: u32 },
    MoveRight { count: u32 },
    MoveWordNext { count: u32 },
    MoveWordPrev { count: u32 },
    MoveWordEnd { count: u32 },
    MoveLineStart,
    MoveLineEnd,
    MoveDocStart,
    MoveDocEnd,
    ToggleSelection { line: bool },
    YankSelection,
    FollowLink,
    ClearSelectionOrLeave,
}

/// Typed browser command produced by parsing a command line or keybinding.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserCommand {
    Open {
        url: String,
        target: OpenTarget,
    },
    Reload {
        force: bool,
    },
    Back {
        count: u32,
    },
    Forward {
        count: u32,
    },
    Stop,
    NavigateUp {
        count: u32,
        target: OpenTarget,
    },
    NavigateRoot {
        target: OpenTarget,
    },
    UrlIncDec {
        delta: i64,
        target: OpenTarget,
    },
    Scroll {
        direction: ScrollDirection,
        count: u32,
    },
    ScrollPage {
        dx: f64,
        dy: f64,
    },
    ScrollToPerc {
        perc: f64,
        horizontal: bool,
    },
    ScrollToPx {
        x: Option<f64>,
        y: Option<f64>,
    },
    TabNew {
        url: Option<String>,
        background: bool,
        private: bool,
    },
    TabClose {
        all: bool,
        force: bool,
        index: Option<usize>,
        count: u32,
    },
    TabNext {
        count: u32,
    },
    TabPrev {
        count: u32,
    },
    TabFocus {
        target: TabFocusTarget,
    },
    TabMove {
        target: TabMoveTarget,
    },
    TabPin {
        force: Option<bool>,
    },
    TabMute {
        force: Option<bool>,
    },
    TabSelect {
        query: Option<String>,
    },
    TabUndo {
        window: bool,
        depth: u32,
    },
    TabClone {
        background: bool,
    },
    TabDetach,
    TabGive {
        window: Option<String>,
    },
    TabTake {
        target: Option<String>,
    },
    TabOnly,
    TabUnload {
        index: Option<usize>,
    },
    Split {
        url: Option<String>,
        direction: SplitDirection,
    },
    Vsplit {
        url: Option<String>,
    },
    SplitClose,
    SplitOnly,
    SplitFocus {
        direction: FocusDirection,
    },
    SplitMove {
        direction: FocusDirection,
    },
    WorkspaceSwitch {
        target: String,
    },
    WorkspaceNew {
        name: Option<String>,
    },
    WorkspaceDelete {
        target: Option<String>,
    },
    WorkspaceRename {
        name: Option<String>,
    },
    WorkspaceIcon {
        icon: String,
    },
    WorkspaceColor {
        color: String,
    },
    TabGroupRename {
        name: Option<String>,
    },
    TabGroupIcon {
        icon: Option<String>,
    },
    TabGroupColor {
        color: Option<String>,
    },
    TabGroupToggle,
    TabGroupUngroup,
    ToggleCompact,
    ToggleSidebarCollapsed,
    FocusTabBar,
    WindowNew {
        url: Option<String>,
        private: bool,
    },
    WindowClose,
    Quit {
        save: bool,
        force: bool,
    },
    SaveAndQuit,
    ModeEnter {
        mode: Mode,
        line: bool,
    },
    ModeLeave,
    Hint {
        group: HintGroup,
        target: HintTarget,
        rapid: bool,
    },
    HintFollowNextPrev {
        next: bool,
    },
    FocusInput {
        count: u32,
    },
    CaretAction(CaretCommand),
    Search {
        pattern: String,
        backward: bool,
    },
    SearchNext {
        count: u32,
    },
    SearchPrev {
        count: u32,
    },
    SetMark {
        register: char,
    },
    JumpMark {
        register: char,
    },
    MacroRecord {
        register: Option<char>,
    },
    MacroRun {
        register: char,
        count: u32,
    },
    QuickmarkAdd {
        name: Option<String>,
        url: Option<String>,
    },
    QuickmarkDel {
        name: Option<String>,
        all: bool,
    },
    QuickmarkLoad {
        name: String,
        target: OpenTarget,
    },
    BookmarkAdd {
        url: Option<String>,
        title: Option<String>,
    },
    BookmarkDel {
        url: Option<String>,
        all: bool,
    },
    BookmarkLoad {
        url: String,
        target: OpenTarget,
    },
    Yank {
        target: YankTarget,
        primary: bool,
    },
    PasteOpen {
        target: OpenTarget,
        primary: bool,
    },
    SessionSave {
        name: Option<String>,
        force: bool,
    },
    SessionLoad {
        name: String,
        replace: bool,
    },
    SessionDelete {
        name: String,
    },
    DownloadOpen {
        index: Option<usize>,
    },
    DownloadCancel {
        index: Option<usize>,
        all: bool,
    },
    DownloadClear,
    History {
        target: OpenTarget,
    },
    Bookmarks {
        target: OpenTarget,
    },
    Downloads {
        target: OpenTarget,
    },
    Settings {
        target: OpenTarget,
    },
    Messages {
        target: OpenTarget,
    },
    Version {
        target: OpenTarget,
    },
    ClearMessages,
    Map {
        mode: Option<Mode>,
    },
    Help {
        topic: Option<String>,
        target: OpenTarget,
    },
    Plugins,
    PackAdd {
        spec: String,
    },
    PackUpdate {
        name: Option<String>,
    },
    PackRemove {
        name: String,
    },
    Set {
        option: Option<String>,
        value: Option<String>,
        pattern: Option<String>,
    },
    ConfigCycle {
        option: String,
        values: Vec<String>,
        pattern: Option<String>,
    },
    ConfigUnset {
        option: String,
        pattern: Option<String>,
    },
    ConfigDictAdd {
        option: String,
        key: String,
        value: String,
        pattern: Option<String>,
    },
    ConfigDictRemove {
        option: String,
        key: String,
        pattern: Option<String>,
    },
    ConfigListAdd {
        option: String,
        value: String,
        pattern: Option<String>,
    },
    ConfigListRemove {
        option: String,
        value: String,
        pattern: Option<String>,
    },
    ConfigWriteToml {
        path: Option<String>,
        force: bool,
    },
    ConfigSource {
        path: Option<String>,
    },
    Bind {
        keys: String,
        command: String,
        mode: Mode,
        pattern: Option<String>,
        desc: Option<String>,
    },
    Unbind {
        keys: String,
        mode: Mode,
        pattern: Option<String>,
    },
    Theme {
        name: Option<String>,
    },
    AdblockToggle {
        pattern: Option<String>,
    },
    AdblockUpdate,
    DarkmodeToggle {
        pattern: Option<String>,
    },
    Zoom {
        level: f64,
    },
    ZoomIn {
        count: u32,
    },
    ZoomOut {
        count: u32,
    },
    ResetZoom,
    Fullscreen {
        force: Option<bool>,
    },
    Devtools,
    ViewSource {
        target: OpenTarget,
    },
    Screenshot {
        path: Option<String>,
    },
    OpenEditor,
    Spawn {
        args: Vec<String>,
        detached: bool,
    },
    CallMute,
    PipToggle,
    Lua {
        code: String,
    },
    LuaCall {
        name: String,
        args: Vec<String>,
    },
    CustomLua {
        name: String,
        args: Vec<String>,
    },
    Print {
        text: String,
    },
    MessageInfo {
        text: String,
    },
    /// Internal modal helper emitted by `o`, `O`, `go`, `gO`, `:`, `/`, `?`, `b`, `T`, etc.
    CmdSetText {
        text: String,
        append_space: bool,
    },
    /// Internal command-mode helper emitted by `<Tab>`, `<BackTab>`, `<Ctrl-j>`, `<Ctrl-k>`.
    CompletionFocus {
        next: bool,
        mark: bool,
    },
}

/// Documentation metadata for a registered built-in or Lua command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandMeta {
    pub name: String,
    pub desc: String,
    pub usage: String,
    pub flags: Vec<String>,
    pub is_lua: bool,
}

impl CommandMeta {
    fn builtin(name: &str, desc: &str, usage: &str, flags: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            desc: desc.to_owned(),
            usage: usage.to_owned(),
            flags: flags.iter().map(|s| (*s).to_owned()).collect(),
            is_lua: false,
        }
    }
}

/// Errors produced when tokenizing or parsing a command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandParseError {
    Empty,
    UnterminatedQuote,
    UnknownCommand(String),
    InvalidArguments(String),
    AliasCycle(String),
}

impl fmt::Display for CommandParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty command"),
            Self::UnterminatedQuote => f.write_str("unterminated quote in command"),
            Self::UnknownCommand(name) => write!(f, "unknown command '{name}'"),
            Self::InvalidArguments(msg) => write!(f, "invalid arguments: {msg}"),
            Self::AliasCycle(name) => write!(f, "alias cycle detected while expanding '{name}'"),
        }
    }
}

impl Error for CommandParseError {}

/// Splits a command line on unquoted, unescaped `;;` separators.
pub fn split_chained_commands(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && !in_single {
            current.push(ch);
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            current.push(ch);
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            current.push(ch);
            continue;
        }
        if !in_single && !in_double && ch == ';' && chars.peek() == Some(&';') {
            chars.next();
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_owned());
            }
            current.clear();
            continue;
        }
        current.push(ch);
    }

    let trimmed = current.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_owned());
    }
    parts
}

/// Tokenizes a single command respecting single/double quotes, backslash escapes, and quote concatenation.
pub fn tokenize_command(input: &str) -> Result<Vec<String>, CommandParseError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = input.chars();

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => {
                    if let Some(next) = chars.next() {
                        match next {
                            '"' | '\\' => current.push(next),
                            'n' => current.push('\n'),
                            't' => current.push('\t'),
                            other => {
                                current.push('\\');
                                current.push(other);
                            }
                        }
                    } else {
                        return Err(CommandParseError::UnterminatedQuote);
                    }
                }
                other => current.push(other),
            }
            continue;
        }
        match ch {
            '\'' => {
                in_single = true;
                has_token = true;
            }
            '"' => {
                in_double = true;
                has_token = true;
            }
            '\\' => {
                has_token = true;
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            c if c.is_whitespace() => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            other => {
                current.push(other);
                has_token = true;
            }
        }
    }

    if in_single || in_double {
        return Err(CommandParseError::UnterminatedQuote);
    }
    if has_token {
        tokens.push(current);
    }
    Ok(tokens)
}

#[derive(Default)]
struct ParsedFlags {
    tab: bool,
    bg: bool,
    window: bool,
    private: bool,
    rapid: bool,
    force: bool,
    all: bool,
    line: bool,
    call: bool,
    horizontal: bool,
    save: bool,
    no_mark: bool,
    pattern: Option<String>,
    mode: Option<Mode>,
    positional: Vec<String>,
}

fn parse_flags(tokens: &[String]) -> Result<ParsedFlags, CommandParseError> {
    let mut flags = ParsedFlags::default();
    let mut iter = tokens.iter();
    let mut stop_flags = false;

    while let Some(tok) = iter.next() {
        if stop_flags || !tok.starts_with('-') || tok == "-" {
            flags.positional.push(tok.clone());
            continue;
        }
        match tok.as_str() {
            "--" => stop_flags = true,
            "-t" | "--tab" => flags.tab = true,
            "-b" | "--bg" | "--background" => flags.bg = true,
            "-w" | "--window" => flags.window = true,
            "-p" | "--private" => flags.private = true,
            "-r" | "--rapid" => flags.rapid = true,
            "-f" | "--force" => flags.force = true,
            "--all" => flags.all = true,
            "--line" => flags.line = true,
            "--call" => flags.call = true,
            "--horizontal" => flags.horizontal = true,
            "-s" | "--save" => flags.save = true,
            "--no-mark" => flags.no_mark = true,
            "-u" | "--pattern" => {
                let pat = iter
                    .next()
                    .ok_or_else(|| CommandParseError::InvalidArguments("missing value for -u".to_owned()))?;
                flags.pattern = Some(pat.clone());
            }
            "--mode" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CommandParseError::InvalidArguments("missing value for --mode".to_owned()))?;
                let mode = Mode::from_name(raw)
                    .ok_or_else(|| CommandParseError::InvalidArguments(format!("unknown mode '{raw}'")))?;
                flags.mode = Some(mode);
            }
            _ => {
                // Treat negative numbers like `-1` or `-0.5` as positional values.
                if tok.parse::<f64>().is_ok() {
                    flags.positional.push(tok.clone());
                } else {
                    return Err(CommandParseError::InvalidArguments(format!("unknown flag '{tok}'")));
                }
            }
        }
    }
    Ok(flags)
}

/// Parses leading flags and the first `fixed` positionals, and returns the remaining tokens verbatim so that a nested
/// command or code keeps its own flags (`bind ,x tab-close --force`, `cmd-set-text -s :open -t`).
fn parse_flags_then_rest(tokens: &[String], fixed: usize) -> Result<(ParsedFlags, &[String]), CommandParseError> {
    let mut seen = 0;
    let mut end = 0;
    while end < tokens.len() {
        let tok = tokens[end].as_str();
        if tok.len() > 1 && tok.starts_with('-') && tok.parse::<f64>().is_err() {
            end += if matches!(tok, "-u" | "--pattern" | "--mode") {
                2
            } else {
                1
            };
        } else if seen < fixed {
            seen += 1;
            end += 1;
        } else {
            break;
        }
    }
    let end = end.min(tokens.len());
    Ok((parse_flags(&tokens[..end])?, &tokens[end..]))
}

fn open_target_from_flags(flags: &ParsedFlags) -> OpenTarget {
    if flags.private {
        OpenTarget::Private
    } else if flags.window {
        OpenTarget::Window
    } else if flags.bg {
        OpenTarget::TabBg
    } else if flags.tab {
        OpenTarget::Tab
    } else {
        OpenTarget::Current
    }
}

fn substitute_placeholders(raw: &str, count: Option<u32>, url: &str) -> String {
    let count_str = count.map(|c| c.to_string()).unwrap_or_default();
    let host = url_host(url);
    raw.replace("{count}", &count_str)
        .replace("{url:pretty}", url)
        .replace("{url:host}", host)
        .replace("{url:domain}", url_domain(host))
        .replace("{url}", url)
}

fn url_host(url: &str) -> &str {
    let Some((_, rest)) = url.split_once("://") else {
        return "";
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    host_port.split(':').next().unwrap_or(host_port)
}

/// The host without its subdomains: its last two labels.
/// shortcut: no public suffix list, so a host under `co.uk` gives `co.uk`; use one when domains like these matter.
fn url_domain(host: &str) -> &str {
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return host;
    }
    match host.rmatch_indices('.').nth(1) {
        Some((dot, _)) => &host[dot + 1..],
        None => host,
    }
}

fn parse_focus_direction(raw: &str) -> Option<FocusDirection> {
    match raw.to_ascii_lowercase().as_str() {
        "left" | "h" => Some(FocusDirection::Left),
        "down" | "j" => Some(FocusDirection::Down),
        "up" | "k" => Some(FocusDirection::Up),
        "right" | "l" => Some(FocusDirection::Right),
        "next" => Some(FocusDirection::Next),
        "prev" | "previous" => Some(FocusDirection::Prev),
        _ => None,
    }
}

fn parse_hint_group(raw: &str) -> HintGroup {
    match raw.to_ascii_lowercase().as_str() {
        "all" => HintGroup::All,
        "links" | "link" => HintGroup::Links,
        "inputs" | "input" => HintGroup::Inputs,
        "images" | "image" => HintGroup::Images,
        "media" => HintGroup::Media,
        other => HintGroup::Custom(other.to_owned()),
    }
}

fn parse_hint_target(raw: &str) -> HintTarget {
    match raw.to_ascii_lowercase().as_str() {
        "normal" | "current" => HintTarget::Normal,
        "tab" | "tab-fg" => HintTarget::Tab,
        "tab-bg" | "bg" => HintTarget::TabBg,
        "tab-fg-only" => HintTarget::TabFg,
        "window" => HintTarget::Window,
        "private" => HintTarget::Private,
        "yank" => HintTarget::Yank,
        "yank-primary" => HintTarget::YankPrimary,
        "download" => HintTarget::Download,
        "hover" => HintTarget::Hover,
        "right-click" | "context" => HintTarget::RightClick,
        "delete" => HintTarget::Delete,
        "hide" => HintTarget::Hide,
        "inspect" => HintTarget::Inspect,
        _ => HintTarget::Normal,
    }
}

/// Command metadata registry, alias resolver, and parser for built-in and Lua commands.
#[derive(Clone, Debug)]
pub struct CommandRegistry {
    builtins: BTreeMap<String, CommandMeta>,
    lua_commands: BTreeMap<String, CommandMeta>,
    default_aliases: HashMap<String, String>,
}

impl Default for CommandRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandRegistry {
    pub fn new() -> Self {
        let mut builtins = BTreeMap::new();
        for meta in builtin_command_metadata() {
            builtins.insert(meta.name.clone(), meta);
        }
        let mut default_aliases = HashMap::new();
        for (alias, expansion) in [
            ("q", "quit"),
            ("qa", "quit"),
            ("wq", "save-and-quit"),
            ("w", "session-save"),
            ("h", "help"),
            ("undo", "tab-undo"),
            ("quickmark-save", "quickmark-add"),
        ] {
            default_aliases.insert(alias.to_owned(), expansion.to_owned());
        }
        Self {
            builtins,
            lua_commands: BTreeMap::new(),
            default_aliases,
        }
    }

    pub fn register_lua_command(&mut self, name: impl Into<String>, desc: impl Into<String>) {
        let name = name.into();
        let meta = CommandMeta {
            name: name.clone(),
            desc: desc.into(),
            usage: format!(":{name} [args...]"),
            flags: Vec::new(),
            is_lua: true,
        };
        self.lua_commands.insert(name, meta);
    }

    pub fn unregister_lua_command(&mut self, name: &str) -> bool {
        self.lua_commands.remove(name).is_some()
    }

    pub fn all_commands(&self) -> Vec<CommandMeta> {
        let mut out: Vec<CommandMeta> = self
            .builtins
            .values()
            .chain(self.lua_commands.values())
            .cloned()
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn get_meta(&self, name: &str) -> Option<&CommandMeta> {
        self.builtins.get(name).or_else(|| self.lua_commands.get(name))
    }

    /// Resolves exact command names first, then shortest prefix match when `use_best_match` is enabled.
    pub fn resolve_name(&self, raw: &str, use_best_match: bool) -> Option<String> {
        let query = raw.trim().to_ascii_lowercase();
        if query.is_empty() {
            return None;
        }
        if self.builtins.contains_key(&query) || self.lua_commands.contains_key(&query) {
            return Some(query);
        }
        if !use_best_match {
            return None;
        }
        self.builtins
            .keys()
            .chain(self.lua_commands.keys())
            .filter(|name| name.starts_with(&query))
            .min_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)))
            .cloned()
    }

    fn lookup_alias(&self, name: &str, config: &dyn ConfigAccess, url: &str) -> Option<String> {
        let setting = config.get_for_url("aliases", url).or_else(|| config.get("aliases"));
        if let Some(map) = setting.as_ref().and_then(|value| value.as_string_map())
            && let Some(expansion) = map.get(name)
        {
            return Some(expansion.clone());
        }
        self.default_aliases.get(name).cloned()
    }

    /// Parses a full command line (supporting `;;` chaining, aliases, flags, `{count}`, and best-match).
    pub fn parse(
        &self,
        input: &str,
        count: Option<u32>,
        url: &str,
        config: &dyn ConfigAccess,
    ) -> Result<Vec<BrowserCommand>, CommandParseError> {
        let trimmed = input.trim().strip_prefix(':').unwrap_or(input.trim());
        if trimmed.is_empty() {
            return Err(CommandParseError::Empty);
        }
        let use_best_match = config
            .get_for_url("completion.use_best_match", url)
            .or_else(|| config.get("completion.use_best_match"))
            .and_then(|value| value.as_bool())
            .unwrap_or(true);

        let mut commands = Vec::new();
        for segment in split_chained_commands(trimmed) {
            self.parse_segment(&segment, count, url, config, use_best_match, 0, &mut commands)?;
        }
        if commands.is_empty() {
            return Err(CommandParseError::Empty);
        }
        Ok(commands)
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_segment(
        &self,
        segment: &str,
        count: Option<u32>,
        url: &str,
        config: &dyn ConfigAccess,
        use_best_match: bool,
        depth: usize,
        out: &mut Vec<BrowserCommand>,
    ) -> Result<(), CommandParseError> {
        let raw_segment = segment.trim().strip_prefix(':').unwrap_or(segment.trim());
        if raw_segment.is_empty() {
            return Ok(());
        }
        // Special handling for `cmd-set-text` so `{url:pretty}` stays intact as a placeholder or expands directly.
        let tokens = tokenize_command(raw_segment)?;
        if tokens.is_empty() {
            return Ok(());
        }
        let first = tokens[0].to_ascii_lowercase();

        // Expand configured and default aliases before prefix resolution.
        if let Some(expansion) = self.lookup_alias(&first, config, url) {
            if depth >= MAX_ALIAS_DEPTH {
                return Err(CommandParseError::AliasCycle(first));
            }
            let rest = &tokens[1..];
            let expanded_segments = split_chained_commands(&expansion);
            let total = expanded_segments.len();
            for (idx, sub) in expanded_segments.into_iter().enumerate() {
                let mut combined = sub;
                if idx + 1 == total && !rest.is_empty() {
                    combined.push(' ');
                    combined.push_str(&rest.join(" "));
                }
                self.parse_segment(&combined, count, url, config, use_best_match, depth + 1, out)?;
            }
            return Ok(());
        }

        let substituted: Vec<String> = tokens
            .iter()
            .map(|tok| substitute_placeholders(tok, count, url))
            .collect();
        let raw_name = &substituted[0];
        let args = &substituted[1..];

        // Resolve exact or prefix match.
        let resolved = self
            .resolve_name(raw_name, use_best_match)
            .ok_or_else(|| CommandParseError::UnknownCommand(raw_name.clone()))?;

        if self.lua_commands.contains_key(&resolved) && !self.builtins.contains_key(&resolved) {
            out.push(BrowserCommand::CustomLua {
                name: resolved,
                args: args.to_vec(),
            });
            return Ok(());
        }

        let cmd = self.build_builtin(&resolved, args, count)?;
        out.push(cmd);
        Ok(())
    }

    fn build_builtin(
        &self,
        name: &str,
        args: &[String],
        count: Option<u32>,
    ) -> Result<BrowserCommand, CommandParseError> {
        let effective_count = count.unwrap_or(1).max(1);
        Ok(match name {
            "open" => {
                let flags = parse_flags(args)?;
                let target = open_target_from_flags(&flags);
                BrowserCommand::Open {
                    url: flags.positional.join(" "),
                    target,
                }
            }
            "reload" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Reload { force: flags.force }
            }
            "back" => {
                let flags = parse_flags(args)?;
                let n = flags
                    .positional
                    .first()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(effective_count);
                BrowserCommand::Back { count: n }
            }
            "forward" => {
                let flags = parse_flags(args)?;
                let n = flags
                    .positional
                    .first()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(effective_count);
                BrowserCommand::Forward { count: n }
            }
            "stop" => BrowserCommand::Stop,
            "navigate" => {
                let flags = parse_flags(args)?;
                let target = open_target_from_flags(&flags);
                let sub = flags
                    .positional
                    .first()
                    .map(|s| s.to_ascii_lowercase())
                    .ok_or_else(|| CommandParseError::InvalidArguments("navigate requires a direction".to_owned()))?;
                match sub.as_str() {
                    "up" => BrowserCommand::NavigateUp {
                        count: effective_count,
                        target,
                    },
                    "root" => BrowserCommand::NavigateRoot { target },
                    "increment" => BrowserCommand::UrlIncDec {
                        delta: i64::from(effective_count),
                        target,
                    },
                    "decrement" => BrowserCommand::UrlIncDec {
                        delta: -i64::from(effective_count),
                        target,
                    },
                    "next" => BrowserCommand::HintFollowNextPrev { next: true },
                    "prev" => BrowserCommand::HintFollowNextPrev { next: false },
                    other => {
                        return Err(CommandParseError::InvalidArguments(format!(
                            "unknown navigate target '{other}'"
                        )));
                    }
                }
            }
            "navigate-up" => {
                let flags = parse_flags(args)?;
                BrowserCommand::NavigateUp {
                    count: effective_count,
                    target: open_target_from_flags(&flags),
                }
            }
            "navigate-root" => {
                let flags = parse_flags(args)?;
                BrowserCommand::NavigateRoot {
                    target: open_target_from_flags(&flags),
                }
            }
            "url-inc" => {
                let flags = parse_flags(args)?;
                let delta = flags
                    .positional
                    .first()
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(i64::from(effective_count));
                BrowserCommand::UrlIncDec {
                    delta,
                    target: open_target_from_flags(&flags),
                }
            }
            "url-dec" => {
                let flags = parse_flags(args)?;
                let delta = flags
                    .positional
                    .first()
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(i64::from(effective_count));
                BrowserCommand::UrlIncDec {
                    delta: -delta,
                    target: open_target_from_flags(&flags),
                }
            }
            "scroll" => {
                let dir_str = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                let direction = match dir_str.as_str() {
                    "up" => ScrollDirection::Up,
                    "down" => ScrollDirection::Down,
                    "left" => ScrollDirection::Left,
                    "right" => ScrollDirection::Right,
                    "top" => ScrollDirection::Top,
                    "bottom" => ScrollDirection::Bottom,
                    "page-up" => ScrollDirection::PageUp,
                    "page-down" => ScrollDirection::PageDown,
                    other => {
                        return Err(CommandParseError::InvalidArguments(format!(
                            "invalid scroll direction '{other}'"
                        )));
                    }
                };
                BrowserCommand::Scroll {
                    direction,
                    count: effective_count,
                }
            }
            "scroll-page" => {
                let flags = parse_flags(args)?;
                let dx = flags
                    .positional
                    .first()
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let dy = flags
                    .positional
                    .get(1)
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(0.0);
                BrowserCommand::ScrollPage {
                    dx: dx * f64::from(effective_count),
                    dy: dy * f64::from(effective_count),
                }
            }
            "scroll-to-perc" => {
                let flags = parse_flags(args)?;
                let perc = if let Some(c) = count {
                    f64::from(c)
                } else if let Some(arg) = flags.positional.first() {
                    arg.parse::<f64>()
                        .map_err(|_| CommandParseError::InvalidArguments(format!("invalid percentage '{arg}'")))?
                } else {
                    100.0
                };
                BrowserCommand::ScrollToPerc {
                    perc,
                    horizontal: flags.horizontal,
                }
            }
            "scroll-to-px" => {
                let flags = parse_flags(args)?;
                let x = flags.positional.first().and_then(|s| s.parse::<f64>().ok());
                let y = flags.positional.get(1).and_then(|s| s.parse::<f64>().ok());
                BrowserCommand::ScrollToPx { x, y }
            }
            "tab-new" => {
                let flags = parse_flags(args)?;
                let url = (!flags.positional.is_empty()).then(|| flags.positional.join(" "));
                BrowserCommand::TabNew {
                    url,
                    background: flags.bg,
                    private: flags.private,
                }
            }
            "tab-close" => {
                let flags = parse_flags(args)?;
                let index = flags.positional.first().and_then(|s| s.parse::<usize>().ok());
                BrowserCommand::TabClose {
                    all: flags.all,
                    force: flags.force,
                    index,
                    count: effective_count,
                }
            }
            "tab-next" => BrowserCommand::TabNext { count: effective_count },
            "tab-prev" => BrowserCommand::TabPrev { count: effective_count },
            "tab-focus" => {
                let target = match args.first().map(|s| s.to_ascii_lowercase()).as_deref() {
                    Some("last") => TabFocusTarget::Last,
                    Some("next") => TabFocusTarget::Next,
                    Some("prev") => TabFocusTarget::Prev,
                    Some("first-unpinned") => TabFocusTarget::FirstUnpinned,
                    Some(raw) => {
                        let idx = raw
                            .parse::<isize>()
                            .map_err(|_| CommandParseError::InvalidArguments(format!("invalid tab index '{raw}'")))?;
                        TabFocusTarget::Index(idx)
                    }
                    None => TabFocusTarget::Index(count.map_or(1, |c| c as isize)),
                };
                BrowserCommand::TabFocus { target }
            }
            "tab-move" => {
                let target = match args.first().map(|s| s.as_str()) {
                    None => TabMoveTarget::Index(count.map_or(0, |c| c as usize)),
                    Some("+") => TabMoveTarget::Relative(effective_count as isize),
                    Some("-") => TabMoveTarget::Relative(-(effective_count as isize)),
                    Some("start") => TabMoveTarget::Start,
                    Some("end") => TabMoveTarget::End,
                    Some(raw) if raw.starts_with('+') || raw.starts_with('-') => {
                        let delta = raw
                            .parse::<isize>()
                            .map_err(|_| CommandParseError::InvalidArguments(format!("invalid tab move '{raw}'")))?;
                        TabMoveTarget::Relative(delta)
                    }
                    Some(raw) => {
                        let idx = raw
                            .parse::<usize>()
                            .map_err(|_| CommandParseError::InvalidArguments(format!("invalid tab move '{raw}'")))?;
                        TabMoveTarget::Index(idx)
                    }
                };
                BrowserCommand::TabMove { target }
            }
            "tab-pin" => {
                let force = args.first().and_then(|s| match s.as_str() {
                    "on" | "true" => Some(true),
                    "off" | "false" => Some(false),
                    _ => None,
                });
                BrowserCommand::TabPin { force }
            }
            "tab-mute" => {
                let force = args.first().and_then(|s| match s.as_str() {
                    "on" | "true" => Some(true),
                    "off" | "false" => Some(false),
                    _ => None,
                });
                BrowserCommand::TabMute { force }
            }
            "tab-select" => {
                let query = (!args.is_empty()).then(|| args.join(" "));
                BrowserCommand::TabSelect { query }
            }
            "tab-undo" => {
                let flags = parse_flags(args)?;
                let depth = flags
                    .positional
                    .first()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(effective_count);
                BrowserCommand::TabUndo {
                    window: flags.window,
                    depth,
                }
            }
            "tab-clone" => {
                let flags = parse_flags(args)?;
                BrowserCommand::TabClone { background: flags.bg }
            }
            "tab-detach" => BrowserCommand::TabDetach,
            "tab-give" => {
                let window = (!args.is_empty()).then(|| args.join(" "));
                BrowserCommand::TabGive { window }
            }
            "tab-take" => {
                let target = (!args.is_empty()).then(|| args.join(" "));
                BrowserCommand::TabTake { target }
            }
            "tab-only" => BrowserCommand::TabOnly,
            "tab-unload" => {
                let index = args.first().and_then(|s| s.parse::<usize>().ok());
                BrowserCommand::TabUnload { index }
            }
            "split" => {
                let flags = parse_flags(args)?;
                let url = (!flags.positional.is_empty()).then(|| flags.positional.join(" "));
                BrowserCommand::Split {
                    url,
                    direction: SplitDirection::Vertical,
                }
            }
            "vsplit" => {
                let flags = parse_flags(args)?;
                let url = (!flags.positional.is_empty()).then(|| flags.positional.join(" "));
                BrowserCommand::Vsplit { url }
            }
            "split-close" => BrowserCommand::SplitClose,
            "split-only" => BrowserCommand::SplitOnly,
            "split-focus" => {
                let raw = args
                    .first()
                    .ok_or_else(|| CommandParseError::InvalidArguments("split-focus requires direction".to_owned()))?;
                let direction = parse_focus_direction(raw)
                    .ok_or_else(|| CommandParseError::InvalidArguments(format!("invalid direction '{raw}'")))?;
                BrowserCommand::SplitFocus { direction }
            }
            "split-move" => {
                let raw = args
                    .first()
                    .ok_or_else(|| CommandParseError::InvalidArguments("split-move requires direction".to_owned()))?;
                let direction = parse_focus_direction(raw)
                    .ok_or_else(|| CommandParseError::InvalidArguments(format!("invalid direction '{raw}'")))?;
                BrowserCommand::SplitMove { direction }
            }
            "workspace-switch" => {
                let target = args
                    .first()
                    .cloned()
                    .or_else(|| count.map(|c| c.to_string()))
                    .ok_or_else(|| {
                        CommandParseError::InvalidArguments("workspace-switch requires target".to_owned())
                    })?;
                BrowserCommand::WorkspaceSwitch { target }
            }
            "workspace-new" => BrowserCommand::WorkspaceNew {
                name: (!args.is_empty()).then(|| args.join(" ")),
            },
            "workspace-delete" | "workspace-del" | "workspace-close" => BrowserCommand::WorkspaceDelete {
                target: (!args.is_empty())
                    .then(|| args.join(" "))
                    .or_else(|| count.map(|c| c.to_string())),
            },
            "workspace-rename" => BrowserCommand::WorkspaceRename {
                name: (!args.is_empty()).then(|| args.join(" ")),
            },
            "workspace-icon" => BrowserCommand::WorkspaceIcon { icon: args.join(" ") },
            "workspace-color" => {
                let color = args.first().cloned().ok_or_else(|| {
                    CommandParseError::InvalidArguments("workspace-color requires a color or #hex".to_owned())
                })?;
                BrowserCommand::WorkspaceColor { color }
            }
            "tab-group-rename" => BrowserCommand::TabGroupRename {
                name: (!args.is_empty()).then(|| args.join(" ")),
            },
            "tab-group-icon" => BrowserCommand::TabGroupIcon {
                icon: (!args.is_empty()).then(|| args.join(" ")),
            },
            "tab-group-color" => BrowserCommand::TabGroupColor {
                color: args.first().cloned(),
            },
            "tab-group-toggle" => BrowserCommand::TabGroupToggle,
            "tab-group-ungroup" => BrowserCommand::TabGroupUngroup,
            "toggle-compact" | "tab-bar-toggle" => BrowserCommand::ToggleCompact,
            "tab-bar-collapse" => BrowserCommand::ToggleSidebarCollapsed,
            "tab-bar-focus" | "sidebar-focus" => BrowserCommand::FocusTabBar,
            "window-new" => {
                let flags = parse_flags(args)?;
                let url = (!flags.positional.is_empty()).then(|| flags.positional.join(" "));
                BrowserCommand::WindowNew {
                    url,
                    private: flags.private,
                }
            }
            "window-close" => BrowserCommand::WindowClose,
            "quit" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Quit {
                    save: flags.save,
                    force: flags.force,
                }
            }
            "save-and-quit" => BrowserCommand::SaveAndQuit,
            "mode-enter" => {
                let flags = parse_flags(args)?;
                let raw_mode = flags
                    .positional
                    .first()
                    .ok_or_else(|| CommandParseError::InvalidArguments("mode-enter requires a mode".to_owned()))?;
                let mode = Mode::from_name(raw_mode)
                    .ok_or_else(|| CommandParseError::InvalidArguments(format!("unknown mode '{raw_mode}'")))?;
                BrowserCommand::ModeEnter { mode, line: flags.line }
            }
            "mode-leave" => BrowserCommand::ModeLeave,
            "hint" => {
                let flags = parse_flags(args)?;
                let group = flags
                    .positional
                    .first()
                    .map(|s| parse_hint_group(s))
                    .unwrap_or(HintGroup::All);
                let target = flags
                    .positional
                    .get(1)
                    .map(|s| parse_hint_target(s))
                    .unwrap_or(HintTarget::Normal);
                BrowserCommand::Hint {
                    group,
                    target,
                    rapid: flags.rapid,
                }
            }
            "follow-next" => BrowserCommand::HintFollowNextPrev { next: true },
            "follow-prev" => BrowserCommand::HintFollowNextPrev { next: false },
            "focus-input" => BrowserCommand::FocusInput { count: effective_count },
            "caret-move" => {
                let dir = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                let action = match dir.as_str() {
                    "left" => CaretCommand::MoveLeft { count: effective_count },
                    "down" => CaretCommand::MoveDown { count: effective_count },
                    "up" => CaretCommand::MoveUp { count: effective_count },
                    "right" => CaretCommand::MoveRight { count: effective_count },
                    "word-next" => CaretCommand::MoveWordNext { count: effective_count },
                    "word-prev" => CaretCommand::MoveWordPrev { count: effective_count },
                    "word-end" => CaretCommand::MoveWordEnd { count: effective_count },
                    "line-start" => CaretCommand::MoveLineStart,
                    "line-end" => CaretCommand::MoveLineEnd,
                    "doc-start" => CaretCommand::MoveDocStart,
                    "doc-end" => CaretCommand::MoveDocEnd,
                    other => {
                        return Err(CommandParseError::InvalidArguments(format!(
                            "unknown caret motion '{other}'"
                        )));
                    }
                };
                BrowserCommand::CaretAction(action)
            }
            "caret-toggle-selection" => {
                let flags = parse_flags(args)?;
                BrowserCommand::CaretAction(CaretCommand::ToggleSelection { line: flags.line })
            }
            "caret-yank" => BrowserCommand::CaretAction(CaretCommand::YankSelection),
            "caret-follow" => BrowserCommand::CaretAction(CaretCommand::FollowLink),
            "caret-escape" => BrowserCommand::CaretAction(CaretCommand::ClearSelectionOrLeave),
            "search" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Search {
                    pattern: flags.positional.join(" "),
                    backward: flags.bg,
                }
            }
            "search-next" => BrowserCommand::SearchNext { count: effective_count },
            "search-prev" => BrowserCommand::SearchPrev { count: effective_count },
            "set-mark" => {
                let reg = args
                    .first()
                    .and_then(|s| s.chars().next())
                    .ok_or_else(|| CommandParseError::InvalidArguments("set-mark requires a register".to_owned()))?;
                BrowserCommand::SetMark { register: reg }
            }
            "jump-mark" => {
                let reg = args
                    .first()
                    .and_then(|s| s.chars().next())
                    .ok_or_else(|| CommandParseError::InvalidArguments("jump-mark requires a register".to_owned()))?;
                BrowserCommand::JumpMark { register: reg }
            }
            "macro-record" => {
                let register = args.first().and_then(|s| s.chars().next());
                BrowserCommand::MacroRecord { register }
            }
            "macro-run" => {
                let register = args
                    .first()
                    .and_then(|s| s.chars().next())
                    .ok_or_else(|| CommandParseError::InvalidArguments("macro-run requires a register".to_owned()))?;
                BrowserCommand::MacroRun {
                    register,
                    count: effective_count,
                }
            }
            // Fret order is `<url> <name>`; the no-name prompt prefills the URL and the user types the name.
            "quickmark-add" => BrowserCommand::QuickmarkAdd {
                name: args.last().cloned(),
                url: (args.len() > 1).then(|| args[0].clone()),
            },
            "quickmark-del" => {
                let flags = parse_flags(args)?;
                BrowserCommand::QuickmarkDel {
                    name: flags.positional.first().cloned(),
                    all: flags.all,
                }
            }
            "quickmark-load" => {
                let flags = parse_flags(args)?;
                let name = flags.positional.join(" ");
                if name.is_empty() {
                    return Err(CommandParseError::InvalidArguments(
                        "quickmark-load requires a name".to_owned(),
                    ));
                }
                BrowserCommand::QuickmarkLoad {
                    name,
                    target: open_target_from_flags(&flags),
                }
            }
            "bookmark-add" => BrowserCommand::BookmarkAdd {
                url: args.first().cloned(),
                title: (args.len() > 1).then(|| args[1..].join(" ")),
            },
            "bookmark-del" => {
                let flags = parse_flags(args)?;
                BrowserCommand::BookmarkDel {
                    url: flags.positional.first().cloned(),
                    all: flags.all,
                }
            }
            "bookmark-load" => {
                let flags = parse_flags(args)?;
                let url = flags.positional.join(" ");
                if url.is_empty() {
                    return Err(CommandParseError::InvalidArguments(
                        "bookmark-load requires a URL".to_owned(),
                    ));
                }
                BrowserCommand::BookmarkLoad {
                    url,
                    target: open_target_from_flags(&flags),
                }
            }
            "yank" => {
                let flags = parse_flags(args)?;
                let target = match flags.positional.first().map(|s| s.to_ascii_lowercase()).as_deref() {
                    None | Some("url") => YankTarget::Url,
                    Some("title") => YankTarget::Title,
                    Some("domain") => YankTarget::Domain,
                    Some("markdown") | Some("md") => YankTarget::Markdown,
                    Some("selection") | Some("sel") => YankTarget::Selection,
                    Some("pretty-url") => YankTarget::PrettyUrl,
                    Some(_) => YankTarget::Inline(flags.positional.join(" ")),
                };
                BrowserCommand::Yank {
                    target,
                    primary: flags.private,
                }
            }
            "paste-open" => {
                let flags = parse_flags(args)?;
                BrowserCommand::PasteOpen {
                    target: open_target_from_flags(&flags),
                    primary: flags.private,
                }
            }
            "session-save" => {
                let flags = parse_flags(args)?;
                BrowserCommand::SessionSave {
                    name: flags.positional.first().cloned(),
                    force: flags.force,
                }
            }
            "session-load" => {
                let flags = parse_flags(args)?;
                let name =
                    flags.positional.first().cloned().ok_or_else(|| {
                        CommandParseError::InvalidArguments("session-load requires a name".to_owned())
                    })?;
                BrowserCommand::SessionLoad {
                    name,
                    replace: flags.rapid || flags.force,
                }
            }
            "session-delete" => {
                let name = args
                    .first()
                    .cloned()
                    .ok_or_else(|| CommandParseError::InvalidArguments("session-delete requires a name".to_owned()))?;
                BrowserCommand::SessionDelete { name }
            }
            "download-open" => BrowserCommand::DownloadOpen {
                index: args.first().and_then(|s| s.parse::<usize>().ok()),
            },
            "download-cancel" => {
                let flags = parse_flags(args)?;
                BrowserCommand::DownloadCancel {
                    index: flags.positional.first().and_then(|s| s.parse::<usize>().ok()),
                    all: flags.all,
                }
            }
            "download-clear" => BrowserCommand::DownloadClear,
            "history" => {
                let flags = parse_flags(args)?;
                BrowserCommand::History {
                    target: open_target_from_flags(&flags),
                }
            }
            "bookmarks" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Bookmarks {
                    target: open_target_from_flags(&flags),
                }
            }
            "downloads" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Downloads {
                    target: open_target_from_flags(&flags),
                }
            }
            "settings" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Settings {
                    target: open_target_from_flags(&flags),
                }
            }
            "messages" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Messages {
                    target: open_target_from_flags(&flags),
                }
            }
            "version" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Version {
                    target: open_target_from_flags(&flags),
                }
            }
            "clear-messages" => BrowserCommand::ClearMessages,
            "map" => {
                let flags = parse_flags(args)?;
                let mode = flags
                    .mode
                    .or_else(|| flags.positional.first().and_then(|s| Mode::from_name(s)));
                BrowserCommand::Map { mode }
            }
            "help" => {
                let flags = parse_flags(args)?;
                BrowserCommand::Help {
                    topic: flags.positional.first().cloned(),
                    target: open_target_from_flags(&flags),
                }
            }
            "plugins" => BrowserCommand::Plugins,
            "pack-add" => {
                let spec = args
                    .first()
                    .cloned()
                    .ok_or_else(|| CommandParseError::InvalidArguments("pack-add requires a plugin spec".to_owned()))?;
                BrowserCommand::PackAdd { spec }
            }
            "pack-update" => BrowserCommand::PackUpdate {
                name: args.first().cloned(),
            },
            "pack-remove" => {
                let name = args
                    .first()
                    .cloned()
                    .ok_or_else(|| CommandParseError::InvalidArguments("pack-remove requires a name".to_owned()))?;
                BrowserCommand::PackRemove { name }
            }
            "set" => {
                let flags = parse_flags(args)?;
                // `:set name!` toggles a boolean, as in Fret.
                if let [only] = flags.positional.as_slice()
                    && let Some(option) = only.strip_suffix('!').filter(|name| !name.is_empty())
                {
                    return Ok(BrowserCommand::ConfigCycle {
                        option: option.to_owned(),
                        values: vec!["true".to_owned(), "false".to_owned()],
                        pattern: flags.pattern,
                    });
                }
                let option = flags.positional.first().cloned();
                let value = (flags.positional.len() > 1).then(|| flags.positional[1..].join(" "));
                BrowserCommand::Set {
                    option,
                    value,
                    pattern: flags.pattern,
                }
            }
            "config-cycle" => {
                let flags = parse_flags(args)?;
                let option =
                    flags.positional.first().cloned().ok_or_else(|| {
                        CommandParseError::InvalidArguments("config-cycle requires an option".to_owned())
                    })?;
                BrowserCommand::ConfigCycle {
                    option,
                    values: flags.positional[1..].to_vec(),
                    pattern: flags.pattern,
                }
            }
            "config-unset" => {
                let flags = parse_flags(args)?;
                let option =
                    flags.positional.first().cloned().ok_or_else(|| {
                        CommandParseError::InvalidArguments("config-unset requires an option".to_owned())
                    })?;
                BrowserCommand::ConfigUnset {
                    option,
                    pattern: flags.pattern,
                }
            }
            "config-dict-add" => {
                let (flags, value) = parse_flags_then_rest(args, 2)?;
                if flags.positional.len() < 2 || value.is_empty() {
                    return Err(CommandParseError::InvalidArguments(
                        "config-dict-add requires option, key, and value".to_owned(),
                    ));
                }
                BrowserCommand::ConfigDictAdd {
                    option: flags.positional[0].clone(),
                    key: flags.positional[1].clone(),
                    value: value.join(" "),
                    pattern: flags.pattern,
                }
            }
            "config-dict-remove" => {
                let flags = parse_flags(args)?;
                if flags.positional.len() < 2 {
                    return Err(CommandParseError::InvalidArguments(
                        "config-dict-remove requires option and key".to_owned(),
                    ));
                }
                BrowserCommand::ConfigDictRemove {
                    option: flags.positional[0].clone(),
                    key: flags.positional[1].clone(),
                    pattern: flags.pattern,
                }
            }
            "config-list-add" => {
                let flags = parse_flags(args)?;
                if flags.positional.len() < 2 {
                    return Err(CommandParseError::InvalidArguments(
                        "config-list-add requires option and value".to_owned(),
                    ));
                }
                BrowserCommand::ConfigListAdd {
                    option: flags.positional[0].clone(),
                    value: flags.positional[1..].join(" "),
                    pattern: flags.pattern,
                }
            }
            "config-list-remove" => {
                let flags = parse_flags(args)?;
                if flags.positional.len() < 2 {
                    return Err(CommandParseError::InvalidArguments(
                        "config-list-remove requires option and value".to_owned(),
                    ));
                }
                BrowserCommand::ConfigListRemove {
                    option: flags.positional[0].clone(),
                    value: flags.positional[1..].join(" "),
                    pattern: flags.pattern,
                }
            }
            "config-write-toml" => {
                let flags = parse_flags(args)?;
                BrowserCommand::ConfigWriteToml {
                    path: flags.positional.first().cloned(),
                    force: flags.force,
                }
            }
            "config-source" => BrowserCommand::ConfigSource {
                path: args.first().cloned(),
            },
            "bind" => {
                let (flags, command) = parse_flags_then_rest(args, 1)?;
                if flags.positional.is_empty() || command.is_empty() {
                    return Err(CommandParseError::InvalidArguments(
                        "bind requires keys and command".to_owned(),
                    ));
                }
                BrowserCommand::Bind {
                    keys: flags.positional[0].clone(),
                    command: command.join(" "),
                    mode: flags.mode.unwrap_or(Mode::Normal),
                    pattern: flags.pattern,
                    desc: None,
                }
            }
            "unbind" => {
                let flags = parse_flags(args)?;
                let keys = flags
                    .positional
                    .first()
                    .cloned()
                    .ok_or_else(|| CommandParseError::InvalidArguments("unbind requires keys".to_owned()))?;
                BrowserCommand::Unbind {
                    keys,
                    mode: flags.mode.unwrap_or(Mode::Normal),
                    pattern: flags.pattern,
                }
            }
            "theme" => BrowserCommand::Theme {
                name: args.first().cloned(),
            },
            "adblock-toggle" => {
                let flags = parse_flags(args)?;
                BrowserCommand::AdblockToggle { pattern: flags.pattern }
            }
            "adblock-update" => BrowserCommand::AdblockUpdate,
            "darkmode-toggle" => {
                let flags = parse_flags(args)?;
                BrowserCommand::DarkmodeToggle { pattern: flags.pattern }
            }
            "zoom" => {
                let level = args
                    .first()
                    .ok_or_else(|| CommandParseError::InvalidArguments("zoom requires a percentage".to_owned()))?
                    .trim_end_matches('%')
                    .parse::<f64>()
                    .map_err(|_| CommandParseError::InvalidArguments("invalid zoom percentage".to_owned()))?;
                BrowserCommand::Zoom { level }
            }
            "zoom-in" => BrowserCommand::ZoomIn { count: effective_count },
            "zoom-out" => BrowserCommand::ZoomOut { count: effective_count },
            "reset-zoom" => BrowserCommand::ResetZoom,
            "fullscreen" => {
                let force = args.first().and_then(|s| match s.as_str() {
                    "on" | "true" => Some(true),
                    "off" | "false" => Some(false),
                    _ => None,
                });
                BrowserCommand::Fullscreen { force }
            }
            "devtools" => BrowserCommand::Devtools,
            "view-source" => {
                let flags = parse_flags(args)?;
                BrowserCommand::ViewSource {
                    target: open_target_from_flags(&flags),
                }
            }
            "screenshot" => BrowserCommand::Screenshot {
                path: args.first().cloned(),
            },
            "open-editor" => BrowserCommand::OpenEditor,
            "spawn" => {
                let (flags, program) = parse_flags_then_rest(args, 0)?;
                if program.is_empty() {
                    return Err(CommandParseError::InvalidArguments(
                        "spawn requires a command".to_owned(),
                    ));
                }
                BrowserCommand::Spawn {
                    args: program.to_vec(),
                    detached: flags.bg,
                }
            }
            "call-mute" => BrowserCommand::CallMute,
            "pip-toggle" => BrowserCommand::PipToggle,
            "lua-call" => {
                let target = args
                    .first()
                    .cloned()
                    .ok_or_else(|| CommandParseError::InvalidArguments("lua-call requires an id or name".to_owned()))?;
                BrowserCommand::LuaCall {
                    name: target,
                    args: args[1..].to_vec(),
                }
            }
            "lua" => {
                let (flags, rest) = parse_flags_then_rest(args, 0)?;
                if flags.call {
                    let target = rest.first().cloned().ok_or_else(|| {
                        CommandParseError::InvalidArguments("lua --call requires a function name".to_owned())
                    })?;
                    BrowserCommand::LuaCall {
                        name: target,
                        args: rest[1..].to_vec(),
                    }
                } else {
                    BrowserCommand::Lua { code: rest.join(" ") }
                }
            }
            "print" => BrowserCommand::Print { text: args.join(" ") },
            "message-info" => BrowserCommand::MessageInfo { text: args.join(" ") },
            "cmd-set-text" => {
                let (flags, text) = parse_flags_then_rest(args, 0)?;
                BrowserCommand::CmdSetText {
                    text: text.join(" "),
                    append_space: flags.save,
                }
            }
            "completion-item-focus" => {
                let flags = parse_flags(args)?;
                let next = !matches!(flags.positional.first().map(String::as_str), Some("prev"));
                BrowserCommand::CompletionFocus {
                    next,
                    mark: !flags.no_mark,
                }
            }
            other => return Err(CommandParseError::UnknownCommand(other.to_owned())),
        })
    }
}

/// Evaluates `SettingValue` aliases map helper for external callers inspecting alias expansion.
pub fn config_aliases(config: &dyn ConfigAccess, url: &str) -> BTreeMap<String, String> {
    config
        .get_for_url("aliases", url)
        .or_else(|| config.get("aliases"))
        .and_then(|value| match value {
            SettingValue::StringMap(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

fn builtin_command_metadata() -> Vec<CommandMeta> {
    vec![
        CommandMeta::builtin(
            "open",
            "Open URL or search query",
            ":open [-t|-b|-w|-p] <url>",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin("reload", "Reload current page", ":reload [-f]", &["-f"]),
        CommandMeta::builtin("back", "Go back in history", ":back [count]", &[]),
        CommandMeta::builtin("forward", "Go forward in history", ":forward [count]", &[]),
        CommandMeta::builtin("stop", "Stop loading current page", ":stop", &[]),
        CommandMeta::builtin(
            "navigate",
            "Relative navigation",
            ":navigate <up|root|increment|decrement|next|prev>",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "navigate-up",
            "Navigate up one path segment",
            ":navigate-up [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "navigate-root",
            "Navigate to origin root",
            ":navigate-root [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "url-inc",
            "Increment last number in URL",
            ":url-inc [delta]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "url-dec",
            "Decrement last number in URL",
            ":url-dec [delta]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "scroll",
            "Scroll viewport",
            ":scroll <up|down|left|right|top|bottom|page-up|page-down>",
            &[],
        ),
        CommandMeta::builtin("scroll-page", "Scroll by page fractions", ":scroll-page <dx> <dy>", &[]),
        CommandMeta::builtin(
            "scroll-to-perc",
            "Scroll to percentage",
            ":scroll-to-perc [--horizontal] [perc]",
            &["--horizontal"],
        ),
        CommandMeta::builtin(
            "scroll-to-px",
            "Scroll to pixel coordinates",
            ":scroll-to-px <x> <y>",
            &[],
        ),
        CommandMeta::builtin("tab-new", "Open a new tab", ":tab-new [-b|-p] [url]", &["-b", "-p"]),
        CommandMeta::builtin(
            "tab-close",
            "Close current or specified tab",
            ":tab-close [--all] [-f] [index]",
            &["--all", "-f"],
        ),
        CommandMeta::builtin("tab-next", "Switch to next tab", ":tab-next [count]", &[]),
        CommandMeta::builtin("tab-prev", "Switch to previous tab", ":tab-prev [count]", &[]),
        CommandMeta::builtin(
            "tab-focus",
            "Focus tab by index or last",
            ":tab-focus <index|last|next|prev>",
            &[],
        ),
        CommandMeta::builtin("tab-move", "Move current tab", ":tab-move [+|-|start|end|index]", &[]),
        CommandMeta::builtin("tab-pin", "Pin or unpin current tab", ":tab-pin [on|off]", &[]),
        CommandMeta::builtin("tab-mute", "Mute or unmute current tab", ":tab-mute [on|off]", &[]),
        CommandMeta::builtin("tab-select", "Select tab by query", ":tab-select [query]", &[]),
        CommandMeta::builtin(
            "tab-undo",
            "Reopen closed tab or window",
            ":tab-undo [-w] [depth]",
            &["-w"],
        ),
        CommandMeta::builtin("tab-clone", "Duplicate current tab", ":tab-clone [-b]", &["-b"]),
        CommandMeta::builtin("tab-detach", "Detach current tab into new window", ":tab-detach", &[]),
        CommandMeta::builtin("tab-give", "Move current tab to another or new window", ":tab-give [window]", &[]),
        CommandMeta::builtin(
            "tab-take",
            "Pull a tab from another window into this one",
            ":tab-take [window/tab|query]",
            &[],
        ),
        CommandMeta::builtin("tab-only", "Close all other tabs", ":tab-only", &[]),
        CommandMeta::builtin("split", "Open horizontal split", ":split [url]", &[]),
        CommandMeta::builtin("vsplit", "Open vertical split", ":vsplit [url]", &[]),
        CommandMeta::builtin("split-close", "Close active split pane", ":split-close", &[]),
        CommandMeta::builtin("split-only", "Close all other split panes", ":split-only", &[]),
        CommandMeta::builtin(
            "split-focus",
            "Focus neighboring split pane",
            ":split-focus <left|down|up|right|next|prev>",
            &[],
        ),
        CommandMeta::builtin(
            "split-move",
            "Move active split pane",
            ":split-move <left|down|up|right>",
            &[],
        ),
        CommandMeta::builtin(
            "workspace-switch",
            "Switch active workspace",
            ":workspace-switch <name|index|next|prev>",
            &[],
        ),
        CommandMeta::builtin("workspace-new", "Create a workspace", ":workspace-new [name]", &[]),
        CommandMeta::builtin(
            "workspace-delete",
            "Delete a workspace and move its tabs to a remaining workspace",
            ":workspace-delete [name|index]",
            &[],
        ),
        CommandMeta::builtin(
            "workspace-del",
            "Delete a workspace and move its tabs to a remaining workspace",
            ":workspace-del [name|index]",
            &[],
        ),
        CommandMeta::builtin(
            "workspace-close",
            "Delete a workspace and move its tabs to a remaining workspace",
            ":workspace-close [name|index]",
            &[],
        ),
        CommandMeta::builtin(
            "workspace-rename",
            "Rename the active workspace",
            ":workspace-rename [name]",
            &[],
        ),
        CommandMeta::builtin(
            "workspace-icon",
            "Set the icon of the active workspace",
            ":workspace-icon [icon]",
            &[],
        ),
        CommandMeta::builtin(
            "workspace-color",
            "Set the accent color of the active workspace",
            ":workspace-color <name|#rrggbb>",
            &[],
        ),
        CommandMeta::builtin(
            "tab-group-rename",
            "Rename the focused or active tab group",
            ":tab-group-rename [name]",
            &[],
        ),
        CommandMeta::builtin(
            "tab-group-icon",
            "Set the icon of the focused or active tab group",
            ":tab-group-icon [icon]",
            &[],
        ),
        CommandMeta::builtin(
            "tab-group-color",
            "Set the accent color of the focused or active tab group",
            ":tab-group-color [name|#rrggbb]",
            &[],
        ),
        CommandMeta::builtin(
            "tab-group-toggle",
            "Toggle folding the focused or active tab group",
            ":tab-group-toggle",
            &[],
        ),
        CommandMeta::builtin(
            "tab-group-ungroup",
            "Ungroup tabs in the focused or active tab group",
            ":tab-group-ungroup",
            &[],
        ),
        CommandMeta::builtin(
            "tab-unload",
            "Unload an inactive tab to free memory",
            ":tab-unload [index]",
            &[],
        ),
        CommandMeta::builtin("toggle-compact", "Toggle hiding the tab bar", ":toggle-compact", &[]),
        CommandMeta::builtin("tab-bar-toggle", "Toggle hiding the tab bar", ":tab-bar-toggle", &[]),
        CommandMeta::builtin(
            "tab-bar-collapse",
            "Toggle collapsing the vertical tab bar",
            ":tab-bar-collapse",
            &[],
        ),
        CommandMeta::builtin("tab-bar-focus", "Focus the tab bar", ":tab-bar-focus", &[]),
        CommandMeta::builtin("sidebar-focus", "Focus the tab bar", ":sidebar-focus", &[]),
        CommandMeta::builtin(
            "window-new",
            "Open a new browser window",
            ":window-new [-p] [url]",
            &["-p"],
        ),
        CommandMeta::builtin("window-close", "Close current window", ":window-close", &[]),
        CommandMeta::builtin("quit", "Quit browser", ":quit [-s] [-f]", &["-s", "-f"]),
        CommandMeta::builtin("save-and-quit", "Save session and quit browser", ":save-and-quit", &[]),
        CommandMeta::builtin(
            "mode-enter",
            "Enter modal state",
            ":mode-enter [--line] <mode>",
            &["--line"],
        ),
        CommandMeta::builtin("mode-leave", "Leave current mode to normal", ":mode-leave", &[]),
        CommandMeta::builtin(
            "hint",
            "Start link hinting",
            ":hint [--rapid] [group] [target]",
            &["--rapid"],
        ),
        CommandMeta::builtin("follow-next", "Follow next-page link", ":follow-next", &[]),
        CommandMeta::builtin("follow-prev", "Follow previous-page link", ":follow-prev", &[]),
        CommandMeta::builtin("focus-input", "Focus editable input field", ":focus-input [count]", &[]),
        CommandMeta::builtin("caret-move", "Move caret cursor", ":caret-move <motion>", &[]),
        CommandMeta::builtin(
            "caret-toggle-selection",
            "Toggle caret selection",
            ":caret-toggle-selection [--line]",
            &["--line"],
        ),
        CommandMeta::builtin("caret-yank", "Yank caret selection", ":caret-yank", &[]),
        CommandMeta::builtin("caret-follow", "Follow link at caret", ":caret-follow", &[]),
        CommandMeta::builtin(
            "caret-escape",
            "Clear selection or leave caret mode",
            ":caret-escape",
            &[],
        ),
        CommandMeta::builtin("search", "Search in page", ":search [-b] <pattern>", &["-b"]),
        CommandMeta::builtin(
            "search-next",
            "Repeat search in same direction",
            ":search-next [count]",
            &[],
        ),
        CommandMeta::builtin(
            "search-prev",
            "Repeat search in opposite direction",
            ":search-prev [count]",
            &[],
        ),
        CommandMeta::builtin("set-mark", "Store mark in register", ":set-mark <a-z|A-Z>", &[]),
        CommandMeta::builtin("jump-mark", "Jump to mark register", ":jump-mark <a-z|A-Z|'>", &[]),
        CommandMeta::builtin(
            "macro-record",
            "Start or stop macro recording",
            ":macro-record [reg]",
            &[],
        ),
        CommandMeta::builtin("macro-run", "Replay macro register", ":macro-run <reg|@> [count]", &[]),
        CommandMeta::builtin("quickmark-add", "Add quickmark", ":quickmark-add [url] [name]", &[]),
        CommandMeta::builtin(
            "quickmark-del",
            "Delete quickmark",
            ":quickmark-del [--all] [name]",
            &["--all"],
        ),
        CommandMeta::builtin(
            "quickmark-load",
            "Open quickmark",
            ":quickmark-load [-t|-b|-w|-p] <name>",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin("bookmark-add", "Add bookmark", ":bookmark-add [url] [title]", &[]),
        CommandMeta::builtin(
            "bookmark-del",
            "Delete bookmark",
            ":bookmark-del [--all] [url]",
            &["--all"],
        ),
        CommandMeta::builtin(
            "bookmark-load",
            "Open bookmark",
            ":bookmark-load [-t|-b|-w|-p] <url>",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "yank",
            "Copy page information to clipboard",
            ":yank [-p] [url|title|domain|markdown|selection]",
            &["-p"],
        ),
        CommandMeta::builtin(
            "paste-open",
            "Open URL from clipboard",
            ":paste-open [-t|-b|-w|-p]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "session-save",
            "Save current session",
            ":session-save [-f] [name]",
            &["-f"],
        ),
        CommandMeta::builtin(
            "session-load",
            "Load named session",
            ":session-load [-r] <name>",
            &["-r", "-f"],
        ),
        CommandMeta::builtin("session-delete", "Delete named session", ":session-delete <name>", &[]),
        CommandMeta::builtin("download-open", "Open downloaded file", ":download-open [index]", &[]),
        CommandMeta::builtin(
            "download-cancel",
            "Cancel download",
            ":download-cancel [--all] [index]",
            &["--all"],
        ),
        CommandMeta::builtin("download-clear", "Clear finished downloads", ":download-clear", &[]),
        CommandMeta::builtin(
            "history",
            "Open browsing history",
            ":history [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "bookmarks",
            "Open bookmarks page",
            ":bookmarks [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "downloads",
            "Open downloads page",
            ":downloads [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "settings",
            "Open settings page",
            ":settings [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "messages",
            "Open message log",
            ":messages [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin(
            "version",
            "Open version page",
            ":version [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin("clear-messages", "Clear message log", ":clear-messages", &[]),
        CommandMeta::builtin("map", "List keybindings", ":map [--mode <mode>]", &["--mode"]),
        CommandMeta::builtin("help", "Open help", ":help [-t] [topic]", &["-t", "-b", "-w", "-p"]),
        CommandMeta::builtin("plugins", "List installed Lua plugins", ":plugins", &[]),
        CommandMeta::builtin("pack-add", "Install Lua plugin", ":pack-add <spec>", &[]),
        CommandMeta::builtin("pack-update", "Update Lua plugin(s)", ":pack-update [name]", &[]),
        CommandMeta::builtin("pack-remove", "Remove Lua plugin", ":pack-remove <name>", &[]),
        CommandMeta::builtin(
            "set",
            "Get or set configuration option",
            ":set [-u <pattern>] [option] [value]",
            &["-u"],
        ),
        CommandMeta::builtin(
            "config-cycle",
            "Cycle setting through values",
            ":config-cycle [-u <pattern>] <option> <values...>",
            &["-u"],
        ),
        CommandMeta::builtin(
            "config-unset",
            "Reset setting to default",
            ":config-unset [-u <pattern>] <option>",
            &["-u"],
        ),
        CommandMeta::builtin(
            "config-dict-add",
            "Add entry to map setting",
            ":config-dict-add [-u <pattern>] <option> <key> <value>",
            &["-u"],
        ),
        CommandMeta::builtin(
            "config-dict-remove",
            "Remove entry from map setting",
            ":config-dict-remove [-u <pattern>] <option> <key>",
            &["-u"],
        ),
        CommandMeta::builtin(
            "config-list-add",
            "Append item to list setting",
            ":config-list-add [-u <pattern>] <option> <value>",
            &["-u"],
        ),
        CommandMeta::builtin(
            "config-list-remove",
            "Remove item from list setting",
            ":config-list-remove [-u <pattern>] <option> <value>",
            &["-u"],
        ),
        CommandMeta::builtin(
            "config-write-toml",
            "Write autoconfig TOML",
            ":config-write-toml [-f] [path]",
            &["-f"],
        ),
        CommandMeta::builtin("config-source", "Reload config file", ":config-source [path]", &[]),
        CommandMeta::builtin(
            "bind",
            "Bind key sequence to command",
            ":bind [--mode <m>] [-u <pat>] <keys> <command>",
            &["--mode", "-u"],
        ),
        CommandMeta::builtin(
            "unbind",
            "Unbind key sequence",
            ":unbind [--mode <m>] [-u <pat>] <keys>",
            &["--mode", "-u"],
        ),
        CommandMeta::builtin("theme", "Show or switch chrome theme", ":theme [name]", &[]),
        CommandMeta::builtin(
            "adblock-toggle",
            "Toggle content blocker",
            ":adblock-toggle [-u <pattern>]",
            &["-u"],
        ),
        CommandMeta::builtin("adblock-update", "Update filter lists", ":adblock-update", &[]),
        CommandMeta::builtin(
            "darkmode-toggle",
            "Toggle force dark mode",
            ":darkmode-toggle [-u <pattern>]",
            &["-u"],
        ),
        CommandMeta::builtin("zoom", "Set page zoom percentage", ":zoom <percent>", &[]),
        CommandMeta::builtin("zoom-in", "Increase page zoom", ":zoom-in [count]", &[]),
        CommandMeta::builtin("zoom-out", "Decrease page zoom", ":zoom-out [count]", &[]),
        CommandMeta::builtin("reset-zoom", "Reset page zoom to 100%", ":reset-zoom", &[]),
        CommandMeta::builtin("fullscreen", "Toggle fullscreen window", ":fullscreen [on|off]", &[]),
        CommandMeta::builtin("devtools", "Toggle developer tools", ":devtools", &[]),
        CommandMeta::builtin(
            "view-source",
            "View page source",
            ":view-source [-t|-w]",
            &["-t", "-b", "-w", "-p"],
        ),
        CommandMeta::builtin("screenshot", "Capture viewport screenshot", ":screenshot [path]", &[]),
        CommandMeta::builtin(
            "open-editor",
            "Edit focused field in external editor",
            ":open-editor",
            &[],
        ),
        CommandMeta::builtin("spawn", "Run external process", ":spawn [-b] <cmd> [args...]", &["-b"]),
        CommandMeta::builtin("call-mute", "Toggle call microphone mute", ":call-mute", &[]),
        CommandMeta::builtin("pip-toggle", "Toggle picture-in-picture", ":pip-toggle", &[]),
        CommandMeta::builtin(
            "lua-call",
            "Invoke a registered Lua callback",
            ":lua-call <id|name> [args...]",
            &[],
        ),
        CommandMeta::builtin(
            "lua",
            "Execute Lua code or call Lua command",
            ":lua [--call] <code>",
            &["--call"],
        ),
        CommandMeta::builtin("print", "Print message", ":print <text>", &[]),
        CommandMeta::builtin("message-info", "Show info message", ":message-info <text>", &[]),
        CommandMeta::builtin(
            "cmd-set-text",
            "Enter command mode with preset text",
            ":cmd-set-text [-s] <text>",
            &["-s"],
        ),
        CommandMeta::builtin(
            "completion-item-focus",
            "Move completion selection",
            ":completion-item-focus [--no-mark] <next|prev>",
            &["--no-mark"],
        ),
    ]
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod commands_tests;

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::contract::ResolvedTheme;

    use super::*;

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

    #[test]
    fn tokenize_and_chain_commands() {
        let chain = split_chained_commands(r#"open "https://a.test/x;;y" ;; set foo 'bar baz';; reload -f"#);
        assert_eq!(
            chain,
            vec![r#"open "https://a.test/x;;y""#, "set foo 'bar baz'", "reload -f",]
        );
        let tokens = tokenize_command(r#"bind --mode normal "<Ctrl-k>" "open \"hi there\"""#).unwrap();
        assert_eq!(
            tokens,
            vec!["bind", "--mode", "normal", "<Ctrl-k>", r#"open "hi there""#]
        );
        assert_eq!(
            tokenize_command("open 'unterminated"),
            Err(CommandParseError::UnterminatedQuote)
        );
    }

    #[test]
    fn parse_flags_count_aliases_and_best_match() {
        let reg = CommandRegistry::new();
        let mut cfg = MockConfig::default();
        let mut aliases = BTreeMap::new();
        aliases.insert("gh".to_owned(), "open -t https://github.com".to_owned());
        aliases.insert("loop".to_owned(), "loop".to_owned());
        cfg.0.insert("aliases".to_owned(), SettingValue::StringMap(aliases));

        // Best match prefix resolution.
        assert_eq!(
            reg.parse("rel -f", None, "https://example.com", &cfg).unwrap(),
            vec![BrowserCommand::Reload { force: true }]
        );

        // Disable best match.
        cfg.0
            .insert("completion.use_best_match".to_owned(), SettingValue::Bool(false));
        assert_eq!(
            reg.parse("rel", None, "https://example.com", &cfg),
            Err(CommandParseError::UnknownCommand("rel".to_owned()))
        );
        cfg.0
            .insert("completion.use_best_match".to_owned(), SettingValue::Bool(true));

        // Alias expansion and cycle guard.
        assert_eq!(
            reg.parse("gh", None, "https://example.com", &cfg).unwrap(),
            vec![BrowserCommand::Open {
                url: "https://github.com".to_owned(),
                target: OpenTarget::Tab,
            }]
        );
        assert_eq!(
            reg.parse("loop", None, "https://example.com", &cfg),
            Err(CommandParseError::AliasCycle("loop".to_owned()))
        );

        // Count injection and flags.
        assert_eq!(
            reg.parse("scroll-to-perc", Some(50), "https://example.com", &cfg)
                .unwrap(),
            vec![BrowserCommand::ScrollToPerc {
                perc: 50.0,
                horizontal: false,
            }]
        );
        assert_eq!(
            reg.parse("hint --rapid links tab-bg", None, "https://example.com", &cfg)
                .unwrap(),
            vec![BrowserCommand::Hint {
                group: HintGroup::Links,
                target: HintTarget::TabBg,
                rapid: true,
            }]
        );
        assert_eq!(
            reg.parse(
                "set -u *://example.com/* content.javascript true",
                None,
                "https://example.com",
                &cfg
            )
            .unwrap(),
            vec![BrowserCommand::Set {
                option: Some("content.javascript".to_owned()),
                value: Some("true".to_owned()),
                pattern: Some("*://example.com/*".to_owned()),
            }]
        );
        assert_eq!(
            reg.parse("lua --call my_fn arg1", None, "https://example.com", &cfg)
                .unwrap(),
            vec![BrowserCommand::LuaCall {
                name: "my_fn".to_owned(),
                args: vec!["arg1".to_owned()],
            }]
        );
    }

    #[test]
    fn dynamic_lua_command_registration() {
        let mut reg = CommandRegistry::new();
        let cfg = MockConfig::default();
        reg.register_lua_command("greet-user", "Greet the user");
        assert!(reg.get_meta("greet-user").is_some_and(|m| m.is_lua));
        assert_eq!(
            reg.parse("greet-user world", None, "https://example.com", &cfg)
                .unwrap(),
            vec![BrowserCommand::CustomLua {
                name: "greet-user".to_owned(),
                args: vec!["world".to_owned()],
            }]
        );
        assert!(reg.unregister_lua_command("greet-user"));
        assert!(reg.get_meta("greet-user").is_none());
    }
}
