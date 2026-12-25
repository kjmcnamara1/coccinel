/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The windows of the browser, and which of them gets each event of the Hub.

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{App, AppContext as _, AsyncApp, Task, WindowBackgroundAppearance, WindowHandle, WindowOptions};

use crate::hub::{Hub, HubEvent, Opening, RoutedEvent};
use crate::types::ViewId;
use crate::ui::Shell;

/// Opens a window with tabs for `urls`, or with the start page. `did_start` is whether the UI told the Hub that it
/// started, which the first window does.
pub(in crate::ui) fn open_window(
    hub: Hub,
    uses_cpu_frames: bool,
    did_start: bool,
    is_private: bool,
    urls: Vec<Opening>,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let options = WindowOptions {
        window_background: WindowBackgroundAppearance::Transparent,
        inactive_frame_interval: None,
        app_id: Some("coccinel-gpui".to_owned()),
        ..Default::default()
    };
    let window = cx.open_window(options, move |_, cx| {
        cx.new(|_| {
            let mut shell = Shell::new(hub, uses_cpu_frames, is_private);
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

/// Hands each event to the window with the view that it is about, and the others to the active window.
pub(in crate::ui) async fn route_events(mut events: UnboundedReceiver<RoutedEvent>, cx: &mut AsyncApp) {
    while let Some((view, event)) = events.next().await {
        cx.update(|cx| route(view, event, cx));
    }
}

fn route(view: Option<ViewId>, event: HubEvent, cx: &mut App) {
    if matches!(event, HubEvent::Disconnected) {
        cx.quit();
        return;
    }
    let shells: Vec<WindowHandle<Shell>> = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast())
        .collect();
    let has_view = |shell: &WindowHandle<Shell>, view| shell.read(cx).is_ok_and(|shell| shell.pane_of(view).is_some());
    let target = view
        .and_then(|view| shells.iter().copied().find(|shell| has_view(shell, view)))
        .or_else(|| cx.active_window()?.downcast())
        .or_else(|| shells.first().copied());
    if let Some(target) = target {
        let _ = target.update(cx, |shell, window, cx| shell.handle_hub_event(event, window, cx));
    }
}
