/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Integration layer wiring Fret modal input, config, persistence, Lua runtime, page bridge, and chrome into Shell.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command as ProcessCommand;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use gpui::prelude::*;
use gpui::{
    ClipboardItem, Context, Div, Entity, FocusHandle, KeyDownEvent, KeyUpEvent, Pixels, Point, RenderImage,
    ScrollHandle, Subscription, Window,
};

use crate::config::{
    CliOptions, Config, ConfigPaths, ConfigWatcher, PlainBookmarks, Session, SessionSaveOutcome,
    SessionStore, SessionTab, SessionWindow, SettingType, WatchKind, all_settings, setting_names,
};
use crate::contract::{
    ConfigAccess, FaviconBitmap, FilePickerOverlay, FloatOverlay, HintGroup, HintTarget, InputOverlay, LuaAction,
    LuaEvent, LuaHostSnapshot, LuaTabInfo, MessageLevel, Mode, OpenTarget, PanelOverlay, SelectOverlay, SettingValue,
    SplitDirection, SplitNode, StatusMessage, TabGroupInfo, TabShow, TabSummary, WorkspaceInfo,
};
use crate::hub::{ExtensionAction, ExtensionsEvent, Opening, PageBridgeEvent, TRANSITION_OMNIBOX};
use crate::input;
use crate::lua_rt::{self, LuaRuntime, LuaRuntimeConfig};
use crate::modal::{
    BindingOrigin, BrowserCommand, CaretCommand, CommandHistory, CompletionData, CompletionState, FocusDirection,
    HintKeyAction, ModalEngine, ModalOutcome, OtherWindowTabEntry, PromptKeyAction,
    ScrollDirection as ModalScrollDir, SearchEngineEntry, SettingEntry as ModalSettingEntry, TabEntry,
    TabFocusTarget, TabMoveTarget, WindowEntry, YankTarget, fzf_score, generate_completions, parse_key,
};
use crate::page_bridge::{
    A11yTree, AccessibilityActionValue, CaretMotion, DeltaApplyResult, HintKeyOutcome, HintResolution, HintsConfig,
    HintsSession, PageBridgeState, ScrollConfig, ScrollDirection as BridgeScrollDir, ScrollKey, ScrollPlan,
    find_paging_link, nth_editable_input, scroll_direction, scroll_key, scroll_page, scroll_px, scroll_to_perc,
    strip_ignored_params,
};
use crate::types::{MouseEvent, MouseEventType, ViewId};
use crate::ui::Shell;
use crate::ui::chrome::{
    self, BuiltinView, ChromeAction, ChromeConfig, ChromeContextMenu, ChromeMenuEntry, ChromeModel,
    ChromePickerOverlay, CommandOverlayState, ExtensionActionChip, LayoutRect, LogMessageEntry, PickerTarget,
    StatusbarData, TabBarFocusState, TabBarItem, convert_favicon_to_render_image, half_page_step,
    is_pointer_in_tab_bar_zone, is_pointer_near_tab_edge, move_cursor_index,
};
use crate::ui::inspector::Request as InspectorRequest;
use crate::ui::keys::{
    CommandConfirm, CommandDismiss, CommandHistoryNext, CommandHistoryPrev, CommandNext, CommandPrev,
    CommandToggleMark, Confirm, Dismiss, FocusTabBar, InputConfirm, InputDismiss, Next, Previous, ToggleCompact,
    ToggleSidebarCollapsed,
};
use crate::ui::text_field::TextField;

const DEFAULT_WORKSPACE_ID: u64 = 1;
const DEFAULT_WORKSPACE_ACCENT: u32 = 0;
const WATCH_POLL_INTERVAL: Duration = Duration::from_secs(1);
const MAX_MESSAGES: usize = 250;

thread_local! {
    static APP_RUNTIME: RefCell<Option<Rc<RefCell<AppRuntime>>>> = const { RefCell::new(None) };
}

type LuaBindingEntry = (Mode, String, String, Option<String>, Option<String>);

/// Application-wide state shared by all windows on the main UI thread.
pub(super) struct AppRuntime {
    pub(super) config: Config,
    pub(super) plain_bookmarks: PlainBookmarks,
    pub(super) sessions: SessionStore,
    pub(super) lua: LuaRuntime,
    pub(super) watcher: ConfigWatcher,
    pub(super) startup_commands: Vec<String>,
    pub(super) lua_bindings: Vec<LuaBindingEntry>,
    pub(super) lua_commands: Vec<(String, String)>,
    pub(super) messages: Vec<LogMessageEntry>,
    pub(super) did_emit_startup: bool,
    pub(super) did_run_cli_commands: bool,
}

impl AppRuntime {
    fn push_log(&mut self, level: MessageLevel, source: impl Into<String>, text: impl Into<String>) {
        let timestamp = unix_secs().to_string();
        self.messages.push(LogMessageEntry {
            level,
            timestamp,
            source: source.into(),
            text: text.into(),
        });
        if self.messages.len() > MAX_MESSAGES {
            let overflow = self.messages.len() - MAX_MESSAGES;
            self.messages.drain(0..overflow);
        }
    }

    pub(super) fn sync_lua_settings(&mut self) {
        let names: Vec<&str> = setting_names().collect();
        self.lua.sync_from_config(&self.config, &names);
    }

    fn sync_modal(&self, modal: &mut ModalEngine) {
        for (mode_name, bindings) in self.config.all_bindings() {
            let Some(mode) = Mode::from_name(mode_name) else {
                continue;
            };
            let mut active = BTreeMap::new();
            for (keys, cmd) in bindings {
                match cmd {
                    Some(command) => {
                        active.insert(keys.clone(), command.clone());
                    }
                    None => {
                        let _ = modal.keymap_mut().unbind(mode, keys, None);
                    }
                }
            }
            if !active.is_empty() {
                modal
                    .keymap_mut()
                    .apply_config_bindings(mode, &active, BindingOrigin::Config);
            }
        }
        for (mode, keys, command, desc, pattern) in &self.lua_bindings {
            let _ = modal
                .keymap_mut()
                .bind(*mode, keys, command, desc.clone(), pattern.clone(), BindingOrigin::Lua);
        }
        for (name, desc) in &self.lua_commands {
            modal.commands_mut().register_lua_command(name.clone(), desc.clone());
        }
    }

    fn apply_startup_lua_actions(&mut self, actions: Vec<LuaAction>) {
        for action in actions {
            match action {
                LuaAction::SetSetting { name, value, pattern } => {
                    let result = match pattern.as_deref() {
                        Some(pat) => self.config.set_for_pattern(&name, value.clone(), pat),
                        None => self.config.set(&name, value.clone(), None),
                    };
                    if let Err(error) = result {
                        self.push_log(MessageLevel::Warning, "lua", format!("Setting {name}: {error}"));
                    } else {
                        self.lua.set_cached_setting(name, value);
                    }
                }
                LuaAction::DefineTheme { name, spec } => {
                    self.config.define_theme(name, spec);
                }
                LuaAction::BindKey {
                    mode,
                    keys,
                    command,
                    desc,
                    pattern,
                } => {
                    self.lua_bindings.push((mode, keys, command, desc, pattern));
                }
                LuaAction::UnbindKey { mode, keys } => {
                    self.lua_bindings.retain(|(existing_mode, existing_keys, _, _, _)| {
                        !(*existing_mode == mode && existing_keys == &keys)
                    });
                    self.config.unbind(mode, keys);
                }
                LuaAction::RegisterCommand { name, desc } => {
                    self.lua_commands.retain(|(existing, _)| existing != &name);
                    self.lua_commands.push((name, desc));
                }
                LuaAction::RunCommand(command) => {
                    self.startup_commands.push(command);
                }
                LuaAction::Notify { text, level } => {
                    self.push_log(level, "lua", text);
                }
                _ => {}
            }
        }
    }
}

/// Generates `lua-language-server` type definitions covering all registered settings and `rt.*` APIs.
pub(super) fn generate_lua_types_for_cli() -> String {
    let settings: Vec<(String, String, String)> = all_settings()
        .iter()
        .map(|meta| {
            let lua_type = match meta.setting_type {
                SettingType::Bool => "boolean".to_owned(),
                SettingType::Int => "integer".to_owned(),
                SettingType::Float => "number".to_owned(),
                SettingType::String | SettingType::Color => "string".to_owned(),
                SettingType::TriState => "'ask'|'true'|'false'".to_owned(),
                SettingType::Enum(values) => values
                    .iter()
                    .map(|value| format!("'{value}'"))
                    .collect::<Vec<_>>()
                    .join("|"),
                SettingType::StringList => "string[]".to_owned(),
                SettingType::EnumList(values) => {
                    let union = values
                        .iter()
                        .map(|value| format!("'{value}'"))
                        .collect::<Vec<_>>()
                        .join("|");
                    format!("({union})[]")
                }
                SettingType::StringMap => "table<string, string>".to_owned(),
            };
            (meta.name.to_owned(), lua_type, meta.description.to_owned())
        })
        .collect();
    lua_rt::generate_lua_types(&settings)
}

/// Initializes the shared `AppRuntime` from CLI options, loading TOML config, Lua config, and eager plugins.
pub(super) fn init_app_runtime(cli: &CliOptions) -> anyhow::Result<Rc<RefCell<AppRuntime>>> {
    let paths = cli.config_paths();
    let config = Config::load(paths.clone())?;
    let plain_bookmarks = PlainBookmarks::load(&paths.bookmarks_urls_file)
        .with_context(|| format!("could not load bookmarks from {}", paths.bookmarks_urls_file.display()))?;
    let sessions = SessionStore::new(&paths.sessions_dir);
    let watcher = ConfigWatcher::new(&paths);
    let mut lua = LuaRuntime::new(LuaRuntimeConfig::new(paths.config_dir.clone(), paths.data_dir.clone()))?;
    let names: Vec<&str> = setting_names().collect();
    lua.sync_from_config(&config, &names);

    let mut runtime = AppRuntime {
        config,
        plain_bookmarks,
        sessions,
        lua,
        watcher,
        startup_commands: Vec::new(),
        lua_bindings: Vec::new(),
        lua_commands: Vec::new(),
        messages: Vec::new(),
        did_emit_startup: false,
        did_run_cli_commands: false,
    };

    for warning in runtime.config.load_warnings().to_vec() {
        runtime.push_log(MessageLevel::Warning, "config", warning);
    }

    match runtime.lua.load_config_lua(&paths.config_lua) {
        Ok(actions) => runtime.apply_startup_lua_actions(actions),
        Err(error) => {
            runtime.push_log(MessageLevel::Warning, "lua", format!("{error}"));
            let partial = runtime.lua.drain_actions();
            runtime.apply_startup_lua_actions(partial);
        }
    }

    if paths.plugins_toml.exists()
        && let Err(error) = runtime.lua.load_plugins_toml(&paths.plugins_toml)
    {
        runtime.push_log(MessageLevel::Warning, "plugins", format!("{error}"));
    }
    match runtime.lua.load_eager_plugins() {
        Ok(actions) => runtime.apply_startup_lua_actions(actions),
        Err(error) => {
            runtime.push_log(MessageLevel::Warning, "plugins", format!("{error}"));
            let partial = runtime.lua.drain_actions();
            runtime.apply_startup_lua_actions(partial);
        }
    }

    for (name, desc) in runtime.lua.list_commands() {
        if !runtime.lua_commands.iter().any(|(existing, _)| existing == &name) {
            runtime.lua_commands.push((name, desc));
        }
    }
    runtime.startup_commands.extend(cli.commands.iter().cloned());

    let shared = Rc::new(RefCell::new(runtime));
    APP_RUNTIME.with(|slot| *slot.borrow_mut() = Some(shared.clone()));
    Ok(shared)
}

/// Returns the shared `AppRuntime`, initializing a default one if needed.
pub(super) fn app_runtime() -> Rc<RefCell<AppRuntime>> {
    if let Some(existing) = APP_RUNTIME.with(|slot| slot.borrow().clone()) {
        return existing;
    }
    let paths = ConfigPaths::resolve(None);
    let cli = CliOptions {
        basedir: Some(paths.config_dir.parent().map(PathBuf::from).unwrap_or(paths.config_dir)),
        ..CliOptions::default()
    };
    init_app_runtime(&cli).expect("default app runtime initializes")
}

/// Tab resolved during startup from CLI arguments, saved session, start pages, or default page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct StartupTab {
    pub(super) url: String,
    pub(super) title: String,
    pub(super) pinned: bool,
    pub(super) muted: bool,
    pub(super) active: bool,
    pub(super) lazy: bool,
    pub(super) group_id: Option<u64>,
    pub(super) favicon: Option<FaviconBitmap>,
}

impl StartupTab {
    fn from_url(url: String) -> Self {
        Self {
            url,
            title: String::new(),
            pinned: false,
            muted: false,
            active: false,
            lazy: false,
            group_id: None,
            favicon: None,
        }
    }
}

/// Startup tabs and tab groups restored for the initial browser window.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StartupSession {
    pub(super) tabs: Vec<StartupTab>,
    pub(super) groups: Vec<TabGroupInfo>,
}

/// Resolves startup tabs and tab groups from `--app`, CLI arguments, saved session, start pages, or default page.
pub(super) fn resolve_startup_session(app: &Rc<RefCell<AppRuntime>>, cli: &CliOptions) -> StartupSession {
    let runtime = app.borrow();
    if let Some(app_url) = &cli.app_url {
        return StartupSession {
            tabs: vec![StartupTab::from_url(resolve_open_url(&runtime.config, app_url))],
            groups: Vec::new(),
        };
    }
    if !cli.urls.is_empty() {
        return StartupSession {
            tabs: cli
                .urls
                .iter()
                .map(|raw| StartupTab::from_url(resolve_open_url(&runtime.config, raw)))
                .collect(),
            groups: Vec::new(),
        };
    }
    if runtime.config.auto_save_session() {
        let name = runtime.config.session_default_name();
        if runtime.sessions.exists(name)
            && let Ok(session) = runtime.sessions.load(name)
        {
            let mut saved_tabs: Vec<(SessionTab, Option<u64>)> = Vec::new();
            let mut groups: Vec<TabGroupInfo> = Vec::new();
            let mut next_group_id: u64 = 1;
            for window in session.windows {
                let mut id_map: BTreeMap<u64, u64> = BTreeMap::new();
                for group in window.groups {
                    let mapped_id = next_group_id;
                    next_group_id += 1;
                    id_map.insert(group.id, mapped_id);
                    groups.push(TabGroupInfo { id: mapped_id, ..group });
                }
                for tab in window.tabs {
                    if tab.url.is_empty() {
                        continue;
                    }
                    let mapped_group = tab.group_id.and_then(|gid| id_map.get(&gid).copied());
                    saved_tabs.push((tab, mapped_group));
                }
            }
            if !saved_tabs.is_empty() {
                let active_index = saved_tabs.iter().position(|(tab, _)| tab.active).unwrap_or(0);
                let lazy_restore = runtime.config.session_lazy_restore();
                let tabs = saved_tabs
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (tab, group_id))| {
                        let is_active = idx == active_index;
                        let favicon = tab
                            .favicon_key
                            .as_deref()
                            .and_then(|key| runtime.sessions.load_favicon(key));
                        StartupTab {
                            url: tab.url,
                            title: tab.title,
                            pinned: tab.pinned,
                            muted: tab.muted,
                            active: is_active,
                            lazy: lazy_restore && !is_active,
                            group_id,
                            favicon,
                        }
                    })
                    .collect();
                return StartupSession { tabs, groups };
            }
        }
    }
    let start_pages = runtime.config.start_pages();
    if !start_pages.is_empty() {
        return StartupSession {
            tabs: start_pages
                .iter()
                .cloned()
                .map(StartupTab::from_url)
                .collect(),
            groups: Vec::new(),
        };
    }
    let default_page = runtime.config.default_page();
    if !default_page.is_empty() {
        return StartupSession {
            tabs: vec![StartupTab::from_url(default_page.to_owned())],
            groups: Vec::new(),
        };
    }
    StartupSession {
        tabs: vec![StartupTab::from_url(super::BLANK_PAGE.to_owned())],
        groups: Vec::new(),
    }
}

/// Resolves startup tabs from `--app`, CLI arguments, saved session, start pages, or default page.
#[cfg(test)]
pub(super) fn resolve_startup_tabs(app: &Rc<RefCell<AppRuntime>>, cli: &CliOptions) -> Vec<StartupTab> {
    resolve_startup_session(app, cli).tabs
}

/// Resolves startup URLs from `--app`, CLI arguments, saved session, start pages, or default page.
#[cfg(test)]
pub(super) fn resolve_startup_urls(app: &Rc<RefCell<AppRuntime>>, cli: &CliOptions) -> Vec<String> {
    resolve_startup_tabs(app, cli).into_iter().map(|tab| tab.url).collect()
}

/// Resolves a user-supplied open target using configured search engines, `url.auto_search`, and `input`.
/// Splits a command line text into its sigil (`:`, `/` or `?`, `:` if missing) and the text after it.
mod builtin_pages;

fn split_command_sigil(text: &str) -> (&str, &str) {
    match text.chars().next() {
        Some(sigil @ (':' | '/' | '?')) => text.split_at(sigil.len_utf8()),
        _ => (":", text),
    }
}

pub(super) fn resolve_open_url(config: &Config, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        let default_page = config.default_page();
        return if default_page.is_empty() {
            super::BLANK_PAGE.to_owned()
        } else {
            default_page.to_owned()
        };
    }
    if !trimmed.contains(char::is_whitespace)
        && let Some(blank) = config
            .search_engine(trimmed)
            .and_then(|engine| engine.blank)
            .filter(|blank| !blank.trim().is_empty())
    {
        return blank;
    }
    if let Some((prefix, query)) = trimmed.split_once(char::is_whitespace)
        && let Some(engine) = config.search_engine(prefix)
    {
        return engine.search_url(query.trim());
    }
    let auto_search = config
        .get("url.auto_search")
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "naive".to_owned());
    // `schemeless` searches all text that does not name its scheme, such as `example.com`.
    if let Some(url) = input::url_from_text(trimmed)
        && (auto_search != "schemeless" || url == trimmed)
    {
        return url;
    }
    if auto_search == "never" {
        return format!("https://{trimmed}");
    }
    if let Some(engine) = config.search_engine("DEFAULT") {
        return engine.search_url(trimmed);
    }
    input::search_url(trimmed)
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

#[derive(Clone, Debug)]
enum PendingA11y {
    Hint {
        group: HintGroup,
        target: HintTarget,
        rapid: bool,
        request_id: Option<u64>,
    },
    Caret {
        line: bool,
    },
    FocusInput {
        count: u32,
    },
    PagingLink {
        next: bool,
    },
    ScrollToPerc {
        perc: f64,
        horizontal: bool,
    },
    FollowSearchMatch {
        open_in_new_tab: bool,
    },
    SetMark {
        register: char,
    },
    JumpMark {
        register: char,
    },
    Blur,
}

/// Per-window Fret modal, page-bridge, overlay, workspace, and chrome state.
pub(super) struct FretState {
    pub(super) app: Rc<RefCell<AppRuntime>>,
    pub(super) modal: ModalEngine,
    pub(super) page_bridge: PageBridgeState,
    pub(super) favicon_cache: BTreeMap<ViewId, Arc<RenderImage>>,
    pub(super) preview_cache: BTreeMap<ViewId, Arc<RenderImage>>,
    pub(super) extension_actions: Vec<ExtensionAction>,
    pub(super) extension_icon_cache: BTreeMap<String, Arc<RenderImage>>,
    pub(super) extension_shortcuts: Vec<String>,
    pub(super) extension_private_shortcuts: Vec<String>,
    pub(super) split_root: Option<SplitNode>,
    /// Per-split-slot history of most recently focused tab views (most recent last).
    pub(super) split_mru: BTreeMap<usize, Vec<ViewId>>,
    /// Whether in-page find highlights are currently active (cleared by Escape in normal mode).
    pub(super) search_highlighted: bool,
    pub(super) search_match_index: Option<usize>,
    pub(super) search_match_total: Option<usize>,
    /// The browser page whose request is being answered.
    answering_view: Option<ViewId>,
    /// The active view when `split_root` was last synced; a newly chosen tab takes its place.
    shown_view: ViewId,
    pub(super) pane_rects: BTreeMap<ViewId, LayoutRect>,
    pub(super) workspaces: Vec<WorkspaceInfo>,
    pub(super) active_workspace_id: u64,
    pub(super) groups: Vec<TabGroupInfo>,
    pub(super) compact: bool,
    pub(super) sidebar_collapsed: bool,
    pub(super) sidebar_width_anim: Option<(f32, f32, Instant)>,
    pub(super) tab_bar_focus: TabBarFocusState,
    pub(super) tab_bar_focus_handle: Option<FocusHandle>,
    pub(super) tab_bar_scroll: ScrollHandle,
    pub(super) workspace_bar_scroll: ScrollHandle,
    pub(super) tab_bar_hover_revealed: bool,
    pub(super) tab_bar_hide_at: Option<Instant>,
    pub(super) tab_bar_force_visible: bool,
    pending_group_views: Option<Vec<ViewId>>,
    pending_icon_group_id: Option<u64>,
    pending_group_rename_id: Option<u64>,
    pending_group_color_id: Option<u64>,
    pending_ws_rename_id: Option<u64>,
    pending_ws_icon_id: Option<u64>,
    pending_ws_color_id: Option<u64>,
    context_menu: Option<ChromeContextMenu>,
    picker_overlay: Option<ChromePickerOverlay>,
    last_menu_position: Point<Pixels>,
    pub(super) is_switching_tabs: bool,
    pub(super) switching_until: Option<Instant>,
    last_watch_poll: Instant,
    last_autosave: Instant,

    command_field: Option<Entity<TextField>>,
    command_prefix: String,
    command_is_search: bool,
    command_search_backward: bool,
    completion_state: CompletionState,
    command_overlay_scroll: ScrollHandle,
    command_scroll_to_selected: std::cell::Cell<bool>,
    last_command_text: String,
    _command_sub: Option<Subscription>,

    status_message: Option<(StatusMessage, Option<Instant>)>,
    floats: Vec<FloatOverlay>,
    panels: Vec<PanelOverlay>,
    select_overlay: Option<SelectOverlay>,
    input_overlay: Option<InputOverlay>,
    input_field: Option<Entity<TextField>>,
    file_picker: Option<FilePickerOverlay>,

    active_scroll_steps: Vec<(Instant, ViewId, MouseEvent)>,
    scroll_pump_active: bool,
    forwarded_keys: HashSet<String>,
    last_url: String,
    active_hint_request_id: Option<u64>,
    pending_a11y: Option<PendingA11y>,
    /// The view whose accessibility tree arrived for the pending request and is not used yet.
    fresh_a11y_view: Option<ViewId>,
}

impl FretState {
    pub(super) fn new() -> Self {
        let app = app_runtime();
        let mut modal = ModalEngine::new();
        app.borrow().sync_modal(&mut modal);
        let sidebar_collapsed = app.borrow().config.get_bool("tabs.collapsed");
        let now = Instant::now();
        Self {
            app,
            modal,
            page_bridge: PageBridgeState::new(),
            favicon_cache: BTreeMap::new(),
            preview_cache: BTreeMap::new(),
            extension_actions: Vec::new(),
            extension_icon_cache: BTreeMap::new(),
            extension_shortcuts: Vec::new(),
            extension_private_shortcuts: Vec::new(),
            split_root: None,
            split_mru: BTreeMap::new(),
            search_highlighted: false,
            search_match_index: None,
            search_match_total: None,
            answering_view: None,
            shown_view: 0,
            pane_rects: BTreeMap::new(),
            workspaces: vec![WorkspaceInfo {
                id: DEFAULT_WORKSPACE_ID,
                name: "Default".to_owned(),
                icon: "1".to_owned(),
                accent: DEFAULT_WORKSPACE_ACCENT,
            }],
            active_workspace_id: DEFAULT_WORKSPACE_ID,
            groups: Vec::new(),
            compact: false,
            sidebar_collapsed,
            sidebar_width_anim: None,
            tab_bar_focus: TabBarFocusState::default(),
            tab_bar_focus_handle: None,
            tab_bar_scroll: ScrollHandle::new(),
            workspace_bar_scroll: ScrollHandle::new(),
            tab_bar_hover_revealed: false,
            tab_bar_hide_at: None,
            tab_bar_force_visible: false,
            pending_group_views: None,
            pending_icon_group_id: None,
            pending_group_rename_id: None,
            pending_group_color_id: None,
            pending_ws_rename_id: None,
            pending_ws_icon_id: None,
            pending_ws_color_id: None,
            context_menu: None,
            picker_overlay: None,
            last_menu_position: Point::default(),
            is_switching_tabs: false,
            switching_until: None,
            last_watch_poll: now,
            last_autosave: now,
            command_field: None,
            command_prefix: ":".to_owned(),
            command_is_search: false,
            command_search_backward: false,
            completion_state: CompletionState::default(),
            command_overlay_scroll: ScrollHandle::new(),
            command_scroll_to_selected: std::cell::Cell::new(false),
            last_command_text: String::new(),
            _command_sub: None,
            status_message: None,
            floats: Vec::new(),
            panels: Vec::new(),
            select_overlay: None,
            input_overlay: None,
            input_field: None,
            file_picker: None,
            active_scroll_steps: Vec::new(),
            scroll_pump_active: false,
            forwarded_keys: HashSet::new(),
            last_url: String::new(),
            active_hint_request_id: None,
            pending_a11y: None,
            fresh_a11y_view: None,
        }
    }
}

fn fret_key_to_hub_event(key_name: &str) -> Option<crate::types::KeyEvent> {
    let key = parse_key(key_name).ok()?;
    let mut modifiers = 0u8;
    if key.modifiers.alt {
        modifiers |= input::MOD_ALT;
    }
    if key.modifiers.ctrl {
        modifiers |= input::MOD_CTRL;
    }
    if key.modifiers.shift {
        modifiers |= input::MOD_SHIFT;
    }
    if key.modifiers.meta {
        modifiers |= input::MOD_SUPER;
    }
    let (code, code_point, should_insert_text) = match key.code {
        crate::modal::KeyCode::Char(ch) => (0u8, ch as u32, !key.modifiers.ctrl && !key.modifiers.alt),
        // Key codes are those of Web::UIEvents::KeyCode, as in `input::named_key`.
        crate::modal::KeyCode::Return => (0x0d, b'\n' as u32, true),
        crate::modal::KeyCode::Tab => (0x09, b'\t' as u32, false),
        // `<S-Tab>` parses to BackTab without modifiers, but the page must still see Shift.
        crate::modal::KeyCode::BackTab => {
            modifiers |= input::MOD_SHIFT;
            (0x09, b'\t' as u32, false)
        }
        crate::modal::KeyCode::BackSpace => (0x08, 0, false),
        crate::modal::KeyCode::Delete => (0x2e, 0, false),
        crate::modal::KeyCode::Escape => (0x1b, 0, false),
        crate::modal::KeyCode::PageUp => (0x21, 0, false),
        crate::modal::KeyCode::PageDown => (0x22, 0, false),
        crate::modal::KeyCode::End => (0x23, 0, false),
        crate::modal::KeyCode::Home => (0x24, 0, false),
        crate::modal::KeyCode::Left => (0x25, 0, false),
        crate::modal::KeyCode::Up => (0x26, 0, false),
        crate::modal::KeyCode::Right => (0x27, 0, false),
        crate::modal::KeyCode::Down => (0x28, 0, false),
        crate::modal::KeyCode::Space => (0x20, b' ' as u32, !key.modifiers.ctrl && !key.modifiers.alt),
        crate::modal::KeyCode::Insert => (0x7e, 0, false),
        crate::modal::KeyCode::Function(n @ 1..=12) => (0x70 + n - 1, 0, false),
        crate::modal::KeyCode::Function(n @ 13..=19) => (0xb6 + n - 13, 0, false),
        crate::modal::KeyCode::Function(_) => return None,
        crate::modal::KeyCode::Named(_) => return None,
    };
    Some(crate::types::KeyEvent {
        is_down: true,
        key: code,
        modifiers,
        code_point,
        repeat: false,
        should_insert_text,
    })
}

fn format_gpui_key_spec(event: &KeyDownEvent) -> String {
    let mut parts = Vec::new();
    let mods = event.keystroke.modifiers;
    if mods.control {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    if mods.platform {
        parts.push("Meta");
    }
    let key = event.keystroke.key.as_str();
    if parts.is_empty() {
        key.to_owned()
    } else {
        parts.push(key);
        format!("<{}>", parts.join("-"))
    }
}

fn navigate_up_url(url: &str, count: u32) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let idx = rest.find('/')?;
    let (authority, path_and_more) = (&rest[..idx], &rest[idx..]);
    let path = path_and_more.split(['?', '#']).next().unwrap_or(path_and_more);
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return None;
    }
    let pop_count = (count.max(1) as usize).min(segments.len());
    segments.truncate(segments.len() - pop_count);
    if segments.is_empty() {
        Some(format!("{scheme}://{authority}/"))
    } else {
        Some(format!("{scheme}://{authority}/{}/", segments.join("/")))
    }
}

fn navigate_root_url(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split('/').next()?;
    Some(format!("{scheme}://{authority}/"))
}

/// Adds `delta` to the last number in the URL parts that `segments` (`url.incdec_segments`) names.
fn incdec_url(url: &str, delta: i64, segments: &[String]) -> Option<String> {
    let (start, end) = url_segment_ranges(url)
        .into_iter()
        .filter(|(name, _)| segments.iter().any(|segment| segment == name))
        .filter_map(|(_, range)| {
            let part = &url[range.clone()];
            let run_end = part.rfind(|c: char| c.is_ascii_digit())? + 1;
            let run_start = part[..run_end].trim_end_matches(|c: char| c.is_ascii_digit()).len();
            Some((range.start + run_start, range.start + run_end))
        })
        .max()?;
    let value: i64 = url[start..end].parse().ok()?;
    let next = (value + delta).max(0);
    let width = end - start;
    let formatted = if url[start..end].starts_with('0') && width > 1 {
        format!("{next:0width$}")
    } else {
        next.to_string()
    };
    Some(format!("{}{formatted}{}", &url[..start], &url[end..]))
}

/// Splits a URL into the byte ranges of its host, port (with its colon), path, query and anchor.
fn url_segment_ranges(url: &str) -> [(&'static str, std::ops::Range<usize>); 5] {
    let authority_start = url.find("://").map_or(0, |index| index + 3);
    let anchor_start = url.find('#').unwrap_or(url.len());
    let query_start = url[..anchor_start].find('?').unwrap_or(anchor_start);
    let path_start = url[authority_start..query_start]
        .find('/')
        .map_or(query_start, |index| authority_start + index);
    let host_start = url[authority_start..path_start]
        .rfind('@')
        .map_or(authority_start, |index| authority_start + index + 1);
    // A colon inside an IPv6 literal does not start the port.
    let host_and_port = &url[host_start..path_start];
    let port_start = host_and_port
        .rfind(':')
        .filter(|&index| !host_and_port[index..].contains(']'))
        .map_or(path_start, |index| host_start + index);
    [
        ("host", host_start..port_start),
        ("port", port_start..path_start),
        ("path", path_start..query_start),
        ("query", query_start..anchor_start),
        ("anchor", anchor_start..url.len()),
    ]
}

impl Shell {
    pub(super) fn on_fret_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|shell, _: &ToggleCompact, window, cx| {
            shell.toggle_tab_bar_visibility(window, cx);
        }))
        .on_action(cx.listener(|shell, _: &ToggleSidebarCollapsed, window, cx| {
            let next = !shell.fret.sidebar_collapsed;
            shell.set_sidebar_collapsed(next, window, cx);
        }))
        .on_action(cx.listener(|shell, _: &FocusTabBar, window, cx| {
            shell.focus_tab_bar(window, cx);
        }))
        .on_action(cx.listener(|shell, _: &CommandConfirm, window, cx| shell.submit_command_overlay(window, cx)))
        .on_action(cx.listener(|shell, _: &CommandDismiss, window, cx| shell.dismiss_command_overlay(window, cx)))
        .on_action(cx.listener(|shell, _: &CommandNext, _, cx| shell.move_command_completion(true, false, cx)))
        .on_action(cx.listener(|shell, _: &CommandPrev, _, cx| shell.move_command_completion(false, false, cx)))
        .on_action(cx.listener(|shell, _: &CommandToggleMark, _, cx| shell.toggle_command_completion_mark(cx)))
        .on_action(cx.listener(|shell, _: &CommandHistoryPrev, _, cx| shell.step_command_history(true, cx)))
        .on_action(cx.listener(|shell, _: &CommandHistoryNext, _, cx| shell.step_command_history(false, cx)))
        .on_action(cx.listener(|shell, _: &InputConfirm, window, cx| shell.submit_input_overlay(window, cx)))
        .on_action(cx.listener(|shell, _: &InputDismiss, window, cx| shell.dismiss_prompt_overlay(window, cx)))
        .on_action(cx.listener(|shell, _: &Previous, _, cx| {
            if shell.omnibox_has_keyboard() {
                shell.move_suggestion(-1, cx);
            }
        }))
        .on_action(cx.listener(|shell, _: &Next, _, cx| {
            if shell.omnibox_has_keyboard() {
                shell.move_suggestion(1, cx);
            }
        }))
        .on_action(cx.listener(|shell, _: &Confirm, window, cx| {
            if shell.omnibox_has_keyboard() {
                shell.confirm_location(window, cx);
            }
        }))
        .on_action(cx.listener(|shell, _: &Dismiss, window, cx| {
            if shell.omnibox_has_keyboard() {
                shell.stop_editing(window, cx);
            }
        }))
    }

    pub(super) fn overlay_has_keyboard(&self) -> bool {
        self.fret.command_field.is_some()
            || self.fret.input_overlay.is_some()
            || self.fret.select_overlay.is_some()
            || self.fret.file_picker.is_some()
            || !self.fret.floats.is_empty()
    }

    pub(super) fn active_url(&self) -> String {
        self.panes
            .get(self.active)
            .map(|pane| pane.state.url.clone())
            .unwrap_or_default()
    }

    pub(super) fn active_title(&self) -> String {
        self.panes
            .get(self.active)
            .map(|pane| pane.state.title.clone())
            .unwrap_or_default()
    }

    pub(super) fn push_status_message(&mut self, level: MessageLevel, source: &str, text: impl Into<String>) {
        let text = text.into();
        let timeout_ms = self.fret.app.borrow().config.messages_timeout_ms();
        let expires = (timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(timeout_ms as u64));
        self.fret.status_message = Some((
            StatusMessage {
                level,
                text: text.clone(),
            },
            expires,
        ));
        self.fret.app.borrow_mut().push_log(level, source, text);
    }

    pub(super) fn emit_lua_event(
        &mut self,
        event: LuaEvent,
        fields: BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let snapshot = self.build_lua_snapshot();
        let (cancelled, actions) = {
            let mut app = self.fret.app.borrow_mut();
            app.lua.update_snapshot(snapshot);
            app.lua.emit_event(event, fields)
        };
        if !actions.is_empty() {
            self.apply_lua_actions(actions, window, cx);
        }
        cancelled
    }

    fn build_lua_snapshot(&self) -> LuaHostSnapshot {
        LuaHostSnapshot {
            url: self.active_url(),
            title: self.active_title(),
            mode: self.fret.modal.mode(),
            count: None,
            tabs: self
                .panes
                .iter()
                .enumerate()
                .map(|(index, pane)| LuaTabInfo {
                    index,
                    title: pane.state.title.clone(),
                    url: pane.state.url.clone(),
                    current: index == self.active,
                    pinned: pane.is_pinned,
                })
                .collect(),
        }
    }

    pub(super) fn run_startup_hooks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let should_emit_startup = {
            let mut app = self.fret.app.borrow_mut();
            if app.did_emit_startup {
                false
            } else {
                app.did_emit_startup = true;
                true
            }
        };
        if should_emit_startup {
            self.emit_lua_event(LuaEvent::Startup, BTreeMap::new(), window, cx);
        }
        self.emit_lua_event(LuaEvent::WindowOpened, BTreeMap::new(), window, cx);
    }

    pub(super) fn run_pending_startup_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let commands = {
            let mut app = self.fret.app.borrow_mut();
            if app.did_run_cli_commands {
                Vec::new()
            } else {
                app.did_run_cli_commands = true;
                std::mem::take(&mut app.startup_commands)
            }
        };
        for command in commands {
            self.run_command_line(&command, window, cx);
        }
    }

    pub(super) fn mark_tab_switching(&mut self) {
        let (switch_delay_ms, tab_show) = {
            let cfg = &self.fret.app.borrow().config;
            (
                cfg.get_int("tabs.show_switching_delay").max(0) as u64,
                cfg.tab_show(),
            )
        };
        if switch_delay_ms > 0 {
            let deadline = Instant::now() + Duration::from_millis(switch_delay_ms);
            self.fret.is_switching_tabs = true;
            self.fret.switching_until = Some(deadline);
            if tab_show == TabShow::Switching && !self.fret.tab_bar_force_visible && !self.is_app_mode && !self.is_fullscreen() {
                self.fret.tab_bar_hover_revealed = true;
                self.fret.tab_bar_hide_at = Some(deadline);
            }
        }
    }

    pub(super) fn ensure_split_sync(&mut self) -> SplitNode {
        let live: Vec<ViewId> = self.panes.iter().map(|pane| pane.view).collect();
        let active_view = self
            .panes
            .get(self.active)
            .map(|pane| pane.view)
            .or_else(|| live.first().copied())
            .unwrap_or(0);

        if let Some(existing) = self.fret.split_root.take() {
            let mut pruned = Some(existing);
            let existing_views = pruned.as_ref().map(chrome::all_views).unwrap_or_default();
            for view in existing_views {
                if !live.contains(&view)
                    && let Some(root) = pruned.take()
                {
                    pruned = chrome::close_pane(root, view);
                }
            }
            if let Some(mut root) = pruned {
                // A tab chosen outside the tree replaces the one it was chosen from.
                if !chrome::contains_view(&root, active_view) {
                    let views = chrome::all_views(&root);
                    let shown = views
                        .iter()
                        .copied()
                        .find(|view| *view == self.fret.shown_view)
                        .unwrap_or(views[0]);
                    chrome::replace_view(&mut root, shown, active_view);
                }
                self.fret.shown_view = active_view;
                self.is_split = chrome::leaf_count(&root) > 1;
                self.fret.split_root = Some(root.clone());
                return root;
            }
        }

        let root = if self.is_split
            && live.contains(&self.tabs.split[0])
            && live.contains(&self.tabs.split[1])
            && self.tabs.split[0] != self.tabs.split[1]
        {
            SplitNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(SplitNode::Leaf(self.tabs.split[0])),
                second: Box::new(SplitNode::Leaf(self.tabs.split[1])),
            }
        } else {
            SplitNode::Leaf(active_view)
        };
        self.fret.shown_view = active_view;
        self.fret.split_root = Some(root.clone());
        root
    }

    pub(super) fn sync_engine_settings(&mut self) {
        let patch = {
            let app = self.fret.app.borrow();
            // The engine keeps dark mode by exact host, so each host that is open or named gets the value that the
            // patterns give it.
            const DARK: &str = "colors.webpage.darkmode.enabled";
            let named = app
                .config
                .per_domain_overrides()
                .iter()
                .filter(|(_, values)| values.contains_key(DARK))
                .filter(|(pattern, _)| !pattern.contains('*'))
                .filter_map(|(pattern, _)| crate::page_bridge::settings_sync::canonicalize_host(pattern));
            let open = self
                .panes
                .iter()
                .filter_map(|pane| crate::page_bridge::settings_sync::canonicalize_host(&pane.state.url))
                .filter(|host| !host.is_empty());
            let dark_per_host: BTreeMap<String, bool> = named
                .chain(open)
                .map(|host| {
                    let enabled = app.config.get_bool_for_url(DARK, &format!("https://{host}/"));
                    (host, enabled)
                })
                .collect();
            self.fret
                .page_bridge
                .settings_sync
                .build_full_patch(&app.config, &dark_per_host)
        };
        if !patch.is_empty() {
            self.fret.page_bridge.settings_sync.apply_to_hub(&self.hub, &patch);
        }
    }

    pub(super) fn auto_save_session_if_enabled(&mut self, force: bool) {
        let (enabled, name) = {
            let app = self.fret.app.borrow();
            (
                app.config.auto_save_session(),
                app.config.session_default_name().to_owned(),
            )
        };
        if !enabled && !force {
            return;
        }
        let session = self.capture_session(&name);
        let result = self
            .fret
            .app
            .borrow()
            .sessions
            .save_with_options(&name, &session, force);
        if let Err(error) = result {
            self.push_status_message(MessageLevel::Warning, "session", format!("Save failed: {error}"));
        }
        self.fret.last_autosave = Instant::now();
    }

    fn capture_session(&self, name: &str) -> Session {
        let sessions = &self.fret.app.borrow().sessions;
        let tabs = self
            .panes
            .iter()
            .enumerate()
            .map(|(index, pane)| {
                let favicon_key = if self.is_private {
                    None
                } else {
                    self.fret
                        .page_bridge
                        .favicon(pane.view)
                        .and_then(|bitmap| sessions.save_favicon(bitmap))
                };
                SessionTab {
                    url: pane.state.url.clone(),
                    title: pane.state.title.clone(),
                    pinned: pane.is_pinned,
                    muted: pane.is_muted,
                    active: index == self.active,
                    workspace_id: pane.workspace_id,
                    group_id: pane.group_id,
                    scroll_y: 0.0,
                    view_id: pane.view,
                    private: self.is_private,
                    favicon_key,
                }
            })
            .collect();
        Session {
            version: 1,
            name: name.to_owned(),
            windows: vec![SessionWindow {
                active_workspace_id: self.fret.active_workspace_id,
                private: self.is_private,
                tabs,
                workspaces: self.fret.workspaces.clone(),
                groups: self.fret.groups.clone(),
                split_layout: self.fret.split_root.clone(),
            }],
        }
    }

    /// Periodic 50 ms pump driving smooth scroll steps, modal/hint timeouts, Lua timers/async, watcher, and autosave.
    pub(super) fn pump_fret_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let now_ms = unix_ms();
        let mut dirty = false;

        // Flush scheduled smooth-scroll wheel steps.
        self.flush_scroll_steps(now);

        // Tick modal partial-key / keyhint timeout.
        let url = self.active_url();
        let modal_changed = {
            let app = self.fret.app.borrow();
            self.fret.modal.tick_timeout(now, &app.config, &url)
        };
        dirty |= modal_changed;

        // Tick hint auto-follow timeout.
        if let Some(outcome) = self.fret.page_bridge.hints.poll_timeout(now_ms) {
            self.handle_hint_outcome(outcome, window, cx);
            dirty = true;
        }

        // Poll Lua timers and async completions.
        let lua_actions = {
            let mut app = self.fret.app.borrow_mut();
            let mut actions = app.lua.poll_timers(now);
            actions.extend(app.lua.poll_async());
            actions
        };
        if !lua_actions.is_empty() {
            self.apply_lua_actions(lua_actions, window, cx);
            dirty = true;
        }

        // Poll config watcher roughly once per second.
        if now.duration_since(self.fret.last_watch_poll) >= WATCH_POLL_INTERVAL {
            self.fret.last_watch_poll = now;
            let should_watch = self.fret.app.borrow().config.config_watch();
            if should_watch {
                let events = self.fret.app.borrow_mut().watcher.poll();
                if !events.is_empty() {
                    let reload_lua = events
                        .iter()
                        .any(|ev| matches!(ev.kind, WatchKind::ConfigLua | WatchKind::LuaModule));
                    self.reload_configuration(reload_lua, window, cx);
                    dirty = true;
                }
            }
        }

        // Expire transient status message.
        if let Some((_, Some(deadline))) = &self.fret.status_message
            && *deadline <= now
        {
            self.fret.status_message = None;
            dirty = true;
        }

        // Expire tabs.show = "switching" visibility window.
        if let Some(deadline) = self.fret.switching_until
            && deadline <= now
        {
            self.fret.switching_until = None;
            self.fret.is_switching_tabs = false;
            dirty = true;
        }

        // Expire tabs.show = "switching" hover reveal after pointer leaves the bar.
        if let Some(deadline) = self.fret.tab_bar_hide_at
            && deadline <= now
        {
            self.fret.tab_bar_hide_at = None;
            if !self.fret.tab_bar_focus.active && self.fret.tab_bar_hover_revealed {
                self.fret.tab_bar_hover_revealed = false;
                self.sync_views(window);
                dirty = true;
            }
        }

        // Periodic session autosave.
        let (autosave_enabled, interval_ms, auto_unload_minutes) = {
            let app = self.fret.app.borrow();
            (
                app.config.auto_save_session(),
                app.config.auto_save_interval_ms(),
                app.config.get_int("tabs.auto_unload_minutes"),
            )
        };
        if autosave_enabled
            && interval_ms > 0
            && now.duration_since(self.fret.last_autosave) >= Duration::from_millis(interval_ms as u64)
        {
            self.auto_save_session_if_enabled(false);
        }

        // Auto-unload inactive tabs when `tabs.auto_unload_minutes` is enabled.
        if auto_unload_minutes > 0 {
            let threshold = Duration::from_secs(auto_unload_minutes as u64 * 60);
            let split_views = self
                .fret
                .split_root
                .as_ref()
                .map(chrome::all_views)
                .unwrap_or_default();
            let to_unload: Vec<usize> = self
                .panes
                .iter()
                .enumerate()
                .filter_map(|(idx, pane)| {
                    if idx == self.active
                        || pane.split_clone_of.is_some()
                        || pane.is_unloaded
                        || pane.is_pinned
                        || pane.is_playing_audio
                        || split_views.contains(&pane.view)
                    {
                        return None;
                    }
                    (now.duration_since(pane.last_active_at) >= threshold).then_some(idx)
                })
                .collect();
            for idx in to_unload {
                self.unload_tab_at(idx, false);
                dirty = true;
            }
        }

        if dirty {
            cx.notify();
        }
    }

    pub(super) fn reload_configuration(&mut self, reload_lua: bool, window: &mut Window, cx: &mut Context<Self>) {
        let lua_actions = {
            let mut app = self.fret.app.borrow_mut();
            if let Err(error) = app.config.reload() {
                app.push_log(MessageLevel::Warning, "config", format!("Reload failed: {error}"));
            }
            app.sync_lua_settings();
            if reload_lua {
                let path = app.config.paths().config_lua.clone();
                app.lua_bindings.clear();
                app.lua_commands.clear();
                match app.lua.load_config_lua(&path) {
                    Ok(actions) => actions,
                    Err(error) => {
                        app.push_log(MessageLevel::Warning, "lua", format!("Reload failed: {error}"));
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            }
        };
        if !lua_actions.is_empty() {
            self.apply_lua_actions(lua_actions, window, cx);
        }
        let mut next_modal = ModalEngine::new();
        self.fret.app.borrow().sync_modal(&mut next_modal);
        self.fret.modal = next_modal;
        self.sync_engine_settings();
        self.emit_lua_event(LuaEvent::ThemeChanged, BTreeMap::new(), window, cx);
        self.push_status_message(MessageLevel::Info, "config", "Configuration reloaded");
        cx.notify();
    }

    pub(super) fn should_forward_key_up(&mut self, event: &KeyUpEvent) -> bool {
        let mode = self.fret.modal.mode();
        matches!(mode, Mode::Insert | Mode::Passthrough) || self.fret.forwarded_keys.remove(&event.keystroke.key)
    }

    /// Routes pane key-down events through active overlays, Lua hooks, and `ModalEngine`.
    /// Returns `true` when the keystroke should be forwarded to the page.
    pub(super) fn handle_modal_key_down(
        &mut self,
        index: usize,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.handle_non_text_overlay_key(event, window, cx) {
            return false;
        }
        if index != self.active {
            return false;
        }

        if let Some(shortcut) = canonical_extension_shortcut(event) {
            let matches = if self.is_private {
                self.fret.extension_private_shortcuts.iter().any(|s| s == &shortcut)
            } else {
                self.fret.extension_shortcuts.iter().any(|s| s == &shortcut)
            };
            if matches && let Some(view) = self.panes.get(self.active).map(|p| p.view) {
                self.hub.extension_command_activated(view, &shortcut);
                return false;
            }
        }

        let key_spec = format_gpui_key_spec(event);
        let mode = self.fret.modal.mode();
        if mode == Mode::Normal
            && self.fret.modal.pending_keypress_display().is_empty()
            && self.fret.search_highlighted
        {
            let key_lower = event.keystroke.key.to_ascii_lowercase();
            if key_lower == "escape" {
                self.with_active_view(crate::hub::Hub::find_in_page_end);
                self.fret.search_highlighted = false;
                self.fret.search_match_index = None;
                self.fret.search_match_total = None;
                cx.notify();
                return false;
            }
            if matches!(key_lower.as_str(), "enter" | "return") {
                self.follow_active_search_match(event.keystroke.modifiers.control, window, cx);
                return false;
            }
        }
        let lazy_actions = {
            let mut app = self.fret.app.borrow_mut();
            if app.lua.has_lazy_key(mode, &key_spec) {
                app.lua.trigger_lazy_key(mode, &key_spec).unwrap_or_default()
            } else {
                Vec::new()
            }
        };
        if !lazy_actions.is_empty() {
            self.apply_lua_actions(lazy_actions, window, cx);
            return false;
        }

        if mode != Mode::Passthrough {
            let mut fields = BTreeMap::new();
            fields.insert("key".to_owned(), key_spec);
            fields.insert("mode".to_owned(), mode.as_str().to_owned());
            if self.emit_lua_event(LuaEvent::Key, fields, window, cx) {
                return false;
            }
        }

        let url = self.active_url();
        let outcome = {
            let app = self.fret.app.borrow();
            self.fret
                .modal
                .handle_gpui_keystroke(&event.keystroke, window.modifiers().shift, &url, &app.config)
        };
        self.handle_modal_outcome(outcome, event.keystroke.key.as_str(), window, cx)
    }

    fn handle_non_text_overlay_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if let Some(select) = self.fret.select_overlay.clone() {
            if key == "escape" {
                self.dismiss_prompt_overlay(window, cx);
                return true;
            }
            let picked = if key.len() == 1 {
                let ch = key.chars().next().unwrap_or_default();
                if ('1'..='9').contains(&ch) {
                    Some((ch as u8 - b'1') as usize)
                } else if ch.is_ascii_lowercase() {
                    Some(9 + (ch as u8 - b'a') as usize)
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(idx) = picked
                && idx < select.items.len()
            {
                self.resolve_select_overlay(select.id, Some(idx), window, cx);
            }
            return true;
        }
        if let Some(picker) = self.fret.file_picker.as_mut() {
            let picker_id = picker.id;
            match key {
                "escape" => self.dismiss_prompt_overlay(window, cx),
                "down" | "j" if !picker.entries.is_empty() => {
                    picker.selected = (picker.selected + 1) % picker.entries.len();
                    cx.notify();
                }
                "up" | "k" if !picker.entries.is_empty() => {
                    picker.selected = (picker.selected + picker.entries.len() - 1) % picker.entries.len();
                    cx.notify();
                }
                "space" if picker.multiple && !picker.entries.is_empty() => {
                    let selected = picker.selected;
                    if let Some(pos) = picker.marked.iter().position(|idx| *idx == selected) {
                        picker.marked.remove(pos);
                    } else {
                        picker.marked.push(selected);
                    }
                    cx.notify();
                }
                "enter" => self.confirm_file_picker(picker_id, window, cx),
                _ => {}
            }
            return true;
        }
        if let Some(float_id) = self.fret.floats.last().map(|float| float.id) {
            if key == "escape" || key == "q" {
                self.fret.floats.pop();
                let actions = self
                    .fret
                    .app
                    .borrow_mut()
                    .lua
                    .close_float(float_id)
                    .unwrap_or_default();
                self.apply_lua_actions(actions, window, cx);
                self.sync_views(window);
                cx.notify();
                return true;
            }
            let actions = {
                let mut app = self.fret.app.borrow_mut();
                if app.lua.float_has_key(float_id, key) {
                    app.lua.invoke_float_key(float_id, key).unwrap_or_default()
                } else {
                    Vec::new()
                }
            };
            if !actions.is_empty() {
                self.apply_lua_actions(actions, window, cx);
            }
            return true;
        }
        if let Some(panel_idx) = self.fret.panels.iter().position(|panel| panel.is_focused) {
            let (panel_id, line_count, cursor_line) = {
                let panel = &self.fret.panels[panel_idx];
                (panel.id, panel.lines.len(), panel.cursor_line)
            };
            if key == "escape" {
                self.fret.panels[panel_idx].is_focused = false;
                self.sync_views(window);
                cx.notify();
                return true;
            }
            if key == "j" || key == "down" {
                if line_count > 0 {
                    self.fret.panels[panel_idx].cursor_line = (cursor_line + 1).min(line_count - 1);
                    cx.notify();
                }
                return true;
            }
            if key == "k" || key == "up" {
                self.fret.panels[panel_idx].cursor_line = cursor_line.saturating_sub(1);
                cx.notify();
                return true;
            }
            let actions = {
                let mut app = self.fret.app.borrow_mut();
                if app.lua.panel_has_key(panel_id, key) {
                    app.lua.invoke_panel_key(panel_id, key, cursor_line).unwrap_or_default()
                } else {
                    Vec::new()
                }
            };
            if !actions.is_empty() {
                self.apply_lua_actions(actions, window, cx);
                return true;
            }
        }
        false
    }

    fn handle_modal_outcome(
        &mut self,
        outcome: ModalOutcome,
        key_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match outcome {
            ModalOutcome::ForwardToPage => {
                self.fret.forwarded_keys.insert(key_name.to_owned());
                true
            }
            ModalOutcome::Swallow | ModalOutcome::Pending => {
                cx.notify();
                false
            }
            ModalOutcome::Run(commands) => {
                for command in commands {
                    self.execute_browser_command(command, window, cx);
                }
                cx.notify();
                false
            }
            ModalOutcome::EnterCommand { prefix } => {
                self.open_command_overlay_with_text(&prefix, window, cx);
                false
            }
            ModalOutcome::CommandChanged { text, .. } => {
                self.sync_command_field_text(&text, cx);
                self.refresh_command_completions(&text, cx);
                cx.notify();
                false
            }
            ModalOutcome::CommandSubmit { text } => {
                self.dismiss_command_overlay(window, cx);
                self.run_command_line(&text, window, cx);
                false
            }
            ModalOutcome::HintInput(action) => {
                self.handle_hint_key_action(action, window, cx);
                cx.notify();
                false
            }
            ModalOutcome::Caret(command) => {
                self.handle_caret_command(command, window, cx);
                cx.notify();
                false
            }
            ModalOutcome::Prompt(action) => {
                match action {
                    PromptKeyAction::Cancel | PromptKeyAction::No => {
                        self.dismiss_prompt_overlay(window, cx);
                    }
                    PromptKeyAction::Accept | PromptKeyAction::Yes => {
                        if self.fret.input_overlay.is_some() {
                            self.submit_input_overlay(window, cx);
                        } else {
                            let _ = self.fret.modal.leave_mode();
                        }
                    }
                    _ => {}
                }
                cx.notify();
                false
            }
            ModalOutcome::MarkSet(reg) => {
                self.set_mark_with_tree(reg, cx);
                cx.notify();
                false
            }
            ModalOutcome::MarkJump(reg) => {
                self.jump_mark_with_tree(reg, window, cx);
                cx.notify();
                false
            }
            ModalOutcome::MacroStart(reg) => {
                self.push_status_message(MessageLevel::Info, "macro", format!("Recording macro @{reg}"));
                cx.notify();
                false
            }
            ModalOutcome::MacroStop(reg) => {
                self.push_status_message(MessageLevel::Info, "macro", format!("Stopped recording macro @{reg}"));
                cx.notify();
                false
            }
            ModalOutcome::MacroRun(reg) => {
                let url = self.active_url();
                let replayed = {
                    let app = self.fret.app.borrow();
                    self.fret.modal.replay_macro(reg, &url, &app.config)
                };
                match replayed {
                    Ok(outcomes) => {
                        for item in outcomes {
                            self.handle_modal_outcome(item, "", window, cx);
                        }
                    }
                    Err(error) => {
                        self.push_status_message(MessageLevel::Warning, "macro", error.to_string());
                    }
                }
                cx.notify();
                false
            }
            ModalOutcome::ModeChanged { from, to } => {
                self.handle_mode_transition(from, to, window, cx);
                false
            }
            ModalOutcome::Message { text } => {
                self.push_status_message(MessageLevel::Info, "modal", text);
                cx.notify();
                false
            }
        }
    }

    fn handle_mode_transition(&mut self, from: Mode, to: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if from == Mode::Hint && to != Mode::Hint {
            self.fret.page_bridge.hints.cancel();
            self.fret.active_hint_request_id = None;
        }
        if from == Mode::Caret && to != Mode::Caret {
            self.fret.page_bridge.caret.exit();
        }
        if from == Mode::Insert && to != Mode::Insert {
            self.blur_active_page_focus();
        }
        if from == Mode::Command && to != Mode::Command {
            self.fret.command_field = None;
            self.fret._command_sub = None;
            self.fret.completion_state.set_items(Vec::new());
            self.fret.last_command_text.clear();
            self.fret.command_is_search = false;
        }
        if to == Mode::Caret && !self.fret.page_bridge.caret.is_active() {
            self.enter_caret_now(false, window, cx);
        }
        let mut fields = BTreeMap::new();
        fields.insert("from".to_owned(), from.as_str().to_owned());
        fields.insert("to".to_owned(), to.as_str().to_owned());
        self.emit_lua_event(LuaEvent::ModeChanged, fields, window, cx);
        if to == Mode::Insert {
            self.emit_lua_event(LuaEvent::InsertEntered, BTreeMap::new(), window, cx);
        }
        self.sync_views(window);
        cx.notify();
    }

    pub(super) fn run_command_line(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.fret.modal.take_count();
        self.run_command_line_with_count(line, count, window, cx);
    }

    fn run_command_line_with_count(
        &mut self,
        line: &str,
        count: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut before_fields = BTreeMap::new();
        before_fields.insert("command".to_owned(), trimmed.to_owned());
        if self.emit_lua_event(LuaEvent::CommandBefore, before_fields.clone(), window, cx) {
            return;
        }

        let url = self.active_url();
        let max_hist = {
            let app = self.fret.app.borrow();
            CommandHistory::max_items_from_config(&app.config, &url)
        };
        self.fret.modal.command_history_mut().push(trimmed, max_hist);

        let parsed = {
            let app = self.fret.app.borrow();
            self.fret.modal.parse_command_line(trimmed, count, &url, &app.config)
        };
        let repeat_count = count.unwrap_or(1).max(1);
        match parsed {
            Ok(commands) => {
                for command in commands {
                    let times = match &command {
                        BrowserCommand::Open { target, .. }
                            if !matches!(target, OpenTarget::Current) && repeat_count > 1 =>
                        {
                            repeat_count
                        }
                        BrowserCommand::TabNew { .. } if repeat_count > 1 => repeat_count,
                        _ => 1,
                    };
                    for _ in 0..times {
                        self.execute_browser_command(command.clone(), window, cx);
                    }
                }
            }
            Err(error) => {
                self.push_status_message(MessageLevel::Error, "command", error.to_string());
            }
        }
        self.emit_lua_event(LuaEvent::Command, before_fields, window, cx);
        cx.notify();
    }

    /// Opens the overlay for a text such as `:open ` or `/fox`, whose sigil becomes the prefix label.
    fn open_command_overlay_with_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (prefix, initial) = split_command_sigil(text);
        let (is_search, backward) = match prefix {
            "/" => (true, false),
            "?" => (true, true),
            _ => (false, false),
        };
        self.open_command_overlay(prefix, initial, is_search, backward, window, cx);
    }

    fn open_command_overlay(
        &mut self,
        prefix: &str,
        initial: &str,
        is_search: bool,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_composition();
        let initial_text = initial.to_owned();
        let cursor_end = initial_text.len();
        let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new(initial_text.clone(), cx);
            field.placeholder = if is_search { "Search in page" } else { "Enter command" };
            field.set_theme_colors(&theme);
            field.set_text(initial_text, cursor_end..cursor_end, cx);
            field
        });
        let focus = field.read(cx).focus.clone();
        let sub = cx.observe(&field, |shell, field, cx| {
            let text = field.read(cx).text.clone();
            if shell.fret.command_is_search {
                let url = shell.active_url();
                let incremental = {
                    let app = shell.fret.app.borrow();
                    crate::modal::SearchState::is_incremental(&app.config, &url)
                };
                if incremental && !text.is_empty() {
                    let backward = shell.fret.command_search_backward;
                    let dir = if backward {
                        crate::modal::SearchDirection::Backward
                    } else {
                        crate::modal::SearchDirection::Forward
                    };
                    let app = shell.fret.app.borrow();
                    let _ = shell
                        .fret
                        .modal
                        .search_mut()
                        .incremental_preview(&text, dir, &app.config, &url);
                    shell.fret.search_highlighted = true;
                    shell.fret.search_match_index = Some(0);
                    shell.with_active_view(|hub, view| hub.find_in_page(view, &text));
                }
            } else {
                // GPUI delivers observer callbacks asynchronously after sync_command_field_text returns,
                // so skip refreshes when the field matches the last programmatic or refreshed text.
                if text == shell.fret.last_command_text {
                    return;
                }
                shell.fret.last_command_text = text.clone();
                let cursor = text.len();
                shell.fret.modal.set_command_text(text.clone(), cursor);
                shell.refresh_command_completions(&text, cx);
            }
            cx.notify();
        });
        self.fret.command_prefix = prefix.to_owned();
        self.fret.command_is_search = is_search;
        self.fret.command_search_backward = backward;
        self.fret.last_command_text = initial.to_owned();
        self.fret.command_field = Some(field);
        self.fret._command_sub = Some(sub);
        if self.fret.modal.mode() != Mode::Command {
            let _ = self.fret.modal.enter_mode(Mode::Command);
        }
        if !is_search {
            self.fret.modal.set_command_text(initial, cursor_end);
            self.refresh_command_completions(initial, cx);
        } else {
            self.fret.completion_state.set_items(Vec::new());
        }
        window.focus(&focus, cx);
        self.sync_views(window);
        cx.notify();
    }

    fn sync_command_field_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(field) = self.fret.command_field.clone() {
            self.fret.last_command_text = text.to_owned();
            let len = text.len();
            field.update(cx, |field, cx| field.set_text(text.to_owned(), len..len, cx));
        }
    }

    fn dismiss_command_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fret.command_field = None;
        self.fret._command_sub = None;
        self.fret.command_is_search = false;
        self.fret.last_command_text.clear();
        self.fret.completion_state.set_items(Vec::new());
        let _ = self.fret.modal.take_pending_command_count();
        if self.fret.modal.mode() == Mode::Command {
            let _ = self.fret.modal.leave_mode();
        }
        self.focus_pane(self.active, window, cx);
    }

    fn submit_command_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.fret.command_field.clone() else {
            return;
        };
        let text = field.read(cx).text.clone();
        let is_search = self.fret.command_is_search;
        let backward = self.fret.command_search_backward;
        let pending_count = self.fret.modal.take_pending_command_count();
        // Enter in :tab-select takes the top tab of the list when none is chosen.
        let picks_top = text.split_whitespace().next() == Some("tab-select");
        let selected_value = self
            .fret
            .completion_state
            .selected
            .or(picks_top.then_some(0))
            .and_then(|idx| self.fret.completion_state.items.get(idx))
            .map(|item| item.value.clone());
        self.dismiss_command_overlay(window, cx);
        if is_search {
            self.run_search(&text, backward);
            return;
        }
        let line = if let Some(val) = selected_value {
            if let Some((head, _)) = text.split_once(char::is_whitespace) {
                format!("{head} {val}")
            } else {
                val
            }
        } else {
            text
        };
        self.run_command_line_with_count(&line, pending_count, window, cx);
    }

    fn blur_active_page_focus(&mut self) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let node_id = self
            .fret
            .page_bridge
            .trees
            .tree(view)
            .and_then(|tree| tree.focused_node_id().or_else(|| tree.root().map(|n| n.id)));
        if let Some(node_id) = node_id {
            self.hub
                .perform_accessibility_action(view, node_id, "blur", AccessibilityActionValue::Empty);
        } else {
            self.fret.pending_a11y = Some(PendingA11y::Blur);
            self.hub.request_accessibility_tree(view);
        }
    }

    fn move_command_completion(&mut self, next: bool, mark: bool, cx: &mut Context<Self>) {
        let url = self.active_url();
        let multi = self
            .fret
            .app
            .borrow()
            .config
            .get_bool_for_url("completion.multi_select", &url);
        let picked_value = if next {
            self.fret
                .completion_state
                .focus_next(mark, multi)
                .map(|item| item.value.clone())
        } else {
            self.fret
                .completion_state
                .focus_prev(mark, multi)
                .map(|item| item.value.clone())
        };
        if let Some(value) = picked_value {
            self.fret.command_scroll_to_selected.set(true);
            let current = self
                .fret
                .command_field
                .as_ref()
                .map(|f| f.read(cx).text.clone())
                .unwrap_or_default();
            let updated = if let Some((head, _)) = current.split_once(char::is_whitespace) {
                format!("{head} {value}")
            } else {
                value
            };
            self.sync_command_field_text(&updated, cx);
        }
        cx.notify();
    }

    fn toggle_command_completion_mark(&mut self, cx: &mut Context<Self>) {
        let url = self.active_url();
        let multi = self
            .fret
            .app
            .borrow()
            .config
            .get_bool_for_url("completion.multi_select", &url);
        self.fret.completion_state.toggle_mark(multi);
        cx.notify();
    }

    fn step_command_history(&mut self, older: bool, cx: &mut Context<Self>) {
        let current = self
            .fret
            .command_field
            .as_ref()
            .map(|f| f.read(cx).text.clone())
            .unwrap_or_default();
        let replacement = if older {
            self.fret
                .modal
                .command_history_mut()
                .prev(&current)
                .map(str::to_owned)
        } else {
            self.fret.modal.command_history_mut().next().map(str::to_owned)
        };
        if let Some(text) = replacement {
            self.sync_command_field_text(&text, cx);
            self.refresh_command_completions(&text, cx);
            cx.notify();
        }
    }

    /// Active-workspace tabs numbered from 1 as the tab bar numbers them, most recently used first and current last.
    fn tabs_by_recent_use(&self) -> Vec<TabEntry> {
        let ws_id = self.fret.active_workspace_id;
        let numbers: BTreeMap<ViewId, usize> = self.real_tab_numbers().into_iter().collect();
        let mut tabs: Vec<(u64, TabEntry)> = self
            .panes
            .iter()
            .enumerate()
            .filter(|(_, pane)| pane.workspace_id == ws_id && pane.split_clone_of.is_none())
            .map(|(index, pane)| {
                let tab_index = numbers.get(&pane.view).copied().unwrap_or(0) + 1;
                let order = if index == self.active { 0 } else { pane.last_used + 1 };
                let entry = TabEntry {
                    index: tab_index,
                    title: pane.state.title.clone(),
                    url: self.shown_url(&pane.state.url),
                };
                (order, entry)
            })
            .collect();
        tabs.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
        tabs.into_iter().map(|(_, entry)| entry).collect()
    }

    fn real_tab_indices(&self) -> Vec<usize> {
        let ws_id = self.fret.active_workspace_id;
        self.panes
            .iter()
            .enumerate()
            .filter_map(|(idx, pane)| (pane.workspace_id == ws_id && pane.split_clone_of.is_none()).then_some(idx))
            .collect()
    }

    /// Real tab indices for `J`/`K` navigation in the active workspace, skipping tabs in collapsed groups after the group's first tab.
    fn navigable_tab_indices(&self) -> Vec<usize> {
        let ws_id = self.fret.active_workspace_id;
        let collapsed: HashSet<u64> = self
            .fret
            .groups
            .iter()
            .filter(|g| g.collapsed)
            .map(|g| g.id)
            .collect();
        let pairs: Vec<(usize, Option<u64>)> = self
            .panes
            .iter()
            .enumerate()
            .filter(|(_, pane)| pane.workspace_id == ws_id && pane.split_clone_of.is_none())
            .map(|(idx, pane)| (idx, pane.group_id))
            .collect();
        super::tabs::filter_collapsed_group_tabs(&pairs, &collapsed)
    }

    /// Finds `self.active` inside `navigable`, falling back to its collapsed group's first tab when inside one.
    fn current_navigable_pos(&self, navigable: &[usize]) -> usize {
        if let Some(pos) = navigable.iter().position(|&i| i == self.active) {
            return pos;
        }
        if let Some(gid) = self.panes.get(self.active).and_then(|p| p.group_id)
            && let Some(pos) = navigable
                .iter()
                .position(|&i| self.panes[i].group_id == Some(gid))
        {
            return pos;
        }
        0
    }

    fn other_windows_for_completion(&self, cx: &Context<Self>) -> (Vec<WindowEntry>, Vec<OtherWindowTabEntry>) {
        let mut windows = Vec::new();
        let mut tabs = Vec::new();
        for handle in super::tabs::window_handles(cx) {
            if Some(handle.window_id()) == self.gpui_window_id {
                continue;
            }
            let Ok(other) = handle.read(cx) else {
                continue;
            };
            let active_title = other
                .panes
                .get(other.active)
                .map(|p| {
                    if p.state.title.is_empty() {
                        p.state.url.clone()
                    } else {
                        p.state.title.clone()
                    }
                })
                .unwrap_or_default();
            windows.push(WindowEntry {
                id: other.window_id,
                tab_count: other.panes.len(),
                active_title,
                is_private: other.is_private,
            });
            for (idx, pane) in other.panes.iter().enumerate() {
                let title = if pane.state.title.is_empty() {
                    pane.state.url.clone()
                } else {
                    pane.state.title.clone()
                };
                tabs.push(OtherWindowTabEntry {
                    window_id: other.window_id,
                    tab_index: idx + 1,
                    title,
                    url: pane.state.url.clone(),
                });
            }
        }
        windows.sort_by_key(|w| w.id);
        tabs.sort_by_key(|t| (t.window_id, t.tab_index));
        (windows, tabs)
    }

    fn refresh_command_completions(&mut self, input: &str, cx: &Context<Self>) {
        let url = self.active_url();
        let history_limit = {
            let max_items = self
                .fret
                .app
                .borrow()
                .config
                .get_int("completion.web_history.max_items");
            if max_items < 0 { 1000 } else { max_items as usize }
        };
        let history = self.history_entries_for_completion(history_limit);
        let bookmarks = self.bookmarks_for_completion();
        let tabs = self.tabs_by_recent_use();
        let (other_windows, other_window_tabs) = self.other_windows_for_completion(cx);
        let commands = self.fret.modal.commands().all_commands();
        let items = {
            let mut app = self.fret.app.borrow_mut();
            let settings: Vec<ModalSettingEntry> = all_settings()
                .iter()
                .map(|meta| ModalSettingEntry {
                    name: meta.name.to_owned(),
                    value: app
                        .config
                        .get(meta.name)
                        .map(|val| val.to_display_string())
                        .unwrap_or_default(),
                    desc: meta.description.to_owned(),
                })
                .collect();
            let themes = app.config.available_themes();
            let search_engines = app
                .config
                .search_engine_list()
                .into_iter()
                .map(|engine| SearchEngineEntry {
                    shortcut: engine.keywords[0].clone(),
                    name: engine.name,
                    url_template: engine.url,
                })
                .collect();
            let sessions = app.sessions.list().unwrap_or_default();
            let lua_items = if let Some((name, arglead)) = input.split_once(char::is_whitespace)
                && app.lua.has_command(name)
            {
                app.lua
                    .complete_command(name, arglead.trim())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(value, desc)| crate::contract::CompletionItem {
                        category: "Lua".to_owned(),
                        label: value.clone(),
                        detail: desc.unwrap_or_default(),
                        value,
                        timestamp: None,
                        marked: false,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let data = CompletionData {
                commands,
                settings,
                themes,
                tabs,
                other_windows,
                other_window_tabs,
                search_engines,
                bookmarks,
                history,
                sessions,
                filesystem: Vec::new(),
                lua_items,
            };
            generate_completions(input, &data, &app.config, &url, true)
        };
        self.fret.completion_state.set_items(items);
        self.fret.command_scroll_to_selected.set(true);
    }

    fn run_search(&mut self, pattern: &str, backward: bool) {
        if pattern.is_empty() {
            return;
        }
        let url = self.active_url();
        let dir = if backward {
            crate::modal::SearchDirection::Backward
        } else {
            crate::modal::SearchDirection::Forward
        };
        {
            let app = self.fret.app.borrow();
            let _ = self.fret.modal.search_mut().start(pattern, dir, &app.config, &url);
        }
        self.fret.search_highlighted = true;
        self.fret.search_match_index = Some(0);
        self.fret.search_match_total = None;
        self.with_active_view(|hub, view| {
            hub.find_in_page(view, pattern);
            if backward {
                hub.find_in_page_previous_match(view);
            }
        });
    }

    fn set_mark_with_tree(&mut self, register: char, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(self.active) else {
            return;
        };
        let (tab_id, url) = (pane.view, pane.state.url.clone());
        let (scroll_x, scroll_y) = if register.is_ascii_lowercase() {
            let Some(tree) = self.fresh_accessibility_tree(tab_id, PendingA11y::SetMark { register }) else {
                return;
            };
            tree.scroll_offset()
        } else {
            (0.0, 0.0)
        };
        if let Err(error) = self.fret.modal.marks_mut().set(tab_id, register, url, scroll_x, scroll_y) {
            self.push_status_message(MessageLevel::Warning, "marks", error.to_string());
        } else {
            self.push_status_message(MessageLevel::Info, "marks", format!("Mark '{register}' set"));
        }
        cx.notify();
    }

    fn jump_mark_with_tree(&mut self, register: char, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(self.active) else {
            return;
        };
        let (tab_id, current_url) = (pane.view, pane.state.url.clone());
        let Some(target) = self.fret.modal.marks().get(tab_id, register) else {
            let message = if crate::modal::Marks::is_valid_jump_register(register) {
                format!("mark '{register}' is not set")
            } else {
                format!("invalid mark register '{register}'")
            };
            self.push_status_message(MessageLevel::Warning, "marks", message);
            cx.notify();
            return;
        };
        match target {
            crate::modal::MarkTarget::Global(mark) => {
                let _ = self.fret.modal.marks_mut().jump(tab_id, register, &current_url, 0.0, 0.0);
                let url = mark.url;
                if let Some(existing) = self.panes.iter().position(|p| p.state.url == url) {
                    self.select_tab(existing, window, cx);
                } else {
                    self.load_url(tab_id, &url);
                }
            }
            crate::modal::MarkTarget::Local(mark) if mark.url != current_url => {
                let _ = self.fret.modal.marks_mut().jump(tab_id, register, &current_url, 0.0, 0.0);
                self.load_url(tab_id, &mark.url);
            }
            crate::modal::MarkTarget::Local(_) => {
                let Some(tree) = self.fresh_accessibility_tree(tab_id, PendingA11y::JumpMark { register }) else {
                    return;
                };
                let (current_x, current_y) = tree.scroll_offset();
                if let Ok(crate::modal::MarkTarget::Local(mark)) =
                    self.fret
                        .modal
                        .marks_mut()
                        .jump(tab_id, register, &current_url, current_x, current_y)
                {
                    let dx = mark.scroll_x - current_x;
                    let dy = mark.scroll_y - current_y;
                    if dx.abs() >= 1.0 || dy.abs() >= 1.0 {
                        let scroll_cfg = {
                            let app = self.fret.app.borrow();
                            ScrollConfig {
                                smooth: false,
                                ..ScrollConfig::from_config(&app.config, Some(&current_url))
                            }
                        };
                        let vp = self.active_viewport_css();
                        let anchor = ((vp.width * 0.5) as i32, (vp.height * 0.5) as i32);
                        self.execute_scroll_plan(scroll_px(dx, dy, anchor, scroll_cfg), cx);
                    }
                }
            }
        }
        cx.notify();
    }

    fn scroll_to_perc_with_tree(&mut self, perc: f64, horizontal: bool, cx: &mut Context<Self>) {
        let url = self.active_url();
        let scroll_cfg = {
            let app = self.fret.app.borrow();
            ScrollConfig::from_config(&app.config, Some(&url))
        };
        let vp = self.active_viewport_css();
        let anchor = ((vp.width * 0.5) as i32, (vp.height * 0.5) as i32);
        let axis_len = f64::from(if horizontal { vp.width } else { vp.height });
        if perc <= 0.0 || perc >= 100.0 || perc.is_nan() {
            self.execute_scroll_plan(scroll_to_perc(perc, axis_len, axis_len, anchor, scroll_cfg), cx);
            return;
        }
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let Some(tree) = self.fresh_accessibility_tree(view, PendingA11y::ScrollToPerc { perc, horizontal }) else {
            return;
        };
        let (doc_w, doc_h) = tree.document_extent();
        let measured = if horizontal { doc_w } else { doc_h };
        let doc_len = if measured > axis_len { measured } else { axis_len * 4.0 };
        self.execute_scroll_plan(scroll_to_perc(perc, doc_len, axis_len, anchor, scroll_cfg), cx);
    }

    fn follow_active_search_match(
        &mut self,
        open_in_new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let query = self.fret.modal.search().last_pattern().unwrap_or_default().to_owned();
        if query.is_empty() {
            return;
        }
        let Some(match_index) = self.fret.search_match_index else {
            return;
        };
        let Some(tree) = self.fresh_accessibility_tree(view, PendingA11y::FollowSearchMatch { open_in_new_tab }) else {
            return;
        };
        if let Some(href) = tree.link_url_for_search_match(&query, match_index) {
            let target = if open_in_new_tab {
                OpenTarget::Tab
            } else {
                OpenTarget::Current
            };
            self.open_url_with_target(&href, target, window, cx);
        }
    }

    fn open_url_with_target(&mut self, url: &str, target: OpenTarget, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            OpenTarget::Current => {
                if let Some(view) = self.panes.get(self.active).map(|pane| pane.view) {
                    self.hub.set_next_history_visit_transition(view, TRANSITION_OMNIBOX);
                    self.load_url(view, url);
                }
            }
            OpenTarget::Tab => {
                self.open_tabs(vec![Opening::Url(url.to_owned())], true, window, cx);
            }
            OpenTarget::TabBg => {
                self.open_tabs(vec![Opening::Url(url.to_owned())], false, window, cx);
            }
            OpenTarget::Window => {
                self.open_new_window_with_privacy(vec![Opening::Url(url.to_owned())], false, cx);
            }
            OpenTarget::Private => {
                self.open_new_window_with_privacy(vec![Opening::Url(url.to_owned())], true, cx);
            }
        }
    }

    fn active_viewport_css(&self) -> crate::contract::CssRect {
        let Some(pane) = self.panes.get(self.active) else {
            return crate::contract::CssRect {
                x: 0.0,
                y: 0.0,
                width: 1280.0,
                height: 720.0,
            };
        };
        if let Some((size, scale)) = pane.viewport {
            let s = scale.max(0.5);
            crate::contract::CssRect {
                x: 0.0,
                y: 0.0,
                width: size.width as f32 / s,
                height: size.height as f32 / s,
            }
        } else {
            crate::contract::CssRect {
                x: 0.0,
                y: 0.0,
                width: 1280.0,
                height: 720.0,
            }
        }
    }

    /// Returns the view's accessibility tree if it arrived for this request, or requests one and runs `pending` on arrival.
    /// Bounds in a kept tree go stale when the page scrolls, and scrolling sends no tree change.
    fn fresh_accessibility_tree(&mut self, view: ViewId, pending: PendingA11y) -> Option<A11yTree> {
        if self.fret.fresh_a11y_view.take() == Some(view)
            && let Some(tree) = self.fret.page_bridge.trees.tree(view)
        {
            return Some(tree.clone());
        }
        self.fret.pending_a11y = Some(pending);
        self.hub.request_accessibility_tree(view);
        None
    }

    fn start_hints_now(
        &mut self,
        group: HintGroup,
        target: HintTarget,
        rapid: bool,
        request_id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let Some(tree) = self.fresh_accessibility_tree(
            view,
            PendingA11y::Hint {
                group: group.clone(),
                target,
                rapid,
                request_id,
            },
        ) else {
            return;
        };
        let url = self.active_url();
        let config = {
            let app = self.fret.app.borrow();
            HintsConfig::from_config(&app.config, Some(&url))
        };
        let viewport = self.active_viewport_css();
        self.fret.page_bridge.hints = HintsSession::start(&tree, viewport, group, target, rapid, config);
        self.fret.active_hint_request_id = request_id;
        if self.fret.page_bridge.hints.is_active() {
            let _ = self.fret.modal.enter_mode(Mode::Hint);
            self.sync_views(window);
        } else {
            // The engine entered hint mode when the key was pressed; with nothing to pick, leave it.
            let _ = self.fret.modal.enter_mode(Mode::Normal);
            self.push_status_message(MessageLevel::Info, "hints", "No matching hints on page");
        }
        cx.notify();
    }

    fn handle_hint_key_action(&mut self, action: HintKeyAction, window: &mut Window, cx: &mut Context<Self>) {
        let now_ms = unix_ms();
        let outcome = match action {
            HintKeyAction::PushChar(ch) => self.fret.page_bridge.hints.handle_char(ch, now_ms),
            HintKeyAction::PopChar => self.fret.page_bridge.hints.handle_backspace(),
            HintKeyAction::FollowActive => self.fret.page_bridge.hints.confirm(),
            HintKeyAction::Cancel => {
                self.fret.page_bridge.hints.cancel();
                HintKeyOutcome::Cancelled
            }
        };
        self.handle_hint_outcome(outcome, window, cx);
    }

    fn handle_hint_outcome(&mut self, outcome: HintKeyOutcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            HintKeyOutcome::Updated | HintKeyOutcome::NoMatch => {}
            HintKeyOutcome::Cancelled => {
                let req_id = self.fret.active_hint_request_id.take();
                if let Some(request_id) = req_id {
                    let actions = self
                        .fret
                        .app
                        .borrow_mut()
                        .lua
                        .resolve_page_hint(request_id, None, None, Some("cancelled"))
                        .unwrap_or_default();
                    self.apply_lua_actions(actions, window, cx);
                }
                if self.fret.modal.mode() == Mode::Hint {
                    let _ = self.fret.modal.leave_mode();
                }
            }
            HintKeyOutcome::Resolved(resolution) => {
                let is_rapid = self.fret.page_bridge.hints.is_rapid();
                self.apply_hint_resolution(resolution, window, cx);
                if !is_rapid && self.fret.modal.mode() == Mode::Hint {
                    let _ = self.fret.modal.leave_mode();
                    self.fret.page_bridge.hints.cancel();
                    self.fret.active_hint_request_id = None;
                }
            }
        }
    }

    fn apply_hint_resolution(&mut self, resolution: HintResolution, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(self.active) else {
            return;
        };
        let view = pane.view;
        let scale = window.scale_factor();
        match resolution {
            HintResolution::ClickAt(rect) => {
                let x = ((rect.x + rect.width * 0.5) * scale).round() as i32;
                let y = ((rect.y + rect.height * 0.5) * scale).round() as i32;
                let down = MouseEvent {
                    kind: MouseEventType::Down,
                    x,
                    y,
                    button: input::BUTTON_PRIMARY,
                    buttons: input::BUTTON_PRIMARY,
                    modifiers: 0,
                    wheel_delta_x: 0.0,
                    wheel_delta_y: 0.0,
                    wheel_tick_120ths_x: 0.0,
                    wheel_tick_120ths_y: 0.0,
                    is_precise: false,
                    click_count: 1,
                };
                let up = MouseEvent {
                    kind: MouseEventType::Up,
                    button: input::BUTTON_PRIMARY,
                    buttons: input::BUTTON_NONE,
                    ..down
                };
                self.hub.mouse_event(view, &down);
                self.hub.mouse_event(view, &up);
            }
            HintResolution::HoverAt(rect) => {
                let x = ((rect.x + rect.width * 0.5) * scale).round() as i32;
                let y = ((rect.y + rect.height * 0.5) * scale).round() as i32;
                let mv = MouseEvent {
                    kind: MouseEventType::Move,
                    x,
                    y,
                    button: input::BUTTON_NONE,
                    buttons: input::BUTTON_NONE,
                    modifiers: 0,
                    wheel_delta_x: 0.0,
                    wheel_delta_y: 0.0,
                    wheel_tick_120ths_x: 0.0,
                    wheel_tick_120ths_y: 0.0,
                    is_precise: false,
                    click_count: 0,
                };
                self.hub.mouse_event(view, &mv);
            }
            HintResolution::RightClickAt(rect) => {
                let x = ((rect.x + rect.width * 0.5) * scale).round() as i32;
                let y = ((rect.y + rect.height * 0.5) * scale).round() as i32;
                let down = MouseEvent {
                    kind: MouseEventType::Down,
                    x,
                    y,
                    button: input::BUTTON_SECONDARY,
                    buttons: input::BUTTON_SECONDARY,
                    modifiers: 0,
                    wheel_delta_x: 0.0,
                    wheel_delta_y: 0.0,
                    wheel_tick_120ths_x: 0.0,
                    wheel_tick_120ths_y: 0.0,
                    is_precise: false,
                    click_count: 1,
                };
                let up = MouseEvent {
                    kind: MouseEventType::Up,
                    button: input::BUTTON_SECONDARY,
                    buttons: input::BUTTON_NONE,
                    ..down
                };
                self.hub.mouse_event(view, &down);
                self.hub.mouse_event(view, &up);
            }
            HintResolution::FocusNode(node_id) => {
                self.hub
                    .perform_accessibility_action(view, node_id, "focus", AccessibilityActionValue::Empty);
                let _ = self.fret.modal.enter_mode(Mode::Insert);
            }
            HintResolution::OpenUrl(url, target) => self.open_url_with_target(&url, target, window, cx),
            HintResolution::Yank(text, primary) => {
                let cleaned = self.strip_yank_url(&text);
                if primary {
                    cx.write_to_primary(ClipboardItem::new_string(cleaned.clone()));
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(cleaned.clone()));
                }
                self.push_status_message(MessageLevel::Info, "yank", format!("Yanked {cleaned}"));
            }
            HintResolution::Download(url) => {
                self.open_url_with_target(&url, OpenTarget::TabBg, window, cx);
                self.push_status_message(MessageLevel::Info, "download", format!("Opened {url}"));
            }
            // The engine has no accessibility action that removes or hides an element, so these go through the
            // inspector's connection.
            HintResolution::DeleteNode(node_id) => {
                self.request_inspector(view, InspectorRequest::Delete(node_id), window, cx)
            }
            HintResolution::HideNode(node_id) => {
                self.request_inspector(view, InspectorRequest::Hide(node_id), window, cx)
            }
            HintResolution::InspectNode(node_id) => {
                self.request_inspector(view, InspectorRequest::Inspect(node_id), window, cx)
            }
            HintResolution::LuaPicked { request_id, url, text } => {
                self.fret.active_hint_request_id = None;
                let actions = self
                    .fret
                    .app
                    .borrow_mut()
                    .lua
                    .resolve_page_hint(request_id, url.as_deref(), Some(&text), None)
                    .unwrap_or_default();
                self.apply_lua_actions(actions, window, cx);
            }
        }
    }

    fn enter_caret_now(&mut self, line: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let Some(tree) = self.fresh_accessibility_tree(view, PendingA11y::Caret { line }) else {
            return;
        };
        let viewport = self.active_viewport_css();
        if self.fret.page_bridge.caret.enter(&tree, viewport).is_some() {
            if line {
                self.fret.page_bridge.caret.toggle_line_selection();
            }
            let _ = self.fret.modal.enter_mode(Mode::Caret);
            self.sync_views(window);
        } else {
            self.push_status_message(MessageLevel::Info, "caret", "No selectable text found");
        }
        cx.notify();
    }

    fn handle_caret_command(&mut self, cmd: CaretCommand, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let Some(tree) = self.fret.page_bridge.trees.tree(view).cloned() else {
            return;
        };
        let move_motion = |motion, count| Some((motion, count));
        let motion = match cmd {
            CaretCommand::MoveLeft { count } => move_motion(CaretMotion::Left, count),
            CaretCommand::MoveDown { count } => move_motion(CaretMotion::Down, count),
            CaretCommand::MoveUp { count } => move_motion(CaretMotion::Up, count),
            CaretCommand::MoveRight { count } => move_motion(CaretMotion::Right, count),
            CaretCommand::MoveWordNext { count } => move_motion(CaretMotion::WordForward, count),
            CaretCommand::MoveWordPrev { count } => move_motion(CaretMotion::WordBackward, count),
            CaretCommand::MoveWordEnd { count } => move_motion(CaretMotion::WordEnd, count),
            CaretCommand::MoveLineStart => move_motion(CaretMotion::LineStart, 1),
            CaretCommand::MoveLineEnd => move_motion(CaretMotion::LineEnd, 1),
            CaretCommand::MoveDocStart => move_motion(CaretMotion::DocumentStart, 1),
            CaretCommand::MoveDocEnd => move_motion(CaretMotion::DocumentEnd, 1),
            CaretCommand::ToggleSelection { line } => {
                if line {
                    self.fret.page_bridge.caret.toggle_line_selection();
                } else {
                    self.fret.page_bridge.caret.toggle_selection();
                }
                return;
            }
            CaretCommand::YankSelection => {
                let text = self.fret.page_bridge.caret.selected_text(&tree);
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    self.push_status_message(
                        MessageLevel::Info,
                        "caret",
                        format!("Yanked {} chars", text.chars().count()),
                    );
                }
                self.fret.page_bridge.caret.exit();
                let _ = self.fret.modal.leave_mode();
                return;
            }
            CaretCommand::FollowLink => {
                if let Some(url) = self.fret.page_bridge.caret.enclosing_link_url(&tree) {
                    self.fret.page_bridge.caret.exit();
                    let _ = self.fret.modal.leave_mode();
                    self.open_url_with_target(&url, OpenTarget::Current, window, cx);
                }
                return;
            }
            CaretCommand::ClearSelectionOrLeave => {
                if self.fret.page_bridge.caret.is_selecting() {
                    self.fret.page_bridge.caret.toggle_selection();
                } else {
                    self.fret.page_bridge.caret.exit();
                    let _ = self.fret.modal.leave_mode();
                }
                return;
            }
        };
        if let Some((motion, count)) = motion {
            let viewport = self.active_viewport_css();
            if let Some(outcome) =
                self.fret
                    .page_bridge
                    .caret
                    .move_caret(&tree, motion, count.max(1) as usize, viewport)
                && let Some(node_id) = outcome.scroll_into_view
            {
                self.hub.perform_accessibility_action(
                    view,
                    node_id,
                    "scroll_into_view",
                    AccessibilityActionValue::Empty,
                );
            }
        }
    }

    fn flush_scroll_steps(&mut self, now: Instant) -> bool {
        if self.fret.active_scroll_steps.is_empty() {
            return false;
        }
        let mut due = Vec::new();
        let mut remaining = Vec::new();
        for step in self.fret.active_scroll_steps.drain(..) {
            if step.0 <= now {
                due.push(step);
            } else {
                remaining.push(step);
            }
        }
        self.fret.active_scroll_steps = remaining;
        for (_, view, event) in due {
            self.hub.mouse_event(view, &event);
        }
        !self.fret.active_scroll_steps.is_empty()
    }

    fn ensure_scroll_pump(&mut self, cx: &mut Context<Self>) {
        if self.fret.scroll_pump_active || self.fret.active_scroll_steps.is_empty() {
            return;
        }
        self.fret.scroll_pump_active = true;
        cx.spawn(async move |shell, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(8)).await;
                let keep_going = shell
                    .update(cx, |shell, _| {
                        let more = shell.flush_scroll_steps(Instant::now());
                        if !more {
                            shell.fret.scroll_pump_active = false;
                        }
                        more
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn schedule_wheel_steps(
        &mut self,
        view: ViewId,
        steps: Vec<crate::page_bridge::ScrollStep>,
        cx: &mut Context<Self>,
    ) {
        if steps.is_empty() {
            return;
        }
        let now = Instant::now();
        // Smoothly blend with any in-flight scroll for this view (accumulate same direction, cancel reversal).
        let (mut rem_x, mut rem_y) = (0.0, 0.0);
        let mut keep = Vec::with_capacity(self.fret.active_scroll_steps.len());
        for step in self.fret.active_scroll_steps.drain(..) {
            if step.1 == view {
                rem_x += step.2.wheel_delta_x;
                rem_y += step.2.wheel_delta_y;
            } else {
                keep.push(step);
            }
        }
        self.fret.active_scroll_steps = keep;
        let final_steps = if rem_x != 0.0 || rem_y != 0.0 {
            let new_x: f64 = steps.iter().map(|s| s.event.wheel_delta_x).sum();
            let new_y: f64 = steps.iter().map(|s| s.event.wheel_delta_y).sum();
            let (total_x, total_y) = crate::page_bridge::blend_scroll_deltas(rem_x, rem_y, new_x, new_y);
            let anchor = (steps[0].event.x, steps[0].event.y);
            let cfg = if steps.len() > 1 {
                ScrollConfig {
                    smooth: true,
                    smooth_steps: steps.len(),
                    step_interval_ms: steps[1].delay_ms.saturating_sub(steps[0].delay_ms).max(1),
                    ..ScrollConfig::default()
                }
            } else {
                ScrollConfig {
                    smooth: false,
                    ..ScrollConfig::default()
                }
            };
            crate::page_bridge::wheel_scroll_steps(total_x, total_y, anchor, cfg)
        } else {
            steps
        };
        for step in final_steps {
            if step.delay_ms == 0 {
                self.hub.mouse_event(view, &step.event);
            } else {
                self.fret
                    .active_scroll_steps
                    .push((now + Duration::from_millis(step.delay_ms), view, step.event));
            }
        }
        self.ensure_scroll_pump(cx);
    }

    fn execute_scroll_plan(&mut self, plan: ScrollPlan, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        match plan {
            ScrollPlan::Keys(keys) => {
                for key in keys {
                    self.hub.key_event(view, &key);
                }
            }
            ScrollPlan::Wheel(steps) => self.schedule_wheel_steps(view, steps, cx),
            ScrollPlan::KeysThenWheel { keys, wheel } => {
                for key in keys {
                    self.hub.key_event(view, &key);
                }
                self.schedule_wheel_steps(view, wheel, cx);
            }
        }
    }

    fn strip_yank_url(&self, url: &str) -> String {
        let app = self.fret.app.borrow();
        let ignored = app.config.get_string_list("url.yank_ignored_parameters").to_vec();
        strip_ignored_params(url, &ignored)
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn execute_browser_command(&mut self, cmd: BrowserCommand, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            BrowserCommand::Open { url, target } => {
                let resolved = {
                    let app = self.fret.app.borrow();
                    resolve_open_url(&app.config, &url)
                };
                self.open_url_with_target(&resolved, target, window, cx);
            }
            BrowserCommand::Reload { force } => {
                self.with_active_view(|hub, view| {
                    if force {
                        hub.reload_bypass_cache(view);
                    } else {
                        hub.reload(view);
                    }
                });
            }
            BrowserCommand::Back { count } => {
                for _ in 0..count.max(1) {
                    self.with_active_view(crate::hub::Hub::go_back);
                }
            }
            BrowserCommand::Forward { count } => {
                for _ in 0..count.max(1) {
                    self.with_active_view(crate::hub::Hub::go_forward);
                }
            }
            BrowserCommand::Stop => self.with_active_view(crate::hub::Hub::stop_loading),
            BrowserCommand::NavigateUp { count, target } => {
                let url = self.active_url();
                if let Some(parent) = navigate_up_url(&url, count) {
                    self.open_url_with_target(&parent, target, window, cx);
                }
            }
            BrowserCommand::NavigateRoot { target } => {
                let url = self.active_url();
                if let Some(root) = navigate_root_url(&url) {
                    self.open_url_with_target(&root, target, window, cx);
                }
            }
            BrowserCommand::UrlIncDec { delta, target } => {
                let url = self.active_url();
                let segments = self
                    .fret
                    .app
                    .borrow()
                    .config
                    .get_string_list("url.incdec_segments")
                    .to_vec();
                if let Some(next) = incdec_url(&url, delta, &segments) {
                    self.open_url_with_target(&next, target, window, cx);
                }
            }
            BrowserCommand::Scroll { direction, count } => {
                let url = self.active_url();
                let scroll_cfg = {
                    let app = self.fret.app.borrow();
                    ScrollConfig::from_config(&app.config, Some(&url))
                };
                let vp = self.active_viewport_css();
                let anchor = ((vp.width * 0.5) as i32, (vp.height * 0.5) as i32);
                let dir = match direction {
                    ModalScrollDir::Up => BridgeScrollDir::Up,
                    ModalScrollDir::Down => BridgeScrollDir::Down,
                    ModalScrollDir::Left => BridgeScrollDir::Left,
                    ModalScrollDir::Right => BridgeScrollDir::Right,
                    ModalScrollDir::Top => BridgeScrollDir::Top,
                    ModalScrollDir::Bottom => BridgeScrollDir::Bottom,
                    ModalScrollDir::PageUp => BridgeScrollDir::PageUp,
                    ModalScrollDir::PageDown => BridgeScrollDir::PageDown,
                };
                self.execute_scroll_plan(scroll_direction(dir, count.max(1) as usize, anchor, scroll_cfg), cx);
            }
            BrowserCommand::ScrollPage { dx, dy } => {
                let url = self.active_url();
                let scroll_cfg = {
                    let app = self.fret.app.borrow();
                    ScrollConfig::from_config(&app.config, Some(&url))
                };
                let vp = self.active_viewport_css();
                let anchor = ((vp.width * 0.5) as i32, (vp.height * 0.5) as i32);
                self.execute_scroll_plan(
                    scroll_page(dy, dx, f64::from(vp.width), f64::from(vp.height), anchor, scroll_cfg),
                    cx,
                );
            }
            BrowserCommand::ScrollToPerc { perc, horizontal } => {
                self.scroll_to_perc_with_tree(perc, horizontal, cx);
            }
            BrowserCommand::ScrollToPx { x, y } => {
                let url = self.active_url();
                let scroll_cfg = {
                    let app = self.fret.app.borrow();
                    ScrollConfig::from_config(&app.config, Some(&url))
                };
                let vp = self.active_viewport_css();
                let anchor = ((vp.width * 0.5) as i32, (vp.height * 0.5) as i32);
                if x.is_none() && y == Some(0.0) {
                    self.execute_scroll_plan(scroll_key(ScrollKey::Home, 0), cx);
                } else {
                    self.execute_scroll_plan(scroll_px(x.unwrap_or(0.0), y.unwrap_or(0.0), anchor, scroll_cfg), cx);
                }
            }
            BrowserCommand::TabNew {
                url,
                background,
                private,
            } => {
                if private {
                    let openings = url
                        .map(|raw| {
                            let resolved = resolve_open_url(&self.fret.app.borrow().config, &raw);
                            vec![Opening::Url(resolved)]
                        })
                        .unwrap_or_default();
                    self.open_new_window_with_privacy(openings, true, cx);
                } else {
                    let openings = url
                        .map(|raw| {
                            let resolved = resolve_open_url(&self.fret.app.borrow().config, &raw);
                            vec![Opening::Url(resolved)]
                        })
                        .unwrap_or_default();
                    self.open_tabs(openings, !background, window, cx);
                }
            }
            BrowserCommand::TabClose {
                all,
                force,
                index,
                count,
            } => {
                if all {
                    let keep = self.active;
                    let targets: Vec<usize> = (0..self.panes.len())
                        .filter(|i| *i != keep && self.panes[*i].split_clone_of.is_none())
                        .rev()
                        .collect();
                    for idx in targets {
                        if force || !self.panes[idx].is_pinned {
                            self.remove_tab(idx, window, cx);
                        }
                    }
                    return;
                }
                let real_indices = self.real_tab_indices();
                let pinned_close = self.fret.app.borrow().config.get_str("tabs.pinned.close").to_owned();
                if index.is_none()
                    && let Some(pane) = self.panes.get(self.active)
                    && pane.split_clone_of.is_some()
                {
                    self.close_tab_at(self.active);
                    return;
                }
                let start_pos = match index {
                    Some(idx) => {
                        let Some(pos) = real_indices.iter().position(|&p| p == idx) else {
                            return;
                        };
                        pos
                    }
                    None => match real_indices.iter().position(|&p| p == self.active) {
                        Some(pos) => pos,
                        None => return,
                    },
                };
                let n = count.max(1) as usize;
                let target_views: Vec<ViewId> = real_indices
                    .iter()
                    .skip(start_pos)
                    .take(n)
                    .map(|&idx| self.panes[idx].view)
                    .collect();
                if target_views.is_empty() {
                    return;
                }
                let ws_id = self.panes[real_indices[start_pos]].workspace_id;
                let ws_real_indices: Vec<usize> = real_indices
                    .iter()
                    .copied()
                    .filter(|&i| self.panes[i].workspace_id == ws_id)
                    .collect();
                if ws_real_indices.len() == 1 && target_views.len() == 1 {
                    let only_idx = ws_real_indices[0];
                    if self.panes[only_idx].is_pinned && !force && pinned_close == "ignore" {
                        self.push_status_message(MessageLevel::Info, "tabs", "Pinned tab ignored (use --force to close)");
                        return;
                    }
                    let last_close = self.fret.app.borrow().config.get_str("tabs.last_close").to_owned();
                    match last_close.as_str() {
                        "ignore" => return,
                        "blank" => {
                            self.open_url_with_target(super::BLANK_PAGE, OpenTarget::Current, window, cx);
                            return;
                        }
                        "startpage" | "default-page" => {
                            let url = self.fret.app.borrow().config.default_page().to_owned();
                            let url = if url.is_empty() {
                                super::BLANK_PAGE.to_owned()
                            } else {
                                url
                            };
                            self.open_url_with_target(&url, OpenTarget::Current, window, cx);
                            return;
                        }
                        _ => {}
                    }
                }
                for view in target_views.into_iter().rev() {
                    let Some(idx) = self.pane_of(view) else {
                        continue;
                    };
                    if self.panes[idx].is_pinned && !force && pinned_close == "ignore" {
                        self.push_status_message(MessageLevel::Info, "tabs", "Pinned tab ignored (use --force to close)");
                        continue;
                    }
                    self.close_tab_at(idx);
                }
            }
            BrowserCommand::TabNext { count } => {
                let nav = self.navigable_tab_indices();
                if !nav.is_empty() {
                    let cur = self.current_navigable_pos(&nav);
                    let next = nav[(cur + count.max(1) as usize) % nav.len()];
                    self.mark_tab_switching();
                    self.select_tab(next, window, cx);
                }
            }
            BrowserCommand::TabPrev { count } => {
                let nav = self.navigable_tab_indices();
                if !nav.is_empty() {
                    let len = nav.len();
                    let cur = self.current_navigable_pos(&nav);
                    let step = count.max(1) as usize % len;
                    let prev = nav[(cur + len - step) % len];
                    self.mark_tab_switching();
                    self.select_tab(prev, window, cx);
                }
            }
            BrowserCommand::TabFocus { target } => {
                let real = self.real_tab_indices();
                let len = real.len();
                if len == 0 {
                    return;
                }
                let pos = match target {
                    TabFocusTarget::Index(idx) if idx < 0 => {
                        real[(len as isize + idx).clamp(0, len as isize - 1) as usize]
                    }
                    TabFocusTarget::Index(idx) => {
                        let wanted = idx.saturating_sub(1).max(0) as usize;
                        let numbered = self.real_tab_numbers();
                        let idx_pos = numbered
                            .iter()
                            .find(|&&(_, num)| num == wanted)
                            .and_then(|&(view, _)| real.iter().position(|&i| self.panes[i].view == view))
                            .unwrap_or_else(|| wanted.min(len - 1));
                        real[idx_pos]
                    }
                    TabFocusTarget::FirstUnpinned => {
                        real[real
                            .iter()
                            .position(|&i| !self.panes[i].is_pinned)
                            .unwrap_or(0)]
                    }
                    TabFocusTarget::Last => real[len - 1],
                    TabFocusTarget::Next => {
                        let nav = self.navigable_tab_indices();
                        let cur = self.current_navigable_pos(&nav);
                        if !self.fret.app.borrow().config.tab_wrap() {
                            nav[(cur + 1).min(nav.len() - 1)]
                        } else {
                            nav[(cur + 1) % nav.len()]
                        }
                    }
                    TabFocusTarget::Prev => {
                        let nav = self.navigable_tab_indices();
                        let cur = self.current_navigable_pos(&nav);
                        if !self.fret.app.borrow().config.tab_wrap() {
                            nav[cur.saturating_sub(1)]
                        } else {
                            nav[(cur + nav.len() - 1) % nav.len()]
                        }
                    }
                };
                self.mark_tab_switching();
                self.select_tab(pos, window, cx);
            }
            BrowserCommand::TabMove { target } => {
                let real = self.real_tab_indices();
                let Some(cur_pos) = real.iter().position(|&i| i == self.active) else {
                    return;
                };
                let view = self.panes[self.active].view;
                let len = real.len();
                let to_pos = match target {
                    TabMoveTarget::Relative(delta) => {
                        (cur_pos as isize + delta).clamp(0, len as isize - 1) as usize
                    }
                    TabMoveTarget::Index(idx) => idx.min(len.saturating_sub(1)),
                    TabMoveTarget::Start => 0,
                    TabMoveTarget::End => len.saturating_sub(1),
                };
                let to = real[to_pos];
                let from = cur_pos;
                self.move_tab(view, to, cx);
                let mut fields = BTreeMap::new();
                fields.insert("from".to_owned(), from.to_string());
                fields.insert("to".to_owned(), to_pos.to_string());
                self.emit_lua_event(LuaEvent::TabMoved, fields, window, cx);
            }
            BrowserCommand::TabPin { force } => {
                if let Some(pane) = self.panes.get(self.active)
                    && force.is_none_or(|desired| desired != pane.is_pinned)
                {
                    self.toggle_pinned(window, cx);
                }
            }
            BrowserCommand::TabMute { force } => {
                if let Some(pane) = self.panes.get(self.active)
                    && force.is_none_or(|desired| desired != pane.is_muted)
                {
                    self.toggle_muted(window, cx);
                }
            }
            // A number is the tab's number in the tab bar; other text picks the best match, as the list shows it.
            BrowserCommand::TabSelect { query } => {
                let query = query.unwrap_or_default();
                let data = CompletionData {
                    tabs: self.tabs_by_recent_use(),
                    ..CompletionData::default()
                };
                let number = query.trim().parse::<usize>().ok().or_else(|| {
                    crate::modal::complete_tabs(&query, &data)
                        .first()
                        .and_then(|item| item.value.parse().ok())
                });
                let real = self.real_tab_indices();
                let target = number.and_then(|num| {
                    let wanted = num.checked_sub(1)?;
                    let numbered = self.real_tab_numbers();
                    numbered
                        .iter()
                        .find(|&&(_, slot)| slot == wanted)
                        .and_then(|&(view, _)| self.pane_of(view))
                        .or_else(|| real.get(wanted).copied())
                });
                match target {
                    Some(index) => self.select_tab(index, window, cx),
                    None => {
                        self.push_status_message(MessageLevel::Error, "tab-select", format!("No tab matches '{query}'"))
                    }
                }
            }
            BrowserCommand::TabUndo { window: _, depth } => {
                for _ in 0..depth.max(1) {
                    self.reopen_closed_tab(window, cx);
                }
            }
            BrowserCommand::TabClone { background } => {
                let url = self.active_url();
                let url = if url.is_empty() {
                    super::BLANK_PAGE.to_owned()
                } else {
                    url
                };
                self.open_tabs(vec![Opening::Url(url)], !background, window, cx);
            }
            BrowserCommand::TabDetach => {
                let url = self.active_url();
                if self.panes.len() > 1 {
                    self.close_tab_at(self.active);
                }
                self.open_new_window_with_privacy(vec![Opening::Url(url)], self.is_private, cx);
            }
            BrowserCommand::TabGive { window: target_window } => match target_window {
                None => {
                    if let Some(view) = self.panes.get(self.active).map(|p| p.view) {
                        self.move_tabs_to_new_window(vec![view], window, cx);
                    }
                }
                Some(raw) => match raw.trim().parse::<u64>() {
                    Ok(target_id) => self.give_tab_to_window(self.active, target_id, cx),
                    Err(_) => self.push_status_message(
                        MessageLevel::Error,
                        "tabs",
                        format!("Invalid window id '{raw}'"),
                    ),
                },
            },
            BrowserCommand::TabTake { target } => match target {
                None => self.open_command_overlay(":", "tab-take ", false, false, window, cx),
                Some(raw) => self.take_tab_from_other_window(&raw, cx),
            },
            BrowserCommand::TabOnly => {
                let keep = self.active;
                let targets: Vec<usize> = (0..self.panes.len()).filter(|i| *i != keep).rev().collect();
                for idx in targets {
                    self.remove_tab(idx, window, cx);
                }
            }
            BrowserCommand::TabUnload { index, count } => {
                let real_indices = self.real_tab_indices();
                let start_pos = match index {
                    Some(n) => {
                        let wanted = n.saturating_sub(1);
                        real_indices
                            .iter()
                            .position(|&p| p == wanted)
                            .or_else(|| (wanted < real_indices.len()).then_some(wanted))
                    }
                    None => real_indices.iter().position(|&p| p == self.active),
                };
                let Some(start_pos) = start_pos else {
                    return;
                };
                let target_views: Vec<ViewId> = real_indices
                    .iter()
                    .skip(start_pos)
                    .take(count.max(1) as usize)
                    .map(|&idx| self.panes[idx].view)
                    .collect();
                self.unload_tabs_by_views(&target_views, true, window, cx);
                cx.notify();
            }
            BrowserCommand::Split { url, direction } => self.split_active_pane(url, direction, window, cx),
            BrowserCommand::Vsplit { url } => self.split_active_pane(url, SplitDirection::Horizontal, window, cx),
            BrowserCommand::SplitClose => {
                let Some(active_view) = self.panes.get(self.active).map(|pane| pane.view) else {
                    return;
                };
                let root = self.ensure_split_sync();
                if chrome::leaf_count(&root) <= 1 {
                    return;
                }
                if let Some(next_root) = chrome::close_pane(root, active_view) {
                    let focus_view = chrome::all_views(&next_root).first().copied();
                    self.fret.split_root = Some(next_root.clone());
                    self.is_split = chrome::leaf_count(&next_root) > 1;
                    self.discard_split_clone(active_view);
                    if let Some(target) = focus_view.and_then(|v| self.pane_of(v)) {
                        self.focus_pane(target, window, cx);
                    }
                    self.sync_views(window);
                    cx.notify();
                }
            }
            BrowserCommand::SplitOnly => {
                if let Some(active_view) = self.panes.get(self.active).map(|pane| pane.view) {
                    let removed: Vec<ViewId> = self
                        .fret
                        .split_root
                        .as_ref()
                        .map(chrome::all_views)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|&v| v != active_view)
                        .collect();
                    self.fret.split_root = Some(SplitNode::Leaf(active_view));
                    self.is_split = false;
                    for view in removed {
                        self.discard_split_clone(view);
                    }
                    self.sync_views(window);
                    cx.notify();
                }
            }
            BrowserCommand::SplitFocus { direction } => self.focus_split_direction(direction, window, cx),
            BrowserCommand::SplitMove { direction } => {
                self.focus_split_direction(direction, window, cx);
            }
            BrowserCommand::WorkspaceSwitch { target } => {
                let len = self.fret.workspaces.len();
                if len == 0 {
                    return;
                }
                let current_pos = self
                    .fret
                    .workspaces
                    .iter()
                    .position(|ws| ws.id == self.fret.active_workspace_id)
                    .unwrap_or(0);
                let id = match target.trim().to_ascii_lowercase().as_str() {
                    "next" => Some(self.fret.workspaces[(current_pos + 1) % len].id),
                    "prev" => Some(self.fret.workspaces[(current_pos + len - 1) % len].id),
                    _ => self.resolve_workspace_id(&target),
                };
                if let Some(id) = id {
                    self.fret.active_workspace_id = id;
                    if let Some(pos) = self.fret.workspaces.iter().position(|w| w.id == id) {
                        self.fret.workspace_bar_scroll.scroll_to_item(pos);
                    }
                    if let Some(idx) = self
                        .panes
                        .iter()
                        .position(|pane| pane.workspace_id == id && pane.split_clone_of.is_none())
                    {
                        self.select_tab(idx, window, cx);
                    }
                    cx.notify();
                } else {
                    self.push_status_message(
                        MessageLevel::Warning,
                        "workspaces",
                        format!("Workspace '{target}' not found"),
                    );
                }
            }
            BrowserCommand::WorkspaceNew { name } => match name {
                Some(name) => self.create_workspace_with_name(&name, window, cx),
                None => self.prompt_new_workspace(window, cx),
            },
            BrowserCommand::WorkspaceRename { name } => match name {
                Some(name) => {
                    let ws_id = self.fret.active_workspace_id;
                    if let Some(ws) = self.fret.workspaces.iter_mut().find(|w| w.id == ws_id) {
                        let trimmed = name.trim();
                        ws.name = if trimmed.is_empty() {
                            default_workspace_name(ws.id)
                        } else {
                            trimmed.to_owned()
                        };
                        cx.notify();
                    }
                }
                None => {
                    let ws_id = self.fret.active_workspace_id;
                    self.prompt_workspace_rename(ws_id, window, cx);
                }
            },
            BrowserCommand::TabGroupRename { name } => {
                let Some(group_id) = self.focused_or_active_tab_group_id() else {
                    self.push_status_message(MessageLevel::Warning, "tabs", "Active tab is not in a group");
                    return;
                };
                match name {
                    Some(name) => {
                        let trimmed = name.trim();
                        if !trimmed.is_empty()
                            && let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id)
                        {
                            group.name = trimmed.to_owned();
                            cx.notify();
                        }
                    }
                    None => self.prompt_tab_group_rename(group_id, window, cx),
                }
            }
            BrowserCommand::TabGroupIcon { icon } => {
                let Some(group_id) = self.focused_or_active_tab_group_id() else {
                    self.push_status_message(MessageLevel::Warning, "tabs", "Active tab is not in a group");
                    return;
                };
                match icon {
                    Some(icon) => {
                        if let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id) {
                            let trimmed = icon.trim();
                            group.icon = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                            cx.notify();
                        }
                    }
                    None => self.prompt_tab_group_icon(group_id, window, cx),
                }
            }
            BrowserCommand::TabGroupColor { color } => {
                let Some(group_id) = self.focused_or_active_tab_group_id() else {
                    self.push_status_message(MessageLevel::Warning, "tabs", "Active tab is not in a group");
                    return;
                };
                match color {
                    Some(color) => {
                        let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
                        if let Some(rgba) = parse_accent_color(&color, &theme) {
                            if let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id) {
                                group.accent = rgba;
                                cx.notify();
                            }
                        } else {
                            self.push_status_message(
                                MessageLevel::Error,
                                "tabs",
                                format!("Unknown color '{color}' (use #rrggbb or accent/blue/green/yellow/orange/red)"),
                            );
                        }
                    }
                    None => self.prompt_tab_group_color(group_id, window, cx),
                }
            }
            BrowserCommand::TabGroupToggle => {
                let Some(group_id) = self.focused_or_active_tab_group_id() else {
                    self.push_status_message(MessageLevel::Warning, "tabs", "Active tab is not in a group");
                    return;
                };
                self.set_group_collapsed(group_id, None, cx);
            }
            BrowserCommand::TabGroupUngroup => {
                let Some(group_id) = self.focused_or_active_tab_group_id() else {
                    self.push_status_message(MessageLevel::Warning, "tabs", "Active tab is not in a group");
                    return;
                };
                for pane in &mut self.panes {
                    if pane.group_id == Some(group_id) {
                        pane.group_id = None;
                    }
                }
                self.prune_empty_tab_groups();
                cx.notify();
            }
            BrowserCommand::WorkspaceIcon { icon } => {
                let ws_id = self.fret.active_workspace_id;
                if let Some(ws) = self.fret.workspaces.iter_mut().find(|w| w.id == ws_id) {
                    let trimmed = icon.trim();
                    ws.icon = if trimmed.is_empty() {
                        ws.id.to_string()
                    } else {
                        trimmed.to_owned()
                    };
                    cx.notify();
                }
            }
            BrowserCommand::WorkspaceColor { color } => {
                let ws_id = self.fret.active_workspace_id;
                let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
                if let Some(rgba) = parse_accent_color(&color, &theme) {
                    if let Some(ws) = self.fret.workspaces.iter_mut().find(|w| w.id == ws_id) {
                        ws.accent = rgba;
                        cx.notify();
                    }
                } else {
                    self.push_status_message(
                        MessageLevel::Error,
                        "workspaces",
                        format!("Unknown color '{color}' (use #rrggbb or accent/blue/green/yellow/orange/red)"),
                    );
                }
            }
            BrowserCommand::WorkspaceDelete { target } => {
                if self.fret.workspaces.len() <= 1 {
                    self.push_status_message(
                        MessageLevel::Warning,
                        "workspaces",
                        "Cannot delete the last workspace",
                    );
                    return;
                }
                let delete_id = match target.as_deref() {
                    Some(raw) => self.resolve_workspace_id(raw),
                    None => Some(self.fret.active_workspace_id),
                };
                let Some(delete_id) = delete_id else {
                    self.push_status_message(
                        MessageLevel::Warning,
                        "workspaces",
                        format!("Workspace '{}' not found", target.unwrap_or_default()),
                    );
                    return;
                };
                let Some(del_pos) = self.fret.workspaces.iter().position(|ws| ws.id == delete_id) else {
                    return;
                };
                let removed = self.fret.workspaces.remove(del_pos);
                let fallback_id = self.fret.workspaces[del_pos.saturating_sub(1)].id;
                for pane in &mut self.panes {
                    if pane.workspace_id == delete_id {
                        pane.workspace_id = fallback_id;
                    }
                }
                if self.fret.active_workspace_id == delete_id {
                    self.fret.active_workspace_id = fallback_id;
                    if let Some(pos) = self.fret.workspaces.iter().position(|w| w.id == fallback_id) {
                        self.fret.workspace_bar_scroll.scroll_to_item(pos);
                    }
                    if let Some(idx) = self
                        .panes
                        .iter()
                        .position(|pane| pane.workspace_id == fallback_id && pane.split_clone_of.is_none())
                    {
                        self.select_tab(idx, window, cx);
                    }
                }
                self.push_status_message(
                    MessageLevel::Info,
                    "workspaces",
                    format!("Deleted workspace '{}'", removed.name),
                );
                cx.notify();
            }
            BrowserCommand::ToggleCompact => {
                self.toggle_tab_bar_visibility(window, cx);
            }
            BrowserCommand::ToggleSidebarCollapsed => {
                let next = !self.fret.sidebar_collapsed;
                self.set_sidebar_collapsed(next, window, cx);
            }
            BrowserCommand::FocusTabBar => self.focus_tab_bar(window, cx),
            BrowserCommand::WindowNew { url, private } => {
                let openings = url
                    .map(|raw| {
                        let resolved = resolve_open_url(&self.fret.app.borrow().config, &raw);
                        vec![Opening::Url(resolved)]
                    })
                    .unwrap_or_default();
                self.open_new_window_with_privacy(openings, private, cx);
            }
            BrowserCommand::WindowClose => self.close_window(window, cx),
            BrowserCommand::Quit { save, force } => {
                if save {
                    self.auto_save_session_if_enabled(true);
                }
                if force {
                    cx.quit();
                } else {
                    self.quit(window, cx);
                }
            }
            BrowserCommand::SaveAndQuit => {
                self.auto_save_session_if_enabled(true);
                self.quit(window, cx);
            }
            BrowserCommand::ModeEnter { mode, line } => match mode {
                Mode::Command => self.open_command_overlay(":", "", false, false, window, cx),
                Mode::Caret => self.enter_caret_now(line, window, cx),
                Mode::Hint => self.start_hints_now(HintGroup::All, HintTarget::Normal, false, None, window, cx),
                other => {
                    let from = self.fret.modal.mode();
                    let _ = self.fret.modal.enter_mode(other);
                    self.handle_mode_transition(from, other, window, cx);
                }
            },
            BrowserCommand::ModeLeave => {
                let from = self.fret.modal.mode();
                let _ = self.fret.modal.leave_mode();
                let to = self.fret.modal.mode();
                self.handle_mode_transition(from, to, window, cx);
            }
            BrowserCommand::Hint { group, target, rapid } => {
                self.start_hints_now(group, target, rapid, None, window, cx);
            }
            BrowserCommand::HintFollowNextPrev { next } => self.follow_paging_link(next, window, cx),
            BrowserCommand::FocusInput { count } => self.focus_nth_input(count, window, cx),
            BrowserCommand::CaretAction(caret_cmd) => self.handle_caret_command(caret_cmd, window, cx),
            BrowserCommand::Search { pattern, backward } => self.run_search(&pattern, backward),
            BrowserCommand::SearchNext { count } => {
                let url = self.active_url();
                let query = {
                    let app = self.fret.app.borrow();
                    self.fret.modal.search().next(&app.config, &url).map(|q| q.pattern)
                };
                if let Some(pattern) = query {
                    if !self.fret.search_highlighted {
                        self.fret.search_highlighted = true;
                        self.fret.search_match_index = Some(0);
                        self.with_active_view(|hub, view| hub.find_in_page(view, &pattern));
                        for _ in 1..count.max(1) {
                            self.with_active_view(crate::hub::Hub::find_in_page_next_match);
                        }
                    } else {
                        for _ in 0..count.max(1) {
                            self.with_active_view(crate::hub::Hub::find_in_page_next_match);
                        }
                    }
                }
            }
            BrowserCommand::SearchPrev { count } => {
                let url = self.active_url();
                let query = {
                    let app = self.fret.app.borrow();
                    self.fret.modal.search().prev(&app.config, &url).map(|q| q.pattern)
                };
                if let Some(pattern) = query {
                    if !self.fret.search_highlighted {
                        self.fret.search_highlighted = true;
                        self.fret.search_match_index = Some(0);
                        self.with_active_view(|hub, view| hub.find_in_page(view, &pattern));
                    }
                    for _ in 0..count.max(1) {
                        self.with_active_view(crate::hub::Hub::find_in_page_previous_match);
                    }
                }
            }
            BrowserCommand::SetMark { register } => {
                self.set_mark_with_tree(register, cx);
            }
            BrowserCommand::JumpMark { register } => {
                self.jump_mark_with_tree(register, window, cx);
            }
            BrowserCommand::MacroRecord { register } => match register {
                Some(reg) => {
                    if let Err(error) = self.fret.modal.macros_mut().start_recording(reg) {
                        self.push_status_message(MessageLevel::Warning, "macro", error.to_string());
                    } else {
                        self.push_status_message(MessageLevel::Info, "macro", format!("Recording macro @{reg}"));
                    }
                }
                None => {
                    if let Some((reg, _)) = self.fret.modal.macros_mut().stop_recording() {
                        self.push_status_message(MessageLevel::Info, "macro", format!("Stopped macro @{reg}"));
                    } else {
                        let _ = self.fret.modal.enter_mode(Mode::RecordMacro);
                    }
                }
            },
            BrowserCommand::MacroRun { register, count } => {
                for _ in 0..count.max(1) {
                    self.handle_modal_outcome(ModalOutcome::MacroRun(register), "", window, cx);
                }
            }
            BrowserCommand::BookmarkAdd { url, title } => {
                if url.is_none() && title.is_none() {
                    let active_url = self.active_url();
                    let active_title = self.active_title();
                    let prefill = if active_title.trim().is_empty() {
                        format!("bookmark-add {active_url} ")
                    } else {
                        format!("bookmark-add {active_url} {active_title}")
                    };
                    self.open_command_overlay(":", &prefill, false, false, window, cx);
                } else {
                    let url = url.unwrap_or_else(|| self.active_url());
                    let title = title.unwrap_or_else(|| self.active_title());
                    let res = self.fret.app.borrow_mut().plain_bookmarks.add(&url, &title);
                    self.add_bookmark_direct(&url, &title);
                    match res {
                        Ok(()) => {
                            let label = if title.trim().is_empty() { url } else { title };
                            self.push_status_message(MessageLevel::Info, "bookmarks", format!("Bookmarked {label}"));
                        }
                        Err(error) => self.push_status_message(MessageLevel::Error, "bookmarks", error.to_string()),
                    }
                }
            }
            BrowserCommand::BookmarkDel { url, all } => {
                let target_url = url.unwrap_or_else(|| self.active_url());
                let res = {
                    let mut app = self.fret.app.borrow_mut();
                    if all {
                        app.plain_bookmarks.replace(Vec::new())
                    } else {
                        app.plain_bookmarks.delete(&target_url).map(|_| ())
                    }
                };
                if !all {
                    self.remove_bookmark_direct(&target_url);
                }
                if let Err(error) = res {
                    self.push_status_message(MessageLevel::Error, "bookmarks", error.to_string());
                }
            }
            BrowserCommand::BookmarkLoad { url, target } => {
                let resolved = {
                    let app = self.fret.app.borrow();
                    app.plain_bookmarks
                        .find_by_name_or_url(&url)
                        .map(str::to_owned)
                        .unwrap_or_else(|| resolve_open_url(&app.config, &url))
                };
                self.open_url_with_target(&resolved, target, window, cx);
            }
            BrowserCommand::Yank { target, primary } => {
                let text = match target {
                    YankTarget::Url => self.strip_yank_url(&self.active_url()),
                    YankTarget::PrettyUrl => self.active_url(),
                    YankTarget::Title => self.active_title(),
                    YankTarget::Domain => chrome::extract_host(&self.active_url()).to_owned(),
                    YankTarget::Markdown => {
                        format!("[{}]({})", self.active_title(), self.strip_yank_url(&self.active_url()))
                    }
                    YankTarget::Selection => self
                        .panes
                        .get(self.active)
                        .and_then(|pane| self.hub.request_selected_text(pane.view).ok())
                        .unwrap_or_default(),
                    YankTarget::Inline(text) => text,
                };
                if primary {
                    cx.write_to_primary(ClipboardItem::new_string(text.clone()));
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }
                self.push_status_message(MessageLevel::Info, "yank", format!("Yanked {text}"));
            }
            BrowserCommand::PasteOpen { target, primary } => {
                let item = if primary {
                    cx.read_from_primary()
                } else {
                    cx.read_from_clipboard()
                };
                if let Some(text) = item.and_then(|item| item.text()) {
                    let resolved = {
                        let app = self.fret.app.borrow();
                        resolve_open_url(&app.config, &text)
                    };
                    self.open_url_with_target(&resolved, target, window, cx);
                }
            }
            BrowserCommand::SessionSave { name, force } => {
                let session_name =
                    name.unwrap_or_else(|| self.fret.app.borrow().config.session_default_name().to_owned());
                let session = self.capture_session(&session_name);
                let save_res = self
                    .fret
                    .app
                    .borrow()
                    .sessions
                    .save_with_options(&session_name, &session, force);
                match save_res {
                    Ok(SessionSaveOutcome::Saved(path)) => {
                        self.push_status_message(
                            MessageLevel::Info,
                            "session",
                            format!("Saved session '{session_name}' to {}", path.display()),
                        );
                    }
                    Ok(SessionSaveOutcome::SkippedEmptyOverwrite) => {
                        self.push_status_message(
                            MessageLevel::Warning,
                            "session",
                            "Skipped overwriting non-empty session",
                        );
                    }
                    Err(error) => self.push_status_message(MessageLevel::Error, "session", error.to_string()),
                }
            }
            BrowserCommand::SessionLoad { name, replace } => {
                let loaded = self.fret.app.borrow().sessions.load(&name);
                match loaded {
                    Ok(session) => {
                        let urls: Vec<Opening> = session
                            .windows
                            .into_iter()
                            .flat_map(|win| win.tabs.into_iter())
                            .map(|tab| Opening::Url(tab.url))
                            .collect();
                        if !urls.is_empty() {
                            if replace {
                                let old_count = self.panes.len();
                                self.open_tabs(urls, true, window, cx);
                                for idx in (0..old_count).rev() {
                                    self.remove_tab(idx, window, cx);
                                }
                            } else {
                                self.open_tabs(urls, true, window, cx);
                            }
                        }
                    }
                    Err(error) => self.push_status_message(MessageLevel::Error, "session", error.to_string()),
                }
            }
            BrowserCommand::SessionDelete { name } => {
                let delete_res = self.fret.app.borrow().sessions.delete(&name);
                match delete_res {
                    Ok(true) => {
                        self.push_status_message(MessageLevel::Info, "session", format!("Deleted session '{name}'"))
                    }
                    Ok(false) => self.push_status_message(
                        MessageLevel::Warning,
                        "session",
                        format!("Session '{name}' not found"),
                    ),
                    Err(error) => self.push_status_message(MessageLevel::Error, "session", error.to_string()),
                }
            }
            BrowserCommand::DownloadOpen { .. } => {
                self.open_url_with_target("about:downloads", OpenTarget::Tab, window, cx);
            }
            BrowserCommand::DownloadCancel { index, all } => {
                if all {
                    self.cancel_all_downloads();
                } else if let Some(idx) = index {
                    if let Some(id) = self.download_ids().get(idx).copied() {
                        self.hub.cancel_download(id);
                    }
                } else if let Some(id) = self.download_ids().last().copied() {
                    self.hub.cancel_download(id);
                }
            }
            BrowserCommand::DownloadClear => self.clear_inactive_downloads(),
            BrowserCommand::History { target } => {
                self.open_url_with_target("about:history", target, window, cx);
            }
            BrowserCommand::Bookmarks { target } => {
                self.open_builtin_page(BuiltinView::Bookmarks, None, target, window, cx);
            }
            BrowserCommand::Downloads { target } => {
                self.open_builtin_page(BuiltinView::Downloads, None, target, window, cx);
            }
            BrowserCommand::Settings { target } => {
                self.open_builtin_page(BuiltinView::Settings, None, target, window, cx)
            }
            BrowserCommand::Messages { target } => {
                self.open_builtin_page(BuiltinView::Messages, None, target, window, cx)
            }
            BrowserCommand::Version { target } => {
                self.open_builtin_page(BuiltinView::Version, None, target, window, cx)
            }
            BrowserCommand::ClearMessages => {
                self.fret.app.borrow_mut().messages.clear();
                self.fret.status_message = None;
            }
            BrowserCommand::Map { mode } => {
                let filter = mode.map(|mode| mode.as_str().to_owned());
                self.open_builtin_page(BuiltinView::KeyMap, filter, OpenTarget::Current, window, cx);
            }
            BrowserCommand::Help { topic, target } => {
                self.open_builtin_page(BuiltinView::Help, topic, target, window, cx);
            }
            BrowserCommand::Plugins => {
                self.open_builtin_page(BuiltinView::Plugins, None, OpenTarget::Current, window, cx);
            }
            BrowserCommand::PackAdd { spec } => {
                let data_dir = self.fret.app.borrow().config.paths().data_dir.clone();
                let res = lua_rt::git_install_plugin(&spec, &data_dir.join("plugins"), None);
                match res {
                    Ok(commit) => {
                        self.push_status_message(MessageLevel::Info, "pack", format!("Installed plugin at {commit}"));
                    }
                    Err(error) => self.push_status_message(MessageLevel::Error, "pack", error.to_string()),
                }
            }
            BrowserCommand::PackUpdate { name } => {
                let dir = self.fret.app.borrow().config.paths().data_dir.join("plugins");
                let targets: Vec<PathBuf> = match name {
                    Some(name) => vec![dir.join(name)],
                    None => fs::read_dir(&dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|path| path.is_dir())
                        .collect(),
                };
                for target in targets {
                    if let Err(error) = lua_rt::git_update_plugin(&target, None) {
                        self.push_status_message(MessageLevel::Warning, "pack", error.to_string());
                    }
                }
            }
            BrowserCommand::PackRemove { name } => {
                let path = self
                    .fret
                    .app
                    .borrow()
                    .config
                    .paths()
                    .data_dir
                    .join("plugins")
                    .join(&name);
                match fs::remove_dir_all(&path) {
                    Ok(()) => self.push_status_message(MessageLevel::Info, "pack", format!("Removed plugin '{name}'")),
                    Err(error) => self.push_status_message(MessageLevel::Error, "pack", error.to_string()),
                }
            }
            BrowserCommand::Set { option, value, pattern } => {
                let Some(option) = option else {
                    self.open_builtin_page(BuiltinView::Settings, None, OpenTarget::Current, window, cx);
                    return;
                };
                let Some(value) = value else {
                    let current = self
                        .fret
                        .app
                        .borrow()
                        .config
                        .get(&option)
                        .map(|v| v.to_display_string())
                        .unwrap_or_else(|| "<unset>".to_owned());
                    self.push_status_message(MessageLevel::Info, "config", format!("{option} = {current}"));
                    return;
                };
                let result = {
                    let mut app = self.fret.app.borrow_mut();
                    let res = app.config.set_from_str(&option, &value, pattern.as_deref());
                    if res.is_ok() {
                        let _ = app.config.save_autoconfig();
                        app.sync_lua_settings();
                    }
                    res
                };
                match result {
                    Ok(val) => self.after_setting_changed(&option, &val, window, cx),
                    Err(error) => self.push_status_message(MessageLevel::Error, "config", error.to_string()),
                }
            }
            BrowserCommand::ConfigCycle {
                option,
                values,
                pattern,
            } => {
                let refs: Vec<&str> = values.iter().map(String::as_str).collect();
                let result = {
                    let mut app = self.fret.app.borrow_mut();
                    let res = app.config.cycle_setting_strs(&option, &refs, pattern.as_deref());
                    if res.is_ok() {
                        let _ = app.config.save_autoconfig();
                        app.sync_lua_settings();
                    }
                    res
                };
                match result {
                    Ok(val) => {
                        self.push_status_message(
                            MessageLevel::Info,
                            "config",
                            format!("{option} = {}", val.to_display_string()),
                        );
                        self.after_setting_changed(&option, &val, window, cx);
                    }
                    Err(error) => self.push_status_message(MessageLevel::Error, "config", error.to_string()),
                }
            }
            BrowserCommand::ConfigUnset { option, pattern } => {
                let result = {
                    let mut app = self.fret.app.borrow_mut();
                    let res = app.config.unset_setting(&option, pattern.as_deref());
                    if res.is_ok() {
                        let _ = app.config.save_autoconfig();
                        app.sync_lua_settings();
                    }
                    res
                };
                match result {
                    Ok(()) => {
                        self.sync_engine_settings();
                        self.push_status_message(MessageLevel::Info, "config", format!("Unset {option}"));
                    }
                    Err(error) => self.push_status_message(MessageLevel::Error, "config", error.to_string()),
                }
            }
            BrowserCommand::ConfigDictAdd {
                option,
                key,
                value,
                pattern,
            } => {
                let res = {
                    let mut app = self.fret.app.borrow_mut();
                    let r = app.config.dict_add(&option, &key, &value, pattern.as_deref());
                    if r.is_ok() {
                        let _ = app.config.save_autoconfig();
                        app.sync_lua_settings();
                    }
                    r
                };
                if let Err(error) = res {
                    self.push_status_message(MessageLevel::Error, "config", error.to_string());
                } else {
                    self.sync_engine_settings();
                }
            }
            BrowserCommand::ConfigDictRemove { option, key, pattern } => {
                let res = {
                    let mut app = self.fret.app.borrow_mut();
                    let r = app.config.dict_remove(&option, &key, pattern.as_deref());
                    if r.is_ok() {
                        let _ = app.config.save_autoconfig();
                        app.sync_lua_settings();
                    }
                    r
                };
                if let Err(error) = res {
                    self.push_status_message(MessageLevel::Error, "config", error.to_string());
                } else {
                    self.sync_engine_settings();
                }
            }
            BrowserCommand::ConfigListAdd { option, value, pattern } => {
                let res = {
                    let mut app = self.fret.app.borrow_mut();
                    let r = app.config.list_add(&option, &value, pattern.as_deref());
                    if r.is_ok() {
                        let _ = app.config.save_autoconfig();
                        app.sync_lua_settings();
                    }
                    r
                };
                if let Err(error) = res {
                    self.push_status_message(MessageLevel::Error, "config", error.to_string());
                } else {
                    self.sync_engine_settings();
                }
            }
            BrowserCommand::ConfigListRemove { option, value, pattern } => {
                let res = {
                    let mut app = self.fret.app.borrow_mut();
                    let r = app.config.list_remove(&option, &value, pattern.as_deref());
                    if r.is_ok() {
                        let _ = app.config.save_autoconfig();
                        app.sync_lua_settings();
                    }
                    r
                };
                if let Err(error) = res {
                    self.push_status_message(MessageLevel::Error, "config", error.to_string());
                } else {
                    self.sync_engine_settings();
                }
            }
            BrowserCommand::ConfigWriteToml { path, force } => {
                let _ = force;
                let res = {
                    let app = self.fret.app.borrow();
                    match path {
                        Some(path) => {
                            let target = PathBuf::from(&path);
                            app.config.write_config_toml_to(&target).map(|()| target)
                        }
                        None => app.config.write_config_toml(),
                    }
                };
                match res {
                    Ok(written) => {
                        self.push_status_message(MessageLevel::Info, "config", format!("Wrote {}", written.display()));
                    }
                    Err(error) => self.push_status_message(MessageLevel::Error, "config", error.to_string()),
                }
            }
            BrowserCommand::ConfigSource { path } => {
                if let Some(path) = path {
                    let target = PathBuf::from(path);
                    let actions = self
                        .fret
                        .app
                        .borrow_mut()
                        .lua
                        .load_config_lua(&target)
                        .unwrap_or_default();
                    self.apply_lua_actions(actions, window, cx);
                } else {
                    self.reload_configuration(true, window, cx);
                }
            }
            BrowserCommand::Bind {
                keys,
                command,
                mode,
                pattern,
                desc,
            } => {
                if let Err(error) =
                    self.fret
                        .modal
                        .keymap_mut()
                        .bind(mode, &keys, &command, desc, pattern, BindingOrigin::Config)
                {
                    self.push_status_message(MessageLevel::Error, "bind", error.to_string());
                } else {
                    let mut app = self.fret.app.borrow_mut();
                    app.config.bind(mode, keys, command);
                    let _ = app.config.save_autoconfig();
                }
            }
            BrowserCommand::Unbind { keys, mode, pattern } => {
                let _ = self.fret.modal.keymap_mut().unbind(mode, &keys, pattern.as_deref());
                let mut app = self.fret.app.borrow_mut();
                app.config.unbind(mode, keys);
                let _ = app.config.save_autoconfig();
            }
            BrowserCommand::Theme { name } => match name {
                Some(name) => {
                    let value = SettingValue::String(name.clone());
                    let res = {
                        let mut app = self.fret.app.borrow_mut();
                        let r = app.config.set("ui.theme", value.clone(), None);
                        if r.is_ok() {
                            let _ = app.config.save_autoconfig();
                            app.sync_lua_settings();
                        }
                        r
                    };
                    match res {
                        Ok(()) => {
                            self.after_setting_changed("ui.theme", &value, window, cx);
                            self.push_status_message(MessageLevel::Info, "theme", format!("Theme set to '{name}'"));
                        }
                        Err(error) => self.push_status_message(MessageLevel::Error, "theme", error.to_string()),
                    }
                }
                None => {
                    self.open_command_overlay(":", "theme ", false, false, window, cx);
                }
            },
            BrowserCommand::AdblockToggle { pattern } => {
                self.toggle_bool_setting("content.blocking.enabled", pattern.as_deref(), window, cx)
            }
            // Updates both the cached filter lists (used immediately on startup) and uBlock Origin.
            BrowserCommand::AdblockUpdate => {
                let (file, cache_dir, urls) = {
                    let app = self.fret.app.borrow();
                    let data_dir = &app.config.paths().data_dir;
                    (
                        super::extensions::ublock_origin_file(data_dir),
                        super::extensions::filter_list_cache_dir(data_dir),
                        super::extensions::filter_list_urls(&app.config),
                    )
                };
                let download = super::extensions::download_ublock_origin(file);
                let lists = super::extensions::download_filter_lists(cache_dir, urls);
                self.push_status_message(MessageLevel::Info, "adblock", "Updating filter lists and uBlock Origin");
                cx.spawn(async move |_, cx| {
                    let (done, updated) = cx
                        .background_spawn(async move { (download.join().unwrap_or(false), lists.join().unwrap_or(0)) })
                        .await;
                    let text = if done || updated > 0 {
                        "Adblock lists and uBlock Origin are updated; they load at the next start of the browser"
                    } else {
                        "uBlock Origin and filter lists could not be downloaded"
                    };
                    Shell::tell_all(cx, text);
                })
                .detach();
            }
            BrowserCommand::DarkmodeToggle { pattern } => {
                self.toggle_bool_setting("colors.webpage.darkmode.enabled", pattern.as_deref(), window, cx);
            }
            BrowserCommand::Zoom { level } => {
                let _ = level;
                self.with_active_view(crate::hub::Hub::reset_zoom);
            }
            BrowserCommand::ZoomIn { count } => {
                for _ in 0..count.max(1) {
                    self.with_active_view(crate::hub::Hub::zoom_in);
                }
            }
            BrowserCommand::ZoomOut { count } => {
                for _ in 0..count.max(1) {
                    self.with_active_view(crate::hub::Hub::zoom_out);
                }
            }
            BrowserCommand::ResetZoom => self.with_active_view(crate::hub::Hub::reset_zoom),
            BrowserCommand::Fullscreen { force } => match force {
                Some(want) => self.set_fullscreen(want, window, cx),
                None => self.toggle_fullscreen(window, cx),
            },
            BrowserCommand::Devtools => self.toggle_inspector(window, cx),
            BrowserCommand::ViewSource { target } => {
                let _ = target;
                self.with_active_view(crate::hub::Hub::get_source);
            }
            BrowserCommand::Screenshot { path } => {
                let full_page = path.as_deref() == Some("--full");
                self.with_active_view(|hub, view| hub.take_and_save_screenshot(view, full_page));
            }
            BrowserCommand::OpenEditor => {
                self.push_status_message(MessageLevel::Info, "editor", "External editor launch not yet wired");
            }
            BrowserCommand::Spawn { args, detached: _ } => {
                if let Some((program, rest)) = args.split_first()
                    && let Err(error) = ProcessCommand::new(program).args(rest).spawn()
                {
                    self.push_status_message(MessageLevel::Error, "spawn", format!("{program}: {error}"));
                }
            }
            BrowserCommand::CallMute => {
                self.toggle_muted(window, cx);
            }
            BrowserCommand::PipToggle => {
                let active_view = self.panes.get(self.active).map(|p| p.view);
                let active_busy = self
                    .panes
                    .get(self.active)
                    .is_some_and(|p| p.is_picture_in_picture || p.is_playing_audio);
                let target = if active_busy {
                    active_view
                } else {
                    self.panes
                        .iter()
                        .find(|p| p.is_picture_in_picture)
                        .map(|p| p.view)
                        .or(active_view)
                };
                if let Some(view) = target
                    && !self.hub.toggle_picture_in_picture(view)
                {
                    self.push_status_message(
                        MessageLevel::Warning,
                        "pip",
                        "gP requires a rebuilt ladybird-hub (use right-click -> Picture in Picture for now)",
                    );
                }
            }
            BrowserCommand::Lua { code } => {
                let res = self.fret.app.borrow_mut().lua.eval_chunk("command", &code);
                match res {
                    Ok(actions) => self.apply_lua_actions(actions, window, cx),
                    Err(error) => self.push_status_message(MessageLevel::Error, "lua", error.to_string()),
                }
            }
            BrowserCommand::LuaCall { name, args } => {
                let res = if let Ok(id) = name.parse::<u64>() {
                    self.fret.app.borrow_mut().lua.invoke_lua_call(id)
                } else {
                    self.fret.app.borrow_mut().lua.invoke_command(&name, &args.join(" "))
                };
                match res {
                    Ok(actions) => self.apply_lua_actions(actions, window, cx),
                    Err(error) => self.push_status_message(MessageLevel::Error, "lua", error.to_string()),
                }
            }
            BrowserCommand::CustomLua { name, args } => {
                let res = self.fret.app.borrow_mut().lua.invoke_command(&name, &args.join(" "));
                match res {
                    Ok(actions) => self.apply_lua_actions(actions, window, cx),
                    Err(error) => self.push_status_message(MessageLevel::Error, "lua", error.to_string()),
                }
            }
            BrowserCommand::Print { text } | BrowserCommand::MessageInfo { text } => {
                self.push_status_message(MessageLevel::Info, "command", text);
            }
            BrowserCommand::CmdSetText { text, append_space } => {
                let initial = if append_space && !text.ends_with(' ') {
                    format!("{text} ")
                } else {
                    text
                };
                self.open_command_overlay_with_text(&initial, window, cx);
            }
            BrowserCommand::CompletionFocus { next, mark } => {
                self.move_command_completion(next, mark, cx);
            }
        }
    }

    fn toggle_bool_setting(&mut self, name: &str, pattern: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if pattern.is_some_and(|pat| pat.trim_start_matches("*.").is_empty()) {
            self.push_status_message(MessageLevel::Error, "config", "This page has no site to set it for");
            return;
        }
        let url = self.active_url();
        let next = {
            let mut app = self.fret.app.borrow_mut();
            // A pattern flips its own override when present; for a new wildcard domain override it flips the global
            // default so a narrower per-site override stays intact and keeps taking precedence.
            let current = match pattern {
                Some(pat) => app
                    .config
                    .per_domain_overrides()
                    .get(pat)
                    .and_then(|values| values.get(name))
                    .and_then(SettingValue::as_bool)
                    .unwrap_or_else(|| {
                        if pat.starts_with("*.") {
                            app.config.get_bool(name)
                        } else {
                            app.config.get_bool_for_url(name, &url)
                        }
                    }),
                None => app.config.get_bool(name),
            };
            let next_val = SettingValue::Bool(!current);
            let res = match pattern {
                Some(pat) => app.config.set_for_pattern(name, next_val.clone(), pat),
                None => app.config.set(name, next_val.clone(), None),
            };
            if res.is_ok() {
                let _ = app.config.save_autoconfig();
                app.sync_lua_settings();
            }
            res.map(|()| next_val)
        };
        match next {
            Ok(val) => {
                self.push_status_message(
                    MessageLevel::Info,
                    "config",
                    format!("{name} = {}", val.to_display_string()),
                );
                self.after_setting_changed(name, &val, window, cx);
            }
            Err(error) => self.push_status_message(MessageLevel::Error, "config", error.to_string()),
        }
    }

    fn after_setting_changed(&mut self, name: &str, value: &SettingValue, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_engine_settings();
        let mut fields = BTreeMap::new();
        fields.insert("name".to_owned(), name.to_owned());
        fields.insert("value".to_owned(), value.to_display_string());
        self.emit_lua_event(LuaEvent::SettingChanged, fields, window, cx);
        if name == "tabs.collapsed"
            && let Some(collapsed) = value.as_bool()
        {
            self.set_sidebar_collapsed(collapsed, window, cx);
        }
        if name.starts_with("ui.theme") || name.starts_with("ui.auto_theme") || name.starts_with("colors.") {
            self.emit_lua_event(LuaEvent::ThemeChanged, BTreeMap::new(), window, cx);
            self.refresh_builtin_pages();
        }
    }

    fn split_active_pane(
        &mut self,
        url: Option<String>,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active_view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let is_clone = url.is_none();
        let opening = match url {
            Some(raw) => Opening::Url(resolve_open_url(&self.fret.app.borrow().config, &raw)),
            None => {
                let current = self.active_url();
                Opening::Url(if current.is_empty() {
                    super::BLANK_PAGE.to_owned()
                } else {
                    current
                })
            }
        };
        let Ok(new_index) = self.create_tab(opening, self.active + 1, window, cx) else {
            return;
        };
        if is_clone {
            self.panes[new_index].split_clone_of = Some(active_view);
        }
        let new_view = self.panes[new_index].view;
        let root = self.ensure_split_sync();
        let next_root = chrome::split_pane(root, active_view, new_view, direction);
        self.fret.split_root = Some(next_root);
        self.tabs.split = [active_view, new_view];
        self.is_split = true;
        self.focus_pane(new_index, window, cx);
    }

    fn focus_split_direction(&mut self, direction: FocusDirection, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.ensure_split_sync();
        let views = chrome::all_views(&root);
        if views.len() <= 1 {
            return;
        }
        let Some(active_view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let layout: Vec<(ViewId, LayoutRect)> = views
            .iter()
            .filter_map(|v| Some((*v, *self.fret.pane_rects.get(v)?)))
            .collect();
        let target_view = match direction {
            FocusDirection::Next => views
                .iter()
                .position(|v| *v == active_view)
                .map(|i| views[(i + 1) % views.len()]),
            FocusDirection::Prev => views
                .iter()
                .position(|v| *v == active_view)
                .map(|i| views[(i + views.len() - 1) % views.len()]),
            FocusDirection::Left => chrome::focus_direction(&layout, active_view, chrome::FocusDir::Left),
            FocusDirection::Right => chrome::focus_direction(&layout, active_view, chrome::FocusDir::Right),
            FocusDirection::Up => chrome::focus_direction(&layout, active_view, chrome::FocusDir::Up),
            FocusDirection::Down => chrome::focus_direction(&layout, active_view, chrome::FocusDir::Down),
        };
        if let Some(target_idx) = target_view.and_then(|v| self.pane_of(v)) {
            self.focus_pane(target_idx, window, cx);
        }
    }

    fn follow_paging_link(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let Some(tree) = self.fresh_accessibility_tree(view, PendingA11y::PagingLink { next }) else {
            return;
        };
        let regexes = {
            let app = self.fret.app.borrow();
            let key = if next {
                "hints.next_regexes"
            } else {
                "hints.prev_regexes"
            };
            app.config.get_string_list(key).to_vec()
        };
        if let Some(url) = find_paging_link(&tree, &regexes) {
            self.open_url_with_target(&url, OpenTarget::Current, window, cx);
        } else {
            self.push_status_message(
                MessageLevel::Info,
                "hints",
                if next {
                    "No next link found"
                } else {
                    "No previous link found"
                },
            );
        }
    }

    fn focus_nth_input(&mut self, count: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let Some(tree) = self.fresh_accessibility_tree(view, PendingA11y::FocusInput { count }) else {
            return;
        };
        let viewport = self.active_viewport_css();
        if let Some(node_id) = nth_editable_input(&tree, count.max(1) as usize, viewport) {
            self.hub
                .perform_accessibility_action(view, node_id, "focus", AccessibilityActionValue::Empty);
            let _ = self.fret.modal.enter_mode(Mode::Insert);
            self.sync_views(window);
            cx.notify();
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn apply_lua_actions(&mut self, actions: Vec<LuaAction>, window: &mut Window, cx: &mut Context<Self>) {
        for action in actions {
            match action {
                LuaAction::SetSetting { name, value, pattern } => {
                    let res = {
                        let mut app = self.fret.app.borrow_mut();
                        let r = match pattern.as_deref() {
                            Some(pat) => app.config.set_for_pattern(&name, value.clone(), pat),
                            None => app.config.set(&name, value.clone(), None),
                        };
                        if r.is_ok() {
                            app.lua.set_cached_setting(name.clone(), value.clone());
                        }
                        r
                    };
                    if let Err(error) = res {
                        self.push_status_message(MessageLevel::Warning, "lua", format!("{name}: {error}"));
                    } else {
                        self.after_setting_changed(&name, &value, window, cx);
                    }
                }
                LuaAction::DefineTheme { name, spec } => {
                    self.fret.app.borrow_mut().config.define_theme(name, spec);
                    cx.notify();
                }
                LuaAction::BindKey {
                    mode,
                    keys,
                    command,
                    desc,
                    pattern,
                } => {
                    let _ = self.fret.modal.keymap_mut().bind(
                        mode,
                        &keys,
                        &command,
                        desc.clone(),
                        pattern.clone(),
                        BindingOrigin::Lua,
                    );
                    self.fret
                        .app
                        .borrow_mut()
                        .lua_bindings
                        .push((mode, keys, command, desc, pattern));
                }
                LuaAction::UnbindKey { mode, keys } => {
                    let _ = self.fret.modal.keymap_mut().unbind(mode, &keys, None);
                    self.fret
                        .app
                        .borrow_mut()
                        .lua_bindings
                        .retain(|(m, k, _, _, _)| !(*m == mode && k == &keys));
                }
                LuaAction::RegisterCommand { name, desc } => {
                    self.fret
                        .modal
                        .commands_mut()
                        .register_lua_command(name.clone(), desc.clone());
                    let mut app = self.fret.app.borrow_mut();
                    app.lua_commands.retain(|(existing, _)| existing != &name);
                    app.lua_commands.push((name, desc));
                }
                LuaAction::RunCommand(command) => self.run_command_line(&command, window, cx),
                LuaAction::OpenUrl { url, target } => {
                    let resolved = {
                        let app = self.fret.app.borrow();
                        resolve_open_url(&app.config, &url)
                    };
                    self.open_url_with_target(&resolved, target, window, cx);
                }
                LuaAction::EnterMode { mode, .. } => {
                    let from = self.fret.modal.mode();
                    let _ = self.fret.modal.enter_mode(mode);
                    self.handle_mode_transition(from, mode, window, cx);
                }
                LuaAction::SelectTab(index) => self.select_tab(index, window, cx),
                LuaAction::CloseTab(index) => self.close_tab_at(index),
                LuaAction::MoveTab { from, to } => {
                    if let Some(view) = self.panes.get(from).map(|pane| pane.view) {
                        self.move_tab(view, to, cx);
                    }
                }
                LuaAction::Notify { text, level } => self.push_status_message(level, "lua", text),
                LuaAction::AnswerFileselect { .. } => {
                    self.push_status_message(
                        MessageLevel::Warning,
                        "lua",
                        "fret.answer_fileselect is not yet implemented",
                    );
                }
                LuaAction::UiSelect { id, prompt, items } => {
                    self.fret.select_overlay = Some(SelectOverlay {
                        id,
                        prompt,
                        items: items.into_iter().map(|label| (label, String::new())).collect(),
                    });
                    self.sync_views(window);
                    cx.notify();
                }
                LuaAction::UiInput {
                    id,
                    prompt,
                    default,
                    secret,
                } => {
                    let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
                    let field = cx.new(|cx| {
                        let mut f = TextField::new(default.clone(), cx);
                        f.is_masked = secret;
                        f.placeholder = "";
                        f.set_theme_colors(&theme);
                        f
                    });
                    let focus = field.read(cx).focus.clone();
                    self.fret.input_overlay = Some(InputOverlay {
                        id,
                        prompt,
                        text: default,
                        secret,
                    });
                    self.fret.input_field = Some(field);
                    window.focus(&focus, cx);
                    self.sync_views(window);
                    cx.notify();
                }
                LuaAction::UiPickFiles {
                    id,
                    prompt,
                    dir,
                    multiple,
                    folder,
                    extensions: _,
                } => {
                    let dir_path = dir
                        .map(PathBuf::from)
                        .or_else(|| std::env::current_dir().ok())
                        .unwrap_or_else(|| PathBuf::from("."));
                    let mut entries = Vec::new();
                    if let Ok(read_dir) = fs::read_dir(&dir_path) {
                        for entry in read_dir.flatten() {
                            if folder && !entry.path().is_dir() {
                                continue;
                            }
                            if let Some(name) = entry.file_name().to_str() {
                                entries.push(name.to_owned());
                            }
                        }
                    }
                    entries.sort();
                    self.fret.file_picker = Some(FilePickerOverlay {
                        id,
                        prompt,
                        dir: dir_path.to_string_lossy().into_owned(),
                        multiple,
                        folder,
                        entries,
                        marked: Vec::new(),
                        selected: 0,
                    });
                    self.sync_views(window);
                    cx.notify();
                }
                LuaAction::UiFloatOpen(float) => {
                    self.fret.floats.retain(|existing| existing.id != float.id);
                    self.fret.floats.push(float);
                    self.sync_views(window);
                    cx.notify();
                }
                LuaAction::UiFloatUpdate(float) => {
                    if let Some(existing) = self.fret.floats.iter_mut().find(|f| f.id == float.id) {
                        *existing = float;
                    } else {
                        self.fret.floats.push(float);
                    }
                    cx.notify();
                }
                LuaAction::UiFloatClose(id) => {
                    self.fret.floats.retain(|f| f.id != id);
                    self.sync_views(window);
                    cx.notify();
                }
                LuaAction::UiPanelOpen(panel) => {
                    self.fret.panels.retain(|existing| existing.id != panel.id);
                    self.fret.panels.push(panel);
                    cx.notify();
                }
                LuaAction::UiPanelUpdate(panel) => {
                    if let Some(existing) = self.fret.panels.iter_mut().find(|p| p.id == panel.id) {
                        *existing = panel;
                    } else {
                        self.fret.panels.push(panel);
                    }
                    cx.notify();
                }
                LuaAction::UiPanelFocus(id) => {
                    for panel in &mut self.fret.panels {
                        panel.is_focused = panel.id == id;
                    }
                    cx.notify();
                }
                LuaAction::UiPanelClose(id) => {
                    self.fret.panels.retain(|p| p.id != id);
                    cx.notify();
                }
                LuaAction::UiPageOpen { .. }
                | LuaAction::UiPageSend { .. }
                | LuaAction::UiPageResize { .. }
                | LuaAction::UiPageClose(_) => {
                    self.push_status_message(MessageLevel::Warning, "lua", "fret.ui.page is not yet implemented");
                }
                LuaAction::UiCss { .. } => {
                    self.push_status_message(MessageLevel::Warning, "lua", "fret.ui.css is not yet implemented");
                }
                LuaAction::PageCss(_) => {
                    self.push_status_message(MessageLevel::Warning, "lua", "fret.page.css is not yet implemented");
                }
                LuaAction::PageType(text) => {
                    self.with_active_view(|hub, view| hub.commit_text(view, &text));
                }
                LuaAction::PageKey(key_name) => {
                    if let Some(ev) = fret_key_to_hub_event(&key_name) {
                        self.with_active_view(|hub, view| {
                            hub.key_event(view, &ev);
                            hub.key_event(view, &crate::types::KeyEvent { is_down: false, ..ev });
                        });
                    }
                }
                LuaAction::PageFillLogin {
                    host: _,
                    username,
                    password,
                    submit,
                } => {
                    self.fill_login_via_a11y(username.as_deref(), password.as_deref(), submit);
                }
                LuaAction::PageEval { request_id, code, .. } => {
                    if let Some(view) = self.panes.get(self.active).map(|pane| pane.view) {
                        self.request_inspector(
                            view,
                            InspectorRequest::Eval {
                                request_id,
                                source: code,
                            },
                            window,
                            cx,
                        );
                    } else {
                        let follow_up = self
                            .fret
                            .app
                            .borrow_mut()
                            .lua
                            .resolve_page_eval(request_id, None, Some("no active tab"), None)
                            .unwrap_or_default();
                        self.apply_lua_actions(follow_up, window, cx);
                    }
                }
                LuaAction::PageSelection { request_id } => {
                    let text = self
                        .panes
                        .get(self.active)
                        .and_then(|pane| self.hub.request_selected_text(pane.view).ok())
                        .unwrap_or_default();
                    let follow_up = self
                        .fret
                        .app
                        .borrow_mut()
                        .lua
                        .resolve_page_selection(request_id, Some(&text), None)
                        .unwrap_or_default();
                    self.apply_lua_actions(follow_up, window, cx);
                }
                LuaAction::PageHint { request_id, selector } => {
                    self.start_hints_now(
                        HintGroup::Custom(selector),
                        HintTarget::LuaCallback(request_id),
                        false,
                        Some(request_id),
                        window,
                        cx,
                    );
                }
                LuaAction::QueryHistory { request_id, pattern } => {
                    let items = self.query_history_for_lua(&pattern);
                    let follow_up = self
                        .fret
                        .app
                        .borrow_mut()
                        .lua
                        .resolve_history(request_id, Some(items), None)
                        .unwrap_or_default();
                    self.apply_lua_actions(follow_up, window, cx);
                }
                LuaAction::QueryBookmarks { request_id } => {
                    let items = self.query_bookmarks_for_lua();
                    let follow_up = self
                        .fret
                        .app
                        .borrow_mut()
                        .lua
                        .resolve_bookmarks(request_id, Some(items), None)
                        .unwrap_or_default();
                    self.apply_lua_actions(follow_up, window, cx);
                }
                LuaAction::SetBookmarks { request_id, items } => {
                    self.replace_bookmarks_from_lua(&items);
                    let res = self.fret.app.borrow_mut().plain_bookmarks.replace(items);
                    if let Some(req) = request_id {
                        let (ok, err) = match res {
                            Ok(()) => (true, None),
                            Err(e) => (false, Some(e.to_string())),
                        };
                        let follow_up = self
                            .fret
                            .app
                            .borrow_mut()
                            .lua
                            .resolve_set_marks(req, ok, err.as_deref())
                            .unwrap_or_default();
                        self.apply_lua_actions(follow_up, window, cx);
                    }
                }
            }
        }
    }

    fn fill_login_via_a11y(&self, username: Option<&str>, password: Option<&str>, submit: bool) {
        let Some(view) = self.panes.get(self.active).map(|pane| pane.view) else {
            return;
        };
        let Some(tree) = self.fret.page_bridge.trees.tree(view) else {
            return;
        };
        let inputs = tree.editable_inputs();
        if let Some(user) = username
            && let Some(el) = inputs.first()
        {
            self.hub.perform_accessibility_action(
                view,
                el.node_id,
                "set_value",
                AccessibilityActionValue::Text(user.to_owned()),
            );
        }
        if let Some(pass) = password
            && let Some(el) = inputs.get(1).or_else(|| inputs.first())
        {
            self.hub.perform_accessibility_action(
                view,
                el.node_id,
                "set_value",
                AccessibilityActionValue::Text(pass.to_owned()),
            );
        }
        if submit && let Some(ev) = fret_key_to_hub_event("<Enter>") {
            self.hub.key_event(view, &ev);
            self.hub
                .key_event(view, &crate::types::KeyEvent { is_down: false, ..ev });
        }
    }

    fn resolve_select_overlay(&mut self, id: u64, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.fret.select_overlay = None;
        let actions = self
            .fret
            .app
            .borrow_mut()
            .lua
            .resolve_ui_select(id, index)
            .unwrap_or_default();
        self.apply_lua_actions(actions, window, cx);
        self.focus_pane(self.active, window, cx);
    }

    fn submit_input_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.fret.input_overlay.take() else {
            return;
        };
        let text = self
            .fret
            .input_field
            .take()
            .map_or(input.text, |field| field.read(cx).text.clone());
        if input.id == TAB_GROUP_INPUT_ID {
            let views = self.fret.pending_group_views.take().unwrap_or_default();
            self.create_tab_group_with_name(&views, &text, cx);
            self.focus_tab_bar(window, cx);
            return;
        }
        if input.id == TAB_GROUP_ICON_INPUT_ID {
            if let Some(group_id) = self.fret.pending_icon_group_id.take()
                && let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id)
            {
                let trimmed = text.trim();
                group.icon = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            }
            self.focus_tab_bar(window, cx);
            return;
        }
        if input.id == GROUP_RENAME_INPUT_ID {
            if let Some(group_id) = self.fret.pending_group_rename_id.take()
                && let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id)
                && !text.trim().is_empty()
            {
                group.name = text.trim().to_owned();
            }
            self.focus_tab_bar(window, cx);
            return;
        }
        if input.id == GROUP_COLOR_INPUT_ID {
            if let Some(group_id) = self.fret.pending_group_color_id.take() {
                let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
                if let Some(rgba) = parse_accent_color(&text, &theme) {
                    if let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id) {
                        group.accent = rgba;
                    }
                } else {
                    self.push_status_message(
                        MessageLevel::Error,
                        "groups",
                        format!("Unknown color '{text}' (use #rrggbb or accent/blue/green/yellow/orange/red)"),
                    );
                }
            }
            self.focus_tab_bar(window, cx);
            return;
        }
        if input.id == WS_NEW_INPUT_ID {
            self.create_workspace_with_name(&text, window, cx);
            self.focus_pane(self.active, window, cx);
            return;
        }
        if input.id == WS_RENAME_INPUT_ID {
            if let Some(ws_id) = self.fret.pending_ws_rename_id.take()
                && let Some(ws) = self.fret.workspaces.iter_mut().find(|w| w.id == ws_id)
            {
                let trimmed = text.trim();
                ws.name = if trimmed.is_empty() {
                    default_workspace_name(ws.id)
                } else {
                    trimmed.to_owned()
                };
            }
            self.focus_pane(self.active, window, cx);
            return;
        }
        if input.id == WS_ICON_INPUT_ID {
            if let Some(ws_id) = self.fret.pending_ws_icon_id.take()
                && let Some(ws) = self.fret.workspaces.iter_mut().find(|w| w.id == ws_id)
            {
                let trimmed = text.trim();
                ws.icon = if trimmed.is_empty() {
                    ws.id.to_string()
                } else {
                    trimmed.to_owned()
                };
            }
            self.focus_pane(self.active, window, cx);
            return;
        }
        if input.id == WS_COLOR_INPUT_ID {
            if let Some(ws_id) = self.fret.pending_ws_color_id.take() {
                let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
                if let Some(rgba) = parse_accent_color(&text, &theme) {
                    if let Some(ws) = self.fret.workspaces.iter_mut().find(|w| w.id == ws_id) {
                        ws.accent = rgba;
                    }
                } else {
                    self.push_status_message(
                        MessageLevel::Error,
                        "workspaces",
                        format!("Unknown color '{text}' (use #rrggbb or accent/blue/green/yellow/orange/red)"),
                    );
                }
            }
            self.focus_pane(self.active, window, cx);
            return;
        }
        let actions = self
            .fret
            .app
            .borrow_mut()
            .lua
            .resolve_ui_input(input.id, Some(text))
            .unwrap_or_default();
        self.apply_lua_actions(actions, window, cx);
        self.focus_pane(self.active, window, cx);
    }

    fn confirm_file_picker(&mut self, picker_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.fret.file_picker.take() else {
            return;
        };
        if picker.id != picker_id {
            self.fret.file_picker = Some(picker);
            return;
        }
        let dir = PathBuf::from(&picker.dir);
        let paths: Vec<String> = if picker.multiple && !picker.marked.is_empty() {
            picker
                .marked
                .into_iter()
                .filter_map(|idx| picker.entries.get(idx))
                .map(|name| dir.join(name).to_string_lossy().into_owned())
                .collect()
        } else if let Some(name) = picker.entries.get(picker.selected) {
            vec![dir.join(name).to_string_lossy().into_owned()]
        } else {
            Vec::new()
        };
        let actions = self
            .fret
            .app
            .borrow_mut()
            .lua
            .resolve_ui_pick_files(picker_id, Some(paths))
            .unwrap_or_default();
        self.apply_lua_actions(actions, window, cx);
        self.focus_pane(self.active, window, cx);
    }

    fn dismiss_prompt_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(select) = self.fret.select_overlay.take() {
            let actions = self
                .fret
                .app
                .borrow_mut()
                .lua
                .resolve_ui_select(select.id, None)
                .unwrap_or_default();
            self.apply_lua_actions(actions, window, cx);
        }
        if let Some(input) = self.fret.input_overlay.take() {
            self.fret.input_field = None;
            if input.id == TAB_GROUP_INPUT_ID {
                self.fret.pending_group_views = None;
                self.focus_tab_bar(window, cx);
                return;
            }
            if input.id == TAB_GROUP_ICON_INPUT_ID {
                self.fret.pending_icon_group_id = None;
                self.focus_tab_bar(window, cx);
                return;
            }
            if matches!(
                input.id,
                GROUP_RENAME_INPUT_ID | GROUP_COLOR_INPUT_ID | WS_NEW_INPUT_ID | WS_RENAME_INPUT_ID | WS_ICON_INPUT_ID | WS_COLOR_INPUT_ID
            ) {
                self.fret.pending_group_rename_id = None;
                self.fret.pending_group_color_id = None;
                self.fret.pending_ws_rename_id = None;
                self.fret.pending_ws_icon_id = None;
                self.fret.pending_ws_color_id = None;
                self.focus_pane(self.active, window, cx);
                return;
            }
            let actions = self
                .fret
                .app
                .borrow_mut()
                .lua
                .resolve_ui_input(input.id, None)
                .unwrap_or_default();
            self.apply_lua_actions(actions, window, cx);
        }
        if let Some(picker) = self.fret.file_picker.take() {
            let actions = self
                .fret
                .app
                .borrow_mut()
                .lua
                .resolve_ui_pick_files(picker.id, None)
                .unwrap_or_default();
            self.apply_lua_actions(actions, window, cx);
        }
        if self.fret.modal.mode() == Mode::Prompt || self.fret.modal.mode() == Mode::YesNo {
            let _ = self.fret.modal.leave_mode();
        }
        self.focus_pane(self.active, window, cx);
    }

    pub(super) fn handle_chrome_action(&mut self, action: ChromeAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            ChromeAction::GoBack => self.go_back(window, cx),
            ChromeAction::GoForward => self.go_forward(window, cx),
            ChromeAction::Reload => self.reload(window, cx),
            ChromeAction::EditLocation => self.edit_location(window, cx),
            ChromeAction::ToggleAdblock => self.toggle_bool_setting("content.blocking.enabled", None, window, cx),
            ChromeAction::CloseWindow => self.close_window(window, cx),
            ChromeAction::ToggleDarkMode => {
                self.toggle_bool_setting("colors.webpage.darkmode.enabled", None, window, cx)
            }
            ChromeAction::ResetZoom => self.with_active_view(crate::hub::Hub::reset_zoom),
            ChromeAction::ToggleSidebarCollapsed => {
                let next = !self.fret.sidebar_collapsed;
                self.set_sidebar_collapsed(next, window, cx);
            }
            ChromeAction::ToggleCompact => {
                self.toggle_tab_bar_visibility(window, cx);
            }
            ChromeAction::NewTab => self.new_tab(window, cx),
            ChromeAction::SelectTab(view) => {
                if self.fret.tab_bar_focus.active {
                    self.fret.tab_bar_focus.leave();
                }
                if let Some(index) = self.pane_of(view) {
                    self.select_tab(index, window, cx);
                }
            }
            ChromeAction::SelectTabRange(view) => {
                let active_view = self.panes.get(self.active).map(|p| p.view);
                let anchor = active_view.unwrap_or(view);
                self.fret.tab_bar_focus.select_range(anchor, view);
                let visible = self.visible_tab_views();
                self.fret.tab_bar_focus.sync_with_visible(&visible, active_view);
                if let Some(handle) = self.fret.tab_bar_focus_handle.clone() {
                    window.focus(&handle, cx);
                }
                self.sync_views(window);
                cx.notify();
            }
            ChromeAction::CloseTab(view) => {
                if let Some(index) = self.pane_of(view) {
                    self.close_tab_at(index);
                }
            }
            ChromeAction::ApplyTabOp { op, views } => {
                use super::chrome::TabBatchOp;
                let warn_on_active = views.len() == 1;
                match op {
                    TabBatchOp::Reload => {
                        for view in views {
                            if let Some(index) = self.pane_of(view) {
                                self.reload_or_load_tab(index);
                            }
                        }
                    }
                    TabBatchOp::Duplicate => {
                        let urls: Vec<Opening> = views
                            .into_iter()
                            .filter_map(|view| {
                                let index = self.pane_of(view)?;
                                let url = self.panes[index].state.url.clone();
                                Some(Opening::Url(if url.is_empty() {
                                    super::BLANK_PAGE.to_owned()
                                } else {
                                    url
                                }))
                            })
                            .collect();
                        if !urls.is_empty() {
                            self.open_tabs(urls, false, window, cx);
                        }
                    }
                    TabBatchOp::Pin => {
                        for view in views {
                            if let Some(index) = self.pane_of(view) {
                                self.toggle_pinned_at(index, cx);
                            }
                        }
                    }
                    TabBatchOp::Mute => {
                        for view in views {
                            if let Some(index) = self.pane_of(view) {
                                self.panes[index].is_muted = !self.panes[index].is_muted;
                                self.hub.toggle_mute(view);
                            }
                        }
                    }
                    TabBatchOp::Unload => {
                        for view in views {
                            if let Some(index) = self.pane_of(view) {
                                self.unload_tab_at(index, warn_on_active);
                            }
                        }
                    }
                    TabBatchOp::Close => {
                        for view in views {
                            self.hub.request_close(view);
                        }
                    }
                }
                self.fret.tab_bar_focus.cancel_caret();
                cx.notify();
            }
            ChromeAction::MoveTab { from, to_index } => self.move_tab(from, to_index, cx),
            ChromeAction::MoveTabToView { from, target } => {
                if from != target
                    && let Some(to_idx) = self.pane_of(target)
                {
                    self.move_tab(from, to_idx, cx);
                }
            }
            ChromeAction::MoveTabGroupToView { group_id, target } => {
                self.move_tab_group_before(group_id, target, cx);
            }
            ChromeAction::MoveTabGroupToGroup {
                group_id,
                target_group_id,
            } => {
                if group_id != target_group_id
                    && let Some(target_view) = self
                        .panes
                        .iter()
                        .find(|p| p.group_id == Some(target_group_id) && p.split_clone_of.is_none())
                        .map(|p| p.view)
                {
                    self.move_tab_group_before(group_id, target_view, cx);
                }
            }
            ChromeAction::FocusTabBar => {
                if !self.overlay_has_keyboard()
                    && !self.omnibox_has_keyboard()
                    && self.fret.context_menu.is_none()
                    && self.fret.picker_overlay.is_none()
                {
                    self.focus_tab_bar(window, cx);
                }
            }
            ChromeAction::RestorePaneFocus => {
                if !self.fret.tab_bar_focus.active
                    && !self.overlay_has_keyboard()
                    && !self.omnibox_has_keyboard()
                    && self.fret.context_menu.is_none()
                    && self.fret.picker_overlay.is_none()
                {
                    self.focus_pane(self.active, window, cx);
                }
            }
            ChromeAction::ApplyPickerValue { target, value } => {
                self.fret.picker_overlay = None;
                let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
                match target {
                    PickerTarget::WorkspaceIcon(ws_id) => {
                        if let Some(ws) = self.fret.workspaces.iter_mut().find(|w| w.id == ws_id) {
                            let trimmed = value.trim();
                            ws.icon = if trimmed.is_empty() {
                                ws.id.to_string()
                            } else {
                                trimmed.to_owned()
                            };
                        }
                    }
                    PickerTarget::WorkspaceColor(ws_id) => {
                        if let Some(rgba) = parse_accent_color(&value, &theme)
                            && let Some(ws) = self.fret.workspaces.iter_mut().find(|w| w.id == ws_id)
                        {
                            ws.accent = rgba;
                        }
                    }
                    PickerTarget::GroupIcon(group_id) => {
                        if let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id) {
                            let trimmed = value.trim();
                            group.icon = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                        }
                    }
                    PickerTarget::GroupColor(group_id) => {
                        if let Some(rgba) = parse_accent_color(&value, &theme)
                            && let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id)
                        {
                            group.accent = rgba;
                        }
                    }
                }
                if !self.fret.tab_bar_focus.active {
                    self.focus_pane(self.active, window, cx);
                }
                cx.notify();
            }
            ChromeAction::OpenPickerCustomPrompt(target) => {
                self.fret.picker_overlay = None;
                match target {
                    PickerTarget::WorkspaceIcon(id) => self.prompt_workspace_icon(id, window, cx),
                    PickerTarget::WorkspaceColor(id) => self.prompt_workspace_color(id, window, cx),
                    PickerTarget::GroupIcon(id) => self.prompt_tab_group_icon(id, window, cx),
                    PickerTarget::GroupColor(id) => self.prompt_tab_group_color(id, window, cx),
                }
            }
            ChromeAction::ClosePickerOverlay => {
                if self.fret.picker_overlay.take().is_some() {
                    if !self.fret.tab_bar_focus.active {
                        self.focus_pane(self.active, window, cx);
                    }
                    cx.notify();
                }
            }
            ChromeAction::MoveWorkspace { from, to } => {
                if from != to
                    && let Some(from_pos) = self.fret.workspaces.iter().position(|w| w.id == from)
                    && let Some(to_pos) = self.fret.workspaces.iter().position(|w| w.id == to)
                {
                    let ws = self.fret.workspaces.remove(from_pos);
                    self.fret.workspaces.insert(to_pos, ws);
                    cx.notify();
                }
            }
            ChromeAction::ToggleMute(view) => {
                if let Some(index) = self.pane_of(view) {
                    self.panes[index].is_muted = !self.panes[index].is_muted;
                    self.hub.toggle_mute(view);
                    cx.notify();
                }
            }
            ChromeAction::TogglePinTab(view) => {
                if let Some(index) = self.pane_of(view) {
                    self.toggle_pinned_at(index, cx);
                }
            }
            ChromeAction::ReloadTab(view) => {
                if let Some(index) = self.pane_of(view) {
                    self.reload_or_load_tab(index);
                }
            }
            ChromeAction::DuplicateTab(view) => {
                if let Some(index) = self.pane_of(view) {
                    let url = self.panes[index].state.url.clone();
                    let url = if url.is_empty() {
                        super::BLANK_PAGE.to_owned()
                    } else {
                        url
                    };
                    self.open_tabs(vec![Opening::Url(url)], true, window, cx);
                }
            }
            ChromeAction::UnloadTab(view) => {
                if let Some(index) = self.pane_of(view) {
                    self.unload_tab_at(index, true);
                    cx.notify();
                }
            }
            ChromeAction::CloseOtherTabs(view) => {
                let targets: Vec<ViewId> = self
                    .panes
                    .iter()
                    .filter(|p| p.view != view && p.split_clone_of.is_none() && !p.is_pinned)
                    .map(|p| p.view)
                    .collect();
                for other in targets {
                    self.hub.request_close(other);
                }
            }
            ChromeAction::SwitchWorkspace(id) => {
                self.fret.active_workspace_id = id;
                if let Some(pos) = self.fret.workspaces.iter().position(|w| w.id == id) {
                    self.fret.workspace_bar_scroll.scroll_to_item(pos);
                }
                if let Some(index) = self
                    .panes
                    .iter()
                    .position(|pane| pane.workspace_id == id && pane.split_clone_of.is_none())
                {
                    self.select_tab(index, window, cx);
                }
                cx.notify();
            }
            ChromeAction::NewWorkspace => {
                self.prompt_new_workspace(window, cx);
            }
            ChromeAction::RenameWorkspace(ws_id) => self.prompt_workspace_rename(ws_id, window, cx),
            ChromeAction::SetWorkspaceIcon(ws_id) => {
                self.open_icon_picker(PickerTarget::WorkspaceIcon(ws_id), "Workspace icon", cx);
            }
            ChromeAction::SetWorkspaceColor(ws_id) => {
                let theme_accent = self.fret.app.borrow().config.theme().accent;
                let current = self
                    .fret
                    .workspaces
                    .iter()
                    .find(|w| w.id == ws_id)
                    .map(|w| w.accent)
                    .filter(|&c| c != 0)
                    .unwrap_or(theme_accent);
                self.open_color_picker(PickerTarget::WorkspaceColor(ws_id), "Workspace color", current, cx);
            }
            ChromeAction::DeleteWorkspace(ws_id) => {
                self.execute_browser_command(
                    BrowserCommand::WorkspaceDelete {
                        target: Some(ws_id.to_string()),
                    },
                    window,
                    cx,
                );
            }
            ChromeAction::ToggleTabGroup(group_id) => {
                if let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id) {
                    group.collapsed = !group.collapsed;
                    if !self.fret.tab_bar_focus.active {
                        self.focus_pane(self.active, window, cx);
                    }
                    cx.notify();
                }
            }
            ChromeAction::RenameTabGroup(group_id) => self.prompt_tab_group_rename(group_id, window, cx),
            ChromeAction::SetTabGroupIcon(group_id) => {
                self.open_icon_picker(PickerTarget::GroupIcon(group_id), "Tab group icon", cx);
            }
            ChromeAction::SetTabGroupColor(group_id) => {
                let theme_accent = self.fret.app.borrow().config.theme().accent;
                let current = self
                    .fret
                    .groups
                    .iter()
                    .find(|g| g.id == group_id)
                    .map(|g| g.accent)
                    .filter(|&c| c != 0)
                    .unwrap_or(theme_accent);
                self.open_color_picker(PickerTarget::GroupColor(group_id), "Tab group color", current, cx);
            }
            ChromeAction::UngroupTabGroup(group_id) => {
                for pane in &mut self.panes {
                    if pane.group_id == Some(group_id) {
                        pane.group_id = None;
                    }
                }
                self.prune_empty_tab_groups();
                cx.notify();
            }
            ChromeAction::OpenTabMenu { view, position } => {
                let Some(index) = self.pane_of(view) else {
                    return;
                };
                let visible = self.visible_tab_views();
                let selected = if self.fret.tab_bar_focus.active
                    && self.fret.tab_bar_focus.selection_anchor.is_some()
                {
                    self.fret.tab_bar_focus.selected_views(&visible)
                } else {
                    Vec::new()
                };
                let mut entries = if selected.len() > 1 && selected.contains(&view) {
                    use super::chrome::TabBatchOp;
                    let n = selected.len();
                    let all_pinned = selected
                        .iter()
                        .all(|&v| self.pane_of(v).is_some_and(|i| self.panes[i].is_pinned));
                    let all_muted = selected
                        .iter()
                        .all(|&v| self.pane_of(v).is_some_and(|i| self.panes[i].is_muted));
                    let all_unloaded = selected
                        .iter()
                        .all(|&v| self.pane_of(v).is_some_and(|i| self.panes[i].is_unloaded));
                    vec![
                        ChromeMenuEntry {
                            label: format!("Reload {n} tabs"),
                            action: ChromeAction::ApplyTabOp {
                                op: TabBatchOp::Reload,
                                views: selected.clone(),
                            },
                            is_danger: false,
                            is_separator_before: false,
                        },
                        ChromeMenuEntry {
                            label: format!("Duplicate {n} tabs"),
                            action: ChromeAction::ApplyTabOp {
                                op: TabBatchOp::Duplicate,
                                views: selected.clone(),
                            },
                            is_danger: false,
                            is_separator_before: false,
                        },
                        ChromeMenuEntry {
                            label: if all_pinned {
                                format!("Unpin {n} tabs")
                            } else {
                                format!("Pin {n} tabs")
                            },
                            action: ChromeAction::ApplyTabOp {
                                op: TabBatchOp::Pin,
                                views: selected.clone(),
                            },
                            is_danger: false,
                            is_separator_before: true,
                        },
                        ChromeMenuEntry {
                            label: if all_muted {
                                format!("Unmute {n} tabs")
                            } else {
                                format!("Mute {n} tabs")
                            },
                            action: ChromeAction::ApplyTabOp {
                                op: TabBatchOp::Mute,
                                views: selected.clone(),
                            },
                            is_danger: false,
                            is_separator_before: false,
                        },
                        ChromeMenuEntry {
                            label: if all_unloaded {
                                format!("Reload {n} unloaded tabs")
                            } else {
                                format!("Unload {n} tabs")
                            },
                            action: ChromeAction::ApplyTabOp {
                                op: if all_unloaded {
                                    TabBatchOp::Reload
                                } else {
                                    TabBatchOp::Unload
                                },
                                views: selected.clone(),
                            },
                            is_danger: false,
                            is_separator_before: false,
                        },
                        ChromeMenuEntry {
                            label: format!("Close {n} tabs"),
                            action: ChromeAction::ApplyTabOp {
                                op: TabBatchOp::Close,
                                views: selected,
                            },
                            is_danger: true,
                            is_separator_before: true,
                        },
                    ]
                } else {
                    let (is_pinned, is_muted, is_unloaded) = (
                        self.panes[index].is_pinned,
                        self.panes[index].is_muted,
                        self.panes[index].is_unloaded,
                    );
                    vec![
                        ChromeMenuEntry {
                            label: "Reload".to_owned(),
                            action: ChromeAction::ReloadTab(view),
                            is_danger: false,
                            is_separator_before: false,
                        },
                        ChromeMenuEntry {
                            label: "Duplicate".to_owned(),
                            action: ChromeAction::DuplicateTab(view),
                            is_danger: false,
                            is_separator_before: false,
                        },
                        ChromeMenuEntry {
                            label: if is_pinned { "Unpin tab" } else { "Pin tab" }.to_owned(),
                            action: ChromeAction::TogglePinTab(view),
                            is_danger: false,
                            is_separator_before: true,
                        },
                        ChromeMenuEntry {
                            label: if is_muted { "Unmute tab" } else { "Mute tab" }.to_owned(),
                            action: ChromeAction::ToggleMute(view),
                            is_danger: false,
                            is_separator_before: false,
                        },
                        ChromeMenuEntry {
                            label: if is_unloaded {
                                "Reload unloaded tab"
                            } else {
                                "Unload tab"
                            }
                            .to_owned(),
                            action: if is_unloaded {
                                ChromeAction::ReloadTab(view)
                            } else {
                                ChromeAction::UnloadTab(view)
                            },
                            is_danger: false,
                            is_separator_before: false,
                        },
                        ChromeMenuEntry {
                            label: "Close other tabs".to_owned(),
                            action: ChromeAction::CloseOtherTabs(view),
                            is_danger: false,
                            is_separator_before: true,
                        },
                        ChromeMenuEntry {
                            label: "Close tab".to_owned(),
                            action: ChromeAction::CloseTab(view),
                            is_danger: true,
                            is_separator_before: false,
                        },
                    ]
                };
                if matches!(
                    self.fret.app.borrow().config.tab_position(),
                    crate::contract::TabPosition::Left | crate::contract::TabPosition::Right
                ) {
                    entries.push(ChromeMenuEntry {
                        label: if self.fret.sidebar_collapsed {
                            "Expand tab bar"
                        } else {
                            "Collapse tab bar"
                        }
                        .to_owned(),
                        action: ChromeAction::ToggleSidebarCollapsed,
                        is_danger: false,
                        is_separator_before: true,
                    });
                }
                self.fret.last_menu_position = position;
                self.fret.context_menu = Some(ChromeContextMenu { position, entries });
                cx.notify();
            }
            ChromeAction::OpenTabBarMenu { position } => {
                let entries = vec![ChromeMenuEntry {
                    label: if self.fret.sidebar_collapsed {
                        "Expand tab bar"
                    } else {
                        "Collapse tab bar"
                    }
                    .to_owned(),
                    action: ChromeAction::ToggleSidebarCollapsed,
                    is_danger: false,
                    is_separator_before: false,
                }];
                self.fret.last_menu_position = position;
                self.fret.context_menu = Some(ChromeContextMenu { position, entries });
                cx.notify();
            }
            ChromeAction::OpenGroupMenu { group_id, position } => {
                let collapsed = self
                    .fret
                    .groups
                    .iter()
                    .find(|g| g.id == group_id)
                    .is_some_and(|g| g.collapsed);
                let entries = vec![
                    ChromeMenuEntry {
                        label: if collapsed { "Expand group" } else { "Collapse group" }.to_owned(),
                        action: ChromeAction::ToggleTabGroup(group_id),
                        is_danger: false,
                        is_separator_before: false,
                    },
                    ChromeMenuEntry {
                        label: "Rename group…".to_owned(),
                        action: ChromeAction::RenameTabGroup(group_id),
                        is_danger: false,
                        is_separator_before: true,
                    },
                    ChromeMenuEntry {
                        label: "Set group icon…".to_owned(),
                        action: ChromeAction::SetTabGroupIcon(group_id),
                        is_danger: false,
                        is_separator_before: false,
                    },
                    ChromeMenuEntry {
                        label: "Set group color…".to_owned(),
                        action: ChromeAction::SetTabGroupColor(group_id),
                        is_danger: false,
                        is_separator_before: false,
                    },
                    ChromeMenuEntry {
                        label: "Ungroup tabs".to_owned(),
                        action: ChromeAction::UngroupTabGroup(group_id),
                        is_danger: true,
                        is_separator_before: true,
                    },
                ];
                self.fret.last_menu_position = position;
                self.fret.context_menu = Some(ChromeContextMenu { position, entries });
                cx.notify();
            }
            ChromeAction::OpenWorkspaceMenu { workspace_id, position } => {
                let entries = vec![
                    ChromeMenuEntry {
                        label: "Rename workspace…".to_owned(),
                        action: ChromeAction::RenameWorkspace(workspace_id),
                        is_danger: false,
                        is_separator_before: false,
                    },
                    ChromeMenuEntry {
                        label: "Set workspace icon…".to_owned(),
                        action: ChromeAction::SetWorkspaceIcon(workspace_id),
                        is_danger: false,
                        is_separator_before: false,
                    },
                    ChromeMenuEntry {
                        label: "Set workspace color…".to_owned(),
                        action: ChromeAction::SetWorkspaceColor(workspace_id),
                        is_danger: false,
                        is_separator_before: false,
                    },
                    ChromeMenuEntry {
                        label: "New workspace…".to_owned(),
                        action: ChromeAction::NewWorkspace,
                        is_danger: false,
                        is_separator_before: true,
                    },
                    ChromeMenuEntry {
                        label: "Delete workspace".to_owned(),
                        action: ChromeAction::DeleteWorkspace(workspace_id),
                        is_danger: true,
                        is_separator_before: false,
                    },
                ];
                self.fret.last_menu_position = position;
                self.fret.context_menu = Some(ChromeContextMenu { position, entries });
                cx.notify();
            }
            ChromeAction::CloseContextMenu => {
                if self.fret.context_menu.take().is_some() {
                    if !self.fret.tab_bar_focus.active
                        && !self.overlay_has_keyboard()
                        && !self.omnibox_has_keyboard()
                        && self.fret.picker_overlay.is_none()
                    {
                        self.focus_pane(self.active, window, cx);
                    }
                    cx.notify();
                }
            }
            ChromeAction::ClickExtensionAction {
                extension_id,
                is_sidebar,
            } => {
                if let Some(view) = self.panes.get(self.active).map(|p| p.view) {
                    self.hub.extension_action_clicked(view, &extension_id, is_sidebar);
                }
            }
            ChromeAction::FocusPane(view) => {
                if let Some(index) = self.pane_of(view) {
                    self.focus_pane(index, window, cx);
                }
            }
            ChromeAction::SelectCompletion(index) => {
                self.fret.completion_state.selected = Some(index);
                self.submit_command_overlay(window, cx);
            }
            ChromeAction::ToggleCompletionMark(index) => {
                self.fret.completion_state.selected = Some(index);
                self.toggle_command_completion_mark(cx);
            }
            ChromeAction::DismissOverlay => self.dismiss_command_overlay(window, cx),
            ChromeAction::TriggerKeyhint(suffix) => {
                if let Ok(key) = parse_key(&suffix) {
                    let url = self.active_url();
                    let outcome = {
                        let app = self.fret.app.borrow();
                        self.fret.modal.handle_key(key, &url, &app.config)
                    };
                    self.handle_modal_outcome(outcome, &suffix, window, cx);
                }
            }
            ChromeAction::ActivateHint(node_id) => {
                if let Some(view) = self.panes.get(self.active).map(|pane| pane.view) {
                    self.hub
                        .perform_accessibility_action(view, node_id, "click", AccessibilityActionValue::Empty);
                    self.fret.page_bridge.hints.cancel();
                    if self.fret.modal.mode() == Mode::Hint {
                        let _ = self.fret.modal.leave_mode();
                    }
                    cx.notify();
                }
            }
            ChromeAction::CloseFloat(id) => {
                self.fret.floats.retain(|float| float.id != id);
                let actions = self.fret.app.borrow_mut().lua.close_float(id).unwrap_or_default();
                self.apply_lua_actions(actions, window, cx);
                self.sync_views(window);
                cx.notify();
            }
            ChromeAction::FocusPanel(id) => {
                for panel in &mut self.fret.panels {
                    panel.is_focused = panel.id == id;
                }
                cx.notify();
            }
            ChromeAction::ClosePanel(id) => {
                self.fret.panels.retain(|panel| panel.id != id);
                let actions = self.fret.app.borrow_mut().lua.close_panel(id).unwrap_or_default();
                self.apply_lua_actions(actions, window, cx);
                cx.notify();
            }
            ChromeAction::SelectPanelLine { panel_id, line } => {
                if let Some(panel) = self.fret.panels.iter_mut().find(|p| p.id == panel_id) {
                    panel.cursor_line = line;
                }
                let actions = self
                    .fret
                    .app
                    .borrow_mut()
                    .lua
                    .invoke_panel_key(panel_id, "<Enter>", line)
                    .unwrap_or_default();
                self.apply_lua_actions(actions, window, cx);
                cx.notify();
            }
            ChromeAction::SelectOverlayItem { id, index } => self.resolve_select_overlay(id, Some(index), window, cx),
            ChromeAction::SubmitInputOverlay { id, text } => {
                if self.fret.input_overlay.as_ref().is_some_and(|input| input.id == id) {
                    self.submit_input_overlay(window, cx);
                } else {
                    self.fret.input_overlay = None;
                    self.fret.input_field = None;
                    let actions = self
                        .fret
                        .app
                        .borrow_mut()
                        .lua
                        .resolve_ui_input(id, Some(text))
                        .unwrap_or_default();
                    self.apply_lua_actions(actions, window, cx);
                    self.focus_pane(self.active, window, cx);
                }
            }
            ChromeAction::ToggleFilePickerMark { id, index } => {
                if let Some(picker) = &mut self.fret.file_picker
                    && picker.id == id
                {
                    if let Some(pos) = picker.marked.iter().position(|m| *m == index) {
                        picker.marked.remove(pos);
                    } else {
                        picker.marked.push(index);
                    }
                    cx.notify();
                }
            }
            ChromeAction::ConfirmFilePicker { id } => self.confirm_file_picker(id, window, cx),
            ChromeAction::DismissPrompt => self.dismiss_prompt_overlay(window, cx),
        }
    }

    pub(super) fn handle_page_bridge_event(
        &mut self,
        event: PageBridgeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PageBridgeEvent::AccessibilityTreeReceived { view, sequence, nodes } => {
                self.fret.page_bridge.trees.update_tree(view, nodes, sequence);
                self.fret.fresh_a11y_view = Some(view);
                if self.panes.get(self.active).is_some_and(|pane| pane.view == view)
                    && let Some(pending) = self.fret.pending_a11y.take()
                {
                    match pending {
                        PendingA11y::Hint {
                            group,
                            target,
                            rapid,
                            request_id,
                        } => self.start_hints_now(group, target, rapid, request_id, window, cx),
                        PendingA11y::Caret { line } => self.enter_caret_now(line, window, cx),
                        PendingA11y::FocusInput { count } => self.focus_nth_input(count, window, cx),
                        PendingA11y::PagingLink { next } => self.follow_paging_link(next, window, cx),
                        PendingA11y::ScrollToPerc { perc, horizontal } => {
                            self.scroll_to_perc_with_tree(perc, horizontal, cx);
                        }
                        PendingA11y::FollowSearchMatch { open_in_new_tab } => {
                            self.follow_active_search_match(open_in_new_tab, window, cx);
                        }
                        PendingA11y::SetMark { register } => self.set_mark_with_tree(register, cx),
                        PendingA11y::JumpMark { register } => self.jump_mark_with_tree(register, window, cx),
                        PendingA11y::Blur => self.blur_active_page_focus(),
                    }
                }
                cx.notify();
            }
            PageBridgeEvent::AccessibilityTreeChanged {
                view,
                base_sequence,
                sequence,
                delta,
            } => {
                if matches!(
                    self.fret
                        .page_bridge
                        .trees
                        .apply_delta(view, delta, base_sequence, sequence),
                    DeltaApplyResult::NeedsFullTree
                ) {
                    self.hub.request_accessibility_tree(view);
                }
                cx.notify();
            }
            PageBridgeEvent::AccessibilityFocusChanged { view: _, node_id: _ } => {}
            PageBridgeEvent::DevtoolsEnabled(port) => self.devtools_enabled(Some(port), window, cx),
            PageBridgeEvent::DevtoolsDisabled => self.devtools_enabled(None, window, cx),
            PageBridgeEvent::FaviconChanged { view, favicon } => {
                if let Some(bitmap) = &favicon
                    && let Some(image) = convert_favicon_to_render_image(bitmap)
                {
                    self.fret.favicon_cache.insert(view, image);
                } else {
                    self.fret.favicon_cache.remove(&view);
                }
                self.fret.page_bridge.favicons.insert(view, favicon);
                cx.notify();
            }
            PageBridgeEvent::ContentBlockingChanged { view, snapshot } => {
                self.fret.page_bridge.content_blocking.insert(view, snapshot);
                cx.notify();
            }
            PageBridgeEvent::NavigationLoadStart { view, url } => {
                if let Some(index) = self.pane_of(view) {
                    self.panes[index].state.is_loading = true;
                }
                let mut fields = BTreeMap::new();
                fields.insert("url".to_owned(), url);
                self.emit_lua_event(LuaEvent::LoadStarted, fields, window, cx);
                cx.notify();
            }
            PageBridgeEvent::LoadFinish { view, url } => {
                if let Some(index) = self.pane_of(view) {
                    self.panes[index].state.is_loading = false;
                }
                if self.panes.get(self.active).is_some_and(|pane| pane.view == view) {
                    let (leave_insert, leave_hints, mode_override) = {
                        let app = self.fret.app.borrow();
                        (
                            app.config.get_bool_for_url("input.insert_mode.leave_on_load", &url),
                            app.config.get_bool_for_url("hints.leave_on_load", &url),
                            app.config
                                .get_for_url("input.mode_override", &url)
                                .and_then(|v| v.as_str().and_then(Mode::from_name)),
                        )
                    };
                    let mode = self.fret.modal.mode();
                    if mode == Mode::Insert && leave_insert {
                        let _ = self.fret.modal.leave_mode();
                        self.handle_mode_transition(Mode::Insert, Mode::Normal, window, cx);
                    } else if mode == Mode::Hint && leave_hints {
                        self.fret.page_bridge.hints.cancel();
                        let _ = self.fret.modal.leave_mode();
                        self.handle_mode_transition(Mode::Hint, Mode::Normal, window, cx);
                    }
                    if let Some(override_mode) = mode_override {
                        let from = self.fret.modal.mode();
                        if from != override_mode {
                            let _ = self.fret.modal.enter_mode(override_mode);
                            self.handle_mode_transition(from, override_mode, window, cx);
                        }
                    }
                }
                let mut fields = BTreeMap::new();
                fields.insert("url".to_owned(), url);
                self.emit_lua_event(LuaEvent::LoadFinished, fields, window, cx);
                cx.notify();
            }
            PageBridgeEvent::UrlChanged { view, url } => {
                let url = self.shown_url(&url);
                if self.panes.get(self.active).is_some_and(|pane| pane.view == view) && self.fret.last_url != url {
                    self.fret.last_url = url.clone();
                    let mut fields = BTreeMap::new();
                    fields.insert("url".to_owned(), url);
                    self.emit_lua_event(LuaEvent::UrlChanged, fields, window, cx);
                }
                cx.notify();
            }
            PageBridgeEvent::TitleChanged { view: _, title } => {
                let mut fields = BTreeMap::new();
                fields.insert("title".to_owned(), title);
                self.emit_lua_event(LuaEvent::TitleChanged, fields, window, cx);
                cx.notify();
            }
            PageBridgeEvent::PerformanceStats { view, memory_bytes, .. } => {
                if let Some(index) = self.pane_of(view) {
                    let pane = &mut self.panes[index];
                    let changed = pane.memory_bytes != memory_bytes;
                    pane.memory_bytes = memory_bytes;
                    if changed {
                        cx.notify();
                    }
                }
            }
            PageBridgeEvent::NavigationLoadFinish { view: _, url: _ }
            | PageBridgeEvent::FinishHandlingKeyEvent { .. } => {}
        }
    }

    pub(super) fn build_chrome_model(&mut self, window: &Window, cx: &Context<Self>) -> ChromeModel {
        let split_root = self.ensure_split_sync();
        let active_view = self.panes.get(self.active).map(|pane| pane.view).unwrap_or(0);
        let active_url = self.active_url();
        let active_title = self.active_title();
        let active_state = self.panes.get(self.active).map(|pane| pane.state.clone());

        let (config, adblock_enabled, force_dark, lua_widgets) = {
            let mut app = self.fret.app.borrow_mut();
            let cfg = &app.config;
            let theme = if self.is_private {
                cfg.theme().with_private_tint()
            } else {
                cfg.theme()
            };
            let tab_show = if self.fret.tab_bar_force_visible {
                TabShow::Always
            } else {
                cfg.tab_show()
            };
            let title_format = cfg.get_str("tabs.title.format").to_owned();
            let title_format_pinned = cfg.get_str("tabs.title.format_pinned").to_owned();
            let title_alignment = cfg.get_str("tabs.title.alignment").to_owned();
            let favicons_show = cfg.get_str("tabs.favicons.show").to_owned();
            let indicator_width = cfg.get_int("tabs.indicator.width").max(0) as f32;
            let tab_min_width = (cfg.get_int("tabs.min_width") > 0).then(|| cfg.get_int("tabs.min_width") as f32);
            let tab_max_width = (cfg.get_int("tabs.max_width") > 0).then(|| cfg.get_int("tabs.max_width") as f32);
            let tab_tooltips = cfg.get_bool("tabs.tooltips");
            let tab_tooltip_show_title = cfg.get_bool("tabs.tooltips.show_title");
            let tab_tooltip_show_url = cfg.get_bool("tabs.tooltips.show_url");
            let tab_tooltip_show_status = cfg.get_bool("tabs.tooltips.show_status");
            let tab_tooltip_show_memory = cfg.get_bool("tabs.tooltips.show_memory");
            let tab_tooltip_show_preview = cfg.get_bool("tabs.tooltips.show_preview");
            let tab_tooltip_max_width = cfg.get_int("tabs.tooltips.max_width").max(120) as f32;
            let padding_of = |name: &str, default: (f32, f32, f32, f32)| {
                let Some(map) = cfg.get_string_map(name) else {
                    return default;
                };
                let parse = |key: &str, fallback: f32| {
                    map.get(key)
                        .and_then(|val| val.trim().parse::<f32>().ok())
                        .unwrap_or(fallback)
                        .max(0.0)
                };
                (
                    parse("top", default.0),
                    parse("right", default.1),
                    parse("bottom", default.2),
                    parse("left", default.3),
                )
            };
            let tabs_padding = padding_of("tabs.padding", (4.0, 8.0, 4.0, 8.0));
            let hints_padding = padding_of("hints.padding", (1.0, 3.0, 1.0, 3.0));
            let statusbar_padding = padding_of("statusbar.padding", (2.0, 6.0, 2.0, 6.0));
            let widgets = cfg.statusbar_widgets().to_vec();
            let tabs_widgets = cfg.get_string_list("tabs.widgets").to_vec();
            let sidebar_width = cfg.tab_width() as f32;
            let chrome_cfg = ChromeConfig {
                theme,
                tab_position: cfg.tab_position(),
                tab_show,
                tab_title_format: title_format,
                tab_title_format_pinned: title_format_pinned,
                tab_title_alignment: title_alignment,
                tab_favicons_show: favicons_show,
                tab_indicator_width: indicator_width,
                tab_min_width,
                tab_max_width,
                tab_tooltips,
                tab_tooltip_show_title,
                tab_tooltip_show_url,
                tab_tooltip_show_status,
                tab_tooltip_show_memory,
                tab_tooltip_show_preview,
                tab_tooltip_max_width,
                tabs_padding,
                hints_padding,
                statusbar_padding,
                sidebar_width,
                sidebar_width_override: None,
                sidebar_collapsed: self.fret.sidebar_collapsed,
                tabs_widgets,
                tab_show_edge_px: cfg.get_int("tabs.show_edge_px").clamp(2, 100) as f32,
                tab_island: cfg.get_bool("tabs.island"),
                tab_bar_revealed: self.fret.tab_bar_focus.active || self.fret.tab_bar_hover_revealed,
                is_app_mode: self.is_app_mode,
                compact: self.fret.compact,
                is_fullscreen: self.is_fullscreen(),
                is_switching_tabs: self.fret.is_switching_tabs,
                split_gap: crate::ui::theme::PANE_GAP,
                statusbar_position: cfg.statusbar_position(),
                statusbar_progress_height: cfg.get_int("statusbar.progress_height").clamp(0, 12) as f32,
                statusbar_hide_inactive_nav: cfg.get_bool("statusbar.hide_inactive_nav"),
                statusbar_show: cfg.statusbar_show(),
                statusbar_widgets: widgets.clone(),
                overlay_position: cfg.overlay_position(),
                overlay_width: cfg.overlay_width() as f32,
                prompt_position: cfg.prompt_position(),
            };
            let adblock = cfg.get_bool_for_url("content.blocking.enabled", &active_url);
            let dark = cfg.get_bool_for_url("colors.webpage.darkmode.enabled", &active_url);
            let mut lua_widgets = BTreeMap::new();
            for spec in &widgets {
                if let Some(name) = spec.strip_prefix("lua:")
                    && let Some(rendered) = app.lua.eval_statusbar_widget(name)
                {
                    lua_widgets.insert(name.to_owned(), rendered);
                }
            }
            (chrome_cfg, adblock, dark, lua_widgets)
        };

        let sidebar_width_override = self.current_animated_sidebar_width(Instant::now());
        if sidebar_width_override.is_some() {
            let shell = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = shell.update(cx, |_, cx| cx.notify());
            });
        } else if self.fret.sidebar_width_anim.is_some() {
            self.fret.sidebar_width_anim = None;
        }
        let mut config = config;
        config.sidebar_width_override = sidebar_width_override;

        let tab_numbers: BTreeMap<ViewId, usize> = self.real_tab_numbers().into_iter().collect();
        let tabs: Vec<TabSummary> = self
            .panes
            .iter()
            .enumerate()
            .filter(|(_, pane)| pane.split_clone_of.is_none())
            .map(|(index, pane)| TabSummary {
                index: tab_numbers.get(&pane.view).copied().unwrap_or(index),
                view: pane.view,
                title: pane.state.title.clone(),
                url: pane.state.url.clone(),
                is_active: index == self.active,
                is_pinned: pane.is_pinned,
                is_loading: pane.state.is_loading,
                is_unloaded: pane.is_unloaded,
                is_muted: pane.is_muted,
                is_playing_audio: pane.is_playing_audio,
                is_picture_in_picture: pane.is_picture_in_picture,
                is_private: self.is_private,
                has_error: false,
                is_asking: false,
                blocked_count: self.fret.page_bridge.blocked_count(pane.view),
                zoom_percent: (pane.state.zoom_level * 100.0).round() as u32,
                memory_bytes: pane.memory_bytes,
                workspace_id: pane.workspace_id,
                group_id: pane.group_id,
                favicon: self.fret.page_bridge.favicon(pane.view).cloned(),
            })
            .collect();

        let statusbar = StatusbarData {
            status_message: self.fret.status_message.as_ref().map(|(msg, _)| msg.clone()),
            hovered_url: self.hovered_link_for(active_view).map(str::to_owned),
            active_url: active_url.clone(),
            active_title,
            has_error: false,
            recording_macro: self.fret.modal.recording_register(),
            count: None,
            partial_keys: self.fret.modal.pending_keypress_display(),
            downloads_text: self.downloads_summary(),
            blocked_count: self.fret.page_bridge.blocked_count(active_view),
            is_muted: self.panes.get(self.active).is_some_and(|pane| pane.is_muted),
            is_playing_audio: self.panes.get(self.active).is_some_and(|pane| pane.is_playing_audio),
            is_sharing: false,
            zoom_percent: active_state
                .as_ref()
                .map_or(100, |state| (state.zoom_level * 100.0).round() as u32),
            search_match: self.find_match_summary(active_view),
            scroll_percent: None,
            can_go_back: active_state.as_ref().is_some_and(|state| state.can_navigate_back),
            can_go_forward: active_state.as_ref().is_some_and(|state| state.can_navigate_forward),
            active_tab_index: self.active,
            total_tabs: self.panes.len(),
            load_progress: None,
            is_loading: active_state.as_ref().is_some_and(|state| state.is_loading),
            clock_override: None,
            tz_offset_secs: None,
            lua_widgets,
        };

        let max_visible_rows = {
            let raw = self
                .fret
                .app
                .borrow()
                .config
                .get_str("completion.height")
                .trim()
                .to_owned();
            let viewport_h = f32::from(window.viewport_size().height);
            let max_px = if let Some(pct) = raw.strip_suffix('%').and_then(|s| s.trim().parse::<f32>().ok()) {
                (viewport_h * (pct.clamp(10.0, 95.0) / 100.0)).max(28.0)
            } else if let Some(px_val) = raw.strip_suffix("px").and_then(|s| s.trim().parse::<f32>().ok()) {
                px_val.max(28.0)
            } else if let Ok(px_val) = raw.parse::<f32>() {
                px_val.max(28.0)
            } else {
                12.0 * 28.0
            };
            ((max_px / 28.0).floor() as usize).clamp(1, 40)
        };
        let command_overlay = self.fret.command_field.as_ref().map(|field| CommandOverlayState {
            prefix: self.fret.command_prefix.clone(),
            prompt_hint: if self.fret.command_is_search {
                Some("Incremental search".to_owned())
            } else {
                None
            },
            field: field.clone(),
            query: field.read(cx).text.clone(),
            items: self.fret.completion_state.items.clone(),
            selected: self.fret.completion_state.selected.unwrap_or(0),
            multi_select: false,
            max_visible_rows,
            scroll_handle: self.fret.command_overlay_scroll.clone(),
            scroll_to_selected: self.fret.command_scroll_to_selected.replace(false),
        });

        let hint_badges = if self.fret.page_bridge.hints.is_active() {
            self.fret.page_bridge.hints.badges()
        } else {
            Vec::new()
        };
        let caret = if self.fret.page_bridge.caret.is_active() {
            self.fret
                .page_bridge
                .trees
                .tree(active_view)
                .map(|tree| self.fret.page_bridge.caret.overlay(tree))
        } else {
            None
        };

        let visible_views = self.visible_tab_views();
        let tab_bar_focus = self.fret.tab_bar_focus.snapshot(&visible_views);
        let extension_actions: Vec<ExtensionActionChip> = self
            .fret
            .extension_actions
            .iter()
            .filter(|action| !self.is_private || action.runs_in_private_windows)
            .map(|action| {
                let state = action.state_for_tab(active_view);
                ExtensionActionChip {
                    extension_id: action.extension_id.clone(),
                    display_name: action.display_name.clone(),
                    title: state.title.clone(),
                    icon: self.fret.extension_icon_cache.get(&action.extension_id).cloned(),
                    badge_text: state.badge_text.clone(),
                    badge_bg: state.badge_background_color,
                    badge_fg: state.badge_text_color,
                    enabled: state.enabled,
                    is_sidebar: action.is_sidebar,
                }
            })
            .collect();

        ChromeModel {
            config,
            mode: self.fret.modal.mode(),
            is_private: self.is_private,
            can_go_back: active_state.as_ref().is_some_and(|state| state.can_navigate_back),
            can_go_forward: active_state.as_ref().is_some_and(|state| state.can_navigate_forward),
            adblock_enabled,
            force_dark,
            workspaces: self.fret.workspaces.clone(),
            active_workspace_id: Some(self.fret.active_workspace_id),
            groups: self.fret.groups.clone(),
            tabs,
            extension_actions,
            tab_bar_focus,
            tab_bar_focus_handle: self.fret.tab_bar_focus_handle.clone(),
            tab_bar_scroll: Some(self.fret.tab_bar_scroll.clone()),
            workspace_bar_scroll: Some(self.fret.workspace_bar_scroll.clone()),
            favicon_cache: self.fret.favicon_cache.clone(),
            preview_cache: self.fret.preview_cache.clone(),
            location_field: self.omnibox_location_field(),
            location_bounds: Some(self.omnibox.location_bounds.clone()),
            split_root,
            active_view,
            page_bounds: None,
            statusbar,
            command_overlay,
            keyhint_prefix: self.fret.modal.pending_keypress_display(),
            keyhints: self.fret.modal.keyhint_entries().to_vec(),
            hint_badges,
            caret,
            floats: self.fret.floats.clone(),
            panels: self.fret.panels.clone(),
            select_overlay: self.fret.select_overlay.clone(),
            input_overlay: self.fret.input_overlay.clone(),
            input_field: self.fret.input_field.clone(),
            file_picker: self.fret.file_picker.clone(),
            context_menu: self.fret.context_menu.clone(),
            picker_overlay: self.fret.picker_overlay.clone(),
        }
    }
}

const TAB_GROUP_INPUT_ID: u64 = u64::MAX - 10;
const TAB_GROUP_ICON_INPUT_ID: u64 = u64::MAX - 11;
const GROUP_RENAME_INPUT_ID: u64 = u64::MAX - 12;
const GROUP_COLOR_INPUT_ID: u64 = u64::MAX - 13;
const WS_NEW_INPUT_ID: u64 = u64::MAX - 14;
const WS_RENAME_INPUT_ID: u64 = u64::MAX - 15;

fn default_workspace_name(id: u64) -> String {
    if id == 1 {
        "Default".to_owned()
    } else {
        format!("Workspace {id}")
    }
}
const WS_ICON_INPUT_ID: u64 = u64::MAX - 16;
const WS_COLOR_INPUT_ID: u64 = u64::MAX - 17;

fn parse_accent_color(raw: &str, theme: &crate::contract::ResolvedTheme) -> Option<u32> {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "accent" => return Some(theme.palette.accent),
        "blue" => return Some(theme.palette.blue),
        "green" => return Some(theme.palette.green),
        "yellow" => return Some(theme.palette.yellow),
        "orange" => return Some(theme.palette.orange),
        "red" => return Some(theme.palette.red),
        "fg" => return Some(theme.palette.fg),
        "muted" => return Some(theme.palette.muted),
        _ => {}
    }
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok().map(|rgb| (rgb << 8) | 0xff),
        8 => u32::from_str_radix(hex, 16).ok(),
        _ => None,
    }
}

/// Formats a GPUI keydown event into Ladybird's canonical WebExtension shortcut key
/// (alphabetically sorted modifiers such as `Ctrl+Shift+Y`), matching `web_extensions/commands.rs`.
fn canonical_extension_shortcut(event: &KeyDownEvent) -> Option<String> {
    let mods = &event.keystroke.modifiers;
    let mut modifiers = Vec::new();
    if mods.alt {
        modifiers.push("Alt");
    }
    if mods.control {
        modifiers.push("Ctrl");
    }
    if mods.shift {
        modifiers.push("Shift");
    }
    let key = event.keystroke.key.as_str();
    let canonical_key = match key {
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        "space" => "Space".to_owned(),
        "insert" => "Insert".to_owned(),
        "delete" => "Delete".to_owned(),
        "up" => "Up".to_owned(),
        "down" => "Down".to_owned(),
        "left" => "Left".to_owned(),
        "right" => "Right".to_owned(),
        "comma" | "," => "Comma".to_owned(),
        "period" | "." => "Period".to_owned(),
        k if k.len() == 1 && k.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) => k.to_ascii_uppercase(),
        k if k.starts_with('f') && k[1..].parse::<u8>().is_ok_and(|n| (1..=19).contains(&n)) => k.to_ascii_uppercase(),
        _ => return None,
    };
    if modifiers.is_empty() || modifiers.len() > 2 {
        return None;
    }
    modifiers.sort_unstable();
    let mut parts: Vec<String> = modifiers.into_iter().map(str::to_owned).collect();
    parts.push(canonical_key);
    Some(parts.join("+"))
}

impl Shell {
    pub(super) fn handle_extensions_event(
        &mut self,
        event: ExtensionsEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ExtensionsEvent::ShortcutsChanged {
                shortcuts,
                private_shortcuts,
            } => {
                self.fret.extension_shortcuts = shortcuts;
                self.fret.extension_private_shortcuts = private_shortcuts;
            }
            ExtensionsEvent::ActionsChanged { actions, .. } => {
                let mut icons = BTreeMap::new();
                for action in &actions {
                    if let Some(bitmap) = &action.state.icon
                        && let Some(image) = convert_favicon_to_render_image(bitmap)
                    {
                        icons.insert(action.extension_id.clone(), image);
                    }
                }
                self.fret.extension_icon_cache = icons;
                self.fret.extension_actions = actions;
                cx.notify();
            }
            ExtensionsEvent::PopupOpen {
                view,
                owner_view: _,
                extension_id,
                size,
            } => {
                let title = self
                    .fret
                    .extension_actions
                    .iter()
                    .find(|a| a.extension_id == extension_id)
                    .map_or_else(|| "Extension".to_owned(), |a| a.display_name.clone());
                let task = super::extension_popup::open_extension_popup(
                    self.hub.clone(),
                    self.uses_cpu_frames,
                    view,
                    title,
                    size,
                    cx,
                );
                cx.spawn(async move |_, _| {
                    if let Err(error) = task.await {
                        eprintln!("Could not open extension popup: {error:#}");
                    }
                })
                .detach();
            }
            ExtensionsEvent::PopupResize { .. }
            | ExtensionsEvent::PopupShow { .. }
            | ExtensionsEvent::PopupClose { .. } => {}
        }
    }
    /// Returns the views currently shown in the active workspace's tab bar in display order.
    pub(super) fn visible_tab_views(&self) -> Vec<ViewId> {
        let ws_id = self.fret.active_workspace_id;
        let mut pinned = Vec::new();
        let mut regular = Vec::new();
        for pane in &self.panes {
            if pane.workspace_id != ws_id || pane.split_clone_of.is_some() {
                continue;
            }
            if pane.is_pinned {
                pinned.push(pane.view);
                continue;
            }
            if let Some(group_id) = pane.group_id
                && self.fret.groups.iter().any(|g| g.id == group_id && g.collapsed)
            {
                continue;
            }
            regular.push(pane.view);
        }
        pinned.extend(regular);
        pinned
    }

    /// Focuses the tab bar for keyboard navigation and reveals it if hidden.
    pub(super) fn focus_tab_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_view = self.panes.get(self.active).map(|p| p.view);
        let visible = self.visible_tab_views();
        if !self.fret.tab_bar_focus.active {
            self.fret.tab_bar_focus.enter(active_view);
        }
        self.fret.tab_bar_focus.sync_with_visible(&visible, active_view);
        self.fret.tab_bar_hide_at = None;
        if let Some(cursor) = self.fret.tab_bar_focus.cursor_view {
            if let Some(pos) = visible.iter().position(|&v| v == cursor) {
                self.fret.tab_bar_scroll.scroll_to_item(pos);
            }
            self.ensure_preview_for_view(cursor, cx);
        }
        if let Some(handle) = self.fret.tab_bar_focus_handle.clone() {
            window.focus(&handle, cx);
        }
        self.sync_views(window);
        cx.notify();
    }

    /// Exits tab bar keyboard focus and hides an auto-shown bar if appropriate.
    pub(super) fn leave_tab_bar_focus(&mut self, focus_page: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fret.tab_bar_focus.active && !self.fret.tab_bar_hover_revealed {
            return;
        }
        self.fret.tab_bar_focus.leave();
        self.fret.tab_bar_hover_revealed = false;
        self.fret.tab_bar_hide_at = None;
        if focus_page && let Some(pane) = self.panes.get(self.active) {
            let focus = self.dialog_focus(pane.view, cx).unwrap_or_else(|| pane.focus.clone());
            window.focus(&focus, cx);
        }
        self.sync_views(window);
        cx.notify();
    }

    fn ensure_preview_for_view(&self, view: ViewId, cx: &mut Context<Self>) {
        let is_active = self.panes.get(self.active).is_some_and(|p| p.view == view);
        if !is_active && !self.fret.preview_cache.contains_key(&view) {
            self.capture_tab_preview(view, cx);
        }
    }

    /// Toggles the tab bar between shown and hidden, honoring the current rendered visibility.
    pub(super) fn toggle_tab_bar_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let configured = self.fret.app.borrow().config.tab_show();
        let effective_show = if self.fret.tab_bar_force_visible {
            TabShow::Always
        } else {
            configured
        };
        let real_count = self.panes.iter().filter(|p| p.split_clone_of.is_none()).count();
        let docked = !self.is_app_mode
            && effective_show != TabShow::Switching
            && chrome::should_show_tabs(
                effective_show,
                real_count,
                self.fret.compact,
                self.fret.is_switching_tabs,
                self.is_fullscreen(),
            );
        let overlay = !docked
            && (self.fret.tab_bar_focus.active
                || self.fret.tab_bar_hover_revealed
                || (effective_show == TabShow::Switching
                    && self.fret.is_switching_tabs
                    && !self.is_app_mode
                    && !self.is_fullscreen()));
        let is_showing = docked || overlay;
        if is_showing {
            self.fret.tab_bar_force_visible = false;
            self.fret.tab_bar_hover_revealed = false;
            self.fret.tab_bar_hide_at = None;
            self.fret.compact = configured != TabShow::Switching;
        } else {
            self.fret.compact = false;
            self.fret.tab_bar_force_visible = configured != TabShow::Always;
            self.fret.tab_bar_hover_revealed = false;
            self.fret.tab_bar_hide_at = None;
        }
        self.sync_views(window);
        cx.notify();
    }

    /// Reveals or schedules hiding the tab bar when `tabs.show` is `switching` and the pointer nears its edge.
    pub(super) fn update_tab_bar_hover(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_app_mode || self.is_fullscreen() {
            return;
        }
        let (edge_px, tab_position, tab_show, sidebar_width) = {
            let cfg = &self.fret.app.borrow().config;
            (
                cfg.get_int("tabs.show_edge_px").clamp(2, 100) as f32,
                cfg.tab_position(),
                cfg.tab_show(),
                cfg.tab_width() as f32,
            )
        };
        if tab_show != TabShow::Switching || self.fret.tab_bar_force_visible {
            if self.fret.tab_bar_hover_revealed {
                self.fret.tab_bar_hover_revealed = false;
                self.fret.tab_bar_hide_at = None;
                self.sync_views(window);
                cx.notify();
            }
            return;
        }
        if self.fret.tab_bar_focus.active {
            self.fret.tab_bar_hide_at = None;
            return;
        }
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);
        let x = f32::from(position.x);
        let y = f32::from(position.y);

        if !self.fret.tab_bar_hover_revealed {
            if is_pointer_near_tab_edge(tab_position, x, y, vw, vh, edge_px) {
                self.fret.tab_bar_hover_revealed = true;
                self.fret.tab_bar_hide_at = None;
                self.sync_views(window);
                cx.notify();
            }
            return;
        }

        let bar_extent = match tab_position {
            crate::contract::TabPosition::Left | crate::contract::TabPosition::Right => {
                chrome::effective_sidebar_target_width(sidebar_width, self.fret.sidebar_collapsed)
            }
            crate::contract::TabPosition::Top | crate::contract::TabPosition::Bottom => 36.0,
        };
        if is_pointer_in_tab_bar_zone(tab_position, x, y, vw, vh, bar_extent, 24.0) {
            self.fret.tab_bar_hide_at = None;
        } else if self.fret.tab_bar_hide_at.is_none() {
            let delay_ms = self
                .fret
                .app
                .borrow()
                .config
                .get_int("tabs.show_switching_delay")
                .max(0) as u64;
            self.fret.tab_bar_hide_at = Some(Instant::now() + Duration::from_millis(delay_ms));
        }
    }

    fn set_sidebar_collapsed(&mut self, collapsed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.fret.sidebar_collapsed == collapsed {
            return;
        }
        let now = Instant::now();
        let configured = self.fret.app.borrow().config.tab_width() as f32;
        let from = self
            .current_animated_sidebar_width(now)
            .unwrap_or_else(|| chrome::effective_sidebar_target_width(configured, self.fret.sidebar_collapsed));
        let to = chrome::effective_sidebar_target_width(configured, collapsed);
        self.fret.sidebar_collapsed = collapsed;
        self.fret.sidebar_width_anim = if (from - to).abs() > 0.5 {
            Some((from, to, now))
        } else {
            None
        };
        self.sync_views(window);
        cx.notify();
    }

    fn current_animated_sidebar_width(&self, now: Instant) -> Option<f32> {
        const DURATION_SECS: f32 = 0.18;
        let (from, to, started_at) = self.fret.sidebar_width_anim?;
        let t = (now.duration_since(started_at).as_secs_f32() / DURATION_SECS).clamp(0.0, 1.0);
        if t >= 1.0 {
            return None;
        }
        let eased = 1.0 - (1.0 - t).powi(3);
        Some(from + (to - from) * eased)
    }

    fn tab_bar_items(&self) -> Vec<TabBarItem> {
        let ws_id = self.fret.active_workspace_id;
        let mut items = Vec::new();
        let mut regular = Vec::new();
        for pane in &self.panes {
            if pane.workspace_id != ws_id || pane.split_clone_of.is_some() {
                continue;
            }
            if pane.is_pinned {
                items.push(TabBarItem::Tab(pane.view));
            } else {
                regular.push(pane);
            }
        }
        let mut seen_groups: HashSet<u64> = HashSet::new();
        for pane in regular {
            if let Some(group_id) = pane.group_id
                && let Some(group) = self.fret.groups.iter().find(|g| g.id == group_id)
            {
                if seen_groups.insert(group_id) {
                    items.push(TabBarItem::Group(group_id));
                }
                if group.collapsed {
                    continue;
                }
            }
            items.push(TabBarItem::Tab(pane.view));
        }
        items
    }

    fn focused_tab_group_id(&self) -> Option<u64> {
        if let Some(group_id) = self.fret.tab_bar_focus.focused_group_id {
            return Some(group_id);
        }
        let cursor = self.fret.tab_bar_focus.cursor_view?;
        let index = self.pane_of(cursor)?;
        self.panes[index].group_id
    }

    fn focused_or_active_tab_group_id(&self) -> Option<u64> {
        if self.fret.tab_bar_focus.active
            && let Some(group_id) = self.focused_tab_group_id()
        {
            return Some(group_id);
        }
        self.panes.get(self.active).and_then(|p| p.group_id)
    }

    fn tab_group_member_views(&self, group_id: u64) -> Vec<ViewId> {
        let ws_id = self.fret.active_workspace_id;
        self.panes
            .iter()
            .filter(|p| p.workspace_id == ws_id && p.split_clone_of.is_none() && p.group_id == Some(group_id))
            .map(|p| p.view)
            .collect()
    }

    /// Returns the views targeted by tab-bar actions: every member when a group header is focused,
    /// otherwise the selected range or focused tab.
    fn tab_bar_target_views(&self, visible: &[ViewId]) -> Vec<ViewId> {
        if let Some(group_id) = self.fret.tab_bar_focus.focused_group_id {
            self.tab_group_member_views(group_id)
        } else {
            self.fret.tab_bar_focus.selected_views(visible)
        }
    }

    fn move_tab_group_step(&mut self, group_id: u64, delta: isize, cx: &mut Context<Self>) {
        let ws_id = self.fret.active_workspace_id;
        let regular: Vec<(ViewId, Option<u64>)> = self
            .panes
            .iter()
            .filter(|p| p.workspace_id == ws_id && p.split_clone_of.is_none() && !p.is_pinned)
            .map(|p| (p.view, p.group_id))
            .collect();
        // Partition regular tabs into contiguous blocks: each distinct group or individual ungrouped tab.
        let mut blocks: Vec<(Option<u64>, Vec<ViewId>)> = Vec::new();
        for (view, gid) in regular {
            if let Some(gid) = gid {
                if let Some((_, views)) = blocks.iter_mut().find(|(id, _)| *id == Some(gid)) {
                    views.push(view);
                } else {
                    blocks.push((Some(gid), vec![view]));
                }
            } else {
                blocks.push((None, vec![view]));
            }
        }
        let Some(pos) = blocks.iter().position(|(id, _)| *id == Some(group_id)) else {
            return;
        };
        if delta < 0 {
            let dest = pos.saturating_sub(delta.unsigned_abs());
            if dest == pos {
                return;
            }
            if let Some(&target_view) = blocks[dest].1.first() {
                self.move_tab_group_before(group_id, target_view, cx);
            }
        } else if delta > 0 {
            if pos + 1 >= blocks.len() {
                return;
            }
            let dest = pos.saturating_add(delta as usize);
            let target_view = blocks.get(dest + 1).and_then(|b| b.1.first().copied());
            if let Some(target_view) = target_view {
                self.move_tab_group_before(group_id, target_view, cx);
            } else {
                // Move group after the last regular block in the active workspace.
                let active_view = self.panes.get(self.active).map(|p| p.view);
                let mut group_panes = Vec::new();
                let mut remaining = Vec::with_capacity(self.panes.len());
                for pane in self.panes.drain(..) {
                    if pane.workspace_id == ws_id
                        && pane.split_clone_of.is_none()
                        && pane.group_id == Some(group_id)
                    {
                        group_panes.push(pane);
                    } else {
                        remaining.push(pane);
                    }
                }
                let insert_at = remaining
                    .iter()
                    .rposition(|p| p.workspace_id == ws_id && p.split_clone_of.is_none())
                    .map_or(remaining.len(), |i| i + 1);
                for (offset, pane) in group_panes.into_iter().enumerate() {
                    remaining.insert(insert_at + offset, pane);
                }
                self.panes = remaining;
                if let Some(active) = active_view
                    && let Some(idx) = self.pane_of(active)
                {
                    self.active = idx;
                }
                cx.notify();
            }
        }
    }

    fn set_group_collapsed(&mut self, group_id: u64, collapsed: Option<bool>, cx: &mut Context<Self>) {
        let Some(group) = self.fret.groups.iter_mut().find(|g| g.id == group_id) else {
            return;
        };
        let next = collapsed.unwrap_or(!group.collapsed);
        if group.collapsed == next {
            return;
        }
        group.collapsed = next;
        if next {
            self.fret.tab_bar_focus.focus_item(TabBarItem::Group(group_id));
        } else if self.fret.sidebar_collapsed
            && let Some(first_member) = self
                .panes
                .iter()
                .find(|p| p.group_id == Some(group_id) && p.split_clone_of.is_none())
                .map(|p| p.view)
        {
            self.fret.tab_bar_focus.focus_item(TabBarItem::Tab(first_member));
        }
        cx.notify();
    }

    fn prompt_tab_group_icon(&mut self, group_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .fret
            .groups
            .iter()
            .find(|g| g.id == group_id)
            .and_then(|g| g.icon.clone())
            .unwrap_or_default();
        self.fret.pending_icon_group_id = Some(group_id);
        self.open_simple_input_prompt(TAB_GROUP_ICON_INPUT_ID, "Set tab group icon (blank for initial):", current, window, cx);
    }

    fn prompt_tab_group_rename(&mut self, group_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .fret
            .groups
            .iter()
            .find(|g| g.id == group_id)
            .map(|g| g.name.clone())
            .unwrap_or_default();
        self.fret.pending_group_rename_id = Some(group_id);
        self.open_simple_input_prompt(GROUP_RENAME_INPUT_ID, "Rename tab group:", current, window, cx);
    }

    fn prompt_tab_group_color(&mut self, group_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let theme_accent = self.fret.app.borrow().config.theme().accent;
        let current = self
            .fret
            .groups
            .iter()
            .find(|g| g.id == group_id)
            .map(|g| {
                let accent = if g.accent != 0 { g.accent } else { theme_accent };
                format!("#{:06x}", accent >> 8)
            })
            .unwrap_or_default();
        self.fret.pending_group_color_id = Some(group_id);
        self.open_simple_input_prompt(
            GROUP_COLOR_INPUT_ID,
            "Tab group color (#rrggbb or blue/green/yellow/orange/red/accent):",
            current,
            window,
            cx,
        );
    }

    fn prompt_new_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_simple_input_prompt(
            WS_NEW_INPUT_ID,
            "New workspace (blank for default name):",
            String::new(),
            window,
            cx,
        );
    }

    fn create_workspace_with_name(&mut self, raw_name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let next_id = self.fret.workspaces.iter().map(|ws| ws.id).max().unwrap_or(0) + 1;
        let trimmed = raw_name.trim();
        let ws_name = if trimmed.is_empty() {
            default_workspace_name(next_id)
        } else {
            trimmed.to_owned()
        };
        let palette = self.fret.app.borrow().config.theme().palette;
        let accents = [
            palette.accent,
            palette.blue,
            palette.green,
            palette.yellow,
            palette.orange,
            palette.red,
        ];
        let accent = accents[(next_id as usize - 1) % accents.len()];
        self.fret.workspaces.push(WorkspaceInfo {
            id: next_id,
            name: ws_name,
            icon: next_id.to_string(),
            accent,
        });
        self.fret.active_workspace_id = next_id;
        if let Some(pos) = self.fret.workspaces.iter().position(|w| w.id == next_id) {
            self.fret.workspace_bar_scroll.scroll_to_item(pos);
        }
        // New workspaces always open with `url.start_pages` (falling back to default page, then blank).
        let start_urls: Vec<String> = {
            let app = self.fret.app.borrow();
            let pages = app.config.start_pages();
            if !pages.is_empty() {
                pages.to_vec()
            } else {
                let default = app.config.default_page().to_owned();
                if default.is_empty() {
                    vec![super::BLANK_PAGE.to_owned()]
                } else {
                    vec![default]
                }
            }
        };
        let openings: Vec<Opening> = start_urls.into_iter().map(Opening::Url).collect();
        self.open_tabs(openings, true, window, cx);
        cx.notify();
    }

    fn move_tab_group_before(&mut self, group_id: u64, target_view: ViewId, cx: &mut Context<Self>) {
        let active_view = self.panes.get(self.active).map(|p| p.view);
        if self.panes.iter().any(|p| p.view == target_view && p.group_id == Some(group_id)) {
            return;
        }
        let mut group_panes = Vec::new();
        let mut remaining = Vec::with_capacity(self.panes.len());
        for pane in self.panes.drain(..) {
            if pane.group_id == Some(group_id) && pane.split_clone_of.is_none() {
                group_panes.push(pane);
            } else {
                remaining.push(pane);
            }
        }
        if group_panes.is_empty() {
            self.panes = remaining;
            return;
        }
        let insert_at = remaining
            .iter()
            .position(|p| p.view == target_view)
            .unwrap_or(remaining.len());
        for (offset, pane) in group_panes.into_iter().enumerate() {
            remaining.insert(insert_at + offset, pane);
        }
        self.panes = remaining;
        if let Some(active) = active_view
            && let Some(idx) = self.pane_of(active)
        {
            self.active = idx;
        }
        cx.notify();
    }

    fn open_icon_picker(&mut self, target: PickerTarget, title: &str, cx: &mut Context<Self>) {
        const ICONS: &[&str] = &[
            "🏠", "🌐", "💻", "⚡", "📚", "💼", "📁", "⭐", "🎵", "✉️", "💬", "🎮", "📷", "🔍", "🎨", "❤️",
            "🧭", "🔒", "🔧", "☕", "✈️", "☁️", "🔥", "🛡️", "🧪", "🗂️", "🌿", "📌", "🎯", "🧠",
        ];
        self.fret.picker_overlay = Some(ChromePickerOverlay {
            target,
            title: title.to_owned(),
            position: self.fret.last_menu_position,
            current_color: 0,
            colors: Vec::new(),
            icons: ICONS.to_vec(),
        });
        cx.notify();
    }

    fn open_color_picker(&mut self, target: PickerTarget, title: &str, current: u32, cx: &mut Context<Self>) {
        let palette = self.fret.app.borrow().config.theme().palette;
        let colors = vec![
            ("accent", palette.accent),
            ("blue", palette.blue),
            ("green", palette.green),
            ("yellow", palette.yellow),
            ("orange", palette.orange),
            ("red", palette.red),
            ("teal", 0x2aa1_98ff),
            ("sky", 0x56b6_c2ff),
            ("indigo", 0x6c71_c4ff),
            ("purple", 0x9b72_cfff),
            ("pink", 0xd336_82ff),
            ("rose", 0xe06c_75ff),
            ("lime", 0x98c3_79ff),
            ("amber", 0xe5a0_0dff),
            ("coral", 0xe07a_5fff),
            ("slate", 0x7f8c_9aff),
            ("sand", 0xc9a8_7cff),
            ("muted", palette.muted),
        ];
        self.fret.picker_overlay = Some(ChromePickerOverlay {
            target,
            title: title.to_owned(),
            position: self.fret.last_menu_position,
            current_color: current,
            colors,
            icons: Vec::new(),
        });
        cx.notify();
    }

    fn prompt_workspace_rename(&mut self, ws_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .fret
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .map(|w| w.name.clone())
            .unwrap_or_default();
        self.fret.pending_ws_rename_id = Some(ws_id);
        self.open_simple_input_prompt(
            WS_RENAME_INPUT_ID,
            "Rename workspace (blank for default):",
            current,
            window,
            cx,
        );
    }

    fn prompt_workspace_icon(&mut self, ws_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .fret
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .map(|w| w.icon.clone())
            .unwrap_or_default();
        self.fret.pending_ws_icon_id = Some(ws_id);
        self.open_simple_input_prompt(
            WS_ICON_INPUT_ID,
            "Workspace icon (emoji or text, blank for number):",
            current,
            window,
            cx,
        );
    }

    fn prompt_workspace_color(&mut self, ws_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let theme_accent = self.fret.app.borrow().config.theme().accent;
        let current = self
            .fret
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .map(|w| {
                let accent = if w.accent != 0 { w.accent } else { theme_accent };
                format!("#{:06x}", accent >> 8)
            })
            .unwrap_or_default();
        self.fret.pending_ws_color_id = Some(ws_id);
        self.open_simple_input_prompt(
            WS_COLOR_INPUT_ID,
            "Workspace color (#rrggbb or blue/green/yellow/orange/red/accent):",
            current,
            window,
            cx,
        );
    }

    fn open_simple_input_prompt(
        &mut self,
        id: u64,
        prompt: &str,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
        let field = cx.new(|cx| {
            let mut f = TextField::new(initial.clone(), cx);
            f.set_theme_colors(&theme);
            f
        });
        let focus = field.read(cx).focus.clone();
        window.focus(&focus, cx);
        self.fret.input_field = Some(field);
        self.fret.input_overlay = Some(InputOverlay {
            id,
            prompt: prompt.to_owned(),
            text: initial,
            secret: false,
        });
        self.sync_views(window);
        cx.notify();
    }

    fn select_on_remove_target(
        &self,
        start_pos: usize,
        real_indices: &[usize],
        remaining: &[usize],
    ) -> Option<usize> {
        if remaining.is_empty() {
            return None;
        }
        let choice = self
            .fret
            .app
            .borrow()
            .config
            .get_str("tabs.select_on_remove")
            .to_owned();
        match choice.as_str() {
            "prev" => real_indices[..start_pos]
                .iter()
                .rev()
                .copied()
                .find(|idx| remaining.contains(idx))
                .or_else(|| remaining.first().copied()),
            "last-used" => remaining
                .iter()
                .copied()
                .max_by_key(|&idx| self.panes[idx].last_used),
            _ => real_indices[start_pos..]
                .iter()
                .copied()
                .find(|idx| remaining.contains(idx))
                .or_else(|| remaining.last().copied()),
        }
    }

    fn unload_tabs_by_views(
        &mut self,
        target_views: &[ViewId],
        warn_if_only_active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target_views.is_empty() {
            return;
        }
        let active_view = self.panes.get(self.active).map(|p| p.view);
        if active_view.is_some_and(|v| target_views.contains(&v)) {
            let real_indices = self.real_tab_indices();
            let start_pos = real_indices
                .iter()
                .position(|&idx| target_views.contains(&self.panes[idx].view))
                .unwrap_or(0);
            let remaining: Vec<usize> = real_indices
                .iter()
                .copied()
                .filter(|&idx| !target_views.contains(&self.panes[idx].view))
                .collect();
            if let Some(next_active) = self.select_on_remove_target(start_pos, &real_indices, &remaining) {
                self.select_tab(next_active, window, cx);
            } else {
                let others: Vec<ViewId> = target_views
                    .iter()
                    .copied()
                    .filter(|&v| Some(v) != active_view)
                    .collect();
                if others.is_empty() {
                    if warn_if_only_active {
                        self.push_status_message(MessageLevel::Info, "tabs", "Cannot unload the active tab");
                    }
                    return;
                }
                for view in others {
                    if let Some(index) = self.pane_of(view) {
                        self.unload_tab_at(index, false);
                    }
                }
                return;
            }
        }
        for &view in target_views {
            if let Some(index) = self.pane_of(view) {
                self.unload_tab_at(index, false);
            }
        }
    }

    fn unload_tab_at(&mut self, index: usize, warn_on_active: bool) {
        let Some(pane) = self.panes.get(index) else {
            return;
        };
        if index == self.active {
            if warn_on_active {
                self.push_status_message(MessageLevel::Info, "tabs", "Cannot unload the active tab");
            }
            return;
        }
        if pane.is_unloaded || pane.is_playing_audio {
            return;
        }
        let view = pane.view;
        self.hub.unload_view(view);
        if let Some(pane) = self.panes.get_mut(index) {
            pane.is_unloaded = true;
            pane.memory_bytes = None;
        }
    }

    fn move_tab_bar_cursor(&mut self, delta: isize, wrap: bool, cx: &mut Context<Self>) {
        let items = self.tab_bar_items();
        if items.is_empty() {
            return;
        }
        let current = self
            .fret
            .tab_bar_focus
            .focused_item()
            .and_then(|item| items.iter().position(|&entry| entry == item))
            .unwrap_or(0);
        let next = move_cursor_index(current, delta, items.len(), wrap);
        let item = items[next];
        self.fret.tab_bar_focus.focus_item(item);
        self.fret.tab_bar_scroll.scroll_to_item(next);
        if let TabBarItem::Tab(view) = item {
            self.ensure_preview_for_view(view, cx);
        }
        cx.notify();
    }

    fn reorder_focused_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(group_id) = self.fret.tab_bar_focus.focused_group_id {
            self.move_tab_group_step(group_id, delta, cx);
            let items = self.tab_bar_items();
            if let Some(pos) = items.iter().position(|&i| i == TabBarItem::Group(group_id)) {
                self.fret.tab_bar_scroll.scroll_to_item(pos);
            }
            return;
        }
        let Some(cursor_view) = self.fret.tab_bar_focus.cursor_view else {
            return;
        };
        let Some(from_idx) = self.pane_of(cursor_view) else {
            return;
        };
        let visible = self.visible_tab_views();
        let selected = if self.fret.tab_bar_focus.selection_anchor.is_some() {
            self.fret.tab_bar_focus.selected_views(&visible)
        } else {
            Vec::new()
        };
        if selected.len() > 1 {
            self.move_tabs_block(&selected, &visible, delta, cx);
            if let Some(pos) = self.visible_tab_views().iter().position(|&v| v == cursor_view) {
                self.fret.tab_bar_scroll.scroll_to_item(pos);
            }
            return;
        }
        let to_idx = if let Some(cur_pos) = visible.iter().position(|&v| v == cursor_view) {
            let last_vis = visible.len().saturating_sub(1);
            let target_pos = (cur_pos as isize + delta).clamp(0, last_vis as isize) as usize;
            if target_pos == cur_pos {
                return;
            }
            let Some(target_idx) = self.pane_of(visible[target_pos]) else {
                return;
            };
            target_idx
        } else {
            let last = self.panes.len().saturating_sub(1);
            (from_idx as isize + delta).clamp(0, last as isize) as usize
        };
        if to_idx == from_idx {
            return;
        }
        self.move_tab(cursor_view, to_idx, cx);
        let visible = self.visible_tab_views();
        if let Some(pos) = visible.iter().position(|&v| v == cursor_view) {
            self.fret.tab_bar_scroll.scroll_to_item(pos);
        }
    }

    fn move_tabs_block(
        &mut self,
        selected: &[ViewId],
        visible: &[ViewId],
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let positions: Vec<usize> = visible
            .iter()
            .enumerate()
            .filter_map(|(pos, view)| selected.contains(view).then_some(pos))
            .collect();
        let (Some(&first_pos), Some(&last_pos)) = (positions.first(), positions.last()) else {
            return;
        };
        let Some((anchor_pos, insert_after)) =
            chrome::block_move_anchor(visible.len(), first_pos, last_pos, delta)
        else {
            return;
        };
        let anchor_view = visible[anchor_pos];
        let active_view = self.panes.get(self.active).map(|p| p.view);
        self.grab = None;

        let mut moving = Vec::with_capacity(selected.len());
        let mut remaining = Vec::with_capacity(self.panes.len());
        for pane in self.panes.drain(..) {
            if selected.contains(&pane.view) {
                moving.push(pane);
            } else {
                remaining.push(pane);
            }
        }
        let Some(anchor_idx) = remaining.iter().position(|p| p.view == anchor_view) else {
            remaining.extend(moving);
            self.panes = remaining;
            return;
        };
        let insert_at = if insert_after { anchor_idx + 1 } else { anchor_idx };
        for (offset, pane) in moving.into_iter().enumerate() {
            remaining.insert(insert_at + offset, pane);
        }
        self.panes = remaining;
        if let Some(active) = active_view
            && let Some(idx) = self.pane_of(active)
        {
            self.active = idx;
        }
        cx.notify();
    }

    fn resolve_workspace_id(&self, target: &str) -> Option<u64> {
        let trimmed = target.trim();
        if let Ok(num) = trimmed.parse::<usize>() {
            if num >= 1
                && let Some(ws) = self.fret.workspaces.get(num - 1)
            {
                return Some(ws.id);
            }
            return self
                .fret
                .workspaces
                .iter()
                .find(|ws| ws.id == num as u64)
                .map(|ws| ws.id);
        }
        self.fret
            .workspaces
            .iter()
            .find(|ws| ws.name.eq_ignore_ascii_case(trimmed))
            .map(|ws| ws.id)
    }

    pub(super) fn prune_empty_tab_groups(&mut self) {
        let used: HashSet<u64> = self.panes.iter().filter_map(|p| p.group_id).collect();
        self.fret.groups.retain(|g| used.contains(&g.id));
    }

    fn remove_tabs_from_groups(&mut self, views: &[ViewId]) {
        if views.is_empty() {
            return;
        }
        let targets: HashSet<usize> = views.iter().filter_map(|&v| self.pane_of(v)).collect();
        if targets.is_empty() {
            return;
        }
        let active_view = self.panes.get(self.active).map(|p| p.view);
        let slots = self.tab_group_slots();
        let order = super::pane::ungrouped_pane_order(&slots, &targets);
        let mut by_old_idx: Vec<_> = self.panes.drain(..).map(Some).collect();
        for idx in order {
            let mut pane = by_old_idx[idx].take().unwrap();
            if targets.contains(&idx) {
                pane.group_id = None;
            }
            self.panes.push(pane);
        }
        self.prune_empty_tab_groups();
        if let Some(active) = active_view
            && let Some(idx) = self.pane_of(active)
        {
            self.active = idx;
        }
    }

    fn prompt_new_tab_group(&mut self, views: Vec<ViewId>, window: &mut Window, cx: &mut Context<Self>) {
        if views.is_empty() {
            return;
        }
        self.fret.pending_group_views = Some(views);
        let theme = {
            let base = self.fret.app.borrow().config.theme();
            if self.is_private {
                base.with_private_tint()
            } else {
                base
            }
        };
        let field = cx.new(|cx| {
            let mut f = TextField::new(String::new(), cx);
            f.set_theme_colors(&theme);
            f
        });
        let focus = field.read(cx).focus.clone();
        window.focus(&focus, cx);
        self.fret.input_field = Some(field);
        self.fret.input_overlay = Some(InputOverlay {
            id: TAB_GROUP_INPUT_ID,
            prompt: "Join tabs into group (blank for default name):".to_owned(),
            text: String::new(),
            secret: false,
        });
        self.sync_views(window);
        cx.notify();
    }

    fn create_tab_group_with_name(&mut self, views: &[ViewId], raw_name: &str, cx: &mut Context<Self>) {
        if views.is_empty() {
            return;
        }
        let next_id = self.fret.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
        let name = {
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                format!("Group {next_id}")
            } else {
                trimmed.to_owned()
            }
        };
        let palette = self.fret.app.borrow().config.theme().palette;
        let accents = [
            palette.accent,
            palette.green,
            palette.yellow,
            palette.blue,
            palette.orange,
            palette.red,
        ];
        let accent = accents[(next_id as usize - 1) % accents.len()];
        self.fret.groups.push(TabGroupInfo {
            id: next_id,
            name,
            icon: None,
            accent,
            collapsed: false,
        });
        for pane in &mut self.panes {
            if views.contains(&pane.view) {
                pane.group_id = Some(next_id);
            }
        }
        self.prune_empty_tab_groups();
        self.fret.tab_bar_focus.cancel_caret();
        cx.notify();
    }

    fn move_tabs_to_new_window(&mut self, views: Vec<ViewId>, window: &mut Window, cx: &mut Context<Self>) {
        let mut unique = Vec::new();
        for view in views {
            if self.pane_of(view).is_some() && !unique.contains(&view) {
                unique.push(view);
            }
        }
        if unique.is_empty() {
            return;
        }
        if unique.len() >= self.panes.len() {
            self.push_status_message(MessageLevel::Warning, "tabs", "Cannot move every tab out of the window");
            cx.notify();
            return;
        }
        self.finish_composition();
        self.grab = None;
        let active_view = self.panes.get(self.active).map(|p| p.view);
        let mut transferred = Vec::with_capacity(unique.len());
        let mut indices: Vec<usize> = unique.iter().filter_map(|&v| self.pane_of(v)).collect();
        indices.sort_unstable();
        for idx in indices.into_iter().rev() {
            let pane = self.panes.remove(idx);
            self.fret.pane_rects.remove(&pane.view);
            self.fret.split_root = self
                .fret
                .split_root
                .take()
                .and_then(|root| chrome::close_pane(root, pane.view));
            transferred.push(super::tabs::TransferredTab {
                view: pane.view,
                state: pane.state,
                is_pinned: pane.is_pinned,
                is_muted: pane.is_muted,
                is_playing_audio: pane.is_playing_audio,
                memory_bytes: pane.memory_bytes,
                is_unloaded: pane.is_unloaded,
                favicon: self.fret.favicon_cache.remove(&pane.view),
            });
        }
        transferred.reverse();
        if let Some(active_view) = active_view {
            self.active = self.pane_of(active_view).unwrap_or(0);
        } else {
            self.active = 0;
        }
        self.active = self.active.min(self.panes.len().saturating_sub(1));
        self.prune_empty_tab_groups();
        let visible = self.visible_tab_views();
        let fallback = self.panes.get(self.active).map(|p| p.view);
        self.fret.tab_bar_focus.cancel_caret();
        self.fret.tab_bar_focus.sync_with_visible(&visible, fallback);

        let task = super::tabs::open_window_with_views(
            self.hub.clone(),
            self.uses_cpu_frames,
            self.is_private,
            transferred,
            cx,
        );
        cx.spawn(async move |_, _| {
            if let Err(error) = task.await {
                eprintln!("Could not move tabs to a new window: {error:#}");
            }
        })
        .detach();
        self.sync_views(window);
        cx.notify();
    }

    fn detach_tab_for_transfer(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(super::tabs::TransferredTab, bool)> {
        if index >= self.panes.len() {
            return None;
        }
        self.finish_composition();
        self.grab = None;
        let active_view = self.panes.get(self.active).map(|p| p.view);
        let pane = self.panes.remove(index);
        self.fret.pane_rects.remove(&pane.view);
        self.fret.split_root = self
            .fret
            .split_root
            .take()
            .and_then(|root| chrome::close_pane(root, pane.view));
        self.is_split = self
            .fret
            .split_root
            .as_ref()
            .is_some_and(|root| chrome::leaf_count(root) > 1);
        let transferred = super::tabs::TransferredTab {
            view: pane.view,
            state: pane.state,
            is_pinned: pane.is_pinned,
            is_muted: pane.is_muted,
            is_playing_audio: pane.is_playing_audio,
            memory_bytes: pane.memory_bytes,
            is_unloaded: pane.is_unloaded,
            favicon: self.fret.favicon_cache.remove(&pane.view),
        };
        let is_empty = self.panes.is_empty();
        if !is_empty {
            self.active = active_view
                .and_then(|v| self.pane_of(v))
                .unwrap_or_else(|| index.min(self.panes.len().saturating_sub(1)));
            self.prune_empty_tab_groups();
            let visible = self.visible_tab_views();
            let fallback = self.panes.get(self.active).map(|p| p.view);
            self.fret.tab_bar_focus.cancel_caret();
            self.fret.tab_bar_focus.sync_with_visible(&visible, fallback);
            window.focus(&self.panes[self.active].focus, cx);
            self.sync_views(window);
            cx.notify();
        }
        Some((transferred, is_empty))
    }

    fn receive_transferred_tab(
        &mut self,
        tab: super::tabs::TransferredTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let idx = self.adopt_tab(tab.view, tab.state, self.panes.len(), cx)?;
        if let Some(pane) = self.panes.get_mut(idx) {
            pane.is_pinned = tab.is_pinned;
            pane.is_muted = tab.is_muted;
            pane.is_playing_audio = tab.is_playing_audio;
            pane.memory_bytes = tab.memory_bytes;
            pane.is_unloaded = tab.is_unloaded;
        }
        if let Some(favicon) = tab.favicon {
            self.fret.favicon_cache.insert(tab.view, favicon);
        }
        self.select_tab(idx, window, cx);
        window.activate_window();
        cx.notify();
        Ok(())
    }

    fn give_tab_to_window(&mut self, source_index: usize, target_window_id: u64, cx: &mut Context<Self>) {
        if target_window_id == self.window_id {
            self.push_status_message(MessageLevel::Info, "tabs", "Tab is already in this window");
            cx.notify();
            return;
        }
        let source_gpui_id = self.gpui_window_id;
        let source_window_id = self.window_id;
        cx.spawn(async move |this, cx| {
            let resolved = cx.update(|cx| {
                let handles = super::tabs::window_handles(cx);
                let source = handles
                    .iter()
                    .copied()
                    .find(|h| Some(h.window_id()) == source_gpui_id || h.read(cx).is_ok_and(|s| s.window_id == source_window_id));
                let target = handles
                    .into_iter()
                    .find(|h| Some(h.window_id()) != source_gpui_id && h.read(cx).is_ok_and(|s| s.window_id == target_window_id));
                (source, target)
            });
            let (Some(source), Some(target)) = resolved else {
                let _ = this.update(cx, |shell, cx| {
                    shell.push_status_message(MessageLevel::Error, "tabs", format!("No window {target_window_id}"));
                    cx.notify();
                });
                return;
            };
            let detached = source
                .update(cx, |shell, window, cx| shell.detach_tab_for_transfer(source_index, window, cx))
                .ok()
                .flatten();
            let Some((tab, source_is_empty)) = detached else {
                return;
            };
            if let Ok(Err(error)) = target.update(cx, |shell, window, cx| shell.receive_transferred_tab(tab, window, cx)) {
                eprintln!("Could not give tab to window {target_window_id}: {error:#}");
            }
            if source_is_empty {
                let _ = source.update(cx, |shell, window, cx| shell.close_window(window, cx));
            }
        })
        .detach();
    }

    fn take_tab_from_other_window(&mut self, target: &str, cx: &mut Context<Self>) {
        let query = target.trim().to_owned();
        if query.is_empty() {
            return;
        }
        let dest_gpui_id = self.gpui_window_id;
        let dest_window_id = self.window_id;
        cx.spawn(async move |this, cx| {
            let resolved = cx.update(|cx| {
                let handles = super::tabs::window_handles(cx);
                let dest = handles
                    .iter()
                    .copied()
                    .find(|h| Some(h.window_id()) == dest_gpui_id || h.read(cx).is_ok_and(|s| s.window_id == dest_window_id));
                let mut found: Option<(gpui::WindowHandle<Shell>, usize)> = None;
                if let Some((win_raw, tab_raw)) = query.split_once('/')
                    && let (Ok(win_id), Ok(tab_num)) = (win_raw.trim().parse::<u64>(), tab_raw.trim().parse::<usize>())
                    && tab_num >= 1
                {
                    for h in &handles {
                        if Some(h.window_id()) == dest_gpui_id {
                            continue;
                        }
                        if h.read(cx)
                            .is_ok_and(|s| s.window_id == win_id && tab_num <= s.panes.len())
                        {
                            found = Some((*h, tab_num - 1));
                            break;
                        }
                    }
                } else if let Ok(win_id) = query.parse::<u64>() {
                    for h in &handles {
                        if Some(h.window_id()) == dest_gpui_id {
                            continue;
                        }
                        if let Ok(s) = h.read(cx)
                            && s.window_id == win_id
                            && !s.panes.is_empty()
                        {
                            found = Some((*h, s.active));
                            break;
                        }
                    }
                } else {
                    let mut best: Option<(i32, gpui::WindowHandle<Shell>, usize)> = None;
                    for h in &handles {
                        if Some(h.window_id()) == dest_gpui_id {
                            continue;
                        }
                        let Ok(s) = h.read(cx) else {
                            continue;
                        };
                        for (idx, pane) in s.panes.iter().enumerate() {
                            let label = format!("{}/{} {}", s.window_id, idx + 1, pane.state.title);
                            let score = fzf_score(&query, &label)
                                .into_iter()
                                .chain(fzf_score(&query, &pane.state.url))
                                .max();
                            if let Some(score) = score
                                && best.as_ref().is_none_or(|(b, _, _)| score > *b)
                            {
                                best = Some((score, *h, idx));
                            }
                        }
                    }
                    found = best.map(|(_, h, idx)| (h, idx));
                }
                (dest, found)
            });
            let (Some(dest), Some((source, source_index))) = resolved else {
                let _ = this.update(cx, |shell, cx| {
                    shell.push_status_message(
                        MessageLevel::Warning,
                        "tabs",
                        format!("No matching tab in other windows for '{query}'"),
                    );
                    cx.notify();
                });
                return;
            };
            let detached = source
                .update(cx, |shell, window, cx| shell.detach_tab_for_transfer(source_index, window, cx))
                .ok()
                .flatten();
            let Some((tab, source_is_empty)) = detached else {
                return;
            };
            if let Ok(Err(error)) = dest.update(cx, |shell, window, cx| shell.receive_transferred_tab(tab, window, cx)) {
                eprintln!("Could not take tab into window {dest_window_id}: {error:#}");
            }
            if source_is_empty {
                let _ = source.update(cx, |shell, window, cx| shell.close_window(window, cx));
            }
        })
        .detach();
    }

    /// Handles keyboard input while the tab bar is focused.
    pub(super) fn handle_tab_bar_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.fret.tab_bar_focus.active || self.overlay_has_keyboard() || self.omnibox_has_keyboard() {
            return;
        }
        // Let an in-progress main-window key chord (such as `w...` or `t...`) finish before
        // tab-bar bindings intercept its following key.
        if !self.fret.modal.pending_keypress_display().is_empty() {
            if !self.handle_modal_key_down(self.active, event, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        let is_shift = mods.shift || (key.len() == 1 && key.chars().next().is_some_and(|c| c.is_ascii_uppercase()));
        let key_lower = key.to_ascii_lowercase();
        let visible = self.visible_tab_views();
        let items = self.tab_bar_items();
        let active_view = self.panes.get(self.active).map(|p| p.view);
        self.fret.tab_bar_focus.sync_with_items(&items, active_view);
        let wrap = self.fret.app.borrow().config.get_bool("tabs.wrap");

        if mods.control {
            self.fret.tab_bar_focus.pending_g = false;
            self.fret.tab_bar_focus.pending_z = false;
            self.fret.tab_bar_focus.pending_count = None;
            match key_lower.as_str() {
                "d" => {
                    let step = half_page_step(items.len()) as isize;
                    self.move_tab_bar_cursor(step, false, cx);
                    cx.stop_propagation();
                    return;
                }
                "u" => {
                    let step = half_page_step(items.len()) as isize;
                    self.move_tab_bar_cursor(-step, false, cx);
                    cx.stop_propagation();
                    return;
                }
                "e" if is_shift => {
                    self.leave_tab_bar_focus(true, window, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
            if !self.handle_modal_key_down(self.active, event, window, cx) {
                cx.stop_propagation();
            }
            return;
        }

        if mods.alt || mods.platform {
            self.fret.tab_bar_focus.pending_g = false;
            self.fret.tab_bar_focus.pending_z = false;
            self.fret.tab_bar_focus.pending_count = None;
            if !self.handle_modal_key_down(self.active, event, window, cx) {
                cx.stop_propagation();
            }
            return;
        }

        if self.fret.tab_bar_focus.pending_z {
            self.fret.tab_bar_focus.pending_z = false;
            self.fret.tab_bar_focus.pending_count = None;
            if let Some(group_id) = self.focused_tab_group_id() {
                match (key_lower.as_str(), is_shift) {
                    ("c", false) => self.set_group_collapsed(group_id, Some(true), cx),
                    ("o", false) => self.set_group_collapsed(group_id, Some(false), cx),
                    ("a", false) => self.set_group_collapsed(group_id, None, cx),
                    _ => {}
                }
            }
            cx.stop_propagation();
            return;
        }

        if key_lower == "z" && !is_shift && !mods.alt {
            self.fret.tab_bar_focus.pending_g = false;
            self.fret.tab_bar_focus.pending_count = None;
            self.fret.tab_bar_focus.pending_z = true;
            cx.stop_propagation();
            return;
        }

        if !mods.alt
            && !is_shift
            && key.len() == 1
            && let Some(ch) = key.chars().next()
            && (('1'..='9').contains(&ch) || (ch == '0' && self.fret.tab_bar_focus.pending_count.is_some()))
        {
            let digit = (ch as u8 - b'0') as usize;
            let next = self
                .fret
                .tab_bar_focus
                .pending_count
                .unwrap_or(0)
                .saturating_mul(10)
                .saturating_add(digit);
            self.fret.tab_bar_focus.pending_count = Some(next);
            cx.stop_propagation();
            return;
        }

        if key_lower == "g" && !is_shift {
            self.fret.tab_bar_focus.pending_count = None;
            if self.fret.tab_bar_focus.pending_g {
                self.fret.tab_bar_focus.pending_g = false;
                if let Some(&first) = items.first() {
                    self.fret.tab_bar_focus.focus_item(first);
                    self.fret.tab_bar_scroll.scroll_to_item(0);
                    if let TabBarItem::Tab(view) = first {
                        self.ensure_preview_for_view(view, cx);
                    }
                    cx.notify();
                }
            } else {
                self.fret.tab_bar_focus.pending_g = true;
            }
            cx.stop_propagation();
            return;
        }
        self.fret.tab_bar_focus.pending_g = false;
        let pending_count = self.fret.tab_bar_focus.pending_count.take();
        let count = pending_count.unwrap_or(1).max(1) as isize;

        match (key_lower.as_str(), is_shift) {
            ("j", false) | ("down", _) | ("l", false) | ("right", _) => {
                self.move_tab_bar_cursor(count, wrap, cx);
                cx.stop_propagation();
            }
            ("k", false) | ("up", _) | ("h", false) | ("left", _) => {
                self.move_tab_bar_cursor(-count, wrap, cx);
                cx.stop_propagation();
            }
            ("j", true) => {
                self.reorder_focused_tab(count, cx);
                cx.stop_propagation();
            }
            ("k", true) => {
                self.reorder_focused_tab(-count, cx);
                cx.stop_propagation();
            }
            ("g", true) => {
                if !items.is_empty() {
                    let target_item = match pending_count {
                        Some(n) => {
                            let wanted = n.saturating_sub(1);
                            let numbered = self.real_tab_numbers();
                            numbered
                                .iter()
                                .find(|&&(_, num)| num == wanted)
                                .map(|&(view, _)| {
                                    if items.contains(&TabBarItem::Tab(view)) {
                                        TabBarItem::Tab(view)
                                    } else if let Some(idx) = self.pane_of(view)
                                        && let Some(gid) = self.panes[idx].group_id
                                    {
                                        TabBarItem::Group(gid)
                                    } else {
                                        *items.last().unwrap()
                                    }
                                })
                                .unwrap_or_else(|| *items.last().unwrap())
                        }
                        None => *items.last().unwrap(),
                    };
                    if let Some(pos) = items.iter().position(|&item| item == target_item) {
                        self.fret.tab_bar_focus.focus_item(target_item);
                        self.fret.tab_bar_scroll.scroll_to_item(pos);
                        if let TabBarItem::Tab(view) = target_item {
                            self.ensure_preview_for_view(view, cx);
                        }
                        cx.notify();
                    }
                }
                cx.stop_propagation();
            }
            ("v", false) => {
                self.fret.tab_bar_focus.toggle_caret(false);
                cx.notify();
                cx.stop_propagation();
            }
            ("v", true) => {
                self.fret.tab_bar_focus.toggle_caret(true);
                cx.notify();
                cx.stop_propagation();
            }
            ("d", false) | ("delete", _) | ("backspace", _) => {
                let targets = self.tab_bar_target_views(&visible);
                let next_cursor = targets
                    .last()
                    .and_then(|v| visible.iter().position(|item| item == v))
                    .and_then(|idx| {
                        visible
                            .get(idx + 1)
                            .copied()
                            .or_else(|| idx.checked_sub(1).and_then(|i| visible.get(i).copied()))
                    })
                    .filter(|v| !targets.contains(v))
                    .or_else(|| visible.iter().find(|v| !targets.contains(v)).copied());
                for view in targets {
                    self.hub.request_close(view);
                }
                self.fret.tab_bar_focus.focused_group_id = None;
                self.fret.tab_bar_focus.cancel_caret();
                self.fret.tab_bar_focus.cursor_view = next_cursor;
                cx.notify();
                cx.stop_propagation();
            }
            ("r", false) => {
                for view in self.tab_bar_target_views(&visible) {
                    if let Some(index) = self.pane_of(view) {
                        self.reload_or_load_tab(index);
                    }
                }
                self.fret.tab_bar_focus.cancel_caret();
                cx.notify();
                cx.stop_propagation();
            }
            ("r", true) => {
                if let Some(group_id) = self.focused_tab_group_id() {
                    self.prompt_tab_group_rename(group_id, window, cx);
                } else {
                    self.push_status_message(MessageLevel::Info, "tabs", "Tab is not in a group");
                }
                cx.stop_propagation();
            }
            ("w", true) | ("m", false) => {
                let targets = self.tab_bar_target_views(&visible);
                self.move_tabs_to_new_window(targets, window, cx);
                cx.stop_propagation();
            }
            ("f", false) => {
                if let Some(group_id) = self.fret.tab_bar_focus.focused_group_id {
                    let members = self.tab_group_member_views(group_id);
                    for pane in &mut self.panes {
                        if pane.group_id == Some(group_id) {
                            pane.group_id = None;
                        }
                    }
                    self.prune_empty_tab_groups();
                    if let (Some(&first), Some(&last)) = (members.first(), members.last()) {
                        self.fret.tab_bar_focus.select_range(first, last);
                    } else {
                        self.fret.tab_bar_focus.focused_group_id = None;
                    }
                    cx.notify();
                } else {
                    let targets = self.tab_bar_target_views(&visible);
                    let all_grouped = !targets.is_empty()
                        && targets
                            .iter()
                            .all(|&view| self.pane_of(view).is_some_and(|i| self.panes[i].group_id.is_some()));
                    if all_grouped {
                        self.remove_tabs_from_groups(&targets);
                        self.fret.tab_bar_focus.cancel_caret();
                        cx.notify();
                    } else {
                        self.prompt_new_tab_group(targets, window, cx);
                    }
                }
                cx.stop_propagation();
            }
            ("d", true) => {
                for _ in 0..count {
                    self.reopen_closed_tab(window, cx);
                }
                cx.stop_propagation();
            }
            ("u", false) => {
                let targets = if self.fret.tab_bar_focus.selection_anchor.is_none()
                    && self.fret.tab_bar_focus.focused_group_id.is_none()
                    && count > 1
                    && let Some(cursor) = self.fret.tab_bar_focus.cursor_view
                    && let Some(start) = visible.iter().position(|&v| v == cursor)
                {
                    visible.iter().skip(start).take(count as usize).copied().collect()
                } else {
                    self.tab_bar_target_views(&visible)
                };
                self.unload_tabs_by_views(&targets, targets.len() == 1, window, cx);
                self.fret.tab_bar_focus.cancel_caret();
                cx.notify();
                cx.stop_propagation();
            }
            ("u", true) => {
                let targets = self.tab_bar_target_views(&visible);
                self.remove_tabs_from_groups(&targets);
                self.fret.tab_bar_focus.focused_group_id = None;
                self.fret.tab_bar_focus.cancel_caret();
                cx.notify();
                cx.stop_propagation();
            }
            ("p", false) => {
                let targets = self.tab_bar_target_views(&visible);
                for view in targets {
                    if let Some(index) = self.pane_of(view) {
                        self.toggle_pinned_at(index, cx);
                    }
                }
                self.fret.tab_bar_focus.cancel_caret();
                cx.notify();
                cx.stop_propagation();
            }
            ("m", true) => {
                for view in self.tab_bar_target_views(&visible) {
                    if let Some(index) = self.pane_of(view) {
                        self.panes[index].is_muted = !self.panes[index].is_muted;
                        self.hub.toggle_mute(view);
                    }
                }
                self.fret.tab_bar_focus.cancel_caret();
                cx.notify();
                cx.stop_propagation();
            }
            ("c", false) => {
                if let Some(group_id) = self.focused_tab_group_id() {
                    self.set_group_collapsed(group_id, None, cx);
                }
                cx.stop_propagation();
            }
            ("i", true) => {
                if let Some(group_id) = self.focused_tab_group_id() {
                    self.prompt_tab_group_icon(group_id, window, cx);
                }
                cx.stop_propagation();
            }
            ("e", false) => {
                self.leave_tab_bar_focus(true, window, cx);
                cx.stop_propagation();
            }
            ("enter", _) | ("return", _) => {
                if let Some(group_id) = self.fret.tab_bar_focus.focused_group_id {
                    self.set_group_collapsed(group_id, None, cx);
                    cx.stop_propagation();
                    return;
                }
                if let Some(cursor) = self.fret.tab_bar_focus.cursor_view
                    && let Some(index) = self.pane_of(cursor)
                {
                    self.select_tab(index, window, cx);
                }
                self.leave_tab_bar_focus(true, window, cx);
                cx.stop_propagation();
            }
            ("escape", _) => {
                if self.fret.tab_bar_focus.cancel_caret() {
                    cx.notify();
                } else {
                    self.leave_tab_bar_focus(true, window, cx);
                }
                cx.stop_propagation();
            }
            (":", _) | (";", true) => {
                self.leave_tab_bar_focus(false, window, cx);
                self.open_command_overlay(":", "", false, false, window, cx);
                cx.stop_propagation();
            }
            _ => {
                if !self.handle_modal_key_down(self.active, event, window, cx) {
                    cx.stop_propagation();
                }
            }
        }
    }
}

#[cfg(test)]
mod fret_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::CssRect;
    use crate::modal::FretKey;
    use crate::page_bridge::a11y::{
        A11yTree, AccessibilityNodeData, AccessibilityNodeDetails, AccessibilityTextGeometry,
    };

    fn temp_basedir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fret-fret-int-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("config")).unwrap();
        fs::create_dir_all(dir.join("data")).unwrap();
        dir
    }

    #[test]
    fn command_text_from_bindings_keeps_the_command_in_the_field() {
        // `o` is bound to `cmd-set-text -s :open`, whose text must stay editable, not become the label.
        assert_eq!(split_command_sigil(":open "), (":", "open "));
        assert_eq!(split_command_sigil(":"), (":", ""));
        assert_eq!(split_command_sigil("/fox"), ("/", "fox"));
        assert_eq!(split_command_sigil("?"), ("?", ""));
        assert_eq!(split_command_sigil("open "), (":", "open "));
    }

    #[test]
    fn loads_fret_config_precedence_lua_and_plugin() {
        let basedir = temp_basedir("config-lua");
        let plugin_dir = basedir.join("plugins").join("demo");
        fs::create_dir_all(plugin_dir.join("lua/demo")).unwrap();
        fs::write(
            plugin_dir.join("plugin.toml"),
            "name = \"demo\"\ndescription = \"Demo plugin\"\n",
        )
        .unwrap();
        fs::write(
            plugin_dir.join("lua/demo/init.lua"),
            "local M = {}\nfunction M.setup()\n  fret.command('demo-hello', function() fret.notify('hi') end, { desc = 'Say hello' })\nend\nreturn M\n",
        )
        .unwrap();

        fs::write(
            basedir.join("config/autoconfig.toml"),
            "\"tabs.width\" = 180\n\"ui.theme\" = \"nord\"\n",
        )
        .unwrap();
        fs::write(basedir.join("config/config.toml"), "\"tabs.width\" = 240\n").unwrap();
        fs::write(
            basedir.join("config/config.lua"),
            "c.ui.theme = 'catppuccin'\nfret.bind('ge', 'demo-hello', 'normal')\n",
        )
        .unwrap();
        fs::write(
            basedir.join("config/plugins.toml"),
            format!("[[plugin]]\nname = \"demo\"\ndir = \"{}\"\n", plugin_dir.display()),
        )
        .unwrap();

        let cli = CliOptions {
            basedir: Some(basedir.clone()),
            ..CliOptions::default()
        };
        let app = init_app_runtime(&cli).expect("init_app_runtime succeeds");
        let runtime = app.borrow();
        // config.toml overrides autoconfig.toml; config.lua overrides both.
        assert_eq!(runtime.config.tab_width(), 240);
        assert_eq!(runtime.config.theme_name(), "catppuccin");
        assert!(runtime.lua.has_command("demo-hello"));
        assert!(
            runtime
                .lua_bindings
                .iter()
                .any(|(mode, keys, cmd, _, _)| *mode == Mode::Normal && keys == "ge" && cmd == "demo-hello")
        );

        let mut modal = ModalEngine::new();
        runtime.sync_modal(&mut modal);
        assert!(modal.commands().get_meta("demo-hello").is_some());
        drop(runtime);
        let _ = fs::remove_dir_all(&basedir);
    }

    #[test]
    fn modal_transitions_including_passthrough_and_macros() {
        let basedir = temp_basedir("modal");
        let cli = CliOptions {
            basedir: Some(basedir.clone()),
            ..CliOptions::default()
        };
        let app = init_app_runtime(&cli).expect("init runtime");
        let cfg = &app.borrow().config;
        let mut modal = ModalEngine::new();

        // Enter Insert and leave with Escape.
        assert!(matches!(
            modal.handle_key(FretKey::from_char('i'), "https://example.com", cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::Insert
            }
        ));
        assert_eq!(
            modal.handle_key(FretKey::from_char('a'), "https://example.com", cfg),
            ModalOutcome::ForwardToPage
        );
        assert!(matches!(
            modal.handle_key(parse_key("<Escape>").unwrap(), "https://example.com", cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Insert,
                to: Mode::Normal
            }
        ));

        // Passthrough forwards ordinary keys AND Ctrl shortcuts; only Shift-Escape exits.
        assert!(matches!(
            modal.handle_key(parse_key("<Ctrl-v>").unwrap(), "https://example.com", cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::Passthrough
            }
        ));
        assert_eq!(
            modal.handle_key(parse_key("<Ctrl-w>").unwrap(), "https://example.com", cfg),
            ModalOutcome::ForwardToPage
        );
        assert_eq!(
            modal.handle_key(parse_key("<Escape>").unwrap(), "https://example.com", cfg),
            ModalOutcome::ForwardToPage
        );
        assert!(matches!(
            modal.handle_key(parse_key("<Shift-Escape>").unwrap(), "https://example.com", cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Passthrough,
                to: Mode::Normal
            }
        ));

        // Enter Command mode with ':'.
        assert!(matches!(
            modal.handle_key(FretKey::from_char(':'), "https://example.com", cfg),
            ModalOutcome::EnterCommand { .. }
        ));
        let _ = modal.leave_mode();

        // Enter Caret mode with 'v' and leave.
        assert!(matches!(
            modal.handle_key(FretKey::from_char('v'), "https://example.com", cfg),
            ModalOutcome::ModeChanged {
                from: Mode::Normal,
                to: Mode::Caret
            }
        ));
        let _ = modal.leave_mode();

        // Enter Hint mode with 'f'.
        assert!(matches!(
            modal.handle_key(FretKey::from_char('f'), "https://example.com", cfg),
            ModalOutcome::Run(_)
        ));
        let _ = modal.leave_mode();

        // SetMark / JumpMark flow.
        assert!(matches!(
            modal.handle_key(FretKey::from_char('`'), "https://example.com", cfg),
            ModalOutcome::ModeChanged { to: Mode::SetMark, .. }
        ));
        assert_eq!(
            modal.handle_key(FretKey::from_char('a'), "https://example.com", cfg),
            ModalOutcome::MarkSet('a')
        );
        assert!(matches!(
            modal.handle_key(FretKey::from_char('\''), "https://example.com", cfg),
            ModalOutcome::ModeChanged { to: Mode::JumpMark, .. }
        ));
        assert_eq!(
            modal.handle_key(FretKey::from_char('a'), "https://example.com", cfg),
            ModalOutcome::MarkJump('a')
        );

        // Macro record / stop / replay.
        assert!(matches!(
            modal.handle_key(FretKey::from_char('q'), "https://example.com", cfg),
            ModalOutcome::ModeChanged {
                to: Mode::RecordMacro,
                ..
            }
        ));
        assert_eq!(
            modal.handle_key(FretKey::from_char('r'), "https://example.com", cfg),
            ModalOutcome::MacroStart('r')
        );
        let _ = modal.handle_key(FretKey::from_char('j'), "https://example.com", cfg);
        assert_eq!(
            modal.handle_key(FretKey::from_char('q'), "https://example.com", cfg),
            ModalOutcome::MacroStop('r')
        );
        let replayed = modal
            .replay_macro('r', "https://example.com", cfg)
            .expect("macro replays");
        assert!(!replayed.is_empty());

        let _ = fs::remove_dir_all(&basedir);
    }

    #[test]
    fn hints_and_caret_integrate_over_a11y_tree_and_settings_sync() {
        let mut tree = A11yTree::default();
        tree.update_tree(
            vec![
                AccessibilityNodeData {
                    id: 1,
                    parent_id: -1,
                    child_ids: vec![2, 3],
                    role: "document".to_owned(),
                    name: "Doc".to_owned(),
                    bounds: crate::types::Rect {
                        x: 0,
                        y: 0,
                        width: 800,
                        height: 600,
                    },
                    ..AccessibilityNodeData::default()
                },
                AccessibilityNodeData {
                    id: 2,
                    parent_id: 1,
                    role: "link".to_owned(),
                    name: "Example".to_owned(),
                    bounds: crate::types::Rect {
                        x: 10,
                        y: 10,
                        width: 100,
                        height: 20,
                    },
                    details: Some(AccessibilityNodeDetails {
                        url: "https://example.com/?utm_source=test&id=42".to_owned(),
                        ..AccessibilityNodeDetails::default()
                    }),
                    ..AccessibilityNodeData::default()
                },
                AccessibilityNodeData {
                    id: 3,
                    parent_id: 1,
                    role: "text leaf".to_owned(),
                    name: "hello world".to_owned(),
                    bounds: crate::types::Rect {
                        x: 10,
                        y: 40,
                        width: 200,
                        height: 20,
                    },
                    text_geometry: Some(AccessibilityTextGeometry::from_lines(
                        &[0],
                        &[0],
                        &[16],
                        &[200],
                        &[
                            (0, 0),
                            (10, 0),
                            (20, 0),
                            (30, 0),
                            (40, 0),
                            (50, 0),
                            (60, 0),
                            (70, 0),
                            (80, 0),
                            (90, 0),
                            (100, 0),
                            (110, 0),
                        ],
                    )),
                    ..AccessibilityNodeData::default()
                },
            ],
            1,
        );

        let viewport = CssRect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        let mut session = HintsSession::start(
            &tree,
            viewport,
            HintGroup::Links,
            HintTarget::Yank,
            false,
            HintsConfig::default(),
        );
        assert!(session.is_active());
        let label = session.badges()[0].label.clone();
        let mut last = HintKeyOutcome::Updated;
        for ch in label.chars() {
            last = session.handle_char(ch, 100);
        }
        match last {
            HintKeyOutcome::Resolved(HintResolution::Yank(url, _)) => {
                assert_eq!(
                    strip_ignored_params(&url, &["utm_*".to_owned()]),
                    "https://example.com/?id=42"
                );
            }
            other => panic!("expected yank resolution, got {other:?}"),
        }

        // Caret mode motion & visual selection yank.
        let mut bridge = PageBridgeState::new();
        assert!(bridge.caret.enter(&tree, viewport).is_some());
        bridge.caret.toggle_selection();
        let _ = bridge.caret.move_caret(&tree, CaretMotion::WordForward, 1, viewport);
        assert!(!bridge.caret.selected_text(&tree).is_empty());

        // EngineSettingsSync reacts to adblock and darkmode toggles.
        let basedir = temp_basedir("sync");
        let mut config = Config::new(ConfigPaths::resolve(Some(&basedir)));
        let empty = BTreeMap::new();
        let _ = bridge.settings_sync.build_full_patch(&config, &empty);
        config
            .set("content.blocking.enabled", SettingValue::Bool(false), None)
            .unwrap();
        config
            .set("colors.webpage.darkmode.enabled", SettingValue::Bool(true), None)
            .unwrap();
        config
            .set_for_pattern(
                "colors.webpage.darkmode.enabled",
                SettingValue::Bool(false),
                "https://light.example/*",
            )
            .unwrap();
        let patch = bridge.settings_sync.build_full_patch(&config, &empty);
        let json = patch.settings_json_changes.unwrap_or_default();
        assert!(json.contains("contentBlockers"));
        assert!(json.contains("enableForceDark"));
        let _ = fs::remove_dir_all(&basedir);
    }
}
