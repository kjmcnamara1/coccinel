/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Modern Zen/Ardia/Zephium GPUI chrome, vertical sidebar, workspaces, and Fret overlays.

#![allow(dead_code, unused_imports)]

mod builtin_views;
mod caret_overlay;
#[cfg(test)]
mod chrome_tests;
mod favicon;
pub(crate) use favicon::encode_bgra_as_png;
mod hints_overlay;
mod keyhint;
mod overlay;
mod plugin_ui;
mod sidebar;
mod splits;
mod statusbar;
mod tab_bar_focus;
mod topbar;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, Context, Div, Entity, FocusHandle, MouseButton, Pixels, Point, RenderImage, ScrollHandle,
    Window, div, px,
};

use crate::contract::{
    CaretOverlay, FilePickerOverlay, FloatOverlay, HintBadge, InputOverlay, KeyhintEntry, Mode, OverlayPosition,
    PanelOverlay, PanelSide, PromptPosition, ResolvedTheme, SelectOverlay, SplitNode, StatusbarPosition, StatusbarShow,
    TabGroupInfo, TabPosition, TabShow, TabSummary, WorkspaceInfo,
};
use crate::types::ViewId;
use crate::ui::text_field::TextField;
use crate::ui::theme::{color, color_with_alpha, effective_page_inset, ui_font_size};

pub use builtin_views::{
    BuiltinView, HelpCommandEntry, KeyBindingEntry, LinkEntry, LogMessageEntry, PAGE_PROMPT, PageData, PluginEntry,
    SettingControl, SettingEntry, control_text, file_url, render_page, theme_css,
};
pub use favicon::{convert_favicon_to_render_image, monogram_letter};
pub use hints_overlay::split_hint_label;
pub use overlay::{CommandOverlayState, highlight_match_spans};
pub use plugin_ui::select_shortcut_badge;
pub use sidebar::{
    SIDEBAR_EXPANDED_THRESHOLD, SIDEBAR_RAIL_THRESHOLD, SIDEBAR_RAIL_WIDTH, effective_sidebar_target_width,
    extract_host, filter_workspace_tabs, format_tab_title, should_show_tabs,
};
pub use splits::{
    DividerRect, FocusDir, LayoutRect, all_views, close_pane, compute_layout, contains_view, focus_direction,
    leaf_count, replace_view, resize_pane, split_pane,
};
pub use statusbar::{
    RenderedWidget, StatusbarData, WidgetTone, format_local_timestamp, format_relative_timestamp,
    format_unix_timestamp, local_utc_offset_secs, mode_pill_label, resolve_statusbar_widgets, should_show_statusbar,
};
pub use tab_bar_focus::{
    TabBarFocusSnapshot, TabBarFocusState, TabBarItem, block_move_anchor, half_page_step, is_pointer_in_tab_bar_zone,
    is_pointer_near_tab_edge, move_cursor_index, selected_range,
};

/// Shared callback wrapper invoked by interactive chrome controls.
pub type ActionHandler<S> = Rc<dyn Fn(&mut S, ChromeAction, &mut Window, &mut Context<S>)>;

/// Static and layout configuration consumed by the chrome shell.
#[derive(Clone, Debug)]
pub struct ChromeConfig {
    pub theme: ResolvedTheme,
    pub tab_position: TabPosition,
    pub tab_show: TabShow,
    pub tab_title_format: String,
    pub tab_title_format_pinned: String,
    pub tab_title_alignment: String,
    pub tab_favicons_show: String,
    pub tab_indicator_width: f32,
    pub tab_min_width: Option<f32>,
    pub tab_max_width: Option<f32>,
    pub tab_tooltips: bool,
    pub tab_tooltip_show_title: bool,
    pub tab_tooltip_show_url: bool,
    pub tab_tooltip_show_status: bool,
    pub tab_tooltip_show_memory: bool,
    pub tab_tooltip_show_preview: bool,
    pub tab_tooltip_max_width: f32,
    pub tabs_padding: (f32, f32, f32, f32),
    pub hints_padding: (f32, f32, f32, f32),
    pub statusbar_padding: (f32, f32, f32, f32),
    pub sidebar_width: f32,
    pub sidebar_width_override: Option<f32>,
    pub sidebar_collapsed: bool,
    pub tabs_widgets: Vec<String>,
    pub tab_show_edge_px: f32,
    pub tab_island: bool,
    pub tab_bar_revealed: bool,
    pub is_app_mode: bool,
    pub compact: bool,
    pub is_fullscreen: bool,
    pub is_switching_tabs: bool,
    pub split_gap: f32,
    pub statusbar_position: StatusbarPosition,
    pub statusbar_progress_height: f32,
    pub statusbar_hide_inactive_nav: bool,
    pub statusbar_show: StatusbarShow,
    pub statusbar_widgets: Vec<String>,
    pub overlay_position: OverlayPosition,
    pub overlay_width: f32,
    pub prompt_position: PromptPosition,
}

impl Default for ChromeConfig {
    fn default() -> Self {
        Self {
            theme: ResolvedTheme::default(),
            tab_position: TabPosition::Left,
            tab_show: TabShow::Always,
            tab_title_format: "{current_title}".to_owned(),
            tab_title_format_pinned: "{index}".to_owned(),
            tab_title_alignment: "left".to_owned(),
            tab_favicons_show: "always".to_owned(),
            tab_indicator_width: 3.0,
            tab_min_width: None,
            tab_max_width: None,
            tab_tooltips: true,
            tab_tooltip_show_title: true,
            tab_tooltip_show_url: true,
            tab_tooltip_show_status: true,
            tab_tooltip_show_memory: true,
            tab_tooltip_show_preview: true,
            tab_tooltip_max_width: 280.0,
            tabs_padding: (4.0, 8.0, 4.0, 8.0),
            hints_padding: (1.0, 3.0, 1.0, 3.0),
            statusbar_padding: (2.0, 6.0, 2.0, 6.0),
            sidebar_width: 220.0,
            sidebar_width_override: None,
            sidebar_collapsed: false,
            tabs_widgets: vec![
                "pinned".to_owned(),
                "tabs".to_owned(),
                "new_tab".to_owned(),
                "collapse".to_owned(),
                "workspaces".to_owned(),
            ],
            tab_show_edge_px: 12.0,
            tab_island: false,
            tab_bar_revealed: false,
            is_app_mode: false,
            compact: false,
            is_fullscreen: false,
            is_switching_tabs: false,
            split_gap: 6.0,
            statusbar_position: StatusbarPosition::Bottom,
            statusbar_progress_height: 2.0,
            statusbar_hide_inactive_nav: false,
            statusbar_show: StatusbarShow::Always,
            statusbar_widgets: vec![
                "mode".to_owned(),
                "url".to_owned(),
                "keypress".to_owned(),
                "search_match".to_owned(),
                "history".to_owned(),
                "refresh".to_owned(),
                "block".to_owned(),
                "extensions".to_owned(),
                "close".to_owned(),
            ],
            overlay_position: OverlayPosition::Floating,
            overlay_width: 600.0,
            prompt_position: PromptPosition::Bottom,
        }
    }
}

/// Compact view-model for a loaded WebExtension toolbar action button in the status bar.
#[derive(Clone, Debug)]
pub struct ExtensionActionChip {
    pub extension_id: String,
    pub display_name: String,
    pub title: String,
    pub icon: Option<Arc<RenderImage>>,
    pub badge_text: String,
    pub badge_bg: Option<u32>,
    pub badge_fg: Option<u32>,
    pub enabled: bool,
    pub is_sidebar: bool,
}

/// Complete view-model rendered by `render_chrome_shell`.
pub struct ChromeModel {
    pub config: ChromeConfig,
    pub mode: Mode,
    pub is_private: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub adblock_enabled: bool,
    pub force_dark: bool,
    pub workspaces: Vec<WorkspaceInfo>,
    pub active_workspace_id: Option<u64>,
    pub groups: Vec<TabGroupInfo>,
    pub tabs: Vec<TabSummary>,
    pub extension_actions: Vec<ExtensionActionChip>,
    pub tab_bar_focus: Option<TabBarFocusSnapshot>,
    pub tab_bar_focus_handle: Option<FocusHandle>,
    pub tab_bar_scroll: Option<ScrollHandle>,
    pub workspace_bar_scroll: Option<ScrollHandle>,
    pub favicon_cache: BTreeMap<ViewId, Arc<RenderImage>>,
    pub preview_cache: BTreeMap<ViewId, Arc<RenderImage>>,
    pub location_field: Option<Entity<TextField>>,
    pub location_bounds: Option<Rc<Cell<Bounds<Pixels>>>>,
    pub split_root: SplitNode,
    pub active_view: ViewId,
    pub page_bounds: Option<Bounds<Pixels>>,
    pub statusbar: StatusbarData,
    pub command_overlay: Option<CommandOverlayState>,
    pub keyhint_prefix: String,
    pub keyhints: Vec<KeyhintEntry>,
    pub hint_badges: Vec<HintBadge>,
    pub caret: Option<CaretOverlay>,
    pub floats: Vec<FloatOverlay>,
    pub panels: Vec<PanelOverlay>,
    pub select_overlay: Option<SelectOverlay>,
    pub input_overlay: Option<InputOverlay>,
    pub input_field: Option<Entity<TextField>>,
    pub file_picker: Option<FilePickerOverlay>,
    pub context_menu: Option<ChromeContextMenu>,
    pub picker_overlay: Option<ChromePickerOverlay>,
}

/// Target for the floating icon or color picker popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerTarget {
    WorkspaceIcon(u64),
    WorkspaceColor(u64),
    GroupIcon(u64),
    GroupColor(u64),
}

/// Floating icon or color picker popover anchored near the triggering element.
#[derive(Clone, Debug)]
pub struct ChromePickerOverlay {
    pub target: PickerTarget,
    pub title: String,
    pub position: Point<Pixels>,
    pub current_color: u32,
    pub colors: Vec<(&'static str, u32)>,
    pub icons: Vec<&'static str>,
}

/// One action item inside a right-click chrome context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChromeMenuEntry {
    pub label: String,
    pub action: ChromeAction,
    pub is_danger: bool,
    pub is_separator_before: bool,
}

/// Floating context menu anchored at a window coordinate for tabs, tab groups, and workspaces.
#[derive(Clone, Debug)]
pub struct ChromeContextMenu {
    pub position: Point<Pixels>,
    pub entries: Vec<ChromeMenuEntry>,
}

/// Batch operation invoked from the tab context menu when multiple tabs are selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabBatchOp {
    Reload,
    Duplicate,
    Pin,
    Mute,
    Unload,
    Close,
}

/// User interactions emitted by chrome widgets and overlays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChromeAction {
    GoBack,
    GoForward,
    Reload,
    EditLocation,
    ToggleAdblock,
    CloseWindow,
    ToggleDarkMode,
    ResetZoom,
    ToggleSidebarCollapsed,
    ToggleCompact,
    NewTab,
    SelectTab(ViewId),
    SelectTabRange(ViewId),
    CloseTab(ViewId),
    ApplyTabOp { op: TabBatchOp, views: Vec<ViewId> },
    MoveTab { from: ViewId, to_index: usize },
    MoveTabToView { from: ViewId, target: ViewId },
    MoveTabGroupToView { group_id: u64, target: ViewId },
    MoveTabGroupToGroup { group_id: u64, target_group_id: u64 },
    MoveWorkspace { from: u64, to: u64 },
    FocusTabBar,
    RestorePaneFocus,
    ApplyPickerValue { target: PickerTarget, value: String },
    OpenPickerCustomPrompt(PickerTarget),
    ClosePickerOverlay,
    ToggleMute(ViewId),
    TogglePinTab(ViewId),
    ReloadTab(ViewId),
    DuplicateTab(ViewId),
    UnloadTab(ViewId),
    CloseOtherTabs(ViewId),
    SwitchWorkspace(u64),
    NewWorkspace,
    RenameWorkspace(u64),
    SetWorkspaceIcon(u64),
    SetWorkspaceColor(u64),
    DeleteWorkspace(u64),
    ToggleTabGroup(u64),
    RenameTabGroup(u64),
    SetTabGroupIcon(u64),
    SetTabGroupColor(u64),
    UngroupTabGroup(u64),
    OpenTabMenu { view: ViewId, position: Point<Pixels> },
    OpenTabBarMenu { position: Point<Pixels> },
    OpenGroupMenu { group_id: u64, position: Point<Pixels> },
    OpenWorkspaceMenu { workspace_id: u64, position: Point<Pixels> },
    CloseContextMenu,
    ClickExtensionAction { extension_id: String, is_sidebar: bool },
    FocusPane(ViewId),
    SelectCompletion(usize),
    ToggleCompletionMark(usize),
    DismissOverlay,
    TriggerKeyhint(String),
    ActivateHint(i64),
    CloseFloat(u64),
    FocusPanel(u64),
    ClosePanel(u64),
    SelectPanelLine { panel_id: u64, line: usize },
    SelectOverlayItem { id: u64, index: usize },
    SubmitInputOverlay { id: u64, text: String },
    ToggleFilePickerMark { id: u64, index: usize },
    ConfirmFilePicker { id: u64 },
    DismissPrompt,
}

/// Renders the full chrome shell with an action callback that does not require `&mut S`.
pub fn render_chrome_shell<S: 'static>(
    model: &ChromeModel,
    window: &Window,
    cx: &Context<S>,
    render_pane: impl Fn(ViewId, &Context<S>) -> AnyElement,
    on_action: impl Fn(ChromeAction, &mut Window, &mut Context<S>) + 'static,
) -> Div {
    render_chrome_shell_with_state(model, window, cx, None, render_pane, move |_, action, window, cx| {
        on_action(action, window, cx);
    })
}

/// Renders the full chrome shell with a stateful action callback (`&mut S`).
pub fn render_chrome_shell_with_state<S: 'static>(
    model: &ChromeModel,
    window: &Window,
    cx: &Context<S>,
    side_panel: Option<AnyElement>,
    render_pane: impl Fn(ViewId, &Context<S>) -> AnyElement,
    on_action: impl Fn(&mut S, ChromeAction, &mut Window, &mut Context<S>) + 'static,
) -> Div {
    let theme = &model.config.theme;
    let action_handler: ActionHandler<S> = Rc::new(on_action);

    let docked_tabs = !model.config.is_app_mode
        && model.config.tab_show != TabShow::Switching
        && should_show_tabs(
            model.config.tab_show,
            model.tabs.len(),
            model.config.compact,
            model.config.is_switching_tabs,
            model.config.is_fullscreen,
        );
    let overlay_tabs = !docked_tabs
        && (model.config.tab_bar_revealed
            || (model.config.tab_show == TabShow::Switching
                && model.config.is_switching_tabs
                && !model.config.is_app_mode
                && !model.config.is_fullscreen));
    let show_tabs = docked_tabs || overlay_tabs;
    let is_island = overlay_tabs && model.config.tab_show == TabShow::Switching && model.config.tab_island;
    // The address is edited in the status bar, so it shows while that happens.
    let statusbar_mode = if model.config.is_app_mode && model.config.statusbar_show == StatusbarShow::Always {
        StatusbarShow::InMode
    } else {
        model.config.statusbar_show
    };
    let show_status = model.location_field.is_some()
        || should_show_statusbar(
            statusbar_mode,
            model.mode,
            model.statusbar.status_message.is_some(),
            model.config.is_fullscreen,
        );
    let inset = effective_page_inset(
        theme,
        model.config.compact || !docked_tabs || model.config.is_app_mode,
        model.config.is_fullscreen,
    );

    let mut active_pane_overlays = Vec::new();
    if let Some(caret) = &model.caret {
        active_pane_overlays.push(caret_overlay::render_caret_overlay(caret, theme));
    }
    if let Some(hints) = hints_overlay::render_hints_overlay(
        &model.hint_badges,
        model.config.hints_padding,
        theme,
        cx,
        &action_handler,
    ) {
        active_pane_overlays.push(hints);
    }

    let split_area = splits::render_split_tree(
        &model.split_root,
        model.active_view,
        model.page_bounds,
        model.config.split_gap,
        theme,
        cx,
        &render_pane,
        active_pane_overlays,
        &action_handler,
    );

    let is_split = splits::leaf_count(&model.split_root) > 1;
    let round_content =
        !is_split && !model.config.compact && !model.config.is_fullscreen && !model.config.is_app_mode;
    let pane_radius = theme.overlay_radius.max(8.0);
    let page_frame = div()
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(split_area)
        // No background on page_frame itself: the page surface lies under this window and shows through here.
        .when(round_content, |el| {
            // Mask the square corners of the page subsurface underneath, matching split panes.
            el.child(
                div()
                    .absolute()
                    .top(px(-pane_radius))
                    .left(px(-pane_radius))
                    .right(px(-pane_radius))
                    .bottom(px(-pane_radius))
                    .rounded(px(pane_radius * 2.0))
                    .border(px(pane_radius))
                    .border_color(color(theme.tab_bar_bg)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(pane_radius))
                    .border_1()
                    .border_color(color(theme.frame_border)),
            )
        });

    let left_panels: Vec<AnyElement> = model
        .panels
        .iter()
        .filter(|p| p.side == PanelSide::Left)
        .map(|p| plugin_ui::render_panel_overlay(p, theme, cx, &action_handler))
        .collect();
    let right_panels: Vec<AnyElement> = model
        .panels
        .iter()
        .filter(|p| p.side == PanelSide::Right)
        .map(|p| plugin_ui::render_panel_overlay(p, theme, cx, &action_handler))
        .collect();
    let bottom_panels: Vec<AnyElement> = model
        .panels
        .iter()
        .filter(|p| p.side == PanelSide::Bottom)
        .map(|p| plugin_ui::render_panel_overlay(p, theme, cx, &action_handler))
        .collect();

    let center_column = div()
        .flex()
        .flex_1()
        .flex_col()
        .min_w_0()
        .min_h_0()
        .child(
            // The inset is a border, not padding, so that it is painted while the page area stays clear.
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .border(px(inset))
                .border_color(color(theme.tab_bar_bg))
                .child(page_frame),
        )
        .children(bottom_panels);

    let show_left_sidebar = docked_tabs && model.config.tab_position == TabPosition::Left;
    let show_right_sidebar = docked_tabs && model.config.tab_position == TabPosition::Right;
    let show_top_chrome = docked_tabs && model.config.tab_position == TabPosition::Top;
    let show_bottom_chrome = docked_tabs && model.config.tab_position == TabPosition::Bottom;

    let inline_preview = is_island.then(|| sidebar::render_focused_tab_preview_inline(model)).flatten();
    let overlay_tab_bar = overlay_tabs.then(|| match model.config.tab_position {
        TabPosition::Left => div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .flex()
            .flex_col()
            .when(is_island, |el| el.justify_center().py(px(8.0)))
            .child(
                div()
                    .when(!is_island, |el| el.h_full().shadow_lg())
                    .when(is_island, |el| el.max_h_full())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(sidebar::render_sidebar_with_mode(model, is_island, cx, &action_handler))
                    .children(inline_preview),
            )
            .into_any_element(),
        TabPosition::Right => div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .flex()
            .flex_col()
            .when(is_island, |el| el.justify_center().py(px(8.0)))
            .child(
                div()
                    .when(!is_island, |el| el.h_full().shadow_lg())
                    .when(is_island, |el| el.max_h_full())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .children(inline_preview)
                    .child(sidebar::render_sidebar_with_mode(model, is_island, cx, &action_handler)),
            )
            .into_any_element(),
        TabPosition::Top => div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .when(is_island, |el| el.justify_center().px(px(8.0)))
            .child(
                div()
                    .when(!is_island, |el| el.w_full().shadow_lg())
                    .when(is_island, |el| el.max_w_full())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.0))
                    .child(topbar::render_horizontal_chrome_with_mode(
                        model,
                        TabPosition::Top,
                        is_island,
                        cx,
                        &action_handler,
                    ))
                    .children(inline_preview),
            )
            .into_any_element(),
        TabPosition::Bottom => div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .flex()
            .when(is_island, |el| el.justify_center().px(px(8.0)))
            .child(
                div()
                    .when(!is_island, |el| el.w_full().shadow_lg())
                    .when(is_island, |el| el.max_w_full())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.0))
                    .children(inline_preview)
                    .child(topbar::render_horizontal_chrome_with_mode(
                        model,
                        TabPosition::Bottom,
                        is_island,
                        cx,
                        &action_handler,
                    )),
            )
            .into_any_element(),
    });

    let body = div()
        .relative()
        .flex()
        .flex_1()
        .flex_row()
        .min_w_0()
        .min_h_0()
        .when(show_left_sidebar, |el| {
            el.child(sidebar::render_sidebar(model, cx, &action_handler))
        })
        .children(left_panels)
        .child(center_column)
        .children(side_panel)
        .children(right_panels)
        .when(show_right_sidebar, |el| {
            el.child(sidebar::render_sidebar(model, cx, &action_handler))
        })
        .children(overlay_tab_bar);

    let top_status = (show_status && model.config.statusbar_position == StatusbarPosition::Top).then(|| {
        statusbar::render_statusbar(
            model.mode,
            model.is_private,
            model.adblock_enabled,
            model.config.statusbar_progress_height,
            model.config.statusbar_hide_inactive_nav,
            StatusbarPosition::Top,
            &model.config.statusbar_widgets,
            model.config.statusbar_padding,
            &model.statusbar,
            &model.extension_actions,
            model
                .location_field
                .as_ref()
                .map(|field| (field, model.location_bounds.clone())),
            theme,
            cx,
            &action_handler,
        )
    });
    let bottom_status = (show_status && model.config.statusbar_position == StatusbarPosition::Bottom).then(|| {
        statusbar::render_statusbar(
            model.mode,
            model.is_private,
            model.adblock_enabled,
            model.config.statusbar_progress_height,
            model.config.statusbar_hide_inactive_nav,
            StatusbarPosition::Bottom,
            &model.config.statusbar_widgets,
            model.config.statusbar_padding,
            &model.statusbar,
            &model.extension_actions,
            model
                .location_field
                .as_ref()
                .map(|field| (field, model.location_bounds.clone())),
            theme,
            cx,
            &action_handler,
        )
    });

    let top_bar =
        show_top_chrome.then(|| topbar::render_horizontal_chrome(model, TabPosition::Top, cx, &action_handler));
    let bottom_bar =
        show_bottom_chrome.then(|| topbar::render_horizontal_chrome(model, TabPosition::Bottom, cx, &action_handler));
    let compact_indicator = (!show_tabs && !model.config.is_fullscreen && !model.config.is_app_mode)
        .then(|| topbar::render_compact_edge_indicator(model, cx, &action_handler));

    let focused_preview_card = (show_tabs && !is_island)
        .then(|| sidebar::render_focused_tab_preview(model, show_status))
        .flatten();

    let float_overlays: Vec<AnyElement> = model
        .floats
        .iter()
        .map(|float| plugin_ui::render_float_overlay(float, theme, cx, &action_handler))
        .collect();
    let keyhint_overlay =
        keyhint::render_keyhint_popup(&model.keyhint_prefix, &model.keyhints, theme, cx, &action_handler);
    let select_overlay = model.select_overlay.as_ref().map(|select| {
        plugin_ui::render_select_overlay(select, model.config.prompt_position, theme, cx, &action_handler)
    });
    let input_overlay = model.input_overlay.as_ref().map(|input| {
        plugin_ui::render_input_overlay(
            input,
            model.input_field.as_ref(),
            model.config.prompt_position,
            theme,
            cx,
            &action_handler,
        )
    });
    let file_picker_overlay = model.file_picker.as_ref().map(|picker| {
        plugin_ui::render_file_picker_overlay(picker, model.config.prompt_position, theme, cx, &action_handler)
    });
    let cmd_overlay = model.command_overlay.as_ref().map(|cmd| {
        let ws_accent = sidebar::active_workspace_info(model).map(|w| w.accent);
        let accent = crate::ui::theme::effective_accent(theme, ws_accent, model.is_private);
        overlay::render_command_overlay(
            cmd,
            &model.tabs,
            model.active_workspace_id,
            &model.favicon_cache,
            accent,
            model.config.overlay_position,
            model.config.overlay_width,
            model.config.statusbar_position,
            show_status,
            theme,
            cx,
            &action_handler,
        )
    });
    let viewport = window.viewport_size();
    let vw = f32::from(viewport.width).max(320.0);
    let vh = f32::from(viewport.height).max(240.0);
    let context_menu = model.context_menu.as_ref().map(|menu| {
        let dismiss = action_handler.clone();
        let menu_w = 200.0f32;
        let sep_count = menu.entries.iter().filter(|e| e.is_separator_before).count() as f32;
        let menu_h = menu.entries.len() as f32 * 29.0 + sep_count * 7.0 + 10.0;
        let raw_x = menu.position.x.as_f32();
        let raw_y = menu.position.y.as_f32();
        let x = if raw_x + menu_w > vw - 6.0 {
            (vw - menu_w - 6.0).max(6.0)
        } else {
            raw_x.max(6.0)
        };
        let y = if raw_y + menu_h > vh - 6.0 {
            (raw_y - menu_h).clamp(6.0, (vh - menu_h - 6.0).max(6.0))
        } else {
            raw_y.max(6.0)
        };
        let items: Vec<AnyElement> = menu
            .entries
            .iter()
            .enumerate()
            .flat_map(|(idx, entry)| {
                let mut out = Vec::new();
                if entry.is_separator_before {
                    out.push(
                        div()
                            .h(px(1.0))
                            .my(px(3.0))
                            .mx(px(6.0))
                            .bg(color_with_alpha(theme.frame_border, 0.8))
                            .into_any_element(),
                    );
                }
                let handler = action_handler.clone();
                let action = entry.action.clone();
                let fg = if entry.is_danger {
                    theme.palette.red
                } else {
                    theme.text
                };
                out.push(
                    div()
                        .id(("chrome-ctx-item", idx))
                        .flex()
                        .items_center()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(5.0))
                        .text_size(px(ui_font_size(theme) - 1.0))
                        .text_color(color(fg))
                        .hover(|style| style.bg(color(theme.hover)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |state, _, window, cx| {
                            handler(state, ChromeAction::CloseContextMenu, window, cx);
                            handler(state, action.clone(), window, cx);
                        }))
                        .child(entry.label.clone())
                        .into_any_element(),
                );
                out
            })
            .collect();
        div()
            .id("chrome-context-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |state, _, window, cx| {
                    dismiss(state, ChromeAction::CloseContextMenu, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let dismiss = action_handler.clone();
                    move |state, _, window, cx| {
                        dismiss(state, ChromeAction::CloseContextMenu, window, cx);
                    }
                }),
            )
            .child(
                div()
                    .id("chrome-context-menu")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .min_w(px(180.0))
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .rounded(px(theme.overlay_radius.max(8.0)))
                    .bg(color(theme.overlay_bg))
                    .border_1()
                    .border_color(color(theme.overlay_border))
                    .shadow_lg()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .children(items),
            )
            .into_any_element()
    });

    let picker_overlay = model.picker_overlay.as_ref().map(|picker| {
        let dismiss = action_handler.clone();
        let custom_handler = action_handler.clone();
        let clear_handler = action_handler.clone();
        let is_icon = !picker.icons.is_empty();
        let pw = if is_icon { 236.0f32 } else { 228.0f32 };
        let ph = if is_icon { 224.0f32 } else { 180.0f32 };
        let raw_x = picker.position.x.as_f32();
        let raw_y = picker.position.y.as_f32();
        let x = raw_x.clamp(8.0, (vw - pw - 8.0).max(8.0));
        let y = if raw_y + ph > vh - 8.0 {
            (raw_y - ph).clamp(8.0, (vh - ph - 8.0).max(8.0))
        } else {
            raw_y.max(8.0)
        };
        let target_custom = picker.target.clone();
        let target_clear = picker.target.clone();
        let body: AnyElement = if is_icon {
            let tiles = picker.icons.iter().enumerate().map(|(idx, &icon)| {
                let handler = action_handler.clone();
                let target = picker.target.clone();
                let value = icon.to_owned();
                div()
                    .id(("picker-icon", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.0))
                    .rounded(px(6.0))
                    .text_size(px(16.0))
                    .hover(|s| s.bg(color(theme.hover)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        handler(
                            state,
                            ChromeAction::ApplyPickerValue {
                                target: target.clone(),
                                value: value.clone(),
                            },
                            window,
                            cx,
                        );
                    }))
                    .child(icon)
            });
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.0))
                .children(tiles)
                .into_any_element()
        } else {
            let swatches = picker.colors.iter().enumerate().map(|(idx, &(name, rgba))| {
                let handler = action_handler.clone();
                let target = picker.target.clone();
                let hex = format!("#{:06x}", rgba >> 8);
                let is_current = (rgba >> 8) == (picker.current_color >> 8);
                div()
                    .id(("picker-color", idx))
                    .aria_label(name)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(px(6.0))
                    .bg(color(rgba))
                    .border_2()
                    .border_color(color(if is_current {
                        theme.text
                    } else {
                        theme.frame_border
                    }))
                    .hover(|s| s.border_color(color(theme.text)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |state, _, window, cx| {
                        handler(
                            state,
                            ChromeAction::ApplyPickerValue {
                                target: target.clone(),
                                value: hex.clone(),
                            },
                            window,
                            cx,
                        );
                    }))
            });
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(swatches)
                .into_any_element()
        };
        let footer_btn = |id: &'static str, label: &'static str, action: ChromeAction| {
            let handler = action_handler.clone();
            div()
                .id(id)
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .text_size(px(ui_font_size(theme) - 2.0))
                .text_color(color(theme.text))
                .border_1()
                .border_color(color(theme.frame_border))
                .hover(|s| s.bg(color(theme.hover)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |state, _, window, cx| {
                    handler(state, action.clone(), window, cx);
                }))
                .child(label)
        };
        let _ = (custom_handler, clear_handler);
        div()
            .id("chrome-picker-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |state, _, window, cx| {
                    dismiss(state, ChromeAction::ClosePickerOverlay, window, cx);
                }),
            )
            .child(
                div()
                    .id("chrome-picker-popover")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(pw))
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .rounded(px(theme.overlay_radius.max(8.0)))
                    .bg(color(theme.overlay_bg))
                    .border_1()
                    .border_color(color(theme.overlay_border))
                    .shadow_lg()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(ui_font_size(theme) - 1.5))
                            .text_color(color(theme.muted))
                            .child(picker.title.clone()),
                    )
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(6.0))
                            .when(is_icon, |el| {
                                el.child(footer_btn(
                                    "picker-clear",
                                    "Reset",
                                    ChromeAction::ApplyPickerValue {
                                        target: target_clear,
                                        value: String::new(),
                                    },
                                ))
                            })
                            .child(footer_btn(
                                "picker-custom",
                                if is_icon { "Custom…" } else { "Custom #hex…" },
                                ChromeAction::OpenPickerCustomPrompt(target_custom),
                            )),
                    ),
            )
            .into_any_element()
    });

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .overflow_hidden()
        .font_family(crate::ui::theme::resolve_font_family(&theme.font_family))
        .text_size(px(ui_font_size(theme)))
        .text_color(color(theme.text))
        .children(top_status)
        .children(top_bar)
        .child(body)
        .children(bottom_bar)
        .children(bottom_status)
        .children(compact_indicator)
        .children(focused_preview_card)
        .children(float_overlays)
        .children(keyhint_overlay)
        .children(select_overlay)
        .children(input_overlay)
        .children(file_picker_overlay)
        .children(cmd_overlay)
        .children(context_menu)
        .children(picker_overlay)
}
