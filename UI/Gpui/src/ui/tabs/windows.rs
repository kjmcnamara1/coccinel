/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The windows of the browser, and which of them gets each event of the Hub.

use std::sync::Arc;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{App, AppContext as _, AsyncApp, RenderImage, Task, WindowBackgroundAppearance, WindowHandle, WindowOptions};

use crate::hub::{ExtensionsEvent, Hub, HubEvent, MediaSessionEvent, Opening, RoutedEvent};
use crate::mpris::MprisHandle;
use crate::types::{ViewId, ViewState};
use crate::ui::Shell;
use crate::ui::extension_popup::ExtensionPopupWindow;
use crate::ui::pip::PipWindow;

/// Derives a compositor `app_id` from a webapp URL so window managers can match each webapp window.
pub(in crate::ui) fn webapp_app_id(url: &str) -> String {
    let host = crate::ui::chrome::extract_host(url).to_ascii_lowercase();
    let slug: String = host
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "fret-app".to_owned()
    } else {
        format!("fret-app-{slug}")
    }
}

/// Metadata carried when moving existing live views between browser windows.
pub(in crate::ui) struct TransferredTab {
    pub(in crate::ui) view: ViewId,
    pub(in crate::ui) state: ViewState,
    pub(in crate::ui) is_pinned: bool,
    pub(in crate::ui) is_muted: bool,
    pub(in crate::ui) is_playing_audio: bool,
    pub(in crate::ui) memory_bytes: Option<u64>,
    pub(in crate::ui) is_unloaded: bool,
    pub(in crate::ui) favicon: Option<Arc<RenderImage>>,
}

/// Returns all open browser window handles.
pub(in crate::ui) fn window_handles(cx: &App) -> Vec<WindowHandle<Shell>> {
    cx.windows()
        .into_iter()
        .filter_map(|window| window.downcast())
        .collect()
}

/// Opens a window with tabs for `urls`, or with the start page. `did_start` is whether the UI told the Hub that it
/// started, which the first window does.
#[allow(clippy::too_many_arguments)]
pub(in crate::ui) fn open_window(
    hub: Hub,
    uses_cpu_frames: bool,
    did_start: bool,
    is_private: bool,
    is_app_mode: bool,
    app_id: Option<String>,
    urls: Vec<Opening>,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let options = WindowOptions {
        window_background: WindowBackgroundAppearance::Transparent,
        inactive_frame_interval: None,
        app_id: Some(app_id.unwrap_or_else(|| "fret-gpui".to_owned())),
        ..Default::default()
    };
    let window = cx.open_window(options, move |_, cx| {
        cx.new(|_| {
            let mut shell = Shell::new(hub, uses_cpu_frames, is_private, is_app_mode);
            shell.did_start = did_start;
            shell
        })
    });
    cx.spawn(async move |cx| {
        window.await?.update(cx, |shell, window, cx| {
            let started = shell.start(urls, window, cx);
            if started.is_err() {
                shell.close_window(window, cx);
            }
            started
        })?
    })
}

/// Opens the initial window with restored startup tabs (title, URL, favicon, and lazy unload state).
#[allow(clippy::too_many_arguments)]
pub(in crate::ui) fn open_window_with_startup_tabs(
    hub: Hub,
    uses_cpu_frames: bool,
    did_start: bool,
    is_private: bool,
    is_app_mode: bool,
    app_id: Option<String>,
    session: crate::ui::fret::StartupSession,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let options = WindowOptions {
        window_background: WindowBackgroundAppearance::Transparent,
        inactive_frame_interval: None,
        app_id: Some(app_id.unwrap_or_else(|| "fret-gpui".to_owned())),
        ..Default::default()
    };
    let window = cx.open_window(options, move |_, cx| {
        cx.new(|_| {
            let mut shell = Shell::new(hub, uses_cpu_frames, is_private, is_app_mode);
            shell.did_start = did_start;
            shell
        })
    });
    cx.spawn(async move |cx| {
        window.await?.update(cx, |shell, window, cx| {
            let started = shell.start_with_tabs(session, window, cx);
            if started.is_err() {
                shell.close_window(window, cx);
            }
            started
        })?
    })
}

/// Opens a new window adopting existing live views without closing them in the Hub.
pub(in crate::ui) fn open_window_with_views(
    hub: Hub,
    uses_cpu_frames: bool,
    is_private: bool,
    tabs: Vec<TransferredTab>,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let options = WindowOptions {
        window_background: WindowBackgroundAppearance::Transparent,
        inactive_frame_interval: None,
        app_id: Some("fret-gpui".to_owned()),
        ..Default::default()
    };
    let window = cx.open_window(options, move |_, cx| {
        cx.new(|_| {
            let mut shell = Shell::new(hub, uses_cpu_frames, is_private, false);
            shell.did_start = true;
            shell
        })
    });
    cx.spawn(async move |cx| {
        window.await?.update(cx, |shell, window, cx| {
            let started = shell.start_with_views(tabs, window, cx);
            if started.is_err() {
                shell.close_window(window, cx);
            }
            started
        })?
    })
}

/// Hands each event to the window with the view that it is about, and the others to the active window.
pub(in crate::ui) async fn route_events(
    mut events: UnboundedReceiver<RoutedEvent>,
    mpris: MprisHandle,
    cx: &mut AsyncApp,
) {
    while let Some((view, event)) = events.next().await {
        if let HubEvent::MediaSession(MediaSessionEvent::Updated(ref state)) = event {
            mpris.update(state.clone());
        }
        cx.update(|cx| route(view, event, cx));
    }
}

fn route(view: Option<ViewId>, event: HubEvent, cx: &mut App) {
    if matches!(event, HubEvent::Disconnected) {
        cx.quit();
        return;
    }
    if let Some(view) = view {
        let popups: Vec<WindowHandle<ExtensionPopupWindow>> = cx
            .windows()
            .into_iter()
            .filter_map(|window| window.downcast())
            .collect();
        if let Some(popup) = popups
            .into_iter()
            .find(|popup| popup.read(cx).is_ok_and(|popup| popup.view == view))
        {
            let _ = popup.update(cx, |popup, window, cx| popup.handle_hub_event(event, window, cx));
            return;
        }
        let pips: Vec<WindowHandle<PipWindow>> = cx
            .windows()
            .into_iter()
            .filter_map(|window| window.downcast())
            .collect();
        if let Some(pip) = pips
            .into_iter()
            .find(|pip| pip.read(cx).is_ok_and(|pip| pip.view == view))
        {
            let _ = pip.update(cx, |pip, window, cx| pip.handle_hub_event(event, window, cx));
            return;
        }
    }
    if let HubEvent::MediaSession(MediaSessionEvent::Updated(ref state)) = event {
        let pips: Vec<WindowHandle<PipWindow>> = cx
            .windows()
            .into_iter()
            .filter_map(|window| window.downcast())
            .collect();
        for pip in pips {
            let state = state.clone();
            let _ = pip.update(cx, |pip, window, cx| {
                pip.handle_hub_event(HubEvent::MediaSession(MediaSessionEvent::Updated(state)), window, cx)
            });
        }
        let shells: Vec<WindowHandle<Shell>> = cx
            .windows()
            .into_iter()
            .filter_map(|window| window.downcast())
            .collect();
        for shell in shells {
            let state = state.clone();
            let _ = shell.update(cx, |shell, window, cx| {
                shell.handle_hub_event(HubEvent::MediaSession(MediaSessionEvent::Updated(state)), window, cx)
            });
        }
        return;
    }
    let shells: Vec<WindowHandle<Shell>> = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast())
        .collect();
    if let HubEvent::Extensions(
        ref ext_event @ (ExtensionsEvent::ActionsChanged { .. } | ExtensionsEvent::ShortcutsChanged { .. }),
    ) = event
    {
        for shell in shells {
            let _ = shell.update(cx, |shell, window, cx| {
                shell.handle_extensions_event(ext_event.clone(), window, cx)
            });
        }
        return;
    }
    let has_view = |shell: &WindowHandle<Shell>, view| shell.read(cx).is_ok_and(|shell| shell.pane_of(view).is_some());
    let target = view
        .and_then(|view| shells.iter().copied().find(|shell| has_view(shell, view)))
        .or_else(|| cx.active_window()?.downcast())
        .or_else(|| shells.first().copied());
    if let Some(target) = target {
        let _ = target.update(cx, |shell, window, cx| shell.handle_hub_event(event, window, cx));
    }
}

/// Focuses the browser window and tab that owns `owner_view`.
pub(in crate::ui) fn focus_owner_view(owner_view: ViewId, cx: &mut App) {
    let shells: Vec<WindowHandle<Shell>> = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast())
        .collect();
    for shell in shells {
        let index = shell.read(cx).ok().and_then(|shell| shell.pane_of(owner_view));
        if let Some(index) = index {
            let _ = shell.update(cx, |shell, window, cx| {
                shell.select_tab(index, window, cx);
                window.activate_window();
            });
            return;
        }
    }
}

/// Marks the tab owning `owner_view` as currently popped out into a Picture-in-Picture window.
pub(in crate::ui) fn set_owner_pip(owner_view: ViewId, active: bool, cx: &mut App) {
    let shells: Vec<WindowHandle<Shell>> = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast())
        .collect();
    for shell in shells {
        let index = shell.read(cx).ok().and_then(|shell| shell.pane_of(owner_view));
        if let Some(index) = index {
            let _ = shell.update(cx, |shell, _, cx| {
                if let Some(pane) = shell.panes.get_mut(index) {
                    pane.is_picture_in_picture = active;
                    cx.notify();
                }
            });
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::webapp_app_id;

    #[test]
    fn webapp_app_id_sanitizes_host() {
        assert_eq!(webapp_app_id("https://chatgpt.com/"), "fret-app-chatgpt-com");
        assert_eq!(
            webapp_app_id("https://mail.proton.me:8443/u/0/inbox"),
            "fret-app-mail-proton-me"
        );
        assert_eq!(webapp_app_id(""), "fret-app");
    }
}
