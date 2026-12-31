/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The location of the page: the field in the toolbar and its suggestions, and what the palette offers to open.
//! History, bookmarks, downloads and the about: pages that show them go here too.
//!
//! The Hub keeps the settings, the downloads and the about:settings page. The history (History.db in the data
//! directory) and the bookmarks (Bookmarks.json in the config directory) belong to the UI, so this keeps them in the
//! files and formats of the Qt UI, and answers the about:history, about:bookmarks and about:downloads pages as it does.

mod bookmarks;
mod history;
mod search;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, KeyBinding, MouseButton, Pixels, Stateful, Subscription, Task,
    Window, actions, canvas, div, px, rgb, rgba,
};
use serde_json::{Value, json};

use self::bookmarks::Bookmarks;
use self::history::History;
use self::search::SearchSettings;
use super::Shell;
use super::chrome::{BuiltinView, LinkEntry, format_local_timestamp};
use super::keys::{Confirm, Dismiss, Next, Previous};
use super::palette::{Choice, Command};
use super::text_field::TextField;
use super::theme::{ACCENT, EDGE, FIELD, HOVER, MUTED, PALETTE, SELECTED_ROW, TEXT, TOOLBAR_HEIGHT};
use crate::hub::{Download, DownloadStatus, OmniboxEvent, TRANSITION_OMNIBOX};
use crate::input;
use crate::types::ViewState;

actions!(
    omnibox,
    [BookmarkPage, ShowHistory, ShowDownloads, ShowBookmarks, ShowSettings]
);

const HISTORY_SUGGESTIONS: usize = 6;
const BOOKMARK_SUGGESTIONS: usize = 3;
const SEARCH_SUGGESTIONS: usize = 4;
/// LibWebView/Autocomplete.cpp waits as long between two queries to the search engine.
const SEARCH_SUGGESTIONS_DELAY: Duration = Duration::from_millis(100);

pub(super) fn bind_keys(cx: &mut App) {
    let browser = Some("Browser");
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-d", BookmarkPage, browser),
        KeyBinding::new("ctrl-shift-h", ShowHistory, browser),
        KeyBinding::new("ctrl-shift-j", ShowDownloads, browser),
        KeyBinding::new("ctrl-shift-o", ShowBookmarks, browser),
        KeyBinding::new("ctrl-,", ShowSettings, browser),
    ]);
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// What the location field or the palette offers to open.
#[derive(Clone, Debug, PartialEq)]
struct Suggestion {
    label: String,
    detail: String,
    url: String,
}

/// The location field while the user edits it.
struct Editing {
    field: Entity<TextField>,
    /// What the user typed, without the inline completion.
    typed: String,
    /// The text of the field as this last saw or set it, so that its own changes are not taken for typing.
    shown: String,
    /// The URL that the inline completion stands for.
    completion: Option<String>,
    suggestions: Vec<Suggestion>,
    search_suggestions: Vec<String>,
    selected: Option<usize>,
    _fetch: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

struct BookmarkEditor {
    field: Entity<TextField>,
    url: String,
    /// The bookmark that already has the URL, if one does.
    existing: Option<String>,
    /// None for the top level.
    folders: Vec<(Option<String>, String)>,
    folder: usize,
}

/// The browser data that all windows share: the Hub tells one window of it, and every window shows it.
#[derive(Default)]
struct BrowserData {
    history: Option<History>,
    bookmarks: Option<Bookmarks>,
    search: SearchSettings,
    downloads: Vec<Download>,
    has_unseen_download: bool,
    web_uis: HashMap<u64, String>,
}

thread_local! {
    // NB: Every window is made on the main thread, so they all get this one copy, which owns History.db and
    //     Bookmarks.json for the app.
    static BROWSER_DATA: Rc<RefCell<BrowserData>> = Rc::default();
}

/// The state of one window. Its `data` is the same for every window.
pub(super) struct OmniboxState {
    data: Rc<RefCell<BrowserData>>,
    editing: Option<Editing>,
    bookmark_editor: Option<BookmarkEditor>,
    /// A host that a single word that went to the search engine also names.
    host_offer: Option<String>,
    pub(super) location_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl Default for OmniboxState {
    fn default() -> Self {
        Self {
            data: BROWSER_DATA.with(Rc::clone),
            editing: None,
            bookmark_editor: None,
            host_offer: None,
            location_bounds: Rc::default(),
        }
    }
}

impl Shell {
    /// The location field or the bookmark popover has the keyboard, so the page does not.
    pub(super) fn omnibox_has_keyboard(&self) -> bool {
        self.omnibox.editing.is_some() || self.omnibox.bookmark_editor.is_some()
    }

    pub(super) fn omnibox_location_field(&self) -> Option<Entity<TextField>> {
        self.omnibox.editing.as_ref().map(|editing| editing.field.clone())
    }

    pub(super) fn history_entries_for_completion(&self, limit: usize) -> Vec<crate::modal::HistoryEntry> {
        let (relative_dates, timestamp_format) = {
            let app = self.riptide.app.borrow();
            (
                app.config.get_bool("completion.web_history.relative_dates"),
                app.config.get_str("completion.timestamp_format").to_owned(),
            )
        };
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.omnibox
            .data
            .borrow()
            .history
            .as_ref()
            .map(|history| {
                history
                    .list("", 0, limit)
                    .into_iter()
                    .map(|entry| {
                        let timestamp = (entry.last_visited_time > 0).then(|| {
                            let secs = entry.last_visited_time.div_euclid(1000);
                            if relative_dates {
                                super::chrome::format_relative_timestamp(secs, now_secs)
                            } else {
                                super::chrome::format_local_timestamp(secs, &timestamp_format)
                            }
                        });
                        crate::modal::HistoryEntry {
                            url: entry.url,
                            title: entry.title,
                            timestamp,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn bookmarks_for_completion(&self) -> Vec<crate::modal::BookmarkEntry> {
        self.omnibox
            .data
            .borrow()
            .bookmarks
            .as_ref()
            .map(|bookmarks| {
                bookmarks
                    .items()
                    .into_iter()
                    .filter_map(|item| {
                        Some(crate::modal::BookmarkEntry {
                            url: item.url?,
                            title: item.title,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn downloads_summary(&self) -> Option<String> {
        let data = self.omnibox.data.borrow();
        let active = data
            .downloads
            .iter()
            .filter(|download| matches!(download.status, DownloadStatus::InProgress | DownloadStatus::Paused))
            .count();
        if active > 0 {
            Some(format!("{active} dl"))
        } else if data.has_unseen_download {
            Some("dl done".to_owned())
        } else {
            None
        }
    }

    pub(super) fn download_ids(&self) -> Vec<u64> {
        self.omnibox
            .data
            .borrow()
            .downloads
            .iter()
            .map(|download| download.id)
            .collect()
    }

    pub(super) fn cancel_all_downloads(&self) {
        let ids: Vec<u64> = self
            .omnibox
            .data
            .borrow()
            .downloads
            .iter()
            .filter(|download| matches!(download.status, DownloadStatus::InProgress | DownloadStatus::Paused))
            .map(|download| download.id)
            .collect();
        for id in ids {
            self.hub.cancel_download(id);
        }
    }

    pub(super) fn clear_inactive_downloads(&self) {
        self.hub.prune_inactive_downloads();
    }

    pub(super) fn query_history_for_lua(&self, pattern: &str) -> Vec<(String, String, i64)> {
        self.omnibox
            .data
            .borrow()
            .history
            .as_ref()
            .map(|history| {
                history
                    .list(pattern, 0, 200)
                    .into_iter()
                    .map(|entry| (entry.url, entry.title, entry.last_visited_time))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn query_bookmarks_for_lua(&self) -> Vec<(String, String)> {
        self.bookmarks_for_completion()
            .into_iter()
            .map(|item| (item.url, item.title))
            .collect()
    }

    pub(super) fn add_bookmark_direct(&mut self, url: &str, title: &str) {
        let data = self.omnibox.data.clone();
        let mut state = data.borrow_mut();
        if let Some(bookmarks) = &mut state.bookmarks
            && bookmarks.find(url).is_none()
        {
            bookmarks.add(url, title, None);
        }
    }

    pub(super) fn remove_bookmark_direct(&mut self, url: &str) {
        let data = self.omnibox.data.clone();
        let mut state = data.borrow_mut();
        if let Some(bookmarks) = &mut state.bookmarks
            && let Some(item) = bookmarks.find(url)
        {
            bookmarks.remove(&[item.id]);
        }
    }

    pub(super) fn replace_bookmarks_from_lua(&mut self, items: &[(String, String)]) {
        let data = self.omnibox.data.clone();
        let mut state = data.borrow_mut();
        if let Some(bookmarks) = &mut state.bookmarks {
            let existing_ids: Vec<String> = bookmarks
                .items()
                .into_iter()
                .filter(|item| item.url.is_some())
                .map(|item| item.id)
                .collect();
            if !existing_ids.is_empty() {
                bookmarks.remove(&existing_ids);
            }
            for (url, title) in items {
                bookmarks.add(url, title, None);
            }
        }
    }

    pub(super) fn handle_omnibox_event(&mut self, event: OmniboxEvent, window: &mut Window, cx: &mut Context<Self>) {
        let data = self.omnibox.data.clone();
        let mut state = data.borrow_mut();
        match event {
            OmniboxEvent::Initialized(profile) => {
                let data = Path::new(std::str::from_utf8(&profile.data_directory.0).unwrap_or_default());
                let config = Path::new(std::str::from_utf8(&profile.config_directory.0).unwrap_or_default());
                let opened = if profile.uses_sql_database {
                    let _ = std::fs::create_dir_all(data);
                    History::open(&data.join("History.db"))
                } else {
                    History::in_memory()
                };
                state.history = opened
                    .inspect_err(|error| eprintln!("Unable to open the history: {error}"))
                    .or_else(|_| History::in_memory())
                    .ok();
                state.bookmarks = Some(Bookmarks::open(config.join("Bookmarks.json")));
                state.search = SearchSettings::from_settings_json(&String::from_utf8_lossy(&profile.settings_json.0));
                for (host, title) in [
                    ("bookmarks", "Bookmarks"),
                    ("history", "History"),
                    ("downloads", "Downloads"),
                ] {
                    self.hub.add_web_ui_page(host, title);
                }
                drop(state);
                self.sync_engine_settings();
                self.run_pending_startup_commands(window, cx);
                cx.refresh_windows();
                return;
            }
            OmniboxEvent::SettingsChanged(json) => state.search = SearchSettings::from_settings_json(&json),
            OmniboxEvent::VisitedPage { .. } | OmniboxEvent::VisitedPageTitleChange { .. } if self.is_private => {}
            // The browser's own pages are not history.
            OmniboxEvent::VisitedPage { url, .. } | OmniboxEvent::VisitedPageTitleChange { url, .. }
                if self.shown_url(&url) != url => {}
            OmniboxEvent::VisitedPage { url, title, transition } => {
                let visited = state
                    .history
                    .as_ref()
                    .map(|history| history.record_visit(&url, title.as_deref(), now_ms(), transition));
                match visited {
                    Some(Ok(Some(entry))) => self.hub.history_page_visited(
                        &entry.url,
                        Some(entry.title.as_str()).filter(|title| !title.is_empty()),
                        entry.visit_count,
                        entry.last_visited_time,
                    ),
                    Some(Err(error)) => eprintln!("Unable to record the visit of {url}: {error}"),
                    _ => {}
                }
            }
            OmniboxEvent::VisitedPageTitleChange { url, title } => {
                if let Some(Err(error)) = state.history.as_ref().map(|history| history.update_title(&url, &title)) {
                    eprintln!("Unable to change the title of {url} in the history: {error}");
                }
            }
            OmniboxEvent::ClearedHistorySince(since) => {
                let Some(history) = &state.history else {
                    return;
                };
                let removed = if since <= 0 {
                    history.clear().map(|()| None)
                } else {
                    history.remove_visited_since(since).map(Some)
                };
                match removed {
                    Ok(None) => self.hub.history_pages_removed(true, &[]),
                    Ok(Some(urls)) => self.hub.history_pages_removed(false, &urls),
                    Err(error) => eprintln!("Unable to clear the history: {error}"),
                }
            }
            OmniboxEvent::WebUiOpened {
                web_ui,
                host,
                is_private,
            } => {
                // NB: Private views keep no history and see none, as in the Qt UI.
                if !is_private {
                    state.web_uis.insert(web_ui, host);
                }
            }
            OmniboxEvent::WebUiMessage { web_ui, name, data } => {
                drop(state);
                let data = serde_json::from_str(&data).unwrap_or(Value::Null);
                self.handle_web_ui_message(web_ui, &name, &data);
            }
            OmniboxEvent::WebUiClosed(web_ui) => {
                state.web_uis.remove(&web_ui);
            }
            OmniboxEvent::DownloadChanged(download) => {
                if download.is_private {
                    return;
                }
                let is_new = !state.downloads.iter().any(|known| known.id == download.id);
                let message = if is_new { "downloadAdded" } else { "downloadUpdated" };
                drop(state);
                self.send_to_web_uis("downloads", message, &serialize_download(&download));
                let mut state = data.borrow_mut();
                if download.status == DownloadStatus::Completed {
                    state.has_unseen_download |= state
                        .downloads
                        .iter()
                        .find(|known| known.id == download.id)
                        .is_none_or(|known| known.status != DownloadStatus::Completed);
                }
                let completed = download.status == DownloadStatus::Completed;
                let download_url = download.url.clone();
                match state.downloads.iter_mut().find(|known| known.id == download.id) {
                    Some(known) => *known = *download,
                    None => state.downloads.push(*download),
                }
                drop(state);
                if is_new {
                    let mut fields = std::collections::BTreeMap::new();
                    fields.insert("url".to_owned(), download_url.clone());
                    self.emit_lua_event(crate::contract::LuaEvent::DownloadStarted, fields, window, cx);
                }
                if completed {
                    let mut fields = std::collections::BTreeMap::new();
                    fields.insert("url".to_owned(), download_url);
                    self.emit_lua_event(crate::contract::LuaEvent::DownloadFinished, fields, window, cx);
                }
            }
            OmniboxEvent::DownloadRemoved(id) => {
                state.downloads.retain(|download| download.id != id);
                drop(state);
                self.send_to_web_uis("downloads", "downloadRemoved", &json!(id));
            }
        }
        cx.refresh_windows();
    }

    fn send_to_web_uis(&self, host: &str, name: &str, data: &Value) {
        for (&web_ui, _) in self
            .omnibox
            .data
            .borrow()
            .web_uis
            .iter()
            .filter(|(_, known)| *known == host)
        {
            self.hub.send_web_ui_message(web_ui, name, &data.to_string());
        }
    }

    /// Answers the pages as UI/Qt/HistoryPage.cpp, BookmarksPage.cpp and DownloadsPage.cpp do.
    fn handle_web_ui_message(&mut self, web_ui: u64, name: &str, data: &Value) {
        let Some(host) = self.omnibox.data.borrow().web_uis.get(&web_ui).cloned() else {
            return;
        };
        let text = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let reply = |name: &str, data: Value| self.hub.send_web_ui_message(web_ui, name, &data.to_string());
        match (host.as_str(), name) {
            ("history", "loadHistoryEntries") => {
                const DEFAULT_PAGE_SIZE: u64 = 50;
                const MAX_PAGE_SIZE: u64 = 100;
                let offset = data.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                let limit = data
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map_or(DEFAULT_PAGE_SIZE, |limit| limit.min(MAX_PAGE_SIZE)) as usize;
                let query = text("query");
                let mut entries = self
                    .omnibox
                    .data
                    .borrow()
                    .history
                    .as_ref()
                    .map(|history| history.list(&query, offset, limit + 1))
                    .unwrap_or_default();
                let has_more = entries.len() > limit;
                entries.truncate(limit);
                let entries: Vec<Value> = entries
                    .iter()
                    .map(|entry| {
                        json!({
                            "url": entry.url,
                            "title": entry.title,
                            "faviconBase64Png": "",
                            "visitCount": entry.visit_count,
                            "lastVisitedTime": entry.last_visited_time,
                            "siteKey": site_key(&entry.url),
                        })
                    })
                    .collect();
                reply(
                    "loadHistoryEntries",
                    json!({
                        "requestId": data.get("requestId").and_then(Value::as_i64).unwrap_or(0),
                        "query": query,
                        "offset": offset,
                        "hasMore": has_more,
                        "entries": entries,
                    }),
                );
            }
            ("history", "removeHistoryEntry") => {
                let url = text("url");
                if let Some(Ok(true)) = self
                    .omnibox
                    .data
                    .borrow()
                    .history
                    .as_ref()
                    .map(|history| history.remove(&url))
                {
                    self.hub.history_pages_removed(false, &[url]);
                }
            }
            ("history", "forgetHistorySite") => {
                match self
                    .omnibox
                    .data
                    .borrow()
                    .history
                    .as_ref()
                    .map(|history| history.remove_site(&text("url")))
                {
                    Some(Ok(urls)) if !urls.is_empty() => self.hub.history_pages_removed(false, &urls),
                    Some(Err(error)) => eprintln!("Unable to forget the site in the history: {error}"),
                    _ => {}
                }
            }
            ("bookmarks", "loadBookmarks") => reply("loadBookmarks", self.bookmarks_json()),
            ("bookmarks", "deleteItems") => {
                let ids: Vec<String> = data
                    .get("ids")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect();
                if let Some(bookmarks) = &mut self.omnibox.data.borrow_mut().bookmarks {
                    bookmarks.remove(&ids);
                }
                self.send_to_web_uis("bookmarks", "loadBookmarks", &self.bookmarks_json());
            }
            ("downloads", "loadDownloads") => {
                self.omnibox.data.borrow_mut().has_unseen_download = false;
                reply(
                    "loadDownloads",
                    Value::Array(
                        self.omnibox
                            .data
                            .borrow()
                            .downloads
                            .iter()
                            .map(serialize_download)
                            .collect(),
                    ),
                );
            }
            ("downloads", "pruneInactiveDownloads") => self.hub.prune_inactive_downloads(),
            ("downloads", _) => {
                let Some(id) = data.get("id").and_then(Value::as_u64) else {
                    return;
                };
                match name {
                    "cancelDownload" => self.hub.cancel_download(id),
                    "pauseDownload" => self.hub.pause_download(id),
                    "resumeDownload" => self.hub.resume_download(id),
                    "retryDownload" => self.hub.retry_download(id),
                    "removeDownload" => self.hub.remove_inactive_download(id),
                    // shortcut: opening a download, showing it in its folder and copying its link do nothing,
                    // hand them to the desktop portal once the UI talks to one.
                    _ => {}
                }
            }
            // shortcut: moving bookmarks, new folders, importing, exporting and the context menu of about:bookmarks
            // do nothing, add them when the GPUI UI has menus and file dialogs.
            _ => {}
        }
    }

    fn bookmarks_json(&self) -> Value {
        self.omnibox
            .data
            .borrow()
            .bookmarks
            .as_ref()
            .map_or(Value::Array(Vec::new()), Bookmarks::json)
    }

    pub(super) fn on_omnibox_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|shell, _: &BookmarkPage, window, cx| shell.edit_bookmark(window, cx)))
            .on_action(cx.listener(|shell, _: &ShowHistory, window, cx| shell.open_history(window, cx)))
            .on_action(cx.listener(|shell, _: &ShowDownloads, window, cx| shell.open_downloads(window, cx)))
            .on_action(cx.listener(|shell, _: &ShowBookmarks, window, cx| shell.open_bookmarks(window, cx)))
            .on_action(cx.listener(|shell, _: &ShowSettings, window, cx| shell.open_settings(window, cx)))
    }

    pub(super) fn omnibox_commands(&self) -> Vec<(&'static str, Command)> {
        vec![
            ("Edit location", Self::edit_location),
            ("Bookmark this page", Self::edit_bookmark),
            ("Show history", Self::open_history),
            ("Show downloads", Self::open_downloads),
            ("Show bookmarks", Self::open_bookmarks),
            ("Show settings", Self::open_settings),
        ]
    }

    /// The entries of the history, bookmarks or downloads view.
    pub(super) fn builtin_links(&self, view: BuiltinView) -> Vec<LinkEntry> {
        // shortcut: the history view shows the most recent entries only, page through it if that is too few.
        const HISTORY_LIMIT: usize = 1000;
        let data = self.omnibox.data.borrow();
        match view {
            BuiltinView::History => data
                .history
                .as_ref()
                .map(|history| history.list("", 0, HISTORY_LIMIT))
                .unwrap_or_default()
                .into_iter()
                .map(|entry| LinkEntry {
                    group: format_local_timestamp(entry.last_visited_time / 1000, "%Y-%m-%d"),
                    title: if entry.title.is_empty() {
                        entry.url.clone()
                    } else {
                        entry.title
                    },
                    detail: entry.url.clone(),
                    value: format_local_timestamp(entry.last_visited_time / 1000, "%H:%M"),
                    url: Some(entry.url),
                })
                .collect(),
            BuiltinView::Bookmarks => data
                .bookmarks
                .as_ref()
                .map(Bookmarks::items)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|item| {
                    let url = item.url?;
                    Some(LinkEntry {
                        group: item.path,
                        title: if item.title.is_empty() { url.clone() } else { item.title },
                        detail: url.clone(),
                        value: String::new(),
                        url: Some(url),
                    })
                })
                .collect(),
            BuiltinView::Downloads => data
                .downloads
                .iter()
                .rev()
                .map(|download| {
                    let name = download.destination.rsplit('/').next().unwrap_or(&download.destination);
                    let value = match download.status {
                        DownloadStatus::InProgress => match download.total_size {
                            Some(total) if total > 0 => format!("{}%", download.downloaded_size * 100 / total),
                            _ => "Downloading".to_owned(),
                        },
                        DownloadStatus::Paused => "Paused".to_owned(),
                        DownloadStatus::Completed => "Done".to_owned(),
                        DownloadStatus::Canceled => "Canceled".to_owned(),
                        DownloadStatus::Failed => download.error.clone().unwrap_or_else(|| "Failed".to_owned()),
                    };
                    LinkEntry {
                        group: String::new(),
                        title: name.to_owned(),
                        detail: download.url.clone(),
                        value,
                        url: None,
                    }
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate("about:history", window, cx);
    }

    fn open_downloads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate("about:downloads", window, cx);
    }

    fn open_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate("about:bookmarks", window, cx);
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate("about:settings", window, cx);
    }

    /// Loads a URL in the active pane as typed into the location, and gives the page the keyboard.
    fn navigate(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.omnibox.host_offer = None;
        self.stop_editing(window, cx);
        if let Some(view) = self.panes.get(self.active).map(|pane| pane.view) {
            self.hub.set_next_history_visit_transition(view, TRANSITION_OMNIBOX);
            self.load_url(view, url);
        }
    }

    /// What Enter does with the text: opens it if it looks like a URL, or else searches for it. A single word that
    /// could name a host on the network is searched for too, and offered as a host if the Hub finds it, as in Qt.
    fn navigate_to_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.trim();
        if text.is_empty() {
            return self.stop_editing(window, cx);
        }
        if let Some(url) = input::url_from_text(text) {
            return self.navigate(&url, window, cx);
        }
        let url = self.omnibox.data.borrow().search.search_url(text);
        self.navigate(&url, window, cx);
        if !search::is_single_label_host(text) {
            return;
        }
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let (hub, word) = (self.hub.clone(), text.to_owned());
        cx.spawn(async move |shell, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { hub.check_single_word_search(view, &word) })
                .await;
            if let Some(url) = found {
                let _ = shell.update(cx, |shell, cx| {
                    shell.omnibox.host_offer = Some(url);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Ctrl+L and a click on the location: the field takes the keyboard with the whole URL selected.
    pub(super) fn edit_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
        }
        if let Some(editing) = &self.omnibox.editing {
            let field = editing.field.clone();
            let length = field.read(cx).text.len();
            field.update(cx, |field, cx| field.set_text(field.text.clone(), 0..length, cx));
            window.focus(&field.read(cx).focus.clone(), cx);
            return;
        }
        let Some(url) = self.panes.get(self.active).map(|pane| pane.state.url.clone()) else {
            return;
        };
        let url = if url == "about:blank" || url == "about:newtab" {
            String::new()
        } else {
            url
        };
        self.finish_composition();
        let field = cx.new(|cx| {
            let mut field = TextField::new(url.clone(), cx);
            field.is_bare = true;
            field
        });
        let focus = field.read(cx).focus.clone();
        let subscriptions = [
            cx.observe(&field, |shell, field, cx| shell.location_changed(field, cx)),
            // NB: GPUI reports that the window lost activation as a focus out, which must not end the edit.
            cx.on_focus_out(&focus, window, |shell, _, window, cx| {
                if shell.omnibox.editing.is_some() && window.is_window_active() {
                    shell.omnibox.editing = None;
                    shell.sync_views(window);
                    cx.notify();
                }
            }),
        ];
        self.omnibox.editing = Some(Editing {
            field,
            typed: url.clone(),
            shown: url,
            completion: None,
            suggestions: Vec::new(),
            search_suggestions: Vec::new(),
            selected: None,
            _fetch: None,
            _subscriptions: subscriptions,
        });
        window.focus(&focus, cx);
        self.sync_views(window);
        cx.notify();
    }

    /// Escape, and every navigation: the field shows the URL of the page again, and the page has the keyboard.
    pub(super) fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.omnibox.editing.take().is_some() {
            self.focus_pane(self.active, window, cx);
        }
        cx.notify();
    }

    fn location_changed(&mut self, field: Entity<TextField>, cx: &mut Context<Self>) {
        let (text, is_composing) = {
            let field = field.read(cx);
            (field.text.clone(), field.is_composing())
        };
        let Some(editing) = &mut self.omnibox.editing else {
            return;
        };
        if text == editing.shown {
            return;
        }
        let grew = text.len() > editing.typed.len() && text.starts_with(editing.typed.as_str());
        editing.typed = text.clone();
        editing.shown = text.clone();
        editing.completion = None;
        editing.selected = None;
        editing.search_suggestions.clear();
        let entries = self
            .omnibox
            .data
            .borrow()
            .history
            .as_ref()
            .map(|history| history.suggest(&text, HISTORY_SUGGESTIONS))
            .unwrap_or_default();
        let completion = (grew && !is_composing)
            .then(|| {
                entries
                    .iter()
                    .find_map(|entry| Some((inline_completion(&text, &entry.url)?, entry)))
            })
            .flatten();
        let suggestions = self.local_suggestions(&text, &entries);
        let fetch = self.fetch_search_suggestions(&text, cx);
        let editing = self.omnibox.editing.as_mut().expect("the location is being edited");
        editing._fetch = fetch;
        editing.suggestions = suggestions;
        if let Some((suffix, entry)) = completion {
            editing.shown = format!("{text}{suffix}");
            editing.completion = Some(entry.url.clone());
            let (shown, selection) = (editing.shown.clone(), text.len()..text.len() + suffix.len());
            field.update(cx, |field, cx| field.set_text(shown, selection, cx));
        }
        cx.notify();
    }

    /// What the text matches, best first: what Enter does with it, then bookmarks, then the history.
    fn local_suggestions(&self, text: &str, entries: &[history::Entry]) -> Vec<Suggestion> {
        let text = text.trim();
        if text.is_empty() {
            return Vec::new();
        }
        let mut suggestions = vec![match input::url_from_text(text) {
            Some(url) => Suggestion {
                label: text.to_owned(),
                detail: "Open".to_owned(),
                url,
            },
            None => Suggestion {
                label: text.to_owned(),
                detail: format!("Search {}", self.omnibox.data.borrow().search.engine_name()),
                url: self.omnibox.data.borrow().search.search_url(text),
            },
        }];
        let lowercase = text.to_lowercase();
        let bookmarks = self
            .omnibox
            .data
            .borrow()
            .bookmarks
            .as_ref()
            .map(Bookmarks::items)
            .unwrap_or_default();
        let bookmarks = bookmarks
            .into_iter()
            .filter_map(|item| Some((item.url?, item.title)))
            .filter(|(url, title)| url.to_lowercase().contains(&lowercase) || title.to_lowercase().contains(&lowercase))
            .take(BOOKMARK_SUGGESTIONS)
            .map(|(url, title)| Suggestion {
                label: if title.is_empty() { url.clone() } else { title },
                detail: format!("★ {url}"),
                url,
            });
        let history = entries.iter().map(|entry| Suggestion {
            label: if entry.title.is_empty() {
                entry.url.clone()
            } else {
                entry.title.clone()
            },
            detail: entry.url.clone(),
            url: entry.url.clone(),
        });
        for suggestion in bookmarks.chain(history) {
            if !suggestions.iter().any(|known| known.url == suggestion.url) {
                suggestions.push(suggestion);
            }
        }
        suggestions
    }

    /// Asks the search engine of the settings for suggestions, if the settings allow it, once the user pauses.
    fn fetch_search_suggestions(&self, text: &str, cx: &mut Context<Self>) -> Option<Task<()>> {
        let text = text.trim().to_owned();
        if text.is_empty() || input::url_from_text(&text).is_some() {
            return None;
        }
        let engine = self.omnibox.data.borrow().search.suggestions_engine()?.name.clone();
        let hub = self.hub.clone();
        Some(cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(SEARCH_SUGGESTIONS_DELAY).await;
            let query = text.clone();
            let body = cx
                .background_executor()
                .spawn(async move { hub.fetch_search_suggestions(&engine, &query) })
                .await;
            let suggestions = body.map(|body| search::parse_suggestions(&body)).unwrap_or_default();
            let _ = shell.update(cx, |shell, cx| {
                if let Some(editing) = shell
                    .omnibox
                    .editing
                    .as_mut()
                    .filter(|editing| editing.typed.trim() == text)
                {
                    editing.search_suggestions = suggestions;
                    cx.notify();
                }
            });
        }))
    }

    /// The suggestions of the dropdown: the local ones, then those of the search engine.
    fn shown_suggestions(&self) -> Vec<Suggestion> {
        let Some(editing) = &self.omnibox.editing else {
            return Vec::new();
        };
        let mut suggestions = editing.suggestions.clone();
        for query in editing.search_suggestions.iter().take(SEARCH_SUGGESTIONS) {
            if suggestions.iter().all(|known| &known.label != query) {
                suggestions.push(Suggestion {
                    label: query.clone(),
                    detail: format!("Search {}", self.omnibox.data.borrow().search.engine_name()),
                    url: self.omnibox.data.borrow().search.search_url(query),
                });
            }
        }
        suggestions
    }

    pub(super) fn move_suggestion(&mut self, distance: isize, cx: &mut Context<Self>) {
        let count = self.shown_suggestions().len() as isize;
        let Some(editing) = &mut self.omnibox.editing else {
            return;
        };
        if count == 0 {
            return;
        }
        // NB: Going past either end leaves the text as typed, as in the Qt UI.
        let next = editing
            .selected
            .map_or(if distance > 0 { 0 } else { count - 1 }, |selected| {
                selected as isize + distance
            });
        editing.selected = (0..count).contains(&next).then_some(next as usize);
        cx.notify();
    }

    pub(super) fn confirm_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &self.omnibox.editing else {
            return;
        };
        if let Some(suggestion) = editing
            .selected
            .and_then(|selected| self.shown_suggestions().into_iter().nth(selected))
        {
            return self.navigate(&suggestion.url, window, cx);
        }
        let text = editing.field.read(cx).text.clone();
        match editing.completion.clone().filter(|_| text == editing.shown) {
            Some(url) => self.navigate(&url, window, cx),
            None => self.navigate_to_text(&text, window, cx),
        }
    }

    /// Adds what there is to open for the text of the palette to the commands that match it.
    pub(super) fn add_location_choices(&self, text: &str, choices: &mut Vec<(String, Choice)>) {
        let entries = self
            .omnibox
            .data
            .borrow()
            .history
            .as_ref()
            .map(|history| history.suggest(text, HISTORY_SUGGESTIONS))
            .unwrap_or_default();
        let mut suggestions = self.local_suggestions(text, &entries).into_iter();
        let Some(first) = suggestions.next() else {
            return;
        };
        // shortcut: the palette shows no suggestions of the search engine, ask for them when the palette tells its
        // areas that its text changed.
        let is_url = input::url_from_text(text).is_some();
        let open = (format!("{} {}", first.detail, first.label), Choice::Open(first.url));
        let rest = suggestions.map(|suggestion| {
            (
                format!("{} — {}", suggestion.label, suggestion.detail),
                Choice::Open(suggestion.url),
            )
        });
        if is_url {
            choices.insert(0, open);
            choices.extend(rest);
        } else {
            choices.extend(rest);
            choices.push(open);
        }
    }

    /// Ctrl+D: a popover that names the bookmark of the page and the folder it goes in.
    fn edit_bookmark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.panes.get(self.active).map(|pane| pane.state.clone()) else {
            return;
        };
        if state.url.is_empty() || state.url == "about:blank" {
            return;
        }
        let Some((existing, items)) = self
            .omnibox
            .data
            .borrow()
            .bookmarks
            .as_ref()
            .map(|bookmarks| (bookmarks.find(&state.url), bookmarks.items()))
        else {
            return;
        };
        let mut folders = vec![(None, "Bookmarks bar".to_owned())];
        folders.extend(items.iter().filter(|item| item.url.is_none()).map(|item| {
            let label = if item.path.is_empty() {
                item.title.clone()
            } else {
                format!("{} / {}", item.path, item.title)
            };
            (Some(item.id.clone()), label)
        }));
        let folder = existing
            .as_ref()
            .and_then(|bookmark| {
                let parent = items.iter().find(|item| {
                    item.url.is_none()
                        && (if item.path.is_empty() {
                            item.title.clone()
                        } else {
                            format!("{} / {}", item.path, item.title)
                        }) == bookmark.path
                })?;
                folders.iter().position(|(id, _)| id.as_ref() == Some(&parent.id))
            })
            .unwrap_or(0);
        let title = existing
            .as_ref()
            .map_or(state.title.clone(), |bookmark| bookmark.title.clone());
        self.stop_editing(window, cx);
        let field = cx.new(|cx| TextField::new(title, cx));
        window.focus(&field.read(cx).focus.clone(), cx);
        self.omnibox.bookmark_editor = Some(BookmarkEditor {
            field,
            url: state.url,
            existing: existing.map(|bookmark| bookmark.id),
            folders,
            folder,
        });
        self.sync_views(window);
        cx.notify();
    }

    fn close_bookmark_editor(&mut self, save: bool, remove: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.omnibox.bookmark_editor.take() else {
            return;
        };
        if let Some(bookmarks) = &mut self.omnibox.data.borrow_mut().bookmarks {
            let title = editor.field.read(cx).text.trim().to_owned();
            let folder = editor.folders[editor.folder].0.as_deref();
            match (&editor.existing, save, remove) {
                (Some(id), _, true) => bookmarks.remove(std::slice::from_ref(id)),
                (Some(id), true, _) => bookmarks.update(id, &title, folder),
                (None, true, _) => bookmarks.add(&editor.url, &title, folder),
                _ => {}
            }
        }
        if save || remove {
            self.send_to_web_uis("bookmarks", "loadBookmarks", &self.bookmarks_json());
            cx.refresh_windows();
        }
        self.focus_pane(self.active, window, cx);
    }

    pub(super) fn render_omnibox_overlays(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let bounds = self.omnibox.location_bounds.get();
        // The field is in the status bar; the suggestions open toward the middle of the window.
        let opens_upward = bounds.center().y > window.viewport_size().height / 2.0;
        let window_height = window.viewport_size().height;
        let mut overlays = Vec::new();
        if let Some(editing) = &self.omnibox.editing {
            let suggestions = self.shown_suggestions();
            if !suggestions.is_empty() {
                let rows = suggestions.into_iter().enumerate().map(|(index, suggestion)| {
                    div()
                        .id(("suggestion", index))
                        .flex()
                        .gap(px(10.0))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .when(editing.selected == Some(index), |row| row.bg(rgb(SELECTED_ROW)))
                        .when(editing.selected != Some(index), |row| {
                            row.hover(|style| style.bg(rgba(HOVER)))
                        })
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(move |shell, _, window, cx| shell.navigate(&suggestion.url, window, cx)))
                        .child(div().flex_none().max_w(px(360.0)).truncate().child(suggestion.label))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(MUTED))
                                .child(suggestion.detail),
                        )
                });
                overlays.push(
                    div()
                        .absolute()
                        .map(|list| {
                            if opens_upward {
                                list.bottom(window_height - bounds.top() + px(4.0))
                            } else {
                                list.top(bounds.bottom() + px(4.0))
                            }
                        })
                        .left(bounds.left())
                        .w(bounds.size.width.clamp(px(320.0), px(720.0)))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .p(px(6.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(rgba(EDGE))
                        .bg(rgba(PALETTE))
                        .shadow_lg()
                        .occlude()
                        .children(rows)
                        .into_any_element(),
                );
            }
        }
        if let Some(url) = self
            .omnibox
            .host_offer
            .clone()
            .filter(|_| self.omnibox.editing.is_none())
        {
            overlays.push(
                div()
                    .id("host-offer")
                    .absolute()
                    .top(px(TOOLBAR_HEIGHT + 4.0))
                    .left(bounds.left())
                    .flex()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .bg(rgba(PALETTE))
                    .border_1()
                    .border_color(rgba(EDGE))
                    .occlude()
                    .child(div().text_color(rgb(MUTED)).child("Did you mean to go to"))
                    .child(
                        div()
                            .id("host-offer-link")
                            .text_color(rgb(ACCENT))
                            .cursor_pointer()
                            .child(url.clone())
                            .on_click(cx.listener(move |shell, _, window, cx| shell.navigate(&url, window, cx))),
                    )
                    .child(
                        div()
                            .id("host-offer-dismiss")
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.omnibox.host_offer = None;
                                cx.notify();
                            }))
                            .child("✕"),
                    )
                    .into_any_element(),
            );
        }
        if let Some(editor) = &self.omnibox.bookmark_editor {
            overlays.push(self.render_bookmark_editor(editor, bounds, cx).into_any_element());
        }
        overlays
    }

    fn render_bookmark_editor(&self, editor: &BookmarkEditor, location: Bounds<Pixels>, cx: &Context<Self>) -> Div {
        let folders = editor.folders.iter().enumerate().map(|(index, (_, label))| {
            div()
                .id(("bookmark-folder", index))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .truncate()
                .when(index == editor.folder, |row| row.bg(rgb(SELECTED_ROW)))
                .when(index != editor.folder, |row| row.hover(|style| style.bg(rgba(HOVER))))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if let Some(editor) = &mut shell.omnibox.bookmark_editor {
                        editor.folder = index;
                        cx.notify();
                    }
                }))
                .child(label.clone())
        });
        let button = |id: &'static str, label: &'static str, save: bool, remove: bool| {
            div()
                .id(id)
                .px(px(12.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(rgba(FIELD))
                .hover(|style| style.bg(rgba(HOVER)))
                .on_click(
                    cx.listener(move |shell, _, window, cx| shell.close_bookmark_editor(save, remove, window, cx)),
                )
                .child(label)
        };
        let move_folder = |shell: &mut Shell, distance: isize, cx: &mut Context<Shell>| {
            if let Some(editor) = &mut shell.omnibox.bookmark_editor {
                let count = editor.folders.len() as isize;
                editor.folder = (editor.folder as isize + distance).rem_euclid(count) as usize;
                cx.notify();
            }
        };
        div()
            .absolute()
            .top(location.bottom() + px(4.0))
            .left((location.right() - px(320.0)).max(px(8.0)))
            .w(px(320.0))
            .key_context("Palette")
            .on_action(cx.listener(move |shell, _: &Previous, _, cx| move_folder(shell, -1, cx)))
            .on_action(cx.listener(move |shell, _: &Next, _, cx| move_folder(shell, 1, cx)))
            .on_action(
                cx.listener(|shell, _: &Confirm, window, cx| shell.close_bookmark_editor(true, false, window, cx)),
            )
            .on_action(
                cx.listener(|shell, _: &Dismiss, window, cx| shell.close_bookmark_editor(false, false, window, cx)),
            )
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(10.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(rgba(EDGE))
            .bg(rgba(PALETTE))
            .shadow_lg()
            .occlude()
            .child(div().text_color(rgb(MUTED)).child(if editor.existing.is_some() {
                "Edit bookmark"
            } else {
                "Add bookmark"
            }))
            .child(editor.field.clone())
            .child(div().text_color(rgb(MUTED)).child("Folder"))
            .child(div().flex().flex_col().gap(px(2.0)).max_h(px(200.0)).children(folders))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.0))
                    .when(editor.existing.is_some(), |row| {
                        row.child(button("bookmark-remove", "Remove", false, true))
                    })
                    .child(button("bookmark-done", "Done", true, false)),
            )
    }

    #[allow(dead_code)]
    pub(super) fn render_location(&self, state: &ViewState, cx: &Context<Self>) -> Stateful<Div> {
        let location_bounds = self.omnibox.location_bounds.clone();
        let is_bookmarked = self
            .omnibox
            .data
            .borrow()
            .bookmarks
            .as_ref()
            .is_some_and(|bookmarks| bookmarks.find(&state.url).is_some());
        let location = div()
            .id("location")
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.0))
            .ml(px(6.0))
            .h(px(32.0))
            .rounded(px(7.0))
            .bg(rgba(FIELD))
            .child(
                canvas(move |bounds, _, _| location_bounds.set(bounds), |_, _, _, _| ())
                    .absolute()
                    .size_full(),
            );
        let location = match &self.omnibox.editing {
            Some(editing) => location
                .key_context("Palette")
                .on_action(cx.listener(|shell, _: &Previous, _, cx| shell.move_suggestion(-1, cx)))
                .on_action(cx.listener(|shell, _: &Next, _, cx| shell.move_suggestion(1, cx)))
                .on_action(cx.listener(|shell, _: &Confirm, window, cx| shell.confirm_location(window, cx)))
                .on_action(cx.listener(|shell, _: &Dismiss, window, cx| shell.stop_editing(window, cx)))
                .child(div().flex_1().min_w_0().child(editing.field.clone())),
            None => location
                .px(px(10.0))
                .on_click(cx.listener(|shell, _, window, cx| shell.edit_location(window, cx)))
                .children(
                    (state.url.starts_with("http://"))
                        .then(|| div().flex_none().text_color(rgb(MUTED)).child("Not secure")),
                )
                .child(render_url(&state.url, state.is_loading)),
        };
        location
            .children(self.render_page_indicators(state, cx))
            .children(self.render_downloads_indicator(cx))
            .child(
                div()
                    .id("bookmark-star")
                    .flex_none()
                    .px(px(8.0))
                    .text_color(rgb(if is_bookmarked { ACCENT } else { MUTED }))
                    .cursor_pointer()
                    .on_click(cx.listener(|shell, _, window, cx| {
                        cx.stop_propagation();
                        shell.edit_bookmark(window, cx)
                    }))
                    .child(if is_bookmarked { "★" } else { "☆" }),
            )
    }

    /// The progress of the downloads that run, or a mark for one that finished since about:downloads was last open.
    fn render_downloads_indicator(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let data = self.omnibox.data.borrow();
        let active: Vec<_> = data
            .downloads
            .iter()
            .filter(|download| matches!(download.status, DownloadStatus::InProgress | DownloadStatus::Paused))
            .collect();
        let label = if active.is_empty() {
            data.has_unseen_download.then(|| "↓ Done".to_owned())?
        } else {
            let downloaded: u64 = active.iter().map(|download| download.downloaded_size).sum();
            match active.iter().map(|download| download.total_size).sum::<Option<u64>>() {
                Some(total) if total > 0 => format!("↓ {}%", downloaded * 100 / total),
                _ => format!("↓ {}", format_size(downloaded)),
            }
        };
        Some(
            div()
                .id("downloads")
                .flex_none()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .bg(rgba(FIELD))
                .text_color(rgb(if active.is_empty() { ACCENT } else { TEXT }))
                .cursor_pointer()
                .on_click(cx.listener(|shell, _, window, cx| {
                    cx.stop_propagation();
                    shell.omnibox.data.borrow_mut().has_unseen_download = false;
                    cx.refresh_windows();
                    shell.open_downloads(window, cx)
                }))
                .child(label)
                .into_any_element(),
        )
    }
}

/// The URL with its host emphasized and the rest muted, as LocationEdit::highlight_location() shows it.
fn render_url(url: &str, is_loading: bool) -> Div {
    let row = div().flex().flex_1().min_w_0().overflow_hidden().whitespace_nowrap();
    if url.is_empty() || url == "about:blank" {
        let placeholder = if is_loading {
            "Loading…"
        } else {
            "Search or enter an address"
        };
        return row.text_color(rgb(MUTED)).child(placeholder);
    }
    let (before, host, after) = split_for_emphasis(url);
    row.child(div().flex_none().text_color(rgb(MUTED)).child(before.to_owned()))
        .child(div().flex_none().text_color(rgb(TEXT)).child(host.to_owned()))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(rgb(MUTED))
                .child(after.to_owned()),
        )
}

/// The scheme and "www.", the host, and the rest of a URL. A URL without a host is all host.
fn split_for_emphasis(url: &str) -> (&str, &str, &str) {
    let Some(host) = history::host(url) else {
        return ("", url, "");
    };
    let start = url.find(host).unwrap_or(0);
    let start = if url[start..].starts_with("www.") {
        start + 4
    } else {
        start
    };
    let end = url[start..].find(['/', '?', '#']).map_or(url.len(), |end| start + end);
    (&url[..start], &url[start..end], &url[end..])
}

/// The rest of an address in the history that completes the typed text, if the text starts it: without the scheme
/// and "www.", as autocomplete_url_can_complete() of LibWebView/URL.cpp allows.
fn inline_completion<'a>(typed: &str, url: &'a str) -> Option<&'a str> {
    if typed.is_empty() || typed.contains(char::is_whitespace) || typed.contains("://") {
        return None;
    }
    // The address with its "www." and without it, so that both what was typed and the shorter form complete.
    let without_www = history::address_without_scheme(url);
    let with_www = url.find("://").map_or(without_www, |end| &url[end + 3..]);
    let forms = [with_www, without_www];
    forms.into_iter().find_map(|form| {
        let prefix = form.get(..typed.len())?;
        (prefix.eq_ignore_ascii_case(typed) && form.len() > typed.len()).then(|| &form[typed.len()..])
    })
}

/// The site that about:history groups entries by: the host without "www.".
/// shortcut: not the registrable domain, which needs the public suffix list, use it if grouping by subdomain shows.
fn site_key(url: &str) -> String {
    history::host(url)
        .map(|host| host.strip_prefix("www.").unwrap_or(host).to_lowercase())
        .unwrap_or_default()
}

fn format_size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.0} KB", bytes as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

/// A download as DownloadsPage::serialize_download() describes it to about:downloads.
fn serialize_download(download: &Download) -> Value {
    let path = Path::new(&download.destination);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().into_owned())
        .unwrap_or_default();
    let directory = path
        .parent()
        .map(|directory| directory.to_string_lossy().into_owned())
        .unwrap_or_default();
    let status = match download.status {
        DownloadStatus::InProgress => "in-progress",
        DownloadStatus::Paused => "paused",
        DownloadStatus::Completed => "completed",
        DownloadStatus::Canceled => "canceled",
        DownloadStatus::Failed => "failed",
    };
    let time_remaining = download
        .total_size
        .zip(download.bytes_per_second.filter(|&speed| speed > 0))
        .filter(|_| download.status == DownloadStatus::InProgress)
        .map(|(total, speed)| {
            let seconds = total.saturating_sub(download.downloaded_size) / speed;
            match seconds {
                0..60 => format!("{seconds} s left"),
                60..3600 => format!("{} min left", seconds / 60),
                _ => format!("{} h left", seconds / 3600),
            }
        });
    json!({
        "id": download.id,
        "url": download.url,
        "fileName": file_name,
        "extension": extension,
        "directory": directory,
        "status": status,
        "fileIsMissing": download.status == DownloadStatus::Completed && !path.exists(),
        "downloadedSize": download.downloaded_size,
        "totalSize": download.total_size,
        "error": download.error.clone().unwrap_or_default(),
        "canResume": download.can_resume,
        "canRetry": download.can_retry,
        "isWaitingToRetry": download.is_waiting_to_retry,
        "bytesPerSecond": download.bytes_per_second,
        "timeRemaining": time_remaining,
        "segments": [],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_addresses_that_the_text_starts() {
        assert_eq!(
            inline_completion("lady", "https://ladybird.org/news"),
            Some("bird.org/news")
        );
        assert_eq!(
            inline_completion("Lady", "https://www.ladybird.org/"),
            Some("bird.org/")
        );
        assert_eq!(
            inline_completion("www.lady", "https://www.ladybird.org/"),
            Some("bird.org/")
        );
        assert_eq!(inline_completion("bird", "https://ladybird.org/"), None);
        assert_eq!(inline_completion("ladybird.org/", "https://ladybird.org/"), None);
        assert_eq!(inline_completion("two words", "https://two.example/"), None);
        assert_eq!(inline_completion("é", "https://ü.example/"), None);
    }

    #[test]
    fn emphasizes_the_host() {
        assert_eq!(
            split_for_emphasis("https://www.example.com/a?b"),
            ("https://www.", "example.com", "/a?b")
        );
        assert_eq!(
            split_for_emphasis("http://localhost:8000/x"),
            ("http://", "localhost:8000", "/x")
        );
        assert_eq!(split_for_emphasis("about:history"), ("", "about:history", ""));
    }

    #[test]
    fn describes_downloads_for_the_page() {
        let download = Download {
            id: 3,
            is_private: false,
            url: "https://example.com/a.zip".to_owned(),
            destination: "/nonexistent/Downloads/a.zip".to_owned(),
            status: DownloadStatus::InProgress,
            downloaded_size: 500,
            total_size: Some(1500),
            error: None,
            can_resume: true,
            can_retry: false,
            bytes_per_second: Some(100),
            is_waiting_to_retry: false,
        };
        let serialized = serialize_download(&download);
        assert_eq!(serialized["fileName"], "a.zip");
        assert_eq!(serialized["extension"], "zip");
        assert_eq!(serialized["directory"], "/nonexistent/Downloads");
        assert_eq!(serialized["status"], "in-progress");
        assert_eq!(serialized["timeRemaining"], "10 s left");
        assert_eq!(serialized["fileIsMissing"], false);
    }
}
