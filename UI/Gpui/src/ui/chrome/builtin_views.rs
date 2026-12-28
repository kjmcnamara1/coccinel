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
pub const PAGE_PROMPT: &str = "coccinel:internal-page";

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

    /// The page an address opens, and the filter that its `?q=` gives. The addresses of Ladybird's own pages that
    /// Coccinel has no page for open the list of pages.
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
    Color,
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
        "--bg:{};--surface:{};--surface2:{};--surface3:{};--fg:{};--muted:{};--accent:{};--red:{};--green:{};--yellow:{};color-scheme:{}",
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
        SettingControl::Color => (
            "text",
            format!(
                "<span class=\"swatch\" style=\"background:{value}\"></span>\
                 <input type=\"text\" spellcheck=\"false\" value=\"{value}\" aria-label=\"{name}\">"
            ),
        ),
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
                    push(mode.as_str(), Row::new(&binding.keys, &desc, &binding.command));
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
                push("Coccinel", Row::new(name, value, ""));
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
nav a{display:block;padding:3px 8px;border-radius:4px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;text-transform:capitalize}
nav a:hover{background:var(--surface2);color:var(--fg)}
section{scroll-margin-top:calc(var(--header) + 12px)}
h2{margin:28px 0 8px;padding-bottom:6px;font-size:20px;font-weight:600;color:var(--fg);text-transform:capitalize;border-bottom:1px solid var(--surface2)}
section:first-child h2{margin-top:0}
@media (max-width:800px){.layout{grid-template-columns:minmax(0,1fr)}nav{display:none}}
.row{display:flex;flex-wrap:wrap;align-items:center;gap:6px 16px;padding:8px;border-radius:4px;border-bottom:1px solid var(--surface)}
.row:hover{background:var(--surface)}
.text{flex:1 1 280px;min-width:0}
.title{overflow-wrap:anywhere}
.detail{color:var(--muted);font-size:12px;overflow-wrap:anywhere}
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
.radios label{display:flex;align-items:center;gap:4px;white-space:nowrap}
.swatch{flex:none;width:18px;height:18px;border-radius:3px;border:1px solid var(--surface3)}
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
const show = (row, value) => {
  switch (row.dataset.kind) {
  case "bool": row.querySelector(".switch").setAttribute("aria-checked", value === "true" ? "true" : "false"); break;
  case "radio": for (const radio of row.querySelectorAll("input[type=radio]")) radio.checked = radio.value === value; break;
  default: control(row).value = value;
  }
  const swatch = row.querySelector(".swatch");
  if (swatch) swatch.style.background = value;
};
const isChangedOnly = () => changedOnly !== null && changedOnly.getAttribute("aria-checked") === "true";
const settle = (row, answer) => {
  row.querySelector(".error").textContent = answer.ok ? "" : answer.error;
  if (!answer.ok) return;
  if (answer.modified) row.setAttribute("data-modified", ""); else row.removeAttribute("data-modified");
  if (isChangedOnly()) refilter();
  if (typeof answer.value === "string") show(row, answer.value);
  if (answer.css) document.documentElement.style.cssText = answer.css;
};
for (const row of document.querySelectorAll("[data-setting]")) {
  const set = () => settle(row, send({ op: "set", name: row.dataset.name, value: valueOf(row) }));
  const toggle = row.querySelector(".switch");
  if (toggle) toggle.addEventListener("click", set);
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
    const answer = send({ op: button.dataset.op, name: button.dataset.name || "" });
    if (!answer.ok) alert(answer.error);
  });
}
const filter = document.getElementById("filter");
const count = document.getElementById("count");
const changedOnly = document.getElementById("changed");
// The rows are read once; a filter then only touches the rows whose visibility changes, as each change costs a layout.
const sections = [...document.querySelectorAll("section")].map((section) => ({
  section,
  entry: document.querySelector(`nav a[href="#${section.id}"]`),
  shown: true,
  rows: [...section.querySelectorAll(".row")].map((row) => ({ row, search: row.dataset.search, shown: true })),
}));
const total = sections.reduce((sum, section) => sum + section.rows.length, 0);
const refilter = () => {
  const words = filter.value.toLowerCase().split(/\s+/).filter((word) => word.length > 0);
  const onlyChanged = isChangedOnly();
  let shown = 0;
  for (const group of sections) {
    let any = false;
    for (const item of group.rows) {
      const matches = (!onlyChanged || item.row.hasAttribute("data-modified")) && words.every((word) => item.search.includes(word));
      if (matches !== item.shown) { item.row.hidden = !matches; item.shown = matches; }
      if (matches) { any = true; shown++; }
    }
    if (any !== group.shown) {
      group.section.hidden = !any;
      if (group.entry) group.entry.hidden = !any;
      group.shown = any;
    }
  }
  count.textContent = shown === total ? `${total}` : `${shown} of ${total}`;
};
let pending = 0;
filter.addEventListener("input", () => { if (!pending) pending = requestAnimationFrame(() => { pending = 0; refilter(); }); });
if (changedOnly) changedOnly.addEventListener("click", () => {
  changedOnly.setAttribute("aria-checked", isChangedOnly() ? "false" : "true");
  refilter();
});
refilter();
"##;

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
        if has_headings {
            let _ = write!(nav, "<a href=\"#{id}\">{title}</a>");
        }
        let _ = write!(body, "<section id=\"{id}\">");
        if has_headings {
            let _ = write!(body, "<h2>{title}</h2>");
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
    let label = view.label();
    format!(
        "<!DOCTYPE html><html style=\"{css}\"><head><meta charset=\"utf-8\"><title>{label}</title><style>{STYLE}</style></head>\
         <body><header><div class=\"bar\"><h1>{label}</h1>\
         <input id=\"filter\" type=\"search\" placeholder=\"Filter\" aria-label=\"Filter\" value=\"{filter}\">\
         <span id=\"count\"></span>{header_button}</div><div class=\"tabs\" role=\"tablist\">{tabs}</div></header>\
         {layout}<main>{body}</main></div>\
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
