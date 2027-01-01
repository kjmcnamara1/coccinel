/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Per-mode and URL-pattern-scoped keymap prefix trie with complete Fret default bindings.

use std::collections::{BTreeMap, HashMap};

use crate::contract::{KeyhintEntry, Mode};
use crate::modal::key::{KeyParseError, FretKey, format_key_sequence, parse_key_sequence};

/// Iterative O(N*M) glob matcher supporting `*` (0+ chars) and `?` (1 char).
pub fn glob_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Source layer that installed a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BindingOrigin {
    Default,
    Config,
    Autoconfig,
    Lua,
}

impl BindingOrigin {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Config => "config",
            Self::Autoconfig => "autoconfig",
            Self::Lua => "lua",
        }
    }
}

/// Stored keybinding entry with optional URL glob pattern, description, and origin metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBinding {
    pub mode: Mode,
    pub keys: Vec<FretKey>,
    pub keys_display: String,
    pub command: String,
    pub desc: Option<String>,
    pub pattern: Option<String>,
    pub origin: BindingOrigin,
}

/// Result of resolving a key sequence against a mode trie for a URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookupResult<'a> {
    Exact(&'a KeyBinding),
    Prefix,
    Unbound,
}

#[derive(Clone, Debug, Default)]
struct TrieNode {
    global: Option<KeyBinding>,
    scoped: Vec<KeyBinding>,
    children: BTreeMap<FretKey, TrieNode>,
}

impl TrieNode {
    fn resolve_for_url(&self, url: &str) -> Option<&KeyBinding> {
        self.scoped
            .iter()
            .rev()
            .find(|binding| binding.pattern.as_deref().is_some_and(|pat| glob_matches(pat, url)))
            .or(self.global.as_ref())
    }

    fn has_active_descendant(&self, url: &str) -> bool {
        self.children
            .values()
            .any(|child| child.resolve_for_url(url).is_some() || child.has_active_descendant(url))
    }

    fn collect_continuations<'a>(
        &'a self,
        prefix_keys: &[FretKey],
        url: &str,
        out: &mut Vec<(Vec<FretKey>, &'a KeyBinding)>,
    ) {
        let mut path = prefix_keys.to_vec();
        for (key, child) in &self.children {
            path.push(key.clone());
            if let Some(binding) = child.resolve_for_url(url) {
                out.push((path.clone(), binding));
            }
            child.collect_continuations(&path, url, out);
            path.pop();
        }
    }

    fn collect_all(&self, out: &mut Vec<KeyBinding>) {
        if let Some(binding) = &self.global {
            out.push(binding.clone());
        }
        for binding in &self.scoped {
            out.push(binding.clone());
        }
        for child in self.children.values() {
            child.collect_all(out);
        }
    }
}

/// Per-mode keymap prefix trie supporting URL-pattern overrides and keyhint inspection.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    roots: HashMap<Mode, TrieNode>,
}

impl Keymap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a keymap populated with all default Fret bindings across all 12 modes.
    pub fn with_defaults() -> Self {
        let mut km = Self::new();
        km.install_defaults();
        km
    }

    /// Installs or replaces a keybinding for `mode`.
    /// When `pattern` is `Some`, the binding only applies to URLs matching that glob and overrides global bindings.
    pub fn bind(
        &mut self,
        mode: Mode,
        keys_str: &str,
        command: impl Into<String>,
        desc: Option<String>,
        pattern: Option<String>,
        origin: BindingOrigin,
    ) -> Result<(), KeyParseError> {
        let keys = parse_key_sequence(keys_str)?;
        let keys_display = format_key_sequence(&keys);
        let binding = KeyBinding {
            mode,
            keys: keys.clone(),
            keys_display,
            command: command.into(),
            desc,
            pattern: pattern.clone(),
            origin,
        };
        let mut node = self.roots.entry(mode).or_default();
        for key in keys {
            node = node.children.entry(key).or_default();
        }
        if let Some(pat) = pattern {
            node.scoped
                .retain(|existing| existing.pattern.as_deref() != Some(pat.as_str()));
            node.scoped.push(binding);
        } else {
            node.global = Some(binding);
        }
        Ok(())
    }

    /// Removes a keybinding for `mode`. When `pattern` is `None`, removes the global binding.
    pub fn unbind(&mut self, mode: Mode, keys_str: &str, pattern: Option<&str>) -> Result<bool, KeyParseError> {
        let keys = parse_key_sequence(keys_str)?;
        let Some(mut node) = self.roots.get_mut(&mode) else {
            return Ok(false);
        };
        for key in keys {
            let Some(next) = node.children.get_mut(&key) else {
                return Ok(false);
            };
            node = next;
        }
        if let Some(pat) = pattern {
            let before = node.scoped.len();
            node.scoped.retain(|existing| existing.pattern.as_deref() != Some(pat));
            Ok(node.scoped.len() != before)
        } else {
            Ok(node.global.take().is_some())
        }
    }

    /// Applies a config map of `keys -> command` for a mode. An empty command unbinds the sequence.
    pub fn apply_config_bindings(&mut self, mode: Mode, bindings: &BTreeMap<String, String>, origin: BindingOrigin) {
        for (keys, command) in bindings {
            if command.trim().is_empty() {
                let _ = self.unbind(mode, keys, None);
            } else {
                let _ = self.bind(mode, keys, command.clone(), None, None, origin);
            }
        }
    }

    /// Looks up `seq` in `mode` for `url`, preferring the latest matching URL-scoped binding over global.
    pub fn lookup(&self, mode: Mode, seq: &[FretKey], url: &str) -> LookupResult<'_> {
        if seq.is_empty() {
            return LookupResult::Unbound;
        }
        let Some(mut node) = self.roots.get(&mode) else {
            return LookupResult::Unbound;
        };
        for key in seq {
            let Some(next) = node.children.get(key) else {
                return LookupResult::Unbound;
            };
            node = next;
        }
        if let Some(binding) = node.resolve_for_url(url) {
            LookupResult::Exact(binding)
        } else if node.has_active_descendant(url) {
            LookupResult::Prefix
        } else {
            LookupResult::Unbound
        }
    }

    /// Returns sorted keyhint continuations under `prefix` for `url`, filtering out `blacklist` globs.
    pub fn continuations(
        &self,
        mode: Mode,
        prefix: &[FretKey],
        url: &str,
        blacklist: &[String],
    ) -> Vec<KeyhintEntry> {
        let Some(mut node) = self.roots.get(&mode) else {
            return Vec::new();
        };
        for key in prefix {
            let Some(next) = node.children.get(key) else {
                return Vec::new();
            };
            node = next;
        }
        let mut raw = Vec::new();
        node.collect_continuations(&[], url, &mut raw);
        let prefix_display = format_key_sequence(prefix);
        let mut entries: Vec<KeyhintEntry> = raw
            .into_iter()
            .filter_map(|(suffix_keys, binding)| {
                let suffix = format_key_sequence(&suffix_keys);
                let full = format!("{prefix_display}{suffix}");
                if blacklist
                    .iter()
                    .any(|pat| glob_matches(pat, &full) || glob_matches(pat, &suffix))
                {
                    return None;
                }
                let desc = binding.desc.clone().unwrap_or_else(|| binding.command.clone());
                Some(KeyhintEntry { suffix, desc })
            })
            .collect();
        entries.sort_by(|a, b| {
            a.suffix
                .to_ascii_lowercase()
                .cmp(&b.suffix.to_ascii_lowercase())
                .then_with(|| b.suffix.cmp(&a.suffix))
        });
        entries
    }

    /// Lists all bindings in deterministic mode and sequence order, optionally filtered by mode.
    pub fn list_bindings(&self, mode_filter: Option<Mode>) -> Vec<KeyBinding> {
        let mut out = Vec::new();
        for mode in Mode::ALL {
            if mode_filter.is_some_and(|filter| filter != mode) {
                continue;
            }
            if let Some(root) = self.roots.get(&mode) {
                root.collect_all(&mut out);
            }
        }
        out
    }

    fn def(&mut self, mode: Mode, keys: &str, command: &str, desc: &str) {
        self.bind(mode, keys, command, Some(desc.to_owned()), None, BindingOrigin::Default)
            .expect("default keybinding notation is valid");
    }

    fn install_defaults(&mut self) {
        // Normal: scrolling
        self.def(Mode::Normal, "j", "scroll down", "Scroll down");
        self.def(Mode::Normal, "k", "scroll up", "Scroll up");
        self.def(Mode::Normal, "h", "scroll left", "Scroll left");
        self.def(Mode::Normal, "l", "scroll right", "Scroll right");
        self.def(Mode::Normal, "gg", "scroll-to-perc 0", "Scroll to top (or count%)");
        self.def(Mode::Normal, "G", "scroll-to-perc", "Scroll to bottom (or count%)");
        self.def(
            Mode::Normal,
            "0",
            "scroll-to-perc --horizontal 0",
            "Scroll to left edge",
        );
        self.def(
            Mode::Normal,
            "$",
            "scroll-to-perc --horizontal 100",
            "Scroll to right edge",
        );
        self.def(Mode::Normal, "<Ctrl-d>", "scroll-page 0 0.5", "Scroll down half page");
        self.def(Mode::Normal, "<Ctrl-u>", "scroll-page 0 -0.5", "Scroll up half page");
        self.def(Mode::Normal, "<Ctrl-f>", "scroll-page 0 1", "Scroll down full page");
        self.def(Mode::Normal, "<Ctrl-b>", "scroll-page 0 -1", "Scroll up full page");

        // Normal: history / reload / stop
        self.def(Mode::Normal, "H", "back", "Go back in history");
        self.def(Mode::Normal, "L", "forward", "Go forward in history");
        self.def(Mode::Normal, "r", "reload", "Reload page");
        self.def(Mode::Normal, "R", "reload -f", "Hard reload page");
        self.def(Mode::Normal, "x", "stop", "Stop loading page");

        // Normal: open / edit URL
        self.def(Mode::Normal, "o", "cmd-set-text -s :open", "Open URL");
        self.def(Mode::Normal, "O", "cmd-set-text -s :open -t", "Open URL in new tab");
        self.def(
            Mode::Normal,
            "go",
            "cmd-set-text :open {url:pretty}",
            "Edit current URL",
        );
        self.def(
            Mode::Normal,
            "gO",
            "cmd-set-text :open -t {url:pretty}",
            "Edit current URL in new tab",
        );

        // Normal: hints and link traversal
        self.def(Mode::Normal, "f", "hint", "Follow hint");
        self.def(Mode::Normal, "F", "hint all tab", "Follow hint in new tab");
        self.def(Mode::Normal, ";y", "hint links yank", "Yank link URL");
        self.def(Mode::Normal, ";Y", "hint links yank-primary", "Yank link to primary");
        self.def(Mode::Normal, ";i", "hint images", "Hint images");
        self.def(
            Mode::Normal,
            ";r",
            "hint --rapid links tab-bg",
            "Rapid open links in background",
        );
        self.def(Mode::Normal, ";t", "hint inputs", "Focus input hint");
        self.def(Mode::Normal, ";I", "hint images tab", "Open image in new tab");
        self.def(Mode::Normal, ";d", "hint links download", "Download link");
        self.def(Mode::Normal, ";h", "hint all hover", "Hover hint target");
        self.def(Mode::Normal, ";R", "hint all right-click", "Right-click hint target");
        self.def(
            Mode::Normal,
            ";x",
            "hint blocks hide",
            "Hide an element on this site for good",
        );
        self.def(Mode::Normal, ";e", "hint all inspect", "Inspect hint target");
        self.def(Mode::Normal, "gi", "focus-input", "Focus first editable input");
        self.def(Mode::Normal, "]]", "follow-next", "Follow next page link");
        self.def(Mode::Normal, "[[", "follow-prev", "Follow previous page link");

        // Normal: modes and search
        self.def(Mode::Normal, "v", "mode-enter caret", "Enter caret mode");
        self.def(
            Mode::Normal,
            "V",
            "mode-enter caret --line",
            "Enter line-selection caret mode",
        );
        self.def(Mode::Normal, "i", "mode-enter insert", "Enter insert mode");
        self.def(
            Mode::Normal,
            "<Ctrl-v>",
            "mode-enter passthrough",
            "Enter passthrough mode",
        );
        self.def(Mode::Normal, ":", "cmd-set-text :", "Enter command mode");
        self.def(Mode::Normal, "/", "cmd-set-text /", "Search forward");
        self.def(Mode::Normal, "?", "cmd-set-text ?", "Search backward");
        self.def(Mode::Normal, "n", "search-next", "Next search match");
        self.def(Mode::Normal, "N", "search-prev", "Previous search match");

        // Normal: tabs
        self.def(Mode::Normal, "d", "tab-close", "Close current tab");
        self.def(Mode::Normal, "<Ctrl-w>", "tab-close", "Close current tab");
        self.def(Mode::Normal, "u", "tab-undo", "Undo close tab");
        self.def(Mode::Normal, "U", "tab-undo -w", "Undo close window");
        self.def(Mode::Normal, "J", "tab-next", "Next tab");
        self.def(Mode::Normal, "K", "tab-prev", "Previous tab");
        self.def(Mode::Normal, "gT", "tab-prev", "Previous tab");
        self.def(Mode::Normal, "gt", "tab-next", "Next tab");
        for idx in 1..=9 {
            let key = format!("<Alt-{idx}>");
            let cmd = format!("tab-focus {idx}");
            let desc = format!("Focus tab {idx}");
            self.def(Mode::Normal, &key, &cmd, &desc);
        }
        self.def(Mode::Normal, "g0", "tab-focus 1", "Focus first tab");
        self.def(
            Mode::Normal,
            "g^",
            "tab-focus first-unpinned",
            "Focus first unpinned tab",
        );
        self.def(Mode::Normal, "g$", "tab-focus -1", "Focus last tab");
        self.def(Mode::Normal, "<Ctrl-Tab>", "tab-next", "Next tab");
        self.def(Mode::Normal, "<Ctrl-Shift-Tab>", "tab-prev", "Previous tab");
        self.def(Mode::Normal, "<Ctrl-PgDown>", "tab-next", "Next tab");
        self.def(Mode::Normal, "<Ctrl-PgUp>", "tab-prev", "Previous tab");
        self.def(
            Mode::Normal,
            "<Ctrl-^>",
            "tab-focus last",
            "Focus previously active tab",
        );
        self.def(Mode::Normal, "T", "cmd-set-text -s :tab-select", "Select tab");
        self.def(Mode::Normal, "gm", "tab-move", "Move tab");
        self.def(Mode::Normal, "gl", "tab-move -", "Move tab left");
        self.def(Mode::Normal, "gr", "tab-move +", "Move tab right");
        self.def(Mode::Normal, "gJ", "tab-move +", "Move tab forward");
        self.def(Mode::Normal, "gK", "tab-move -", "Move tab backward");
        self.def(Mode::Normal, "<Ctrl-p>", "tab-pin", "Toggle tab pin");

        // Normal: bookmarks and quickmarks
        self.def(Mode::Normal, "M", "bookmark-add", "Bookmark current page");
        self.def(Mode::Normal, "m", "quickmark-add", "Save quickmark");
        self.def(Mode::Normal, "b", "cmd-set-text -s :quickmark-load", "Load quickmark");
        self.def(
            Mode::Normal,
            "B",
            "cmd-set-text -s :quickmark-load -t",
            "Load quickmark in new tab",
        );
        self.def(Mode::Normal, "gb", "cmd-set-text -s :bookmark-load", "Load bookmark");
        self.def(
            Mode::Normal,
            "gB",
            "cmd-set-text -s :bookmark-load -t",
            "Load bookmark in new tab",
        );

        // Normal: marks and macros
        self.def(Mode::Normal, "`", "mode-enter set_mark", "Set mark");
        self.def(Mode::Normal, "'", "mode-enter jump_mark", "Jump to mark");
        self.def(Mode::Normal, "q", "mode-enter record_macro", "Record macro");
        self.def(Mode::Normal, "@", "mode-enter run_macro", "Run macro");

        // Normal: yank and paste
        self.def(Mode::Normal, "yy", "yank", "Yank URL");
        self.def(Mode::Normal, "yt", "yank title", "Yank page title");
        self.def(Mode::Normal, "yd", "yank domain", "Yank domain");
        self.def(Mode::Normal, "ym", "yank markdown", "Yank markdown link");
        self.def(Mode::Normal, "ys", "yank selection", "Yank selection");
        self.def(Mode::Normal, "pp", "paste-open", "Open URL from clipboard");
        self.def(Mode::Normal, "pP", "paste-open -t", "Open clipboard URL in new tab");

        // Normal: zoom
        self.def(Mode::Normal, "+", "zoom-in", "Zoom in");
        self.def(Mode::Normal, "-", "zoom-out", "Zoom out");
        self.def(Mode::Normal, "=", "reset-zoom", "Reset zoom");

        // Normal: splits and fullscreen
        self.def(Mode::Normal, "sv", "vsplit", "Vertical split");
        self.def(Mode::Normal, "ss", "split", "Horizontal split");
        self.def(Mode::Normal, "sc", "split-close", "Close split pane");
        self.def(Mode::Normal, "so", "split-only", "Close other split panes");
        self.def(Mode::Normal, "sh", "split-focus left", "Focus split left");
        self.def(Mode::Normal, "sj", "split-focus down", "Focus split down");
        self.def(Mode::Normal, "sk", "split-focus up", "Focus split up");
        self.def(Mode::Normal, "sl", "split-focus right", "Focus split right");
        self.def(Mode::Normal, "sH", "split-move left", "Move split left");
        self.def(Mode::Normal, "sJ", "split-move down", "Move split down");
        self.def(Mode::Normal, "sK", "split-move up", "Move split up");
        self.def(Mode::Normal, "sL", "split-move right", "Move split right");
        self.def(Mode::Normal, "<Alt-h>", "split-focus left", "Focus split left");
        self.def(Mode::Normal, "<Alt-j>", "split-focus down", "Focus split down");
        self.def(Mode::Normal, "<Alt-k>", "split-focus up", "Focus split up");
        self.def(Mode::Normal, "<Alt-l>", "split-focus right", "Focus split right");
        self.def(Mode::Normal, "tf", "fullscreen", "Toggle fullscreen");

        // Normal: chrome and utilities
        self.def(Mode::Normal, "tb", "toggle-compact", "Toggle hiding the tab bar");
        self.def(
            Mode::Normal,
            "tB",
            "tab-bar-collapse",
            "Toggle collapsing the vertical tab bar",
        );
        self.def(Mode::Normal, "e", "tab-bar-focus", "Focus the tab bar");
        // Normal: workspaces
        self.def(Mode::Normal, "wn", "workspace-new", "New workspace");
        self.def(Mode::Normal, "wr", "workspace-rename", "Rename current workspace");
        self.def(Mode::Normal, "wd", "workspace-delete", "Delete current workspace");
        self.def(
            Mode::Normal,
            "ws",
            "cmd-set-text -s :workspace-switch",
            "Switch workspace",
        );
        self.def(Mode::Normal, "wj", "workspace-switch next", "Next workspace");
        self.def(Mode::Normal, "wk", "workspace-switch prev", "Previous workspace");
        for idx in 1..=9 {
            let key = format!("w{idx}");
            let cmd = format!("workspace-switch {idx}");
            let desc = format!("Switch to workspace {idx}");
            self.def(Mode::Normal, &key, &cmd, &desc);
        }
        self.def(Mode::Normal, "wi", "devtools", "Toggle developer tools");
        self.def(Mode::Normal, "<F1>", "help", "Open help");
        self.def(Mode::Normal, "<Ctrl-n>", "window-new", "New window");
        self.def(Mode::Normal, "<Ctrl-Shift-n>", "window-new -p", "New private window");
        self.def(Mode::Normal, "ZQ", "quit", "Quit without saving");
        self.def(Mode::Normal, "ZZ", "save-and-quit", "Save session and quit");
        self.def(Mode::Normal, "<Ctrl-a>", "url-inc", "Increment number in URL");
        self.def(Mode::Normal, "<Ctrl-x>", "url-dec", "Decrement number in URL");
        self.def(Mode::Normal, "gu", "navigate-up", "Navigate up one path segment");
        self.def(Mode::Normal, "gU", "navigate-root", "Navigate to site root");
        self.def(Mode::Normal, "gf", "view-source", "View page source");
        self.def(Mode::Normal, "ta", "adblock-toggle", "Toggle ad blocker");
        self.def(
            Mode::Normal,
            "td",
            "darkmode-toggle -u {url:host}",
            "Toggle dark mode for this site",
        );
        self.def(
            Mode::Normal,
            "tD",
            "darkmode-toggle -u *.{url:domain}",
            "Toggle dark mode for this domain",
        );
        self.def(Mode::Normal, "cm", "call-mute", "Toggle call mute");
        self.def(Mode::Normal, "gP", "pip-toggle", "Toggle picture-in-picture");

        // Insert
        self.def(Mode::Insert, "<Escape>", "mode-leave", "Leave insert mode");
        self.def(Mode::Insert, "<Ctrl-e>", "open-editor", "Open input in external editor");

        // Passthrough (only Shift-Escape leaves)
        self.def(
            Mode::Passthrough,
            "<Shift-Escape>",
            "mode-leave",
            "Leave passthrough mode",
        );

        // Caret
        self.def(Mode::Caret, "h", "caret-move left", "Move caret left");
        self.def(Mode::Caret, "j", "caret-move down", "Move caret down");
        self.def(Mode::Caret, "k", "caret-move up", "Move caret up");
        self.def(Mode::Caret, "l", "caret-move right", "Move caret right");
        self.def(Mode::Caret, "w", "caret-move word-next", "Move caret to next word");
        self.def(Mode::Caret, "b", "caret-move word-prev", "Move caret to previous word");
        self.def(Mode::Caret, "e", "caret-move word-end", "Move caret to word end");
        self.def(Mode::Caret, "0", "caret-move line-start", "Move caret to line start");
        self.def(Mode::Caret, "$", "caret-move line-end", "Move caret to line end");
        self.def(
            Mode::Caret,
            "gg",
            "caret-move doc-start",
            "Move caret to document start",
        );
        self.def(Mode::Caret, "G", "caret-move doc-end", "Move caret to document end");
        self.def(Mode::Caret, "v", "caret-toggle-selection", "Toggle character selection");
        self.def(
            Mode::Caret,
            "V",
            "caret-toggle-selection --line",
            "Toggle line selection",
        );
        self.def(Mode::Caret, "y", "caret-yank", "Yank caret selection");
        self.def(Mode::Caret, "<Return>", "caret-follow", "Follow link at caret");
        self.def(
            Mode::Caret,
            "<Escape>",
            "caret-escape",
            "Clear selection or leave caret mode",
        );

        // Command
        self.def(Mode::Command, "<Return>", "command-accept", "Execute command");
        self.def(Mode::Command, "<Escape>", "mode-leave", "Cancel command");
        self.def(
            Mode::Command,
            "<Tab>",
            "completion-item-focus next",
            "Next completion item",
        );
        self.def(
            Mode::Command,
            "<BackTab>",
            "completion-item-focus prev",
            "Previous completion item",
        );
        self.def(
            Mode::Command,
            "<Ctrl-n>",
            "completion-item-focus next",
            "Next completion item",
        );
        self.def(
            Mode::Command,
            "<Ctrl-p>",
            "completion-item-focus prev",
            "Previous completion item",
        );
        self.def(Mode::Command, "<Up>", "command-history-prev", "Previous history entry");
        self.def(Mode::Command, "<Down>", "command-history-next", "Next history entry");
        self.def(
            Mode::Command,
            "<Ctrl-j>",
            "completion-item-focus --no-mark next",
            "Move to next completion without marking",
        );
        self.def(
            Mode::Command,
            "<Ctrl-k>",
            "completion-item-focus --no-mark prev",
            "Move to previous completion without marking",
        );
        self.def(
            Mode::Command,
            "<Ctrl-r>",
            "command-history-search",
            "Reverse history search",
        );

        // Hint
        self.def(Mode::Hint, "<Escape>", "mode-leave", "Cancel hints");
        self.def(Mode::Hint, "<BackSpace>", "hint-pop", "Pop hint filter character");
        self.def(Mode::Hint, "<Return>", "hint-follow", "Follow active hint");

        // Prompt
        self.def(Mode::Prompt, "<Escape>", "mode-leave", "Cancel prompt");
        self.def(Mode::Prompt, "<Return>", "prompt-accept", "Confirm prompt");

        // YesNo
        self.def(Mode::YesNo, "<Escape>", "mode-leave", "Cancel confirmation");
        self.def(Mode::YesNo, "<Return>", "prompt-accept", "Confirm prompt");
        self.def(Mode::YesNo, "y", "prompt-accept yes", "Answer yes");
        self.def(Mode::YesNo, "n", "prompt-accept no", "Answer no");

        // One-shot register modes
        self.def(Mode::SetMark, "<Escape>", "mode-leave", "Cancel set mark");
        self.def(Mode::JumpMark, "<Escape>", "mode-leave", "Cancel jump mark");
        self.def(Mode::RecordMacro, "<Escape>", "mode-leave", "Cancel macro recording");
        self.def(Mode::RunMacro, "<Escape>", "mode-leave", "Cancel macro replay");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matching() {
        assert!(glob_matches(
            "https://*.example.com/*",
            "https://docs.example.com/intro"
        ));
        assert!(!glob_matches("https://*.example.com/*", "https://example.org/intro"));
        assert!(glob_matches("foo?bar", "fooxbar"));
        assert!(!glob_matches("foo?bar", "foobar"));
        assert!(glob_matches("*", "anything"));
    }

    #[test]
    fn url_pattern_precedence_and_non_matching_fallback() {
        let mut km = Keymap::with_defaults();
        km.bind(
            Mode::Normal,
            "j",
            "scroll-page 0 1",
            Some("Page down on github".to_owned()),
            Some("*://github.com/*".to_owned()),
            BindingOrigin::Config,
        )
        .unwrap();
        let j = parse_key_sequence("j").unwrap();
        match km.lookup(Mode::Normal, &j, "https://github.com/rust-lang/rust") {
            LookupResult::Exact(b) => assert_eq!(b.command, "scroll-page 0 1"),
            other => panic!("expected scoped exact binding, got {other:?}"),
        }
        match km.lookup(Mode::Normal, &j, "https://example.com/") {
            LookupResult::Exact(b) => assert_eq!(b.command, "scroll down"),
            other => panic!("expected global fallback binding, got {other:?}"),
        }
        // Scoped multi-key binding must not turn unrelated keys into prefixes on non-matching URLs.
        km.bind(
            Mode::Normal,
            "zz",
            "zoom-in",
            None,
            Some("*://special.example/*".to_owned()),
            BindingOrigin::Lua,
        )
        .unwrap();
        let z = parse_key_sequence("z").unwrap();
        assert_eq!(
            km.lookup(Mode::Normal, &z, "https://special.example/a"),
            LookupResult::Prefix
        );
        assert_eq!(
            km.lookup(Mode::Normal, &z, "https://other.example/a"),
            LookupResult::Unbound
        );
    }

    #[test]
    fn continuations_and_blacklist() {
        let km = Keymap::with_defaults();
        let s = parse_key_sequence("s").unwrap();
        let all = km.continuations(Mode::Normal, &s, "https://example.com", &[]);
        assert!(all.iter().any(|e| e.suffix == "v"));
        assert!(all.iter().any(|e| e.suffix == "h"));
        let filtered = km.continuations(
            Mode::Normal,
            &s,
            "https://example.com",
            &["sH".to_owned(), "sJ".to_owned(), "sK".to_owned(), "sL".to_owned()],
        );
        assert!(filtered.iter().any(|e| e.suffix == "h"));
        assert!(!filtered.iter().any(|e| e.suffix == "H"));
    }

    #[test]
    fn passthrough_only_binds_shift_escape() {
        let km = Keymap::with_defaults();
        let bindings = km.list_bindings(Some(Mode::Passthrough));
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].keys_display, "<Shift-Escape>");
        assert_eq!(bindings[0].command, "mode-leave");
    }

    #[test]
    fn list_bindings_filters_by_mode() {
        let km = Keymap::with_defaults();
        let all = km.list_bindings(None);
        let normal = km.list_bindings(Some(Mode::Normal));
        assert!(all.len() > normal.len());
        assert!(normal.iter().all(|b| b.mode == Mode::Normal));
    }
}

#[cfg(test)]
mod keymap_tests;
