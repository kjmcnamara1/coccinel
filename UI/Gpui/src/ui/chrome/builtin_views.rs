/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The browser's own `about:` pages. They are HTML that the UI writes and loads into the tab, so they scroll, take
//! hints and work with every mode like any page. A page asks the UI to change a setting through `prompt()`, which
//! the UI answers itself when the request carries the token that only its own pages know.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::contract::{MessageLevel, Mode, ResolvedTheme, SettingValue};

/// The `prompt()` message that marks a request of a browser page; its default value holds the JSON request.
pub const PAGE_PROMPT: &str = "fret:internal-page";

/// The browser's own pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinView {
    Settings,
    History,
    Bookmarks,
    Downloads,
    KeyMap,
    Help,
    Plugins,
    Messages,
    Version,
    About,
}

impl BuiltinView {
    pub const ALL: [Self; 10] = [
        Self::Settings,
        Self::History,
        Self::Bookmarks,
        Self::Downloads,
        Self::KeyMap,
        Self::Help,
        Self::Plugins,
        Self::Messages,
        Self::Version,
        Self::About,
    ];

    /// The page's title, which is also how the UI tells its pages apart once they are loaded.
    pub fn label(self) -> &'static str {
        match self {
            Self::Help => "Help",
            Self::KeyMap => "Keymaps",
            Self::Settings => "Settings",
            Self::Plugins => "Plugins",
            Self::Messages => "Messages",
            Self::History => "History",
            Self::Bookmarks => "Bookmarks",
            Self::Downloads => "Downloads",
            Self::Version => "Version",
            Self::About => "About pages",
        }
    }

    pub fn host(self) -> &'static str {
        match self {
            Self::Help => "help",
            Self::KeyMap => "keymaps",
            Self::Settings => "settings",
            Self::Plugins => "plugins",
            Self::Messages => "messages",
            Self::History => "history",
            Self::Bookmarks => "bookmarks",
            Self::Downloads => "downloads",
            Self::Version => "version",
            Self::About => "about",
        }
    }

    pub fn url(self) -> String {
        format!("about:{}", self.host())
    }

    pub fn command_name(self) -> &'static str {
        match self {
            Self::Help => ":help",
            Self::KeyMap => ":map",
            Self::Settings => ":settings",
            Self::Plugins => ":plugins",
            Self::Messages => ":messages",
            Self::History => ":history",
            Self::Bookmarks => ":bookmarks",
            Self::Downloads => ":download-list",
            Self::Version => ":version",
            Self::About => "",
        }
    }

    /// Minimal 24×24 stroke SVG icon for the page's favicon. `currentColor` is replaced when rendered.
    pub fn icon_svg(self) -> &'static str {
        match self {
            Self::Settings => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>"#
            }
            Self::History => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><polyline points="12 7 12 12 15.5 14"/></svg>"#
            }
            Self::Bookmarks => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 3h12a1 1 0 0 1 1 1v17l-7-4-7 4V4a1 1 0 0 1 1-1z"/></svg>"#
            }
            Self::Downloads => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12"/><polyline points="7 10 12 15 17 10"/><path d="M5 20h14"/></svg>"#
            }
            Self::KeyMap => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="5" width="20" height="14" rx="2"/><line x1="6" y1="9" x2="6" y2="9"/><line x1="10" y1="9" x2="10" y2="9"/><line x1="14" y1="9" x2="14" y2="9"/><line x1="18" y1="9" x2="18" y2="9"/><line x1="8" y1="15" x2="16" y2="15"/></svg>"#
            }
            Self::Help => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M9.5 9a2.5 2.5 0 0 1 5 .5c0 1.5-2.5 2-2.5 3.5"/><line x1="12" y1="17" x2="12.01" y2="17"/></svg>"#
            }
            Self::Plugins => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2L3 7v10l9 5 9-5V7z"/><polyline points="3 7 12 12 21 7"/><line x1="12" y1="22" x2="12" y2="12"/></svg>"#
            }
            Self::Messages => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/></svg>"#
            }
            Self::Version | Self::About => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><line x1="12" y1="11" x2="12" y2="16"/><line x1="12" y1="8" x2="12.01" y2="8"/></svg>"#
            }
        }
    }

    /// The page an address opens, and the filter that its `?q=` gives. The addresses of Ladybird's own pages that
    /// Fret has no page for open the list of pages.
    pub fn for_url(url: &str) -> Option<(Self, Option<String>)> {
        const LADYBIRD_PAGES: &[&str] = &["crashes", "extensions", "licenses", "newtab", "support", "welcome"];
        let url = url.trim();
        let rest = url
            .get(..6)
            .filter(|scheme| scheme.eq_ignore_ascii_case("about:"))
            .map(|_| &url[6..])?;
        let (page, query) = rest.split_once('?').unwrap_or((rest, ""));
        let page = page.split('#').next()?.trim_end_matches('/').to_ascii_lowercase();
        let view = Self::ALL
            .into_iter()
            .find(|view| view.host() == page)
            .or_else(|| LADYBIRD_PAGES.contains(&page.as_str()).then_some(Self::About))?;
        let filter = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("q="))
            .map(percent_decode)
            .filter(|filter| !filter.is_empty());
        Some((view, filter))
    }

    /// The file the page is written to, which the engine loads like any local page.
    pub fn file(self, pages_dir: &Path) -> PathBuf {
        pages_dir.join(format!("{}.html", self.host()))
    }

    /// The page that the engine shows from `url`, one of the files in `pages_dir`.
    pub fn for_file_url(url: &str, pages_dir: &Path) -> Option<Self> {
        let path = url.strip_prefix(&file_url(pages_dir))?.strip_prefix('/')?;
        let name = path.split(['?', '#']).next()?.strip_suffix(".html")?;
        Self::ALL.into_iter().find(|view| view.host() == name)
    }
}

/// The `file://` URL of a local path.
pub fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            url.push(byte as char);
        } else {
            let _ = write!(url, "%{byte:02X}");
        }
    }
    url
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' => match text
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                Some(byte) => {
                    out.push(byte);
                    index += 2;
                }
                None => out.push(b'%'),
            },
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpCommandEntry {
    pub category: String,
    pub command: String,
    pub desc: String,
    pub shortcut: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBindingEntry {
    pub mode: Mode,
    pub keys: String,
    pub command: String,
    pub desc: Option<String>,
}

/// The control that edits a setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingControl {
    Switch,
    Number {
        is_float: bool,
        min: Option<i64>,
        max: Option<i64>,
    },
    Text,
    Color {
        /// The active theme's color for this key, formatted as `#rrggbb` or `#rrggbbaa`.
        theme_color: String,
    },
    Choice(Vec<String>),
    List,
    Map,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingEntry {
    pub group: String,
    pub name: String,
    /// The value as the control shows it; see `control_text`.
    pub value: String,
    pub default_value: String,
    pub description: String,
    pub is_modified: bool,
    /// Whether the browser acts on the setting yet; see `config::schema::NO_EFFECT_YET`.
    pub has_effect: bool,
    pub control: SettingControl,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginEntry {
    pub name: String,
    pub version: String,
    pub status: String,
    pub enabled: bool,
    pub description: String,
    pub approved_permissions: Vec<String>,
    pub requested_permissions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogMessageEntry {
    pub level: MessageLevel,
    pub source: String,
    pub text: String,
    pub timestamp: String,
}

/// An entry of the history, bookmarks or downloads page; one with a URL links to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkEntry {
    pub group: String,
    pub title: String,
    pub detail: String,
    pub value: String,
    pub url: Option<String>,
}

/// What a page shows; each page reads only its own part.
#[derive(Clone, Debug, Default)]
pub struct PageData {
    pub help_entries: Vec<HelpCommandEntry>,
    pub keybindings: Vec<KeyBindingEntry>,
    pub settings: Vec<SettingEntry>,
    pub plugins: Vec<PluginEntry>,
    pub messages: Vec<LogMessageEntry>,
    pub links: Vec<LinkEntry>,
    /// Name and value pairs of the version page.
    pub facts: Vec<(String, String)>,
}

/// A setting value as its control shows it: lists one item a line, maps one `key = value` a line.
pub fn control_text(value: &SettingValue) -> String {
    match value {
        SettingValue::StringList(items) => items.join("\n"),
        SettingValue::StringMap(map) => map
            .iter()
            .map(|(key, value)| format!("{key} = {value}"))
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_display_string(),
    }
}

/// The theme colors as CSS custom properties, for the pages and for a theme change while one is open.
pub fn theme_css(theme: &ResolvedTheme) -> String {
    let hex = |rgba: u32| format!("#{:06x}", rgba >> 8);
    let palette = &theme.palette;
    format!(
        "--bg:{};--surface:{};--surface2:{};--surface3:{};--fg:{};--muted:{};--accent:{};--red:{};--green:{};--yellow:{};--blue:{};--orange:{};color-scheme:{}",
        hex(palette.base),
        hex(palette.surface),
        hex(palette.surface2),
        hex(palette.surface3),
        hex(palette.fg),
        hex(palette.muted),
        hex(palette.accent),
        hex(palette.red),
        hex(palette.green),
        hex(palette.yellow),
        hex(palette.blue),
        hex(palette.orange),
        if theme.is_dark { "dark" } else { "light" },
    )
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(character),
        }
    }
    out
}

/// An id that is safe in HTML and in a CSS selector.
fn anchor(text: &str) -> String {
    let id: String = text
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    format!("s-{id}")
}

/// One row of a page.
struct Row {
    title: String,
    detail: String,
    value: String,
    href: Option<String>,
    /// Markup at the end of the row, such as a control or a button.
    tail: String,
    /// Attributes of the row element.
    attributes: String,
}

impl Row {
    fn new(title: &str, detail: &str, value: &str) -> Self {
        Self {
            title: title.to_owned(),
            detail: detail.to_owned(),
            value: value.to_owned(),
            href: None,
            tail: String::new(),
            attributes: String::new(),
        }
    }

    fn html(&self) -> String {
        let search = escape(&format!("{} {} {}", self.title, self.detail, self.value).to_lowercase());
        let (open, close) = match &self.href {
            Some(href) => (format!("<a class=\"row link\" href=\"{}\"", escape(href)), "</a>"),
            None => ("<div class=\"row\"".to_owned(), "</div>"),
        };
        let mut out = format!(
            "{open} data-search=\"{search}\"{}><div class=\"text\">",
            self.attributes
        );
        let _ = write!(out, "<div class=\"title\">{}</div>", escape(&self.title));
        if !self.detail.is_empty() {
            let _ = write!(out, "<div class=\"detail\">{}</div>", escape(&self.detail));
        }
        out.push_str("</div>");
        if !self.value.is_empty() {
            let _ = write!(out, "<div class=\"value\">{}</div>", escape(&self.value));
        }
        out.push_str(&self.tail);
        out.push_str(close);
        out
    }
}

fn setting_control(entry: &SettingEntry) -> (&'static str, String) {
    let name = escape(&entry.name);
    let value = escape(&entry.value);
    match &entry.control {
        SettingControl::Switch => (
            "bool",
            format!(
                "<button class=\"switch\" role=\"switch\" aria-label=\"{name}\" aria-checked=\"{}\"><span></span></button>",
                entry.value == "true"
            ),
        ),
        SettingControl::Number { is_float, min, max } => {
            let mut limits = String::new();
            if let Some(min) = min {
                let _ = write!(limits, " min=\"{min}\"");
            }
            if let Some(max) = max {
                let _ = write!(limits, " max=\"{max}\"");
            }
            let step = if *is_float { "any" } else { "1" };
            (
                "text",
                format!("<input type=\"number\" step=\"{step}\"{limits} value=\"{value}\" aria-label=\"{name}\">"),
            )
        }
        SettingControl::Text => (
            "text",
            format!("<input type=\"text\" spellcheck=\"false\" value=\"{value}\" aria-label=\"{name}\">"),
        ),
        SettingControl::Color { theme_color } => {
            let theme_hex = escape(theme_color);
            let shown = if entry.value.is_empty() {
                theme_hex.as_str()
            } else {
                value.as_str()
            };
            let placeholder = if theme_color.is_empty() {
                String::new()
            } else {
                format!(" placeholder=\"theme: {theme_hex}\"")
            };
            (
                "color",
                format!(
                    "<button type=\"button\" class=\"swatch\" data-color-picker data-theme-color=\"{theme_hex}\" aria-label=\"Pick color for {name}\" title=\"Pick color\"><span class=\"swatch-fill\" style=\"background:{shown}\"></span></button>\
                     <input type=\"text\" spellcheck=\"false\" value=\"{value}\"{placeholder} data-theme-color=\"{theme_hex}\" aria-label=\"{name}\">"
                ),
            )
        }
        SettingControl::Choice(choices) if choices.len() <= 4 => {
            let mut radios = String::from("<div class=\"radios\" role=\"radiogroup\">");
            for choice in choices {
                let checked = if *choice == entry.value { " checked" } else { "" };
                let choice = escape(choice);
                let _ = write!(
                    radios,
                    "<label><input type=\"radio\" name=\"{name}\" value=\"{choice}\"{checked}>{choice}</label>"
                );
            }
            radios.push_str("</div>");
            ("radio", radios)
        }
        SettingControl::Choice(choices) => {
            let mut select = format!("<select aria-label=\"{name}\">");
            if !choices.contains(&entry.value) {
                let _ = write!(select, "<option selected>{value}</option>");
            }
            for choice in choices {
                let selected = if *choice == entry.value { " selected" } else { "" };
                let choice = escape(choice);
                let _ = write!(select, "<option value=\"{choice}\"{selected}>{choice}</option>");
            }
            select.push_str("</select>");
            ("text", select)
        }
        SettingControl::List | SettingControl::Map => {
            let rows = entry.value.lines().count().clamp(2, 12);
            let kind = if entry.control == SettingControl::List {
                "list"
            } else {
                "map"
            };
            (
                kind,
                format!("<textarea rows=\"{rows}\" spellcheck=\"false\" aria-label=\"{name}\">{value}</textarea>"),
            )
        }
    }
}

fn setting_row(entry: &SettingEntry) -> Row {
    let (kind, control) = setting_control(entry);
    let detail = if entry.default_value.is_empty() {
        entry.description.clone()
    } else {
        format!("{} Default: {}", entry.description, entry.default_value)
    };
    let mut row = Row::new(&entry.name, &detail, "");
    let modified = if entry.is_modified { " data-modified" } else { "" };
    let inert = if entry.has_effect { "" } else { " data-inert" };
    row.attributes = format!(
        " id=\"{}\" data-name=\"{}\" data-kind=\"{kind}\" data-setting{modified}{inert}",
        anchor(&entry.name),
        escape(&entry.name)
    );
    let control_class = if matches!(entry.control, SettingControl::List | SettingControl::Map) {
        "control has-textarea"
    } else {
        "control"
    };
    row.tail = format!(
        "<div class=\"{control_class}\">{control}<button class=\"reset\" title=\"Reset to the default\">Reset</button></div>\
         <div class=\"error\"></div>"
    );
    row
}

/// The rows of a page, in sections of a heading and its rows.
fn sections_of(view: BuiltinView, data: &PageData) -> Vec<(String, Vec<Row>)> {
    let mut sections: Vec<(String, Vec<Row>)> = Vec::new();
    let mut push = |group: &str, row: Row| match sections.last_mut() {
        Some((last, rows)) if last == group => rows.push(row),
        _ => sections.push((group.to_owned(), vec![row])),
    };
    match view {
        BuiltinView::Settings => {
            for entry in &data.settings {
                push(&entry.group, setting_row(entry));
            }
        }
        BuiltinView::History | BuiltinView::Bookmarks | BuiltinView::Downloads => {
            for link in &data.links {
                let mut row = Row::new(&link.title, &link.detail, &link.value);
                row.href = link.url.clone();
                push(&link.group, row);
            }
        }
        BuiltinView::KeyMap => {
            for mode in Mode::ALL {
                for binding in data.keybindings.iter().filter(|binding| binding.mode == mode) {
                    let desc = binding.desc.clone().unwrap_or_default();
                    let mut row = Row::new(&binding.keys, &desc, &binding.command);
                    row.tail = format!(
                        "<button data-op=\"unbind\" data-mode=\"{}\" data-keys=\"{}\">Remove</button>",
                        escape(mode.as_str()),
                        escape(&binding.keys)
                    );
                    push(mode.as_str(), row);
                }
            }
        }
        BuiltinView::Help => {
            for entry in &data.help_entries {
                let shortcut = entry.shortcut.clone().unwrap_or_default();
                push(&entry.category, Row::new(&entry.command, &entry.desc, &shortcut));
            }
        }
        BuiltinView::Plugins => {
            for plugin in &data.plugins {
                let mut detail = plugin.description.clone();
                if !plugin.requested_permissions.is_empty() {
                    let _ = write!(detail, " Needs: {}", plugin.requested_permissions.join(", "));
                }
                let title = format!("{} {}", plugin.name, plugin.version);
                let mut row = Row::new(&title, detail.trim(), &plugin.status);
                row.tail = format!(
                    "<button data-op=\"reload-plugin\" data-name=\"{}\">Reload</button>",
                    escape(&plugin.name)
                );
                push("Plugins", row);
            }
        }
        BuiltinView::Messages => {
            for message in &data.messages {
                let level = match message.level {
                    MessageLevel::Info => "info",
                    MessageLevel::Warning => "warning",
                    MessageLevel::Error => "error",
                };
                let detail = format!("{}  {}", message.timestamp, message.source);
                push("Messages", Row::new(&message.text, detail.trim(), level));
            }
        }
        BuiltinView::Version => {
            for (name, value) in &data.facts {
                push("Fret", Row::new(name, value, ""));
            }
        }
        BuiltinView::About => {
            for page in BuiltinView::ALL {
                let mut row = Row::new(&page.url(), page.label(), page.command_name());
                row.href = Some(page.url());
                push("Pages", row);
            }
        }
    }
    sections
}

fn empty_text(view: BuiltinView) -> &'static str {
    match view {
        BuiltinView::History => "No history.",
        BuiltinView::Bookmarks => "No bookmarks.",
        BuiltinView::Downloads => "No downloads.",
        BuiltinView::Plugins => "No plugins are installed.",
        BuiltinView::Messages => "No messages.",
        _ => "Nothing here.",
    }
}

const STYLE: &str = r#"
*{box-sizing:border-box}
[hidden]{display:none!important}
html{--header:90px;background:var(--bg);color:var(--fg);font:14px/1.45 system-ui,sans-serif}
body{margin:0}
a{color:inherit;text-decoration:none}
header{position:sticky;top:0;z-index:2;height:var(--header);padding:0 28px;background:var(--bg);border-bottom:1px solid var(--surface2)}
.bar{display:flex;align-items:center;gap:12px;height:52px;max-width:1180px;margin:0 auto}
h1{margin:0;font-size:18px;font-weight:600;flex:none}
#filter{flex:1;min-width:0}
#count{flex:none;color:var(--muted);font-size:12px}
.toggle{flex:none;display:flex;align-items:center;gap:8px;color:var(--muted);font-size:13px;white-space:nowrap;cursor:pointer}
.toggle label{cursor:pointer}
.tabs{display:flex;gap:2px;height:calc(var(--header) - 53px);max-width:1180px;margin:0 auto;overflow-x:auto;scrollbar-width:none}
.tabs a{flex:none;display:flex;align-items:center;padding:0 12px;color:var(--muted);white-space:nowrap;border-bottom:2px solid transparent}
.tabs a:hover{color:var(--fg)}
.tabs a.current{color:var(--fg);border-bottom-color:var(--accent)}
.layout{display:grid;grid-template-columns:200px minmax(0,1fr);gap:32px;max-width:1180px;margin:0 auto;padding:20px 28px 64px}
.layout.single{grid-template-columns:minmax(0,1fr)}
nav{position:sticky;top:calc(var(--header) + 20px);align-self:start;max-height:calc(100vh - var(--header) - 40px);overflow-y:auto}
nav h3{margin:0 8px 6px;font-size:12px;font-weight:600;color:var(--muted)}
nav a{display:flex;align-items:center;gap:6px;padding:3px 8px;border-radius:4px;border-left:2px solid transparent;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;text-transform:capitalize}
nav a svg,h2 svg{flex:none;width:14px;height:14px;opacity:.85}
nav a:hover{background:var(--surface2);color:var(--fg)}
nav a.active{background:var(--surface2);border-left-color:var(--accent);color:var(--fg);font-weight:600}
section{scroll-margin-top:calc(var(--header) + 12px)}
h2{display:flex;align-items:center;gap:8px;margin:28px 0 8px;padding-bottom:6px;font-size:20px;font-weight:600;color:var(--fg);text-transform:capitalize;border-bottom:1px solid var(--surface2)}
h2 svg{width:18px;height:18px;color:var(--accent)}
section:first-child h2{margin-top:0}
@media (max-width:800px){.layout{grid-template-columns:minmax(0,1fr)}nav{display:none}}
.row{display:flex;flex-wrap:wrap;align-items:center;gap:6px 16px;padding:8px;border-radius:4px;border-bottom:1px solid var(--surface)}
.row:hover{background:var(--surface)}
.text{flex:1 1 280px;min-width:0}
.title{overflow-wrap:anywhere}
.detail{color:var(--muted);font-size:12px;overflow-wrap:anywhere}
mark.match{background:none;color:var(--accent);font-weight:600}
.link .title mark.match,.value mark.match{color:var(--yellow)}
.value{flex:none;max-width:40%;color:var(--accent);font:12px ui-monospace,monospace;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.link .title{color:var(--accent)}
[data-modified] .title::after{content:" modified";color:var(--yellow);font-size:11px}
[data-inert] .title::before{content:"no effect yet ";color:var(--muted);font-size:11px;border:1px solid var(--surface2);border-radius:3px;padding:0 4px;margin-right:6px}
.control{flex:0 1 380px;min-width:0;display:flex;align-items:center;justify-content:flex-end;gap:8px}
.control.has-textarea{flex:0 1 auto;min-width:min(380px,100%);max-width:100%}
.error{flex-basis:100%;color:var(--red);font-size:12px}
.error:empty{display:none}
input[type=text],input[type=number],input[type=search],select,textarea{width:100%;min-width:0;padding:5px 8px;border:1px solid var(--surface3);border-radius:4px;background:var(--bg);color:var(--fg);font:13px ui-monospace,monospace}
textarea{resize:both;max-width:100%}
input:focus,select:focus,textarea:focus,button:focus{outline:1px solid var(--accent);outline-offset:1px}
button{flex:none;padding:4px 10px;border:1px solid var(--surface3);border-radius:4px;background:var(--surface);color:var(--fg);font:inherit;font-size:12px;cursor:pointer}
button:hover{background:var(--surface2)}
.reset{visibility:hidden}
[data-modified] .reset{visibility:visible}
.switch{width:36px;height:20px;padding:2px;border-radius:10px;background:var(--surface3);border:none}
.switch span{display:block;width:16px;height:16px;border-radius:8px;background:var(--fg)}
.switch[aria-checked=true]{background:var(--accent)}
.switch[aria-checked=true] span{margin-left:16px;background:var(--bg)}
.radios{display:flex;flex-wrap:wrap;gap:4px 14px}
.radios label{display:flex;align-items:center;gap:6px;white-space:nowrap;cursor:pointer}
.radios input[type=radio]{appearance:none;-webkit-appearance:none;width:16px;height:16px;margin:0;border:2px solid var(--surface3);border-radius:50%;background:var(--bg);cursor:pointer;flex:none}
.radios input[type=radio]:hover{border-color:var(--accent)}
.radios input[type=radio]:checked{border:5px solid var(--accent);background:var(--bg)}
.swatch{position:relative;flex:none;width:22px;height:22px;padding:0;appearance:none;-webkit-appearance:none;border-radius:4px;border:1px solid var(--surface3);cursor:pointer;overflow:hidden;background-color:var(--bg);background-clip:padding-box;background-image:linear-gradient(45deg,var(--surface2) 25%,transparent 25%),linear-gradient(-45deg,var(--surface2) 25%,transparent 25%),linear-gradient(45deg,transparent 75%,var(--surface2) 75%),linear-gradient(-45deg,transparent 75%,var(--surface2) 75%);background-size:8px 8px;background-position:0 0,0 4px,4px -4px,-4px 0}
.swatch:hover{border-color:var(--accent);background-color:var(--bg)}
.swatch-fill{position:absolute;inset:0;display:block;border-radius:3px}
.color-picker{position:fixed;z-index:100;width:228px;padding:10px;border:1px solid var(--surface3);border-radius:8px;background:var(--surface);box-shadow:0 8px 24px rgba(0,0,0,.35);display:flex;flex-direction:column;gap:8px}
.cp-sv{position:relative;width:100%;height:132px;border-radius:4px;border:1px solid var(--surface3);cursor:crosshair;user-select:none}
.cp-thumb{position:absolute;width:12px;height:12px;border:2px solid #fff;border-radius:50%;box-shadow:0 0 0 1px rgba(0,0,0,.65);transform:translate(-50%,-50%);pointer-events:none}
.cp-hue{width:100%;height:12px;margin:0;appearance:none;-webkit-appearance:none;border-radius:6px;border:1px solid var(--surface3);background:linear-gradient(to right,#f00,#ff0,#0f0,#0ff,#00f,#f0f,#f00);cursor:pointer}
.cp-hue::-webkit-slider-thumb{-webkit-appearance:none;width:14px;height:14px;border-radius:50%;background:var(--fg);border:2px solid var(--bg);box-shadow:0 0 0 1px rgba(0,0,0,.4)}
.cp-presets{display:grid;grid-template-columns:repeat(6,1fr);gap:4px}
.cp-preset{width:100%;height:20px;padding:0;appearance:none;-webkit-appearance:none;border-radius:4px;border:1px solid var(--surface3);background-clip:padding-box}
.cp-preset:hover{border-color:var(--fg)}
.cp-footer{display:flex;align-items:center;gap:6px}
.cp-footer input[type=text]{flex:1;padding:4px 6px;font-size:12px}
.cp-actions{display:flex;justify-content:flex-end;gap:6px}
.cp-preview{position:relative;flex:none;width:24px;height:24px;border-radius:4px;border:1px solid var(--surface3);overflow:hidden;background-color:var(--bg);background-clip:padding-box;background-image:linear-gradient(45deg,var(--surface2) 25%,transparent 25%),linear-gradient(-45deg,var(--surface2) 25%,transparent 25%),linear-gradient(45deg,transparent 75%,var(--surface2) 75%),linear-gradient(-45deg,transparent 75%,var(--surface2) 75%);background-size:8px 8px;background-position:0 0,0 4px,4px -4px,-4px 0}
.cp-preview span{position:absolute;inset:0;display:block;border-radius:3px}
.keymap-add{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin-bottom:20px;padding:12px;border:1px solid var(--surface2);border-radius:6px;background:var(--surface)}
.keymap-add select{flex:0 0 120px}
.keymap-add input[data-field=keys]{flex:0 0 130px}
.keymap-add input[data-field=command]{flex:2 1 180px}
.keymap-add input[data-field=desc]{flex:1 1 160px}
.keymap-add .error{flex-basis:100%}
.empty{color:var(--muted);padding:24px 8px}
"#;

const SCRIPT: &str = r##"
const send = (request) => {
  request.token = TOKEN;
  let answer = null;
  try { answer = prompt(PROMPT, JSON.stringify(request)); } catch (error) { return { ok: false, error: String(error) }; }
  try { return JSON.parse(answer || ""); } catch (error) { return { ok: false, error: "The browser did not answer." }; }
};
const lines = (text) => text.split("\n").map((line) => line.trim()).filter((line) => line.length > 0);
const control = (row) => row.querySelector(".control input:not([type=radio]), .control select, .control textarea");
const valueOf = (row) => {
  switch (row.dataset.kind) {
  case "bool": return row.querySelector(".switch").getAttribute("aria-checked") === "true" ? "false" : "true";
  case "radio": { const checked = row.querySelector("input:checked"); return checked ? checked.value : ""; }
  case "list": return JSON.stringify(lines(control(row).value));
  case "map": {
    const raw = control(row).value;
    if (row.dataset.name === "url.searchengines") return raw;
    const map = {};
    for (const line of lines(raw)) {
      const at = line.indexOf(" = ");
      if (at < 0) map[line] = ""; else map[line.slice(0, at).trim()] = line.slice(at + 3).trim();
    }
    return JSON.stringify(map);
  }
  default: return control(row).value;
  }
};
const paintSwatch = (row, value) => {
  const fill = row.querySelector(".swatch-fill");
  const input = control(row);
  const themeColor = (input && input.dataset.themeColor) || "";
  if (fill) fill.style.background = value || themeColor;
  if (input && row.dataset.kind === "color") {
    input.placeholder = themeColor ? `theme: ${themeColor}` : "";
  }
};
const show = (row, value) => {
  switch (row.dataset.kind) {
  case "bool": row.querySelector(".switch").setAttribute("aria-checked", value === "true" ? "true" : "false"); break;
  case "radio": for (const radio of row.querySelectorAll("input[type=radio]")) radio.checked = radio.value === value; break;
  default: control(row).value = value;
  }
  paintSwatch(row, value);
};
const isChangedOnly = () => changedOnly !== null && changedOnly.getAttribute("aria-checked") === "true";
const settle = (row, answer) => {
  row.querySelector(".error").textContent = answer.ok ? "" : answer.error;
  if (!answer.ok) return;
  if (answer.modified) row.setAttribute("data-modified", ""); else row.removeAttribute("data-modified");
  if (isChangedOnly()) refilter();
  if (typeof answer.value === "string") show(row, answer.value);
  if (answer.css) document.documentElement.style.cssText = answer.css;
  if (answer.theme_colors) {
    for (const colorRow of document.querySelectorAll('[data-kind="color"]')) {
      const next = answer.theme_colors[colorRow.dataset.name];
      if (typeof next !== "string") continue;
      const input = control(colorRow);
      const swatch = colorRow.querySelector(".swatch");
      if (input) input.dataset.themeColor = next;
      if (swatch) swatch.dataset.themeColor = next;
      paintSwatch(colorRow, input ? input.value : "");
    }
  }
};
// Simple floating color picker opened by clicking a color swatch button.
const clamp = (n, lo, hi) => Math.max(lo, Math.min(hi, n));
const toHex2 = (n) => clamp(Math.round(n), 0, 255).toString(16).padStart(2, "0");
const parseHex = (raw) => {
  const s = (raw || "").trim().replace(/^#/, "");
  if (/^[0-9a-f]{3}$/i.test(s)) return { r: parseInt(s[0] + s[0], 16), g: parseInt(s[1] + s[1], 16), b: parseInt(s[2] + s[2], 16), a: 255 };
  if (/^[0-9a-f]{6}$/i.test(s)) return { r: parseInt(s.slice(0, 2), 16), g: parseInt(s.slice(2, 4), 16), b: parseInt(s.slice(4, 6), 16), a: 255 };
  if (/^[0-9a-f]{8}$/i.test(s)) return { r: parseInt(s.slice(0, 2), 16), g: parseInt(s.slice(2, 4), 16), b: parseInt(s.slice(4, 6), 16), a: parseInt(s.slice(6, 8), 16) };
  return null;
};
const rgbToHsv = (r, g, b) => {
  r /= 255; g /= 255; b /= 255;
  const max = Math.max(r, g, b), min = Math.min(r, g, b), d = max - min;
  let h = 0;
  if (d !== 0) {
    if (max === r) h = ((g - b) / d) % 6;
    else if (max === g) h = (b - r) / d + 2;
    else h = (r - g) / d + 4;
    h = (h * 60 + 360) % 360;
  }
  return { h, s: max === 0 ? 0 : d / max, v: max };
};
const hsvToRgb = (h, s, v) => {
  const c = v * s, x = c * (1 - Math.abs((h / 60) % 2 - 1)), m = v - c;
  let r = 0, g = 0, b = 0;
  if (h < 60) [r, g, b] = [c, x, 0];
  else if (h < 120) [r, g, b] = [x, c, 0];
  else if (h < 180) [r, g, b] = [0, c, x];
  else if (h < 240) [r, g, b] = [0, x, c];
  else if (h < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  return { r: (r + m) * 255, g: (g + m) * 255, b: (b + m) * 255 };
};
const PALETTE_VARS = ["--bg","--surface","--surface2","--surface3","--fg","--muted","--accent","--yellow","--red","--green","--blue","--orange"];
let picker = null, pickerState = null;
const closePicker = (restore) => {
  if (!pickerState) return;
  if (restore) paintSwatch(pickerState.row, pickerState.initialValue);
  picker.hidden = true;
  pickerState = null;
};
const renderPicker = () => {
  if (!pickerState) return;
  const { h, s, v, a, row } = pickerState;
  const { r, g, b } = hsvToRgb(h, s, v);
  const hex = `#${toHex2(r)}${toHex2(g)}${toHex2(b)}${a < 255 ? toHex2(a) : ""}`;
  pickerState.hex = hex;
  picker.querySelector(".cp-sv").style.background = `linear-gradient(to top,#000,transparent),linear-gradient(to right,#fff,hsl(${h},100%,50%))`;
  const thumb = picker.querySelector(".cp-thumb");
  thumb.style.left = `${s * 100}%`;
  thumb.style.top = `${(1 - v) * 100}%`;
  picker.querySelector(".cp-hue").value = String(Math.round(h));
  picker.querySelector(".cp-hex").value = hex;
  picker.querySelector(".cp-preview span").style.background = hex;
  const fill = row.querySelector(".swatch-fill");
  if (fill) fill.style.background = hex;
};
const ensurePicker = () => {
  if (picker) return picker;
  picker = document.createElement("div");
  picker.className = "color-picker";
  picker.hidden = true;
  picker.innerHTML = `<div class="cp-sv"><div class="cp-thumb"></div></div><input class="cp-hue" type="range" min="0" max="360" step="1" aria-label="Hue"><div class="cp-presets"></div><div class="cp-footer"><div class="cp-preview"><span></span></div><input class="cp-hex" type="text" spellcheck="false" aria-label="Hex color"></div><div class="cp-actions"><button type="button" class="cp-clear">Clear</button><button type="button" class="cp-apply">Apply</button></div>`;
  document.body.appendChild(picker);
  const sv = picker.querySelector(".cp-sv");
  const hue = picker.querySelector(".cp-hue");
  const hexInput = picker.querySelector(".cp-hex");
  const updateSv = (event) => {
    if (!pickerState) return;
    const rect = sv.getBoundingClientRect();
    pickerState.s = clamp((event.clientX - rect.left) / rect.width, 0, 1);
    pickerState.v = clamp(1 - (event.clientY - rect.top) / rect.height, 0, 1);
    renderPicker();
  };
  let dragging = false;
  sv.addEventListener("mousedown", (event) => { dragging = true; updateSv(event); event.preventDefault(); });
  document.addEventListener("mousemove", (event) => { if (dragging) updateSv(event); });
  document.addEventListener("mouseup", () => { dragging = false; });
  hue.addEventListener("input", () => { if (!pickerState) return; pickerState.h = Number(hue.value); renderPicker(); });
  hexInput.addEventListener("input", () => {
    if (!pickerState) return;
    const parsed = parseHex(hexInput.value);
    if (!parsed) return;
    const hsv = rgbToHsv(parsed.r, parsed.g, parsed.b);
    pickerState.h = hsv.h; pickerState.s = hsv.s; pickerState.v = hsv.v; pickerState.a = parsed.a;
    renderPicker();
  });
  const apply = () => {
    if (!pickerState) return;
    const { row, hex } = pickerState;
    const typed = parseHex(hexInput.value) ? hexInput.value.trim() : hex;
    control(row).value = typed;
    settle(row, send({ op: "set", name: row.dataset.name, value: typed }));
    closePicker(false);
  };
  hexInput.addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); apply(); }
    else if (event.key === "Escape") { event.preventDefault(); closePicker(true); }
  });
  picker.querySelector(".cp-apply").addEventListener("click", apply);
  picker.querySelector(".cp-clear").addEventListener("click", () => {
    if (!pickerState) return;
    const { row } = pickerState;
    settle(row, send({ op: "reset", name: row.dataset.name }));
    closePicker(false);
  });
  document.addEventListener("mousedown", (event) => {
    if (!pickerState) return;
    if (picker.contains(event.target) || event.target.closest("[data-color-picker]")) return;
    closePicker(true);
  });
  document.addEventListener("keydown", (event) => { if (event.key === "Escape" && pickerState) closePicker(true); });
  return picker;
};
const openPicker = (button, row) => {
  if (pickerState && pickerState.row === row) { closePicker(true); return; }
  if (pickerState) closePicker(true);
  const el = ensurePicker();
  const styles = getComputedStyle(document.documentElement);
  const presets = el.querySelector(".cp-presets");
  presets.innerHTML = "";
  for (const cssVar of PALETTE_VARS) {
    const val = styles.getPropertyValue(cssVar).trim();
    if (!val) continue;
    const chip = document.createElement("button");
    chip.type = "button";
    chip.className = "cp-preset";
    chip.style.background = val;
    chip.title = val;
    chip.addEventListener("click", () => {
      const parsed = parseHex(val);
      if (!parsed || !pickerState) return;
      const hsv = rgbToHsv(parsed.r, parsed.g, parsed.b);
      pickerState.h = hsv.h; pickerState.s = hsv.s; pickerState.v = hsv.v; pickerState.a = parsed.a;
      renderPicker();
    });
    presets.appendChild(chip);
  }
  const input = control(row);
  const initialValue = input.value;
  const parsed = parseHex(initialValue) || parseHex(input.dataset.themeColor) || { r: 217, g: 107, b: 56, a: 255 };
  const hsv = rgbToHsv(parsed.r, parsed.g, parsed.b);
  pickerState = { row, initialValue, h: hsv.h, s: hsv.s, v: hsv.v, a: parsed.a, hex: "" };
  renderPicker();
  el.hidden = false;
  const rect = button.getBoundingClientRect();
  const pw = 228, ph = el.offsetHeight || 260;
  const left = clamp(rect.left, 8, Math.max(8, window.innerWidth - pw - 8));
  const top = rect.bottom + 6 + ph <= window.innerHeight ? rect.bottom + 6 : Math.max(8, rect.top - ph - 6);
  el.style.left = `${left}px`;
  el.style.top = `${top}px`;
};
for (const row of document.querySelectorAll("[data-setting]")) {
  const set = () => settle(row, send({ op: "set", name: row.dataset.name, value: valueOf(row) }));
  const toggle = row.querySelector(".switch");
  if (toggle) toggle.addEventListener("click", set);
  const swatchButton = row.querySelector("[data-color-picker]");
  if (swatchButton) swatchButton.addEventListener("click", () => openPicker(swatchButton, row));
  for (const element of row.querySelectorAll(".control input, .control select, .control textarea")) element.addEventListener("change", set);
  row.querySelector(".reset").addEventListener("click", () => settle(row, send({ op: "reset", name: row.dataset.name })));
}
// The addresses of the browser's pages are the browser's to open, not the engine's.
for (const link of document.querySelectorAll('a[href^="about:"]')) {
  link.addEventListener("click", (event) => {
    event.preventDefault();
    send({ op: "open", name: link.getAttribute("href") });
  });
}
for (const button of document.querySelectorAll("[data-op]")) {
  button.addEventListener("click", (event) => {
    event.preventDefault();
    const request = { op: button.dataset.op, name: button.dataset.name || "" };
    if (button.dataset.mode) request.mode = button.dataset.mode;
    if (button.dataset.keys) request.keys = button.dataset.keys;
    const answer = send(request);
    if (!answer.ok) alert(answer.error);
    else if (button.dataset.op === "unbind") window.location.reload();
  });
}
const keymapForm = document.getElementById("keymap-add");
if (keymapForm) {
  const errEl = keymapForm.querySelector(".error");
  const submit = () => {
    const mode = keymapForm.querySelector('[data-field="mode"]').value;
    const keys = keymapForm.querySelector('[data-field="keys"]').value.trim();
    const command = keymapForm.querySelector('[data-field="command"]').value.trim();
    const desc = keymapForm.querySelector('[data-field="desc"]').value.trim();
    if (!keys || !command) { errEl.textContent = "Keys and command are required."; return; }
    const answer = send({ op: "bind", mode, keys, command, desc });
    if (!answer.ok) { errEl.textContent = answer.error; return; }
    window.location.reload();
  };
  keymapForm.querySelector("button").addEventListener("click", submit);
  for (const input of keymapForm.querySelectorAll("input")) {
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter") { event.preventDefault(); submit(); }
    });
  }
}
const filter = document.getElementById("filter");
const count = document.getElementById("count");
const changedOnly = document.getElementById("changed");
// The rows are read once; a filter then only touches the rows whose visibility changes, as each change costs a layout.
const sections = [...document.querySelectorAll("section")].map((section) => ({
  section,
  entry: document.querySelector(`nav a[href="#${section.id}"]`),
  shown: true,
  rows: [...section.querySelectorAll(".row")].map((row) => {
    const titleEl = row.querySelector(".title");
    const detailEl = row.querySelector(".detail");
    const valueEl = row.querySelector(".value");
    return {
      row,
      search: row.dataset.search,
      isSetting: row.hasAttribute("data-setting"),
      shown: true,
      highlighted: false,
      titleEl,
      titleText: titleEl ? titleEl.textContent : "",
      detailEl,
      detailText: detailEl ? detailEl.textContent : "",
      valueEl,
      valueText: valueEl ? valueEl.textContent : "",
    };
  }),
}));
const total = sections.reduce((sum, section) => sum + section.rows.length, 0);
const escHtml = (text) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const fuzzyMatch = (haystack, needle) => {
  if (!needle) return [];
  const lower = haystack.toLowerCase();
  const exact = lower.indexOf(needle);
  if (exact >= 0) {
    const out = [];
    for (let i = 0; i < needle.length; i++) out.push(exact + i);
    return out;
  }
  const n = lower.length;
  const m = needle.length;
  if (m > n) return null;
  // Fast subsequence existence check before DP.
  let qi = 0;
  for (let i = 0; i < n && qi < m; i++) {
    if (lower[i] === needle[qi]) qi++;
  }
  if (qi < m) return null;
  // Prefer word boundaries and consecutive runs (fzf-style alignment).
  const NEG = -1e9;
  const dp = Array.from({ length: m }, () => new Float64Array(n).fill(NEG));
  const prev = Array.from({ length: m }, () => new Int32Array(n).fill(-1));
  const bonus = (i) => (i === 0 || ". _-/".includes(lower[i - 1]) ? 8 : 0);
  for (let j = 0; j < n; j++) {
    if (lower[j] === needle[0]) dp[0][j] = 10 + bonus(j) - j * 0.01;
  }
  for (let i = 1; i < m; i++) {
    let bestScore = NEG;
    let bestIdx = -1;
    for (let j = 1; j < n; j++) {
      const k = j - 1;
      if (dp[i - 1][k] > NEG / 2 && dp[i - 1][k] > bestScore) {
        bestScore = dp[i - 1][k];
        bestIdx = k;
      }
      if (lower[j] !== needle[i]) continue;
      let score = NEG;
      let from = -1;
      if (dp[i - 1][j - 1] > NEG / 2) {
        score = dp[i - 1][j - 1] + 10 + bonus(j) + 12;
        from = j - 1;
      }
      if (bestIdx >= 0) {
        const gap = j - bestIdx - 1;
        const jumpScore = bestScore + 10 + bonus(j) - Math.min(gap, 6);
        if (jumpScore > score) { score = jumpScore; from = bestIdx; }
      }
      dp[i][j] = score;
      prev[i][j] = from;
    }
  }
  let end = -1;
  let maxScore = NEG;
  for (let j = 0; j < n; j++) {
    if (dp[m - 1][j] > maxScore) { maxScore = dp[m - 1][j]; end = j; }
  }
  if (end < 0) return null;
  const indices = new Array(m);
  let cur = end;
  for (let i = m - 1; i >= 0; i--) {
    indices[i] = cur;
    cur = prev[i][cur];
  }
  return indices;
};
const highlightText = (text, words) => {
  const marked = new Array(text.length).fill(false);
  let any = false;
  for (const word of words) {
    const hits = fuzzyMatch(text, word);
    if (!hits) continue;
    for (const idx of hits) { marked[idx] = true; any = true; }
  }
  if (!any) return null;
  let out = "";
  let i = 0;
  while (i < text.length) {
    const isHit = marked[i];
    let j = i + 1;
    while (j < text.length && marked[j] === isHit) j++;
    const chunk = escHtml(text.slice(i, j));
    out += isHit ? `<mark class="match">${chunk}</mark>` : chunk;
    i = j;
  }
  return out;
};
const setHighlight = (el, text, words) => {
  if (!el) return;
  if (words.length === 0) {
    el.textContent = text;
    return;
  }
  const html = highlightText(text, words);
  if (html === null) el.textContent = text;
  else el.innerHTML = html;
};
const refilter = () => {
  const words = filter.value.toLowerCase().split(/\s+/).filter((word) => word.length > 0);
  const onlyChanged = isChangedOnly();
  let shown = 0;
  for (const group of sections) {
    let any = false;
    for (const item of group.rows) {
      const target = item.isSetting ? item.titleText.toLowerCase() : item.search;
      const matches = (!onlyChanged || item.row.hasAttribute("data-modified")) && words.every((word) => fuzzyMatch(target, word) !== null);
      if (matches !== item.shown) { item.row.hidden = !matches; item.shown = matches; }
      if (matches) {
        if (words.length > 0 || item.highlighted) {
          setHighlight(item.titleEl, item.titleText, words);
          if (!item.isSetting) {
            setHighlight(item.detailEl, item.detailText, words);
            setHighlight(item.valueEl, item.valueText, words);
          }
          item.highlighted = words.length > 0;
        }
        any = true;
        shown++;
      } else if (item.highlighted) {
        setHighlight(item.titleEl, item.titleText, []);
        if (!item.isSetting) {
          setHighlight(item.detailEl, item.detailText, []);
          setHighlight(item.valueEl, item.valueText, []);
        }
        item.highlighted = false;
      }
    }
    if (any !== group.shown) {
      group.section.hidden = !any;
      if (group.entry) group.entry.hidden = !any;
      group.shown = any;
    }
  }
  count.textContent = shown === total ? `${total}` : `${shown} of ${total}`;
  updateActiveSection();
};
const header = document.querySelector("header");
let activeEntry = null;
const setActiveEntry = (entry) => {
  if (entry === activeEntry) return;
  if (activeEntry) {
    activeEntry.classList.remove("active");
    activeEntry.removeAttribute("aria-current");
  }
  activeEntry = entry;
  if (activeEntry) {
    activeEntry.classList.add("active");
    activeEntry.setAttribute("aria-current", "true");
    if (activeEntry.scrollIntoView) activeEntry.scrollIntoView({ block: "nearest" });
  }
};
const updateActiveSection = () => {
  const visible = sections.filter((group) => group.shown && group.entry);
  if (visible.length === 0) { setActiveEntry(null); return; }
  const atBottom = window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 2;
  if (atBottom) { setActiveEntry(visible[visible.length - 1].entry); return; }
  const cutoff = (header ? header.getBoundingClientRect().bottom : 90) + 24;
  let current = visible[0].entry;
  for (const group of visible) {
    if (group.section.getBoundingClientRect().top <= cutoff) current = group.entry;
    else break;
  }
  setActiveEntry(current);
};
let scrollPending = 0;
const scheduleActiveUpdate = () => {
  if (!scrollPending) scrollPending = requestAnimationFrame(() => { scrollPending = 0; updateActiveSection(); });
};
window.addEventListener("scroll", scheduleActiveUpdate, { passive: true });
window.addEventListener("resize", scheduleActiveUpdate);
for (const group of sections) {
  if (group.entry) group.entry.addEventListener("click", () => setActiveEntry(group.entry));
}
let pending = 0;
filter.addEventListener("input", () => { if (!pending) pending = requestAnimationFrame(() => { pending = 0; refilter(); }); });
if (changedOnly) changedOnly.addEventListener("click", () => {
  changedOnly.setAttribute("aria-checked", isChangedOnly() ? "false" : "true");
  refilter();
});
refilter();
"##;

fn settings_section_icon(group: &str) -> &'static str {
    match group {
        "aliases" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 13a5 5 0 0 0 7.5.5l2-2a5 5 0 0 0-7-7l-1.2 1.2"/><path d="M14 11a5 5 0 0 0-7.5-.5l-2 2a5 5 0 0 0 7 7l1.2-1.2"/></svg>"#,
        "bindings" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="5" width="20" height="14" rx="2"/><line x1="6" y1="10" x2="6.01" y2="10"/><line x1="10" y1="10" x2="10.01" y2="10"/><line x1="14" y1="10" x2="14.01" y2="10"/><line x1="18" y1="10" x2="18.01" y2="10"/><line x1="7" y1="15" x2="17" y2="15"/></svg>"#,
        "colors" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><circle cx="9" cy="10" r="1.2"/><circle cx="15" cy="10" r="1.2"/><circle cx="12" cy="7.5" r="1.2"/><circle cx="14.5" cy="14.5" r="1.5"/></svg>"#,
        "completion" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="4 7 8 11 4 15"/><line x1="12" y1="8" x2="20" y2="8"/><line x1="12" y1="12" x2="20" y2="12"/><line x1="12" y1="16" x2="18" y2="16"/></svg>"#,
        "config" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>"#,
        "confirm_quit" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" y1="12" x2="9" y2="12"/></svg>"#,
        "content" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>"#,
        "crash_report" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10.3 3.9L1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/></svg>"#,
        "downloads" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12"/><polyline points="7 10 12 15 17 10"/><path d="M5 20h14"/></svg>"#,
        "editor" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/></svg>"#,
        "extensions" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2L3 7v10l9 5 9-5V7z"/><polyline points="3 7 12 12 21 7"/><line x1="12" y1="22" x2="12" y2="12"/></svg>"#,
        "fileselect" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>"#,
        "fonts" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="4 7 4 4 20 4 20 7"/><line x1="12" y1="4" x2="12" y2="20"/><line x1="8" y1="20" x2="16" y2="20"/></svg>"#,
        "hints" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3"/></svg>"#,
        "input" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 3l14 9-6 1.5L9.5 20z"/></svg>"#,
        "keyhint" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 9h2M11 9h6M7 14h10"/></svg>"#,
        "messages" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/></svg>"#,
        "plugins" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2v6M12 16v6M4.9 4.9l4.2 4.2M14.9 14.9l4.2 4.2M2 12h6M16 12h6"/></svg>"#,
        "prompt" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/></svg>"#,
        "scrolling" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="7 8 12 3 17 8"/><polyline points="7 16 12 21 17 16"/></svg>"#,
        "search" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16.65" y2="16.65"/></svg>"#,
        "session" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><polyline points="12 7 12 12 15.5 14"/></svg>"#,
        "spellcheck" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="4 12 9 17 20 6"/></svg>"#,
        "statusbar" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="4" width="20" height="16" rx="2"/><line x1="2" y1="15" x2="22" y2="15"/></svg>"#,
        "tabs" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="5" width="20" height="14" rx="2"/><path d="M2 10h20M8 5v5M14 5v5"/></svg>"#,
        "ui" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"/><line x1="9" y1="3" x2="9" y2="21"/></svg>"#,
        "url" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><line x1="3" y1="12" x2="21" y2="12"/><path d="M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/></svg>"#,
        "window" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="4" width="20" height="16" rx="2"/><line x1="2" y1="8" x2="22" y2="8"/></svg>"#,
        "zoom" => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16.65" y2="16.65"/><line x1="11" y1="8" x2="11" y2="14"/><line x1="8" y1="11" x2="14" y2="11"/></svg>"#,
        _ => r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"/><circle cx="12" cy="12" r="9"/></svg>"#,
    }
}

/// The whole HTML document of a page.
pub fn render_page(
    view: BuiltinView,
    data: &PageData,
    filter: Option<&str>,
    theme: &ResolvedTheme,
    token: &str,
) -> String {
    let sections = sections_of(view, data);
    let mut tabs = String::new();
    for page in BuiltinView::ALL.into_iter().filter(|page| *page != BuiltinView::About) {
        let current = if page == view {
            " class=\"current\" aria-selected=\"true\""
        } else {
            ""
        };
        let _ = write!(
            tabs,
            "<a href=\"{}\" role=\"tab\"{current}>{}</a>",
            page.url(),
            page.label()
        );
    }
    let has_headings = sections.len() > 1;
    let mut nav = String::from("<h3>On this page</h3>");
    let mut body = String::new();
    for (index, (group, rows)) in sections.iter().enumerate() {
        let id = anchor(&format!("{index}-{group}"));
        let title = escape(&group.replace('_', " "));
        let icon = if view == BuiltinView::Settings {
            settings_section_icon(group)
        } else {
            ""
        };
        if has_headings {
            let _ = write!(nav, "<a href=\"#{id}\">{icon}<span>{title}</span></a>");
        }
        let _ = write!(body, "<section id=\"{id}\">");
        if has_headings {
            let _ = write!(body, "<h2>{icon}<span>{title}</span></h2>");
        }
        for row in rows {
            body.push_str(&row.html());
        }
        body.push_str("</section>");
    }
    if sections.is_empty() {
        let _ = write!(body, "<p class=\"empty\">{}</p>", empty_text(view));
    }
    let header_button = match view {
        BuiltinView::Messages if !data.messages.is_empty() => "<button data-op=\"clear-messages\">Clear</button>",
        BuiltinView::Settings => {
            "<div class=\"toggle\"><button id=\"changed\" class=\"switch\" role=\"switch\" aria-checked=\"false\" \
             aria-label=\"Changed only\"><span></span></button><label for=\"changed\">Changed only</label></div>"
        }
        _ => "",
    };
    let keymap_form = if view == BuiltinView::KeyMap {
        let mut options = String::new();
        for mode in Mode::ALL {
            let _ = write!(
                options,
                "<option value=\"{}\">{}</option>",
                escape(mode.as_str()),
                escape(mode.as_str())
            );
        }
        format!(
            "<div id=\"keymap-add\" class=\"keymap-add\">\
             <select data-field=\"mode\" aria-label=\"Mode\">{options}</select>\
             <input type=\"text\" data-field=\"keys\" placeholder=\"Keys (e.g. gH)\" aria-label=\"Keys\">\
             <input type=\"text\" data-field=\"command\" placeholder=\"Command (e.g. tab-prev)\" aria-label=\"Command\">\
             <input type=\"text\" data-field=\"desc\" placeholder=\"Description (optional)\" aria-label=\"Description\">\
             <button type=\"button\">Add keymap</button>\
             <div class=\"error\"></div></div>"
        )
    } else {
        String::new()
    };
    let label = view.label();
    let icon_color = format!("#{:06x}", theme.palette.accent >> 8);
    let icon_svg = view
        .icon_svg()
        .replace("currentColor", &icon_color)
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('"', "'");
    format!(
        "<!DOCTYPE html><html style=\"{css}\"><head><meta charset=\"utf-8\"><title>{label}</title>\
         <link rel=\"icon\" type=\"image/svg+xml\" href=\"data:image/svg+xml,{icon_svg}\">\
         <style>{STYLE}</style></head>\
         <body><header><div class=\"bar\"><h1>{label}</h1>\
         <input id=\"filter\" type=\"search\" placeholder=\"Filter\" aria-label=\"Filter\" value=\"{filter}\">\
         <span id=\"count\"></span>{header_button}</div><div class=\"tabs\" role=\"tablist\">{tabs}</div></header>\
         {layout}<main>{keymap_form}{body}</main></div>\
         <script>const TOKEN = \"{token}\"; const PROMPT = \"{PAGE_PROMPT}\";{SCRIPT}</script></body></html>",
        css = theme_css(theme),
        layout = if has_headings {
            format!("<div class=\"layout\"><nav aria-label=\"Sections\">{nav}</nav>")
        } else {
            "<div class=\"layout single\">".to_owned()
        },
        filter = escape(filter.unwrap_or("")),
        token = escape(token),
    )
}

#[cfg(test)]
mod builtin_views_tests;
