/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Modern Zen/Ardia/Zephium GPUI chrome, vertical sidebar, workspaces, and Riptide overlays.

#![allow(dead_code, unused_imports)]

mod builtin_views;
mod caret_overlay;
#[cfg(test)]
mod chrome_tests;
mod favicon;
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
use gpui::{AnyElement, Bounds, Context, Div, Entity, FocusHandle, Pixels, RenderImage, ScrollHandle, Window, div, px};

use crate::contract::{
    CaretOverlay, FilePickerOverlay, FloatOverlay, HintBadge, InputOverlay, KeyhintEntry, Mode, OverlayPosition,
    PanelOverlay, PanelSide, PromptPosition, ResolvedTheme, SelectOverlay, SplitNode, StatusbarPosition, StatusbarShow,
    TabGroupInfo, TabPosition, TabShow, TabSummary, WorkspaceInfo,
};
use crate::types::ViewId;
use crate::ui::text_field::TextField;
use crate::ui::theme::{color, effective_page_inset, ui_font_size};

pub use builtin_views::{
    BuiltinView, HelpCommandEntry, KeyBindingEntry, LinkEntry, LogMessageEntry, PAGE_PROMPT, PageData, PluginEntry,
    SettingControl, SettingEntry, control_text, file_url, render_page, theme_css,
};
pub use favicon::{convert_favicon_to_render_image, monogram_letter};
pub use hints_overlay::split_hint_label;
pub use overlay::{CommandOverlayState, highlight_match_spans};
pub use plugin_ui::select_shortcut_badge;
pub use sidebar::{
    SIDEBAR_EXPANDED_THRESHOLD, SIDEBAR_RAIL_THRESHOLD, extract_host, filter_workspace_tabs, format_tab_title,
    should_show_tabs,
};
pub use splits::{
    DividerRect, FocusDir, LayoutRect, all_views, close_pane, compute_layout, contains_view, focus_direction,
    leaf_count, replace_view, resize_pane, split_pane,
};
pub use statusbar::{
    RenderedWidget, StatusbarData, WidgetTone, format_local_timestamp, format_unix_timestamp, local_utc_offset_secs,
    mode_pill_label, resolve_statusbar_widgets, should_show_statusbar,
};
pub use tab_bar_focus::{
    TabBarFocusSnapshot, TabBarFocusState, half_page_step, is_pointer_in_tab_bar_zone, is_pointer_near_tab_edge,
    move_cursor_index, selected_range,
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
    pub sidebar_collapsed: bool,
    pub tab_autoshow: bool,
    pub tab_autoshow_edge_px: f32,
    pub tab_bar_revealed: bool,
    pub is_app_mode: bool,
    pub compact: bool,
    pub is_fullscreen: bool,
    pub is_switching_tabs: bool,
    pub split_gap: f32,
    pub statusbar_position: StatusbarPosition,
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
            sidebar_collapsed: false,
            tab_autoshow: false,
            tab_autoshow_edge_px: 12.0,
            tab_bar_revealed: false,
            is_app_mode: false,
            compact: false,
            is_fullscreen: false,
            is_switching_tabs: false,
            split_gap: 6.0,
            statusbar_position: StatusbarPosition::Bottom,
            statusbar_show: StatusbarShow::Always,
            statusbar_widgets: vec![
                "keypress".to_owned(),
                "downloads".to_owned(),
                "blocked".to_owned(),
                "media".to_owned(),
                "zoom".to_owned(),
                "search_match".to_owned(),
                "history".to_owned(),
                "scroll".to_owned(),
                "tabs".to_owned(),
                "progress".to_owned(),
                "clock".to_owned(),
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
}

/// User interactions emitted by chrome widgets and overlays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChromeAction {
    GoBack,
    GoForward,
    Reload,
    EditLocation,
    ToggleAdblock,
    ToggleDarkMode,
    ResetZoom,
    ToggleSidebarCollapsed,
    ToggleCompact,
    NewTab,
    SelectTab(ViewId),
    CloseTab(ViewId),
    MoveTab { from: ViewId, to_index: usize },
    ToggleMute(ViewId),
    SwitchWorkspace(u64),
    NewWorkspace,
    ToggleTabGroup(u64),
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
    _window: &Window,
    cx: &Context<S>,
    side_panel: Option<AnyElement>,
    render_pane: impl Fn(ViewId, &Context<S>) -> AnyElement,
    on_action: impl Fn(&mut S, ChromeAction, &mut Window, &mut Context<S>) + 'static,
) -> Div {
    let theme = &model.config.theme;
    let action_handler: ActionHandler<S> = Rc::new(on_action);

    let show_tabs = model.config.tab_bar_revealed
        || (!model.config.is_app_mode
            && should_show_tabs(
                model.config.tab_show,
                model.tabs.len(),
                model.config.compact,
                model.config.is_switching_tabs,
                model.config.is_fullscreen,
            ));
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
        model.config.compact || !show_tabs || model.config.is_app_mode,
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

    let page_frame = div()
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        // No background or rounding: the page surface lies under this window and shows through here.
        .when(inset > 0.0, |el| {
            // No shadow either: it would darken the clear page area.
            el.border_1().border_color(color(theme.frame_border))
        })
        .child(split_area);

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
                .border_color(color(theme.window_bg))
                .child(page_frame),
        )
        .children(bottom_panels);

    let show_left_sidebar = show_tabs && model.config.tab_position == TabPosition::Left;
    let show_right_sidebar = show_tabs && model.config.tab_position == TabPosition::Right;
    let show_top_chrome = show_tabs && model.config.tab_position == TabPosition::Top;
    let show_bottom_chrome = show_tabs && model.config.tab_position == TabPosition::Bottom;

    let body = div()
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
        });

    let top_status = (show_status && model.config.statusbar_position == StatusbarPosition::Top).then(|| {
        statusbar::render_statusbar(
            model.mode,
            model.is_private,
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

    let focused_preview_card = show_tabs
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
        overlay::render_command_overlay(
            cmd,
            model.config.overlay_position,
            model.config.overlay_width,
            model.config.statusbar_position,
            show_status,
            theme,
            cx,
            &action_handler,
        )
    });

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .overflow_hidden()
        .font_family(theme.font_family.clone())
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
}
