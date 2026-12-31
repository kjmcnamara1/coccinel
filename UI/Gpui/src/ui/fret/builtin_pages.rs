/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Rendering, serving, and handling prompt-based requests for built-in `about:` pages.

use std::path::PathBuf;

use gpui::{Context, Window};

use crate::config::{SettingMeta, SettingType, all_settings, setting_meta};
use crate::contract::{ConfigAccess, MessageLevel, Mode, OpenTarget};
use crate::modal::{BindingOrigin, BrowserCommand};
use crate::types::ViewId;
use crate::ui::Shell;
use crate::ui::chrome::{
    self, BuiltinView, HelpCommandEntry, KeyBindingEntry, PageData, PluginEntry, SettingControl,
    SettingEntry as ChromeSettingEntry, control_text, render_page, theme_css,
};

/// The token that the browser's pages send with their requests; a web page cannot know it.
fn page_token() -> &'static str {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut token = String::new();
        for _ in 0..2 {
            // RandomState is seeded from the system's randomness.
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u8(0);
            token.push_str(&format!("{:016x}", hasher.finish()));
        }
        token
    })
}

#[derive(Debug, PartialEq, Eq, serde::Deserialize)]
pub(super) struct PageRequest {
    token: String,
    op: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    keys: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    desc: String,
}

pub(super) fn parse_page_request(text: &str, token: &str) -> Result<PageRequest, String> {
    let request: PageRequest = serde_json::from_str(text).map_err(|error| format!("bad request: {error}"))?;
    if request.token != token {
        return Err("the request did not come from a browser page".to_owned());
    }
    Ok(request)
}

/// The control that edits a setting on the settings page.
fn setting_control(
    meta: &SettingMeta,
    themes: &[String],
    base_theme: &crate::contract::ResolvedTheme,
) -> SettingControl {
    if matches!(meta.name, "ui.theme" | "ui.auto_theme.dark" | "ui.auto_theme.light") {
        return SettingControl::Choice(themes.to_vec());
    }
    match meta.setting_type {
        SettingType::Bool => SettingControl::Switch,
        SettingType::Int => SettingControl::Number {
            is_float: false,
            min: meta.min_int,
            max: meta.max_int,
        },
        SettingType::Float => SettingControl::Number {
            is_float: true,
            min: None,
            max: None,
        },
        SettingType::String => SettingControl::Text,
        SettingType::Color => SettingControl::Color {
            theme_color: crate::config::themes::color_for_key(base_theme, meta.name)
                .map(crate::config::themes::format_hex_color)
                .unwrap_or_default(),
        },
        SettingType::TriState | SettingType::Enum(_) => {
            SettingControl::Choice(meta.possible_values().iter().map(|value| (*value).to_owned()).collect())
        }
        SettingType::StringList | SettingType::EnumList(_) => SettingControl::List,
        SettingType::StringMap => SettingControl::Map,
    }
}

impl Shell {
    /// Rewrites and reloads the browser's pages that are open, so they take a new theme. The page that asked for
    /// the change restyles itself, and keeps its scroll position and focus.
    pub(super) fn refresh_builtin_pages(&mut self) {
        let open: Vec<(ViewId, BuiltinView)> = self
            .panes
            .iter()
            .filter(|pane| Some(pane.view) != self.fret.answering_view)
            .filter_map(|pane| BuiltinView::for_url(&pane.state.url).map(|(page, _)| (pane.view, page)))
            .collect();
        for (view, page) in open {
            if self.write_builtin_page(page, None).is_some() {
                self.hub.reload(view);
            }
        }
    }

    /// Opens one of the browser's pages, in a new tab unless a target is given.
    pub(super) fn open_builtin_page(
        &mut self,
        page: BuiltinView,
        filter: Option<String>,
        target: OpenTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut url = page.url();
        if let Some(filter) = filter {
            url = format!(
                "{url}?q={}",
                filter.replace('%', "%25").replace(' ', "%20").replace('&', "%26")
            );
        }
        let target = if target == OpenTarget::Current {
            OpenTarget::Tab
        } else {
            target
        };
        self.open_url_with_target(&url, target, window, cx);
    }

    /// Where the browser's pages are written for the engine to load.
    fn pages_dir(&self) -> PathBuf {
        self.fret.app.borrow().config.paths().data_dir.join("pages")
    }

    /// Loads `url` in `view`; the address of one of the browser's pages loads that page.
    pub(in crate::ui) fn load_url(&mut self, view: ViewId, url: &str) {
        match BuiltinView::for_url(url) {
            Some((page, filter)) => self.serve_builtin_page(view, page, filter.as_deref()),
            None => self.hub.load(view, url),
        }
    }

    /// Writes one of the browser's pages and loads it into a view.
    /// shortcut: back and reload show a page as it was last written, which is when it opened or, for the settings,
    /// when one changed; regenerate pages when the engine loads them if the other pages need to be fresher.
    pub(in crate::ui) fn serve_builtin_page(&mut self, view: ViewId, page: BuiltinView, filter: Option<&str>) {
        if let Some(file) = self.write_builtin_page(page, filter) {
            self.hub.load(view, &chrome::file_url(&file));
        }
    }

    fn write_builtin_page(&mut self, page: BuiltinView, filter: Option<&str>) -> Option<PathBuf> {
        let data = self.builtin_page_data(page);
        let theme = self.fret.app.borrow().config.theme();
        let html = render_page(page, &data, filter, &theme, page_token());
        let dir = self.pages_dir();
        let file = page.file(&dir);
        match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, html)) {
            Ok(()) => Some(file),
            Err(error) => {
                let message = format!("Could not write {}: {error}", file.display());
                self.push_status_message(MessageLevel::Error, "pages", message);
                None
            }
        }
    }

    /// The address to show for `url`: the `about:` address of one of the browser's pages, or `url` itself.
    pub(in crate::ui) fn shown_url(&self, url: &str) -> String {
        BuiltinView::for_file_url(url, &self.pages_dir()).map_or_else(|| url.to_owned(), BuiltinView::url)
    }

    /// Whether `view` shows one of the browser's pages, the only pages whose requests the browser answers.
    pub(in crate::ui) fn is_builtin_page(&self, view: ViewId) -> bool {
        self.pane_of(view)
            .and_then(|index| BuiltinView::for_url(&self.panes[index].state.url))
            .is_some()
    }

    fn builtin_page_data(&self, page: BuiltinView) -> PageData {
        let mut data = PageData {
            links: self.builtin_links(page),
            ..PageData::default()
        };
        let app = self.fret.app.borrow();
        match page {
            BuiltinView::Help => {
                data.help_entries = self
                    .fret
                    .modal
                    .commands()
                    .all_commands()
                    .into_iter()
                    .map(|meta| HelpCommandEntry {
                        category: if meta.is_lua { "Lua" } else { "Commands" }.to_owned(),
                        command: format!(":{}", meta.name),
                        desc: meta.desc,
                        shortcut: None,
                    })
                    .collect();
            }
            BuiltinView::KeyMap => {
                data.keybindings = self
                    .fret
                    .modal
                    .keymap()
                    .list_bindings(None)
                    .into_iter()
                    .map(|binding| KeyBindingEntry {
                        mode: binding.mode,
                        keys: binding.keys_display,
                        command: binding.command,
                        desc: binding.desc,
                    })
                    .collect();
            }
            BuiltinView::Settings => {
                let themes = app.config.available_themes();
                let base_theme = app.config.base_theme();
                data.settings = all_settings()
                    .iter()
                    .map(|meta| {
                        let value = app.config.get(meta.name).unwrap_or_else(|| meta.default.clone());
                        let (is_modified, shown_value) = if meta.name == "url.searchengines" {
                            let engines = app.config.search_engine_list();
                            if !engines.is_empty() {
                                (true, crate::config::search_rules::format_settings_lines(&engines))
                            } else {
                                (false, String::new())
                            }
                        } else {
                            (value != meta.default, control_text(&value))
                        };
                        ChromeSettingEntry {
                            group: meta.name.split('.').next().unwrap_or("general").to_owned(),
                            name: meta.name.to_owned(),
                            is_modified,
                            has_effect: crate::config::schema::has_effect(meta.name),
                            value: shown_value,
                            default_value: meta.default.to_display_string(),
                            description: meta.description.to_owned(),
                            control: setting_control(meta, &themes, &base_theme),
                        }
                    })
                    .collect();
            }
            BuiltinView::Plugins => {
                data.plugins = app
                    .lua
                    .list_plugins()
                    .into_iter()
                    .map(|info| PluginEntry {
                        name: info.name,
                        version: String::new(),
                        status: format!("{:?}", info.status),
                        enabled: true,
                        description: info.description,
                        approved_permissions: vec![format!("{:?}", info.approved_permissions)],
                        requested_permissions: vec![format!("{:?}", info.requested_permissions)],
                    })
                    .collect();
            }
            BuiltinView::Messages => data.messages = app.messages.clone(),
            BuiltinView::Version => {
                let paths = app.config.paths();
                data.facts = vec![
                    ("Version".to_owned(), env!("CARGO_PKG_VERSION").to_owned()),
                    ("Engine".to_owned(), "Ladybird".to_owned()),
                    ("Config".to_owned(), paths.config_dir.display().to_string()),
                    ("Data".to_owned(), paths.data_dir.display().to_string()),
                ];
            }
            BuiltinView::History | BuiltinView::Bookmarks | BuiltinView::Downloads | BuiltinView::About => {}
        }
        data
    }

    /// Answers a request of one of the browser's pages, which it sends through `prompt()`.
    pub(in crate::ui) fn answer_page_request(
        &mut self,
        view: ViewId,
        request_id: u64,
        request: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = match parse_page_request(request, page_token()) {
            Ok(request) => self.run_page_request(view, request, window, cx),
            Err(error) => serde_json::json!({ "ok": false, "error": error }),
        };
        self.hub.answer_prompt(request_id, Some(&answer.to_string()));
    }

    fn run_page_request(
        &mut self,
        view: ViewId,
        request: PageRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> serde_json::Value {
        let fail = |error: String| serde_json::json!({ "ok": false, "error": error });
        match request.op.as_str() {
            "set" | "reset" => {
                if request.name == "url.searchengines" {
                    if request.op == "set" {
                        let result = {
                            let mut app = self.fret.app.borrow_mut();
                            let res = app.config.set_search_engines_from_settings_text(&request.value);
                            if res.is_ok() {
                                let _ = app.config.save_autoconfig();
                                app.sync_lua_settings();
                            }
                            res
                        };
                        match result {
                            Ok(engines) => {
                                self.write_builtin_page(BuiltinView::Settings, None);
                                let formatted = crate::config::search_rules::format_settings_lines(&engines);
                                return serde_json::json!({
                                    "ok": true,
                                    "value": formatted,
                                    "modified": !engines.is_empty(),
                                });
                            }
                            Err(error) => return fail(error.to_string()),
                        }
                    } else {
                        let mut app = self.fret.app.borrow_mut();
                        app.config.clear_structured_search_engines();
                        let _ = app.config.set_search_rules_text("");
                    }
                }
                let result = {
                    let mut app = self.fret.app.borrow_mut();
                    let result = if request.op == "set" {
                        app.config.set_from_str(&request.name, &request.value, None).map(|_| ())
                    } else {
                        app.config.unset_setting(&request.name, None)
                    };
                    if result.is_ok() {
                        let _ = app.config.save_autoconfig();
                        app.sync_lua_settings();
                    }
                    result
                };
                if let Err(error) = result {
                    return fail(error.to_string());
                }
                let Some(meta) = setting_meta(&request.name) else {
                    return fail(format!("no setting {}", request.name));
                };
                let value = self
                    .fret
                    .app
                    .borrow()
                    .config
                    .get(&request.name)
                    .unwrap_or_else(|| meta.default.clone());
                self.fret.answering_view = Some(view);
                self.after_setting_changed(&request.name, &value, window, cx);
                self.fret.answering_view = None;
                self.write_builtin_page(BuiltinView::Settings, None);
                let (theme, base_theme) = {
                    let app = self.fret.app.borrow();
                    (app.config.theme(), app.config.base_theme())
                };
                let mut answer = serde_json::json!({
                    "ok": true,
                    "value": control_text(&value),
                    "modified": value != meta.default,
                    "css": theme_css(&theme),
                });
                if matches!(
                    request.name.as_str(),
                    "ui.theme" | "ui.auto_theme.dark" | "ui.auto_theme.light"
                ) {
                    let mut theme_colors = serde_json::Map::new();
                    for item in all_settings() {
                        if item.setting_type == SettingType::Color
                            && let Some(color) = crate::config::themes::color_for_key(&base_theme, item.name)
                        {
                            theme_colors.insert(
                                item.name.to_owned(),
                                serde_json::Value::String(crate::config::themes::format_hex_color(color)),
                            );
                        }
                    }
                    answer["theme_colors"] = serde_json::Value::Object(theme_colors);
                }
                answer
            }
            "reload-plugin" => {
                let result = self.fret.app.borrow_mut().lua.reload_plugin(&request.name);
                match result {
                    Ok(actions) => {
                        self.apply_lua_actions(actions, window, cx);
                        self.serve_builtin_page(view, BuiltinView::Plugins, None);
                        serde_json::json!({ "ok": true })
                    }
                    Err(error) => fail(error.to_string()),
                }
            }
            "open" => {
                self.load_url(view, &request.name);
                serde_json::json!({ "ok": true })
            }
            "clear-messages" => {
                self.execute_browser_command(BrowserCommand::ClearMessages, window, cx);
                self.serve_builtin_page(view, BuiltinView::Messages, None);
                serde_json::json!({ "ok": true })
            }
            "bind" => {
                let Some(mode) = Mode::from_name(request.mode.trim()) else {
                    return fail(format!("unknown mode '{}'", request.mode));
                };
                let keys = request.keys.trim();
                let command = request.command.trim();
                if keys.is_empty() || command.is_empty() {
                    return fail("keys and command are required".to_owned());
                }
                let desc = (!request.desc.trim().is_empty()).then(|| request.desc.trim().to_owned());
                if let Err(error) =
                    self.fret
                        .modal
                        .keymap_mut()
                        .bind(mode, keys, command, desc, None, BindingOrigin::Config)
                {
                    return fail(error.to_string());
                }
                {
                    let mut app = self.fret.app.borrow_mut();
                    app.config.bind(mode, keys.to_owned(), command.to_owned());
                    let _ = app.config.save_autoconfig();
                }
                self.write_builtin_page(BuiltinView::KeyMap, None);
                serde_json::json!({ "ok": true })
            }
            "unbind" => {
                let Some(mode) = Mode::from_name(request.mode.trim()) else {
                    return fail(format!("unknown mode '{}'", request.mode));
                };
                let keys = request.keys.trim();
                if keys.is_empty() {
                    return fail("keys are required".to_owned());
                }
                let _ = self.fret.modal.keymap_mut().unbind(mode, keys, None);
                {
                    let mut app = self.fret.app.borrow_mut();
                    app.config.unbind(mode, keys.to_owned());
                    let _ = app.config.save_autoconfig();
                }
                self.write_builtin_page(BuiltinView::KeyMap, None);
                serde_json::json!({ "ok": true })
            }
            op => fail(format!("unknown request {op}")),
        }
    }
}
